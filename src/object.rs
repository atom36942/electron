// Writing the rows of a table through the object routes: the table and its columns are the
// route's entry in `access.json`. Nothing here knows about a particular table; `users` and the
// log are never written here (startup refuses them under these routes).

use std::collections::HashMap;

use axum::http::StatusCode;
use tokio_postgres::error::SqlState;
use tokio_postgres::types::ToSql;

use crate::access::Access;
use crate::constant::{CREATOR_COLUMN, OBJECT_DELETE_ID_MAX, SYSTEM_COLUMN, UPDATER_COLUMN};
use crate::input::{Body, Field, Input, Kind};
use crate::response::Failure;
use crate::schema::Schema;
use crate::AppState;

// A table as a write route takes it, made once at startup.
pub struct Writable {
    // the body: every column of the table but the ones Electron fills itself and the blocked
    // ones; for an update also the table's key, which says which row
    input: Input,
    // the row answered, as the tier reads the table
    row: String,
    // the table's key and its datatype, where the route changes or removes a row that is there
    key: Option<String>,
    key_datatype: String,
    // the columns that make a row the caller's on a /my route, the one used by default first
    owner: Vec<String>,
    // the table has `created_by_id`, `updated_by_id`: set to the caller, where there is one
    is_creator_set: bool,
    is_updater_set: bool,
}

// The tables each write route takes, by the route's key, then by the table's name.
pub type Writables = HashMap<&'static str, HashMap<String, Writable>>;

// `routes`: each write route with the read route of its tier (whose blocked columns the answer
// leaves out; a table the tier does not read answers only its key) and whether it changes a row
// that is there, named by the table's key.
pub fn writables(access: &Access, schema: &Schema, routes: &[(&'static str, &'static str, bool)]) -> Writables {
    let mut all = Writables::new();
    for (route, read, is_keyed) in routes {
        let mut tables = HashMap::new();
        for (name, rule) in access.get(*route).into_iter().flatten() {
            let Some(table) = schema.table.get(name.as_str()) else { continue };
            let key = match table.primary_key.as_slice() {
                [key] if *is_keyed => Some(key.clone()),
                _ => None,
            };
            // kept for as long as the server runs, like the routes themselves
            let field = |name: &str, datatype: &str, is_required: bool| Field { name: Box::leak(name.to_string().into_boxed_str()), kind: Kind::of(datatype), is_required, default: None };
            let mut fields: Vec<Field> = table.column.iter().filter(|column| key.as_ref() == Some(&column.name)).map(|column| field(&column.name, &column.datatype, true)).collect();
            fields.extend(table.column.iter().filter(|column| !SYSTEM_COLUMN.contains(&column.name.as_str()) && !rule.blocked_column.contains(&column.name) && key.as_ref() != Some(&column.name)).map(|column| field(&column.name, &column.datatype, false)));
            let hidden: Vec<String> = match access.get(*read).and_then(|entry| entry.get(name)) {
                Some(readable) => readable.blocked_column.clone(),
                None => table.column.iter().map(|column| column.name.clone()).filter(|column| !table.primary_key.contains(column)).collect(),
            };
            let hidden: Vec<String> = hidden.iter().map(|column| format!("'{}'", column.replace('\'', "''"))).collect();
            let has = |name: &str| table.column.iter().any(|column| column.name == name && column.datatype == "bigint");
            tables.insert(
                name.clone(),
                Writable {
                    input: Input { path: &[], query: &[], body: Some(Body { field: Box::leak(fields.into_boxed_slice()), is_open: false }), is_bearer: false },
                    row: format!("(to_jsonb(t) - ARRAY[{}]::text[])::text", hidden.join(", ")),
                    key_datatype: key.as_ref().and_then(|key| table.column.iter().find(|column| &column.name == key)).map(|column| column.datatype.clone()).unwrap_or_default(),
                    key,
                    owner: rule.owner_column.clone().unwrap_or_default(),
                    is_creator_set: has(CREATOR_COLUMN),
                    is_updater_set: has(UPDATER_COLUMN),
                },
            );
        }
        all.insert(*route, tables);
    }
    all
}

// The column that says a row is the caller's on a /my route: the one the caller names (`owner`),
// or the first of the table's `owner_column`.
pub fn owner_of<'a>(listed: &'a [String], named: Option<&str>) -> Result<&'a str, Failure> {
    match named {
        None => listed.first().map(String::as_str).ok_or_else(|| Failure::new(StatusCode::BAD_REQUEST, "the table has no owner column")),
        Some(named) => listed.iter().find(|column| *column == named).map(String::as_str).ok_or_else(|| Failure::new(StatusCode::BAD_REQUEST, format!("owner is one of {}", listed.join(", ")))),
    }
}

// What Postgres refused, in the caller's words: a rule of `schema.json` names itself.
fn refused(error: tokio_postgres::Error) -> Failure {
    match error.as_db_error() {
        Some(database) if database.code() == &SqlState::UNIQUE_VIOLATION => Failure::new(StatusCode::CONFLICT, format!("already exists: {}", database.constraint().unwrap_or("a unique rule"))),
        Some(database) if database.code() == &SqlState::CHECK_VIOLATION => Failure::new(StatusCode::BAD_REQUEST, format!("check failed: {}", database.constraint().unwrap_or("unknown"))),
        Some(database) if database.code() == &SqlState::NOT_NULL_VIOLATION => Failure::new(StatusCode::BAD_REQUEST, format!("'{}' cannot be null", database.column().unwrap_or("a column"))),
        // a value Postgres cannot turn into the column's type: its own words say which and why
        Some(database) if database.code().code().starts_with("22") => Failure::new(StatusCode::BAD_REQUEST, database.message().to_string()),
        _ => {
            eprintln!("electron: object: {error}");
            Failure::new(StatusCode::INTERNAL_SERVER_ERROR, "something went wrong")
        }
    }
}

fn refuse(message: impl Into<String>) -> Failure {
    Failure::new(StatusCode::BAD_REQUEST, message.into())
}

fn writable<'a>(app: &'a AppState, route: &str, table: &str, action: &str) -> Result<&'a Writable, Failure> {
    if app.config.config_is_read_only {
        return Err(Failure::new(StatusCode::FORBIDDEN, "nothing is written here (config_is_read_only)"));
    }
    app.write.get(route).and_then(|tables| tables.get(table)).ok_or_else(|| refuse(format!("table '{table}' cannot be {action}")))
}

async fn client(app: &AppState) -> Result<deadpool_postgres::Object, Failure> {
    app.pool.get().await.map_err(|error| {
        eprintln!("electron: object: {error}");
        Failure::new(StatusCode::SERVICE_UNAVAILABLE, "postgres cannot be reached")
    })
}

// One new row: the columns the body gave, each turned into its column's type by Postgres; a
// column not sent takes its default. `caller`: who creates it, where the route has a token.
// Answers the row as the tier reads the table.
pub async fn create(app: &AppState, route: &str, table: &str, body: &str, caller: Option<i64>) -> Result<Vec<u8>, Failure> {
    let writable = writable(app, route, table, "created in")?;
    let given = writable.input.read(body)?.object("");
    if given.is_empty() {
        return Err(refuse("send at least one column"));
    }
    let mut columns: Vec<String> = given.keys().map(|column| format!("\"{column}\"")).collect();
    let mut values: Vec<String> = given.keys().map(|column| format!("r.\"{column}\"")).collect();
    if writable.is_creator_set {
        columns.push(format!("\"{CREATOR_COLUMN}\""));
        values.push("$2::bigint".to_string());
    }
    let statement = format!("INSERT INTO \"{table}\" AS t ({}) SELECT {} FROM jsonb_populate_record(NULL::\"{table}\", $1::text::jsonb) r RETURNING {}", columns.join(", "), values.join(", "), writable.row);
    let client = client(app).await?;
    let body = serde_json::Value::Object(given).to_string();
    // not kept: each set of columns sent is its own statement, and a connection would collect them
    let row = if writable.is_creator_set { client.query_one(&statement, &[&body, &caller]).await } else { client.query_one(&statement, &[&body]).await }.map_err(refused)?;
    Ok(row.get::<_, String>(0).into_bytes())
}

// A row that is there, named by the table's key in the body: the other columns the body gave
// take their new value, or null to clear one; a column not sent is unchanged. `owner`: on a /my
// route, the caller and the column that must hold them, so only the caller's own row is found.
// `caller` is written as the one who changed it. Answers the row as the tier reads the table.
pub async fn update(app: &AppState, route: &str, table: &str, body: &str, caller: i64, owner: Option<Option<&str>>) -> Result<Vec<u8>, Failure> {
    let writable = writable(app, route, table, "updated")?;
    let key = writable.key.as_deref().ok_or_else(|| refuse(format!("table '{table}' cannot be updated")))?;
    let owner = owner.map(|named| owner_of(&writable.owner, named)).transpose()?;
    let given = writable.input.read(body)?.object("");
    let mut sets: Vec<String> = given.keys().filter(|column| column.as_str() != key).map(|column| format!("\"{column}\" = r.\"{column}\"")).collect();
    if sets.is_empty() {
        return Err(refuse("send at least one column to change"));
    }
    let mut is_caller_used = false;
    if writable.is_updater_set {
        sets.push(format!("\"{UPDATER_COLUMN}\" = $2::bigint"));
        is_caller_used = true;
    }
    let only = match owner {
        Some(column) => {
            is_caller_used = true;
            format!(" AND t.\"{column}\" = $2::bigint")
        }
        None => String::new(),
    };
    let statement = format!("UPDATE \"{table}\" AS t SET {} FROM jsonb_populate_record(NULL::\"{table}\", $1::text::jsonb) r WHERE t.\"{key}\" = r.\"{key}\"{only} RETURNING {}", sets.join(", "), writable.row);
    let client = client(app).await?;
    let body = serde_json::Value::Object(given).to_string();
    let values: &[&(dyn ToSql + Sync)] = if is_caller_used { &[&body, &caller] } else { &[&body] };
    // a row that is not the caller's answers like a row that is not there: nothing is told of it
    match client.query_opt(&statement, values).await.map_err(refused)? {
        Some(row) => Ok(row.get::<_, String>(0).into_bytes()),
        None => Err(Failure::new(StatusCode::NOT_FOUND, "row not found")),
    }
}

// The rows named by the table's key, removed: `ids` is the keys, comma separated, at most
// `OBJECT_DELETE_ID_MAX`. All or nothing: when one is not there, or on a /my route is not the
// caller's (`owner`, as for an update), nothing is removed. Answers how many were.
pub async fn delete(app: &AppState, route: &str, table: &str, ids: &str, caller: i64, owner: Option<Option<&str>>) -> Result<usize, Failure> {
    let writable = writable(app, route, table, "deleted from")?;
    let key = writable.key.as_deref().ok_or_else(|| refuse(format!("table '{table}' cannot be deleted from")))?;
    let owner = owner.map(|named| owner_of(&writable.owner, named)).transpose()?;
    let keys: Vec<&str> = ids.split(',').map(str::trim).collect();
    if keys.len() > OBJECT_DELETE_ID_MAX {
        return Err(refuse(format!("'{key}' holds at most {OBJECT_DELETE_ID_MAX} values")));
    }
    let is_number = Kind::of(&writable.key_datatype) == Kind::Int;
    for (position, value) in keys.iter().enumerate() {
        if value.is_empty() || (is_number && value.parse::<i64>().is_err()) {
            return Err(refuse(format!("'{key}' is {}, comma separated", if is_number { "whole numbers" } else { "values" })));
        }
        if keys[..position].contains(value) {
            return Err(refuse(format!("'{key}' names {value} twice")));
        }
    }
    let only = owner.map(|column| format!(" AND t.\"{column}\" = $2::bigint")).unwrap_or_default();
    let statement = format!("DELETE FROM \"{table}\" AS t WHERE t.\"{key}\" = ANY(($1::text[])::{}[]){only}", writable.key_datatype);
    let mut client = client(app).await?;
    // one transaction, so a row that is not found leaves every other row as it was
    let transaction = client.transaction().await.map_err(refused)?;
    let values: &[&(dyn ToSql + Sync)] = if owner.is_some() { &[&keys, &caller] } else { &[&keys] };
    let removed = usize::try_from(transaction.execute(&statement, values).await.map_err(refused)?).unwrap_or(usize::MAX);
    if removed != keys.len() {
        transaction.rollback().await.map_err(refused)?;
        // a row that is not the caller's answers like a row that is not there: nothing is told of it
        let message = if keys.len() == 1 { "row not found".to_string() } else { format!("{} of {} rows not found: nothing is deleted", keys.len() - removed, keys.len()) };
        return Err(Failure::new(StatusCode::NOT_FOUND, message));
    }
    transaction.commit().await.map_err(refused)?;
    Ok(removed)
}
