// `users` under `access`: it names `allowed_column` where shown to others than owner/admin or where its row is changed
// (`Route::is_users_allowed`), else either list; so a project's new `users` column is hidden and unchangeable until listed there.
// `SYSTEM_COLUMN`, `USERS_SYSTEM_COLUMN` never taken. What the users routes take and answer, made once (`Users`).

use std::collections::BTreeMap;

use super::{route, Access, Route, Rule, Work, ADMIN_USER_READ, ADMIN_USER_UPDATE, MY_PROFILE, MY_PROFILE_UPDATE, SIGNUP};
use crate::function::encode::Answered;
use crate::constant::{SYSTEM_COLUMN, USERS_OWN_ROUTE_COLUMN, USERS_READ_BLOCKED_COLUMN, USERS_SYSTEM_COLUMN};
use crate::postgres::schema::{Schema, TABLE_USERS};
use crate::router::input::{Place, Taken};

pub(super) fn is_users_allowed(key: &str, table: &str) -> bool {
    table == TABLE_USERS && route(key).is_some_and(|route| route.is_users_allowed)
}

// `users` is never under an object write, group or export (`check` names it there): no list asked for
pub(super) fn is_users_unreached(key: &str) -> bool {
    route(key).is_some_and(|route| route.write().is_some() || route.is_export())
}

// refusal text: how `users` should be written under this route; each suggestion is accepted as written (a test feeds it back)
pub(super) fn users_listing_wanted(key: &str) -> String {
    if !is_users_allowed(key, TABLE_USERS) {
        return format!("names one of allowed_column (the only columns answered) and blocked_column (every column but these, {} among them): write {{\"{TABLE_USERS}\": {{\"allowed_column\": [\"id\", \"name\"]}}}}", USERS_READ_BLOCKED_COLUMN.map(|column| format!("'{column}'")).join(" and "));
    }
    if key.starts_with("GET ") {
        format!("is shown to others here, so it names allowed_column, the only columns answered, and no blocked_column: write {{\"{TABLE_USERS}\": {{\"allowed_column\": [\"id\", \"name\"]}}}}")
    } else {
        format!("is changed here, so it names allowed_column, the only columns the route takes, and no blocked_column: write {{\"{TABLE_USERS}\": {{\"allowed_column\": [\"name\", \"email\", \"mobile\"]}}}}")
    }
}

// the `users` columns a route never opens, with why: a read never answers `password`, `session`; a change never takes a column
// with its own route or one Electron fills
fn never_open(route: &Route) -> Vec<(&'static str, &'static str)> {
    if route.is_read() {
        USERS_READ_BLOCKED_COLUMN.iter().map(|column| (*column, "it is never read")).collect()
    } else {
        USERS_OWN_ROUTE_COLUMN.iter().map(|column| (*column, "it has its own route")).chain(SYSTEM_COLUMN.iter().chain(&USERS_SYSTEM_COLUMN).map(|column| (*column, "Electron fills it itself"))).collect()
    }
}

// a list opening a column the route never opens, on a route that is not an object write or an export; `is_allow_list`: written
// as allowed_column (turned into a block list of every other column), so named as allowed
pub(super) fn checked(route: &Route, entry: &BTreeMap<String, Rule>, schema: &Schema, is_allow_list: bool) -> Vec<String> {
    let key = route.key;
    let mut errors = Vec::new();
    // Electron's table, in every project's schema; only some unit tests' schemas lack it
    let Some(users) = schema.table.get(TABLE_USERS) else { return errors };
    let Some(rule) = entry.get(TABLE_USERS) else {
        if route.is_users_required {
            errors.push(format!("'{key}': 'access': table '{TABLE_USERS}' has no entry"));
        } else if route.work == Work::UserRead && !entry.is_empty() {
            // `{}` alone reaches nothing (the route answers 404); tables beside `users` are its relations'
            errors.push(format!("'{key}': 'access': a user read answers table '{TABLE_USERS}': write it beside the tables its relations reach, or leave the access {{}}"));
        }
        return errors;
    };
    let open = |column: &str| users.column.iter().any(|known| known.name == column) && !rule.blocked_column.iter().any(|blocked| blocked == column);
    let verb = if is_allow_list { "cannot allow" } else { "must block" };
    errors.extend(never_open(route).into_iter().filter(|(column, _)| open(column)).map(|(column, why)| format!("'{key}': 'access': table '{TABLE_USERS}' {verb} '{column}' ({why})")));
    errors
}

fn blocked<'a>(access: &'a Access, route: &str, table: &str) -> &'a [String] {
    access.get(route).and_then(|entry| entry.get(table)).map_or(&[][..], |rule| &rule.blocked_column)
}

// a `users` row's answer: the file's columns minus blocked ones
fn users_row(access: &Access, schema: &Schema, route: &str) -> Answered {
    schema.table.get(TABLE_USERS).map_or_else(|| Answered::new(Vec::new()), |users| users.answered(blocked(access, route, TABLE_USERS)))
}

// `users` columns an update route or signup takes, with datatype, table order (startup refuses system/own-route columns); none
// where `users` is not written (signup)
fn users_update_column(access: &Access, schema: &Schema, route: &str) -> Vec<(String, String)> {
    let columns = schema.table.get(TABLE_USERS).map_or(&[][..], |table| &table.column);
    let Some(blocked) = access.get(route).and_then(|entry| entry.get(TABLE_USERS)).map(|rule| &rule.blocked_column) else { return Vec::new() };
    columns
        .iter()
        .filter(|column| !blocked.contains(&column.name))
        .map(|column| (column.name.clone(), column.datatype.clone()))
        .collect()
}

// same as body fields, none required: checked against `*` and shown in API list
fn users_update_taken(access: &Access, schema: &Schema, route: &str) -> Vec<Taken> {
    users_update_column(access, schema, route).into_iter().map(|(name, datatype)| Taken { name, datatype, is_required: false, place: Place::Body }).collect()
}

// built once at startup
pub struct Users {
    // owner's and admin's view
    pub my_row: Answered,
    pub admin_row: Answered,
    pub my_update_column: Vec<String>,
    // taken beside declared fields: the allowed columns, known only after files load
    pub my_update: Vec<Taken>,
    pub admin_update: Vec<Taken>,
    pub signup: Vec<Taken>,
}

impl Users {
    pub fn new(access: &Access, schema: &Schema) -> Users {
        Users {
            my_row: users_row(access, schema, MY_PROFILE),
            admin_row: users_row(access, schema, ADMIN_USER_READ),
            my_update_column: users_update_column(access, schema, MY_PROFILE_UPDATE).into_iter().map(|(name, _)| name).collect(),
            my_update: users_update_taken(access, schema, MY_PROFILE_UPDATE),
            admin_update: users_update_taken(access, schema, ADMIN_USER_UPDATE),
            signup: users_update_taken(access, schema, SIGNUP),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::function::access::tests::{refused, schema};
    use crate::constant::USERS_ACTIVE_ONLY;
    use crate::function::access::*;

    // `users` shown to others by allowed columns only: as shipped none to anonymous; logged-in gets the shipped columns, deactivated users too.
    #[test]
    fn users_are_shown_to_others_by_the_columns_allowed() {
        let (schema, access) = (schema(), parse(&crate::core::repo_access(), &schema()).expect("Electron's access is accepted"));
        assert!(read_tables(&access, &schema, PUBLIC_USER_READ).is_empty());
        let tables = read_tables(&access, &schema, PRIVATE_USER_READ);
        assert_eq!(tables[TABLE_USERS].column.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["id", "created_at", "deactivated_at", "username", "role", "permissions", "last_active_at", "name"]);
        // `deactivated_at` shipped: deactivated users answered too; a list without it hides them
        assert_eq!(tables[TABLE_USERS].only, None);
        let mut whole: serde_json::Value = serde_json::from_str(&crate::core::repo_access()).unwrap();
        whole[PRIVATE_USER_READ] = serde_json::json!({"users": {"allowed_column": ["id", "username", "name"]}});
        let hidden = parse(&whole.to_string(), &schema).unwrap();
        assert_eq!(read_tables(&hidden, &schema, PRIVATE_USER_READ)[TABLE_USERS].only, Some(USERS_ACTIVE_ONLY));

        let with = |rule: &str| crate::core::repo_access().replace(r#"{"users":{"allowed_column":["id","created_at","username","name","role","permissions","last_active_at","deactivated_at"]}}"#, rule);
        assert_eq!(refused(&with(r#"{"users": {"blocked_column": ["password", "session"]}}"#)), ["'GET /private/user-read': 'access': table 'users' is shown to others here, so it names allowed_column, the only columns answered, and no blocked_column: write {\"users\": {\"allowed_column\": [\"id\", \"name\"]}}"]);
        assert_eq!(refused(&with(r#"{"users": {"allowed_column": ["id", "password", "nothing", "id"]}}"#)), ["'GET /private/user-read': 'access': table 'users' has no column 'nothing'", "'GET /private/user-read': 'access': table 'users' allows 'id' twice"]);
        assert_eq!(refused(&with(r#"{"users": {"allowed_column": ["id", "password"]}}"#)), ["'GET /private/user-read': 'access': table 'users' cannot allow 'password' (it is never read)"]);
        // /my relation to `users`: block list refused with hint
        let related = |rule: &str| crate::core::repo_access().replace(r#""GET /my/object-read/{table}":{}"#, &format!(r#""GET /my/object-read/{{table}}": {{"users": {rule}}}"#));
        assert!(parse(&related(r#"{"allowed_column": ["id", "name"]}"#), &schema).is_ok());
        assert_eq!(refused(&related(r#"{"blocked_column": ["password", "session"]}"#)), ["'GET /my/object-read/{table}': 'access': table 'users' is shown to others here, so it names allowed_column, the only columns answered, and no blocked_column: write {\"users\": {\"allowed_column\": [\"id\", \"name\"]}}"]);
        // own row and admin reads take either list: an allow list keeps a later column closed; password and session never open
        let admin_read = |rule: &str| crate::core::repo_access().replace(r#""GET /admin/user-read":{"users":{"blocked_column":["password","session"]}}"#, &format!(r#""GET /admin/user-read": {{"users": {rule}}}"#));
        let listed = parse(&admin_read(r#"{"allowed_column": ["id", "name"]}"#), &schema).expect("an allow list is accepted");
        assert_eq!(read_tables(&listed, &schema, ADMIN_USER_READ)[TABLE_USERS].column.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["id", "name"]);
        assert_eq!(refused(&admin_read(r#"{"allowed_column": ["id", "password", "session"]}"#)), ["'GET /admin/user-read': 'access': table 'users' cannot allow 'password' (it is never read)", "'GET /admin/user-read': 'access': table 'users' cannot allow 'session' (it is never read)"]);
        assert_eq!(refused(&admin_read(r#"{"blocked_column": ["password"]}"#)), ["'GET /admin/user-read': 'access': table 'users' must block 'session' (it is never read)"]);
        // the admin's object read brings users so by a relation: writing the same list there says nothing
        let both = admin_read(r#"{"allowed_column": ["id", "name"]}"#).replace(r#""GET /admin/object-read/{table}":{}"#, r#""GET /admin/object-read/{table}": {"users": {"allowed_column": ["id", "name"]}}"#);
        assert_eq!(refused(&both), ["'GET /admin/object-read/{table}': 'access': table 'users' is written as 'GET /admin/user-read' lists it, which says nothing (the admin's reads bring users by a relation so unless written): leave it out ('electron format' does it), or null to close it"]);
        assert_eq!(read_tables(&listed, &schema, ADMIN_OBJECT_READ)[TABLE_USERS].column.len(), 2);
        assert_eq!(refused(&admin_read("{}")), ["'GET /admin/user-read': 'access': table 'users' names one of allowed_column (the only columns answered) and blocked_column (every column but these, 'password' and 'session' among them): write {\"users\": {\"allowed_column\": [\"id\", \"name\"]}}"]);
    }

    // Shipped: owner changes name/email/mobile, admin also parent; password never read.
    #[test]
    fn electrons_access_gives_the_users_routes_their_columns() {
        let (schema, access) = (schema(), parse(&crate::core::repo_access(), &schema()).expect("Electron's access is accepted"));
        let names = |route: &str| users_update_column(&access, &schema, route).into_iter().map(|(name, _)| name).collect::<Vec<_>>();
        assert_eq!(names(MY_PROFILE_UPDATE), ["name", "email", "mobile"]);
        assert_eq!(names(ADMIN_USER_UPDATE), ["name", "email", "mobile", "parent_id"]);
        // the file's columns by name: never `password` or `session`, never a column left in the database (`to_jsonb(u)` would answer it)
        let row = users_row(&access, &schema, MY_PROFILE).selected("u");
        assert!(row.starts_with("u.\"id\", u.\"created_at\"") && row.contains("u.\"username\"") && !row.contains("u.\"password\"") && !row.contains("session"), "{row}");
        let tables = read_tables(&access, &schema, ADMIN_USER_READ);
        assert!(tables.len() == 1 && tables[TABLE_USERS].column.len() == schema.table[TABLE_USERS].column.len() - 2 && !tables[TABLE_USERS].column.iter().any(|(name, _)| name == "password" || name == "session"));
    }

    // New `users` column taken by neither update until listed; own-route and system columns can never be listed.
    #[test]
    fn a_users_row_is_changed_only_by_the_columns_allowed() {
        let text = crate::core::repo_schema().replace(r#"{"name":"parent_id","#, r#"{"name": "company_id", "datatype": "bigint"}, {"name":"parent_id","#);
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
        // signup: no profile column unless written, then the same columns as the profile update may take
        assert!(names(&shipped, SIGNUP).is_empty());
        assert_eq!(names(&parse(&with(SIGNUP, r#"{"users": {"allowed_column": ["name", "company_id"]}}"#), &schema).unwrap(), SIGNUP), ["name", "company_id"]);
        assert_eq!(refused(SIGNUP, r#"{"users": {"allowed_column": ["name", "role", "created_at"]}, "test": {}}"#), [
            "'POST /signup': 'access': the route takes only table 'users', not 'test'",
            "'POST /signup': 'access': table 'users' cannot allow 'role' (it has its own route)",
            "'POST /signup': 'access': table 'users' cannot allow 'created_at' (Electron fills it itself)",
        ]);
    }

    #[test]
    fn a_project_blocks_more_columns_and_tables_are_closed_unless_written() {
        let text = crate::core::repo_access().replace(r#""GET /admin/user-read":{"users":{"blocked_column":["password","session"]}}"#, r#""GET /admin/user-read": {"users": {"blocked_column": ["password", "session", "mobile"]}, "message": {}}"#).replace(r#""PUT /my/profile-update":{"users":{"allowed_column":["name","email","mobile"]}}"#, r#""PUT /my/profile-update": {"users": {"allowed_column": ["mobile", "name"]}}"#);
        let (schema, access) = (schema(), parse(&text, &schema()).expect("the changed file is accepted"));
        assert_eq!(users_update_column(&access, &schema, MY_PROFILE_UPDATE).into_iter().map(|(name, _)| name).collect::<Vec<_>>(), ["name", "mobile"]);
        let tables = read_tables(&access, &schema, ADMIN_USER_READ);
        assert!(tables.contains_key("message") && !tables.contains_key("test"));
        assert!(!tables[TABLE_USERS].column.iter().any(|(name, _)| name == "mobile"));
        let row = users_row(&access, &schema, ADMIN_USER_READ).selected("u");
        assert!(!row.contains("mobile") && !row.contains("session") && row.contains("u.\"email\""), "{row}");
    }

    // Every refusal that says what to write is accepted when written so, on every route `users` may be under (copies too)
    #[test]
    fn what_a_users_refusal_says_to_write_is_accepted() {
        let schema = schema();
        copy_add("GET /staff/user-read", ADMIN_USER_READ).unwrap();
        copy_add("GET /staff/object-read/{table}", ADMIN_OBJECT_READ).unwrap();
        let mut keys: Vec<&str> = ROUTE.iter().filter(|route| !is_users_unreached(route.key)).map(|route| route.key).collect();
        keys.extend(["GET /staff/user-read", "GET /staff/object-read/{table}"]);
        for key in keys {
            let with = |users: serde_json::Value| {
                let mut whole: serde_json::Value = serde_json::from_str(&crate::core::repo_access()).unwrap();
                whole[key] = serde_json::json!({TABLE_USERS: users});
                parse(&whole.to_string(), &schema)
            };
            // `{}` and both lists: refused, saying what to write
            for wrong in [serde_json::json!({}), serde_json::json!({"allowed_column": ["id"], "blocked_column": ["password", "session"]})] {
                let errors = with(wrong.clone()).err().unwrap_or_else(|| panic!("{key}: {wrong} is refused"));
                let said = errors[0].split_once(": write ").unwrap_or_else(|| panic!("{key}: {errors:?} says what to write")).1;
                let suggested: serde_json::Value = serde_json::from_str(said).unwrap_or_else(|_| panic!("{key}: '{said}' is JSON"));
                assert!(with(suggested[TABLE_USERS].clone()).is_ok(), "{key}: {said}");
            }
            // a block list leaving password or session open, where one is taken: blocking what it names is accepted
            if !is_users_allowed(key, TABLE_USERS) {
                let errors = with(serde_json::json!({"blocked_column": ["name"]})).err().unwrap_or_else(|| panic!("{key}: a block list leaving password open is refused"));
                let named: Vec<String> = errors.iter().filter(|error| error.starts_with(&format!("'{key}'"))).filter_map(|error| Some(error.split_once("must block '")?.1.split_once('\'')?.0.to_string())).collect();
                assert_eq!(named, ["password", "session"], "{key}: {errors:?}");
                assert!(with(serde_json::json!({"blocked_column": ([&["name".to_string()][..], &named].concat())})).is_ok(), "{key}");
            }
        }
    }
}
