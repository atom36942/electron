// What each route reaches beyond what it writes: an /admin object route every table of the project's own it can serve
// (`ADMIN_UNREACHED` apart) unless written or null; a group or export its tier's read, the admin's import-update the admin's update
// (`follows`); and the tables a read route hands the read engine (`read_tables`).

use std::collections::BTreeMap;

use super::{route, Access, Route, Rule, Tier, Work, ADMIN_OBJECT_READ, ADMIN_USER_READ, ALLOWED_COLUMN_KEY, BLOCKED_COLUMN_KEY, ROUTE};
use crate::constant::{DEACTIVATED_AT_COLUMN, DEACTIVATED_AT_DATATYPE, JOB_RUN_TABLE, LOG_CHANGE_TABLE, LOG_TABLE, MESSAGE_TABLE};
use crate::function::object::Import;
use crate::function::owner::resolve;
use crate::function::read::{Table, Tables};
use crate::postgres::schema::{is_found_by, Schema, TABLE_USERS};

// Electron's tables an /admin object route reaches only where written (`{}` there opens one): `users` has its own routes, the rest
// are Electron's records; `log_change` holds whole earlier rows of other tables, so it would show what a route closes on them;
// `message` is between two users
pub const ADMIN_UNREACHED: [&str; 5] = [TABLE_USERS, LOG_TABLE, JOB_RUN_TABLE, LOG_CHANGE_TABLE, MESSAGE_TABLE];

// whether a route can serve a table at all: a switch needs `deactivated_at`, keyed work one key column, a read or export a
// primary key (its pages end on it), writes a table not `is_system` and not disabled for that work
pub(super) fn is_servable(route: &Route, table: &crate::postgres::schema::Table) -> bool {
    let is_switchable = table.column.iter().any(|column| column.name == DEACTIVATED_AT_COLUMN && column.datatype == DEACTIVATED_AT_DATATYPE);
    let is_keyed = table.primary_key.len() == 1;
    !(route.write().is_some() && table.is_system)
        && !(matches!(route.work, Work::Switch(_)) && !is_switchable)
        && !((route.is_update() || route.is_delete()) && !is_keyed)
        && !(route.is_paged() && table.primary_key.is_empty())
        && !(route.is_update() && table.is_update_disabled)
        && !(route.is_delete() && table.is_delete_disabled)
}

// the route another takes its tables and rules from: a /public, /private or /my group or export route its tier's object read;
// the admin's import-update the admin's update (the admin's group and export reach every table anyway)
pub fn follows(key: &str) -> Option<&'static str> {
    let route = route(key).filter(|route| !route.is_copy())?;
    let followed = match (route.tier, route.work) {
        (Tier::Admin, Work::Import(Import::Update)) => Work::Update,
        (Tier::Admin, _) => return None,
        _ if route.is_export() => Work::ObjectRead,
        _ => return None,
    };
    ROUTE.iter().find(|other| other.tier == route.tier && other.work == followed).map(|other| other.key)
}

pub fn is_admin_object(key: &str) -> bool {
    route(key).is_some_and(Route::is_admin_object)
}

// an /admin object route: every table of the project's own it can serve, every column, unless written (a limit) or null (closed)
pub(super) fn admin_reach(key: &str, entry: &mut BTreeMap<String, Rule>, closed: &[String], schema: &Schema) {
    let Some(route) = route(key) else { return };
    for (name, table) in &schema.table {
        if entry.contains_key(name) || closed.contains(name) || ADMIN_UNREACHED.contains(&name.as_str()) || !is_servable(route, table) {
            continue;
        }
        entry.insert(name.clone(), Rule { blocked_column: Vec::new(), ..Rule::every() });
    }
}

// `users` as the admin's user read lists it, that list alone (`{"blocked_column": [...]}` or `{"allowed_column": [...]}`): what the
// admin's object read brings by a relation unless written, so `users` written so there says nothing (start and `electron format`)
pub fn admin_users_list(users: &serde_json::Value) -> Option<serde_json::Value> {
    [BLOCKED_COLUMN_KEY, ALLOWED_COLUMN_KEY].into_iter().find_map(|list| Some(serde_json::Value::Object(serde_json::Map::from_iter([(list.to_string(), users.get(list)?.clone())]))))
}

// the admin's object read brings `users` by a relation as `GET /admin/user-read` shows them (its blocked columns), unless it
// writes `users` itself or closes it (`is_closed`): holding one route never shows more of a user than the user read does
pub(super) fn admin_users_relation(access: &mut Access, is_closed: bool) {
    let Some(blocked) = access.get(ADMIN_USER_READ).and_then(|entry| entry.get(TABLE_USERS)).map(|rule| rule.blocked_column.clone()) else { return };
    if let Some(read) = access.get_mut(ADMIN_OBJECT_READ).filter(|_| !is_closed) {
        read.entry(TABLE_USERS.to_string()).or_insert(Rule { blocked_column: blocked, ..Rule::every() });
    }
}


// a following route (`follows`) reaches what the route it follows reaches, with its rule (and its null closings), unless it
// writes the table itself (its rule) or null (closed); writing the followed route's rule again says nothing. Its own rule
// keeps the followed `where`, ANDed with its own: rows the followed route never reaches stay out (a group narrowing only
// columns never counts rows its read hides). `closed`: by route, the tables it closes by null; `written`: every route's access
// as written.
pub(super) fn followed(access: &mut Access, written: &BTreeMap<String, serde_json::Value>, closed: &BTreeMap<String, Vec<String>>, schema: &Schema, errors: &mut Vec<String>) {
    for (key, read) in ROUTE.iter().filter_map(|route| Some((route.key, follows(route.key)?))) {
        let read_written = written.get(read).and_then(serde_json::Value::as_object);
        if let Some(own) = written.get(key).and_then(serde_json::Value::as_object) {
            for (name, rule) in own {
                if read_written.and_then(|read| read.get(name)) == Some(rule) {
                    errors.push(format!("'{key}': 'access': table '{name}' is written as '{read}' writes it, which this route takes anyway: leave it out ('electron format' does it)"));
                }
            }
        }
        // after the check: a read refused is named once, at the read; what follows it was checked there
        if !errors.is_empty() {
            continue;
        }
        let is_owned = route(key).is_some_and(|route| route.is_owned);
        let inherited: Vec<(String, Rule)> = access
            .get(read)
            .map(|tables| {
                tables
                    .iter()
                    // `users` only for an export's relations (the user-id columns as usernames): a group has none, and `users` is never exported itself (`router::object_read`)
                    .filter(|(name, _)| name.as_str() != TABLE_USERS || route(key).is_some_and(|route| route.is_export()))
                    .map(|(name, rule)| (name.clone(), Rule { buffer_rows: None, owner_column: rule.owner_column.clone().filter(|_| is_owned), ..rule.clone() }))
                    .collect()
            })
            .unwrap_or_default();
        let shut = closed.get(key).cloned().unwrap_or_default();
        let entry = access.entry(key.to_string()).or_default();
        for (name, rule) in inherited {
            match entry.get_mut(&name) {
                Some(own) => {
                    let kept = match (&rule.fixed, &own.fixed) {
                        (Some(followed), Some(written)) => followed.and(written).map(Some),
                        (Some(followed), None) => Ok(Some(followed.clone())),
                        (None, written) => Ok(written.clone()),
                    };
                    match kept {
                        Ok(fixed) => own.fixed = fixed,
                        Err(error) => errors.push(format!("'{key}': 'access': table '{name}': where, with the where of '{read}' it keeps: {error}")),
                    }
                    // as `check` holds for the update itself
                    if let Some(table) = schema.table.get(name.as_str()).filter(|_| route(key).is_some_and(|route| route.work == Work::Import(Import::Update))) {
                        errors.extend(super::where_held(key, table, &name, own, &format!(" (with '{read}''s)")));
                    }
                }
                None if !shut.contains(&name) => drop(entry.insert(name, rule)),
                None => {}
            }
        }
    }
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
        let key = table.primary_key.clone();
        // checked at start: every owner resolves
        let owner = rule.owner_column.iter().flatten().filter_map(|written| resolve(schema, name, written).ok()).collect();
        let not_null = table.column.iter().filter(|column| column.is_not_null || table.primary_key.contains(&column.name)).map(|column| column.name.clone()).collect();
        let only = route.users_only().filter(|_| name == TABLE_USERS && !is_deactivated_shown);
        let found_by = table.column.iter().filter(|column| is_found_by(table, &column.name)).map(|column| column.name.clone()).collect();
        tables.insert(name.clone(), Table { name: name.clone(), column, key, not_null, only, fixed: rule.fixed.clone(), owner, found_by });
    }
    tables
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::function::access::tests::{owners, schema};
    use crate::constant::USERS_ACTIVE_ONLY;
    use crate::function::access::*;

    // Object route: blocked columns dropped, owner columns from file; `users` only via relation, no owner, under /my too another user's row (allowed columns).
    #[test]
    fn a_table_written_under_an_object_route_is_reached() {
        let text = crate::core::repo_access().replace(r#""GET /my/object-read/{table}":{}"#, r#""GET /my/object-read/{table}": {"message": {"blocked_column": ["body"], "owner_column": ["receiver_id", "created_by_id"]}, "users": {"allowed_column": ["id", "name"]}}"#);
        let (schema, access) = (schema(), parse(&text, &schema()).expect("the changed file is accepted"));
        let tables = read_tables(&access, &schema, MY_OBJECT_READ);
        assert_eq!(tables[TABLE_USERS].column.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["id", "name"]);
        // owner columns as the file orders them
        assert_eq!(owners(&tables["message"]), ["receiver_id", "created_by_id"]);
        assert!(!tables["message"].column.iter().any(|(name, _)| name == "body") && tables["message"].only.is_none());
        assert!(tables[TABLE_USERS].owner.is_empty() && tables[TABLE_USERS].only == Some(USERS_ACTIVE_ONLY) && !tables.contains_key("test"));
        // only an /admin object route reaches a project's tables unwritten; other tiers reach nothing until written
        // the admin's read reaches the project's tables by default, `users` by a relation as the admin's user read shows them;
        // Electron's change log and messages only where written
        let tables = read_tables(&access, &schema, ADMIN_OBJECT_READ);
        let blocking = parse(&crate::core::repo_access().replace(r#""GET /admin/user-read":{"users":{"blocked_column":["password","session"]}}"#, r#""GET /admin/user-read":{"users":{"blocked_column":["password","session","mobile"]}}"#), &schema).unwrap();
        assert_eq!(read_tables(&blocking, &schema, ADMIN_OBJECT_READ)[TABLE_USERS].column.len(), schema.table[TABLE_USERS].column.len() - 3);
        assert!(tables.len() == 2 && !tables.contains_key(crate::constant::LOG_CHANGE_TABLE) && !tables.contains_key(crate::constant::MESSAGE_TABLE) && tables["test"].column.len() == schema.table["test"].column.len() && !tables[TABLE_USERS].column.iter().any(|(name, _)| name == "password"));
        let shipped = parse(&crate::core::repo_access(), &schema).expect("Electron's access is accepted");
        for route in ROUTE.iter().filter(|route| route.tier != Tier::Admin && !matches!(route.work, Work::UserRead | Work::Profile | Work::ProfileUpdate)) {
            assert!(shipped[route.key].is_empty(), "{}", route.key);
        }
    }

    // A /public, /private or /my group or export reaches its tier's read tables with the read's rule, unless written or null.
    #[test]
    fn group_and_export_take_the_tables_of_their_tiers_read() {
        let schema = schema();
        let with = |entries: serde_json::Value| {
            let mut whole: serde_json::Value = serde_json::from_str(&crate::core::repo_access()).unwrap();
            for (key, rule) in entries.as_object().unwrap() {
                whole[key] = rule.clone();
            }
            parse(&whole.to_string(), &schema)
        };
        let access = with(serde_json::json!({MY_OBJECT_READ: {"test": {"blocked_column": ["title"]}, "message": {"owner_column": ["receiver_id"]}}, MY_OBJECT_EXPORT: {"message": null}})).unwrap();
        let group = read_tables(&access, &schema, MY_OBJECT_GROUP);
        assert!(group.contains_key("test") && group.contains_key("message") && !group["test"].column.iter().any(|(name, _)| name == "title") && owners(&group["message"]) == ["receiver_id"]);
        let export = read_tables(&access, &schema, MY_OBJECT_EXPORT);
        assert!(export.contains_key("test") && !export.contains_key("message"));
        // the group's own rule wins; the read's rule written again says nothing
        let narrowed = with(serde_json::json!({PRIVATE_OBJECT_READ: {"test": {}}, PRIVATE_OBJECT_GROUP: {"test": {"blocked_column": ["title"]}}})).unwrap();
        assert!(!read_tables(&narrowed, &schema, PRIVATE_OBJECT_GROUP)["test"].column.iter().any(|(name, _)| name == "title"));
        // its own rule keeps the read's where, ANDed with its own: a group narrowing columns never counts rows the read hides
        let published = serde_json::json!({"allowed_column": ["id", "status"], "where": [["status", "=", 2]]});
        let kept = with(serde_json::json!({PUBLIC_OBJECT_READ: {"test": published}, PUBLIC_OBJECT_GROUP: {"test": {"allowed_column": ["status"]}}, PUBLIC_OBJECT_EXPORT: {"test": {"allowed_column": ["id"], "where": [["type", "=", 1]]}}})).unwrap();
        let condition = |route: &str| read_tables(&kept, &schema, route)["test"].fixed.as_ref().map(|fixed| fixed.columns());
        assert_eq!((condition(PUBLIC_OBJECT_GROUP), condition(PUBLIC_OBJECT_EXPORT)), (Some(vec!["status".to_string()]), Some(vec!["status".to_string(), "type".to_string()])));
        assert_eq!(with(serde_json::json!({PRIVATE_OBJECT_READ: {"test": {}}, PRIVATE_OBJECT_GROUP: {"test": {}}})).err().unwrap(), ["'GET /private/object-group/{table}': 'access': table 'test' is written as 'GET /private/object-read/{table}' writes it, which this route takes anyway: leave it out ('electron format' does it)"]);
        // the admin's routes reach every table anyway; nothing follows there but import-update
        assert_eq!(follows(ADMIN_OBJECT_GROUP), None);
    }

    // The admin's import-update reaches the admin's update tables with its rule and its null closings, unless written or null.
    #[test]
    fn import_update_takes_the_tables_of_the_admins_update() {
        let schema = schema();
        let with = |entries: serde_json::Value| {
            let mut whole: serde_json::Value = serde_json::from_str(&crate::core::repo_access()).unwrap();
            for (key, rule) in entries.as_object().unwrap() {
                whole[key] = rule.clone();
            }
            parse(&whole.to_string(), &schema)
        };
        let blocked = |access: &Access, table: &str| access[ADMIN_OBJECT_IMPORT_UPDATE].get(table).map(|rule| rule.blocked_column.clone());
        assert_eq!(follows(ADMIN_OBJECT_IMPORT_UPDATE), Some(ADMIN_OBJECT_UPDATE));
        assert_eq!(blocked(&with(serde_json::json!({})).unwrap(), "test"), Some(Vec::new()));
        assert_eq!(blocked(&with(serde_json::json!({ADMIN_OBJECT_UPDATE: {"test": {"blocked_column": ["title"]}}})).unwrap(), "test"), Some(vec!["title".to_string()]));
        assert_eq!(blocked(&with(serde_json::json!({ADMIN_OBJECT_UPDATE: {"test": null}})).unwrap(), "test"), None);
        assert_eq!(blocked(&with(serde_json::json!({ADMIN_OBJECT_IMPORT_UPDATE: {"test": null}})).unwrap(), "test"), None);
        // its own rule wins, `{}` included where the update limits or closes the table
        assert_eq!(blocked(&with(serde_json::json!({ADMIN_OBJECT_UPDATE: {"test": null}, ADMIN_OBJECT_IMPORT_UPDATE: {"test": {}}})).unwrap(), "test"), Some(Vec::new()));
        // the update's rule or null written again says nothing; `{}` where the update reaches every column too
        let said = format!("'{ADMIN_OBJECT_IMPORT_UPDATE}': 'access': table 'test' is written as '{ADMIN_OBJECT_UPDATE}' writes it, which this route takes anyway: leave it out ('electron format' does it)");
        assert_eq!(with(serde_json::json!({ADMIN_OBJECT_UPDATE: {"test": {"blocked_column": ["title"]}}, ADMIN_OBJECT_IMPORT_UPDATE: {"test": {"blocked_column": ["title"]}}})).err().unwrap(), std::slice::from_ref(&said));
        assert_eq!(with(serde_json::json!({ADMIN_OBJECT_UPDATE: {"test": null}, ADMIN_OBJECT_IMPORT_UPDATE: {"test": null}})).err().unwrap(), [said]);
        assert_eq!(with(serde_json::json!({ADMIN_OBJECT_IMPORT_UPDATE: {"test": {}}})).err().unwrap().len(), 1);
    }
}
