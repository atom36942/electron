// Writing the rows of a table through the object routes: the table and its columns are the
// route's entry in `access.json`. Nothing here knows about a particular table; `users` and the
// log are never written here (startup refuses them under these routes).

use std::collections::HashMap;

use axum::http::StatusCode;
use tokio_postgres::error::SqlState;

use crate::access::Access;
use crate::constant::{OWNER_COLUMN, SYSTEM_COLUMN};
use crate::input::{Body, Field, Input, Kind};
use crate::response::Failure;
use crate::schema::Schema;
use crate::AppState;

// A table as a create route takes it, made once at startup.
pub struct Creatable {
    // the body: every column of the table but the ones Electron fills itself and the blocked ones
    input: Input,
    // the row answered, as the tier reads the table
    row: String,
    // the table has `created_by_id`: it is set to the caller, where there is one
    is_creator_set: bool,
}

// The tables each create route takes, by the route's key, then by the table's name.
pub type Creatables = HashMap<&'static str, HashMap<String, Creatable>>;

// `routes`: each create route with the read route of its tier, whose blocked columns the answer
// leaves out. A table the tier does not read answers only its key.
pub fn creatables(access: &Access, schema: &Schema, routes: &[(&'static str, &'static str)]) -> Creatables {
    let mut all = Creatables::new();
    for (create, read) in routes {
        let mut tables = HashMap::new();
        for (name, rule) in access.get(*create).into_iter().flatten() {
            let Some(table) = schema.table.get(name.as_str()) else { continue };
            let fields: Vec<Field> = table
                .column
                .iter()
                .filter(|column| !SYSTEM_COLUMN.contains(&column.name.as_str()) && !rule.blocked_column.contains(&column.name))
                // kept for as long as the server runs, like the routes themselves
                .map(|column| Field { name: Box::leak(column.name.clone().into_boxed_str()), kind: Kind::of(&column.datatype), is_required: false, default: None })
                .collect();
            let hidden: Vec<String> = match access.get(*read).and_then(|entry| entry.get(name)) {
                Some(readable) => readable.blocked_column.clone(),
                None => table.column.iter().map(|column| column.name.clone()).filter(|column| !table.primary_key.contains(column)).collect(),
            };
            let hidden: Vec<String> = hidden.iter().map(|column| format!("'{}'", column.replace('\'', "''"))).collect();
            tables.insert(
                name.clone(),
                Creatable {
                    input: Input { path: &[], query: &[], body: Some(Body { field: Box::leak(fields.into_boxed_slice()), is_open: false }), is_bearer: false },
                    row: format!("(to_jsonb(t) - ARRAY[{}]::text[])::text", hidden.join(", ")),
                    is_creator_set: table.column.iter().any(|column| column.name == OWNER_COLUMN[0] && column.datatype == "bigint"),
                },
            );
        }
        all.insert(*create, tables);
    }
    all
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

// One new row: the columns the body gave, each turned into its column's type by Postgres; a
// column not sent takes its default. `caller`: who creates it, where the route has a token.
// Answers the row as the tier reads the table.
pub async fn create(app: &AppState, route: &str, table: &str, body: &str, caller: Option<i64>) -> Result<Vec<u8>, Failure> {
    let refuse = |message: String| Failure::new(StatusCode::BAD_REQUEST, message);
    if app.config.config_is_read_only {
        return Err(Failure::new(StatusCode::FORBIDDEN, "nothing is written here (config_is_read_only)"));
    }
    let creatable = app.create.get(route).and_then(|tables| tables.get(table)).ok_or_else(|| refuse(format!("table '{table}' cannot be created in")))?;
    let given = creatable.input.read(body)?.object("");
    if given.is_empty() {
        return Err(refuse("send at least one column".to_string()));
    }
    let mut columns: Vec<String> = given.keys().map(|column| format!("\"{column}\"")).collect();
    let mut values: Vec<String> = given.keys().map(|column| format!("r.\"{column}\"")).collect();
    if creatable.is_creator_set {
        columns.push(format!("\"{}\"", OWNER_COLUMN[0]));
        values.push("$2::bigint".to_string());
    }
    let statement = format!("INSERT INTO \"{table}\" AS t ({}) SELECT {} FROM jsonb_populate_record(NULL::\"{table}\", $1::text::jsonb) r RETURNING {}", columns.join(", "), values.join(", "), creatable.row);
    let client = app.pool.get().await.map_err(|error| {
        eprintln!("electron: object: {error}");
        Failure::new(StatusCode::SERVICE_UNAVAILABLE, "postgres cannot be reached")
    })?;
    // not kept: each set of columns sent is its own statement, and a connection would collect them
    let body = serde_json::Value::Object(given).to_string();
    let row = if creatable.is_creator_set { client.query_one(&statement, &[&body, &caller]).await } else { client.query_one(&statement, &[&body]).await }.map_err(refused)?;
    Ok(row.get::<_, String>(0).into_bytes())
}
