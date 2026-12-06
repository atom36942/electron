// Object-route writes; table and columns come from the route's `access` in api.json, nothing table-specific.
// `users` and the log never written here (startup refuses them under these routes).

use std::collections::HashMap;

use axum::http::StatusCode;
use tokio_postgres::types::{ToSql, Type};

use crate::function::access::{self, Access, Route, Write};
use crate::constant::{OBJECT_BUFFERED, CREATOR_COLUMN, DEACTIVATED_AT_COLUMN, DEACTIVATED_BY_COLUMN, DEACTIVATED_COLUMN, OBJECT_ID_KEY, OBJECT_LIST_KEY, OBJECT_LIST_MAX, IMPORT_ROW_MAX, IMPORT_TABLE, OBJECT_ID_MAX, SYSTEM_COLUMN, UPDATER_COLUMN};
use crate::router::input::{Kind, Place, Taken};
use crate::router::response::Failure;
use crate::postgres::schema::Schema;
use crate::AppState;

// made once at startup
pub struct Writable {
    // body: all columns but Electron-filled, `DEACTIVATED_COLUMN` (own routes) and blocked; update adds the key. None for delete/switch: keys only
    field: Vec<Taken>,
    // answer row, as the tier reads the table
    row: String,
    // key and datatype, for routes on existing rows
    key: Option<String>,
    key_datatype: String,
    // /my owner columns; default first
    owner: Vec<String>,
    // `created_by_id`, `updated_by_id` set to the caller, where there is one
    is_creator_set: bool,
    is_updater_set: bool,
    is_deactivator_set: bool,
    // create may be buffered, this many per write
    buffer_rows: Option<usize>,
    // NOT NULL columns, with whether the database fills it (default, identity): checked on a buffered create's arrival
    not_null: Vec<(String, bool)>,
}

impl Writable {
    // for the API list
    pub fn fields(&self) -> &[Taken] {
        &self.field
    }

    pub fn owner(&self) -> &[String] {
        &self.owner
    }
}

// by route key, then table name
pub type Writables = HashMap<&'static str, HashMap<String, Writable>>;

// the answer omits what the tier's read route hides (an unread table answers only its key); all but create name existing rows by key
pub fn writables(access: &Access, schema: &Schema) -> Writables {
    let mut all = Writables::new();
    for route in &access::ROUTE {
        let Some(write) = route.write() else { continue };
        let mut tables = HashMap::new();
        for (name, rule) in access.get(route.key).into_iter().flatten() {
            let Some(table) = schema.table.get(name.as_str()) else { continue };
            let key = match table.primary_key.as_slice() {
                [key] if write != Write::Create => Some(key.clone()),
                _ => None,
            };
            let field = |name: &str, datatype: &str, is_required: bool| Taken { name: name.to_string(), datatype: datatype.to_string(), is_required, place: Place::Body };
            let mut fields: Vec<Taken> = table.column.iter().filter(|column| key.as_ref() == Some(&column.name)).map(|column| field(&column.name, &column.datatype, true)).collect();
            fields.extend(table.column.iter().filter(|column| !SYSTEM_COLUMN.contains(&column.name.as_str()) && !DEACTIVATED_COLUMN.contains(&column.name.as_str()) && !rule.blocked_column.contains(&column.name) && key.as_ref() != Some(&column.name)).map(|column| field(&column.name, &column.datatype, false)));
            if write == Write::Named {
                fields.clear();
            }
            let hidden: Vec<String> = match access.get(route.read_route()).and_then(|entry| entry.get(name)) {
                Some(readable) => readable.blocked_column.clone(),
                None => table.column.iter().map(|column| column.name.clone()).filter(|column| !table.primary_key.contains(column)).collect(),
            };
            let hidden: Vec<String> = hidden.iter().map(|column| format!("'{}'", column.replace('\'', "''"))).collect();
            let has = |name: &str| table.column.iter().any(|column| column.name == name && column.datatype == "bigint");
            tables.insert(
                name.clone(),
                Writable {
                    field: fields,
                    row: format!("(to_jsonb(t) - ARRAY[{}]::text[])::text", hidden.join(", ")),
                    key_datatype: key.as_ref().and_then(|key| table.column.iter().find(|column| &column.name == key)).map(|column| column.datatype.clone()).unwrap_or_default(),
                    key,
                    owner: rule.owner_column.clone().unwrap_or_default(),
                    is_creator_set: has(CREATOR_COLUMN),
                    is_updater_set: has(UPDATER_COLUMN),
                    is_deactivator_set: has(DEACTIVATED_BY_COLUMN),
                    buffer_rows: rule.buffer_rows,
                    not_null: table.column.iter().filter(|column| column.is_not_null).map(|column| (column.name.clone(), column.default.is_some() || column.identity.is_some())).collect(),
                },
            );
        }
        all.insert(route.key, tables);
    }
    all
}

// `owner` if named, else the table's first `owner_column`
pub fn owner_of<'a>(listed: &'a [String], named: Option<&str>) -> Result<&'a str, Failure> {
    match named {
        None => listed.first().map(String::as_str).ok_or_else(|| Failure::new(StatusCode::BAD_REQUEST, "the table has no owner column")),
        Some(named) => listed.iter().find(|column| *column == named).map(String::as_str).ok_or_else(|| Failure::new(StatusCode::BAD_REQUEST, format!("owner is one of {}", listed.join(", ")))),
    }
}

// as every route answers (`response::refused`): a `schema.json` rule names itself
fn refused(error: tokio_postgres::Error) -> Failure {
    crate::router::response::refused("object", &error)
}

fn writable<'a>(app: &'a AppState, route: &Route, table: &str, action: &str) -> Result<&'a Writable, Failure> {
    if app.config.is_read_only {
        return Err(crate::router::response::read_only());
    }
    app.write.get(route.key).and_then(|tables| tables.get(table)).ok_or_else(|| Failure::bad_request(format!("table '{table}' cannot be {action}")))
}

// one statement: a shared connection (`postgres::Shared`)
async fn client(app: &AppState) -> Result<crate::postgres::Lent<'_>, Failure> {
    app.shared.get(crate::postgres::Lane::Write).await.map_err(|error| Failure::unreachable("object", error))
}

// `/my` only: `owner` if named, else the table's first
fn owner_column<'a>(route: &Route, writable: &'a Writable, named: Option<&str>) -> Result<Option<&'a str>, Failure> {
    route.is_owned.then(|| owner_of(&writable.owner, named)).transpose()
}

// fewer rows found than named: nothing changed. Not the caller's = not there (nothing told). How many missing is counted only after failure (`there`, with the write's values). `state`: extra condition (` or already deactivated`); `done`: the verb not done
async fn not_found(client: &deadpool_postgres::Object, there: &str, values: &[(&(dyn ToSql + Sync), Type)], named: i64, is_several: bool, state: &str, done: &str) -> Failure {
    if !is_several {
        return Failure::new(StatusCode::NOT_FOUND, format!("row not found{state}"));
    }
    match crate::postgres::rows(client, there, values).await {
        Ok(found) => Failure::new(StatusCode::NOT_FOUND, format!("{} of {named} rows not found{state}: nothing is {done}", named - found.first().map_or(0, |row| row.get::<_, i64>(0)))),
        Err(error) => refused(error),
    }
}

// one object, or `{"obj_list": [...]}` up to `OBJECT_LIST_MAX`, all with the same columns (one statement); each checked as every route (`input::check`)
fn rows_given(writable: &Writable, mut given: serde_json::Map<String, serde_json::Value>) -> Result<(Vec<serde_json::Map<String, serde_json::Value>>, bool), Failure> {
    let list = if given.len() == 1 { given.remove(OBJECT_LIST_KEY) } else { None };
    let Some(list) = list else {
        crate::router::input::check(&writable.field, &given)?;
        return Ok((vec![given], false));
    };
    let serde_json::Value::Array(items) = list else { return Err(Failure::bad_request(format!("'{OBJECT_LIST_KEY}' must be a list of rows"))) };
    if items.is_empty() || items.len() > OBJECT_LIST_MAX {
        return Err(Failure::bad_request(format!("'{OBJECT_LIST_KEY}' holds 1 to {OBJECT_LIST_MAX} rows")));
    }
    let mut rows: Vec<serde_json::Map<String, serde_json::Value>> = Vec::with_capacity(items.len());
    for (position, item) in items.into_iter().enumerate() {
        let row = match item {
            serde_json::Value::Object(row) => crate::router::input::check(&writable.field, &row).map(|()| row),
            _ => Err(Failure::bad_request("the body must be a JSON object")),
        };
        let row = row.map_err(|failure| Failure::new(failure.0, format!("{OBJECT_LIST_KEY} row {}: {}", position + 1, failure.1)))?;
        if rows.first().is_some_and(|first| !(first.len() == row.len() && first.keys().all(|column| row.contains_key(column)))) {
            return Err(Failure::bad_request(format!("{OBJECT_LIST_KEY} row {} names other columns than row 1: every row names the same columns", position + 1)));
        }
        rows.push(row);
    }
    Ok((rows, true))
}

fn rows_answered(found: &[tokio_postgres::Row], is_list: bool) -> Vec<u8> {
    if !is_list {
        return found.first().map(|row| row.get::<_, String>(0).into_bytes()).unwrap_or_default();
    }
    let mut answer = Vec::with_capacity(found.iter().map(|row| row.get::<_, &str>(0).len() + 1).sum::<usize>() + 2);
    answer.push(b'[');
    for (position, row) in found.iter().enumerate() {
        if position > 0 {
            answer.push(b',');
        }
        answer.extend_from_slice(row.get::<_, &str>(0).as_bytes());
    }
    answer.push(b']');
    answer
}

// one statement: all or none; unsent columns take defaults; answer as the tier reads the table.
// `is_buffered` (`mode=buffer`, needs `buffer_rows`): written later (`buffer.rs`), answers "buffered". Checked now: body check and NOT NULL left empty; other rules (check, unique, parent, unreadable value) only at write: that row is dropped and printed.
pub async fn create(app: &AppState, route: &Route, table: &str, given: serde_json::Map<String, serde_json::Value>, caller: Option<i64>, is_buffered: bool) -> Result<Vec<u8>, Failure> {
    let writable = writable(app, route, table, "created in")?;
    let (mut rows, is_list) = rows_given(writable, given)?;
    if rows[0].is_empty() {
        return Err(Failure::bad_request("send at least one column"));
    }
    if is_buffered {
        let rows_wanted = writable.buffer_rows.ok_or_else(|| Failure::bad_request(format!("table '{table}' is not written later here: the route's access has no buffer_rows")))?;
        // creator per row: one statement writes many callers' rows
        if let (true, Some(caller)) = (writable.is_creator_set, caller) {
            for row in &mut rows {
                row.insert(CREATOR_COLUMN.to_string(), caller.into());
            }
        }
        // refuse now what can be known now: a buffered row's caller is never told later
        for row in &rows {
            if let Some((column, _)) = writable.not_null.iter().find(|(column, is_filled)| row.get(column).map_or(!is_filled, serde_json::Value::is_null)) {
                return Err(Failure::bad_request(format!("'{column}' cannot be null")));
            }
        }
        let columns = rows[0].keys().cloned().collect();
        app.buffer.add(table, columns, rows.into_iter().map(|row| serde_json::Value::Object(row).to_string()).collect(), rows_wanted)?;
        return Ok(format!("\"{OBJECT_BUFFERED}\"").into_bytes());
    }
    let mut columns: Vec<String> = rows[0].keys().map(|column| format!("\"{column}\"")).collect();
    let mut values: Vec<String> = rows[0].keys().map(|column| format!("r.\"{column}\"")).collect();
    if writable.is_creator_set {
        columns.push(format!("\"{CREATOR_COLUMN}\""));
        values.push("$2::bigint".to_string());
    }
    let statement = format!("INSERT INTO \"{table}\" AS t ({}) SELECT {} FROM jsonb_populate_recordset(NULL::\"{table}\", $1::text::jsonb) r RETURNING {}", columns.join(", "), values.join(", "), writable.row);
    let client = client(app).await?;
    let body = serde_json::Value::Array(rows.into_iter().map(serde_json::Value::Object).collect()).to_string();
    // kept (`postgres::kept`), types up front; caller unused on a table without `created_by_id`: harmless
    let values: &[(&(dyn ToSql + Sync), Type)] = &[(&body, Type::TEXT), (&caller, Type::INT8)];
    let found = crate::postgres::rows(&client, &statement, values).await.map_err(refused)?;
    if found.is_empty() {
        return Err(Failure::internal());
    }
    Ok(rows_answered(&found, is_list))
}

// body names each row by key; sent columns change (null clears), others unchanged; one statement: all or none. `owner`: /my column that must hold the caller. `caller` written as updater
pub async fn update(app: &AppState, route: &Route, table: &str, given: serde_json::Map<String, serde_json::Value>, caller: i64, owner: Option<&str>) -> Result<Vec<u8>, Failure> {
    let writable = writable(app, route, table, "updated")?;
    let key = writable.key.as_deref().ok_or_else(|| Failure::bad_request(format!("table '{table}' cannot be updated")))?;
    let owner = owner_column(route, writable, owner)?;
    let (rows, is_list) = rows_given(writable, given)?;
    let mut sets: Vec<String> = rows[0].keys().filter(|column| column.as_str() != key).map(|column| format!("\"{column}\" = r.\"{column}\"")).collect();
    if sets.is_empty() {
        return Err(Failure::bad_request("send at least one column to change"));
    }
    for (position, row) in rows.iter().enumerate() {
        if rows[..position].iter().any(|earlier| earlier.get(key) == row.get(key)) {
            return Err(Failure::bad_request(format!("{OBJECT_LIST_KEY} names the row {} twice", row.get(key).unwrap_or(&serde_json::Value::Null))));
        }
    }
    if writable.is_updater_set {
        sets.push(format!("\"{UPDATER_COLUMN}\" = $2::bigint"));
    }
    // changed only if every named row is found (and on /my the caller's): one statement, all or none
    let found_as = |alias: &str, given: &str| format!("{alias}.\"{key}\" = {given}.\"{key}\"{}", owner.map(|column| format!(" AND {alias}.\"{column}\" = $2::bigint")).unwrap_or_default());
    let given = format!("jsonb_populate_recordset(NULL::\"{table}\", $1::text::jsonb)");
    let there = format!("SELECT count(*) FROM \"{table}\" c, {given} k WHERE {}", found_as("c", "k"));
    // counted as locked: a row removed concurrently makes the count short, so nothing changes
    let locked = format!("SELECT count(*) FROM (SELECT 1 FROM \"{table}\" c, {given} k WHERE {} FOR UPDATE OF c) locked", found_as("c", "k"));
    let statement = format!("UPDATE \"{table}\" AS t SET {} FROM {given} r WHERE {} AND ({locked}) = $3::bigint RETURNING {}", sets.join(", "), found_as("t", "r"), writable.row);
    let client = client(app).await?;
    let named = i64::try_from(rows.len()).unwrap_or(i64::MAX);
    let body = serde_json::Value::Array(rows.into_iter().map(serde_json::Value::Object).collect()).to_string();
    let values: &[(&(dyn ToSql + Sync), Type)] = &[(&body, Type::TEXT), (&caller, Type::INT8), (&named, Type::INT8)];
    let found = crate::postgres::rows(&client, &statement, values).await.map_err(refused)?;
    if found.is_empty() {
        return Err(not_found(&client, &there, values, named, is_list, "", "updated").await);
    }
    Ok(rows_answered(&found, is_list))
}

// `ids` comma separated, at most `OBJECT_ID_MAX`; all or nothing: one missing or (/my) not the caller's removes none
pub async fn delete(app: &AppState, route: &Route, table: &str, ids: &str, caller: i64, owner: Option<&str>) -> Result<usize, Failure> {
    let writable = writable(app, route, table, "deleted from")?;
    let key = writable.key.as_deref().ok_or_else(|| Failure::bad_request(format!("table '{table}' cannot be deleted from")))?;
    let owner = owner_column(route, writable, owner)?;
    // named as sent (`id`), as a deactivate says its own
    let keys: Vec<&str> = ids.split(',').map(str::trim).collect();
    if keys.len() > OBJECT_ID_MAX {
        return Err(Failure::bad_request(format!("'{OBJECT_ID_KEY}' holds 1 to {OBJECT_ID_MAX} values")));
    }
    let is_number = Kind::of(&writable.key_datatype) == Kind::Int;
    for (position, value) in keys.iter().enumerate() {
        if value.is_empty() || (is_number && value.parse::<i64>().is_err()) {
            return Err(Failure::bad_request(format!("'{OBJECT_ID_KEY}' is {}, comma separated", if is_number { "whole numbers" } else { "values" })));
        }
        if keys[..position].contains(value) {
            return Err(Failure::bad_request(format!("'{OBJECT_ID_KEY}' names {value} twice")));
        }
    }
    let found = |alias: &str| format!("{alias}.\"{key}\" = ANY(($1::text[])::{}[]){}", writable.key_datatype, owner.map(|column| format!(" AND {alias}.\"{column}\" = $3::bigint")).unwrap_or_default());
    // counted as locked: a row removed concurrently makes the count short, so nothing is removed
    let statement = format!("DELETE FROM \"{table}\" AS t WHERE {} AND (SELECT count(*) FROM (SELECT 1 FROM \"{table}\" c WHERE {} FOR UPDATE) locked) = $2::bigint RETURNING 1", found("t"), found("c"));
    let named = i64::try_from(keys.len()).unwrap_or(i64::MAX);
    let client = client(app).await?;
    let values: &[(&(dyn ToSql + Sync), Type)] = &[(&keys, Type::TEXT_ARRAY), (&named, Type::INT8), (&caller, Type::INT8)];
    let removed = crate::postgres::rows(&client, &statement, values).await.map_err(refused)?.len();
    if removed != keys.len() {
        let there = format!("SELECT count(*) FROM \"{table}\" c WHERE {}", found("c"));
        return Err(not_found(&client, &there, values, named, keys.len() > 1, "", "deleted").await);
    }
    Ok(removed)
}

#[derive(Clone, Copy, PartialEq)]
pub enum Switch {
    Off,
    On,
}

// as text for Postgres to cast; 1 to `OBJECT_ID_MAX`, each of the key's kind, each once
fn keys_given(ids: &[serde_json::Value], is_number: bool) -> Result<Vec<String>, Failure> {
    if ids.is_empty() || ids.len() > OBJECT_ID_MAX {
        return Err(Failure::bad_request(format!("'{OBJECT_ID_KEY}' holds 1 to {OBJECT_ID_MAX} values")));
    }
    let mut keys: Vec<String> = Vec::with_capacity(ids.len());
    for value in ids {
        let key = match value {
            serde_json::Value::Number(number) if number.is_i64() || number.is_u64() => number.to_string(),
            serde_json::Value::String(text) if !is_number && !text.trim().is_empty() => text.clone(),
            _ => return Err(Failure::bad_request(format!("'{OBJECT_ID_KEY}' is a list of {}", if is_number { "whole numbers" } else { "values" }))),
        };
        if keys.contains(&key) {
            return Err(Failure::bad_request(format!("'{OBJECT_ID_KEY}' names {key} twice")));
        }
        keys.push(key);
    }
    Ok(keys)
}

// off: `deactivated_at` now, `deactivated_by_id` caller where present; on: both cleared; `updated_by_id` = caller. All or nothing: one missing, not the caller's on /my, or already as wanted changes none
pub async fn switch(app: &AppState, route: &Route, table: &str, ids: &[serde_json::Value], to: Switch, caller: i64, owner: Option<&str>) -> Result<usize, Failure> {
    let (action, already) = match to {
        Switch::Off => ("deactivated", "already deactivated"),
        Switch::On => ("activated", "not deactivated"),
    };
    let writable = writable(app, route, table, action)?;
    let key = writable.key.as_deref().ok_or_else(|| Failure::bad_request(format!("table '{table}' cannot be {action}")))?;
    let owner = owner_column(route, writable, owner)?;
    let keys = keys_given(ids, Kind::of(&writable.key_datatype) == Kind::Int)?;
    let (now, by, state) = match to {
        Switch::Off => ("now()", "$3::bigint", "IS NULL"),
        Switch::On => ("NULL", "NULL", "IS NOT NULL"),
    };
    let mut sets = vec![format!("\"{DEACTIVATED_AT_COLUMN}\" = {now}")];
    if writable.is_deactivator_set {
        sets.push(format!("\"{DEACTIVATED_BY_COLUMN}\" = {by}"));
    }
    if writable.is_updater_set {
        sets.push(format!("\"{UPDATER_COLUMN}\" = $3::bigint"));
    }
    let found = |alias: &str| format!("{alias}.\"{key}\" = ANY(($1::text[])::{}[]) AND {alias}.\"{DEACTIVATED_AT_COLUMN}\" {state}{}", writable.key_datatype, owner.map(|column| format!(" AND {alias}.\"{column}\" = $3::bigint")).unwrap_or_default());
    // counted as locked: a row changed concurrently makes the count short, so nothing changes
    let statement = format!("UPDATE \"{table}\" AS t SET {} WHERE {} AND (SELECT count(*) FROM (SELECT 1 FROM \"{table}\" c WHERE {} FOR UPDATE) locked) = $2::bigint RETURNING 1", sets.join(", "), found("t"), found("c"));
    let named = i64::try_from(keys.len()).unwrap_or(i64::MAX);
    let client = client(app).await?;
    let values: &[(&(dyn ToSql + Sync), Type)] = &[(&keys, Type::TEXT_ARRAY), (&named, Type::INT8), (&caller, Type::INT8)];
    let changed = crate::postgres::rows(&client, &statement, values).await.map_err(refused)?.len();
    if changed != keys.len() {
        let there = format!("SELECT count(*) FROM \"{table}\" c WHERE {}", found("c"));
        return Err(not_found(&client, &there, values, named, keys.len() > 1, &format!(" or {already}"), "changed").await);
    }
    Ok(changed)
}

#[derive(Clone, Copy, PartialEq)]
pub enum Import {
    Create,
    Update,
    Delete,
}

// a name may be double-quoted
fn header(body: &[u8]) -> Result<Vec<String>, Failure> {
    let line = body.split(|byte| *byte == b'\n').next().unwrap_or_default();
    let line = std::str::from_utf8(line).map_err(|_| Failure::bad_request("the file is not UTF-8 text"))?.trim_start_matches('\u{feff}').trim_end_matches('\r');
    if line.trim().is_empty() {
        return Err(Failure::bad_request("the file is empty: its first line names the columns"));
    }
    Ok(line.split(',').map(|name| name.trim().trim_matches('"').to_string()).collect())
}

// CSV, first line the columns; `COPY` into a call-long temp table, then one statement writes: all or none.
// create: new rows, missing columns take defaults; update: row by key takes the other columns; delete: file holds the key alone
pub async fn import(app: &AppState, route: &Route, table: &str, mode: Import, body: axum::body::Bytes, caller: i64) -> Result<u64, Failure> {
    use futures_util::SinkExt;
    let action = match mode {
        Import::Create => "created in",
        Import::Update => "updated",
        Import::Delete => "deleted from",
    };
    let writable = writable(app, route, table, action)?;
    let key = writable.key.as_deref();
    let columns = header(&body)?;
    for (position, column) in columns.iter().enumerate() {
        if !writable.fields().iter().any(|field| field.name == *column) {
            return Err(Failure::bad_request(format!("'{column}' is not accepted")));
        }
        if columns[..position].contains(column) {
            return Err(Failure::bad_request(format!("'{column}' is named twice")));
        }
    }
    let others: Vec<&String> = columns.iter().filter(|column| Some(column.as_str()) != key).collect();
    match (mode, key) {
        (Import::Create, _) => {}
        (_, None) => return Err(Failure::bad_request(format!("table '{table}' cannot be {action}"))),
        (_, Some(key)) if !columns.iter().any(|column| column == key) => return Err(Failure::bad_request(format!("'{key}' is required: it names the row"))),
        (Import::Update, _) if others.is_empty() => return Err(Failure::bad_request("the file names no column to change")),
        (Import::Delete, Some(key)) if !others.is_empty() => return Err(Failure::bad_request(format!("a delete takes '{key}' alone, not '{}'", others[0]))),
        _ => {}
    }
    let quoted = |names: &[&String]| names.iter().map(|name| format!("\"{name}\"")).collect::<Vec<_>>().join(", ");
    let all: Vec<&String> = columns.iter().collect();

    // a transaction needs its own connection
    let mut client = app.pool.get().await.map_err(|error| Failure::unreachable("object", error))?;
    let transaction = client.transaction().await.map_err(refused)?;
    // own timeout: longer than a request's. Temp table has the table's types, none of its rules (met on write). Sent with the copy's start: one trip
    let setup = format!("SET LOCAL statement_timeout = {}; CREATE TEMP TABLE {IMPORT_TABLE} ON COMMIT DROP AS SELECT {} FROM \"{table}\" WITH NO DATA", crate::constant::IMPORT_TIMEOUT_SEC * 1000, quoted(&all));
    let copy = format!("COPY {IMPORT_TABLE} ({}) FROM STDIN WITH (FORMAT csv, HEADER true)", quoted(&all));
    let (set, sink) = tokio::join!(transaction.batch_execute(&setup), transaction.copy_in::<_, axum::body::Bytes>(&copy));
    set.map_err(refused)?;
    let sink = sink.map_err(refused)?;
    let mut sink = std::pin::pin!(sink);
    sink.send(body).await.map_err(refused_line)?;
    let rows = sink.finish().await.map_err(refused_line)?;
    if rows == 0 {
        return Err(Failure::bad_request("the file holds no row"));
    }
    if rows > u64::try_from(IMPORT_ROW_MAX).unwrap_or(u64::MAX) {
        return Err(Failure::bad_request(format!("the file holds {rows} rows: at most {IMPORT_ROW_MAX} in one call")));
    }
    // each row named once, by a key
    if let Some(key) = key.filter(|_| mode != Import::Create) {
        let named = transaction.query_one(&format!("SELECT count(DISTINCT \"{key}\") FROM {IMPORT_TABLE}"), &[]).await.map_err(refused)?.get::<_, i64>(0);
        if u64::try_from(named).unwrap_or(0) != rows {
            return Err(Failure::bad_request(format!("'{key}' names {named} rows in {rows} lines: each line names one row, once")));
        }
    }
    let statement = match (mode, key) {
        (Import::Create, _) => {
            let (mut into, mut from) = (quoted(&all), quoted(&all));
            if writable.is_creator_set {
                into.push_str(&format!(", \"{CREATOR_COLUMN}\""));
                from.push_str(", $1::bigint");
            }
            format!("INSERT INTO \"{table}\" ({into}) SELECT {from} FROM {IMPORT_TABLE}")
        }
        (Import::Update, Some(key)) => {
            let mut sets: Vec<String> = others.iter().map(|column| format!("\"{column}\" = i.\"{column}\"")).collect();
            if writable.is_updater_set {
                sets.push(format!("\"{UPDATER_COLUMN}\" = $1::bigint"));
            }
            format!("UPDATE \"{table}\" t SET {} FROM {IMPORT_TABLE} i WHERE t.\"{key}\" = i.\"{key}\"", sets.join(", "))
        }
        (_, Some(key)) => format!("DELETE FROM \"{table}\" t USING {IMPORT_TABLE} i WHERE t.\"{key}\" = i.\"{key}\""),
        (_, None) => return Err(Failure::bad_request(format!("table '{table}' cannot be {action}"))),
    };
    // caller typed bigint up front, so a statement not naming it still prepares
    let prepared = transaction.prepare_typed(&statement, &[Type::INT8]).await.map_err(refused)?;
    let written = transaction.execute(&prepared, &[&caller]).await.map_err(refused)?;
    if written != rows {
        // dropping the transaction undoes the writes
        return Err(Failure::new(StatusCode::NOT_FOUND, format!("{} of {rows} rows not found: nothing is {}", rows - written, if mode == Import::Update { "updated" } else { "deleted" })));
    }
    transaction.commit().await.map_err(refused)?;
    Ok(written)
}

// with its line; no line = not about content (copy stopped, connection lost): answered as any other
fn refused_line(error: tokio_postgres::Error) -> Failure {
    let line = error.as_db_error().and_then(|database| Some((database.message(), database.where_()?.split("line ").nth(1)?.split(|character: char| !character.is_ascii_digit()).next().filter(|line| !line.is_empty())?)));
    match line {
        Some((message, line)) => Failure::bad_request(format!("line {line}: {message}")),
        None => refused(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::function::access::{ADMIN_OBJECT_ACTIVATE, ADMIN_OBJECT_DEACTIVATE, MY_OBJECT_CREATE, MY_OBJECT_DEACTIVATE, MY_OBJECT_DELETE, MY_OBJECT_UPDATE, PUBLIC_OBJECT_CREATE, ROUTE};

    // `DEACTIVATED_COLUMN` only via its own routes: no create, update or import takes them; a switch takes no column
    #[test]
    fn no_object_write_takes_the_columns_that_switch_a_row_off() {
        let schema = crate::postgres::schema::read(&crate::core::repo_schema()).expect("the repo's schema.json is accepted");
        assert!(DEACTIVATED_COLUMN.iter().all(|name| schema.table["test"].column.iter().any(|column| column.name == *name)));
        // Electron ships `test` under the admin's write routes; under the others a project writes it, as here
        let tried = |text: String, route: &&str| {
            let rule = if route.starts_with("POST ") { r#"{"blocked_column":[]}"# } else { r#"{"blocked_column":[],"owner_column":["created_by_id"]}"# };
            text.replace(&format!(r#""{route}":{{}}"#), &format!(r#""{route}":{{"test":{rule}}}"#))
        };
        let text = [PUBLIC_OBJECT_CREATE, MY_OBJECT_CREATE, MY_OBJECT_UPDATE, MY_OBJECT_DEACTIVATE, MY_OBJECT_DELETE].iter().fold(crate::core::repo_access(), tried);
        let access = crate::function::access::parse(&text, &schema).expect("the access is accepted");
        let all = writables(&access, &schema);
        for (route, write) in ROUTE.iter().filter_map(|route| Some((route.key, route.write()?))) {
            let table = &all[route]["test"];
            let names: Vec<&str> = table.fields().iter().map(|field| field.name.as_str()).collect();
            assert!(!names.iter().any(|name| DEACTIVATED_COLUMN.contains(name)), "{route}: {names:?}");
            assert_eq!(names.contains(&"title"), write != Write::Named, "{route}");
            assert_eq!(table.key.as_deref(), (write != Write::Create).then_some("id"), "{route}");
        }
        for route in [MY_OBJECT_DEACTIVATE, ADMIN_OBJECT_DEACTIVATE, ADMIN_OBJECT_ACTIVATE] {
            let table = &all[route]["test"];
            assert!(table.fields().is_empty() && table.is_deactivator_set && table.is_updater_set, "{route}");
            assert_eq!(table.owner().len(), usize::from(route == MY_OBJECT_DEACTIVATE), "{route}");
        }
    }

    #[test]
    fn the_keys_a_switch_names_are_checked() {
        let given = |ids: serde_json::Value, is_number: bool| keys_given(ids.as_array().expect("a list"), is_number).map_err(|failure| failure.1);
        assert_eq!(given(serde_json::json!([5, 6, 7]), true), Ok(vec!["5".to_string(), "6".to_string(), "7".to_string()]));
        assert_eq!(given(serde_json::json!(["a-1", 2]), false), Ok(vec!["a-1".to_string(), "2".to_string()]));
        let most = format!("'id' holds 1 to {OBJECT_ID_MAX} values");
        assert_eq!(given(serde_json::json!([]), true), Err(most.clone()));
        assert_eq!(given(serde_json::Value::Array((0..=OBJECT_ID_MAX).map(serde_json::Value::from).collect()), true), Err(most));
        assert!(given(serde_json::Value::Array((1..=OBJECT_ID_MAX).map(serde_json::Value::from).collect()), true).is_ok());
        for wrong in [serde_json::json!(["5"]), serde_json::json!([5.5]), serde_json::json!([null]), serde_json::json!([[5]])] {
            assert_eq!(given(wrong, true), Err("'id' is a list of whole numbers".to_string()));
        }
        assert_eq!(given(serde_json::json!([" "]), false), Err("'id' is a list of values".to_string()));
        assert_eq!(given(serde_json::json!([5, 6, 5]), true), Err("'id' names 5 twice".to_string()));
    }
}
