// What the server has been doing, read from the API log (`log_api`) and from the server itself.
// `GET /my/api-usage`: the caller's own calls, counted by route. `GET /admin/monitor`: the server,
// the database and the traffic in one answer, which the monitor page (`monitor.html`) shows.
// Both only read, and both are stopped past MONITOR_TIMEOUT_SEC. The log is written every
// LOG_FLUSH_SEC, so the newest calls show a few seconds late.

use axum::http::StatusCode;
use serde_json::json;
use tokio_postgres::types::ToSql;

use crate::constant::{LOG_RETENTION_DAY, MONITOR_ERROR_ROWS, MONITOR_HOUR_DEFAULT, MONITOR_TIMEOUT_SEC, USAGE_DAY_DEFAULT};
use crate::message::Query;
use crate::response::Failure;
use crate::AppState;

pub const PAGE_NAME: &str = "monitor";
pub const PAGE: &str = include_str!("monitor.html");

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

// Each statement in turn inside one read-only transaction that is stopped past its time;
// answers the one JSON text each gives.
async fn texts(app: &AppState, statements: &[(&str, &[&(dyn ToSql + Sync)])]) -> Result<Vec<String>, Failure> {
    let failed = |error: tokio_postgres::Error| match error.as_db_error() {
        Some(database) if database.code() == &tokio_postgres::error::SqlState::QUERY_CANCELED => Failure::new(StatusCode::GATEWAY_TIMEOUT, format!("the read was stopped after {MONITOR_TIMEOUT_SEC} seconds: ask for a shorter time")),
        _ => {
            eprintln!("electron: monitor: {error}");
            Failure::new(StatusCode::INTERNAL_SERVER_ERROR, "something went wrong")
        }
    };
    let mut client = app.pool.get().await.map_err(|error| {
        eprintln!("electron: monitor: {error}");
        Failure::new(StatusCode::SERVICE_UNAVAILABLE, "postgres cannot be reached")
    })?;
    let transaction = client.build_transaction().read_only(true).start().await.map_err(failed)?;
    transaction.batch_execute(&format!("SET LOCAL statement_timeout = {}", MONITOR_TIMEOUT_SEC * 1000)).await.map_err(failed)?;
    let mut found = Vec::with_capacity(statements.len());
    for (sql, values) in statements {
        found.push(transaction.query_one(*sql, values).await.map_err(failed)?.get(0));
    }
    Ok(found)
}

// The routes by their id, as two lists a statement joins the log to: a line holds only the id.
fn routes(app: &AppState) -> (Vec<i16>, Vec<&str>) {
    app.api.iter().filter_map(|(key, entry)| Some((i16::try_from(entry.id).ok()?, key.as_str()))).unzip()
}

// A route's name for the id of a log line (`l.api_id`); an id no route has any more stays a number.
const ROUTE_JOIN: &str = "LEFT JOIN unnest($2::smallint[], $3::text[]) AS a(id, key) ON a.id = l.api_id";

// `GET /my/api-usage`: the caller's calls of the last `day` days, by route, the most called first.
pub async fn usage(app: &AppState, caller: i64, pairs: Vec<(String, String)>) -> Result<Vec<u8>, Failure> {
    let day = number(&Query::read(pairs, &["day"])?, "day", USAGE_DAY_DEFAULT, LOG_RETENTION_DAY)?;
    let (ids, keys) = routes(app);
    let sql = format!(
        "SELECT json_build_object('day', $1::integer, 'count', coalesce(sum(x.count), 0)::bigint, 'failed_count', coalesce(sum(x.failed_count), 0)::bigint, 'api', coalesce(json_agg(x ORDER BY x.count DESC, x.api), '[]'))::text \
         FROM (SELECT coalesce(a.key, l.api_id::text) AS api, count(*) AS count, count(*) FILTER (WHERE l.status_code >= 400) AS failed_count, max(l.created_at) AS last_at \
         FROM log_api l {ROUTE_JOIN} WHERE l.created_by_id = $4 AND l.created_at >= now() - make_interval(days => $1) GROUP BY 1) x"
    );
    Ok(texts(app, &[(&sql, &[&day, &ids, &keys, &caller])]).await?.remove(0).into_bytes())
}

// What a group of log lines comes to.
const COUNTED: &str = "'count', g.count, 'failed_count', g.failed_count, 'error_count', g.error_count, 'avg_ms', g.avg_ms, 'p95_ms', g.p95_ms, 'max_ms', g.max_ms";

// `GET /admin/monitor`: the server, the database and the traffic of the last `hour` hours.
pub async fn report(app: &AppState, pairs: Vec<(String, String)>) -> Result<Vec<u8>, Failure> {
    let hour = number(&Query::read(pairs, &["hour"])?, "hour", MONITOR_HOUR_DEFAULT, LOG_RETENTION_DAY * 24)?;
    let (ids, keys) = routes(app);
    // the log is read once: its lines are counted as a whole, by route, by status and by hour together
    let by_api_join = ROUTE_JOIN.replace("l.api_id", "g.api_id");
    let log = format!(
        "WITH g AS (SELECT grouping(l.api_id, l.status_code, l.hour) AS part, l.api_id, l.status_code, l.hour, count(*) AS count, \
         count(*) FILTER (WHERE l.status_code >= 400) AS failed_count, count(*) FILTER (WHERE l.status_code >= 500) AS error_count, \
         round(avg(l.response_time_ms))::integer AS avg_ms, percentile_disc(0.95) WITHIN GROUP (ORDER BY l.response_time_ms) AS p95_ms, max(l.response_time_ms) AS max_ms \
         FROM (SELECT api_id, status_code, response_time_ms, date_trunc('hour', created_at) AS hour FROM log_api WHERE created_at >= now() - make_interval(hours => $1)) l \
         GROUP BY GROUPING SETS ((), (l.api_id), (l.status_code), (l.hour))) \
         SELECT json_build_object('hour', $1::integer, \
         'total', (SELECT json_build_object({COUNTED}) FROM g WHERE g.part = 7), \
         'by_api', (SELECT coalesce(json_agg(json_build_object('api', coalesce(a.key, g.api_id::text), {COUNTED}) ORDER BY g.count DESC, g.api_id), '[]') FROM g {by_api_join} WHERE g.part = 3), \
         'by_status_code', (SELECT coalesce(json_agg(json_build_object('status_code', g.status_code, 'count', g.count) ORDER BY g.status_code), '[]') FROM g WHERE g.part = 5), \
         'by_hour', (SELECT coalesce(json_agg(json_build_object('at', g.hour, 'count', g.count, 'failed_count', g.failed_count, 'error_count', g.error_count) ORDER BY g.hour), '[]') FROM g WHERE g.part = 6), \
         'error', (SELECT coalesce(json_agg(e), '[]') FROM (SELECT l.created_at, coalesce(a.key, l.api_id::text) AS api, l.status_code, l.response_time_ms, l.created_by_id, l.error FROM log_api l {ROUTE_JOIN} \
         WHERE l.created_at >= now() - make_interval(hours => $1) AND l.status_code >= 500 ORDER BY l.created_at DESC LIMIT {MONITOR_ERROR_ROWS}) e))::text"
    );
    const POSTGRES: &str = "SELECT json_build_object('version', current_setting('server_version'), 'database', current_database(), 'bytes', pg_database_size(current_database()), \
         'connection_count', (SELECT count(*) FROM pg_stat_activity WHERE datname = current_database()), 'connection_max', current_setting('max_connections')::integer, \
         'table', (SELECT coalesce(json_agg(json_build_object('name', c.relname, 'row_estimate', greatest(c.reltuples, 0)::bigint, 'bytes', pg_total_relation_size(c.oid)) ORDER BY pg_total_relation_size(c.oid) DESC, c.relname), '[]') \
         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = current_schema() AND c.relkind = 'r'))::text";
    let mut found = texts(app, &[(&log, &[&hour, &ids, &keys]), (POSTGRES, &[])]).await?;
    let (postgres, log) = (found.remove(1), found.remove(0));
    let pool = app.pool.status();
    let (cache_count, cache_bytes) = app.cache.held();
    let server = json!({
        "version": env!("CARGO_PKG_VERSION"),
        "uptime_sec": app.started.elapsed().as_secs(),
        "memory_bytes": memory_bytes(),
        "is_read_only": app.config.config_is_read_only,
        "route_count": app.api.len(),
        "route_active_count": app.api.values().filter(|entry| entry.is_active).count(),
        "pool": {"size": pool.size, "size_max": pool.max_size, "available": pool.available, "waiting": pool.waiting},
        "cache": {"count": cache_count, "bytes": cache_bytes, "bytes_max": crate::constant::CACHE_BYTES_MAX},
        "log_waiting_count": app.log.waiting(),
    });
    Ok(format!(r#"{{"server":{server},"postgres":{postgres},"log":{log}}}"#).into_bytes())
}

// The memory the server holds, where the system says it in /proc (Linux); elsewhere not known.
fn memory_bytes() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find_map(|line| line.strip_prefix("VmRSS:"))?;
    line.trim().strip_suffix("kB")?.trim().parse::<u64>().ok().map(|kilobytes| kilobytes * 1024)
}
