// PgWeb: a database tool beside Electron. Its page (`static/pgweb.html`) sends one `action` at a
// time to POST /pgweb (the route is in `router/mod.rs`). It connects to any Postgres URL typed in
// the page, so it answers only this machine, whatever the settings say; to switch it off, set its
// route's `is_active` to false in `api.json`. This file holds the connection, the actions that
// list what the database holds, and what the others share; the table grid is in `pgweb/grid.rs`,
// the SQL console in `pgweb/console.rs`, its downloads in `pgweb/download.rs`, the health and
// server screens in `pgweb/health.rs`, and `function/encode.rs` writes the rows.

mod console;
mod download;
mod grid;
mod health;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, LazyLock, Mutex};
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

// The catalog and detail queries: what PgWeb lists of a database, and the details of one object.
static SQL: LazyLock<Value> = LazyLock::new(|| serde_json::from_str(include_str!("pgweb/sql.json")).expect("pgweb/sql.json is valid JSON"));

// The one database PgWeb is connected to; connecting again replaces it.
pub struct Pgweb {
    connection: RwLock<Option<Arc<Connection>>>,
    // the port the server listens on: where its page is opened on this machine
    port: u16,
}

struct Connection {
    pool: Pool,
    // every connection of this pool is read-only: read-only mode needs no transaction
    pool_read: Pool,
    // the URL with its password hidden, shown in the page
    connection_url: String,
    // what is known of each table once it was opened
    tables: Mutex<HashMap<String, Table>>,
    // the queries running now, by the id the page gave them, so the page can stop one
    running: Mutex<HashMap<String, CancelToken>>,
}

#[derive(Clone, PartialEq)]
struct Table {
    // the single-column primary key, if the table has one
    pk: Option<String>,
    // a table keyed by a whole-number `id` opens newest first
    is_latest_first: bool,
    // every column and its type, in order; None until the table was opened
    types: Option<Vec<(String, String)>>,
}

impl Pgweb {
    pub fn new(port: u16) -> Pgweb {
        Pgweb { connection: RwLock::new(None), port }
    }

    // The one answer wherever PgWeb is not reached on the machine that runs the server (the
    // server stands behind a proxy, the request came through one, from another address or under
    // another host name): what it is, and where it is opened. Its page shows this line alone.
    pub fn local_only(&self) -> Failure {
        Failure::new(StatusCode::FORBIDDEN, format!("{PGWEB_LOCAL_ONLY} {}", PGWEB_LOCAL_ONLY_OPEN.replace("{port}", &self.port.to_string())))
    }
}

// One action: `name`, with the other keys of the body as they were sent. A failure answers 400
// with the raw message, which a SQL console needs.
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
    // The connection is taken out of the lock, so a long query never holds up connecting again.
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
        // a download is not a JSON answer: it is sent as it is
        "stream" => return download::stream(connection, body).await.map_err(bad_request),
        name => Err(format!("invalid action: {name}")),
    };
    Ok(ok_raw(message.map_err(bad_request)?))
}

// PgWeb runs on any database it can reach, so each check closes a different hole: a proxy or
// tunnel makes internet traffic look local, and a website open in the developer's browser can
// send requests to localhost.
fn request_check(pgweb: &Pgweb, address: SocketAddr, headers: &HeaderMap) -> Result<(), Failure> {
    let header_text = |name: header::HeaderName| headers.get(name).and_then(|value| value.to_str().ok()).unwrap_or_default().to_lowercase();
    if PGWEB_PROXY_HEADER.iter().any(|name| headers.contains_key(*name)) {
        return Err(pgweb.local_only());
    }
    if !address.ip().to_canonical().is_loopback() {
        return Err(pgweb.local_only());
    }
    // A site whose name was pointed at 127.0.0.1 (DNS rebinding) sends its own name as the host.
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
    // Reading the table list is also the proof that the URL works.
    let message = schema(&connection).await?;
    *pgweb.connection.write().await = Some(Arc::new(connection));
    Ok(message)
}

// Database name, server version and the tree of the public schema (tables, views, materialized
// views that no extension owns), in one query. Each table's key is remembered, so opening a table
// can read its columns and its rows at the same time.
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
        // No table at all: the one row only carries the database name.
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

// The database's properties, and the counts and sizes of what the public schema holds, split into
// the user's own objects and those an extension owns. Postgres builds the JSON; the four sums are
// sent as text because they are `numeric`, which a browser would round.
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

// One list of the public schema (tables, columns, indexes, functions, ...), asked for when its
// tab is opened; its columns come from the query itself.
async fn catalog(connection: &Connection, kind: &str) -> Result<Vec<u8>, String> {
    let entry = SQL["catalog"].get(kind).ok_or_else(|| format!("invalid catalog: {kind}"))?;
    // Each argument as the query takes it: text, a list of text, true or false, or NULL.
    let arguments: Vec<Box<dyn ToSql + Sync + Send>> = entry["args"]
        .as_array()
        .expect("args is a list")
        .iter()
        .map(|argument| -> Box<dyn ToSql + Sync + Send> {
            match argument {
                Value::String(text) => Box::new(text.clone()),
                Value::Bool(flag) => Box::new(*flag),
                Value::Array(list) => Box::new(list.iter().filter_map(Value::as_str).map(str::to_string).collect::<Vec<String>>()),
                _ => Box::new(None::<String>),
            }
        })
        .collect();
    let parameters: Vec<&(dyn ToSql + Sync)> = arguments.iter().map(|argument| argument.as_ref() as &(dyn ToSql + Sync)).collect();
    let client = connection.pool.get().await.map_err(pool_error)?;
    let (names, rows) = objects_raw(&client, &sql_adapted(entry["sql"].as_str().expect("sql is text"), false), &parameters).await?;
    let mut out = b"{\"columns\":".to_vec();
    out.extend_from_slice(json!(names).to_string().as_bytes());
    out.extend_from_slice(b",\"rows\":");
    out.extend_from_slice(&rows);
    out.push(b'}');
    Ok(out)
}

// One part of a table's details (overview, indexes, constraints, DDL, ...), asked for when opened.
async fn detail(connection: &Connection, table: &str, part: &str) -> Result<Vec<u8>, String> {
    if table.is_empty() {
        return Err("table is required".to_string());
    }
    let entry = SQL["detail"].get(part).ok_or_else(|| format!("invalid part: {part}"))?;
    let is_by_name = entry["is_by_name"].as_bool().expect("is_by_name is true or false");
    let sql = sql_adapted(entry["sql"].as_str().expect("sql is text"), is_by_name);
    let (schema_name, table_name, table_regclass) = (PGWEB_SCHEMA.to_string(), table.to_string(), regclass(table)?);
    let parameters: Vec<&(dyn ToSql + Sync)> = if is_by_name { vec![&schema_name, &table_name] } else { vec![&table_regclass] };
    let client = connection.pool.get().await.map_err(pool_error)?;
    let (_, rows) = objects_raw(&client, &sql, &parameters).await?;
    let mut out = b"{\"rows\":".to_vec();
    out.extend_from_slice(&rows);
    out.push(b'}');
    Ok(out)
}

// Atom's driver sends a table name or a schema name as text whatever the query expects; this one
// sends each argument in the type the query asks for, so the query is made to ask for text.
fn sql_adapted(sql: &str, is_by_name: bool) -> String {
    let sql = sql.replace("$1::regclass", "$1::text::regclass");
    if is_by_name { sql.replace("= $1", "= $1::text").replace("= $2", "= $2::text") } else { sql }
}

// What the files of PgWeb share.

// A prepared statement whose every column the writer can write, and the names of its columns.
struct Readable {
    statement: Statement,
    writer: Writer,
    names: Vec<String>,
}

// Prepares `sql`. When a column has a type the writer does not know (an interval, a range, a
// geometry, ...), the statement is prepared again with those columns cast to text, so any result
// can be shown. Preparing runs nothing. The statement is kept on its connection, so the same SQL
// run again costs one trip to the database, not two: for PgWeb's own SQL, which is a small set.
async fn readable<C: GenericClient>(client: &C, sql: &str) -> Result<Readable, tokio_postgres::Error> {
    readable_with(client, sql, true).await
}

// The same for SQL someone typed: prepared for this one run and then forgotten.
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

// Runs one of PgWeb's own queries, its statement kept on the connection.
async fn query_kept<C: GenericClient>(client: &C, sql: &str, parameters: &[&(dyn ToSql + Sync)]) -> Result<Vec<Row>, tokio_postgres::Error> {
    client.query(&client.prepare_cached(sql).await?, parameters).await
}

// The rows of a query as a JSON list of objects, as bytes, with the column names.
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

// The same, as values, for a small result this file goes on to read.
async fn objects<C: GenericClient>(client: &C, sql: &str, parameters: &[&(dyn ToSql + Sync)]) -> Result<Vec<Value>, String> {
    let (_, rows) = objects_raw(client, sql, parameters).await?;
    serde_json::from_slice(&rows).map_err(|error| format!("a row could not be read: {error}"))
}

fn first(mut rows: Vec<Value>) -> Value {
    if rows.is_empty() { Value::Null } else { rows.swap_remove(0) }
}

// A name as SQL takes it, quoted: any name a table or column can have, with a quote doubled.
fn ident(name: &str) -> Result<String, String> {
    if name.is_empty() || name.contains('\0') {
        return Err(format!("invalid identifier: {name:?}"));
    }
    Ok(format!("\"{}\"", name.replace('"', "\"\"")))
}

// A table of the public schema, named exactly.
fn regclass(table: &str) -> Result<String, String> {
    Ok(format!("{}.{}", ident(PGWEB_SCHEMA)?, ident(table)?))
}

fn is_latest_first(pk: Option<&str>, pk_type: &str) -> bool {
    pk == Some("id") && ["smallint", "integer", "bigint", "serial"].iter().any(|kind| pk_type.to_lowercase().contains(kind))
}

// A text value of the request, or "" when it is absent.
fn text<'a>(body: &'a Value, key: &str) -> &'a str {
    body.get(key).and_then(Value::as_str).unwrap_or_default()
}

// A yes/no value of the request. The page sends true/false or 1/0; an absent one is `default`.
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

// A value of the request as the text Postgres will convert: a number as its digits, text as it is.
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

// Runs a query with a time limit; over it, the query is stopped on the server too.
async fn timed<T>(cancel: CancelToken, seconds: u64, work: impl std::future::Future<Output = Result<T, String>>) -> Result<T, String> {
    match tokio::time::timeout(Duration::from_secs(seconds), work).await {
        Ok(result) => result,
        Err(_) => {
            let _ = cancel.cancel_query(crate::postgres::tls()).await;
            Err(format!("the query was stopped after {seconds} seconds"))
        }
    }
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
        // not on the machine that runs the server, however that shows: one answer, with the server's port
        let local_only = (403, "PgWeb is a developer tool: it works only on your own machine. Open it at http://localhost:3000/page/pgweb on the machine that runs the server.".to_string());
        assert_eq!(refused("127.0.0.1:5000", &[GOOD[0], GOOD[1], ("x-forwarded-for", "1.2.3.4")]), local_only);
        assert_eq!(refused("10.0.0.5:5000", &GOOD), local_only);
        assert_eq!(refused("127.0.0.1:5000", &[("host", "evil.example:8000"), GOOD[1]]), local_only);
        assert_eq!(Pgweb::new(3000).local_only().1, local_only.1);
        // the page knows the answer by its first sentence, and then shows it alone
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
