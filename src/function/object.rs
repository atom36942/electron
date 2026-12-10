// Object-route writes; table and columns come from the route's `access` in api.json, nothing table-specific.
// `users` and the log never written here (startup refuses them under these routes). Here: the writable tables (made at start),
// what every write shares, and the writes of rows sent in a body (create, update); rows named by key alone (delete, switch)
// are `named.rs`, a CSV file of rows `import.rs`.

mod import;
mod named;

use std::collections::HashMap;

use axum::http::StatusCode;
use tokio_postgres::types::{ToSql, Type};

use crate::constant::{CREATOR_COLUMN, DEACTIVATED_BY_COLUMN, LOG_CHANGE_CALLER_SETTING, OBJECT_BUFFERED, OBJECT_LIST_KEY, OBJECT_LIST_MAX, OBJECT_LIST_POSITION_COLUMN, UPDATER_COLUMN};
use crate::function::access::{self, Access, Route, Write};
use crate::function::encode::Answered;
use crate::function::owner::{resolve, resolve_parent, Owner, ParentOwner};
use crate::function::read::Fixed;
use crate::function::statement::{Checked, Columns, ROW_POSITION};
use crate::postgres::schema::Schema;
use crate::router::input::{Place, Taken};
use crate::router::response::Failure;
use crate::AppState;
pub use import::{import, Asked, Import};
pub use named::{delete, switch, Switch};

// made once at startup
pub struct Writable {
    // body: all columns but Electron-filled, `DEACTIVATED_COLUMN` (own routes) and blocked; update adds the key. None for delete/switch: keys only
    field: Vec<Taken>,
    // the row's answer, as the tier reads the table (a copy: the key and the columns it takes)
    answer: Answered,
    // key and datatype, for routes on existing rows
    key: Option<String>,
    key_datatype: String,
    // /my owner columns or paths; default first
    owner: Vec<Owner>,
    // /my create, update, import-create: a sent parent column names a parent row of the caller's (`parent_owner`)
    parent_owner: Vec<ParentOwner>,
    // `is_log_change`: a write names its caller for the trigger's `created_by_id`
    is_change_logged: bool,
    // `created_by_id`, `updated_by_id` set to the caller, where there is one
    is_creator_set: bool,
    is_updater_set: bool,
    is_deactivator_set: bool,
    // create may be buffered, this many per write
    buffer_rows: Option<usize>,
    // NOT NULL columns, with whether the database fills it (default, identity): checked on a buffered create's arrival
    not_null: Vec<(String, bool)>,
    // the route's `where`: rows outside it are not reached (counted as not found)
    fixed: Option<Fixed>,
}

impl Writable {
    // for the API list
    pub fn fields(&self) -> &[Taken] {
        &self.field
    }

    // owner names, as `owner=` takes them
    pub fn owner(&self) -> Vec<&str> {
        self.owner.iter().map(|owner| owner.name.as_str()).collect()
    }
}

// by route key, then table name
pub type Writables = HashMap<&'static str, HashMap<String, Writable>>;

// the answer omits what the tier's read route hides (an unread table answers only its key); all but create name existing rows by key
pub fn writables(access: &Access, schema: &Schema) -> Writables {
    let mut all = Writables::new();
    for route in access::routes(access) {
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
            fields.extend(table.column.iter().filter(|column| access::is_taken(table, rule, &column.name) && key.as_ref() != Some(&column.name)).map(|column| field(&column.name, &column.datatype, false)));
            if write == Write::Named {
                fields.clear();
            }
            // a copy answers the key and what it takes: its access is what its callers reach
            let hidden: Vec<String> = match access.get(route.read_route()).and_then(|entry| entry.get(name)) {
                _ if route.is_copy() => table.column.iter().map(|column| column.name.clone()).filter(|column| !table.primary_key.contains(column) && !fields.iter().any(|field| field.name == *column)).collect(),
                Some(readable) => readable.blocked_column.clone(),
                None => table.column.iter().map(|column| column.name.clone()).filter(|column| !table.primary_key.contains(column)).collect(),
            };
            let has = |name: &str| table.column.iter().any(|column| column.name == name && column.datatype == crate::constant::USER_ID_DATATYPE);
            tables.insert(
                name.clone(),
                Writable {
                    field: fields,
                    answer: table.answered(&hidden),
                    key_datatype: key.as_ref().and_then(|key| table.column.iter().find(|column| &column.name == key)).map(|column| column.datatype.clone()).unwrap_or_default(),
                    key,
                    // checked at start: every owner and parent resolves
                    owner: rule.owner_column.iter().flatten().filter_map(|written| resolve(schema, name, written).ok()).collect(),
                    parent_owner: rule.parent_owner.iter().filter_map(|(column, path)| resolve_parent(schema, name, column, path).ok()).collect(),
                    is_change_logged: table.is_log_change,
                    is_creator_set: has(CREATOR_COLUMN),
                    is_updater_set: has(UPDATER_COLUMN),
                    is_deactivator_set: has(DEACTIVATED_BY_COLUMN),
                    buffer_rows: rule.buffer_rows,
                    not_null: table.column.iter().filter(|column| column.is_not_null).map(|column| (column.name.clone(), column.default.is_some() || column.identity.is_some())).collect(),
                    fixed: rule.fixed.clone(),
                },
            );
        }
        all.insert(route.key, tables);
    }
    all
}

// By route key, each write of rows (create, update, import) in `checked` (its check_sql is asked of each row): the columns it
// takes of any table it reaches, its key too, as `:<column>` names them; a name of two datatypes stops the start.
pub fn row_columns(all: &Writables, checked: &[&str]) -> Result<HashMap<String, Columns>, Vec<String>> {
    let (mut columns, mut errors) = (HashMap::new(), Vec::new());
    for (key, tables) in all.iter().filter(|(key, _)| checked.contains(key)) {
        if !access::route(key).and_then(Route::write).is_some_and(|write| write != Write::Named) {
            continue;
        }
        let mut names: std::collections::BTreeMap<&str, (&str, &str)> = std::collections::BTreeMap::new();
        let mut sorted: Vec<(&String, &Writable)> = tables.iter().collect();
        sorted.sort_by_key(|(name, _)| *name);
        for (table, writable) in sorted {
            for field in &writable.field {
                match names.get(field.name.as_str()) {
                    Some((other, datatype)) if *datatype != field.datatype => errors.push(format!("'{key}': check_sql: column '{}' is {} in table '{other}' and {} in table '{table}', and a check names each column with one datatype: give them one, or reach the tables by routes of their own", field.name, datatype, field.datatype)),
                    Some(_) => {}
                    None => drop(names.insert(&field.name, (table, &field.datatype))),
                }
            }
        }
        columns.insert(key.to_string(), names.into_iter().map(|(name, (_, datatype))| (name.to_string(), datatype.to_string())).collect());
    }
    if errors.is_empty() { Ok(columns) } else { Err(errors) }
}

// `owner` if named, else the table's first `owner_column`
pub fn owner_of<'a>(listed: &'a [Owner], named: Option<&str>) -> Result<&'a Owner, Failure> {
    match named {
        None => listed.first().ok_or_else(|| Failure::new(StatusCode::BAD_REQUEST, "the table has no owner column")),
        Some(named) => listed.iter().find(|owner| owner.name == named).ok_or_else(|| Failure::new(StatusCode::BAD_REQUEST, format!("owner is one of {}", listed.iter().map(|owner| owner.name.as_str()).collect::<Vec<_>>().join(", ")))),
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
fn owner_column<'a>(route: &Route, writable: &'a Writable, named: Option<&str>) -> Result<Option<&'a Owner>, Failure> {
    route.is_owned.then(|| owner_of(&writable.owner, named)).transpose()
}

// ` AND <the row as alias is the caller's>` on /my, or nothing
fn owned_by(owner: Option<&Owner>, alias: &str, place: &str) -> String {
    owner.map(|owner| format!(" AND {}", owner.condition(alias, place))).unwrap_or_default()
}

// a logged table's trigger (`log_change`) takes the caller from this setting, set for the statement alone (an InitPlan, run
// before any row is written); a table not logged needs none
fn caller_noted(writable: &Writable, place: &str) -> String {
    if writable.is_change_logged { format!(" AND (SELECT set_config('{LOG_CHANGE_CALLER_SETTING}', {place}::text, true)) IS NOT NULL") } else { String::new() }
}

// `parent_owner` of the columns sent: each row read as `alias` names parents of the caller's (`place`), or none sent
fn parents_owned<'a>(writable: &'a Writable, sent: &[&String]) -> Vec<&'a ParentOwner> {
    writable.parent_owner.iter().filter(|parent| sent.iter().any(|column| **column == parent.column)).collect()
}

// no sent row (`from`) names a parent not the caller's, so a statement writes all or none; None when no parent is checked
fn parents_held(parents: &[&ParentOwner], from: &str, place: &str) -> Option<String> {
    if parents.is_empty() {
        return None;
    }
    let owned: Vec<String> = parents.iter().map(|parent| parent.condition("g", place)).collect();
    Some(format!("NOT EXISTS (SELECT 1 FROM {from} g WHERE NOT ({}))", owned.join(" AND ")))
}

// after a write found nothing: per checked parent, how many sent rows name one not the caller's
fn parents_counted(parents: &[&ParentOwner], from: &str, place: &str) -> String {
    let counted: Vec<String> = parents.iter().map(|parent| format!("count(*) FILTER (WHERE NOT {})", parent.condition("g", place))).collect();
    format!("SELECT {} FROM {from} g", counted.join(", "))
}

// the first parent column counted outside the caller's (404, as another's row)
fn parent_refused(row: &tokio_postgres::Row, parents: &[&ParentOwner]) -> Option<Failure> {
    parents.iter().enumerate().find(|(position, _)| row.get::<_, i64>(*position) > 0).map(|(_, parent)| Failure::new(StatusCode::NOT_FOUND, format!("'{}' names no row of '{}' that is yours", parent.column, parent.table)))
}

// on a shared connection, with the write's values
async fn parent_found_refused(client: &deadpool_postgres::Object, parents: &[&ParentOwner], from: &str, place: &str, values: &[(&(dyn ToSql + Sync), Type)]) -> Option<Failure> {
    if parents.is_empty() {
        return None;
    }
    match crate::postgres::rows(client, &parents_counted(parents, from, place), values).await {
        Ok(found) => parent_refused(found.first()?, parents),
        Err(error) => Some(refused(error)),
    }
}

// ` AND <the route's where>` on the table read as each alias, or nothing, and its values: the statement's parameters after its
// own `before` (the same for every alias). Checked at start, so a failure here is Electron's.
fn within<const N: usize>(writable: &Writable, aliases: [&str; N], before: usize) -> Result<([String; N], Vec<String>), Failure> {
    let mut values = Vec::new();
    let mut failed = None;
    let sql = aliases.map(|alias| match writable.fixed.as_ref().map(|fixed| fixed.condition(alias, before)) {
        None => String::new(),
        Some(Ok((sql, built))) => {
            values = built;
            format!(" AND {sql}")
        }
        Some(Err(error)) => {
            failed = Some(error);
            String::new()
        }
    });
    if let Some(error) = failed {
        eprintln!("electron: object: a where checked at start failed: {error}");
        return Err(Failure::internal());
    }
    Ok((sql, values))
}

// a statement's own values, then its where's, each where value sent as text
fn with_within<'a>(own: &[(&'a (dyn ToSql + Sync), Type)], within: &'a [String]) -> Vec<(&'a (dyn ToSql + Sync), Type)> {
    own.iter().cloned().chain(within.iter().map(|value| (value as &(dyn ToSql + Sync), Type::TEXT))).collect()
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

// the rows sent (`$1`), each with its place in the list (`OBJECT_LIST_POSITION_COLUMN`, from 1): a statement answers in the order sent
fn given_in_order(table: &str) -> String {
    format!("(SELECT r.*, e.position AS {OBJECT_LIST_POSITION_COLUMN} FROM jsonb_array_elements($1::text::jsonb) WITH ORDINALITY e(value, position), jsonb_populate_record(NULL::\"{table}\", e.value) r)")
}

// A list refused for a row's content: the first row it fails at, with its refusal. Starts of the list are written in
// transactions rolled back, halving: a start that fails (a value, a check, a unique, a parent) fails in every longer one, so
// at most log2(OBJECT_LIST_MAX) tries, only once refused. `values[0]`: the body, replaced by each start. Any other error on
// the way answers the list's own refusal.
async fn row_refused(app: &AppState, statement: &str, rows: &[serde_json::Value], values: &[(&(dyn ToSql + Sync), Type)], error: tokio_postgres::Error) -> Failure {
    let mut refusal = refused(error);
    let Ok(mut client) = app.pool.get().await else { return refusal };
    // rows[..written] are taken, rows[..failing] refused
    let (mut written, mut failing) = (0, rows.len());
    while failing - written > 1 {
        let middle = written + (failing - written) / 2;
        let body = serde_json::to_string(&rows[..middle]).expect("JSON values are written as JSON");
        let tried: Vec<(&(dyn ToSql + Sync), Type)> = std::iter::once((&body as &(dyn ToSql + Sync), Type::TEXT)).chain(values[1..].iter().cloned()).collect();
        let Ok(transaction) = client.transaction().await else { return refusal };
        let outcome = transaction.query_typed(statement, &tried).await;
        if transaction.rollback().await.is_err() {
            return refusal;
        }
        match outcome {
            Ok(_) => written = middle,
            Err(error) if crate::postgres::is_content_refusal(&error) => (failing, refusal) = (middle, refused(error)),
            Err(_) => return refusal,
        }
    }
    Failure::new(refusal.0, format!("{OBJECT_LIST_KEY} row {failing}: {}", refusal.1))
}

// on a list, a content refusal names its row (`row_refused`); else as every route answers
async fn list_refused(app: &AppState, statement: &str, rows: Option<&[serde_json::Value]>, values: &[(&(dyn ToSql + Sync), Type)], error: tokio_postgres::Error) -> Failure {
    match rows {
        Some(rows) if crate::postgres::is_content_refusal(&error) => row_refused(app, statement, rows, values, error).await,
        _ => refused(error),
    }
}

// The sent rows asked of the route's check_sql (`statement::Checked`), on the connection the write takes, before it: a row refused
// writes none. `body`: the rows as one JSON list. Each column the check names is the row's value where the route takes it
// (unsent: null), else null.
async fn rows_checked(client: &deadpool_postgres::Object, checked: Option<&Checked>, writable: &Writable, table: &str, body: &String, sent: usize, is_list: bool) -> Result<(), Failure> {
    let Some(checked) = checked else { return Ok(()) };
    let columns: Vec<String> = checked.column().iter().map(|(name, datatype)| if writable.field.iter().any(|field| field.name == *name) { format!(", r.\"{name}\"") } else { format!(", NULL::{datatype} AS \"{name}\"") }).collect();
    let source = format!("(SELECT e.position AS {ROW_POSITION}{} FROM jsonb_array_elements(${}::text::jsonb) WITH ORDINALITY e(value, position), jsonb_populate_record(NULL::\"{table}\", e.value) r)", columns.concat(), checked.next_place());
    let found = crate::postgres::rows(client, &checked.statement(&source), &checked.values(&[(body, Type::TEXT)])).await.map_err(refused)?;
    match checked.refused_at(&found, sent)? {
        None => Ok(()),
        Some(position) if is_list => Err(Failure::new(StatusCode::FORBIDDEN, format!("{OBJECT_LIST_KEY} row {position}: not allowed"))),
        Some(_) => Err(Failure::new(StatusCode::FORBIDDEN, "not allowed")),
    }
}

// as a read's rows; a type `encode` cannot write is Electron's failure (the file's datatypes are all known)
fn rows_answered(found: &[tokio_postgres::Row], is_list: bool, writable: &Writable, table: &str) -> Result<Vec<u8>, Failure> {
    writable.answer.rows(found, is_list).ok_or_else(|| {
        eprintln!("electron: object: a column of '{table}' has a type that cannot be written");
        Failure::internal()
    })
}

// one statement: all or none; unsent columns take defaults; answer as the tier reads the table.
// `buffered` (`mode=buffer`, needs `buffer_rows`): written later (`buffer.rs`), answers "buffered". Checked now: body check and NOT NULL left empty; other rules (check, unique, parent, unreadable value) only at write: that row is dropped, printed and logged for its sender.
pub async fn create(app: &AppState, route: &Route, table: &str, given: serde_json::Map<String, serde_json::Value>, caller: Option<i64>, buffered: Option<crate::function::buffer::Sender>, checked: Option<&Checked>) -> Result<Vec<u8>, Failure> {
    let writable = writable(app, route, table, "created in")?;
    let (mut rows, is_list) = rows_given(writable, given)?;
    if rows[0].is_empty() {
        return Err(Failure::bad_request("send at least one column"));
    }
    // buffered: refuse now what can be known now (a buffered row's caller is never told later), before a project's check
    let rows_wanted = match buffered {
        Some(_) => Some(writable.buffer_rows.ok_or_else(|| Failure::bad_request(format!("table '{table}' is not written later here: the route's access has no buffer_rows")))?),
        None => None,
    };
    if buffered.is_some() {
        // creator per row: one statement writes many callers' rows
        if let (true, Some(caller)) = (writable.is_creator_set, caller) {
            for row in &mut rows {
                row.insert(CREATOR_COLUMN.to_string(), caller.into());
            }
        }
        for row in &rows {
            if let Some((column, _)) = writable.not_null.iter().find(|(column, is_filled)| row.get(column).map_or(!is_filled, serde_json::Value::is_null)) {
                return Err(Failure::bad_request(format!("'{column}' cannot be null")));
            }
        }
    }
    let given = format!("jsonb_populate_recordset(NULL::\"{table}\", $1::text::jsonb)");
    let parents = parents_owned(writable, &rows[0].keys().collect::<Vec<_>>());
    // written once: the check and the write read the same text
    let body = serde_json::to_string(&rows).expect("JSON values are written as JSON");
    // buffered: a connection only for a check, so creates wait in the buffer while Postgres cannot be reached
    let client = if checked.is_some() || buffered.is_none() { Some(client(app).await?) } else { None };
    if let (Some(client), Some(_)) = (&client, checked) {
        // a parent not the caller's is Electron's refusal, before the check
        if let Some(failure) = parent_found_refused(client, &parents, &given, "$2::bigint", &[(&body, Type::TEXT), (&caller, Type::INT8)]).await {
            return Err(failure);
        }
        rows_checked(client, checked, writable, table, &body, rows.len(), is_list).await?;
    }
    if let (Some(sender), Some(rows_wanted)) = (buffered, rows_wanted) {
        let columns = rows[0].keys().cloned().collect();
        app.buffer.add(table, columns, rows.into_iter().map(|row| serde_json::Value::Object(row).to_string()).collect(), sender, rows_wanted)?;
        return Ok(format!("\"{OBJECT_BUFFERED}\"").into_bytes());
    }
    let client = client.expect("taken for a write that is not buffered");
    let mut columns: Vec<String> = rows[0].keys().map(|column| format!("\"{column}\"")).collect();
    let mut values: Vec<String> = rows[0].keys().map(|column| format!("r.\"{column}\"")).collect();
    if writable.is_creator_set {
        columns.push(format!("\"{CREATOR_COLUMN}\""));
        values.push("$2::bigint".to_string());
    }
    let held = parents_held(&parents, &given, "$2::bigint").map(|held| format!(" WHERE {held}")).unwrap_or_default();
    // written in the order sent, so answered in it
    let statement = format!("INSERT INTO \"{table}\" AS t ({}) SELECT {} FROM {} r{held} ORDER BY r.{OBJECT_LIST_POSITION_COLUMN} RETURNING {}", columns.join(", "), values.join(", "), given_in_order(table), writable.answer.selected("t"));
    let listed: Vec<serde_json::Value> = rows.into_iter().map(serde_json::Value::Object).collect();
    // kept (`postgres::kept`), types up front; caller unused on a table without `created_by_id`: harmless
    let values: &[(&(dyn ToSql + Sync), Type)] = &[(&body, Type::TEXT), (&caller, Type::INT8)];
    let found = match crate::postgres::rows(&client, &statement, values).await {
        Ok(found) => found,
        Err(error) => return Err(list_refused(app, &statement, is_list.then_some(&listed[..]), values, error).await),
    };
    if found.is_empty() {
        // checked parents counted none outside the caller's this time: one changed between the two statements
        return Err(parent_found_refused(&client, &parents, &given, "$2::bigint", values).await.unwrap_or_else(crate::router::response::changed_meanwhile));
    }
    rows_answered(&found, is_list, writable, table)
}

// body names each row by key; sent columns change (null clears), others unchanged; one statement: all or none. `owner`: /my column that must hold the caller. `caller` written as updater
pub async fn update(app: &AppState, route: &Route, table: &str, given: serde_json::Map<String, serde_json::Value>, caller: i64, owner: Option<&str>, checked: Option<&Checked>) -> Result<Vec<u8>, Failure> {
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
    // changed only if every named row is found (and on /my the caller's, and in the route's where): one statement, all or none
    let ([within_c, within_t], fixed) = within(writable, ["c", "t"], 2)?;
    let found_as = |alias: &str, given: &str| format!("{alias}.\"{key}\" = {given}.\"{key}\"{}{}", owned_by(owner, alias, "$2::bigint"), if alias == "c" { &within_c } else { &within_t });
    let given = format!("jsonb_populate_recordset(NULL::\"{table}\", $1::text::jsonb)");
    let there = format!("SELECT count(*) FROM \"{table}\" c, {given} k WHERE {}", found_as("c", "k"));
    // counted as locked: a row removed concurrently makes the count short, so nothing changes
    let locked = format!("SELECT count(*) FROM (SELECT 1 FROM \"{table}\" c, {given} k WHERE {} FOR UPDATE OF c) locked", found_as("c", "k"));
    let parents = parents_owned(writable, &rows[0].keys().collect::<Vec<_>>());
    let held = parents_held(&parents, &given, "$2::bigint").map(|held| format!(" AND {held}")).unwrap_or_default();
    // answered in the order sent: an UPDATE returns rows in no set order
    let statement = format!(
        "WITH changed AS (UPDATE \"{table}\" AS t SET {} FROM {} r WHERE {} AND ({locked}) = jsonb_array_length($1::text::jsonb){held}{} RETURNING {}, r.{OBJECT_LIST_POSITION_COLUMN}) SELECT * FROM changed ORDER BY {OBJECT_LIST_POSITION_COLUMN}",
        sets.join(", "),
        given_in_order(table),
        found_as("t", "r"),
        caller_noted(writable, "$2::bigint"),
        writable.answer.selected("t")
    );
    let client = client(app).await?;
    let named = i64::try_from(rows.len()).unwrap_or(i64::MAX);
    let listed: Vec<serde_json::Value> = rows.into_iter().map(serde_json::Value::Object).collect();
    let body = serde_json::to_string(&listed).expect("JSON values are written as JSON");
    let values = with_within(&[(&body, Type::TEXT), (&caller, Type::INT8)], &fixed);
    if checked.is_some() {
        // Electron's refusals first: a parent not the caller's, a row missing, not the caller's or outside the route's where
        if let Some(failure) = parent_found_refused(&client, &parents, &given, "$2::bigint", &values[..2]).await {
            return Err(failure);
        }
        let found = crate::postgres::rows(&client, &there, &values).await.map_err(refused)?.first().map_or(0, |row| row.get::<_, i64>(0));
        if found != named {
            return Err(not_found(&client, &there, &values, named, is_list, "", "updated").await);
        }
        rows_checked(&client, checked, writable, table, &body, listed.len(), is_list).await?;
    }
    let found = match crate::postgres::rows(&client, &statement, &values).await {
        Ok(found) => found,
        Err(error) => return Err(list_refused(app, &statement, is_list.then_some(&listed[..]), &values, error).await),
    };
    if found.is_empty() {
        // the parents' count names only the body and the caller
        if let Some(failure) = parent_found_refused(&client, &parents, &given, "$2::bigint", &values[..2]).await {
            return Err(failure);
        }
        return Err(not_found(&client, &there, &values, named, is_list, "", "updated").await);
    }
    rows_answered(&found, is_list, writable, table)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::constant::DEACTIVATED_COLUMN;
    use crate::function::access::{ADMIN_OBJECT_ACTIVATE, ADMIN_OBJECT_DEACTIVATE, MY_OBJECT_ACTIVATE, MY_OBJECT_CREATE, MY_OBJECT_DEACTIVATE, MY_OBJECT_DELETE, MY_OBJECT_IMPORT_CREATE, MY_OBJECT_UPDATE, PUBLIC_OBJECT_CREATE, ROUTE};

    // `DEACTIVATED_COLUMN` only via its own routes: no create, update or import takes them; a switch takes no column
    #[test]
    fn no_object_write_takes_the_columns_that_switch_a_row_off() {
        let schema = crate::postgres::schema::read(&crate::core::repo_schema()).expect("the repo's schema.json is accepted");
        assert!(DEACTIVATED_COLUMN.iter().all(|name| schema.table["test"].column.iter().any(|column| column.name == *name)));
        // admin's write routes reach `test` by default; under the others a project writes it, as here (owner: created_by_id)
        let tried = |text: String, route: &&str| {
            text.replace(&format!(r#""{route}":{{}}"#), &format!(r#""{route}":{{"test":{{}}}}"#))
        };
        let text = [PUBLIC_OBJECT_CREATE, MY_OBJECT_CREATE, MY_OBJECT_UPDATE, MY_OBJECT_DEACTIVATE, MY_OBJECT_ACTIVATE, MY_OBJECT_DELETE, MY_OBJECT_IMPORT_CREATE].iter().fold(crate::core::repo_access(), tried);
        let access = crate::function::access::parse(&text, &schema).expect("the access is accepted");
        let all = writables(&access, &schema);
        for (route, write) in ROUTE.iter().filter_map(|route| Some((route.key, route.write()?))) {
            let table = &all[route]["test"];
            let names: Vec<&str> = table.fields().iter().map(|field| field.name.as_str()).collect();
            assert!(!names.iter().any(|name| DEACTIVATED_COLUMN.contains(name)), "{route}: {names:?}");
            assert_eq!(names.contains(&"title"), write != Write::Named, "{route}");
            assert_eq!(table.key.as_deref(), (write != Write::Create).then_some("id"), "{route}");
        }
        for route in [MY_OBJECT_DEACTIVATE, MY_OBJECT_ACTIVATE, ADMIN_OBJECT_DEACTIVATE, ADMIN_OBJECT_ACTIVATE] {
            let table = &all[route]["test"];
            assert!(table.fields().is_empty() && table.is_deactivator_set && table.is_updater_set, "{route}");
            assert_eq!(table.owner().len(), usize::from(route == MY_OBJECT_DEACTIVATE || route == MY_OBJECT_ACTIVATE), "{route}");
        }
    }
}
