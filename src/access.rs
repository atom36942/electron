// `access.json`: which columns a route does not read or write. One entry per route that takes
// one, keyed like `api.json` ("GET /my/profile"); under it each table the route may touch, with
// its `blocked_column`. On a GET a blocked column is never answered; on a PUT it is refused when
// sent. A table not written under a route is not reached by it. The columns Electron fills itself
// (`SYSTEM_COLUMN`, `USERS_SYSTEM_COLUMN`) are never written by a route and are not listed here.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::constant::{SCHEMA_FILE, SYSTEM_COLUMN, USERS_ACTIVE_ONLY, USERS_READ_BLOCKED_COLUMN, USERS_SYSTEM_COLUMN, USERS_UPDATE_BLOCKED_COLUMN};
use crate::schema::{Schema, TABLE_USERS};

pub const MY_PROFILE: &str = "GET /my/profile";
pub const MY_PROFILE_UPDATE: &str = "PUT /my/profile-update";
pub const ADMIN_USER_READ: &str = "GET /admin/user-read";
pub const PUBLIC_USER_READ: &str = "GET /public/user-read";
pub const PRIVATE_USER_READ: &str = "GET /private/user-read";
pub const ADMIN_USER_UPDATE: &str = "PUT /admin/user-update";

// The routes that take an entry: (key, it reads, it may name tables other than `users`).
const ROUTE: [(&str, bool, bool); 6] = [(PUBLIC_USER_READ, true, true), (PRIVATE_USER_READ, true, true), (MY_PROFILE, true, false), (MY_PROFILE_UPDATE, false, false), (ADMIN_USER_READ, true, true), (ADMIN_USER_UPDATE, false, false)];

// The routes that read rows through the read engine: (key, the condition every `users` row read meets).
pub const READ_ROUTE: [(&str, Option<&str>); 3] = [(PUBLIC_USER_READ, Some(USERS_ACTIVE_ONLY)), (PRIVATE_USER_READ, Some(USERS_ACTIVE_ONLY)), (ADMIN_USER_READ, None)];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub blocked_column: Vec<String>,
}

pub type Access = BTreeMap<String, BTreeMap<String, Rule>>;

pub fn read(path: &str, schema: &Schema) -> Result<Access, Vec<String>> {
    let text = std::fs::read_to_string(path).map_err(|error| vec![format!("'{path}' cannot be read: {error}")])?;
    parse(&text, schema).map_err(|errors| errors.into_iter().map(|error| format!("'{path}': {error}")).collect())
}

pub fn parse(text: &str, schema: &Schema) -> Result<Access, Vec<String>> {
    let entries: BTreeMap<String, serde_json::Value> = serde_json::from_str(text).map_err(|error| vec![format!("not a valid access file: {error}")])?;
    let mut access = Access::new();
    let mut errors = Vec::new();
    // each entry is read alone, so a wrong one is named by its route
    for (key, value) in entries {
        match serde_json::from_value::<BTreeMap<String, Rule>>(value) {
            Ok(entry) => drop(access.insert(key, entry)),
            Err(error) => errors.push(format!("'{key}': {error}")),
        }
    }
    if errors.is_empty() {
        errors = check(&access, schema);
    }
    if errors.is_empty() { Ok(access) } else { Err(errors) }
}

// Every route that takes an entry has one and no other route does; a table and a column named
// are in `schema.json`; and what must never be read or sent through these routes is blocked.
fn check(access: &Access, schema: &Schema) -> Vec<String> {
    let mut errors = Vec::new();
    for key in access.keys().filter(|key| !ROUTE.iter().any(|(route, _, _)| route == key)) {
        errors.push(format!("entry '{key}' has no route that takes one ({})", ROUTE.map(|(route, _, _)| route).join(", ")));
    }
    for (key, is_read, is_any_table) in ROUTE {
        let Some(entry) = access.get(key) else {
            errors.push(format!("route '{key}' has no entry"));
            continue;
        };
        for (name, rule) in entry {
            let Some(table) = schema.table.get(name.as_str()) else {
                errors.push(format!("'{key}': table '{name}' is not in '{SCHEMA_FILE}'"));
                continue;
            };
            if !is_any_table && name != TABLE_USERS {
                errors.push(format!("'{key}': the route takes only table '{TABLE_USERS}', not '{name}'"));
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
        // `users` has its own routes for these, so they are never read or sent through this one
        let Some(users) = schema.table.get(TABLE_USERS) else { continue };
        let Some(rule) = entry.get(TABLE_USERS) else {
            errors.push(format!("'{key}': table '{TABLE_USERS}' has no entry"));
            continue;
        };
        let required: &[&str] = if is_read { &USERS_READ_BLOCKED_COLUMN } else { &USERS_UPDATE_BLOCKED_COLUMN };
        for column in required.iter().filter(|column| users.column.iter().any(|known| known.name == **column)) {
            if !rule.blocked_column.iter().any(|blocked| blocked == column) {
                errors.push(format!("'{key}': table '{TABLE_USERS}' must block '{column}' (it has its own route)"));
            }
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

// The columns of `users` an update route takes, each with its datatype: every column of
// `schema.json` but the ones Electron fills itself and the ones the route blocks.
pub fn users_update_column(access: &Access, schema: &Schema, route: &str) -> Vec<(String, String)> {
    let columns = schema.table.get(TABLE_USERS).map_or(&[][..], |table| &table.column);
    let blocked = blocked(access, route, TABLE_USERS);
    columns
        .iter()
        .filter(|column| !SYSTEM_COLUMN.contains(&column.name.as_str()) && !USERS_SYSTEM_COLUMN.contains(&column.name.as_str()) && !blocked.contains(&column.name))
        .map(|column| (column.name.clone(), column.datatype.clone()))
        .collect()
}

// The tables a read route may reach, each with the columns it may read; `users_only` is the
// condition every row of `users` read through it meets.
pub fn read_tables(access: &Access, schema: &Schema, route: &str, users_only: Option<&'static str>) -> crate::read::Tables {
    let mut tables = crate::read::Tables::new();
    for (name, rule) in access.get(route).into_iter().flatten() {
        let Some(table) = schema.table.get(name.as_str()) else { continue };
        let column = table.column.iter().filter(|column| !rule.blocked_column.contains(&column.name)).map(|column| (column.name.clone(), column.datatype.clone())).collect();
        let key = match table.primary_key.as_slice() {
            [key] => Some(key.clone()),
            _ => None,
        };
        // kept for as long as the server runs, like the routes themselves
        let name: &'static str = Box::leak(name.clone().into_boxed_str());
        tables.insert(name, crate::read::Table { name: name.to_string(), column, key, only: users_only.filter(|_| name == TABLE_USERS) });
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
}

impl Users {
    pub fn new(access: &Access, schema: &Schema) -> Users {
        Users {
            my_row: users_row(access, MY_PROFILE),
            admin_row: users_row(access, ADMIN_USER_READ),
            my_update_column: users_update_column(access, schema, MY_PROFILE_UPDATE).into_iter().map(|(name, _)| name).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema() -> Schema {
        crate::schema::read(include_str!("../schema.json")).expect("the repo's schema.json is accepted")
    }

    fn refused(text: &str) -> Vec<String> {
        parse(text, &schema()).err().expect("the access file is refused")
    }

    // The two routes that show users to others ship with only `id` and `name` open, and never a deactivated user.
    #[test]
    fn the_public_and_private_reads_ship_with_id_and_name_only() {
        let (schema, access) = (schema(), parse(include_str!("../access.json"), &schema()).expect("the repo's access.json is accepted"));
        for (route, only) in READ_ROUTE.iter().filter(|(route, _)| *route != ADMIN_USER_READ) {
            let tables = read_tables(&access, &schema, route, *only);
            assert_eq!(tables[TABLE_USERS].column.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["id", "name"], "{route}");
            assert_eq!(tables[TABLE_USERS].only, Some(USERS_ACTIVE_ONLY));
        }
    }

    // The repo's access.json: the owner changes their login name, name, email and mobile, an admin
    // also the parent, and nobody reads the password.
    #[test]
    fn the_repo_file_gives_the_users_routes_their_columns() {
        let (schema, access) = (schema(), parse(include_str!("../access.json"), &schema()).expect("the repo's access.json is accepted"));
        let names = |route: &str| users_update_column(&access, &schema, route).into_iter().map(|(name, _)| name).collect::<Vec<_>>();
        assert_eq!(names(MY_PROFILE_UPDATE), ["username", "name", "email", "mobile"]);
        assert_eq!(names(ADMIN_USER_UPDATE), ["username", "name", "email", "mobile", "parent_id"]);
        assert_eq!(users_row(&access, MY_PROFILE), "(to_jsonb(u) - ARRAY['password']::text[])::text");
        let tables = read_tables(&access, &schema, ADMIN_USER_READ, None);
        assert!(tables.len() == 1 && tables[TABLE_USERS].column.len() == schema.table[TABLE_USERS].column.len() - 1 && !tables[TABLE_USERS].column.iter().any(|(name, _)| name == "password"));
    }

    // A project blocks more: a column of its own is then not read, and not taken by the update.
    #[test]
    fn a_project_blocks_more_columns_and_tables_are_closed_unless_written() {
        let text = include_str!("../access.json").replace(r#""GET /admin/user-read":   {"users": {"blocked_column": ["password"]}}"#, r#""GET /admin/user-read": {"users": {"blocked_column": ["password", "mobile"]}, "message": {"blocked_column": []}}"#).replace(r#"["parent_id", "password", "role", "#, r#"["parent_id", "username", "email", "password", "role", "#);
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
        assert_eq!(refused(r#"{"GET /my/profile": {"users": {"blocked": []}}}"#), ["'GET /my/profile': unknown field `blocked`, expected `blocked_column`"]);
        let entry = |read: &str| format!(r#"{{"GET /my/profile": {read}, "PUT /my/profile-update": {{"users": {{"blocked_column": ["password", "role", "permissions", "deactivated_at", "deactivated_by_id", "deactivated_reason"]}}}}, "GET /admin/user-read": {{"users": {{"blocked_column": ["password"]}}}}, "GET /public/user-read": {{"users": {{"blocked_column": ["password"]}}}}, "GET /private/user-read": {{"users": {{"blocked_column": ["password"]}}}}}}"#);
        assert_eq!(
            refused(&entry(r#"{"users": {"blocked_column": ["nothing", "name", "name"]}, "test": {"blocked_column": []}, "none": {"blocked_column": []}}"#).replace(r#""role", "#, "")),
            [
                "'GET /my/profile': table 'none' is not in 'schema.json'",
                "'GET /my/profile': the route takes only table 'users', not 'test'",
                "'GET /my/profile': table 'users' has no column 'nothing'",
                "'GET /my/profile': table 'users' blocks 'name' twice",
                "'GET /my/profile': table 'users' must block 'password' (it has its own route)",
                "'PUT /my/profile-update': table 'users' must block 'role' (it has its own route)",
                "route 'PUT /admin/user-update' has no entry",
            ]
        );
        assert_eq!(refused(&include_str!("../access.json").replace(r#""GET /my/profile":        {"users": {"blocked_column": ["password"]}}"#, r#""GET /my/profile": {}, "GET /health": {}"#)), ["entry 'GET /health' has no route that takes one (GET /public/user-read, GET /private/user-read, GET /my/profile, PUT /my/profile-update, GET /admin/user-read, PUT /admin/user-update)", "'GET /my/profile': table 'users' has no entry"]);
    }

    // A deployment whose schema has no `users` table: the four entries are there and empty.
    #[test]
    fn without_a_users_table_the_entries_are_empty() {
        let schema = crate::schema::read(r#"{"control": {"extension": [], "is_updated_at_set": false, "is_truncate_disabled": false, "is_root_user_set": false}, "table": {}, "sql": {}}"#).expect("an empty schema is accepted");
        assert!(parse(EMPTY, &schema).is_ok());
        assert_eq!(parse(include_str!("../access.json"), &schema).err().unwrap()[0], "'GET /public/user-read': table 'users' is not in 'schema.json'");
    }

    const EMPTY: &str = r#"{"GET /public/user-read": {}, "GET /private/user-read": {}, "GET /my/profile": {}, "PUT /my/profile-update": {}, "GET /admin/user-read": {}, "PUT /admin/user-update": {}}"#;
}
