// What the server has been doing, read from the API log (`log_api`) and from the server itself.
// `GET /my/api-usage`: the caller's own calls, counted by route. `GET /admin/monitor`: one view
// a call (`view`: users, log_api, database, memory, app), each a tab of the monitor page
// (`monitor.html`), so a tab reads only what it shows. Both only read, and both are stopped past
// MONITOR_TIMEOUT_SEC. The log is written every LOG_FLUSH_SEC, so the newest calls show a few
// seconds late.

use axum::http::StatusCode;
use serde_json::{json, Value};
use tokio_postgres::types::ToSql;

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::constant::{tuned, LOG_METHOD, MEMORY_HISTORY_MAX, MEMORY_SAMPLE_SEC, MONITOR_GROUP, MONITOR_LOG_HOUR, MONITOR_LONG_QUERY_SEC, MONITOR_ROWS, MONITOR_TIMELINE_DAY, MONITOR_TIMEOUT_SEC, MONITOR_VIEW, USAGE_DAY_DEFAULT};
use crate::App;
use crate::function::message::Query;
use crate::router::response::Failure;
use crate::AppState;

pub const PAGE_NAME: &str = "monitor";
pub const PAGE: &str = include_str!("../static/monitor.html");

fn refuse(message: impl Into<String>) -> Failure {
    Failure::new(StatusCode::BAD_REQUEST, message.into())
}

// A number of the query string from 1 to `max`; not sent, `default`.
fn number(query: &Query, key: &str, default: i32, max: i32) -> Result<i32, Failure> {
    match query.number(key)? {
        None => Ok(default),
        Some(value) => i32::try_from(value).ok().filter(|value| (1..=max).contains(value)).ok_or_else(|| refuse(format!("{key} is a number from 1 to {max}"))),
    }
}

// Every statement inside one read-only transaction that is stopped past its time; answers the
// one JSON text each gives. All of it goes to Postgres in one trip: the statements are kept on the
// connection (`postgres::kept`), and the start, the time limit, the statements and the end are
// sent together and answered in turn, so a database far away costs one wait, not one a statement.
async fn texts(app: &AppState, statements: &[(&str, &[&(dyn ToSql + Sync)])]) -> Result<Vec<String>, Failure> {
    let failed = |error: tokio_postgres::Error| match error.as_db_error() {
        Some(database) if database.code() == &tokio_postgres::error::SqlState::QUERY_CANCELED => Failure::new(StatusCode::GATEWAY_TIMEOUT, format!("the read was stopped after {MONITOR_TIMEOUT_SEC} seconds: ask for a shorter time")),
        _ => {
            eprintln!("electron: monitor: {}", crate::postgres::described(&error));
            Failure::new(StatusCode::INTERNAL_SERVER_ERROR, "something went wrong")
        }
    };
    let client = app.pool.get().await.map_err(|error| {
        eprintln!("electron: monitor: {error}");
        Failure::new(StatusCode::SERVICE_UNAVAILABLE, "postgres cannot be reached")
    })?;
    let kept = futures_util::future::try_join_all(statements.iter().map(|(sql, _)| crate::postgres::kept(&client, sql, &[]))).await.map_err(failed)?;
    let start = format!("BEGIN READ ONLY; SET LOCAL statement_timeout = {}", MONITOR_TIMEOUT_SEC * 1000);
    // sent in this order as they are first asked for, all before the first answer is read; the
    // end is sent whatever a statement answers, so the connection never goes back inside a transaction
    let (started, found, ended) = tokio::join!(
        client.batch_execute(&start),
        futures_util::future::join_all(kept.iter().zip(statements).map(|(statement, (_, values))| client.query_one(statement, values))),
        client.batch_execute("ROLLBACK"),
    );
    started.map_err(failed)?;
    let found = found.into_iter().collect::<Result<Vec<_>, _>>().map_err(failed)?;
    ended.map_err(failed)?;
    Ok(found.iter().map(|row| row.get(0)).collect())
}

// The routes by their id, as two lists a statement joins the log to: a line holds only the id.
fn routes(app: &AppState) -> (Vec<i16>, Vec<&str>) {
    app.api.iter().filter_map(|(key, entry)| Some((i16::try_from(entry.id).ok()?, key.as_str()))).unzip()
}

// A route's name for the id of a log line (`l.api_id`); an id no route has any more stays a number.
const ROUTE_JOIN: &str = "LEFT JOIN unnest($2::smallint[], $3::text[]) AS a(id, key) ON a.id = l.api_id";

// The days a user's usage covers when none is named: never more than the log keeps.
pub fn usage_day_default() -> i32 {
    USAGE_DAY_DEFAULT.min(tuned().log_retention_day)
}

// `GET /my/api-usage`: the caller's calls of the last `day` days, by route, the most called first.
pub async fn usage(app: &AppState, caller: i64, pairs: Vec<(String, String)>) -> Result<Vec<u8>, Failure> {
    let day = number(&Query::read(pairs, &["day"])?, "day", usage_day_default(), tuned().log_retention_day)?;
    let (ids, keys) = routes(app);
    let sql = format!(
        "SELECT json_build_object('day', $1::integer, 'count', coalesce(sum(x.count), 0)::bigint, 'failed_count', coalesce(sum(x.failed_count), 0)::bigint, 'api', coalesce(json_agg(x ORDER BY x.count DESC, x.api), '[]'))::text \
         FROM (SELECT coalesce(a.key, l.api_id::text) AS api, count(*) AS count, count(*) FILTER (WHERE l.status_code >= 400) AS failed_count, max(l.created_at) AS last_at \
         FROM log_api l {ROUTE_JOIN} WHERE l.created_by_id = $4 AND l.created_at >= now() - make_interval(days => $1) GROUP BY 1) x"
    );
    Ok(texts(app, &[(&sql, &[&day, &ids, &keys, &caller])]).await?.remove(0).into_bytes())
}

// `GET /admin/monitor`: the view named, as JSON.
pub async fn report(app: &AppState, pairs: Vec<(String, String)>) -> Result<Vec<u8>, Failure> {
    let query = Query::read(pairs, &["view", "group"])?;
    let view = query.text("view").ok_or_else(|| refuse("'view' is required"))?;
    let group = query.text("group");
    if group.is_some() && view != "users" {
        return Err(refuse("'group' is only for view users"));
    }
    match view {
        "users" => users(app, group.unwrap_or(MONITOR_GROUP[0].0)).await,
        "log_api" => log_api(app).await,
        "database" => database(app).await,
        "memory" => Ok(memory(app)),
        "app" => Ok(server(app)),
        _ => Err(refuse(format!("view is one of {}", MONITOR_VIEW.join(", ")))),
    }
}

// The users: how many, by role, by permission, and how many were created and last active over
// time, by day, week or month (`group`), each step of the time there with or without users.
async fn users(app: &AppState, group: &str) -> Result<Vec<u8>, Failure> {
    let (unit, back, step) = MONITOR_GROUP.iter().find(|(unit, _, _)| *unit == group).ok_or_else(|| refuse(format!("group is one of {}", MONITOR_GROUP.map(|(unit, _, _)| unit).join(", "))))?;
    let (ids, keys): (Vec<i32>, Vec<&str>) = app.api.iter().filter(|(_, entry)| entry.is_permission).filter_map(|(key, entry)| Some((i32::try_from(entry.id).ok()?, key.as_str()))).unzip();
    // a column of `users` by the time's steps, in UTC so a step is the same day for every reader
    let over_time = |column: &str| format!(
        "(SELECT coalesce(json_agg(json_build_object('bucket', to_char(s.bucket, 'YYYY-MM-DD'), 'users', coalesce(c.users, 0)) ORDER BY s.bucket), '[]') \
         FROM generate_series(date_trunc($1, now() AT TIME ZONE 'UTC') - $2::text::interval, date_trunc($1, now() AT TIME ZONE 'UTC'), $3::text::interval) AS s(bucket) \
         LEFT JOIN (SELECT date_trunc($1, {column} AT TIME ZONE 'UTC') AS bucket, count(*) AS users FROM users WHERE {column} >= (date_trunc($1, now() AT TIME ZONE 'UTC') - $2::text::interval) AT TIME ZONE 'UTC' GROUP BY 1) c ON c.bucket = s.bucket)"
    );
    let sql = format!(
        "SELECT json_build_object('unit', $1::text, \
         'totals', (SELECT json_build_object('users', count(*), 'active', count(*) FILTER (WHERE deactivated_at IS NULL), 'deactivated', count(*) FILTER (WHERE deactivated_at IS NOT NULL), \
         'new', count(*) FILTER (WHERE created_at >= now() - interval '30 days'), 'seen', count(*) FILTER (WHERE last_active_at >= now() - interval '24 hours')) FROM users), \
         'roles', (SELECT coalesce(json_agg(r ORDER BY r.role), '[]') FROM (SELECT role, count(*) AS users, count(*) FILTER (WHERE deactivated_at IS NULL) AS active FROM users GROUP BY role) r), \
         'permissions', (SELECT coalesce(json_agg(json_build_object('id', a.id, 'api', a.key, 'users', coalesce(p.users, 0)) ORDER BY a.id), '[]') FROM unnest($4::integer[], $5::text[]) AS a(id, key) \
         LEFT JOIN (SELECT held.id, count(*) AS users FROM users u CROSS JOIN LATERAL unnest(u.permissions) AS held(id) WHERE u.deactivated_at IS NULL GROUP BY held.id) p ON p.id = a.id), \
         'created', {}, 'seen', {})::text",
        over_time("created_at"),
        over_time("last_active_at")
    );
    Ok(texts(app, &[(&sql, &[unit, back, step, &ids, &keys])]).await?.remove(0).into_bytes())
}

// What a group of log lines comes to.
const COUNTED: &str = "'requests', g.requests, 'errors', g.errors, 'avg_ms', g.avg_ms, 'p95_ms', g.p95_ms, 'max_ms', g.max_ms";

// The traffic of the last MONITOR_LOG_HOUR hours, and its requests by day over MONITOR_TIMELINE_DAY.
async fn log_api(app: &AppState) -> Result<Vec<u8>, Failure> {
    let (ids, keys) = routes(app);
    let by_api = ROUTE_JOIN.replace("l.api_id", "g.api_id");
    let method = LOG_METHOD.iter().map(|(name, code)| format!("WHEN {code} THEN '{name}'")).collect::<Vec<_>>().join(" ");
    // the day's lines are read once: counted as a whole, by route, by status, by method, and by route and status together
    let counted = format!(
        "WITH g AS (SELECT grouping(l.api_id, l.status_code, l.method) AS part, l.api_id, l.status_code, l.method, count(*) AS requests, count(*) FILTER (WHERE l.status_code >= 400) AS errors, \
         count(*) FILTER (WHERE l.status_code BETWEEN 400 AND 499) AS errors_4xx, count(*) FILTER (WHERE l.status_code >= 500) AS errors_5xx, \
         round(avg(l.response_time_ms))::integer AS avg_ms, percentile_disc(0.95) WITHIN GROUP (ORDER BY l.response_time_ms) AS p95_ms, max(l.response_time_ms) AS max_ms, max(l.created_at) AS last_at \
         FROM log_api l WHERE l.created_at >= now() - make_interval(hours => $1) GROUP BY GROUPING SETS ((), (l.api_id), (l.status_code), (l.method), (l.api_id, l.status_code))) \
         SELECT json_build_object(\
         'totals', (SELECT json_build_object('requests', g.requests, 'errors_4xx', g.errors_4xx, 'errors_5xx', g.errors_5xx, 'avg_ms', g.avg_ms, 'p95_ms', g.p95_ms) FROM g WHERE g.part = 7), \
         'statuses', (SELECT coalesce(json_agg(json_build_object('status_code', g.status_code, 'requests', g.requests) ORDER BY g.status_code), '[]') FROM g WHERE g.part = 5), \
         'methods', (SELECT coalesce(json_agg(json_build_object('method', CASE g.method {method} END, 'requests', g.requests) ORDER BY g.requests DESC), '[]') FROM g WHERE g.part = 6), \
         'paths', (SELECT coalesce(json_agg(x), '[]') FROM (SELECT json_build_object('api', coalesce(a.key, g.api_id::text), {COUNTED}) AS x FROM g {by_api} WHERE g.part = 3 ORDER BY g.requests DESC, g.api_id LIMIT {MONITOR_ROWS}) top), \
         'slowest', (SELECT coalesce(json_agg(x), '[]') FROM (SELECT json_build_object('api', coalesce(a.key, g.api_id::text), {COUNTED}) AS x FROM g {by_api} WHERE g.part = 3 ORDER BY g.p95_ms DESC, g.avg_ms DESC, g.api_id LIMIT {MONITOR_ROWS}) top), \
         'failing', (SELECT coalesce(json_agg(x), '[]') FROM (SELECT json_build_object('api', coalesce(a.key, g.api_id::text), 'status_code', g.status_code, 'requests', g.requests, 'last_at', g.last_at) AS x FROM g {by_api} WHERE g.part = 1 AND g.status_code >= 400 ORDER BY g.requests DESC, g.api_id LIMIT {MONITOR_ROWS}) top))::text"
    );
    // who called: how many users, and the ones that called most, each with their login name
    let callers = format!(
        "WITH t AS (SELECT created_by_id, count(*) AS requests, count(*) FILTER (WHERE status_code >= 400) AS errors, max(created_at) AS last_at FROM log_api WHERE created_at >= now() - make_interval(hours => $1) AND created_by_id IS NOT NULL GROUP BY created_by_id) \
         SELECT json_build_object('count', (SELECT count(*) FROM t), 'top', (SELECT coalesce(json_agg(x), '[]') FROM (SELECT json_build_object('user_id', t.created_by_id, 'username', u.username, 'requests', t.requests, 'errors', t.errors, 'last_at', t.last_at) AS x \
         FROM (SELECT * FROM t ORDER BY requests DESC, created_by_id LIMIT {MONITOR_ROWS}) t LEFT JOIN users u ON u.id = t.created_by_id ORDER BY t.requests DESC, t.created_by_id) top))::text"
    );
    const TIMELINE: &str = "SELECT coalesce(json_agg(json_build_object('bucket', to_char(s.bucket, 'YYYY-MM-DD'), 'requests', coalesce(c.requests, 0), 'errors', coalesce(c.errors, 0), 'avg_ms', c.avg_ms) ORDER BY s.bucket), '[]')::text \
         FROM generate_series(date_trunc('day', now() AT TIME ZONE 'UTC') - make_interval(days => $1 - 1), date_trunc('day', now() AT TIME ZONE 'UTC'), interval '1 day') AS s(bucket) \
         LEFT JOIN (SELECT date_trunc('day', created_at AT TIME ZONE 'UTC') AS bucket, count(*) AS requests, count(*) FILTER (WHERE status_code >= 400) AS errors, round(avg(response_time_ms))::integer AS avg_ms \
         FROM log_api WHERE created_at >= (date_trunc('day', now() AT TIME ZONE 'UTC') - make_interval(days => $1 - 1)) AT TIME ZONE 'UTC' GROUP BY 1) c ON c.bucket = s.bucket";
    let latest = format!(
        "SELECT coalesce(json_agg(e), '[]')::text FROM (SELECT l.created_at, coalesce(a.key, l.api_id::text) AS api, l.status_code, l.response_time_ms, l.created_by_id AS user_id, u.username, l.error, l.request_id \
         FROM (SELECT * FROM log_api WHERE created_at >= now() - make_interval(hours => $1) AND status_code >= 400 ORDER BY created_at DESC LIMIT {MONITOR_ROWS}) l {ROUTE_JOIN} LEFT JOIN users u ON u.id = l.created_by_id ORDER BY l.created_at DESC) e"
    );
    let mut found = texts(app, &[(&counted, &[&MONITOR_LOG_HOUR, &ids, &keys]), (&callers, &[&MONITOR_LOG_HOUR]), (TIMELINE, &[&MONITOR_TIMELINE_DAY]), (&latest, &[&MONITOR_LOG_HOUR, &ids, &keys])]).await?.into_iter();
    let mut next = || found.next().unwrap_or_default();
    Ok(format!(r#"{{"hours":{MONITOR_LOG_HOUR},"unit":"day","counted":{},"callers":{},"timeline":{},"latest":{}}}"#, next(), next(), next(), next()).into_bytes())
}

// The database: its size, connections, how much it reads from memory, what waits, the queries
// running long, the biggest tables, and the statements that cost most where the database counts them.
async fn database(app: &AppState) -> Result<Vec<u8>, Failure> {
    const INFO: &str = "SELECT json_build_object('version', current_setting('server_version'), 'database', current_database(), 'size_bytes', pg_database_size(current_database()), \
         'connections', (SELECT count(*) FROM pg_stat_activity WHERE backend_type = 'client backend'), 'max_connections', current_setting('max_connections')::integer, \
         'cache_hit_percent', (SELECT round(100.0 * blks_hit / nullif(blks_hit + blks_read, 0), 2)::float FROM pg_stat_database WHERE datname = current_database()), \
         'deadlocks', (SELECT deadlocks FROM pg_stat_database WHERE datname = current_database()), \
         'locks_waiting', (SELECT count(*) FROM pg_locks WHERE NOT granted), \
         'is_statements_counted', to_regclass('pg_stat_statements') IS NOT NULL)::text";
    const LONG: &str = "SELECT coalesce(json_agg(q), '[]')::text FROM (SELECT usename AS user_name, pid, state, wait_event_type, extract(epoch FROM now() - query_start)::bigint AS running_sec, left(query, 500) AS query \
         FROM pg_stat_activity WHERE datname = current_database() AND state = 'active' AND pid <> pg_backend_pid() AND query_start < now() - make_interval(secs => $1) ORDER BY query_start LIMIT $2) q";
    const TABLES: &str = "SELECT coalesce(json_agg(t), '[]')::text FROM (SELECT relname AS name, n_live_tup AS rows, n_dead_tup AS dead_rows, pg_total_relation_size(relid) AS size_bytes, seq_scan, coalesce(idx_scan, 0) AS idx_scan, greatest(last_vacuum, last_autovacuum) AS vacuumed_at \
         FROM pg_stat_user_tables WHERE schemaname = current_schema() ORDER BY pg_total_relation_size(relid) DESC, relname LIMIT $1) t";
    const STATEMENTS: &str = "SELECT coalesce(json_agg(s), '[]')::text FROM (SELECT calls, round(total_exec_time)::bigint AS total_ms, round(mean_exec_time::numeric, 1)::float AS mean_ms, \
         round((100 * total_exec_time / nullif(sum(total_exec_time) OVER (), 0))::numeric, 1)::float AS share_pct, left(query, 500) AS query FROM pg_stat_statements WHERE dbid = (SELECT oid FROM pg_database WHERE datname = current_database()) ORDER BY total_exec_time DESC LIMIT $1) s";
    let rows = i64::try_from(MONITOR_ROWS).unwrap_or(i64::MAX);
    let long_sec = MONITOR_LONG_QUERY_SEC as f64;
    let mut found = texts(app, &[(INFO, &[]), (LONG, &[&long_sec, &rows]), (TABLES, &[&rows])]).await?.into_iter();
    let (info, long, tables) = (found.next().unwrap_or_default(), found.next().unwrap_or_default(), found.next().unwrap_or_default());
    // the statements are asked only where the database counts them: the view is not there otherwise
    let statements = if info.contains(r#""is_statements_counted" : true"#) { texts(app, &[(STATEMENTS, &[&rows])]).await.map_or_else(|_| "[]".to_string(), |mut found| found.remove(0)) } else { "[]".to_string() };
    Ok(format!(r#"{{"info":{info},"pool":{},"long_seconds":{MONITOR_LONG_QUERY_SEC},"long_queries":{long},"tables":{tables},"statements":{statements}}}"#, pool(app)).into_bytes())
}

// The server's connections to the database: how many it holds, how many are free, who waits.
fn pool(app: &AppState) -> Value {
    let pool = app.pool.status();
    json!({"size": pool.size, "max": pool.max_size, "idle": pool.available, "waiting": pool.waiting})
}

// The memory the server holds and what it keeps in it. The system says how much only in /proc
// (Linux); elsewhere those numbers are null and no history is kept.
fn memory(app: &AppState) -> Vec<u8> {
    let (cache_count, cache_bytes) = app.cache.held();
    let kept: usize = app.openapi.bytes() + app.page.values().chain(app.file.values()).map(crate::router::response::Kept::bytes).sum::<usize>();
    let history: Vec<(u64, u64)> = app.memory.lock().map(|history| history.iter().copied().collect()).unwrap_or_default();
    let machine = proc_values("/proc/meminfo", &["MemTotal:", "MemAvailable:"]).map(|found| json!({"total_bytes": found[0], "available_bytes": found[1], "used_percent": (found[1] * 100).checked_div(found[0]).map_or(0, |free| 100 - free.min(100))}));
    let process = proc_values("/proc/self/status", &["VmRSS:", "VmHWM:"]);
    json!({
        "process": {"rss_bytes": process.as_ref().map(|found| found[0]), "peak_rss_bytes": process.as_ref().map(|found| found[1]), "uptime_sec": app.started.elapsed().as_secs(), "threads": std::thread::available_parallelism().map_or(1, usize::from)},
        "system": machine,
        "sample_sec": MEMORY_SAMPLE_SEC,
        "history": history,
        "held": [
            {"name": "cache", "kind": "cache", "what": "answers of the routes with cache in api.json", "entries": cache_count, "bytes": cache_bytes, "bytes_max": crate::constant::CACHE_BYTES_MAX},
            {"name": "pages", "kind": "cache", "what": "the pages, their files and the API list, plain and compressed", "entries": app.page.len() + app.file.len() + 1, "bytes": kept, "bytes_max": null},
            {"name": "log", "kind": "buffer", "what": "log lines waiting to be written", "entries": app.log.waiting(), "bytes": null, "bytes_max": null},
            {"name": "create", "kind": "buffer", "what": "rows of creates written later (mode=buffer) waiting to be written", "entries": app.buffer.waiting(), "bytes": null, "bytes_max": null},
            {"name": "rate_limit", "kind": "other", "what": "callers counted in their current window", "entries": app.rate_limit_counters.len(), "bytes": null, "bytes_max": null},
        ],
    })
    .to_string()
    .into_bytes()
}

// Lines of a /proc file that say a size in kB, as bytes, in the order asked; none where the file
// or a line is not there.
fn proc_values(path: &str, names: &[&str]) -> Option<Vec<u64>> {
    let text = std::fs::read_to_string(path).ok()?;
    names.iter().map(|name| text.lines().find_map(|line| line.strip_prefix(name))?.trim().strip_suffix("kB")?.trim().parse::<u64>().ok().map(|kilobytes| kilobytes * 1024)).collect()
}

// The memory held, written down every MEMORY_SAMPLE_SEC for the last MEMORY_HISTORY_MAX times.
pub type MemoryHistory = Mutex<VecDeque<(u64, u64)>>;

pub fn memory_sample_start(app: App) {
    // where the system does not say, there is nothing to write down
    if proc_values("/proc/self/status", &["VmRSS:"]).is_none() {
        return;
    }
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(Duration::from_secs(MEMORY_SAMPLE_SEC));
        loop {
            timer.tick().await;
            let Some(found) = proc_values("/proc/self/status", &["VmRSS:"]) else { continue };
            let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs());
            if let Ok(mut history) = app.memory.lock() {
                if history.len() >= MEMORY_HISTORY_MAX {
                    history.pop_front();
                }
                history.push_back((now, found[0]));
            }
        }
    });
}

// The server itself: what it runs, the work it does outside requests, its routes as `api.json`
// sets them, and its settings (a secret only as set or not).
fn server(app: &AppState) -> Vec<u8> {
    let is_logging = !app.config.config_is_read_only && app.api.values().any(|entry| entry.is_log);
    let status = |is_running: bool| if is_running { "running" } else { "off" };
    let routes: Vec<Value> = app.api.iter().map(|(key, entry)| json!({"id": entry.id, "api": key, "is_active": entry.is_active, "is_token": entry.is_token, "role": entry.role, "is_permission": entry.is_permission, "rate_limit": entry.rate_limit.map(|limit| json!({"limit": limit.limit, "window_sec": limit.window_sec})), "is_log": entry.is_log, "cache": entry.cache})).collect();
    let set = |value: &str| if value.is_empty() { "not set" } else { "set" };
    let (cache_count, cache_bytes) = app.cache.held();
    let mut tasks = vec![
        json!({"name": "Log write", "status": status(is_logging)}),
        json!({"name": "Log cleanup", "status": status(is_logging)}),
        json!({"name": "Rate limit and cache cleanup", "status": status(true)}),
        json!({"name": "Memory history", "status": status(proc_values("/proc/self/status", &["VmRSS:"]).is_some())}),
    ];
    // the project's jobs, which run only where the database can be written
    tasks.extend(app.job.iter().map(|name| json!({"name": format!("Job {name}"), "status": status(!app.config.config_is_read_only)})));
    json!({
        "server": {"version": env!("CARGO_PKG_VERSION"), "uptime_sec": app.started.elapsed().as_secs(), "is_read_only": app.config.config_is_read_only, "routes": app.api.len(), "routes_active": app.api.values().filter(|entry| entry.is_active).count()},
        "pool": pool(app),
        "cache": {"entries": cache_count, "bytes": cache_bytes, "bytes_max": crate::constant::CACHE_BYTES_MAX},
        "tasks": tasks,
        "routes": routes,
        "config": [
            {"name": "config_postgres_url", "value": set(&app.config.config_postgres_url)},
            {"name": "config_token_secret_key", "value": set(&app.config.config_token_secret_key)},
            {"name": "config_root_user_password", "value": set(&app.config.config_root_user_password)},
            {"name": "config_is_read_only", "value": app.config.config_is_read_only},
            {"name": "config_signup_role", "value": app.config.config_signup_role},
            {"name": "config_is_behind_proxy", "value": app.config.config_is_behind_proxy},
            {"name": "config_cors_origin", "value": app.config.config_cors_origin},
        ],
    })
    .to_string()
    .into_bytes()
}

#[cfg(test)]
mod tests {
    // The parts every page shares (the look, the account menu, its dialogs and its code) are the
    // API page's, copied: a change there is made here too.
    #[test]
    fn the_shared_parts_of_the_page_are_the_api_pages() {
        let part = |page: &str, start: &str, end: &str| -> String {
            let from = page.find(start).unwrap_or_else(|| panic!("'{start}' is in the page"));
            let to = from + page[from..].find(end).unwrap_or_else(|| panic!("'{end}' is in the page"));
            page[from..to].trim_end().lines().map(str::trim_start).collect::<Vec<_>>().join("\n")
        };
        for (start, end) in [("<!-- ==== page: theme ==== -->", "<!-- ==== end page: theme ==== -->"), ("/* ==== page: look ==== */", "/* ==== end page: look ==== */"), ("<!-- ==== page: account header ==== -->", "<!-- ==== end page: account header ==== -->"), ("<!-- ==== page: dialogs ==== -->", "<!-- ==== end page: dialogs ==== -->"), ("/* ==== page: account ==== */", "/* ==== end page: account ==== */")] {
            assert!(part(super::PAGE, start, end) == part(crate::router::openapi::PAGE, start, end), "the part from '{start}' differs from the API page's");
        }
    }

    #[test]
    fn sizes_in_proc_are_read_as_bytes() {
        let path = std::env::temp_dir().join(format!("electron_proc_{}", std::process::id()));
        std::fs::write(&path, "Name:\telectron\nVmHWM:\t    2048 kB\nVmRSS:\t    1024 kB\nThreads:\t4\n").unwrap();
        let read = |names: &[&str]| super::proc_values(path.to_str().unwrap(), names);
        assert_eq!((read(&["VmRSS:", "VmHWM:"]), read(&["VmRSS:", "VmSwap:"]), super::proc_values("/nothing/here", &["VmRSS:"])), (Some(vec![1024 * 1024, 2048 * 1024]), None, None));
        std::fs::remove_file(path).unwrap();
    }
}
