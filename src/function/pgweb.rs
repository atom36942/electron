// PgWeb: DB tool; `static/pgweb.html` posts one `action` at a time to POST /pgweb (route in `router/mod.rs`).
// Connects to any typed Postgres URL, so localhost only whatever the settings; off: route `is_active` false in `api.json`.
// Here: connection, listing actions, shared helpers. Grid `pgweb/grid.rs`, console `pgweb/console.rs`, downloads `pgweb/download.rs`, health/server `pgweb/health.rs`, rows written by `function/encode.rs`.

mod console;
mod download;
mod grid;
mod health;
mod sql;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::{header, HeaderMap, StatusCode};
use deadpool_postgres::{GenericClient, Pool};
use serde_json::{json, Map, Value};
use tokio::sync::RwLock;
use tokio_postgres::types::ToSql;
use tokio_postgres::{CancelToken, Row, Statement};

use crate::constant::{PGWEB_HOST, PGWEB_LOCAL_ONLY, PGWEB_LOCAL_ONLY_OPEN, PGWEB_POOL_SIZE_MAX, PGWEB_PROXY_HEADER, PGWEB_SCHEMA};
use crate::postgres;
use crate::router::response::{ok_raw, Failure};
use crate::function::encode::{self, Style, Writer};

pub const PAGE_NAME: &str = "pgweb";
pub const PAGE: &str = include_str!("../../static/pgweb.html");

// One connected database; connecting again replaces it.
pub struct Pgweb {
    connection: RwLock<Option<Arc<Connection>>>,
    // where its page is opened locally
    port: u16,
}

struct Connection {
    pool: Pool,
    // read-only connections: read-only mode needs no transaction
    pool_read: Pool,
    // password hidden, shown in the page
    connection_url: String,
    tables: Mutex<HashMap<String, Table>>,
    // by the page's id, so the page can cancel one
    running: Mutex<HashMap<String, CancelToken>>,
}

#[derive(Clone, PartialEq)]
struct Table {
    // single-column only
    pk: Option<String>,
    // whole-number `id` key: opens newest first
    is_latest_first: bool,
    // None until opened
    types: Option<Vec<(String, String)>>,
}

impl Pgweb {
    pub fn new(port: u16) -> Pgweb {
        Pgweb { connection: RwLock::new(None), port }
    }

    // The one answer when not reached locally (behind a proxy, via one, another address or host name). The page shows it alone.
    pub fn local_only(&self) -> Failure {
        Failure::new(StatusCode::FORBIDDEN, format!("{PGWEB_LOCAL_ONLY} {}", PGWEB_LOCAL_ONLY_OPEN.replace("{port}", &self.port.to_string())))
    }
}

// Failure: 400 with the raw message (the console needs it).
pub async fn action(pgweb: &Pgweb, address: SocketAddr, headers: &HeaderMap, name: &str, body: &Value) -> Result<axum::response::Response, Failure> {
    request_check(pgweb, address, headers)?;
    let bad_request = |message: String| Failure::new(StatusCode::BAD_REQUEST, message);
    if name == "connect" {
        return Ok(ok_raw(connect(pgweb, text(body, "dsn")).await.map_err(bad_request)?));
    }
    if name == "disconnect" {
        *pgweb.connection.write().await = None;
        return Ok(ok_raw(b"{}".to_vec()));
    }
    // cloned out of the lock: a long query never blocks reconnecting
    let connection = pgweb.connection.read().await.clone().ok_or_else(|| bad_request("not_connected".to_string()))?;
    let connection = connection.as_ref();
    let message = match name {
        "schema" => schema(connection).await,
        "info" => info(connection).await,
        "catalog" => catalog(connection, text(body, "kind")).await,
        "detail" => detail(connection, text(body, "table"), text(body, "part")).await,
        "health" => health::health(connection).await,
        "server" => health::server(connection).await,
        "rows" => grid::rows(connection, body).await,
        "row" => grid::row(connection, body).await,
        "update_cell" => grid::cell_update(connection, body).await,
        "insert_row" => grid::row_insert(connection, body).await,
        "delete_row" => grid::row_delete(connection, body).await,
        "query" => console::query(connection, body).await,
        "cancel" => console::cancel(connection, body).await,
        // a download is streamed, not JSON
        "stream" => return download::stream(connection, body).await.map_err(bad_request),
        name => Err(format!("invalid action: {name}")),
    };
    Ok(ok_raw(message.map_err(bad_request)?))
}

// PgWeb reaches any database, so each check closes a hole: a proxy/tunnel makes internet traffic look local; a website in the developer's browser can call localhost.
fn request_check(pgweb: &Pgweb, address: SocketAddr, headers: &HeaderMap) -> Result<(), Failure> {
    let header_text = |name: header::HeaderName| headers.get(name).and_then(|value| value.to_str().ok()).unwrap_or_default().to_lowercase();
    if PGWEB_PROXY_HEADER.iter().any(|name| headers.contains_key(*name)) {
        return Err(pgweb.local_only());
    }
    if !address.ip().to_canonical().is_loopback() {
        return Err(pgweb.local_only());
    }
    // DNS rebinding: the attacker's site sends its own name as host
    let host = header_text(header::HOST);
    let host_without_port = match host.rsplit_once(':') {
        Some((name, port)) if !port.is_empty() && port.chars().all(|character| character.is_ascii_digit()) => name,
        _ => host.as_str(),
    };
    if !PGWEB_HOST.contains(&host_without_port) {
        return Err(pgweb.local_only());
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

async fn connect(pgweb: &Pgweb, dsn: &str) -> Result<Vec<u8>, String> {
    if dsn.is_empty() {
        return Err("dsn is required".to_string());
    }
    let connection = Connection {
        pool: postgres::pool_create(dsn, false, PGWEB_POOL_SIZE_MAX, false)?,
        pool_read: postgres::pool_create(dsn, true, PGWEB_POOL_SIZE_MAX, false)?,
        connection_url: dsn_safe(dsn),
        tables: Mutex::new(HashMap::new()),
        running: Mutex::new(HashMap::new()),
    };
    // reading the table list proves the URL works
    let message = schema(&connection).await?;
    *pgweb.connection.write().await = Some(Arc::new(connection));
    Ok(message)
}

// Database name, version, public-schema tree (tables, views, matviews not owned by an extension), one query. Keys remembered so opening a table reads columns and rows at once.
async fn schema(connection: &Connection) -> Result<Vec<u8>, String> {
    let client = connection.pool.get().await.map_err(pool_error)?;
    let rows = query_kept(
            &client,
            "SELECT current_database()::text, version(), t.schema_name::text, t.name::text, t.kind, t.pk::text, t.pk_type
             FROM (SELECT 1) one LEFT JOIN (
               SELECT n.nspname AS schema_name, c.relname AS name,
                      CASE WHEN c.relkind IN ('r','p') THEN 'table' WHEN c.relkind = 'v' THEN 'view' WHEN c.relkind = 'm' THEN 'materialized_view' END AS kind,
                      k.attname AS pk, format_type(k.atttypid, k.atttypmod) AS pk_type
               FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
               LEFT JOIN LATERAL (SELECT a.attname, a.atttypid, a.atttypmod FROM pg_index i JOIN pg_attribute a ON a.attrelid = i.indrelid AND a.attnum = i.indkey[0]
                                  WHERE i.indrelid = c.oid AND i.indisprimary AND i.indnkeyatts = 1) k ON true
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
    let mut tables = HashMap::new();
    for row in &rows {
        // no table: the one row carries only the database name
        let (Some(schema_name), Some(name), Some(kind)) = (row.get::<_, Option<String>>(2), row.get::<_, Option<String>>(3), row.get::<_, Option<String>>(4)) else { continue };
        let (pk, pk_type): (Option<String>, Option<String>) = (row.get(5), row.get(6));
        tables.insert(name.clone(), Table { is_latest_first: is_latest_first(pk.as_deref(), pk_type.as_deref().unwrap_or_default()), pk, types: None });
        let kinds = tree.entry(schema_name).or_insert_with(|| json!({}));
        let names = kinds.as_object_mut().expect("an object").entry(kind).or_insert_with(|| json!([]));
        names.as_array_mut().expect("an array").push(json!({"name": name}));
    }
    *lock(&connection.tables) = tables;
    Ok(json!({"tree": tree, "database": database, "version": version.split(" on ").next().unwrap_or_default(), "connection_url": connection.connection_url}).to_string().into_bytes())
}

// Properties, counts and sizes of the public schema, own vs extension-owned. Postgres builds the JSON; the four sums as text: `numeric`, a browser would round.
async fn info(connection: &Connection) -> Result<Vec<u8>, String> {
    let (pool, connection_url) = (&connection.pool, connection.connection_url.as_str());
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
    Ok(message.to_string().into_bytes())
}

// One catalog list, fetched when its tab opens; columns come from the query.
async fn catalog(connection: &Connection, kind: &str) -> Result<Vec<u8>, String> {
    let entry = sql::CATALOG.iter().find(|entry| entry.kind == kind).ok_or_else(|| format!("invalid catalog: {kind}"))?;
    // text, text list, bool, or NULL
    let argument: Option<Box<dyn ToSql + Sync + Send>> = entry.argument.as_ref().map(|argument| -> Box<dyn ToSql + Sync + Send> {
        match argument {
            sql::Argument::Text(text) => Box::new(*text),
            sql::Argument::Texts(list) => Box::new(list.to_vec()),
            sql::Argument::Flag(flag) => Box::new(*flag),
            sql::Argument::Null => Box::new(None::<String>),
        }
    });
    let parameters: Vec<&(dyn ToSql + Sync)> = argument.iter().map(|argument| argument.as_ref() as &(dyn ToSql + Sync)).collect();
    let client = connection.pool.get().await.map_err(pool_error)?;
    let (names, rows) = objects_raw(&client, entry.sql, &parameters).await?;
    let mut out = b"{\"columns\":".to_vec();
    out.extend_from_slice(json!(names).to_string().as_bytes());
    out.extend_from_slice(b",\"rows\":");
    out.extend_from_slice(&rows);
    out.push(b'}');
    Ok(out)
}

// Fetched when opened.
async fn detail(connection: &Connection, table: &str, part: &str) -> Result<Vec<u8>, String> {
    if table.is_empty() {
        return Err("table is required".to_string());
    }
    let entry = sql::DETAIL.iter().find(|entry| entry.part == part).ok_or_else(|| format!("invalid part: {part}"))?;
    let (schema_name, table_name, table_regclass) = (PGWEB_SCHEMA.to_string(), table.to_string(), regclass(table)?);
    let parameters: Vec<&(dyn ToSql + Sync)> = if entry.is_by_name { vec![&schema_name, &table_name] } else { vec![&table_regclass] };
    let client = connection.pool.get().await.map_err(pool_error)?;
    let (_, rows) = objects_raw(&client, entry.sql, &parameters).await?;
    let mut out = b"{\"rows\":".to_vec();
    out.extend_from_slice(&rows);
    out.push(b'}');
    Ok(out)
}

// Shared by PgWeb's files.

struct Readable {
    statement: Statement,
    writer: Writer,
    names: Vec<String>,
}

// A column type the writer does not know (interval, range, geometry...): re-prepared with those cast to text, so any result shows. Preparing runs nothing.
// Kept on the connection (one trip on rerun): for PgWeb's own small SQL set.
async fn readable<C: GenericClient>(client: &C, sql: &str) -> Result<Readable, tokio_postgres::Error> {
    readable_with(client, sql, true).await
}

// Typed SQL: prepared for one run, not kept.
async fn readable_once<C: GenericClient>(client: &C, sql: &str) -> Result<Readable, tokio_postgres::Error> {
    readable_with(client, sql, false).await
}

async fn readable_with<C: GenericClient>(client: &C, sql: &str, is_kept: bool) -> Result<Readable, tokio_postgres::Error> {
    let statement = if is_kept { client.prepare_cached(sql).await? } else { client.prepare(sql).await? };
    let names: Vec<String> = statement.columns().iter().map(|column| column.name().to_string()).collect();
    if let Some(writer) = Writer::new(statement.columns(), Style::Page) {
        return Ok(Readable { statement, writer, names });
    }
    // by position: a result may repeat a name
    let aliases: Vec<String> = (0..names.len()).map(|index| format!("\"c{index}\"")).collect();
    let selected: Vec<String> = statement.columns().iter().zip(&aliases).map(|(column, alias)| if encode::is_known(column.type_()) { alias.clone() } else { format!("{alias}::text") }).collect();
    let cast = format!("WITH pgweb_cast({}) AS ({}\n) SELECT {} FROM pgweb_cast", aliases.join(", "), sql.trim().trim_end_matches(';'), selected.join(", "));
    let statement = if is_kept { client.prepare_cached(&cast).await? } else { client.prepare(&cast).await? };
    let writer = Writer::new(statement.columns(), Style::Page).expect("every column is now a known type or text");
    Ok(Readable { statement, writer, names })
}

async fn query_kept<C: GenericClient>(client: &C, sql: &str, parameters: &[&(dyn ToSql + Sync)]) -> Result<Vec<Row>, tokio_postgres::Error> {
    client.query(&client.prepare_cached(sql).await?, parameters).await
}

async fn objects_raw<C: GenericClient>(client: &C, sql: &str, parameters: &[&(dyn ToSql + Sync)]) -> Result<(Vec<String>, Vec<u8>), String> {
    let readable = readable(client, sql).await.map_err(query_error)?;
    let rows = client.query(&readable.statement, parameters).await.map_err(query_error)?;
    let mut out = vec![b'['];
    for (index, row) in rows.iter().enumerate() {
        if index > 0 {
            out.push(b',');
        }
        readable.writer.row_object(&mut out, row, &readable.names);
    }
    out.push(b']');
    Ok((readable.names, out))
}

// Small results this file reads further.
async fn objects<C: GenericClient>(client: &C, sql: &str, parameters: &[&(dyn ToSql + Sync)]) -> Result<Vec<Value>, String> {
    let (_, rows) = objects_raw(client, sql, parameters).await?;
    serde_json::from_slice(&rows).map_err(|error| format!("a row could not be read: {error}"))
}

fn first(mut rows: Vec<Value>) -> Value {
    if rows.is_empty() { Value::Null } else { rows.swap_remove(0) }
}

// Any name, quote doubled.
fn ident(name: &str) -> Result<String, String> {
    if name.is_empty() || name.contains('\0') {
        return Err(format!("invalid identifier: {name:?}"));
    }
    Ok(format!("\"{}\"", name.replace('"', "\"\"")))
}

// Public schema, exact name.
fn regclass(table: &str) -> Result<String, String> {
    Ok(format!("{}.{}", ident(PGWEB_SCHEMA)?, ident(table)?))
}

fn is_latest_first(pk: Option<&str>, pk_type: &str) -> bool {
    pk == Some("id") && ["smallint", "integer", "bigint", "serial"].iter().any(|kind| pk_type.to_lowercase().contains(kind))
}

// "" when absent.
fn text<'a>(body: &'a Value, key: &str) -> &'a str {
    body.get(key).and_then(Value::as_str).unwrap_or_default()
}

// Page sends true/false or 1/0.
fn flag_or(body: &Value, key: &str, default: bool) -> bool {
    match body.get(key) {
        None | Some(Value::Null) => default,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64() != Some(0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(_) => true,
    }
}

fn flag(body: &Value, key: &str) -> bool {
    flag_or(body, key, false)
}

// Number as digits, text as is: Postgres converts.
fn value_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().expect("no code panics while holding this lock")
}

// Over the limit, cancelled on the server too.
async fn timed<T>(cancel: CancelToken, seconds: u64, work: impl std::future::Future<Output = Result<T, String>>) -> Result<T, String> {
    match tokio::time::timeout(Duration::from_secs(seconds), work).await {
        Ok(result) => result,
        Err(_) => {
            let _ = cancel.cancel_query(crate::postgres::tls()).await;
            Err(format!("the query was stopped after {seconds} seconds"))
        }
    }
}

// Password hidden.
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

// Postgres's own message, without the driver's wrapping.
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

    fn refused(address: &str, pairs: &[(&'static str, &'static str)]) -> (u16, String) {
        let failure = request_check(&Pgweb::new(3000), address.parse().unwrap(), &headers(pairs)).expect_err("the request is refused");
        (failure.0.as_u16(), failure.1)
    }

    const GOOD: [(&str, &str); 2] = [("host", "localhost:8000"), ("content-type", "application/json")];

    #[test]
    fn local_request_from_the_page_is_accepted() {
        assert!(request_check(&Pgweb::new(3000), "127.0.0.1:5000".parse().unwrap(), &headers(&GOOD)).is_ok());
        assert!(request_check(&Pgweb::new(3000), "[::1]:5000".parse().unwrap(), &headers(&[("host", "[::1]:8000"), ("content-type", "application/json; charset=utf-8"), ("origin", "http://[::1]:8000")])).is_ok());
    }

    #[test]
    fn every_other_request_is_refused() {
        // not local, however detected: one answer, with the server's port
        let local_only = (403, "PgWeb is a developer tool: it works only on your own machine. Open it at http://localhost:3000/page/pgweb on the machine that runs the server.".to_string());
        assert_eq!(refused("127.0.0.1:5000", &[GOOD[0], GOOD[1], ("x-forwarded-for", "1.2.3.4")]), local_only);
        assert_eq!(refused("10.0.0.5:5000", &GOOD), local_only);
        assert_eq!(refused("127.0.0.1:5000", &[("host", "evil.example:8000"), GOOD[1]]), local_only);
        assert_eq!(Pgweb::new(3000).local_only().1, local_only.1);
        // the page recognizes it by its first sentence and shows it alone
        assert!(PAGE.contains(&format!("'{PGWEB_LOCAL_ONLY}'")));
        assert_eq!(refused("127.0.0.1:5000", &[GOOD[0], GOOD[1], ("origin", "http://evil.example")]), (403, "pgweb only accepts requests from its own page".to_string()));
        assert_eq!(refused("127.0.0.1:5000", &[GOOD[0], ("content-type", "text/plain")]).0, 415);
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
