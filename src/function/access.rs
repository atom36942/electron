// `access` key of each ROUTE entry in `api.json`: the tables the route reaches and their columns. Here: each rule read and
// checked; the route table (`ROUTE`, one fact per route) is `route.rs`, what a route reaches beyond its written tables
// `reach.rs`, `users`' rules `users.rs`. `load::api_read` requires `access` on these routes, refuses it elsewhere, hands it here by route.
// A table's rule names at most one of `allowed_column` (a later-added column is closed) or `blocked_column` (later-added is open);
// neither: every column (`{}`). Both kept as `Rule::blocked_column`. Read: closed column never answered; write: refused when sent.
// `/my`: `owner_column` defaults to `created_by_id` where the table has it; a column or a path through parents (`owner.rs`).
// `schema.json` `is_system`: no object route writes it.
// `where` on a table: the read engine's filter form, always ANDed with the caller's (reads, group, export, and the keyed writes).

mod route;
mod reach;
mod users;

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::constant::{CREATOR_COLUMN, DEACTIVATED_COLUMN, SYSTEM_COLUMN, DEACTIVATED_AT_COLUMN, DEACTIVATED_AT_DATATYPE, DEACTIVATED_BY_COLUMN, DEACTIVATED_BY_DATATYPE, OBJECT_BUFFER_ROWS_LIMIT, OWNER_PATH_MARK, SCHEMA_FILE};
use crate::function::object::{Import, Switch};
use crate::function::owner::{resolve, resolve_parent};
use crate::function::read::Fixed;
use crate::postgres::schema::{Schema, TABLE_USERS};
use reach::{admin_reach, admin_users_relation, is_servable};
pub use reach::{admin_users_list, follows, is_admin_object, read_tables, ADMIN_UNREACHED};
use users::{is_users_allowed, is_users_unreached, users_listing_wanted};
pub use users::Users;
pub use route::*;

// the two lists' keys, as `Written` reads them
pub(super) const ALLOWED_COLUMN_KEY: &str = "allowed_column";
pub(super) const BLOCKED_COLUMN_KEY: &str = "blocked_column";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    blocked_column: Option<Vec<String>>,
    allowed_column: Option<Vec<String>>,
    owner_column: Option<Vec<String>>,
    buffer_rows: Option<usize>,
    #[serde(rename = "where")]
    fixed: Option<serde_json::Value>,
    parent_owner: Option<BTreeMap<String, String>>,
}

// allowed turned into blocked: the table's other columns at this start
#[derive(Clone)]
pub struct Rule {
    pub blocked_column: Vec<String>,
    // /my routes only, always there; first is the default when caller names no `owner=`
    pub owner_column: Option<Vec<String>>,
    // object create routes only: `mode=buffer` (`buffer.rs`) flushes this many rows at once
    pub buffer_rows: Option<usize>,
    // `where`: checked against every column of the table
    pub fixed: Option<Fixed>,
    // /my create, update, import-create: a sent parent column names a parent row the caller owns by the path
    pub parent_owner: BTreeMap<String, String>,
}

impl Rule {
    // every column, no other key: a table an /admin route reaches unwritten
    fn every() -> Rule {
        Rule { blocked_column: Vec::new(), owner_column: None, buffer_rows: None, fixed: None, parent_owner: BTreeMap::new() }
    }
}

pub type Access = BTreeMap<String, BTreeMap<String, Rule>>;

// `access` of each route as written, by route: `parse`'s input
pub type Reach = serde_json::Map<String, serde_json::Value>;

// as `read` with no route checked by check_sql: the tests' form
#[cfg(test)]
pub fn parse(text: &str, schema: &Schema) -> Result<Access, Vec<String>> {
    read(text, schema, &[])
}

// `checked`: the routes with a `check_sql` (it decides a sent owner path's first step: `owner_paths_held`)
pub fn read(text: &str, schema: &Schema, checked: &[&str]) -> Result<Access, Vec<String>> {
    let entries: BTreeMap<String, serde_json::Value> = serde_json::from_str(text).map_err(|error| vec![format!("not valid access rules: {error}")])?;
    let mut access = Access::new();
    let mut errors = Vec::new();
    // a following route's (`follows`) tables closed by null, and every route's tables as written: what it takes from the route it follows
    let mut closed_follow: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let written_raw: BTreeMap<String, serde_json::Value> = entries.clone();
    // `users` under the admin's object read as the admin's user read lists it: what that read brings by a relation unless written
    let admin_users = written_raw.get(ADMIN_USER_READ).and_then(|entry| entry.get(TABLE_USERS)).and_then(admin_users_list);
    let mut is_admin_users_closed = false;
    // each entry parsed alone so an error names its route
    for (key, value) in entries {
        let written = match serde_json::from_value::<BTreeMap<String, Option<Written>>>(value) {
            Ok(written) => written,
            Err(error) => {
                errors.push(format!("'{key}': 'access': {error}"));
                continue;
            }
        };
        let is_admin_object = route(&key).is_some_and(Route::is_admin_object);
        let is_follow = follows(&key).is_some();
        // the followed route's tables as written: a table written there is not reached here with every column, so `{}` says something
        let followed_written = follows(&key).and_then(|followed| written_raw.get(followed)).and_then(serde_json::Value::as_object);
        let mut entry = BTreeMap::new();
        let mut closed = Vec::new();
        for (name, written) in written {
            let is_users = name == TABLE_USERS;
            // `null`: an /admin object route's table closed
            let Some(Written { blocked_column, allowed_column, owner_column, buffer_rows, fixed, parent_owner }) = written else {
                if is_follow && schema.table.contains_key(name.as_str()) && !is_users {
                    closed_follow.entry(key.clone()).or_default().push(name);
                } else if is_admin_object && schema.table.contains_key(name.as_str()) && (!is_users || key == ADMIN_OBJECT_READ) {
                    is_admin_users_closed |= is_users;
                    closed.push(name);
                } else if is_admin_object && is_users {
                    errors.push(format!("'{key}': 'access': table '{name}' is null, which closes a table no /admin write reaches unwritten (it has its own routes): leave it out"));
                } else if is_admin_object {
                    errors.push(format!("'{key}': 'access': table '{name}' is null, which closes a table, and '{name}' is not in '{SCHEMA_FILE}'"));
                } else {
                    errors.push(format!("'{key}': 'access': table '{name}' is null: only an /admin object route, or a group or export route closing a table of its tier's read, closes a table so (the others reach only the tables written)"));
                }
                continue;
            };
            let is_allow_wanted = is_users_allowed(&key, &name);
            // delete/switch take no column
            let is_named = route(&key).and_then(Route::write) == Some(Write::Named);
            if blocked_column.as_ref().is_some_and(Vec::is_empty) {
                errors.push(format!("'{key}': 'access': table '{name}': \"blocked_column\": [] says nothing (a table written {{}} has every column): leave it out ('electron format' does it)"));
            }
            // owner columns: a /my route's rows
            let is_owned = route(&key).is_some_and(|route| route.is_owned) && !is_users;
            let has_creator = schema.table.get(name.as_str()).is_some_and(|table| table.column.iter().any(|column| column.name == CREATOR_COLUMN && column.datatype == crate::constant::USER_ID_DATATYPE));
            if is_owned && has_creator && owner_column.as_deref() == Some(&[CREATOR_COLUMN.to_string()][..]) {
                errors.push(format!("'{key}': 'access': table '{name}': \"owner_column\": [\"{CREATOR_COLUMN}\"] says nothing (a /my route's rows are the caller's by {CREATOR_COLUMN} unless written): leave it out ('electron format' does it)"));
            }
            let owner_column = match owner_column {
                None if is_owned && has_creator => Some(vec![CREATOR_COLUMN.to_string()]),
                written => written,
            };
            let fixed = match fixed {
                None => None,
                Some(_) if !route(&key).is_some_and(Route::is_fixed) => {
                    errors.push(format!("'{key}': 'access': table '{name}': where is only under a read, group, export, update, deactivate, activate or delete route (the rows it reaches)"));
                    None
                }
                Some(serde_json::Value::Array(conditions)) if conditions.is_empty() => {
                    errors.push(format!("'{key}': 'access': table '{name}': \"where\": [] says nothing (every row is reached): leave it out ('electron format' does it)"));
                    None
                }
                // an unknown table is named once, by check()
                Some(filter) => schema.table.get(name.as_str()).and_then(|table| {
                    let every = table.column.iter().map(|column| (column.name.clone(), column.datatype.clone())).collect();
                    Fixed::new(&filter, every).map_err(|error| errors.push(format!("'{key}': 'access': table '{name}': where: {error}"))).ok()
                }),
            };
            let is_said = blocked_column.is_some() || allowed_column.is_some() || owner_column.is_some() || buffer_rows.is_some() || fixed.is_some() || parent_owner.is_some();
            // `{}` only where the route reaches the table anyway; a table it cannot serve is named so check() says why
            let is_reached = schema.table.get(name.as_str()).is_some_and(|table| !ADMIN_UNREACHED.contains(&name.as_str()) && route(&key).is_some_and(|route| is_servable(route, table)));
            if key == ADMIN_OBJECT_READ && is_users && admin_users.is_some() && written_raw.get(&key).and_then(|entry| entry.get(&name)) == admin_users.as_ref() {
                errors.push(format!("'{key}': 'access': table 'users' is written as '{ADMIN_USER_READ}' lists it, which says nothing (the admin's reads bring users by a relation so unless written): leave it out ('electron format' does it), or null to close it"));
            }
            if is_admin_object && is_reached && !is_said && !followed_written.is_some_and(|followed| followed.contains_key(&name)) {
                errors.push(format!("'{key}': 'access': table '{name}': {{}} says nothing (an /admin object route reaches every table of the project's own with every column): leave it out ('electron format' does it), or null to close it"));
            }
            if parent_owner.as_ref().is_some_and(BTreeMap::is_empty) {
                errors.push(format!("'{key}': 'access': table '{name}': \"parent_owner\": {{}} says nothing (no sent parent is checked): leave it out"));
            }
            let blocked_column = match (blocked_column, allowed_column) {
                (None, None) if !is_users => Vec::new(),
                (Some(blocked), None) if !is_allow_wanted => blocked,
                (None, Some(_)) if is_named => {
                    errors.push(format!("'{key}': 'access': table '{name}': a delete, deactivate or activate takes no column: leave allowed_column out"));
                    continue;
                }
                (None, Some(allowed)) => {
                    // unknown table reported once below, not per column
                    let (known, is_known) = schema.table.get(name.as_str()).map_or((&[][..], false), |table| (&table.column[..], true));
                    let is_write = route(&key).and_then(Route::write).is_some();
                    for (position, column) in allowed.iter().enumerate() {
                        if is_known && !known.iter().any(|known| &known.name == column) {
                            errors.push(format!("'{key}': 'access': table '{name}' has no column '{column}'"));
                        }
                        if is_write && known.iter().any(|known| &known.name == column && known.is_system) {
                            errors.push(format!("'{key}': 'access': table '{name}' allows column '{column}', which is_system in '{SCHEMA_FILE}': no object route writes it (the project's own routes and jobs do)"));
                        }
                        // never taken by a write (`is_taken`): allowed, it would only be refused when sent
                        if is_write && SYSTEM_COLUMN.contains(&column.as_str()) {
                            errors.push(format!("'{key}': 'access': table '{name}' allows column '{column}', which Electron fills itself (an update names its row by the key without it): leave it out"));
                        }
                        if is_write && DEACTIVATED_COLUMN.contains(&column.as_str()) {
                            errors.push(format!("'{key}': 'access': table '{name}' allows column '{column}', which has its own routes (object-deactivate, object-activate): leave it out"));
                        }
                        if allowed[..position].contains(column) {
                            errors.push(format!("'{key}': 'access': table '{name}' allows '{column}' twice"));
                        }
                    }
                    known.iter().map(|column| column.name.clone()).filter(|column| !allowed.contains(column)).collect()
                }
                // named by `check`: `users` is never under this route
                _ if is_users && is_users_unreached(&key) => Vec::new(),
                _ if is_users => {
                    errors.push(format!("'{key}': 'access': table '{name}' {}", users_listing_wanted(&key)));
                    continue;
                }
                _ => {
                    errors.push(format!("'{key}': 'access': table '{name}' names exactly one of allowed_column (the only columns answered or taken) and blocked_column (every column but these)"));
                    continue;
                }
            };
            let parent_owner = parent_owner.unwrap_or_default();
            entry.insert(name, Rule { blocked_column, owner_column, buffer_rows, fixed, parent_owner });
        }
        // a following route takes its reach from the route it follows, below
        if is_admin_object && !is_follow {
            admin_reach(&key, &mut entry, &closed, schema);
        }
        access.insert(key, entry);
    }
    if errors.is_empty() {
        // the routes writing `users` by an allow list: a column it never opens is named as allowed, not as left unblocked
        let users_allowed: Vec<&str> = written_raw.iter().filter(|(_, entry)| entry.get(TABLE_USERS).and_then(|rule| rule.get(ALLOWED_COLUMN_KEY)).is_some()).map(|(key, _)| key.as_str()).collect();
        errors = check(&access, schema, checked, &users_allowed);
    }
    // after the check: the admin's user read is checked where it is written, not again where its list is taken
    admin_users_relation(&mut access, is_admin_users_closed);
    reach::followed(&mut access, &written_raw, &closed_follow, schema, &mut errors);

    if errors.is_empty() { Ok(access) } else { Err(errors) }
}

// Tables/columns exist in `schema.json`; never-read/sent columns stay closed. Presence per route is `load::api_read`'s job.
fn check(access: &Access, schema: &Schema, checked: &[&str], users_allowed: &[&str]) -> Vec<String> {
    let mut errors = Vec::new();
    for route in routes(access) {
        let key = route.key;
        let is_object_write = route.write().is_some();
        let Some(entry) = access.get(key) else { continue };
        // no default reach: a copy reaches what it names
        if route.is_copy() && entry.is_empty() {
            errors.push(format!("'{key}': 'access': {{}} reaches no table: a copy of one of Electron's routes names the tables it reaches"));
        }
        for (name, rule) in entry {
            let Some(table) = schema.table.get(name.as_str()) else {
                errors.push(format!("'{key}': 'access': table '{name}' is not in '{SCHEMA_FILE}'"));
                continue;
            };
            if route.is_users_only() && name != TABLE_USERS {
                errors.push(format!("'{key}': 'access': the route takes only table '{TABLE_USERS}', not '{name}'"));
            }
            // its own routes write it (`users` is no `is_system` table: they are object writes too)
            if is_object_write && name == TABLE_USERS {
                errors.push(format!("'{key}': 'access': table '{name}' is never written through an object route"));
            }
            if is_object_write && table.is_system {
                errors.push(format!("'{key}': 'access': table '{name}' is_system in '{SCHEMA_FILE}': no object route writes it (the project's own routes and jobs do)"));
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
            // a page ends on the key (the `after` carries its values): a read hiding it could never answer
            if route.is_paged() {
                for column in table.primary_key.iter().filter(|column| rule.blocked_column.contains(column)) {
                    errors.push(format!("'{key}': 'access': table '{name}' hides its key column '{column}', which every page of a read ends on: let the route read it"));
                }
            }
            if route.is_delete() && !rule.blocked_column.is_empty() {
                errors.push(format!("'{key}': 'access': table '{name}': a delete takes no column: leave blocked_column out"));
            }
            if matches!(route.work, Work::Switch(_)) {
                if !rule.blocked_column.is_empty() {
                    errors.push(format!("'{key}': 'access': table '{name}': a deactivate or activate takes no column: leave blocked_column out"));
                }
                let datatype = |wanted: &str| table.column.iter().find(|column| column.name == wanted).map(|column| column.datatype.as_str());
                if datatype(DEACTIVATED_AT_COLUMN) != Some(DEACTIVATED_AT_DATATYPE) {
                    errors.push(format!("'{key}': 'access': table '{name}' needs a column '{DEACTIVATED_AT_COLUMN}' of type {DEACTIVATED_AT_DATATYPE}, which says a row is switched off"));
                }
                if datatype(DEACTIVATED_BY_COLUMN).is_some_and(|datatype| datatype != DEACTIVATED_BY_DATATYPE) {
                    errors.push(format!("'{key}': 'access': table '{name}': column '{DEACTIVATED_BY_COLUMN}' must be of type {DEACTIVATED_BY_DATATYPE}, the user who switched the row off"));
                } else if route.is_owned && route.work == Work::Switch(Switch::On) && datatype(DEACTIVATED_BY_COLUMN).is_none() {
                    errors.push(format!("'{key}': 'access': table '{name}' needs a column '{DEACTIVATED_BY_COLUMN}' of type {DEACTIVATED_BY_DATATYPE}: a /my activate reaches only the rows the caller deactivated"));
                }
            }
            if (route.is_update() || route.is_delete()) && table.primary_key.len() != 1 {
                errors.push(format!("'{key}': 'access': table '{name}' needs a primary key of one column, which names the row"));
            }
            if route.is_paged() && table.primary_key.is_empty() {
                errors.push(format!("'{key}': 'access': table '{name}' has no primary key, which ends a read's order so no row is skipped or repeated between pages: give it one in '{SCHEMA_FILE}'"));
            }
            if route.is_update() && table.is_update_disabled {
                errors.push(format!("'{key}': 'access': table '{name}' is update disabled in '{SCHEMA_FILE}'"));
            }
            // only under owned routes, always there; `users` has no owner
            let is_owned = route.is_owned && name != TABLE_USERS;
            match (&rule.owner_column, is_owned) {
                (Some(_), false) => errors.push(format!("'{key}': 'access': table '{name}': owner_column is only for a table under a /my object route")),
                (None, true) => errors.push(format!("'{key}': 'access': table '{name}' has no {CREATOR_COLUMN}, so it needs owner_column, the columns that make a row the caller's")),
                (Some(owners), true) if owners.is_empty() => errors.push(format!("'{key}': 'access': table '{name}': owner_column names at least one column")),
                (Some(owners), true) => {
                    for (position, column) in owners.iter().enumerate() {
                        if let Err(why) = resolve(schema, name, column) {
                            errors.push(format!("'{key}': 'access': table '{name}': owner column '{column}' {why}"));
                        }
                        if owners[..position].contains(column) {
                            errors.push(format!("'{key}': 'access': table '{name}' names owner column '{column}' twice"));
                        }
                    }
                }
                (None, false) => {}
            }
            errors.extend(owner_rules(key, name, rule, schema));
            errors.extend(owner_paths_held(access, schema, route, table, name, rule, checked.contains(&key)));
            if matches!(route.work, Work::Update | Work::Import(Import::Update)) {
                errors.extend(where_held(key, table, name, rule, ""));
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
        if !is_object_write && !route.is_export() {
            errors.extend(users::checked(route, entry, schema, users_allowed.contains(&key)));
        }
    }
    errors
}

// A /my write taking a parent column of an owner path could point a row at another's parent and plant it in their rows: the
// first step on the path's own table (`assignment_id` of submission's `assignment_id.course_id.teacher_id`), and each later step
// on the table it is read from (assignment's `course_id`: moved to another's course, every submission under it moves too). On
// every /my write of that table taking the column, it is checked by `parent_owner` with the rest of the path, by the route's
// `check_sql` (it sees the row's values: `is_checked`, the project's statement decides), or blocked. The paths are the ones
// every table's /my routes name. A plain owner column other than `created_by_id` stays assignable (a task given to someone).
fn owner_paths_held(access: &Access, schema: &Schema, route: &Route, table: &crate::postgres::schema::Table, name: &str, rule: &Rule, is_checked: bool) -> Vec<String> {
    if !route.is_parent_owned() || is_checked {
        return Vec::new();
    }
    let mut paths: Vec<(&String, &String)> = routes(access)
        .into_iter()
        .filter(|other| other.tier == Tier::My && other.is_owned)
        .filter_map(|other| access.get(other.key))
        .flat_map(|tables| tables.iter().flat_map(|(start, rule)| rule.owner_column.iter().flatten().filter(|path| path.contains(OWNER_PATH_MARK)).map(move |path| (start, path))))
        .collect();
    paths.sort();
    paths.dedup();
    let mut errors = Vec::new();
    for (start, path) in paths {
        let steps: Vec<&str> = path.split(OWNER_PATH_MARK).collect();
        let mut at = start.as_str();
        for (position, step) in steps[..steps.len() - 1].iter().enumerate() {
            let rest = steps[position + 1..].join(&OWNER_PATH_MARK.to_string());
            let which = if position == 0 { format!("the first step of owner path '{path}'") } else { format!("step {} of owner path '{path}' of table '{start}'", position + 1) };
            if at == name && is_taken(table, rule, step) {
                match rule.parent_owner.get(*step) {
                    Some(written) if *written == rest => {}
                    Some(written) => errors.push(format!("'{}': 'access': table '{name}': parent_owner '{step}' is '{written}', and {which} goes on as '{rest}': write \"parent_owner\": {{\"{step}\": \"{rest}\"}}", route.key)),
                    None => errors.push(format!("'{}': 'access': table '{name}' takes column '{step}', {which}, unchecked: a caller could point a row at another's parent; write \"parent_owner\": {{\"{step}\": \"{rest}\"}}, a check_sql on the route that checks :{step}, or block it here", route.key)),
                }
            }
            // checked at start (`owner::resolve`): every step but the last a parent column
            let Some(parent) = schema.table.get(at).and_then(|known| known.parent.iter().find(|parent| parent.column == *step)) else { break };
            at = parent.table.as_str();
        }
    }
    errors
}

// whether a write route takes `column` from the caller, as `object::writables` lays its fields (a keyed write's key apart): not
// filled by Electron, not `is_system`, not a switch's, not blocked
pub fn is_taken(table: &crate::postgres::schema::Table, rule: &Rule, column: &str) -> bool {
    !SYSTEM_COLUMN.contains(&column) && !DEACTIVATED_COLUMN.contains(&column) && !rule.blocked_column.iter().any(|blocked| blocked == column) && !table.column.iter().any(|known| known.name == column && known.is_system)
}

// An update taking a column its `where` filters on: a caller could move a row out of the rows the route may reach (and so into
// rows another route shows). `kept`: where the where came from, when kept from a followed route.
pub(super) fn where_held(key: &str, table: &crate::postgres::schema::Table, name: &str, rule: &Rule, kept: &str) -> Vec<String> {
    let key_column = table.primary_key.first();
    rule.fixed.iter().flat_map(Fixed::columns).filter(|column| is_taken(table, rule, column) && key_column != Some(column)).map(|column| format!("'{key}': 'access': table '{name}' takes column '{column}', which its where{kept} filters on: a caller could move a row out of the rows it may reach; block it here")).collect()
}

// `parent_owner`: on its routes, naming what the table has
fn owner_rules(key: &str, name: &str, rule: &Rule, schema: &Schema) -> Vec<String> {
    let mut errors = Vec::new();
    let at = format!("'{key}': 'access': table '{name}'");
    if !rule.parent_owner.is_empty() {
        if !route(key).is_some_and(Route::is_parent_owned) {
            errors.push(format!("{at}: parent_owner is only under a /my create, update or import-create (a sent parent the caller must own)"));
        } else if rule.buffer_rows.is_some() {
            errors.push(format!("{at}: parent_owner is checked with the caller, whom a buffered row's later write has not: leave buffer_rows out"));
        }
        for (column, path) in &rule.parent_owner {
            match resolve_parent(schema, name, column, path) {
                Err(why) => errors.push(format!("{at}: parent_owner '{column}' {why}")),
                Ok(_) if rule.blocked_column.contains(column) => errors.push(format!("{at}: parent_owner '{column}' is blocked here, so it is never sent")),
                Ok(_) => {}
            }
        }
    }
    errors
}

#[cfg(test)]
pub(super) mod tests;
