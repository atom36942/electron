// PgWeb's two monitoring screens: the health of the connected database (does the server need an
// upgrade, what is running long, what is blocked) and the server it is on (settings, permissions,
// databases, roles). Everything is read from Postgres's own counters, in one read-only
// transaction with a time limit, so looking never changes or holds up the server.

use serde_json::{json, Value};
use tokio_postgres::types::ToSql;

use super::{first, objects, pool_error, query_error, Connection};
use crate::constant::{PGWEB_HEALTH_IDLE_TRANSACTION_SEC, PGWEB_HEALTH_TIMEOUT_SEC, PGWEB_LONG_QUERY_SEC, PGWEB_TOP_ROWS};

// The health of the connected database, as far as its login may see: whether the server needs an
// upgrade (from its own counters), queries running long, sessions idle in a transaction, and
// blocked queries. One read-only transaction with a time limit, so it never holds up the server.
pub async fn health(connection: &Connection) -> Result<Vec<u8>, String> {
    let mut client = connection.pool.get().await.map_err(pool_error)?;
    let transaction = client.build_transaction().read_only(true).start().await.map_err(query_error)?;
    transaction.batch_execute(&format!("SET LOCAL statement_timeout = {}", PGWEB_HEALTH_TIMEOUT_SEC * 1000)).await.map_err(query_error)?;
    let client = &transaction;
    let (long_query_sec, idle_transaction_sec, top) = (PGWEB_LONG_QUERY_SEC as f64, PGWEB_HEALTH_IDLE_TRANSACTION_SEC as f64, PGWEB_TOP_ROWS);
    type Value<'a> = &'a (dyn ToSql + Sync);
    let (long_parameters, idle_parameters, top_parameters): ([Value; 2], [Value; 2], [Value; 1]) = ([&long_query_sec, &top], [&idle_transaction_sec, &top], [&top]);
    // Queries that do not depend on each other are sent together and answered in one trip.
    let (server, size, long_queries, idle_transactions, blocked) = tokio::try_join!(
        objects(client, "SELECT current_database() AS database, current_setting('server_version_num')::int AS version_num, host(inet_server_addr()) AS host,
            (SELECT count(*) FROM pg_stat_activity) AS connections, current_setting('max_connections')::int AS max_connections", &[]),
        objects(client, "SELECT pg_database_size(current_database()) AS size_bytes", &[]),
        objects(client, "SELECT datname AS database, usename AS user_name, pid, extract(epoch FROM now() - query_start)::bigint AS running_sec, wait_event_type || ':' || wait_event AS waiting_on, left(query, 500) AS query
            FROM pg_stat_activity WHERE datname = current_database() AND state = 'active' AND pid <> pg_backend_pid() AND query_start < now() - make_interval(secs => $1) ORDER BY query_start LIMIT $2", &long_parameters),
        objects(client, "SELECT datname AS database, usename AS user_name, pid, extract(epoch FROM now() - state_change)::bigint AS idle_sec, left(query, 500) AS last_query
            FROM pg_stat_activity WHERE datname = current_database() AND state LIKE 'idle in transaction%' AND state_change < now() - make_interval(secs => $1) ORDER BY state_change LIMIT $2", &idle_parameters),
        objects(client, "SELECT a.datname AS database, a.pid AS blocked_pid, extract(epoch FROM now() - a.query_start)::bigint AS waiting_sec, b.pid AS blocker_pid, b.usename AS blocker_user, b.state AS blocker_state, left(a.query, 500) AS blocked_query
            FROM pg_stat_activity a CROSS JOIN LATERAL unnest(pg_blocking_pids(a.pid)) AS x(pid) JOIN pg_stat_activity b ON b.pid = x.pid WHERE a.datname = current_database() ORDER BY waiting_sec DESC LIMIT $1", &top_parameters),
    )?;
    let (server, size_bytes) = (first(server), first(size)["size_bytes"].clone());
    let version_num = server["version_num"].as_i64().unwrap_or_default();
    // Checkpoints moved from pg_stat_bgwriter to pg_stat_checkpointer in PostgreSQL 17; they only date the counters.
    // pg_stat_wal exists from PostgreSQL 14.
    let (checkpoints, wal) = tokio::try_join!(
        objects(client, if version_num >= 170000 { "SELECT stats_reset::text AS stats_reset FROM pg_stat_checkpointer" } else { "SELECT stats_reset::text AS stats_reset FROM pg_stat_bgwriter" }, &[]),
        objects(client, if version_num < 140000 { "SELECT NULL::float AS wal_bytes WHERE false" } else {
            "SELECT wal_bytes::float AS wal_bytes, extract(epoch FROM now() - coalesce(stats_reset, pg_postmaster_start_time()))::float AS age_sec, pg_size_bytes(current_setting('max_wal_size')) AS max_wal_bytes,
             extract(epoch FROM current_setting('checkpoint_timeout')::interval)::float AS checkpoint_timeout_sec FROM pg_stat_wal" }, &[]),
    )?;
    let counters_reset = first(checkpoints)["stats_reset"].as_str().map(str::to_string);
    let wal = first(wal);
    let stats = first(objects(client, "SELECT sum(blks_hit)::bigint AS blks_hit, sum(blks_read)::bigint AS blks_read, sum(temp_bytes)::bigint AS temp_bytes, sum(deadlocks)::bigint AS deadlocks,
        coalesce(min(stats_reset), $1::text::timestamptz, pg_postmaster_start_time()) AS stats_reset, extract(epoch FROM now() - coalesce(min(stats_reset), $1::text::timestamptz, pg_postmaster_start_time()))::float AS stats_age_sec,
        pg_size_bytes(current_setting('shared_buffers')) AS shared_buffers_bytes, pg_size_bytes(current_setting('work_mem')) AS work_mem_bytes
        FROM pg_stat_database WHERE datname = current_database()", &[&counters_reset]).await?);
    let upgrade = upgrade(&server, size_bytes.as_f64().unwrap_or_default(), &stats, &wal);
    Ok(json!({"server": server, "size_bytes": size_bytes, "long_queries": long_queries, "idle_transactions": idle_transactions, "blocked": blocked, "upgrade": upgrade,
        "limits": {"long_query_sec": PGWEB_LONG_QUERY_SEC, "idle_transaction_sec": PGWEB_HEALTH_IDLE_TRANSACTION_SEC}}).to_string().into_bytes())
}

// Whether the PostgreSQL server needs upgrading, from its own counters: one signal per resource
// (ok, watch, upgrade or unknown), the actions to ask for, and that request as text to copy.
// Counters run since their last reset, so a window under a day is said to be too short to judge.
// Deadlocks are a code issue: they never ask for an upgrade.
fn upgrade(server: &Value, size_bytes: f64, stats: &Value, wal: &Value) -> Value {
    let number = |value: &Value, key: &str| value[key].as_f64();
    let level = |value: Option<f64>, watch: f64, upgrade: f64, is_below: bool| match value {
        None => "ok",
        Some(value) if is_below => if value < upgrade { "upgrade" } else if value < watch { "watch" } else { "ok" },
        Some(value) => if value >= upgrade { "upgrade" } else if value >= watch { "watch" } else { "ok" },
    };
    let stats_age_sec = number(stats, "stats_age_sec").unwrap_or_default();
    let days = (stats_age_sec / 86400.0).max(1.0 / 24.0);
    let (mut signals, mut actions) = (Vec::new(), Vec::new());
    // data size: for information; growth needs the tables' history, which a database does not keep
    signals.push(json!({"name": "Data size", "status": "unknown", "value": size_text(size_bytes), "detail": ""}));
    // connections: every app's, against the server's limit
    let (connections, max_connections) = (number(server, "connections").unwrap_or_default(), number(server, "max_connections").unwrap_or_default());
    let status = level((max_connections > 0.0).then(|| connections / max_connections * 100.0), 60.0, 80.0, false);
    signals.push(json!({"name": "Connections", "status": status, "value": format!("{connections:.0} of {max_connections:.0}"), "detail": "whole server"}));
    if status == "upgrade" {
        actions.push(format!("More connections: a bigger tier or PgBouncer ({connections:.0} of {max_connections:.0} used)"));
    }
    // memory: reads served from RAM, judged only once there are enough reads
    let (blocks_hit, blocks_read) = (number(stats, "blks_hit").unwrap_or_default(), number(stats, "blks_read").unwrap_or_default());
    let hit = (blocks_hit + blocks_read >= 10000.0).then(|| blocks_hit / (blocks_hit + blocks_read) * 100.0);
    let status = level(hit, 99.0, 95.0, true);
    let shared_buffers = size_text(number(stats, "shared_buffers_bytes").unwrap_or_default());
    signals.push(json!({"name": "Memory", "status": status, "value": hit.map_or("—".to_string(), |hit| format!("{hit:.1}%")),
        "detail": if hit.is_none() { "too few reads yet".to_string() } else { format!("reads from RAM, aim 99%; shared_buffers {shared_buffers}") }}));
    if let (Some(hit), "upgrade") = (hit, status) {
        actions.push(format!("More RAM: a bigger tier ({hit:.1}% of reads from memory)"));
    }
    // sorts and joins too big for work_mem spill to temporary files
    let spill = number(stats, "temp_bytes").unwrap_or_default() / days;
    let status = level(Some(spill), 512.0 * 1024.0 * 1024.0, 5.0 * 1024.0 * 1024.0 * 1024.0, false);
    let work_mem = size_text(number(stats, "work_mem_bytes").unwrap_or_default());
    signals.push(json!({"name": "Work memory", "status": status, "value": format!("{} a day", size_text(spill)), "detail": format!("spilled to disk; work_mem {work_mem}")}));
    if status == "upgrade" {
        actions.push(format!("Raise work_mem from {work_mem}, with RAM to spare ({} a day spilled to disk)", size_text(spill)));
    }
    // write load: the WAL written in one checkpoint interval against max_wal_size; at 100% writes force checkpoints before their time
    let per_interval = match (number(wal, "wal_bytes"), number(wal, "age_sec"), number(wal, "checkpoint_timeout_sec")) {
        (Some(wal_bytes), Some(age_sec), Some(checkpoint_timeout_sec)) if age_sec > 0.0 && checkpoint_timeout_sec > 0.0 => Some(wal_bytes / age_sec * checkpoint_timeout_sec),
        _ => None,
    };
    let max_wal_bytes = number(wal, "max_wal_bytes").filter(|bytes| *bytes > 0.0);
    let load = per_interval.zip(max_wal_bytes).map(|(per_interval, max_wal_bytes)| per_interval / max_wal_bytes * 100.0);
    let status = level(load, 50.0, 100.0, false);
    signals.push(json!({"name": "Write load", "status": status, "value": load.map_or("—".to_string(), |load| format!("{load:.0}% of max_wal_size")),
        "detail": if load.is_none() { "needs PostgreSQL 14+".to_string() } else { format!("{} WAL per checkpoint interval", size_text(per_interval.unwrap_or_default())) }}));
    if status == "upgrade" {
        actions.push(format!("Raise max_wal_size from {}, or more IOPS ({} WAL per checkpoint interval)", size_text(max_wal_bytes.unwrap_or_default()), size_text(per_interval.unwrap_or_default())));
    }
    // deadlocks: transactions locking the same rows in different orders, fixed in the code
    let deadlocks = number(stats, "deadlocks").unwrap_or_default();
    signals.push(json!({"name": "Deadlocks", "status": if deadlocks > 0.0 { "watch" } else { "ok" }, "value": format!("{deadlocks:.0}"), "detail": if deadlocks > 0.0 { "a code issue, not an upgrade" } else { "" }}));
    let has = |status: &str| signals.iter().any(|signal| signal["status"] == status);
    let verdict = if has("upgrade") { "upgrade" } else if has("watch") { "watch" } else { "ok" };
    let mut window = match stats["stats_reset"].as_str() {
        Some(since) => format!("counters since {}", &since[..since.len().min(10)]),
        None => "counters of unknown age".to_string(),
    };
    if stats_age_sec < 86400.0 {
        window += " (under a day: judge again after a few days)";
    }
    let host = server["host"].as_str().unwrap_or("on a local socket");
    let request = if actions.is_empty() { String::new() } else {
        format!("PostgreSQL server {host} needs an upgrade (from Electron PgWeb database health, database {}, {window}):\n{}", server["database"].as_str().unwrap_or_default(), actions.iter().map(|action| format!("- {action}")).collect::<Vec<_>>().join("\n"))
    };
    json!({"verdict": verdict, "signals": signals, "actions": actions, "request": request, "window": window})
}

// A size in bytes as people read it: "512 B", "9.5 MB", "120 GB".
fn size_text(bytes: f64) -> String {
    let mut amount = bytes;
    for unit in ["B", "KB", "MB", "GB", "TB"] {
        if amount.abs() < 1024.0 || unit == "TB" {
            return if unit == "B" || unit == "KB" || amount.abs() >= 10.0 { format!("{amount:.0} {unit}") } else { format!("{amount:.1} {unit}") };
        }
        amount /= 1024.0;
    }
    unreachable!("the last unit always returns")
}

// The server the connection is on, as far as its login may see: its overview and settings, the
// login's permissions, every database's counters and connections, queries running long in any
// database, and the roles (every login role for an admin-level login, else its own).
pub async fn server(connection: &Connection) -> Result<Vec<u8>, String> {
    let mut client = connection.pool.get().await.map_err(pool_error)?;
    let transaction = client.build_transaction().read_only(true).start().await.map_err(query_error)?;
    transaction.batch_execute(&format!("SET LOCAL statement_timeout = {}", PGWEB_HEALTH_TIMEOUT_SEC * 1000)).await.map_err(query_error)?;
    let client = &transaction;
    let (long_query_sec, top) = (PGWEB_LONG_QUERY_SEC as f64, PGWEB_TOP_ROWS);
    let long_parameters: [&(dyn ToSql + Sync); 2] = [&long_query_sec, &top];
    let (overview, permissions, databases, connections, long_queries) = tokio::try_join!(objects(client, "SELECT host(inet_server_addr()) AS host, inet_server_port() AS port, current_setting('server_version') AS version, pg_is_in_recovery() AS is_replica,
        extract(epoch FROM now() - pg_postmaster_start_time())::bigint AS uptime_sec, current_setting('TimeZone') AS time_zone,
        (SELECT count(*) FROM pg_stat_activity WHERE backend_type = 'client backend') AS connections, current_setting('max_connections')::int AS max_connections,
        (SELECT count(*) FROM pg_stat_activity WHERE backend_type = 'client backend' AND state = 'active') AS active,
        (SELECT round(100.0 * sum(blks_hit) / nullif(sum(blks_hit) + sum(blks_read), 0), 2)::float FROM pg_stat_database) AS cache_hit_percent,
        (SELECT sum(deadlocks)::bigint FROM pg_stat_database) AS deadlocks,
        (SELECT sum(pg_database_size(datname))::bigint FROM pg_database WHERE NOT datistemplate AND has_database_privilege(datname, 'CONNECT')) AS size_bytes,
        current_setting('shared_buffers') AS shared_buffers, current_setting('effective_cache_size') AS effective_cache_size, current_setting('work_mem') AS work_mem,
        current_setting('maintenance_work_mem') AS maintenance_work_mem, current_setting('max_wal_size') AS max_wal_size", &[]),
    // cloud_admin_role: the admin role of managed Postgres (Azure, AWS RDS, Google Cloud SQL), which grant no superuser
    objects(client, "SELECT current_user AS user_name, r.rolsuper AS is_superuser, r.rolcreaterole AS can_create_role, r.rolcreatedb AS can_create_db,
        (SELECT string_agg(rolname, ', ') FROM pg_roles WHERE rolname IN ('azure_pg_admin', 'rds_superuser', 'cloudsqlsuperuser') AND pg_has_role(current_user, oid, 'member')) AS cloud_admin_role,
        coalesce((SELECT pg_has_role(current_user, oid, 'member') FROM pg_roles WHERE rolname = 'pg_monitor'), false) AS can_monitor,
        coalesce((SELECT pg_has_role(current_user, oid, 'member') FROM pg_roles WHERE rolname = 'pg_read_all_data'), false) AS can_read_all_data,
        (SELECT count(*) FILTER (WHERE has_database_privilege(datname, 'CONNECT')) FROM pg_database WHERE NOT datistemplate) AS databases_open,
        (SELECT count(*) FROM pg_database WHERE NOT datistemplate) AS databases_total
        FROM pg_roles r WHERE r.rolname = current_user", &[]),
    objects(client, "SELECT d.datname AS name, CASE WHEN has_database_privilege(d.datname, 'CONNECT') THEN pg_database_size(d.datname) END AS size_bytes, s.numbackends AS connections,
        s.xact_commit + s.xact_rollback AS transactions, round(100.0 * s.xact_rollback / nullif(s.xact_commit + s.xact_rollback, 0), 2)::float AS rollback_percent,
        round(100.0 * s.blks_hit / nullif(s.blks_hit + s.blks_read, 0), 2)::float AS cache_hit_percent, s.deadlocks, s.temp_bytes, age(d.datfrozenxid) AS xid_age
        FROM pg_database d JOIN pg_stat_database s ON s.datid = d.oid WHERE NOT d.datistemplate
        ORDER BY CASE WHEN has_database_privilege(d.datname, 'CONNECT') THEN pg_database_size(d.datname) END DESC NULLS LAST, d.datname", &[]),
    objects(client, "SELECT coalesce(datname, '(server)') AS database, coalesce(state, CASE WHEN backend_type IS NULL OR backend_type = 'client backend' THEN 'hidden' ELSE 'background' END) AS state, count(*) AS connections
        FROM pg_stat_activity GROUP BY 1, 2 ORDER BY 3 DESC, 1", &[]),
    objects(client, "SELECT datname AS database, usename AS user_name, pid, extract(epoch FROM now() - query_start)::bigint AS running_sec, left(query, 500) AS query
        FROM pg_stat_activity WHERE state = 'active' AND pid <> pg_backend_pid() AND query_start < now() - make_interval(secs => $1) ORDER BY query_start LIMIT $2", &long_parameters),
    )?;
    let (overview, mut permissions) = (first(overview), first(permissions));
    let is_admin = permissions["is_superuser"] == true || permissions["can_create_role"] == true || permissions["cloud_admin_role"].is_string();
    permissions["is_admin"] = json!(is_admin);
    let roles = objects(client, "SELECT r.rolname AS name, r.rolsuper AS is_superuser, r.rolcreaterole AS can_create_role, r.rolcreatedb AS can_create_db, nullif(r.rolconnlimit, -1) AS connection_limit,
        (SELECT string_agg(g.rolname, ', ' ORDER BY g.rolname) FROM pg_auth_members m JOIN pg_roles g ON g.oid = m.roleid WHERE m.member = r.oid) AS member_of
        FROM pg_roles r WHERE r.rolcanlogin AND (r.rolname = current_user OR $1) AND r.rolname !~ '^(pg_|azure_|rds|cloudsql)' ORDER BY r.rolsuper DESC, r.rolcreaterole DESC, r.rolname", &[&is_admin]).await?;
    Ok(json!({"overview": overview, "permissions": permissions, "databases": databases, "connections": connections, "long_queries": long_queries, "roles": roles,
        "limits": {"long_query_sec": PGWEB_LONG_QUERY_SEC}}).to_string().into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_as_people_read_them() {
        assert_eq!(size_text(512.0), "512 B");
        assert_eq!(size_text(1536.0), "2 KB");
        assert_eq!(size_text(9.5 * 1024.0 * 1024.0), "9.5 MB");
        assert_eq!(size_text(128.0 * 1024.0 * 1024.0), "128 MB");
        assert_eq!(size_text(5.4 * 1024.0 * 1024.0 * 1024.0), "5.4 GB");
    }

    #[test]
    fn a_healthy_server_needs_nothing() {
        let server = json!({"database": "app", "host": null, "connections": 11, "max_connections": 100});
        let stats = json!({"blks_hit": 995000, "blks_read": 5000, "temp_bytes": 0, "deadlocks": 0, "stats_reset": "2026-11-01T00:00:00+00:00", "stats_age_sec": 2600000.0, "shared_buffers_bytes": 134217728, "work_mem_bytes": 4194304});
        let wal = json!({"wal_bytes": 1.0e9, "age_sec": 2600000.0, "max_wal_bytes": 1073741824, "checkpoint_timeout_sec": 300.0});
        let verdict = upgrade(&server, 5.0e9, &stats, &wal);
        assert_eq!(verdict["verdict"], "ok");
        assert_eq!(verdict["actions"], json!([]));
        assert_eq!(verdict["request"], "");
        assert_eq!(verdict["window"], "counters since 2026-11-01");
        assert_eq!(verdict["signals"][2], json!({"name": "Memory", "status": "ok", "value": "99.5%", "detail": "reads from RAM, aim 99%; shared_buffers 128 MB"}));
    }

    #[test]
    fn a_server_at_its_limits_asks_for_an_upgrade() {
        let server = json!({"database": "app", "host": "10.0.0.5", "connections": 90, "max_connections": 100});
        let stats = json!({"blks_hit": 900000, "blks_read": 100000, "temp_bytes": 0, "deadlocks": 3, "stats_reset": null, "stats_age_sec": 3600.0, "shared_buffers_bytes": 134217728, "work_mem_bytes": 4194304});
        let verdict = upgrade(&server, 5.0e9, &stats, &json!({}));
        assert_eq!(verdict["verdict"], "upgrade");
        assert_eq!(verdict["actions"], json!(["More connections: a bigger tier or PgBouncer (90 of 100 used)", "More RAM: a bigger tier (90.0% of reads from memory)"]));
        assert!(verdict["request"].as_str().unwrap().starts_with("PostgreSQL server 10.0.0.5 needs an upgrade (from Electron PgWeb database health, database app, counters of unknown age (under a day: judge again after a few days)):\n- More connections"));
        assert_eq!(verdict["signals"][4]["detail"], "needs PostgreSQL 14+");
        assert_eq!(verdict["signals"][5], json!({"name": "Deadlocks", "status": "watch", "value": "3", "detail": "a code issue, not an upgrade"}));
    }
}
