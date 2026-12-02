// PgWeb: a database tool beside Electron. Its page (`pgweb.html`, Atom's page, unchanged) sends
// one `action` at a time to POST /pgweb (the route is in `router.rs`). It connects to any Postgres URL typed
// in the page, so it answers only this machine, and only when config_is_pgweb is true.

use std::net::SocketAddr;

use axum::http::{header, HeaderMap, StatusCode};
use deadpool_postgres::Pool;
use serde_json::{json, Map, Value};
use tokio::sync::RwLock;

use crate::constant::{PGWEB_HOST, PGWEB_POOL_SIZE_MAX, PGWEB_PROXY_HEADER, PGWEB_SCHEMA};
use crate::postgres;
use crate::response::{ok, Answer, Failure};

pub const PAGE_NAME: &str = "pgweb";
pub const PAGE: &str = include_str!("pgweb.html");
// Actions the page sends that are not built yet.
const ACTION_NOT_BUILT: [&str; 12] = ["rows", "row", "catalog", "detail", "query", "cancel", "stream", "update_cell", "insert_row", "delete_row", "health", "server"];

// The one database PgWeb is connected to; connecting again replaces it.
pub struct Pgweb {
    connection: RwLock<Option<Connection>>,
}

struct Connection {
    pool: Pool,
    // the URL with its password hidden, shown in the page
    connection_url: String,
}

impl Pgweb {
    pub fn new() -> Pgweb {
        Pgweb { connection: RwLock::new(None) }
    }
}

// One action. A failure answers 400 with the raw message, which a SQL console needs.
pub async fn action(pgweb: &Pgweb, config_is_pgweb: bool, address: SocketAddr, headers: &HeaderMap, body: &str) -> Answer {
    request_check(config_is_pgweb, address, headers)?;
    let bad_request = |message: String| Failure::new(StatusCode::BAD_REQUEST, message);
    let body: Value = serde_json::from_str(body).map_err(|error| bad_request(format!("the body is not valid JSON: {error}")))?;
    let name = body.get("action").and_then(Value::as_str).ok_or_else(|| bad_request("action is required".to_string()))?;
    let message = match name {
        "connect" => connect(pgweb, body.get("dsn").and_then(Value::as_str).unwrap_or_default()).await,
        "disconnect" => disconnect(pgweb).await,
        "schema" | "info" => match pgweb.connection.read().await.as_ref() {
            None => Err("not_connected".to_string()),
            Some(connection) if name == "schema" => schema(&connection.pool, &connection.connection_url).await,
            Some(connection) => info(&connection.pool, &connection.connection_url).await,
        },
        name if ACTION_NOT_BUILT.contains(&name) => Err(format!("pgweb action '{name}' is not built yet")),
        name => Err(format!("invalid action: {name}")),
    };
    Ok(ok(message.map_err(bad_request)?))
}

// PgWeb runs on any database it can reach, so each check closes a different hole: a proxy or
// tunnel makes internet traffic look local, and a website open in the developer's browser can
// send requests to localhost.
fn request_check(config_is_pgweb: bool, address: SocketAddr, headers: &HeaderMap) -> Result<(), Failure> {
    let header_text = |name: header::HeaderName| headers.get(name).and_then(|value| value.to_str().ok()).unwrap_or_default().to_lowercase();
    if !config_is_pgweb {
        return Err(Failure::new(StatusCode::NOT_FOUND, "pgweb is disabled; set config_is_pgweb=true to use it locally"));
    }
    if PGWEB_PROXY_HEADER.iter().any(|name| headers.contains_key(*name)) {
        return Err(Failure::new(StatusCode::FORBIDDEN, "pgweb is not available through a proxy or tunnel"));
    }
    if !address.ip().to_canonical().is_loopback() {
        return Err(Failure::new(StatusCode::FORBIDDEN, "pgweb is restricted to localhost"));
    }
    // A site whose name was pointed at 127.0.0.1 (DNS rebinding) sends its own name as the host.
    let host = header_text(header::HOST);
    let host_without_port = match host.rsplit_once(':') {
        Some((name, port)) if !port.is_empty() && port.chars().all(|character| character.is_ascii_digit()) => name,
        _ => host.as_str(),
    };
    if !PGWEB_HOST.contains(&host_without_port) {
        return Err(Failure::new(StatusCode::FORBIDDEN, "pgweb is restricted to localhost: open it as http://localhost:<port>/page/pgweb"));
    }
    let origin = header_text(header::ORIGIN);
    if !origin.is_empty() && origin.split_once("://").map(|(_, rest)| rest) != Some(host.as_str()) {
        return Err(Failure::new(StatusCode::FORBIDDEN, "pgweb only accepts requests from its own page"));
    }
    if header_text(header::CONTENT_TYPE).split(';').next().unwrap_or_default().trim() != "application/json" {
        return Err(Failure::new(StatusCode::UNSUPPORTED_MEDIA_TYPE, "pgweb requires Content-Type: application/json"));
    }
    Ok(())
}

async fn connect(pgweb: &Pgweb, dsn: &str) -> Result<Value, String> {
    if dsn.is_empty() {
        return Err("dsn is required".to_string());
    }
    let pool = postgres::pool_create(dsn, false, PGWEB_POOL_SIZE_MAX)?;
    let connection_url = dsn_safe(dsn);
    // Reading the table list is also the proof that the URL works.
    let message = schema(&pool, &connection_url).await?;
    *pgweb.connection.write().await = Some(Connection { pool, connection_url });
    Ok(message)
}

async fn disconnect(pgweb: &Pgweb) -> Result<Value, String> {
    *pgweb.connection.write().await = None;
    Ok(json!({}))
}

// Database name, server version and the tree of the public schema (tables, views, materialized
// views that no extension owns), in one query.
async fn schema(pool: &Pool, connection_url: &str) -> Result<Value, String> {
    let client = pool.get().await.map_err(pool_error)?;
    let rows = client
        .query(
            "SELECT current_database()::text, version(), t.schema_name::text, t.name::text, t.kind
             FROM (SELECT 1) one LEFT JOIN (
               SELECT n.nspname AS schema_name, c.relname AS name,
                      CASE WHEN c.relkind IN ('r','p') THEN 'table' WHEN c.relkind = 'v' THEN 'view' WHEN c.relkind = 'm' THEN 'materialized_view' END AS kind
               FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
               WHERE c.relkind IN ('r','p','v','m') AND n.nspname = $1 AND NOT c.relispartition
                 AND (c.oid, 'pg_class'::regclass) NOT IN (SELECT objid, classid FROM pg_depend WHERE deptype = 'e')
             ) t ON true
             ORDER BY t.schema_name, t.name",
            &[&PGWEB_SCHEMA],
        )
        .await
        .map_err(query_error)?;
    let database: String = rows[0].get(0);
    let version: String = rows[0].get(1);
    let mut tree = Map::new();
    for row in &rows {
        // No table at all: the one row only carries the database name.
        let (Some(schema_name), Some(name), Some(kind)) = (row.get::<_, Option<String>>(2), row.get::<_, Option<String>>(3), row.get::<_, Option<String>>(4)) else { continue };
        let kinds = tree.entry(schema_name).or_insert_with(|| json!({}));
        let names = kinds.as_object_mut().expect("an object").entry(kind).or_insert_with(|| json!([]));
        names.as_array_mut().expect("an array").push(json!({"name": name}));
    }
    Ok(json!({"tree": tree, "database": database, "version": version.split(" on ").next().unwrap_or_default(), "connection_url": connection_url}))
}

// The database's properties, and the counts and sizes of what the public schema holds, split into
// the user's own objects and those an extension owns. Postgres builds the JSON; the four sums are
// sent as text because they are `numeric`, which a browser would round.
async fn info(pool: &Pool, connection_url: &str) -> Result<Value, String> {
    let client = pool.get().await.map_err(pool_error)?;
    let row = client
        .query_one(
            "SELECT row_to_json(q)::text FROM (
               WITH ext AS (SELECT classid, objid FROM pg_depend WHERE deptype = 'e'),
               rel AS (SELECT c.oid, c.relkind, c.relispartition, (c.oid, 'pg_class'::regclass) IN (SELECT objid, classid FROM ext) AS is_ext
                       FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = $1),
               routine AS (SELECT p.prokind, (p.oid, 'pg_proc'::regclass) IN (SELECT objid, classid FROM ext) AS is_ext
                           FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace WHERE n.nspname = $1),
               user_table AS (SELECT oid FROM rel WHERE relkind IN ('r','p') AND NOT relispartition AND NOT is_ext)
               SELECT current_database() AS database, current_user AS user_name, current_setting('server_version') AS version,
                      pg_database_size(current_database()) AS database_size_bytes,
                      pg_encoding_to_char(d.encoding) AS encoding, d.datcollate AS collation, current_setting('TimeZone') AS time_zone,
                      (SELECT count(*) FROM user_table) AS tables,
                      (SELECT count(*) FROM rel WHERE relkind = 'v' AND NOT is_ext) AS views,
                      (SELECT count(*) FROM rel WHERE relkind = 'm' AND NOT is_ext) AS materialized_views,
                      (SELECT count(*) FROM rel WHERE relkind IN ('i','I') AND NOT is_ext) AS indexes,
                      (SELECT coalesce(sum(pg_table_size(oid)), 0)::text FROM user_table) AS tables_size_bytes,
                      (SELECT coalesce(sum(pg_table_size(oid)), 0)::text FROM rel WHERE relkind = 'm' AND NOT is_ext) AS materialized_views_size_bytes,
                      (SELECT coalesce(sum(pg_relation_size(oid)), 0)::text FROM rel WHERE relkind = 'i' AND NOT is_ext) AS indexes_size_bytes,
                      (SELECT coalesce(sum(pg_relation_size(oid)), 0)::text FROM rel WHERE relkind = 'S' AND NOT is_ext) AS sequences_size_bytes,
                      (SELECT count(*) FROM rel WHERE relkind = 'S' AND NOT is_ext) AS sequences,
                      (SELECT count(*) FROM routine WHERE prokind IN ('f','w') AND NOT is_ext) AS functions,
                      (SELECT count(*) FROM routine WHERE prokind = 'p' AND NOT is_ext) AS procedures,
                      (SELECT count(*) FROM pg_attribute a JOIN user_table t ON t.oid = a.attrelid WHERE a.attnum > 0 AND NOT a.attisdropped) AS columns,
                      (SELECT count(*) FROM pg_constraint c JOIN user_table t ON t.oid = c.conrelid) AS constraints,
                      (SELECT count(*) FROM pg_constraint c JOIN user_table t ON t.oid = c.conrelid WHERE c.contype = 'p') AS primary_keys,
                      (SELECT count(*) FROM pg_constraint c JOIN user_table t ON t.oid = c.conrelid WHERE c.contype = 'f') AS foreign_keys,
                      (SELECT count(*) FROM pg_constraint c JOIN user_table t ON t.oid = c.conrelid WHERE c.contype = 'u') AS unique_constraints,
                      (SELECT count(*) FROM pg_policy p JOIN user_table t ON t.oid = p.polrelid) AS policies,
                      (SELECT count(*) FROM pg_trigger t JOIN rel r ON r.oid = t.tgrelid
                       WHERE NOT t.tgisinternal AND NOT r.is_ext AND (t.oid, 'pg_trigger'::regclass) NOT IN (SELECT objid, classid FROM ext)) AS triggers,
                      (SELECT count(*) FROM pg_trigger t JOIN rel r ON r.oid = t.tgrelid WHERE t.tgisinternal) AS internal_triggers,
                      (SELECT count(*) FROM pg_extension) AS extension_count,
                      (SELECT count(*) FROM rel WHERE is_ext) AS extension_relations,
                      (SELECT count(*) FROM routine WHERE is_ext) AS extension_routines
               FROM pg_database d WHERE d.datname = current_database()
             ) q",
            &[&PGWEB_SCHEMA],
        )
        .await
        .map_err(query_error)?;
    let mut message: Value = serde_json::from_str(row.get(0)).map_err(|error| format!("postgres sent invalid JSON: {error}"))?;
    message["connection_url"] = json!(connection_url);
    message["schema_scope"] = json!(PGWEB_SCHEMA);
    Ok(message)
}

// The URL as it may be shown: `postgres://user:password@host/db` with the password hidden.
fn dsn_safe(dsn: &str) -> String {
    let Some((scheme, rest)) = dsn.split_once("://") else { return "connection URL unavailable".to_string() };
    let authority_end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(authority_end);
    let Some((user_and_password, host)) = authority.rsplit_once('@') else { return dsn.to_string() };
    match user_and_password.split_once(':') {
        Some((user, _)) => format!("{scheme}://{user}:***@{host}{tail}"),
        None => dsn.to_string(),
    }
}

// The message Postgres itself gave, without the driver's wrapping.
fn query_error(error: tokio_postgres::Error) -> String {
    match error.as_db_error() {
        Some(database_error) => database_error.message().to_string(),
        None => error.to_string(),
    }
}

fn pool_error(error: deadpool_postgres::PoolError) -> String {
    match error {
        deadpool_postgres::PoolError::Backend(error) => query_error(error),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        pairs.iter().map(|(name, value)| (header::HeaderName::from_static(name), value.parse().unwrap())).collect()
    }

    fn refused(config_is_pgweb: bool, address: &str, pairs: &[(&'static str, &'static str)]) -> (u16, String) {
        let failure = request_check(config_is_pgweb, address.parse().unwrap(), &headers(pairs)).err().expect("the request is refused");
        (failure.0.as_u16(), failure.1)
    }

    const GOOD: [(&str, &str); 2] = [("host", "localhost:8000"), ("content-type", "application/json")];

    #[test]
    fn local_request_from_the_page_is_accepted() {
        assert!(request_check(true, "127.0.0.1:5000".parse().unwrap(), &headers(&GOOD)).is_ok());
        assert!(request_check(true, "[::1]:5000".parse().unwrap(), &headers(&[("host", "[::1]:8000"), ("content-type", "application/json; charset=utf-8"), ("origin", "http://[::1]:8000")])).is_ok());
    }

    #[test]
    fn every_other_request_is_refused() {
        assert_eq!(refused(false, "127.0.0.1:5000", &GOOD), (404, "pgweb is disabled; set config_is_pgweb=true to use it locally".to_string()));
        assert_eq!(refused(true, "127.0.0.1:5000", &[GOOD[0], GOOD[1], ("x-forwarded-for", "1.2.3.4")]).0, 403);
        assert_eq!(refused(true, "10.0.0.5:5000", &GOOD), (403, "pgweb is restricted to localhost".to_string()));
        assert_eq!(refused(true, "127.0.0.1:5000", &[("host", "evil.example:8000"), GOOD[1]]).0, 403);
        assert_eq!(refused(true, "127.0.0.1:5000", &[GOOD[0], GOOD[1], ("origin", "http://evil.example")]), (403, "pgweb only accepts requests from its own page".to_string()));
        assert_eq!(refused(true, "127.0.0.1:5000", &[GOOD[0], ("content-type", "text/plain")]).0, 415);
    }

    #[test]
    fn password_is_hidden_in_the_shown_url() {
        assert_eq!(dsn_safe("postgres://user:secret@host:5432/db?sslmode=require"), "postgres://user:***@host:5432/db?sslmode=require");
        assert_eq!(dsn_safe("postgres://user:p@ss@host/db"), "postgres://user:***@host/db");
        assert_eq!(dsn_safe("postgres://user@host/db"), "postgres://user@host/db");
        assert_eq!(dsn_safe("postgres://host/db"), "postgres://host/db");
        assert_eq!(dsn_safe("host=x password=secret"), "connection URL unavailable");
    }
}
