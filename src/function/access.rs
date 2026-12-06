// `access` key of each ROUTE entry in `api.json`: the tables the route reaches and their columns; a table not listed is not reached.
// `load::api_read` requires it on these routes, refuses it elsewhere, hands it here by route.
// Each table names exactly one of `allowed_column` (a later-added column is closed) or `blocked_column` (later-added is open);
// both kept as `Rule::blocked_column`. Read: closed column never answered; write: refused when sent.
// `users`: `allowed_column` where shown to others than owner/admin or where its row is changed (`Route::is_users_allowed`),
// else `blocked_column`; so a project's new `users` column is hidden and unchangeable until listed. `SYSTEM_COLUMN`, `USERS_SYSTEM_COLUMN` never taken.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::constant::{DEACTIVATED_AT_COLUMN, DEACTIVATED_AT_DATATYPE, DEACTIVATED_BY_COLUMN, DEACTIVATED_BY_DATATYPE, OBJECT_BUFFER_ROWS_LIMIT, LOG_TABLE, SCHEMA_FILE, SYSTEM_COLUMN, USERS_ACTIVE_ONLY, USERS_OWN_ROUTE_COLUMN, USERS_READ_BLOCKED_COLUMN, USERS_SYSTEM_COLUMN};
use crate::function::object::{Import, Switch};
use crate::function::read::{Table, Tables};
use crate::postgres::schema::{is_found_by, Schema, TABLE_USERS};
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

#[derive(Clone, Copy, PartialEq)]
pub enum Tier {
    Public,
    Private,
    My,
    Admin,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Work {
    UserRead,
    Profile,
    ProfileUpdate,
    UserUpdate,
    ObjectRead,
    Group,
    Export,
    Create,
    Update,
    Switch(Switch),
    Delete,
    Import(Import),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Write {
    Create,
    // update: key + columns; import: file whose first line names the key
    Keyed,
    // named by key alone (delete, switch): takes no column
    Named,
}

// Single source for route functions (`router/mod.rs`), `openapi.rs` and the checks below.
pub struct Route {
    pub key: &'static str,
    pub tier: Tier,
    pub work: Work,
    // every table but `users` names `owner_column`
    pub is_owned: bool,
    // `users` names `allowed_column`: reads showing a user to others (/public, /private user reads; object reads of /public, /private, /my via relation) and the two user-changing routes.
    // /my/profile and admin reads name `blocked_column`
    pub is_users_allowed: bool,
    // `users` must be listed; elsewhere it's only a relation. Public user read ships off (no table)
    pub is_users_required: bool,
}

pub const ROUTE: [Route; 31] = [
    Route { key: PUBLIC_USER_READ, tier: Tier::Public, work: Work::UserRead, is_owned: false, is_users_allowed: true, is_users_required: false },
    Route { key: PUBLIC_OBJECT_READ, tier: Tier::Public, work: Work::ObjectRead, is_owned: false, is_users_allowed: true, is_users_required: false },
    Route { key: PUBLIC_OBJECT_GROUP, tier: Tier::Public, work: Work::Group, is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: PUBLIC_OBJECT_EXPORT, tier: Tier::Public, work: Work::Export, is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: PUBLIC_OBJECT_CREATE, tier: Tier::Public, work: Work::Create, is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: PRIVATE_USER_READ, tier: Tier::Private, work: Work::UserRead, is_owned: false, is_users_allowed: true, is_users_required: true },
    Route { key: PRIVATE_OBJECT_READ, tier: Tier::Private, work: Work::ObjectRead, is_owned: false, is_users_allowed: true, is_users_required: false },
    Route { key: PRIVATE_OBJECT_GROUP, tier: Tier::Private, work: Work::Group, is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: PRIVATE_OBJECT_EXPORT, tier: Tier::Private, work: Work::Export, is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: MY_PROFILE, tier: Tier::My, work: Work::Profile, is_owned: false, is_users_allowed: false, is_users_required: true },
    Route { key: MY_PROFILE_UPDATE, tier: Tier::My, work: Work::ProfileUpdate, is_owned: false, is_users_allowed: true, is_users_required: true },
    Route { key: MY_OBJECT_READ, tier: Tier::My, work: Work::ObjectRead, is_owned: true, is_users_allowed: true, is_users_required: false },
    Route { key: MY_OBJECT_GROUP, tier: Tier::My, work: Work::Group, is_owned: true, is_users_allowed: false, is_users_required: false },
    Route { key: MY_OBJECT_EXPORT, tier: Tier::My, work: Work::Export, is_owned: true, is_users_allowed: false, is_users_required: false },
    Route { key: MY_OBJECT_CREATE, tier: Tier::My, work: Work::Create, is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: MY_OBJECT_UPDATE, tier: Tier::My, work: Work::Update, is_owned: true, is_users_allowed: false, is_users_required: false },
    Route { key: MY_OBJECT_DEACTIVATE, tier: Tier::My, work: Work::Switch(Switch::Off), is_owned: true, is_users_allowed: false, is_users_required: false },
    Route { key: MY_OBJECT_DELETE, tier: Tier::My, work: Work::Delete, is_owned: true, is_users_allowed: false, is_users_required: false },
    Route { key: ADMIN_USER_READ, tier: Tier::Admin, work: Work::UserRead, is_owned: false, is_users_allowed: false, is_users_required: true },
    Route { key: ADMIN_USER_UPDATE, tier: Tier::Admin, work: Work::UserUpdate, is_owned: false, is_users_allowed: true, is_users_required: true },
    Route { key: ADMIN_OBJECT_READ, tier: Tier::Admin, work: Work::ObjectRead, is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: ADMIN_OBJECT_GROUP, tier: Tier::Admin, work: Work::Group, is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: ADMIN_OBJECT_EXPORT, tier: Tier::Admin, work: Work::Export, is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: ADMIN_OBJECT_CREATE, tier: Tier::Admin, work: Work::Create, is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: ADMIN_OBJECT_UPDATE, tier: Tier::Admin, work: Work::Update, is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: ADMIN_OBJECT_DEACTIVATE, tier: Tier::Admin, work: Work::Switch(Switch::Off), is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: ADMIN_OBJECT_ACTIVATE, tier: Tier::Admin, work: Work::Switch(Switch::On), is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: ADMIN_OBJECT_DELETE, tier: Tier::Admin, work: Work::Delete, is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: ADMIN_OBJECT_IMPORT_CREATE, tier: Tier::Admin, work: Work::Import(Import::Create), is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: ADMIN_OBJECT_IMPORT_UPDATE, tier: Tier::Admin, work: Work::Import(Import::Update), is_owned: false, is_users_allowed: false, is_users_required: false },
    Route { key: ADMIN_OBJECT_IMPORT_DELETE, tier: Tier::Admin, work: Work::Import(Import::Delete), is_owned: false, is_users_allowed: false, is_users_required: false },
];

pub fn route(key: &str) -> Option<&'static Route> {
    ROUTE.iter().find(|route| route.key == key)
}

impl Route {
    // read: blocked column not answered; write: refused
    fn is_read(&self) -> bool {
        matches!(self.work, Work::UserRead | Work::Profile | Work::ObjectRead | Work::Group | Work::Export)
    }

    fn is_users_only(&self) -> bool {
        matches!(self.work, Work::Profile | Work::ProfileUpdate | Work::UserUpdate)
    }

    // never `users` or the log (Electron writes those); None: writes no object
    pub fn write(&self) -> Option<Write> {
        match self.work {
            Work::Create | Work::Import(Import::Create) => Some(Write::Create),
            Work::Update | Work::Import(Import::Update | Import::Delete) => Some(Write::Keyed),
            Work::Switch(_) | Work::Delete => Some(Write::Named),
            _ => None,
        }
    }

    // needs one key column, not update disabled; a switch counts as an update
    fn is_update(&self) -> bool {
        matches!(self.work, Work::Update | Work::Switch(_) | Work::Import(Import::Update))
    }

    // needs one key column, not delete disabled, no blocked column
    fn is_delete(&self) -> bool {
        matches!(self.work, Work::Delete | Work::Import(Import::Delete))
    }

    // no relations; never `users` (only a relation could bring it)
    fn is_export(&self) -> bool {
        matches!(self.work, Work::Group | Work::Export)
    }

    pub fn is_engine_read(&self) -> bool {
        matches!(self.work, Work::UserRead | Work::ObjectRead | Work::Group | Work::Export)
    }

    // only an admin sees deactivated users
    fn users_only(&self) -> Option<&'static str> {
        (matches!(self.work, Work::UserRead | Work::ObjectRead) && self.tier != Tier::Admin).then_some(USERS_ACTIVE_ONLY)
    }

    // a write answers the row as its tier's object read
    pub fn read_route(&self) -> &'static str {
        ROUTE.iter().find(|route| route.tier == self.tier && route.work == Work::ObjectRead).map_or("", |route| route.key)
    }
}

fn is_users_allowed(key: &str, table: &str) -> bool {
    table == TABLE_USERS && route(key).is_some_and(|route| route.is_users_allowed)
}

// refusal text: how `users` should be written under this route
fn users_listing_wanted(key: &str) -> String {
    if !is_users_allowed(key, TABLE_USERS) {
        return format!("names blocked_column here, and no allowed_column (which '{TABLE_USERS}' names only where it is shown to others or changed): write {{\"{TABLE_USERS}\": {{\"blocked_column\": [\"password\"]}}}}");
    }
    if key.starts_with("GET ") {
        format!("is shown to others here, so it names allowed_column, the only columns answered, and no blocked_column: write {{\"{TABLE_USERS}\": {{\"allowed_column\": [\"id\", \"name\"]}}}}")
    } else {
        format!("is changed here, so it names allowed_column, the only columns the route takes, and no blocked_column: write {{\"{TABLE_USERS}\": {{\"allowed_column\": [\"name\", \"email\", \"mobile\"]}}}}")
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    blocked_column: Option<Vec<String>>,
    allowed_column: Option<Vec<String>>,
    owner_column: Option<Vec<String>>,
    buffer_rows: Option<usize>,
}

// allowed turned into blocked: the table's other columns at this start
pub struct Rule {
    pub blocked_column: Vec<String>,
    // /my routes only, always there; first is the default when caller names no `owner=`
    pub owner_column: Option<Vec<String>>,
    // object create routes only: `mode=buffer` (`buffer.rs`) flushes this many rows at once
    pub buffer_rows: Option<usize>,
}

pub type Access = BTreeMap<String, BTreeMap<String, Rule>>;

// `access` of each route as written, by route: `parse`'s input
pub type Reach = serde_json::Map<String, serde_json::Value>;

pub fn parse(text: &str, schema: &Schema) -> Result<Access, Vec<String>> {
    let entries: BTreeMap<String, serde_json::Value> = serde_json::from_str(text).map_err(|error| vec![format!("not valid access rules: {error}")])?;
    let mut access = Access::new();
    let mut errors = Vec::new();
    // each entry parsed alone so an error names its route
    for (key, value) in entries {
        let written = match serde_json::from_value::<BTreeMap<String, Written>>(value) {
            Ok(written) => written,
            Err(error) => {
                errors.push(format!("'{key}': 'access': {error}"));
                continue;
            }
        };
        let mut entry = BTreeMap::new();
        for (name, Written { blocked_column, allowed_column, owner_column, buffer_rows }) in written {
            let is_users = name == TABLE_USERS;
            let is_allow_wanted = is_users_allowed(&key, &name);
            // delete/switch take no column
            let is_named = route(&key).and_then(Route::write) == Some(Write::Named);
            let blocked_column = match (blocked_column, allowed_column) {
                (Some(blocked), None) if !is_allow_wanted => blocked,
                (None, Some(_)) if is_named => {
                    errors.push(format!("'{key}': 'access': table '{name}' names blocked_column [] here, and no allowed_column: the route takes no column"));
                    continue;
                }
                (None, Some(allowed)) if !is_users || is_allow_wanted => {
                    // unknown table reported once below, not per column
                    let (known, is_known) = schema.table.get(name.as_str()).map_or((&[][..], false), |table| (&table.column[..], true));
                    for (position, column) in allowed.iter().enumerate() {
                        if is_known && !known.iter().any(|known| &known.name == column) {
                            errors.push(format!("'{key}': 'access': table '{name}' has no column '{column}'"));
                        }
                        if allowed[..position].contains(column) {
                            errors.push(format!("'{key}': 'access': table '{name}' allows '{column}' twice"));
                        }
                    }
                    known.iter().map(|column| column.name.clone()).filter(|column| !allowed.contains(column)).collect()
                }
                _ if is_users => {
                    errors.push(format!("'{key}': 'access': table '{name}' {}", users_listing_wanted(&key)));
                    continue;
                }
                _ => {
                    errors.push(format!("'{key}': 'access': table '{name}' names exactly one of allowed_column (the only columns answered or taken) and blocked_column (every column but these)"));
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

// Tables/columns exist in `schema.json`; never-read/sent columns stay closed. Presence per route is `load::api_read`'s job.
fn check(access: &Access, schema: &Schema) -> Vec<String> {
    let mut errors = Vec::new();
    for route in &ROUTE {
        let key = route.key;
        let is_object_write = route.write().is_some();
        let Some(entry) = access.get(key) else { continue };
        for (name, rule) in entry {
            let Some(table) = schema.table.get(name.as_str()) else {
                errors.push(format!("'{key}': 'access': table '{name}' is not in '{SCHEMA_FILE}'"));
                continue;
            };
            if route.is_users_only() && name != TABLE_USERS {
                errors.push(format!("'{key}': 'access': the route takes only table '{TABLE_USERS}', not '{name}'"));
            }
            if is_object_write && (name == TABLE_USERS || name == LOG_TABLE) {
                errors.push(format!("'{key}': 'access': table '{name}' is never written through an object route"));
            }
            if route.is_export() && name == TABLE_USERS {
                errors.push(format!("'{key}': 'access': table '{name}' is not read through this route (it has its own routes)"));
            }
            if route.is_delete() && table.is_delete_disabled {
                errors.push(format!("'{key}': 'access': table '{name}' is delete disabled in '{SCHEMA_FILE}'"));
            }
            match rule.buffer_rows {
                Some(_) if route.write() != Some(Write::Create) => errors.push(format!("'{key}': 'access': table '{name}': buffer_rows is only for a table under an object create route")),
                Some(rows) if !(1..=OBJECT_BUFFER_ROWS_LIMIT).contains(&rows) => errors.push(format!("'{key}': 'access': table '{name}': buffer_rows is a number from 1 to {OBJECT_BUFFER_ROWS_LIMIT}")),
                _ => {}
            }
            if route.is_delete() && !rule.blocked_column.is_empty() {
                errors.push(format!("'{key}': 'access': table '{name}': blocked_column is empty for a delete, which takes no column"));
            }
            if matches!(route.work, Work::Switch(_)) {
                if !rule.blocked_column.is_empty() {
                    errors.push(format!("'{key}': 'access': table '{name}': blocked_column is empty for a deactivate or activate, which takes no column"));
                }
                let datatype = |wanted: &str| table.column.iter().find(|column| column.name == wanted).map(|column| column.datatype.as_str());
                if datatype(DEACTIVATED_AT_COLUMN) != Some(DEACTIVATED_AT_DATATYPE) {
                    errors.push(format!("'{key}': 'access': table '{name}' needs a column '{DEACTIVATED_AT_COLUMN}' of type {DEACTIVATED_AT_DATATYPE}, which says a row is switched off"));
                }
                if datatype(DEACTIVATED_BY_COLUMN).is_some_and(|datatype| datatype != DEACTIVATED_BY_DATATYPE) {
                    errors.push(format!("'{key}': 'access': table '{name}': column '{DEACTIVATED_BY_COLUMN}' must be of type {DEACTIVATED_BY_DATATYPE}, the user who switched the row off"));
                }
            }
            if (route.is_update() || route.is_delete()) && table.primary_key.len() != 1 {
                errors.push(format!("'{key}': 'access': table '{name}' needs a primary key of one column, which names the row"));
            }
            if route.is_update() && table.is_update_disabled {
                errors.push(format!("'{key}': 'access': table '{name}' is update disabled in '{SCHEMA_FILE}'"));
            }
            // only under owned routes, always there; `users` has no owner
            match (&rule.owner_column, route.is_owned && name != TABLE_USERS) {
                (Some(_), false) => errors.push(format!("'{key}': 'access': table '{name}': owner_column is only for a table under a /my object route")),
                (None, true) => errors.push(format!("'{key}': 'access': table '{name}' needs owner_column, the columns that make a row the caller's")),
                (Some(owners), true) if owners.is_empty() => errors.push(format!("'{key}': 'access': table '{name}': owner_column names at least one column")),
                (Some(owners), true) => {
                    for (position, column) in owners.iter().enumerate() {
                        if !table.column.iter().any(|known| &known.name == column && known.datatype == "bigint") {
                            errors.push(format!("'{key}': 'access': table '{name}': owner column '{column}' is not a bigint column of the table"));
                        }
                        if owners[..position].contains(column) {
                            errors.push(format!("'{key}': 'access': table '{name}' names owner column '{column}' twice"));
                        }
                    }
                }
                (None, false) => {}
            }
            for (position, column) in rule.blocked_column.iter().enumerate() {
                if !table.column.iter().any(|known| &known.name == column) {
                    errors.push(format!("'{key}': 'access': table '{name}' has no column '{column}'"));
                }
                if rule.blocked_column[..position].contains(column) {
                    errors.push(format!("'{key}': 'access': table '{name}' blocks '{column}' twice"));
                }
            }
        }
        if is_object_write || route.is_export() {
            continue;
        }
        // `users` columns never read, never changed via update
        let Some(users) = schema.table.get(TABLE_USERS) else { continue };
        let Some(rule) = entry.get(TABLE_USERS) else {
            if route.is_users_required {
                errors.push(format!("'{key}': 'access': table '{TABLE_USERS}' has no entry"));
            }
            continue;
        };
        // as written: open by block list, or named by allow list
        let open = |column: &str| users.column.iter().any(|known| known.name == column) && !rule.blocked_column.iter().any(|blocked| blocked == column);
        let refused = |column: &str, why: &str| if route.is_users_allowed { format!("'{key}': 'access': table '{TABLE_USERS}' cannot allow '{column}' ({why})") } else { format!("'{key}': 'access': table '{TABLE_USERS}' must block '{column}' ({why})") };
        if route.is_read() {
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

// `users` row (alias `u`) as JSON text minus blocked columns
pub fn users_row(access: &Access, route: &str) -> String {
    let names: Vec<String> = blocked(access, route, TABLE_USERS).iter().map(|column| format!("'{}'", column.replace('\'', "''"))).collect();
    format!("(to_jsonb(u) - ARRAY[{}]::text[])::text", names.join(", "))
}

// `users` columns an update route takes, with datatype, table order (startup refuses system/own-route columns)
pub fn users_update_column(access: &Access, schema: &Schema, route: &str) -> Vec<(String, String)> {
    let columns = schema.table.get(TABLE_USERS).map_or(&[][..], |table| &table.column);
    let blocked = blocked(access, route, TABLE_USERS);
    columns
        .iter()
        .filter(|column| !blocked.contains(&column.name))
        .map(|column| (column.name.clone(), column.datatype.clone()))
        .collect()
}

// same as body fields, none required: checked against `*` and shown in API list
pub fn users_update_taken(access: &Access, schema: &Schema, route: &str) -> Vec<Taken> {
    users_update_column(access, schema, route).into_iter().map(|(name, datatype)| Taken { name, datatype, is_required: false, place: Place::Body }).collect()
}

// `users` rows meet `Route::users_only`, unless a user route shows `deactivated_at`
pub fn read_tables(access: &Access, schema: &Schema, key: &str) -> Tables {
    let mut tables = Tables::new();
    let Some(route) = route(key) else { return tables };
    for (name, rule) in access.get(key).into_iter().flatten() {
        let Some(table) = schema.table.get(name.as_str()) else { continue };
        let column: Vec<(String, String)> = table.column.iter().filter(|column| !rule.blocked_column.contains(&column.name)).map(|column| (column.name.clone(), column.datatype.clone())).collect();
        // user route showing `deactivated_at` answers deactivated users; caller filters
        let is_deactivated_shown = route.work == Work::UserRead && column.iter().any(|(name, _)| name == DEACTIVATED_AT_COLUMN);
        let key = match table.primary_key.as_slice() {
            [key] => Some(key.clone()),
            _ => None,
        };
        let owner = rule.owner_column.clone().unwrap_or_default();
        let not_null = table.column.iter().filter(|column| column.is_not_null || table.primary_key.contains(&column.name)).map(|column| column.name.clone()).collect();
        let only = route.users_only().filter(|_| name == TABLE_USERS && !is_deactivated_shown);
        let found_by = table.column.iter().filter(|column| is_found_by(table, &column.name)).map(|column| column.name.clone()).collect();
        tables.insert(name.clone(), Table { name: name.clone(), column, key, not_null, only, owner, found_by });
    }
    tables
}

// built once at startup
pub struct Users {
    // owner's and admin's view
    pub my_row: String,
    pub admin_row: String,
    pub my_update_column: Vec<String>,
    // taken beside declared fields: the allowed columns, known only after files load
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
    use crate::postgres::schema::text;

    fn schema() -> Schema {
        crate::postgres::schema::read(&crate::core::repo_schema()).expect("the repo's schema.json is accepted")
    }

    fn refused(text: &str) -> Vec<String> {
        parse(text, &schema()).err().expect("the access is refused")
    }

    // Object route: blocked columns dropped, owner columns from file; `users` only via relation, no owner, under /my too another user's row (allowed columns).
    #[test]
    fn a_table_written_under_an_object_route_is_reached() {
        let text = crate::core::repo_access().replace(r#""GET /my/object-read/{table}":{}"#, r#""GET /my/object-read/{table}": {"message": {"blocked_column": ["description"], "owner_column": ["received_by_id", "created_by_id"]}, "users": {"allowed_column": ["id", "name"]}}"#);
        let (schema, access) = (schema(), parse(&text, &schema()).expect("the changed file is accepted"));
        let tables = read_tables(&access, &schema, MY_OBJECT_READ);
        assert_eq!(tables[TABLE_USERS].column.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["id", "name"]);
        // owner columns as the file orders them
        assert_eq!(tables["message"].owner, ["received_by_id", "created_by_id"]);
        assert!(!tables["message"].column.iter().any(|(name, _)| name == "description") && tables["message"].only.is_none());
        assert!(tables[TABLE_USERS].owner.is_empty() && tables[TABLE_USERS].only == Some(USERS_ACTIVE_ONLY) && !tables.contains_key("test"));
        // repo api.json opens `test` only under /admin; other tiers reach nothing until written
        let tables = read_tables(&access, &schema, ADMIN_OBJECT_READ);
        assert!(tables.len() == 1 && tables["test"].column.len() == schema.table["test"].column.len());
        let shipped = parse(&crate::core::repo_access(), &schema).expect("Electron's access is accepted");
        for route in ROUTE.iter().filter(|route| route.tier != Tier::Admin && !matches!(route.work, Work::UserRead | Work::Profile | Work::ProfileUpdate)) {
            assert!(shipped[route.key].is_empty(), "{}", route.key);
        }
    }

    // `users` shown to others by allowed columns only: as shipped none to anonymous; logged-in gets `id`, `username`, `name`, no deactivated users.
    #[test]
    fn users_are_shown_to_others_by_the_columns_allowed() {
        let (schema, access) = (schema(), parse(&crate::core::repo_access(), &schema()).expect("Electron's access is accepted"));
        assert!(read_tables(&access, &schema, PUBLIC_USER_READ).is_empty());
        let tables = read_tables(&access, &schema, PRIVATE_USER_READ);
        assert_eq!(tables[TABLE_USERS].column.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["id", "username", "name"]);
        assert_eq!(tables[TABLE_USERS].only, Some(USERS_ACTIVE_ONLY));
        // allowing `deactivated_at` shows deactivated users
        let mut whole: serde_json::Value = serde_json::from_str(&crate::core::repo_access()).unwrap();
        whole[PRIVATE_USER_READ] = serde_json::json!({"users": {"allowed_column": ["id", "username", "name", "deactivated_at"]}});
        let shown = parse(&whole.to_string(), &schema).unwrap();
        assert_eq!(read_tables(&shown, &schema, PRIVATE_USER_READ)[TABLE_USERS].only, None);

        let with = |rule: &str| crate::core::repo_access().replace(r#"{"users":{"allowed_column":["id","username","name"]}}"#, rule);
        assert_eq!(refused(&with(r#"{"users": {"blocked_column": ["password"]}}"#)), ["'GET /private/user-read': 'access': table 'users' is shown to others here, so it names allowed_column, the only columns answered, and no blocked_column: write {\"users\": {\"allowed_column\": [\"id\", \"name\"]}}"]);
        assert_eq!(refused(&with(r#"{"users": {"allowed_column": ["id", "password", "nothing", "id"]}}"#)), ["'GET /private/user-read': 'access': table 'users' has no column 'nothing'", "'GET /private/user-read': 'access': table 'users' allows 'id' twice"]);
        assert_eq!(refused(&with(r#"{"users": {"allowed_column": ["id", "password"]}}"#)), ["'GET /private/user-read': 'access': table 'users' cannot allow 'password' (it is never read)"]);
        // /my relation to `users`: block list refused with hint
        let related = |rule: &str| crate::core::repo_access().replace(r#""GET /my/object-read/{table}":{}"#, &format!(r#""GET /my/object-read/{{table}}": {{"users": {rule}}}"#));
        assert!(parse(&related(r#"{"allowed_column": ["id", "name"]}"#), &schema).is_ok());
        assert_eq!(refused(&related(r#"{"blocked_column": ["password"]}"#)), ["'GET /my/object-read/{table}': 'access': table 'users' is shown to others here, so it names allowed_column, the only columns answered, and no blocked_column: write {\"users\": {\"allowed_column\": [\"id\", \"name\"]}}"]);
        // own row and admin reads use block lists
        assert_eq!(refused(&crate::core::repo_access().replace(r#""GET /admin/user-read":{"users":{"blocked_column":["password"]}}"#, r#""GET /admin/user-read": {"users": {"allowed_column": ["id"]}}"#)), ["'GET /admin/user-read': 'access': table 'users' names blocked_column here, and no allowed_column (which 'users' names only where it is shown to others or changed): write {\"users\": {\"blocked_column\": [\"password\"]}}"]);
    }

    // Non-`users` tables: exactly one of allowed/blocked on every route; both or neither refused. No-column routes (delete, switch) name blocked_column [].
    #[test]
    fn a_table_names_either_the_columns_allowed_or_those_blocked() {
        let column = |name: &str, datatype: &str| text::column(name, datatype, name == "id");
        let columns = [column("id", "bigint"), column("user_id", "bigint"), column("label", "text"), column("price", "numeric"), column("deactivated_at", "timestamptz")];
        let schema_of = |columns: &[String]| crate::postgres::schema::read(&format!(r#"{{"control": {{"extension": [], "is_updated_at_set": false, "is_truncate_disabled": false, "is_root_user_set": false}}, "table": {{"city": {}}}, "sql": {{}}}}"#, text::table(columns, r#""id""#, false, false))).expect("the schema is accepted");
        let schema = schema_of(&columns);
        let written = |entries: &[(&str, &str)]| entries.iter().fold(EMPTY.to_string(), |text, (route, entry)| text.replace(&format!(r#""{route}": {{}}"#), &format!(r#""{route}": {entry}"#)));
        let allowed = r#"{"city": {"allowed_column": ["id", "label"]}}"#;
        let owned = r#"{"city": {"allowed_column": ["id", "label"], "owner_column": ["user_id"]}}"#;
        let every = [(PUBLIC_OBJECT_READ, allowed), (PRIVATE_OBJECT_GROUP, allowed), (MY_OBJECT_EXPORT, owned), (MY_OBJECT_CREATE, allowed), (MY_OBJECT_UPDATE, owned), (ADMIN_OBJECT_IMPORT_CREATE, allowed), (ADMIN_OBJECT_IMPORT_UPDATE, allowed)];
        let read = |access: &Access, schema: &Schema, route: &str| read_tables(access, schema, route)["city"].column.iter().map(|(name, _)| name.clone()).collect::<Vec<_>>();
        let taken = |access: &Access, schema: &Schema, route: &str| crate::function::object::writables(access, schema)[route]["city"].fields().iter().map(|field| field.name.clone()).collect::<Vec<_>>();
        let access = parse(&written(&every), &schema).expect("the allow lists are accepted");
        // reads (incl. relations), groups, exports answer only listed columns
        for route in [PUBLIC_OBJECT_READ, PRIVATE_OBJECT_GROUP, MY_OBJECT_EXPORT] {
            assert_eq!(read(&access, &schema, route), ["id", "label"], "{route}");
        }
        // writes take only listed (key still names update row)
        assert_eq!(taken(&access, &schema, MY_OBJECT_CREATE), ["label"]);
        assert_eq!(taken(&access, &schema, ADMIN_OBJECT_IMPORT_CREATE), ["label"]);
        assert_eq!(taken(&access, &schema, MY_OBJECT_UPDATE), ["id", "label"]);
        assert_eq!(taken(&access, &schema, ADMIN_OBJECT_IMPORT_UPDATE), ["id", "label"]);
        // later column: closed under allow list, open under block list
        let later = schema_of(&[&columns[..], &[column("secret", "text")]].concat());
        let access = parse(&written(&[(PUBLIC_OBJECT_READ, allowed), (PRIVATE_OBJECT_READ, r#"{"city": {"blocked_column": ["price"]}}"#), (MY_OBJECT_CREATE, allowed)]), &later).expect("the lists are accepted");
        assert_eq!(read(&access, &later, PUBLIC_OBJECT_READ), ["id", "label"]);
        assert_eq!(read(&access, &later, PRIVATE_OBJECT_READ), ["id", "user_id", "label", "deactivated_at", "secret"]);
        assert_eq!(taken(&access, &later, MY_OBJECT_CREATE), ["label"]);
        let refused = |route: &str, entry: &str| parse(&written(&[(route, entry)]), &schema).err().expect("the access is refused");
        let one_of = |route: &str| vec![format!("'{route}': 'access': table 'city' names exactly one of allowed_column (the only columns answered or taken) and blocked_column (every column but these)")];
        assert_eq!(refused(PRIVATE_OBJECT_READ, r#"{"city": {"allowed_column": ["id"], "blocked_column": []}}"#), one_of(PRIVATE_OBJECT_READ));
        assert_eq!(refused(ADMIN_OBJECT_CREATE, r#"{"city": {}}"#), one_of(ADMIN_OBJECT_CREATE));
        assert_eq!(refused(ADMIN_OBJECT_EXPORT, r#"{"city": {"allowed_column": ["label", "nothing", "label"]}}"#), ["'GET /admin/object-export/{table}': 'access': table 'city' has no column 'nothing'", "'GET /admin/object-export/{table}': 'access': table 'city' allows 'label' twice"]);
        for route in [ADMIN_OBJECT_DELETE, ADMIN_OBJECT_DEACTIVATE] {
            assert_eq!(refused(route, r#"{"city": {"allowed_column": []}}"#), [format!("'{route}': 'access': table 'city' names blocked_column [] here, and no allowed_column: the route takes no column")]);
        }
    }

    // Shipped: owner changes name/email/mobile, admin also parent; password never read.
    #[test]
    fn electrons_access_gives_the_users_routes_their_columns() {
        let (schema, access) = (schema(), parse(&crate::core::repo_access(), &schema()).expect("Electron's access is accepted"));
        let names = |route: &str| users_update_column(&access, &schema, route).into_iter().map(|(name, _)| name).collect::<Vec<_>>();
        assert_eq!(names(MY_PROFILE_UPDATE), ["name", "email", "mobile"]);
        assert_eq!(names(ADMIN_USER_UPDATE), ["name", "email", "mobile", "parent_id"]);
        assert_eq!(users_row(&access, MY_PROFILE), "(to_jsonb(u) - ARRAY['password']::text[])::text");
        let tables = read_tables(&access, &schema, ADMIN_USER_READ);
        assert!(tables.len() == 1 && tables[TABLE_USERS].column.len() == schema.table[TABLE_USERS].column.len() - 1 && !tables[TABLE_USERS].column.iter().any(|(name, _)| name == "password"));
    }

    // New `users` column taken by neither update until listed; own-route and system columns can never be listed.
    #[test]
    fn a_users_row_is_changed_only_by_the_columns_allowed() {
        let text = crate::core::repo_schema().replace(r#"{"name":"parent_id","datatype":"bigint","#, r#"{"name": "company_id", "datatype": "bigint", "is_not_null": false, "default": null, "identity": null, "old_name": null}, {"name": "parent_id", "datatype": "bigint","#);
        let schema = crate::postgres::schema::read(&text).expect("the schema with one more column is accepted");
        let names = |access: &Access, route: &str| users_update_column(access, &schema, route).into_iter().map(|(name, _)| name).collect::<Vec<_>>();
        let shipped = parse(&crate::core::repo_access(), &schema).expect("Electron's access is accepted");
        assert_eq!((names(&shipped, MY_PROFILE_UPDATE), names(&shipped, ADMIN_USER_UPDATE)), (vec!["name".to_string(), "email".to_string(), "mobile".to_string()], vec!["name".to_string(), "email".to_string(), "mobile".to_string(), "parent_id".to_string()]));
        let with = |route: &str, rule: &str| {
            let mut whole: serde_json::Value = serde_json::from_str(&crate::core::repo_access()).unwrap();
            whole[route] = serde_json::from_str(rule).unwrap();
            whole.to_string()
        };
        let opened = parse(&with(ADMIN_USER_UPDATE, r#"{"users": {"allowed_column": ["name", "company_id"]}}"#), &schema).expect("the changed file is accepted");
        assert_eq!((names(&opened, MY_PROFILE_UPDATE), names(&opened, ADMIN_USER_UPDATE)), (vec!["name".to_string(), "email".to_string(), "mobile".to_string()], vec!["name".to_string(), "company_id".to_string()]));
        let refused = |route: &str, rule: &str| parse(&with(route, rule), &schema).err().expect("the access is refused");
        // block list refused: would open later columns
        assert_eq!(refused(MY_PROFILE_UPDATE, r#"{"users": {"blocked_column": ["parent_id", "username", "password", "role", "permissions", "deactivated_at", "deactivated_by_id", "deactivated_reason"]}}"#), ["'PUT /my/profile-update': 'access': table 'users' is changed here, so it names allowed_column, the only columns the route takes, and no blocked_column: write {\"users\": {\"allowed_column\": [\"name\", \"email\", \"mobile\"]}}"]);
        assert_eq!(refused(ADMIN_USER_UPDATE, r#"{"users": {"allowed_column": ["name", "role", "password", "id", "last_active_at", "nothing"]}}"#), [
            "'PUT /admin/user-update': 'access': table 'users' has no column 'nothing'",
        ]);
        assert_eq!(refused(ADMIN_USER_UPDATE, r#"{"users": {"allowed_column": ["name", "role", "password", "id", "last_active_at"]}}"#), [
            "'PUT /admin/user-update': 'access': table 'users' cannot allow 'password' (it has its own route)",
            "'PUT /admin/user-update': 'access': table 'users' cannot allow 'role' (it has its own route)",
            "'PUT /admin/user-update': 'access': table 'users' cannot allow 'id' (Electron fills it itself)",
            "'PUT /admin/user-update': 'access': table 'users' cannot allow 'last_active_at' (Electron fills it itself)",
        ]);
        // empty allow list: route takes nothing
        assert!(names(&parse(&with(MY_PROFILE_UPDATE, r#"{"users": {"allowed_column": []}}"#), &schema).unwrap(), MY_PROFILE_UPDATE).is_empty());
    }

    #[test]
    fn a_project_blocks_more_columns_and_tables_are_closed_unless_written() {
        let text = crate::core::repo_access().replace(r#""GET /admin/user-read":{"users":{"blocked_column":["password"]}}"#, r#""GET /admin/user-read": {"users": {"blocked_column": ["password", "mobile"]}, "message": {"blocked_column": []}}"#).replace(r#""PUT /my/profile-update":{"users":{"allowed_column":["name","email","mobile"]}}"#, r#""PUT /my/profile-update": {"users": {"allowed_column": ["mobile", "name"]}}"#);
        let (schema, access) = (schema(), parse(&text, &schema()).expect("the changed file is accepted"));
        assert_eq!(users_update_column(&access, &schema, MY_PROFILE_UPDATE).into_iter().map(|(name, _)| name).collect::<Vec<_>>(), ["name", "mobile"]);
        let tables = read_tables(&access, &schema, ADMIN_USER_READ);
        assert!(tables.contains_key("message") && !tables.contains_key("test"));
        assert!(!tables[TABLE_USERS].column.iter().any(|(name, _)| name == "mobile"));
        assert_eq!(users_row(&access, ADMIN_USER_READ), "(to_jsonb(u) - ARRAY['password', 'mobile']::text[])::text");
    }

    #[test]
    fn every_problem_of_the_file_is_named() {
        assert!(refused("[]")[0].starts_with("not valid access rules"));
        assert_eq!(refused(r#"{"GET /my/profile": {"users": {"blocked": []}}}"#), ["'GET /my/profile': 'access': unknown field `blocked`, expected one of `blocked_column`, `allowed_column`, `owner_column`, `buffer_rows`"]);
        let entry = |read: &str| format!(r#"{{"GET /my/profile": {read}, "PUT /my/profile-update": {{"users": {{"allowed_column": ["name", "role", "email"]}}}}, "GET /admin/user-read": {{"users": {{"blocked_column": ["password"]}}}}, "GET /public/user-read": {{"users": {{"allowed_column": ["id"]}}}}, "GET /private/user-read": {{"users": {{"allowed_column": ["id"]}}}}, "GET /public/object-read/{{table}}": {{}}, "GET /private/object-read/{{table}}": {{"users": {{"allowed_column": ["id", "password"]}}}}, "GET /my/object-read/{{table}}": {{"users": {{"allowed_column": ["id", "password"]}}}}, "GET /admin/object-read/{{table}}": {{}}, "POST /public/object-create/{{table}}": {{"users": {{"blocked_column": []}}, "log_api": {{"blocked_column": []}}}}, "POST /my/object-create/{{table}}": {{}}, "POST /admin/object-create/{{table}}": {{}}, "PUT /my/object-update/{{table}}": {{}}, "PUT /admin/object-update/{{table}}": {{}}, "PUT /my/object-deactivate/{{table}}": {{}}, "PUT /admin/object-deactivate/{{table}}": {{}}, "PUT /admin/object-activate/{{table}}": {{}}, "DELETE /my/object-delete/{{table}}": {{}}, "DELETE /admin/object-delete/{{table}}": {{}}, "GET /public/object-export/{{table}}": {{}}, "GET /private/object-export/{{table}}": {{}}, "GET /my/object-export/{{table}}": {{}}, "GET /admin/object-export/{{table}}": {{"users": {{"blocked_column": ["password"]}}}}, "GET /public/object-group/{{table}}": {{}}, "GET /private/object-group/{{table}}": {{}}, "GET /my/object-group/{{table}}": {{}}, "GET /admin/object-group/{{table}}": {{}}, "POST /admin/object-import-create/{{table}}": {{}}, "PUT /admin/object-import-update/{{table}}": {{}}, "POST /admin/object-import-delete/{{table}}": {{}}}}"#);
        assert_eq!(
            refused(&entry(r#"{"users": {"blocked_column": ["nothing", "name", "name"]}, "test": {"blocked_column": []}, "none": {"blocked_column": []}}"#)),
            [
                "'POST /public/object-create/{table}': 'access': table 'log_api' is never written through an object route",
                "'POST /public/object-create/{table}': 'access': table 'users' is never written through an object route",
                "'GET /private/object-read/{table}': 'access': table 'users' cannot allow 'password' (it is never read)",
                "'GET /my/profile': 'access': table 'none' is not in 'schema.json'",
                "'GET /my/profile': 'access': the route takes only table 'users', not 'test'",
                "'GET /my/profile': 'access': table 'users' has no column 'nothing'",
                "'GET /my/profile': 'access': table 'users' blocks 'name' twice",
                "'GET /my/profile': 'access': table 'users' must block 'password' (it is never read)",
                "'PUT /my/profile-update': 'access': table 'users' cannot allow 'role' (it has its own route)",
                "'GET /my/object-read/{table}': 'access': table 'users' cannot allow 'password' (it is never read)",
                "'GET /admin/object-export/{table}': 'access': table 'users' is not read through this route (it has its own routes)",
            ]
        );
        assert_eq!(refused(&crate::core::repo_access().replace(r#""GET /my/profile":{"users":{"blocked_column":["password"]}}"#, r#""GET /my/profile": {}"#)), ["'GET /my/profile': 'access': table 'users' has no entry"]);
    }

    #[test]
    fn without_a_users_table_the_entries_are_empty() {
        let schema = crate::postgres::schema::read(r#"{"control": {"extension": [], "is_updated_at_set": false, "is_truncate_disabled": false, "is_root_user_set": false}, "table": {}, "sql": {}}"#).expect("an empty schema is accepted");
        assert!(parse(EMPTY, &schema).is_ok());
        assert!(parse(&crate::core::repo_access(), &schema).err().unwrap().contains(&"'GET /private/user-read': 'access': table 'users' is not in 'schema.json'".to_string()));
    }

    // owner_column required under /my object routes only, bigint; update needs one key column and update allowed.
    #[test]
    fn the_owner_columns_are_named_under_my_and_only_there() {
        let column = |name: &str, datatype: &str| text::column(name, datatype, ["id", "a", "b"].contains(&name));
        let kept = text::table(&[column("id", "bigint"), column("user_id", "bigint")], r#""id""#, false, true);
        let city = text::table(&[column("id", "bigint"), column("user_id", "bigint"), column("label", "text")], r#""id""#, false, false);
        let frozen = text::table(&[column("id", "bigint"), column("user_id", "bigint")], r#""id""#, true, false);
        let pair = text::table(&[column("a", "bigint"), column("b", "bigint")], r#""a", "b""#, false, false);
        let schema = crate::postgres::schema::read(&format!(r#"{{"control": {{"extension": [], "is_updated_at_set": false, "is_truncate_disabled": false, "is_root_user_set": false}}, "table": {{"city": {city}, "frozen": {frozen}, "kept": {kept}, "pair": {pair}}}, "sql": {{}}}}"#)).expect("the schema is accepted");
        let with = |route: &str, entry: &str| EMPTY.replace(&format!(r#""{route}": {{}}"#), &format!(r#""{route}": {entry}"#));
        let refused = |route: &str, entry: &str| parse(&with(route, entry), &schema).err().expect("the access is refused");
        assert!(parse(&with(MY_OBJECT_READ, r#"{"city": {"blocked_column": [], "owner_column": ["user_id"]}}"#), &schema).is_ok());
        assert_eq!(refused(MY_OBJECT_READ, r#"{"city": {"blocked_column": []}}"#), ["'GET /my/object-read/{table}': 'access': table 'city' needs owner_column, the columns that make a row the caller's"]);
        assert_eq!(refused(MY_OBJECT_READ, r#"{"city": {"blocked_column": [], "owner_column": []}}"#), ["'GET /my/object-read/{table}': 'access': table 'city': owner_column names at least one column"]);
        assert_eq!(refused(MY_OBJECT_UPDATE, r#"{"city": {"blocked_column": [], "owner_column": ["label", "nothing", "user_id", "user_id"]}}"#), [
            "'PUT /my/object-update/{table}': 'access': table 'city': owner column 'label' is not a bigint column of the table",
            "'PUT /my/object-update/{table}': 'access': table 'city': owner column 'nothing' is not a bigint column of the table",
            "'PUT /my/object-update/{table}': 'access': table 'city' names owner column 'user_id' twice",
        ]);
        for route in [ADMIN_OBJECT_READ, PUBLIC_OBJECT_CREATE, MY_OBJECT_CREATE, ADMIN_OBJECT_UPDATE] {
            assert_eq!(refused(route, r#"{"city": {"blocked_column": [], "owner_column": ["user_id"]}}"#), [format!("'{route}': 'access': table 'city': owner_column is only for a table under a /my object route")]);
        }
        assert_eq!(refused(ADMIN_OBJECT_DELETE, r#"{"kept": {"blocked_column": []}, "pair": {"blocked_column": []}, "city": {"blocked_column": ["label"]}}"#), [
            "'DELETE /admin/object-delete/{table}': 'access': table 'city': blocked_column is empty for a delete, which takes no column",
            "'DELETE /admin/object-delete/{table}': 'access': table 'kept' is delete disabled in 'schema.json'",
            "'DELETE /admin/object-delete/{table}': 'access': table 'pair' needs a primary key of one column, which names the row",
        ]);
        assert_eq!(refused(MY_OBJECT_DELETE, r#"{"city": {"blocked_column": []}}"#), ["'DELETE /my/object-delete/{table}': 'access': table 'city' needs owner_column, the columns that make a row the caller's"]);
        assert_eq!(refused(ADMIN_OBJECT_UPDATE, r#"{"frozen": {"blocked_column": []}, "pair": {"blocked_column": []}}"#), ["'PUT /admin/object-update/{table}': 'access': table 'frozen' is update disabled in 'schema.json'", "'PUT /admin/object-update/{table}': 'access': table 'pair' needs a primary key of one column, which names the row"]);
    }

    // Switch needs `deactivated_at` time column, one key, updates allowed, no blocked column, owner on /my.
    #[test]
    fn a_table_is_switched_off_only_where_it_has_the_column() {
        let column = |name: &str, datatype: &str| text::column(name, datatype, ["id", "a", "b"].contains(&name));
        let table = |columns: &[String], key: &str, is_update_disabled: bool| text::table(columns, key, is_update_disabled, false);
        let task = table(&[column("id", "bigint"), column("user_id", "bigint"), column("deactivated_at", "timestamptz"), column("deactivated_by_id", "bigint")], r#""id""#, false);
        let plain = table(&[column("id", "bigint"), column("user_id", "bigint")], r#""id""#, false);
        let dated = table(&[column("id", "bigint"), column("deactivated_at", "date"), column("deactivated_by_id", "text")], r#""id""#, false);
        let frozen = table(&[column("id", "bigint"), column("deactivated_at", "timestamptz")], r#""id""#, true);
        let pair = table(&[column("a", "bigint"), column("b", "bigint"), column("deactivated_at", "timestamptz")], r#""a", "b""#, false);
        let schema = crate::postgres::schema::read(&format!(r#"{{"control": {{"extension": [], "is_updated_at_set": false, "is_truncate_disabled": false, "is_root_user_set": false}}, "table": {{"task": {task}, "plain": {plain}, "dated": {dated}, "frozen": {frozen}, "pair": {pair}}}, "sql": {{}}}}"#)).expect("the schema is accepted");
        let with = |route: &str, entry: &str| EMPTY.replace(&format!(r#""{route}": {{}}"#), &format!(r#""{route}": {entry}"#));
        let refused = |route: &str, entry: &str| parse(&with(route, entry), &schema).err().expect("the access is refused");
        for route in [ADMIN_OBJECT_DEACTIVATE, ADMIN_OBJECT_ACTIVATE] {
            assert!(parse(&with(route, r#"{"task": {"blocked_column": []}}"#), &schema).is_ok(), "{route}");
            assert_eq!(refused(route, r#"{"plain": {"blocked_column": []}, "dated": {"blocked_column": []}, "frozen": {"blocked_column": []}, "pair": {"blocked_column": []}, "task": {"blocked_column": ["user_id"], "owner_column": ["user_id"]}}"#), [
                format!("'{route}': 'access': table 'dated' needs a column 'deactivated_at' of type timestamptz, which says a row is switched off"),
                format!("'{route}': 'access': table 'dated': column 'deactivated_by_id' must be of type bigint, the user who switched the row off"),
                format!("'{route}': 'access': table 'frozen' is update disabled in 'schema.json'"),
                format!("'{route}': 'access': table 'pair' needs a primary key of one column, which names the row"),
                format!("'{route}': 'access': table 'plain' needs a column 'deactivated_at' of type timestamptz, which says a row is switched off"),
                format!("'{route}': 'access': table 'task': blocked_column is empty for a deactivate or activate, which takes no column"),
                format!("'{route}': 'access': table 'task': owner_column is only for a table under a /my object route"),
            ]);
        }
        assert!(parse(&with(MY_OBJECT_DEACTIVATE, r#"{"task": {"blocked_column": [], "owner_column": ["user_id"]}}"#), &schema).is_ok());
        assert_eq!(refused(MY_OBJECT_DEACTIVATE, r#"{"task": {"blocked_column": [], "buffer_rows": 5}}"#), ["'PUT /my/object-deactivate/{table}': 'access': table 'task': buffer_rows is only for a table under an object create route", "'PUT /my/object-deactivate/{table}': 'access': table 'task' needs owner_column, the columns that make a row the caller's"]);
        // `users`/log never written here; repo api.json ships `test` under admin's
        let (schema, access) = (self::schema(), parse(&crate::core::repo_access(), &self::schema()).expect("Electron's access is accepted"));
        for route in [ADMIN_OBJECT_DEACTIVATE, ADMIN_OBJECT_ACTIVATE] {
            assert_eq!(access[route].keys().collect::<Vec<_>>(), ["test"], "{route}");
            let text = crate::core::repo_access().replace(&format!(r#""{route}":{{"test":"#), &format!(r#""{route}":{{"users":{{"blocked_column":[]}},"log_api":{{"blocked_column":[]}},"message":{{"blocked_column":[]}},"test":"#));
            let errors = parse(&text, &schema).err().expect("the access is refused");
            assert!(errors.contains(&format!("'{route}': 'access': table 'users' is never written through an object route")) && errors.contains(&format!("'{route}': 'access': table 'log_api' is never written through an object route")) && errors.contains(&format!("'{route}': 'access': table 'message' needs a column 'deactivated_at' of type timestamptz, which says a row is switched off")), "{errors:?}");
        }
    }

    const EMPTY: &str = r#"{"GET /public/object-export/{table}": {}, "GET /private/object-export/{table}": {}, "POST /admin/object-import-create/{table}": {}, "PUT /admin/object-import-update/{table}": {}, "POST /admin/object-import-delete/{table}": {}, "GET /public/object-group/{table}": {}, "GET /private/object-group/{table}": {}, "GET /my/object-group/{table}": {}, "GET /admin/object-group/{table}": {}, "GET /my/object-export/{table}": {}, "GET /admin/object-export/{table}": {}, "DELETE /my/object-delete/{table}": {}, "DELETE /admin/object-delete/{table}": {}, "PUT /my/object-update/{table}": {}, "PUT /admin/object-update/{table}": {}, "PUT /my/object-deactivate/{table}": {}, "PUT /admin/object-deactivate/{table}": {}, "PUT /admin/object-activate/{table}": {}, "POST /public/object-create/{table}": {}, "POST /my/object-create/{table}": {}, "POST /admin/object-create/{table}": {}, "GET /public/object-read/{table}": {}, "GET /private/object-read/{table}": {}, "GET /my/object-read/{table}": {}, "GET /admin/object-read/{table}": {}, "GET /public/user-read": {}, "GET /private/user-read": {}, "GET /my/profile": {}, "PUT /my/profile-update": {}, "GET /admin/user-read": {}, "PUT /admin/user-update": {}}"#;
}
