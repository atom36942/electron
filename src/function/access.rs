// `access.json`: which tables a route reaches, and which of their columns. One entry per route
// that takes one, keyed like `api.json` ("GET /my/profile"); under it each table the route may
// touch. A table not written under a route is not reached by it.
// A table names its `blocked_column`: on a read a blocked column is never answered, on a write it
// is refused when sent; every other column is open, a column added later too.
// `users` is written the other way round wherever it is shown to anyone but its owner and an
// admin, and wherever its row is changed (USERS_ALLOW_ROUTE): there it names its
// `allowed_column`, the only columns answered or taken. So a column a project adds to `users`
// is shown to nobody else, and changed by nobody, until someone writes it there. The columns
// Electron fills itself (`SYSTEM_COLUMN`, `USERS_SYSTEM_COLUMN`) are never taken by a route.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::constant::{DEACTIVATED_AT_COLUMN, DEACTIVATED_AT_DATATYPE, DEACTIVATED_BY_COLUMN, DEACTIVATED_BY_DATATYPE, OBJECT_BUFFER_ROWS_LIMIT, LOG_TABLE, SCHEMA_FILE, SYSTEM_COLUMN, USERS_ACTIVE_ONLY, USERS_OWN_ROUTE_COLUMN, USERS_READ_BLOCKED_COLUMN, USERS_SYSTEM_COLUMN};
use crate::postgres::schema::{Schema, TABLE_USERS};
use crate::router::input::{Place, Taken};

pub const MY_PROFILE: &str = "GET /my/profile";
pub const MY_PROFILE_UPDATE: &str = "PUT /my/profile-update";
pub const ADMIN_USER_READ: &str = "GET /admin/user-read";
pub const PUBLIC_USER_READ: &str = "GET /public/user-read";
pub const PRIVATE_USER_READ: &str = "GET /private/user-read";
pub const ADMIN_USER_UPDATE: &str = "PUT /admin/user-update";

pub const PUBLIC_OBJECT_READ: &str = "GET /public/object-read/{table}";
pub const PRIVATE_OBJECT_READ: &str = "GET /private/object-read/{table}";
pub const MY_OBJECT_READ: &str = "GET /my/object-read/{table}";
pub const ADMIN_OBJECT_READ: &str = "GET /admin/object-read/{table}";
pub const PUBLIC_OBJECT_GROUP: &str = "GET /public/object-group/{table}";
pub const PRIVATE_OBJECT_GROUP: &str = "GET /private/object-group/{table}";
pub const MY_OBJECT_GROUP: &str = "GET /my/object-group/{table}";
pub const ADMIN_OBJECT_GROUP: &str = "GET /admin/object-group/{table}";
pub const PUBLIC_OBJECT_EXPORT: &str = "GET /public/object-export/{table}";
pub const PRIVATE_OBJECT_EXPORT: &str = "GET /private/object-export/{table}";
pub const MY_OBJECT_EXPORT: &str = "GET /my/object-export/{table}";
pub const ADMIN_OBJECT_EXPORT: &str = "GET /admin/object-export/{table}";
pub const PUBLIC_OBJECT_CREATE: &str = "POST /public/object-create/{table}";
pub const MY_OBJECT_CREATE: &str = "POST /my/object-create/{table}";
pub const ADMIN_OBJECT_CREATE: &str = "POST /admin/object-create/{table}";
pub const MY_OBJECT_UPDATE: &str = "PUT /my/object-update/{table}";
pub const ADMIN_OBJECT_UPDATE: &str = "PUT /admin/object-update/{table}";
pub const MY_OBJECT_DELETE: &str = "DELETE /my/object-delete/{table}";
pub const ADMIN_OBJECT_IMPORT_CREATE: &str = "POST /admin/object-import-create/{table}";
pub const ADMIN_OBJECT_IMPORT_UPDATE: &str = "PUT /admin/object-import-update/{table}";
pub const ADMIN_OBJECT_IMPORT_DELETE: &str = "POST /admin/object-import-delete/{table}";
pub const ADMIN_OBJECT_DELETE: &str = "DELETE /admin/object-delete/{table}";
pub const MY_OBJECT_DEACTIVATE: &str = "PUT /my/object-deactivate/{table}";
pub const ADMIN_OBJECT_DEACTIVATE: &str = "PUT /admin/object-deactivate/{table}";
pub const ADMIN_OBJECT_ACTIVATE: &str = "PUT /admin/object-activate/{table}";

// What a write route does with the rows of a table.
#[derive(Clone, Copy, PartialEq)]
pub enum Write {
    // new rows, from the columns sent
    Create,
    // rows that are there, each named by the table's key with the columns to change (an update),
    // or in a file whose first line names the key (an import that changes or removes)
    Keyed,
    // rows that are there, named by the table's key alone and nothing else: removed, or switched
    // off or on. No column of the table is sent, so the route takes none
    Named,
}

// Each write route with the read route of its tier (the row it answers is the row as that tier
// reads it) and what it does with the rows.
pub const WRITE_ROUTE: [(&str, &str, Write); 13] = [
    (PUBLIC_OBJECT_CREATE, PUBLIC_OBJECT_READ, Write::Create),
    (MY_OBJECT_CREATE, MY_OBJECT_READ, Write::Create),
    (ADMIN_OBJECT_CREATE, ADMIN_OBJECT_READ, Write::Create),
    (MY_OBJECT_UPDATE, MY_OBJECT_READ, Write::Keyed),
    (ADMIN_OBJECT_UPDATE, ADMIN_OBJECT_READ, Write::Keyed),
    (MY_OBJECT_DEACTIVATE, MY_OBJECT_READ, Write::Named),
    (ADMIN_OBJECT_DEACTIVATE, ADMIN_OBJECT_READ, Write::Named),
    (ADMIN_OBJECT_ACTIVATE, ADMIN_OBJECT_READ, Write::Named),
    (MY_OBJECT_DELETE, MY_OBJECT_READ, Write::Named),
    (ADMIN_OBJECT_DELETE, ADMIN_OBJECT_READ, Write::Named),
    (ADMIN_OBJECT_IMPORT_CREATE, ADMIN_OBJECT_READ, Write::Create),
    (ADMIN_OBJECT_IMPORT_UPDATE, ADMIN_OBJECT_READ, Write::Keyed),
    (ADMIN_OBJECT_IMPORT_DELETE, ADMIN_OBJECT_READ, Write::Keyed),
];

// A route that takes an entry, and what its entry may hold.
struct Route {
    key: &'static str,
    // it reads (a blocked column is not answered) or it writes (a blocked column is refused)
    is_read: bool,
    // it is about `users` alone: no other table may be written under it
    is_users_only: bool,
    // `users` must be written under it (a route of `users`); elsewhere `users` is a relation, if written
    is_users_required: bool,
    // its rows are the caller's own: every table written under it but `users` names its `owner_column`
    is_owned: bool,
    // it writes rows of any table written under it: never `users` or the log, which Electron writes
    is_object_write: bool,
    // it changes a row that is there: the table has one key column and is not update disabled
    is_update: bool,
    // it removes rows: the table has one key column, is not delete disabled, and no column is blocked
    is_delete: bool,
    // it switches rows off or on: the table has `deactivated_at`, and no column is blocked
    is_switch: bool,
    // it reads a table with no relations (a file, groups): never `users`, which no object route
    // reads and which only a relation could bring
    is_export: bool,
}

const fn route(key: &'static str, is_read: bool, is_users_only: bool, is_users_required: bool, is_owned: bool) -> Route {
    Route { key, is_read, is_users_only, is_users_required, is_owned, is_object_write: false, is_update: false, is_delete: false, is_switch: false, is_export: false }
}

const fn object_write(key: &'static str, is_owned: bool, is_update: bool) -> Route {
    Route { key, is_read: false, is_users_only: false, is_users_required: false, is_owned, is_object_write: true, is_update, is_delete: false, is_switch: false, is_export: false }
}

const fn object_export(key: &'static str, is_owned: bool) -> Route {
    Route { key, is_read: true, is_users_only: false, is_users_required: false, is_owned, is_object_write: false, is_update: false, is_delete: false, is_switch: false, is_export: true }
}

const fn object_delete(key: &'static str, is_owned: bool) -> Route {
    Route { key, is_read: false, is_users_only: false, is_users_required: false, is_owned, is_object_write: true, is_update: false, is_delete: true, is_switch: false, is_export: false }
}

// (a row switched off or on is a row changed: what an update asks of the table is asked here too)
const fn object_switch(key: &'static str, is_owned: bool) -> Route {
    Route { key, is_read: false, is_users_only: false, is_users_required: false, is_owned, is_object_write: true, is_update: true, is_delete: false, is_switch: true, is_export: false }
}

const ROUTE: [Route; 31] = [
    // (off as shipped, with no table: a project that shows users to everyone writes which columns)
    route(PUBLIC_USER_READ, true, false, false, false),
    route(PUBLIC_OBJECT_READ, true, false, false, false),
    object_export(PUBLIC_OBJECT_GROUP, false),
    object_export(PUBLIC_OBJECT_EXPORT, false),
    object_write(PUBLIC_OBJECT_CREATE, false, false),
    route(PRIVATE_USER_READ, true, false, true, false),
    route(PRIVATE_OBJECT_READ, true, false, false, false),
    object_export(PRIVATE_OBJECT_GROUP, false),
    object_export(PRIVATE_OBJECT_EXPORT, false),
    route(MY_PROFILE, true, true, true, false),
    route(MY_PROFILE_UPDATE, false, true, true, false),
    route(MY_OBJECT_READ, true, false, false, true),
    object_export(MY_OBJECT_GROUP, true),
    object_export(MY_OBJECT_EXPORT, true),
    object_write(MY_OBJECT_CREATE, false, false),
    object_write(MY_OBJECT_UPDATE, true, true),
    object_switch(MY_OBJECT_DEACTIVATE, true),
    object_delete(MY_OBJECT_DELETE, true),
    route(ADMIN_USER_READ, true, false, true, false),
    route(ADMIN_USER_UPDATE, false, true, true, false),
    route(ADMIN_OBJECT_READ, true, false, false, false),
    object_export(ADMIN_OBJECT_GROUP, false),
    object_export(ADMIN_OBJECT_EXPORT, false),
    object_write(ADMIN_OBJECT_CREATE, false, false),
    object_write(ADMIN_OBJECT_UPDATE, false, true),
    object_switch(ADMIN_OBJECT_DEACTIVATE, false),
    object_switch(ADMIN_OBJECT_ACTIVATE, false),
    object_delete(ADMIN_OBJECT_DELETE, false),
    object_write(ADMIN_OBJECT_IMPORT_CREATE, false, false),
    object_write(ADMIN_OBJECT_IMPORT_UPDATE, false, true),
    object_delete(ADMIN_OBJECT_IMPORT_DELETE, false),
];

// The routes that read rows through the read engine: (key, the condition every `users` row read
// meets). Only an admin is shown a deactivated user.
pub const READ_ROUTE: [(&str, Option<&str>); 15] = [
    (PUBLIC_USER_READ, Some(USERS_ACTIVE_ONLY)),
    (PUBLIC_OBJECT_READ, Some(USERS_ACTIVE_ONLY)),
    (PRIVATE_USER_READ, Some(USERS_ACTIVE_ONLY)),
    (PRIVATE_OBJECT_READ, Some(USERS_ACTIVE_ONLY)),
    (MY_OBJECT_READ, Some(USERS_ACTIVE_ONLY)),
    (ADMIN_USER_READ, None),
    (ADMIN_OBJECT_READ, None),
    (PUBLIC_OBJECT_GROUP, None),
    (PRIVATE_OBJECT_GROUP, None),
    (MY_OBJECT_GROUP, None),
    (ADMIN_OBJECT_GROUP, None),
    (PUBLIC_OBJECT_EXPORT, None),
    (PRIVATE_OBJECT_EXPORT, None),
    (MY_OBJECT_EXPORT, None),
    (ADMIN_OBJECT_EXPORT, None),
];

// Where `users` names `allowed_column`, and no `blocked_column`: the reads that show a user to
// others (the user reads of /public and /private, and an object read of /public, /private or
// /my, which reaches `users` by a relation), and the two routes that change a user's row. The
// caller's own row (/my/profile) and an admin's reads name `blocked_column`, like every table.
const USERS_ALLOW_ROUTE: [&str; 7] = [PUBLIC_USER_READ, PUBLIC_OBJECT_READ, PRIVATE_USER_READ, PRIVATE_OBJECT_READ, MY_OBJECT_READ, MY_PROFILE_UPDATE, ADMIN_USER_UPDATE];

fn is_users_allowed(key: &str, table: &str) -> bool {
    table == TABLE_USERS && USERS_ALLOW_ROUTE.contains(&key)
}

// What to write for a table under a route, for the refusal of an entry written the other way.
fn listing_wanted(key: &str, table: &str) -> String {
    if !is_users_allowed(key, table) {
        return format!("names blocked_column here, and no allowed_column (which is only for '{TABLE_USERS}' where it is shown to others or changed): write {{\"{table}\": {{\"blocked_column\": [{}]}}}}", if table == TABLE_USERS { "\"password\"" } else { "" });
    }
    if key.starts_with("GET ") {
        format!("is shown to others here, so it names allowed_column, the only columns answered, and no blocked_column: write {{\"{TABLE_USERS}\": {{\"allowed_column\": [\"id\", \"name\"]}}}}")
    } else {
        format!("is changed here, so it names allowed_column, the only columns the route takes, and no blocked_column: write {{\"{TABLE_USERS}\": {{\"allowed_column\": [\"name\", \"email\", \"mobile\"]}}}}")
    }
}

// A rule as the file writes it: `blocked_column`, or for `users` under USERS_ALLOW_ROUTE `allowed_column`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    blocked_column: Option<Vec<String>>,
    allowed_column: Option<Vec<String>>,
    owner_column: Option<Vec<String>>,
    buffer_rows: Option<usize>,
}

// A rule as the server keeps it: what is allowed is turned into what is blocked, every other column.
pub struct Rule {
    pub blocked_column: Vec<String>,
    // only under a /my route, and there always: the columns that make a row the caller's, the
    // one used when the caller names none (`owner=`) first
    pub owner_column: Option<Vec<String>>,
    // only under an object create route: the table may be written later there (`mode=buffer`,
    // `buffer.rs`), and this many rows of it waiting are written at once
    pub buffer_rows: Option<usize>,
}

pub type Access = BTreeMap<String, BTreeMap<String, Rule>>;

pub fn parse(text: &str, schema: &Schema) -> Result<Access, Vec<String>> {
    let entries: BTreeMap<String, serde_json::Value> = serde_json::from_str(text).map_err(|error| vec![format!("not a valid access file: {error}")])?;
    let mut access = Access::new();
    let mut errors = Vec::new();
    // each entry is read alone, so a wrong one is named by its route
    for (key, value) in entries {
        let written = match serde_json::from_value::<BTreeMap<String, Written>>(value) {
            Ok(written) => written,
            Err(error) => {
                errors.push(format!("'{key}': {error}"));
                continue;
            }
        };
        let mut entry = BTreeMap::new();
        for (name, Written { blocked_column, allowed_column, owner_column, buffer_rows }) in written {
            let blocked_column = match (blocked_column, allowed_column, is_users_allowed(&key, &name)) {
                (Some(blocked), None, false) => blocked,
                (None, Some(allowed), true) => {
                    // (a table that is not in the schema is said so below, once, not column by column)
                    let (known, is_known) = schema.table.get(name.as_str()).map_or((&[][..], false), |table| (&table.column[..], true));
                    for (position, column) in allowed.iter().enumerate() {
                        if is_known && !known.iter().any(|known| &known.name == column) {
                            errors.push(format!("'{key}': table '{name}' has no column '{column}'"));
                        }
                        if allowed[..position].contains(column) {
                            errors.push(format!("'{key}': table '{name}' allows '{column}' twice"));
                        }
                    }
                    known.iter().map(|column| column.name.clone()).filter(|column| !allowed.contains(column)).collect()
                }
                _ => {
                    errors.push(format!("'{key}': table '{name}' {}", listing_wanted(&key, &name)));
                    continue;
                }
            };
            entry.insert(name, Rule { blocked_column, owner_column, buffer_rows });
        }
        access.insert(key, entry);
    }
    if errors.is_empty() {
        errors = check(&access, schema);
    }
    if errors.is_empty() { Ok(access) } else { Err(errors) }
}

// Every route that takes an entry has one and no other route does; a table and a column named
// are in `schema.json`; and what must never be read or sent through these routes is not open.
fn check(access: &Access, schema: &Schema) -> Vec<String> {
    let mut errors = Vec::new();
    for key in access.keys().filter(|key| !ROUTE.iter().any(|route| route.key == *key)) {
        errors.push(format!("entry '{key}' has no route that takes one ({})", ROUTE.iter().map(|route| route.key).collect::<Vec<_>>().join(", ")));
    }
    for Route { key, is_read, is_users_only, is_users_required, is_owned, is_object_write, is_update, is_delete, is_switch, is_export } in ROUTE {
        let Some(entry) = access.get(key) else {
            errors.push(format!("route '{key}' has no entry"));
            continue;
        };
        for (name, rule) in entry {
            let Some(table) = schema.table.get(name.as_str()) else {
                errors.push(format!("'{key}': table '{name}' is not in '{SCHEMA_FILE}'"));
                continue;
            };
            if is_users_only && name != TABLE_USERS {
                errors.push(format!("'{key}': the route takes only table '{TABLE_USERS}', not '{name}'"));
            }
            if is_object_write && (name == TABLE_USERS || name == LOG_TABLE) {
                errors.push(format!("'{key}': table '{name}' is never written through an object route"));
            }
            if is_export && name == TABLE_USERS {
                errors.push(format!("'{key}': table '{name}' is not read through this route (it has its own routes)"));
            }
            if is_delete && table.is_delete_disabled {
                errors.push(format!("'{key}': table '{name}' is delete disabled in '{SCHEMA_FILE}'"));
            }
            match rule.buffer_rows {
                Some(_) if !is_object_write || is_update || is_delete || is_switch => errors.push(format!("'{key}': table '{name}': buffer_rows is only for a table under an object create route")),
                Some(rows) if !(1..=OBJECT_BUFFER_ROWS_LIMIT).contains(&rows) => errors.push(format!("'{key}': table '{name}': buffer_rows is a number from 1 to {OBJECT_BUFFER_ROWS_LIMIT}")),
                _ => {}
            }
            if is_delete && !rule.blocked_column.is_empty() {
                errors.push(format!("'{key}': table '{name}': blocked_column is empty for a delete, which takes no column"));
            }
            if is_switch {
                if !rule.blocked_column.is_empty() {
                    errors.push(format!("'{key}': table '{name}': blocked_column is empty for a deactivate or activate, which takes no column"));
                }
                let datatype = |wanted: &str| table.column.iter().find(|column| column.name == wanted).map(|column| column.datatype.as_str());
                if datatype(DEACTIVATED_AT_COLUMN) != Some(DEACTIVATED_AT_DATATYPE) {
                    errors.push(format!("'{key}': table '{name}' needs a column '{DEACTIVATED_AT_COLUMN}' of type {DEACTIVATED_AT_DATATYPE}, which says a row is switched off"));
                }
                if datatype(DEACTIVATED_BY_COLUMN).is_some_and(|datatype| datatype != DEACTIVATED_BY_DATATYPE) {
                    errors.push(format!("'{key}': table '{name}': column '{DEACTIVATED_BY_COLUMN}' must be of type {DEACTIVATED_BY_DATATYPE}, the user who switched the row off"));
                }
            }
            if (is_update || is_delete) && table.primary_key.len() != 1 {
                errors.push(format!("'{key}': table '{name}' needs a primary key of one column, which names the row"));
            }
            if is_update && table.is_update_disabled {
                errors.push(format!("'{key}': table '{name}' is update disabled in '{SCHEMA_FILE}'"));
            }
            // whose row it is: said only where rows are the caller's own, and there always (`users` has no owner)
            match (&rule.owner_column, is_owned && name != TABLE_USERS) {
                (Some(_), false) => errors.push(format!("'{key}': table '{name}': owner_column is only for a table under a /my object route")),
                (None, true) => errors.push(format!("'{key}': table '{name}' needs owner_column, the columns that make a row the caller's")),
                (Some(owners), true) if owners.is_empty() => errors.push(format!("'{key}': table '{name}': owner_column names at least one column")),
                (Some(owners), true) => {
                    for (position, column) in owners.iter().enumerate() {
                        if !table.column.iter().any(|known| &known.name == column && known.datatype == "bigint") {
                            errors.push(format!("'{key}': table '{name}': owner column '{column}' is not a bigint column of the table"));
                        }
                        if owners[..position].contains(column) {
                            errors.push(format!("'{key}': table '{name}' names owner column '{column}' twice"));
                        }
                    }
                }
                (None, false) => {}
            }
            for (position, column) in rule.blocked_column.iter().enumerate() {
                if !table.column.iter().any(|known| &known.name == column) {
                    errors.push(format!("'{key}': table '{name}' has no column '{column}'"));
                }
                if rule.blocked_column[..position].contains(column) {
                    errors.push(format!("'{key}': table '{name}' blocks '{column}' twice"));
                }
            }
        }
        if is_object_write || is_export {
            continue;
        }
        // what of `users` is never read, and never changed through an update of the row
        let Some(users) = schema.table.get(TABLE_USERS) else { continue };
        let Some(rule) = entry.get(TABLE_USERS) else {
            if is_users_required {
                errors.push(format!("'{key}': table '{TABLE_USERS}' has no entry"));
            }
            continue;
        };
        // (said as the entry is written: a column left open by a block list, or named by an allow list)
        let open = |column: &str| users.column.iter().any(|known| known.name == column) && !rule.blocked_column.iter().any(|blocked| blocked == column);
        let refused = |column: &str, why: &str| if is_users_allowed(key, TABLE_USERS) { format!("'{key}': table '{TABLE_USERS}' cannot allow '{column}' ({why})") } else { format!("'{key}': table '{TABLE_USERS}' must block '{column}' ({why})") };
        if is_read {
            errors.extend(USERS_READ_BLOCKED_COLUMN.iter().filter(|column| open(column)).map(|column| refused(column, "it is never read")));
        } else {
            errors.extend(USERS_OWN_ROUTE_COLUMN.iter().filter(|column| open(column)).map(|column| refused(column, "it has its own route")));
            errors.extend(SYSTEM_COLUMN.iter().chain(&USERS_SYSTEM_COLUMN).filter(|column| open(column)).map(|column| refused(column, "Electron fills it itself")));
        }
    }
    errors
}

fn blocked<'a>(access: &'a Access, route: &str, table: &str) -> &'a [String] {
    access.get(route).and_then(|entry| entry.get(table)).map_or(&[][..], |rule| &rule.blocked_column)
}

// A row of `users` (named `u` in the statement) as JSON text without what the route blocks.
pub fn users_row(access: &Access, route: &str) -> String {
    let names: Vec<String> = blocked(access, route, TABLE_USERS).iter().map(|column| format!("'{}'", column.replace('\'', "''"))).collect();
    format!("(to_jsonb(u) - ARRAY[{}]::text[])::text", names.join(", "))
}

// The columns of `users` an update route takes, each with its datatype, in the table's order:
// the ones the route's entry allows (startup refuses one Electron fills itself, and one that has
// its own route, among them).
pub fn users_update_column(access: &Access, schema: &Schema, route: &str) -> Vec<(String, String)> {
    let columns = schema.table.get(TABLE_USERS).map_or(&[][..], |table| &table.column);
    let blocked = blocked(access, route, TABLE_USERS);
    columns
        .iter()
        .filter(|column| !blocked.contains(&column.name))
        .map(|column| (column.name.clone(), column.datatype.clone()))
        .collect()
}

// The same columns as fields of the route's body, each of its column's kind and none required:
// what the body's other keys (`*`) are checked against, and what the API list shows.
pub fn users_update_taken(access: &Access, schema: &Schema, route: &str) -> Vec<Taken> {
    users_update_column(access, schema, route).into_iter().map(|(name, datatype)| Taken { name, datatype, is_required: false, place: Place::Body }).collect()
}

// The tables a read route may reach, each with the columns it may read; `users_only` is the
// condition every row of `users` read through it meets (not on a user route that shows
// `deactivated_at`).
pub fn read_tables(access: &Access, schema: &Schema, route: &str, users_only: Option<&'static str>) -> crate::function::read::Tables {
    let mut tables = crate::function::read::Tables::new();
    for (name, rule) in access.get(route).into_iter().flatten() {
        let Some(table) = schema.table.get(name.as_str()) else { continue };
        let column: Vec<(String, String)> = table.column.iter().filter(|column| !rule.blocked_column.contains(&column.name)).map(|column| (column.name.clone(), column.datatype.clone())).collect();
        // a user route that lets `deactivated_at` be read answers deactivated users too: the caller
        // sees who they are and leaves them out with a filter when it wants only the active
        let is_deactivated_shown = [PUBLIC_USER_READ, PRIVATE_USER_READ].contains(&route) && column.iter().any(|(name, _)| name == DEACTIVATED_AT_COLUMN);
        let key = match table.primary_key.as_slice() {
            [key] => Some(key.clone()),
            _ => None,
        };
        // kept for as long as the server runs, like the routes themselves
        let name: &'static str = Box::leak(name.clone().into_boxed_str());
        let owner = rule.owner_column.clone().unwrap_or_default();
        let not_null = table.column.iter().filter(|column| column.is_not_null || table.primary_key.contains(&column.name)).map(|column| column.name.clone()).collect();
        tables.insert(name, crate::function::read::Table { name: name.to_string(), column, key, not_null, only: users_only.filter(|_| name == TABLE_USERS && !is_deactivated_shown), owner });
    }
    tables
}

// What the users routes use, made once at startup.
pub struct Users {
    // the row as the owner reads it, and as an admin reads it
    pub my_row: String,
    pub admin_row: String,
    // the columns the owner changes on their own row
    pub my_update_column: Vec<String>,
    // what the two update routes take beside what their entries declare: the columns allowed
    // for each (`allowed_column`), known only once the files are read
    pub my_update: Vec<Taken>,
    pub admin_update: Vec<Taken>,
}

impl Users {
    pub fn new(access: &Access, schema: &Schema) -> Users {
        Users {
            my_row: users_row(access, MY_PROFILE),
            admin_row: users_row(access, ADMIN_USER_READ),
            my_update_column: users_update_column(access, schema, MY_PROFILE_UPDATE).into_iter().map(|(name, _)| name).collect(),
            my_update: users_update_taken(access, schema, MY_PROFILE_UPDATE),
            admin_update: users_update_taken(access, schema, ADMIN_USER_UPDATE),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema() -> Schema {
        crate::postgres::schema::read(&crate::core::repo_schema()).expect("the repo's schema.json is accepted")
    }

    fn refused(text: &str) -> Vec<String> {
        parse(text, &schema()).err().expect("the access file is refused")
    }

    // A table written under an object route is read without its blocked columns, with the owner
    // columns the file names; `users` there is only what a relation may bring, has no owner, and
    // under /my, as under /public and /private, is another user's row: the columns allowed.
    #[test]
    fn a_table_written_under_an_object_route_is_reached() {
        let text = crate::core::repo_access().replace(r#""GET /my/object-read/{table}":{"test":{"blocked_column":[],"owner_column":["created_by_id"]}}"#, r#""GET /my/object-read/{table}": {"message": {"blocked_column": ["description"], "owner_column": ["received_by_id", "created_by_id"]}, "users": {"allowed_column": ["id", "name"]}}"#);
        let (schema, access) = (schema(), parse(&text, &schema()).expect("the changed file is accepted"));
        let tables = read_tables(&access, &schema, MY_OBJECT_READ, Some(USERS_ACTIVE_ONLY));
        // another user reached by a relation is shown by the columns allowed, and no other
        assert_eq!(tables[TABLE_USERS].column.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["id", "name"]);
        // whose row it is: what the file names for the table under that route, in its order
        assert_eq!(tables["message"].owner, ["received_by_id", "created_by_id"]);
        assert!(!tables["message"].column.iter().any(|(name, _)| name == "description") && tables["message"].only.is_none());
        assert!(tables[TABLE_USERS].owner.is_empty() && tables[TABLE_USERS].only == Some(USERS_ACTIVE_ONLY) && !tables.contains_key("test"));
        // the repo's file opens the table `test` on every tier, whole, so the routes can be tried
        for route in [PUBLIC_OBJECT_READ, PRIVATE_OBJECT_READ, ADMIN_OBJECT_READ] {
            let tables = read_tables(&access, &schema, route, None);
            assert!(tables.len() == 1 && tables["test"].column.len() == schema.table["test"].column.len(), "{route}");
        }
    }

    // Users are shown to others by the columns allowed, not by the ones blocked: as shipped, to
    // nobody without a token, and to a logged-in caller `id`, `username` and `name`, never a
    // deactivated user. Where they are shown, the file says which columns, and only that way.
    #[test]
    fn users_are_shown_to_others_by_the_columns_allowed() {
        let (schema, access) = (schema(), parse(&crate::core::repo_access(), &schema()).expect("the repo's access.json is accepted"));
        let only = |route: &str| READ_ROUTE.iter().find(|(key, _)| *key == route).unwrap().1;
        assert!(read_tables(&access, &schema, PUBLIC_USER_READ, only(PUBLIC_USER_READ)).is_empty());
        let tables = read_tables(&access, &schema, PRIVATE_USER_READ, only(PRIVATE_USER_READ));
        assert_eq!(tables[TABLE_USERS].column.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["id", "username", "name"]);
        assert_eq!(tables[TABLE_USERS].only, Some(USERS_ACTIVE_ONLY));
        // written among the allowed columns, `deactivated_at` shows the deactivated users too
        let shown = parse(&crate::core::access(r#"{"GET /private/user-read": {"users": {"allowed_column": ["id", "username", "name", "deactivated_at"]}}}"#).unwrap(), &schema).unwrap();
        assert_eq!(read_tables(&shown, &schema, PRIVATE_USER_READ, only(PRIVATE_USER_READ))[TABLE_USERS].only, None);

        let with = |rule: &str| crate::core::repo_access().replace(r#"{"users":{"allowed_column":["id","username","name"]}}"#, rule);
        assert_eq!(refused(&with(r#"{"users": {"blocked_column": ["password"]}}"#)), ["'GET /private/user-read': table 'users' is shown to others here, so it names allowed_column, the only columns answered, and no blocked_column: write {\"users\": {\"allowed_column\": [\"id\", \"name\"]}}"]);
        assert_eq!(refused(&with(r#"{"users": {"allowed_column": ["id", "password", "nothing", "id"]}}"#)), ["'GET /private/user-read': table 'users' has no column 'nothing'", "'GET /private/user-read': table 'users' allows 'id' twice"]);
        assert_eq!(refused(&with(r#"{"users": {"allowed_column": ["id", "password"]}}"#)), ["'GET /private/user-read': table 'users' cannot allow 'password' (it is never read)"]);
        // a user reached by a relation under /my is another user too: a block list there is refused, with what to write
        let related = |rule: &str| crate::core::repo_access().replace(r#""GET /my/object-read/{table}":{"test":{"blocked_column":[],"owner_column":["created_by_id"]}}"#, &format!(r#""GET /my/object-read/{{table}}": {{"test": {{"blocked_column": [], "owner_column": ["created_by_id"]}}, "users": {rule}}}"#));
        assert!(parse(&related(r#"{"allowed_column": ["id", "name"]}"#), &schema).is_ok());
        assert_eq!(refused(&related(r#"{"blocked_column": ["password"]}"#)), ["'GET /my/object-read/{table}': table 'users' is shown to others here, so it names allowed_column, the only columns answered, and no blocked_column: write {\"users\": {\"allowed_column\": [\"id\", \"name\"]}}"]);
        // the caller's own row and an admin's reads name what is blocked, as every other table does everywhere
        assert_eq!(refused(&crate::core::repo_access().replace(r#""GET /admin/user-read":{"users":{"blocked_column":["password"]}}"#, r#""GET /admin/user-read": {"users": {"allowed_column": ["id"]}}"#)), ["'GET /admin/user-read': table 'users' names blocked_column here, and no allowed_column (which is only for 'users' where it is shown to others or changed): write {\"users\": {\"blocked_column\": [\"password\"]}}"]);
        assert_eq!(refused(&crate::core::repo_access().replace(r#""GET /private/object-read/{table}":{"test":{"blocked_column":[]}}"#, r#""GET /private/object-read/{table}": {"test": {"allowed_column": ["id"]}}"#)), ["'GET /private/object-read/{table}': table 'test' names blocked_column here, and no allowed_column (which is only for 'users' where it is shown to others or changed): write {\"test\": {\"blocked_column\": []}}"]);
    }

    // The repo's access.json: the owner changes their name, email and mobile, an admin also the
    // parent, and nobody reads the password.
    #[test]
    fn the_repo_file_gives_the_users_routes_their_columns() {
        let (schema, access) = (schema(), parse(&crate::core::repo_access(), &schema()).expect("the repo's access.json is accepted"));
        let names = |route: &str| users_update_column(&access, &schema, route).into_iter().map(|(name, _)| name).collect::<Vec<_>>();
        assert_eq!(names(MY_PROFILE_UPDATE), ["name", "email", "mobile"]);
        assert_eq!(names(ADMIN_USER_UPDATE), ["name", "email", "mobile", "parent_id"]);
        assert_eq!(users_row(&access, MY_PROFILE), "(to_jsonb(u) - ARRAY['password']::text[])::text");
        let tables = read_tables(&access, &schema, ADMIN_USER_READ, None);
        assert!(tables.len() == 1 && tables[TABLE_USERS].column.len() == schema.table[TABLE_USERS].column.len() - 1 && !tables[TABLE_USERS].column.iter().any(|(name, _)| name == "password"));
    }

    // A user's row is changed by the columns allowed, and no other: a column a project adds to
    // `users` is taken by neither update route until its entry names it, and a column that has
    // its own route, or that Electron fills itself, can never be named.
    #[test]
    fn a_users_row_is_changed_only_by_the_columns_allowed() {
        let text = crate::core::repo_schema().replace(r#"{"name":"parent_id","datatype":"bigint","#, r#"{"name": "company_id", "datatype": "bigint", "is_not_null": false, "default": null, "identity": null, "old_name": null}, {"name": "parent_id", "datatype": "bigint","#);
        let schema = crate::postgres::schema::read(&text).expect("the schema with one more column is accepted");
        let names = |access: &Access, route: &str| users_update_column(access, &schema, route).into_iter().map(|(name, _)| name).collect::<Vec<_>>();
        // as shipped, the new column is open to neither the owner nor an admin
        let shipped = parse(&crate::core::repo_access(), &schema).expect("the repo's access.json is accepted");
        assert_eq!((names(&shipped, MY_PROFILE_UPDATE), names(&shipped, ADMIN_USER_UPDATE)), (vec!["name".to_string(), "email".to_string(), "mobile".to_string()], vec!["name".to_string(), "email".to_string(), "mobile".to_string(), "parent_id".to_string()]));
        // an admin changes it once the project writes it there; the owner still does not
        let with = |route: &str, rule: &str| {
            let mut whole: serde_json::Value = serde_json::from_str(&crate::core::repo_access()).unwrap();
            whole[route] = serde_json::from_str(rule).unwrap();
            whole.to_string()
        };
        let opened = parse(&with(ADMIN_USER_UPDATE, r#"{"users": {"allowed_column": ["name", "company_id"]}}"#), &schema).expect("the changed file is accepted");
        assert_eq!((names(&opened, MY_PROFILE_UPDATE), names(&opened, ADMIN_USER_UPDATE)), (vec!["name".to_string(), "email".to_string(), "mobile".to_string()], vec!["name".to_string(), "company_id".to_string()]));
        let refused = |route: &str, rule: &str| parse(&with(route, rule), &schema).err().expect("the access file is refused");
        // a block list would leave every column added later open: refused, with what to write
        assert_eq!(refused(MY_PROFILE_UPDATE, r#"{"users": {"blocked_column": ["parent_id", "username", "password", "role", "permissions", "deactivated_at", "deactivated_by_id", "deactivated_reason"]}}"#), ["'PUT /my/profile-update': table 'users' is changed here, so it names allowed_column, the only columns the route takes, and no blocked_column: write {\"users\": {\"allowed_column\": [\"name\", \"email\", \"mobile\"]}}"]);
        assert_eq!(refused(ADMIN_USER_UPDATE, r#"{"users": {"allowed_column": ["name", "role", "password", "id", "last_active_at", "nothing"]}}"#), [
            "'PUT /admin/user-update': table 'users' has no column 'nothing'",
        ]);
        assert_eq!(refused(ADMIN_USER_UPDATE, r#"{"users": {"allowed_column": ["name", "role", "password", "id", "last_active_at"]}}"#), [
            "'PUT /admin/user-update': table 'users' cannot allow 'password' (it has its own route)",
            "'PUT /admin/user-update': table 'users' cannot allow 'role' (it has its own route)",
            "'PUT /admin/user-update': table 'users' cannot allow 'id' (Electron fills it itself)",
            "'PUT /admin/user-update': table 'users' cannot allow 'last_active_at' (Electron fills it itself)",
        ]);
        // nothing allowed: the route takes no column (a project that lets no profile be changed)
        assert!(names(&parse(&with(MY_PROFILE_UPDATE, r#"{"users": {"allowed_column": []}}"#), &schema).unwrap(), MY_PROFILE_UPDATE).is_empty());
    }

    // A project blocks more: a column of its own is then not read, and one it does not allow is not taken by the update.
    #[test]
    fn a_project_blocks_more_columns_and_tables_are_closed_unless_written() {
        let text = crate::core::repo_access().replace(r#""GET /admin/user-read":{"users":{"blocked_column":["password"]}}"#, r#""GET /admin/user-read": {"users": {"blocked_column": ["password", "mobile"]}, "message": {"blocked_column": []}}"#).replace(r#""PUT /my/profile-update":{"users":{"allowed_column":["name","email","mobile"]}}"#, r#""PUT /my/profile-update": {"users": {"allowed_column": ["mobile", "name"]}}"#);
        let (schema, access) = (schema(), parse(&text, &schema()).expect("the changed file is accepted"));
        assert_eq!(users_update_column(&access, &schema, MY_PROFILE_UPDATE).into_iter().map(|(name, _)| name).collect::<Vec<_>>(), ["name", "mobile"]);
        let tables = read_tables(&access, &schema, ADMIN_USER_READ, None);
        assert!(tables.contains_key("message") && !tables.contains_key("test"));
        assert!(!tables[TABLE_USERS].column.iter().any(|(name, _)| name == "mobile"));
        assert_eq!(users_row(&access, ADMIN_USER_READ), "(to_jsonb(u) - ARRAY['password', 'mobile']::text[])::text");
    }

    #[test]
    fn every_problem_of_the_file_is_named() {
        assert!(refused("[]")[0].starts_with("not a valid access file"));
        assert_eq!(refused(r#"{"GET /my/profile": {"users": {"blocked": []}}}"#), ["'GET /my/profile': unknown field `blocked`, expected one of `blocked_column`, `allowed_column`, `owner_column`, `buffer_rows`"]);
        let entry = |read: &str| format!(r#"{{"GET /my/profile": {read}, "PUT /my/profile-update": {{"users": {{"allowed_column": ["name", "role", "email"]}}}}, "GET /admin/user-read": {{"users": {{"blocked_column": ["password"]}}}}, "GET /public/user-read": {{"users": {{"allowed_column": ["id"]}}}}, "GET /private/user-read": {{"users": {{"allowed_column": ["id"]}}}}, "GET /public/object-read/{{table}}": {{}}, "GET /private/object-read/{{table}}": {{"users": {{"allowed_column": ["id", "password"]}}}}, "GET /my/object-read/{{table}}": {{"users": {{"allowed_column": ["id", "password"]}}}}, "GET /admin/object-read/{{table}}": {{}}, "POST /public/object-create/{{table}}": {{"users": {{"blocked_column": []}}, "log_api": {{"blocked_column": []}}}}, "POST /my/object-create/{{table}}": {{}}, "POST /admin/object-create/{{table}}": {{}}, "PUT /my/object-update/{{table}}": {{}}, "PUT /admin/object-update/{{table}}": {{}}, "PUT /my/object-deactivate/{{table}}": {{}}, "PUT /admin/object-deactivate/{{table}}": {{}}, "PUT /admin/object-activate/{{table}}": {{}}, "DELETE /my/object-delete/{{table}}": {{}}, "DELETE /admin/object-delete/{{table}}": {{}}, "GET /public/object-export/{{table}}": {{}}, "GET /private/object-export/{{table}}": {{}}, "GET /my/object-export/{{table}}": {{}}, "GET /admin/object-export/{{table}}": {{"users": {{"blocked_column": ["password"]}}}}, "GET /public/object-group/{{table}}": {{}}, "GET /private/object-group/{{table}}": {{}}, "GET /my/object-group/{{table}}": {{}}, "GET /admin/object-group/{{table}}": {{}}, "POST /admin/object-import-create/{{table}}": {{}}, "PUT /admin/object-import-update/{{table}}": {{}}, "POST /admin/object-import-delete/{{table}}": {{}}}}"#);
        assert_eq!(
            refused(&entry(r#"{"users": {"blocked_column": ["nothing", "name", "name"]}, "test": {"blocked_column": []}, "none": {"blocked_column": []}}"#)),
            [
                "'POST /public/object-create/{table}': table 'log_api' is never written through an object route",
                "'POST /public/object-create/{table}': table 'users' is never written through an object route",
                "'GET /private/object-read/{table}': table 'users' cannot allow 'password' (it is never read)",
                "'GET /my/profile': table 'none' is not in 'schema.json'",
                "'GET /my/profile': the route takes only table 'users', not 'test'",
                "'GET /my/profile': table 'users' has no column 'nothing'",
                "'GET /my/profile': table 'users' blocks 'name' twice",
                "'GET /my/profile': table 'users' must block 'password' (it is never read)",
                "'PUT /my/profile-update': table 'users' cannot allow 'role' (it has its own route)",
                "'GET /my/object-read/{table}': table 'users' cannot allow 'password' (it is never read)",
                "route 'PUT /admin/user-update' has no entry",
                "'GET /admin/object-export/{table}': table 'users' is not read through this route (it has its own routes)",
            ]
        );
        assert_eq!(refused(&crate::core::repo_access().replace(r#""GET /my/profile":{"users":{"blocked_column":["password"]}}"#, r#""GET /my/profile": {}, "GET /health": {}"#)), ["entry 'GET /health' has no route that takes one (GET /public/user-read, GET /public/object-read/{table}, GET /public/object-group/{table}, GET /public/object-export/{table}, POST /public/object-create/{table}, GET /private/user-read, GET /private/object-read/{table}, GET /private/object-group/{table}, GET /private/object-export/{table}, GET /my/profile, PUT /my/profile-update, GET /my/object-read/{table}, GET /my/object-group/{table}, GET /my/object-export/{table}, POST /my/object-create/{table}, PUT /my/object-update/{table}, PUT /my/object-deactivate/{table}, DELETE /my/object-delete/{table}, GET /admin/user-read, PUT /admin/user-update, GET /admin/object-read/{table}, GET /admin/object-group/{table}, GET /admin/object-export/{table}, POST /admin/object-create/{table}, PUT /admin/object-update/{table}, PUT /admin/object-deactivate/{table}, PUT /admin/object-activate/{table}, DELETE /admin/object-delete/{table}, POST /admin/object-import-create/{table}, PUT /admin/object-import-update/{table}, POST /admin/object-import-delete/{table})", "'GET /my/profile': table 'users' has no entry"]);
    }

    // A schema with no `users` table: every entry is there and empty.
    #[test]
    fn without_a_users_table_the_entries_are_empty() {
        let schema = crate::postgres::schema::read(r#"{"control": {"extension": [], "is_updated_at_set": false, "is_truncate_disabled": false, "is_root_user_set": false}, "table": {}, "sql": {}}"#).expect("an empty schema is accepted");
        assert!(parse(EMPTY, &schema).is_ok());
        assert!(parse(&crate::core::repo_access(), &schema).err().unwrap().contains(&"'GET /private/user-read': table 'users' is not in 'schema.json'".to_string()));
    }

    // Whose row it is: named for every table under a /my object route, a bigint column of it,
    // and nowhere else; a row is changed only in a table with one key column that allows it.
    #[test]
    fn the_owner_columns_are_named_under_my_and_only_there() {
        let column = |name: &str, datatype: &str| format!(r#"{{"name": "{name}", "datatype": "{datatype}", "is_not_null": {}, "default": null, "identity": null, "old_name": null}}"#, ["id", "a", "b"].contains(&name));
        let table = |columns: &str, key: &str, is_update_disabled: bool| format!(r#"{{"column": [{columns}], "primary_key": [{key}], "unique": [], "index": [], "check": [], "parent": [], "is_update_disabled": {is_update_disabled}, "is_delete_disabled": false}}"#);
        let kept = table(&[column("id", "bigint"), column("user_id", "bigint")].join(", "), r#""id""#, false).replace(r#""is_delete_disabled": false"#, r#""is_delete_disabled": true"#);
        let city = table(&[column("id", "bigint"), column("user_id", "bigint"), column("label", "text")].join(", "), r#""id""#, false);
        let frozen = table(&[column("id", "bigint"), column("user_id", "bigint")].join(", "), r#""id""#, true);
        let pair = table(&[column("a", "bigint"), column("b", "bigint")].join(", "), r#""a", "b""#, false);
        let schema = crate::postgres::schema::read(&format!(r#"{{"control": {{"extension": [], "is_updated_at_set": false, "is_truncate_disabled": false, "is_root_user_set": false}}, "table": {{"city": {city}, "frozen": {frozen}, "kept": {kept}, "pair": {pair}}}, "sql": {{}}}}"#)).expect("the schema is accepted");
        let with = |route: &str, entry: &str| EMPTY.replace(&format!(r#""{route}": {{}}"#), &format!(r#""{route}": {entry}"#));
        let refused = |route: &str, entry: &str| parse(&with(route, entry), &schema).err().expect("the access file is refused");
        assert!(parse(&with(MY_OBJECT_READ, r#"{"city": {"blocked_column": [], "owner_column": ["user_id"]}}"#), &schema).is_ok());
        assert_eq!(refused(MY_OBJECT_READ, r#"{"city": {"blocked_column": []}}"#), ["'GET /my/object-read/{table}': table 'city' needs owner_column, the columns that make a row the caller's"]);
        assert_eq!(refused(MY_OBJECT_READ, r#"{"city": {"blocked_column": [], "owner_column": []}}"#), ["'GET /my/object-read/{table}': table 'city': owner_column names at least one column"]);
        assert_eq!(refused(MY_OBJECT_UPDATE, r#"{"city": {"blocked_column": [], "owner_column": ["label", "nothing", "user_id", "user_id"]}}"#), [
            "'PUT /my/object-update/{table}': table 'city': owner column 'label' is not a bigint column of the table",
            "'PUT /my/object-update/{table}': table 'city': owner column 'nothing' is not a bigint column of the table",
            "'PUT /my/object-update/{table}': table 'city' names owner column 'user_id' twice",
        ]);
        for route in [ADMIN_OBJECT_READ, PUBLIC_OBJECT_CREATE, MY_OBJECT_CREATE, ADMIN_OBJECT_UPDATE] {
            assert_eq!(refused(route, r#"{"city": {"blocked_column": [], "owner_column": ["user_id"]}}"#), [format!("'{route}': table 'city': owner_column is only for a table under a /my object route")]);
        }
        assert_eq!(refused(ADMIN_OBJECT_DELETE, r#"{"kept": {"blocked_column": []}, "pair": {"blocked_column": []}, "city": {"blocked_column": ["label"]}}"#), [
            "'DELETE /admin/object-delete/{table}': table 'city': blocked_column is empty for a delete, which takes no column",
            "'DELETE /admin/object-delete/{table}': table 'kept' is delete disabled in 'schema.json'",
            "'DELETE /admin/object-delete/{table}': table 'pair' needs a primary key of one column, which names the row",
        ]);
        assert_eq!(refused(MY_OBJECT_DELETE, r#"{"city": {"blocked_column": []}}"#), ["'DELETE /my/object-delete/{table}': table 'city' needs owner_column, the columns that make a row the caller's"]);
        assert_eq!(refused(ADMIN_OBJECT_UPDATE, r#"{"frozen": {"blocked_column": []}, "pair": {"blocked_column": []}}"#), ["'PUT /admin/object-update/{table}': table 'frozen' is update disabled in 'schema.json'", "'PUT /admin/object-update/{table}': table 'pair' needs a primary key of one column, which names the row"]);
    }

    // A table is switched off and on only where it can be: it has `deactivated_at` as a time and
    // one key column, takes updates, blocks no column, and on /my names whose row it is.
    #[test]
    fn a_table_is_switched_off_only_where_it_has_the_column() {
        let column = |name: &str, datatype: &str| format!(r#"{{"name": "{name}", "datatype": "{datatype}", "is_not_null": {}, "default": null, "identity": null, "old_name": null}}"#, ["id", "a", "b"].contains(&name));
        let table = |columns: &[String], key: &str, is_update_disabled: bool| format!(r#"{{"column": [{}], "primary_key": [{key}], "unique": [], "index": [], "check": [], "parent": [], "is_update_disabled": {is_update_disabled}, "is_delete_disabled": false}}"#, columns.join(", "));
        let task = table(&[column("id", "bigint"), column("user_id", "bigint"), column("deactivated_at", "timestamptz"), column("deactivated_by_id", "bigint")], r#""id""#, false);
        let plain = table(&[column("id", "bigint"), column("user_id", "bigint")], r#""id""#, false);
        let dated = table(&[column("id", "bigint"), column("deactivated_at", "date"), column("deactivated_by_id", "text")], r#""id""#, false);
        let frozen = table(&[column("id", "bigint"), column("deactivated_at", "timestamptz")], r#""id""#, true);
        let pair = table(&[column("a", "bigint"), column("b", "bigint"), column("deactivated_at", "timestamptz")], r#""a", "b""#, false);
        let schema = crate::postgres::schema::read(&format!(r#"{{"control": {{"extension": [], "is_updated_at_set": false, "is_truncate_disabled": false, "is_root_user_set": false}}, "table": {{"task": {task}, "plain": {plain}, "dated": {dated}, "frozen": {frozen}, "pair": {pair}}}, "sql": {{}}}}"#)).expect("the schema is accepted");
        let with = |route: &str, entry: &str| EMPTY.replace(&format!(r#""{route}": {{}}"#), &format!(r#""{route}": {entry}"#));
        let refused = |route: &str, entry: &str| parse(&with(route, entry), &schema).err().expect("the access file is refused");
        for route in [ADMIN_OBJECT_DEACTIVATE, ADMIN_OBJECT_ACTIVATE] {
            assert!(parse(&with(route, r#"{"task": {"blocked_column": []}}"#), &schema).is_ok(), "{route}");
            assert_eq!(refused(route, r#"{"plain": {"blocked_column": []}, "dated": {"blocked_column": []}, "frozen": {"blocked_column": []}, "pair": {"blocked_column": []}, "task": {"blocked_column": ["user_id"], "owner_column": ["user_id"]}}"#), [
                format!("'{route}': table 'dated' needs a column 'deactivated_at' of type timestamptz, which says a row is switched off"),
                format!("'{route}': table 'dated': column 'deactivated_by_id' must be of type bigint, the user who switched the row off"),
                format!("'{route}': table 'frozen' is update disabled in 'schema.json'"),
                format!("'{route}': table 'pair' needs a primary key of one column, which names the row"),
                format!("'{route}': table 'plain' needs a column 'deactivated_at' of type timestamptz, which says a row is switched off"),
                format!("'{route}': table 'task': blocked_column is empty for a deactivate or activate, which takes no column"),
                format!("'{route}': table 'task': owner_column is only for a table under a /my object route"),
            ]);
        }
        assert!(parse(&with(MY_OBJECT_DEACTIVATE, r#"{"task": {"blocked_column": [], "owner_column": ["user_id"]}}"#), &schema).is_ok());
        assert_eq!(refused(MY_OBJECT_DEACTIVATE, r#"{"task": {"blocked_column": [], "buffer_rows": 5}}"#), ["'PUT /my/object-deactivate/{table}': table 'task': buffer_rows is only for a table under an object create route", "'PUT /my/object-deactivate/{table}': table 'task' needs owner_column, the columns that make a row the caller's"]);
        // `users` and the log are never written here; the repo's file ships the table `test` under each
        let (schema, access) = (self::schema(), parse(&crate::core::repo_access(), &self::schema()).expect("the repo's access.json is accepted"));
        for route in [MY_OBJECT_DEACTIVATE, ADMIN_OBJECT_DEACTIVATE, ADMIN_OBJECT_ACTIVATE] {
            assert_eq!(access[route].keys().collect::<Vec<_>>(), ["test"], "{route}");
            let text = crate::core::repo_access().replace(&format!(r#""{route}":{{"test":"#), &format!(r#""{route}":{{"users":{{"blocked_column":[]}},"log_api":{{"blocked_column":[]}},"message":{{"blocked_column":[]}},"test":"#));
            let errors = parse(&text, &schema).err().expect("the access file is refused");
            assert!(errors.contains(&format!("'{route}': table 'users' is never written through an object route")) && errors.contains(&format!("'{route}': table 'log_api' is never written through an object route")) && errors.contains(&format!("'{route}': table 'message' needs a column 'deactivated_at' of type timestamptz, which says a row is switched off")), "{errors:?}");
        }
    }

    const EMPTY: &str = r#"{"GET /public/object-export/{table}": {}, "GET /private/object-export/{table}": {}, "POST /admin/object-import-create/{table}": {}, "PUT /admin/object-import-update/{table}": {}, "POST /admin/object-import-delete/{table}": {}, "GET /public/object-group/{table}": {}, "GET /private/object-group/{table}": {}, "GET /my/object-group/{table}": {}, "GET /admin/object-group/{table}": {}, "GET /my/object-export/{table}": {}, "GET /admin/object-export/{table}": {}, "DELETE /my/object-delete/{table}": {}, "DELETE /admin/object-delete/{table}": {}, "PUT /my/object-update/{table}": {}, "PUT /admin/object-update/{table}": {}, "PUT /my/object-deactivate/{table}": {}, "PUT /admin/object-deactivate/{table}": {}, "PUT /admin/object-activate/{table}": {}, "POST /public/object-create/{table}": {}, "POST /my/object-create/{table}": {}, "POST /admin/object-create/{table}": {}, "GET /public/object-read/{table}": {}, "GET /private/object-read/{table}": {}, "GET /my/object-read/{table}": {}, "GET /admin/object-read/{table}": {}, "GET /public/user-read": {}, "GET /private/user-read": {}, "GET /my/profile": {}, "PUT /my/profile-update": {}, "GET /admin/user-read": {}, "PUT /admin/user-update": {}}"#;
}
