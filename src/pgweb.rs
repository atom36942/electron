// `electron pgweb`: PgWeb, a page for the developer on this machine to browse, edit and query a Postgres database. Never in the deployed server.
// Its own listener on 127.0.0.1 only; every path is under a random per-run token (`/<token>/` the page, `/<token>/api` one action per POST),
// so no other site in the browser and no other user of the machine reaches it; what the page saves is in a 0600 file (`pgweb/stored.rs`), never the browser's storage. Opens the project's database at start; the page connects to any URL typed.
// Here: the command, the listener, connection, listing actions, shared helpers. Grid `pgweb/grid.rs`, console `pgweb/console.rs`,
// downloads `pgweb/download.rs`, health/server `pgweb/health.rs`, catalog SQL `pgweb/sql.rs`, saved connections and history `pgweb/stored.rs`; rows written by `function/encode.rs`.

mod console;
mod download;
mod edit;
mod grid;
mod health;
mod mounted;
mod sql;
mod stored;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use argon2::password_hash::rand_core::{OsRng, RngCore};
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use deadpool_postgres::{GenericClient, Pool};
use serde_json::{json, Map, Value};
use tokio::sync::RwLock;
use tokio_postgres::types::ToSql;
use tokio_postgres::{CancelToken, Client, Row, Statement};

use crate::command::{say, stop};
use crate::constant::{HTML_KIND, JSON_KIND, PAGE_CONTENT_POLICY, PGWEB_API_PATH, PGWEB_BIND_ADDRESS, PGWEB_POOL_SIZE_MAX, PGWEB_POOL_WARM, PGWEB_PORT, PGWEB_SCHEMA, PGWEB_TOKEN_BYTES, PGWEB_VERSION_MARK};
use crate::function::encode::{self, Style, Writer};
use crate::test::encoded;
use crate::postgres;
use crate::router::response::Kept;

pub const PAGE: &str = include_str!("../static/pgweb.html");
pub const PAGE_NAME: &str = "pgweb";
pub use mounted::mounted;
// the page's URL changes with each run's token, so a browser keeps it for good
const PAGE_CACHE: &str = "private, max-age=31536000, immutable";

struct Pgweb {
    token: String,
    page: Kept,
    // one connected database; connecting again replaces it
    connection: RwLock<Option<Arc<Connection>>>,
    // one write of the saved file at a time
    stored: tokio::sync::Mutex<()>,
}

struct Connection {
    // PgWeb's own SQL: grid, lists, health
    pool: Pool,
    // the console's one session (psql's model): what it sets (search_path, SET ROLE, temp tables) stays there, never on the pool
    console: Arc<tokio::sync::Mutex<Client>>,
    dsn: String,
    // password hidden, shown in the page
    connection_url: String,
    tables: Mutex<HashMap<String, Table>>,
    // the console's query now running, by the page's id, so the page can cancel it
    running: Mutex<Option<(String, CancelToken)>>,
}

#[derive(Clone, PartialEq)]
struct Table {
    // single-column only
    pk: Option<String>,
    // whole-number `id` key: opens newest first
    is_latest_first: bool,
    // None until opened
    types: Option<Vec<Typed>>,
}

// a column as values are cast to it (`sql::cast_type`)
#[derive(Clone, PartialEq)]
struct Typed {
    name: String,
    cast: String,
    is_nullable: bool,
}

impl Connection {
    // reopened when lost (the server restarted): what it had set is gone, as in psql
    async fn console(&self) -> Result<tokio::sync::OwnedMutexGuard<Client>, String> {
        let mut client = self.console.clone().lock_owned().await;
        if client.is_closed() {
            *client = console_open(&self.dsn).await?;
        }
        Ok(client)
    }
}

pub async fn run(port: Option<u16>) {
    let postgres_url = crate::load::postgres_url().unwrap_or_else(|problems| stop(&problems));
    let listener = listen(port).await.unwrap_or_else(|problem| stop(&[problem]));
    let port = listener.local_addr().map(|address| address.port()).unwrap_or_else(|error| stop(&[format!("the port cannot be read: {error}")]));
    let mut random = [0u8; PGWEB_TOKEN_BYTES];
    OsRng.fill_bytes(&mut random);
    let token: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let page = Kept::new(PAGE.replace(PGWEB_VERSION_MARK, env!("CARGO_PKG_VERSION")), HTML_KIND);
    let pgweb = Arc::new(Pgweb { token, page, connection: RwLock::new(None), stored: tokio::sync::Mutex::new(()) });
    let key = crate::load::KEY_POSTGRES_URL;
    match postgres_url {
        Some(url) => match connect(&pgweb, &url).await {
            Ok(_) => say(&format!("pgweb: the database of {key} is open")),
            Err(error) => say(&format!("pgweb: {key} cannot be opened ({error}): connect to a database in the page")),
        },
        None => say(&format!("pgweb: no {key} (.env or the environment): connect to a database in the page")),
    }
    say(&format!("pgweb: open http://{PGWEB_BIND_ADDRESS}:{port}/{}/ on this machine; Ctrl+C stops it", pgweb.token));
    let router = axum::Router::new().fallback(answer).with_state(pgweb);
    crate::start::serve(listener, router, crate::start::stop_asked(), || say("pgweb: stopping")).await;
}

// `--port`, else PGWEB_PORT, else any free one
async fn listen(port: Option<u16>) -> Result<tokio::net::TcpListener, String> {
    if let Some(port) = port {
        return tokio::net::TcpListener::bind((PGWEB_BIND_ADDRESS, port)).await.map_err(|error| format!("port {port} cannot be opened: {error}"));
    }
    match tokio::net::TcpListener::bind((PGWEB_BIND_ADDRESS, PGWEB_PORT)).await {
        Ok(listener) => Ok(listener),
        Err(_) => tokio::net::TcpListener::bind((PGWEB_BIND_ADDRESS, 0)).await.map_err(|error| format!("no port can be opened: {error}")),
    }
}

// every request: its path's first part is the token, else refused; then the page or one action
async fn answer(State(pgweb): State<Arc<Pgweb>>, method: Method, uri: Uri, headers: HeaderMap, body: Bytes) -> Response {
    let rest = uri.path().strip_prefix('/').and_then(|path| {
        let (given, rest) = path.split_once('/').unwrap_or((path, ""));
        is_token(given, &pgweb.token).then_some(rest)
    });
    match (rest, &method) {
        (None, _) => refused(StatusCode::FORBIDDEN, "pgweb answers only under the address it printed, with its token".to_string()),
        (Some(""), &Method::GET) => {
            let mut page = pgweb.page.answer(&headers);
            page.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static(PAGE_CACHE));
            page.headers_mut().insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(PAGE_CONTENT_POLICY));
            page
        }
        (Some(PGWEB_API_PATH), &Method::POST) => match serde_json::from_slice::<Value>(&body) {
            Ok(body @ Value::Object(_)) => match action(&pgweb, text(&body, "action"), &body).await {
                Ok(response) => response,
                // the raw message: the console shows Postgres's own
                Err(message) => refused(StatusCode::BAD_REQUEST, message),
            },
            _ => refused(StatusCode::BAD_REQUEST, "the body must be a JSON object".to_string()),
        },
        (Some(_), _) => refused(StatusCode::NOT_FOUND, "pgweb has its page and its api, nothing else".to_string()),
    }
}

// in constant time: how much of a wrong token matched never shows
fn is_token(given: &str, token: &str) -> bool {
    given.len() == token.len() && given.bytes().zip(token.bytes()).fold(0, |difference, (left, right)| difference | (left ^ right)) == 0
}

fn ok(message: Vec<u8>) -> Response {
    let mut body = Vec::with_capacity(message.len() + 32);
    body.extend_from_slice(b"{\"status\":1,\"message\":");
    body.extend_from_slice(&message);
    body.push(b'}');
    ([(header::CONTENT_TYPE, JSON_KIND), (header::CACHE_CONTROL, "no-store")], body).into_response()
}

fn refused(code: StatusCode, message: String) -> Response {
    (code, [(header::CONTENT_TYPE, JSON_KIND), (header::CACHE_CONTROL, "no-store")], json!({"status": 0, "message": message}).to_string()).into_response()
}

async fn action(pgweb: &Pgweb, name: &str, body: &Value) -> Result<Response, String> {
    match name {
        "" => return Err("'action' is required".to_string()),
        "connect" => return connect(pgweb, text(body, "dsn")).await.map(ok),
        "disconnect" => {
            *pgweb.connection.write().await = None;
            return Ok(ok(b"{}".to_vec()));
        }
        "stored" => return stored::read(&stored::path()?).map(|map| ok(Value::Object(map).to_string().into_bytes())),
        "store" => {
            let _writing = pgweb.stored.lock().await;
            let value = body.get("value").cloned().unwrap_or(Value::Null);
            return stored::write(&stored::path()?, text(body, "key"), value).map(|()| ok(b"{}".to_vec()));
        }
        _ => {}
    }
    // cloned out of the lock: a long query never blocks reconnecting
    let connection = pgweb.connection.read().await.clone().ok_or_else(|| "not_connected".to_string())?;
    let message = match name {
        "schema" => schema(&connection).await,
        "info" => info(&connection).await,
        "catalog" => catalog(&connection, text(body, "kind")).await,
        "detail" => detail(&connection, text(body, "table"), text(body, "part")).await,
        "health" => health::health(&connection).await,
        "server" => health::server(&connection).await,
        "rows" => grid::rows(&connection, body).await,
        "count" => grid::count(&connection, body).await,
        "row" => grid::row(&connection, body).await,
        "update_cell" => edit::cell_update(&connection, body).await,
        "insert_row" => edit::row_insert(&connection, body).await,
        "delete_row" => edit::row_delete(&connection, body).await,
        "query" => console::query(&connection, body).await,
        "cancel" => console::cancel(&connection, body).await,
        // a download is streamed, not JSON
        "stream" => return download::stream(&connection, body).await,
        name => Err(format!("invalid action: {name}")),
    };
    message.map(ok)
}

async fn console_open(dsn: &str) -> Result<Client, String> {
    let (client, connection) = postgres::config(dsn, false, false)?.connect(postgres::tls()).await.map_err(query_error)?;
    tokio::spawn(connection);
    Ok(client)
}

async fn connect(pgweb: &Pgweb, dsn: &str) -> Result<Vec<u8>, String> {
    if dsn.is_empty() {
        return Err("dsn is required".to_string());
    }
    let pool = postgres::pool_create(dsn, false, PGWEB_POOL_SIZE_MAX, false)?;
    // the console's session and the pool's first connections open together, so the first table opens without connecting
    let warm = async { futures_util::future::try_join_all((0..PGWEB_POOL_WARM).map(|_| pool.get())).await.map(drop).map_err(pool_error) };
    let (client, ()) = tokio::try_join!(console_open(dsn), warm)?;
    let connection = Connection { pool, console: Arc::new(tokio::sync::Mutex::new(client)), dsn: dsn.to_string(), connection_url: dsn_safe(dsn), tables: Mutex::new(HashMap::new()), running: Mutex::new(None) };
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
    let client = connection.pool.get().await.map_err(pool_error)?;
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
    message["connection_url"] = json!(connection.connection_url);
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
// Kept on the connection (one trip on rerun): PgWeb's own SQL.
async fn readable<C: GenericClient>(client: &C, sql: &str) -> Result<Readable, tokio_postgres::Error> {
    let statement = client.prepare_cached(sql).await?;
    match cast(&statement, sql) {
        None => Ok(made(statement, None)),
        Some(cast) => Ok(made(client.prepare_cached(&cast).await?, Some(names(&statement)))),
    }
}

// Typed SQL, on the console's session: prepared for one run, not kept.
async fn readable_once(client: &Client, sql: &str) -> Result<Readable, tokio_postgres::Error> {
    let statement = client.prepare(sql).await?;
    match cast(&statement, sql) {
        None => Ok(made(statement, None)),
        Some(cast) => Ok(made(client.prepare(&cast).await?, Some(names(&statement)))),
    }
}

fn names(statement: &Statement) -> Vec<String> {
    statement.columns().iter().map(|column| column.name().to_string()).collect()
}

// None: every column is written as it is. By position: a result may repeat a name.
fn cast(statement: &Statement, sql: &str) -> Option<String> {
    if Writer::new(statement.columns(), Style::Page).is_some() {
        return None;
    }
    let aliases: Vec<String> = (0..statement.columns().len()).map(|index| format!("\"c{index}\"")).collect();
    let selected: Vec<String> = statement.columns().iter().zip(&aliases).map(|(column, alias)| if encode::is_known(column.type_()) { alias.clone() } else { format!("{alias}::text") }).collect();
    Some(format!("WITH pgweb_cast({}) AS ({}\n) SELECT {} FROM pgweb_cast", aliases.join(", "), sql.trim().trim_end_matches(';'), selected.join(", ")))
}

// `names`: a cast statement's own (its aliases) replaced by the SQL's
fn made(statement: Statement, names: Option<Vec<String>>) -> Readable {
    let writer = Writer::new(statement.columns(), Style::Page).expect("every column is a known type or text");
    Readable { names: names.unwrap_or_else(|| self::names(&statement)), statement, writer }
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
            let _ = cancel.cancel_query(postgres::tls()).await;
            Err(format!("the query was stopped after {seconds} seconds"))
        }
    }
}

// Rebuilt from what tokio-postgres reads (user, hosts, ports, database, options, application name, sslmode), so a password never shows however it
// was written (a `/` in it, a percent-encoded `password` key): `user:***@` when there is one. Not a URL (key=value form): not shown.
fn dsn_safe(dsn: &str) -> String {
    let unavailable = || "connection URL unavailable".to_string();
    if !dsn.contains("://") {
        return unavailable();
    }
    let Ok(config) = dsn.parse::<tokio_postgres::Config>() else { return unavailable() };
    let user = config.get_user().map_or(String::new(), |user| format!("{}{}@", encoded(user), if config.get_password().is_some() { ":***" } else { "" }));
    let ports = config.get_ports();
    let mut parameters: Vec<String> = Vec::new();
    let mut hosts: Vec<String> = Vec::new();
    for (index, host) in config.get_hosts().iter().enumerate() {
        let port = ports.get(index).or_else(|| ports.first().filter(|_| ports.len() == 1)).map_or(String::new(), |port| format!(":{port}"));
        match host {
            tokio_postgres::config::Host::Tcp(name) => hosts.push(format!("{}{port}", if name.contains(':') { format!("[{name}]") } else { encoded(name) })),
            #[cfg(unix)]
            tokio_postgres::config::Host::Unix(path) => parameters.push(format!("host={}", encoded(&path.to_string_lossy()))),
        }
    }
    let ssl_mode = match config.get_ssl_mode() {
        tokio_postgres::config::SslMode::Disable => Some("disable"),
        tokio_postgres::config::SslMode::Require => Some("require"),
        _ => None,
    };
    let named = [("sslmode", ssl_mode), ("options", config.get_options()), ("application_name", config.get_application_name())];
    parameters.extend(named.iter().filter_map(|(key, value)| value.map(|value| format!("{key}={}", encoded(value)))));
    let database = config.get_dbname().map_or(String::new(), |database| format!("/{}", encoded(database)));
    let parameters = if parameters.is_empty() { String::new() } else { format!("?{}", parameters.join("&")) };
    format!("postgresql://{user}{}{database}{parameters}", hosts.join(","))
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

    #[test]
    fn only_the_token_opens_it() {
        assert!(is_token("0a1b", "0a1b"));
        assert!(!is_token("0a1c", "0a1b") && !is_token("0a1", "0a1b") && !is_token("", "0a1b"));
    }

    #[test]
    fn password_is_hidden_in_the_shown_url() {
        assert_eq!(dsn_safe("postgres://user:secret@host:5432/db?sslmode=require"), "postgresql://user:***@host:5432/db?sslmode=require");
        assert_eq!(dsn_safe("postgres://user@host/db"), "postgresql://user@host:5432/db");
        assert_eq!(dsn_safe("postgres://host/db"), "postgresql://host:5432/db");
        // as a parameter too, percent-encoded or not, as tokio-postgres reads it (a URL it cannot read never connected)
        assert_eq!(dsn_safe("postgres://u@host/db?password=secret&sslmode=require"), "postgresql://u:***@host:5432/db?sslmode=require");
        assert_eq!(dsn_safe("postgresql://u@host/db?p%61ssword=secret"), "postgresql://u:***@host:5432/db");
        // a `/` or `@` in the password never shows a part of it
        for dsn in ["postgres://user:se/cret@host/db", "postgres://user:p@ss@host/db", "postgres://user:se%2Fcret@host/db"] {
            let shown = dsn_safe(dsn);
            assert!(!shown.contains("cret") && !shown.contains("ss@"), "{dsn} shows {shown}");
        }
        assert_eq!(dsn_safe("postgres://u@h1:5432,h2:5433/db?application_name=a%20b"), "postgresql://u@h1:5432,h2:5433/db?application_name=a%20b");
        assert_eq!(dsn_safe("host=x password=secret"), "connection URL unavailable");
    }

    #[test]
    fn the_page_carries_the_version_mark() {
        assert!(PAGE.contains(PGWEB_VERSION_MARK));
    }
}
