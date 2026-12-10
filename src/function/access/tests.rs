use super::*;
use crate::function::read::Table;
use crate::postgres::schema::text;

pub(super) fn schema() -> Schema {
    crate::postgres::schema::read(&crate::core::repo_schema()).expect("the repo's schema.json is accepted")
}

pub(super) fn refused(text: &str) -> Vec<String> {
    parse(text, &schema()).err().expect("the access is refused")
}

pub(super) fn owners(table: &Table) -> Vec<&str> {
    table.owner.iter().map(|owner| owner.name.as_str()).collect()
}

// Non-`users` tables: exactly one of allowed/blocked on every route; both or neither refused. No-column routes (delete, switch) name blocked_column [].
#[test]
fn a_table_names_either_the_columns_allowed_or_those_blocked() {
    let column = |name: &str, datatype: &str| text::column(name, datatype, name == "id");
    let columns = [column("id", "bigint"), column("user_id", "bigint"), column("label", "text"), column("price", "numeric"), column("deactivated_at", "timestamptz")];
    let schema_of = |columns: &[String]| crate::postgres::schema::read(&format!(r#"{{"table": {{"city": {}}}}}"#, text::table(columns, r#""id""#, false, false))).expect("the schema is accepted");
    let schema = schema_of(&columns);
    let written = |entries: &[(&str, &str)]| entries.iter().fold(EMPTY.to_string(), |text, (route, entry)| text.replace(&format!(r#""{route}": {{}}"#), &format!(r#""{route}": {entry}"#)));
    let allowed = r#"{"city": {"allowed_column": ["id", "label"]}}"#;
    let owned = r#"{"city": {"allowed_column": ["id", "label"], "owner_column": ["user_id"]}}"#;
    // a write never lists the key Electron fills: an update takes it to name the row
    let (allowed_write, owned_write) = (r#"{"city": {"allowed_column": ["label"]}}"#, r#"{"city": {"allowed_column": ["label"], "owner_column": ["user_id"]}}"#);
    let every = [(PUBLIC_OBJECT_READ, allowed), (PRIVATE_OBJECT_GROUP, allowed), (MY_OBJECT_EXPORT, owned), (MY_OBJECT_CREATE, allowed_write), (MY_OBJECT_UPDATE, owned_write), (ADMIN_OBJECT_IMPORT_CREATE, allowed_write), (ADMIN_OBJECT_IMPORT_UPDATE, allowed_write)];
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
    let access = parse(&written(&[(PUBLIC_OBJECT_READ, allowed), (PRIVATE_OBJECT_READ, r#"{"city": {"blocked_column": ["price"]}}"#), (MY_OBJECT_CREATE, allowed_write)]), &later).expect("the lists are accepted");
    assert_eq!(read(&access, &later, PUBLIC_OBJECT_READ), ["id", "label"]);
    assert_eq!(read(&access, &later, PRIVATE_OBJECT_READ), ["id", "user_id", "label", "deactivated_at", "secret"]);
    assert_eq!(taken(&access, &later, MY_OBJECT_CREATE), ["label"]);
    let refused = |route: &str, entry: &str| parse(&written(&[(route, entry)]), &schema).err().expect("the access is refused");
    let one_of = |route: &str| vec![format!("'{route}': 'access': table 'city' names exactly one of allowed_column (the only columns answered or taken) and blocked_column (every column but these)")];
    assert_eq!(refused(PRIVATE_OBJECT_READ, r#"{"city": {"allowed_column": ["id"], "blocked_column": ["price"]}}"#), one_of(PRIVATE_OBJECT_READ));
    assert_eq!(refused(PRIVATE_OBJECT_READ, r#"{"city": {"blocked_column": []}}"#), ["'GET /private/object-read/{table}': 'access': table 'city': \"blocked_column\": [] says nothing (a table written {} has every column): leave it out ('electron format' does it)"]);
    assert_eq!(refused(ADMIN_OBJECT_CREATE, r#"{"city": {}}"#), ["'POST /admin/object-create/{table}': 'access': table 'city': {} says nothing (an /admin object route reaches every table of the project's own with every column): leave it out ('electron format' does it), or null to close it"]);
    // an /admin object route reaches every table unless written (a limit) or null (closed)
    let admin = parse(&written(&[(ADMIN_OBJECT_READ, r#"{"city": {"blocked_column": ["price"]}}"#), (ADMIN_OBJECT_EXPORT, r#"{"city": null}"#)]), &schema).unwrap();
    assert_eq!(read(&admin, &schema, ADMIN_OBJECT_READ), ["id", "user_id", "label", "deactivated_at"]);
    assert_eq!(read(&admin, &schema, ADMIN_OBJECT_GROUP), ["id", "user_id", "label", "price", "deactivated_at"]);
    assert!(read_tables(&admin, &schema, ADMIN_OBJECT_EXPORT).is_empty());
    assert_eq!(refused(PRIVATE_OBJECT_READ, r#"{"city": null}"#), ["'GET /private/object-read/{table}': 'access': table 'city' is null: only an /admin object route, or a group or export route closing a table of its tier's read, closes a table so (the others reach only the tables written)"]);
    assert_eq!(refused(ADMIN_OBJECT_EXPORT, r#"{"city": {"allowed_column": ["label", "nothing", "label"]}}"#), ["'GET /admin/object-export/{table}': 'access': table 'city' has no column 'nothing'", "'GET /admin/object-export/{table}': 'access': table 'city' allows 'label' twice"]);
    for route in [ADMIN_OBJECT_DELETE, ADMIN_OBJECT_DEACTIVATE] {
        assert_eq!(refused(route, r#"{"city": {"allowed_column": []}}"#), [format!("'{route}': 'access': table 'city': a delete, deactivate or activate takes no column: leave allowed_column out")]);
    }
    // a read or export hiding the key could answer no page (before: accepted, then every call answered 400); a group may
    for (route, entry) in [(PUBLIC_OBJECT_READ, r#"{"city": {"allowed_column": ["label"]}}"#), (ADMIN_OBJECT_EXPORT, r#"{"city": {"blocked_column": ["id"]}}"#)] {
        assert_eq!(refused(route, entry), [format!("'{route}': 'access': table 'city' hides its key column 'id', which every page of a read ends on: let the route read it")]);
    }
    assert!(parse(&written(&[(PRIVATE_OBJECT_GROUP, r#"{"city": {"allowed_column": ["label"]}}"#)]), &schema).is_ok());
}

// `where` on a table: under reads and the writes that reach rows by key, checked against every column; it follows a read.
#[test]
fn a_where_holds_on_the_routes_that_reach_rows() {
    let schema = schema();
    let with = |entries: serde_json::Value| {
        let mut whole: serde_json::Value = serde_json::from_str(&crate::core::repo_access()).unwrap();
        for (key, rule) in entries.as_object().unwrap() {
            whole[key] = rule.clone();
        }
        parse(&whole.to_string(), &schema)
    };
    let fixed = serde_json::json!({"test": {"blocked_column": ["title"], "where": [["title", "is not null"]]}});
    let access = with(serde_json::json!({PUBLIC_OBJECT_READ: fixed, MY_OBJECT_DELETE: {"test": {"where": [["title", "=", "x"]]}}, ADMIN_OBJECT_UPDATE: {"test": {"where": [["created_at", "<", "now"]]}}})).unwrap();
    // a blocked column filters; group and export take the read's where with its rule
    for route in [PUBLIC_OBJECT_READ, PUBLIC_OBJECT_GROUP, PUBLIC_OBJECT_EXPORT] {
        assert!(read_tables(&access, &schema, route)["test"].fixed.is_some(), "{route}");
    }
    assert!(access[MY_OBJECT_DELETE]["test"].fixed.is_some() && access[ADMIN_OBJECT_IMPORT_UPDATE]["test"].fixed.is_some());
    let refused = |entries: serde_json::Value| with(entries).err().expect("the access is refused");
    assert_eq!(refused(serde_json::json!({MY_OBJECT_CREATE: {"test": {"where": [["title", "=", "x"]]}}})), ["'POST /my/object-create/{table}': 'access': table 'test': where is only under a read, group, export, update, deactivate, activate or delete route (the rows it reaches)"]);
    assert_eq!(refused(serde_json::json!({PUBLIC_OBJECT_READ: {"test": {"where": []}}})), ["'GET /public/object-read/{table}': 'access': table 'test': \"where\": [] says nothing (every row is reached): leave it out ('electron format' does it)"]);
    assert_eq!(refused(serde_json::json!({PUBLIC_OBJECT_READ: {"test": {"where": [["nothing", "=", 1]]}}})), ["'GET /public/object-read/{table}': 'access': table 'test': where: column 'nothing' cannot be read"]);
    assert_eq!(refused(serde_json::json!({PUBLIC_OBJECT_READ: {"test": {"where": {"title": "x"}}}})), ["'GET /public/object-read/{table}': 'access': table 'test': where: a list of one or more conditions, as a read's filter: [[\"status\", \"=\", 1]]"]);
    // an /admin table with only a where says something
    assert!(with(serde_json::json!({ADMIN_OBJECT_READ: {"test": {"where": [["title", "is not null"]]}}})).is_ok());
}

// /my activate and import-create: the activate needs `deactivated_by_id`, the rows the caller deactivated
#[test]
fn a_my_activate_reaches_only_what_the_caller_deactivated() {
    let column = |name: &str, datatype: &str| text::column(name, datatype, name == "id");
    let task = text::table(&[column("id", "bigint"), column("created_by_id", "bigint"), column("deactivated_at", "timestamptz"), column("deactivated_by_id", "bigint")], r#""id""#, false, false);
    let plain = text::table(&[column("id", "bigint"), column("created_by_id", "bigint"), column("deactivated_at", "timestamptz")], r#""id""#, false, false);
    let schema = crate::postgres::schema::read(&format!(r#"{{"table": {{"task": {task}, "plain": {plain}}}}}"#)).expect("the schema is accepted");
    let with = |route: &str, entry: &str| EMPTY.replace(&format!(r#""{route}": {{}}"#), &format!(r#""{route}": {entry}"#));
    assert!(parse(&with(MY_OBJECT_ACTIVATE, r#"{"task": {}}"#), &schema).is_ok());
    assert_eq!(parse(&with(MY_OBJECT_ACTIVATE, r#"{"plain": {}}"#), &schema).err().unwrap(), ["'PUT /my/object-activate/{table}': 'access': table 'plain' needs a column 'deactivated_by_id' of type bigint: a /my activate reaches only the rows the caller deactivated"]);
    assert!(parse(&with(MY_OBJECT_DEACTIVATE, r#"{"plain": {}}"#), &schema).is_ok());
    assert_eq!(parse(&with(MY_OBJECT_IMPORT_CREATE, r#"{"task": {"allowed_column": ["deactivated_at"]}}"#), &schema).err().unwrap(), ["'POST /my/object-import-create/{table}': 'access': table 'task' allows column 'deactivated_at', which has its own routes (object-deactivate, object-activate): leave it out"]);
}

#[test]
fn every_problem_of_the_file_is_named() {
    assert!(refused("[]")[0].starts_with("not valid access rules"));
    assert_eq!(refused(r#"{"GET /my/profile": {"users": {"blocked": []}}}"#), ["'GET /my/profile': 'access': unknown field `blocked`, expected one of `blocked_column`, `allowed_column`, `owner_column`, `buffer_rows`, `where`, `parent_owner`"]);
    let entry = |read: &str| format!(r#"{{"GET /my/profile": {read}, "PUT /my/profile-update": {{"users": {{"allowed_column": ["name", "role", "email"]}}}}, "GET /admin/user-read": {{"users": {{"blocked_column": ["password", "session"]}}}}, "GET /public/user-read": {{"users": {{"allowed_column": ["id"]}}}}, "GET /private/user-read": {{"users": {{"allowed_column": ["id"]}}}}, "GET /public/object-read/{{table}}": {{}}, "GET /private/object-read/{{table}}": {{"users": {{"allowed_column": ["id", "password"]}}}}, "GET /my/object-read/{{table}}": {{"users": {{"allowed_column": ["id", "password"]}}}}, "GET /admin/object-read/{{table}}": {{}}, "POST /public/object-create/{{table}}": {{"users": {{"blocked_column": ["password", "session"]}}, "log_api": {{}}}}, "POST /my/object-create/{{table}}": {{}}, "POST /admin/object-create/{{table}}": {{}}, "PUT /my/object-update/{{table}}": {{}}, "PUT /admin/object-update/{{table}}": {{}}, "PUT /my/object-deactivate/{{table}}": {{}}, "PUT /admin/object-deactivate/{{table}}": {{}}, "PUT /admin/object-activate/{{table}}": {{}}, "DELETE /my/object-delete/{{table}}": {{}}, "DELETE /admin/object-delete/{{table}}": {{}}, "GET /public/object-export/{{table}}": {{}}, "GET /private/object-export/{{table}}": {{}}, "GET /my/object-export/{{table}}": {{}}, "GET /admin/object-export/{{table}}": {{"users": {{"blocked_column": ["password", "session"]}}}}, "GET /public/object-group/{{table}}": {{}}, "GET /private/object-group/{{table}}": {{}}, "GET /my/object-group/{{table}}": {{}}, "GET /admin/object-group/{{table}}": {{}}, "POST /admin/object-import-create/{{table}}": {{}}, "PUT /admin/object-import-update/{{table}}": {{}}, "POST /admin/object-import-delete/{{table}}": {{}}}}"#);
    assert_eq!(
        refused(&entry(r#"{"users": {"blocked_column": ["nothing", "name", "name"]}, "test": {}, "none": {}}"#)),
        [
            "'POST /public/object-create/{table}': 'access': table 'log_api' is_system in 'schema.json': no object route writes it (the project's own routes and jobs do)",
            "'POST /public/object-create/{table}': 'access': table 'users' is never written through an object route",
            "'GET /private/object-read/{table}': 'access': table 'users' cannot allow 'password' (it is never read)",
            "'GET /my/profile': 'access': table 'none' is not in 'schema.json'",
            "'GET /my/profile': 'access': the route takes only table 'users', not 'test'",
            "'GET /my/profile': 'access': table 'users' has no column 'nothing'",
            "'GET /my/profile': 'access': table 'users' blocks 'name' twice",
            "'GET /my/profile': 'access': table 'users' must block 'password' (it is never read)",
            "'GET /my/profile': 'access': table 'users' must block 'session' (it is never read)",
            "'PUT /my/profile-update': 'access': table 'users' cannot allow 'role' (it has its own route)",
            "'GET /my/object-read/{table}': 'access': table 'users' cannot allow 'password' (it is never read)",
            "'GET /admin/object-export/{table}': 'access': table 'users' is not read through this route (it has its own routes)",
        ]
    );
    assert_eq!(refused(&crate::core::repo_access().replace(r#""GET /my/profile":{"users":{"blocked_column":["password","session"]}}"#, r#""GET /my/profile": {}"#)), ["'GET /my/profile': 'access': table 'users' has no entry"]);
}

// owner_column required under /my object routes only, bigint; update needs one key column and update allowed.
#[test]
fn the_owner_columns_are_named_under_my_and_only_there() {
    let column = |name: &str, datatype: &str| text::column(name, datatype, ["id", "a", "b"].contains(&name));
    let kept = text::table(&[column("id", "bigint"), column("user_id", "bigint")], r#""id""#, false, true);
    let city = text::table(&[column("id", "bigint"), column("user_id", "bigint"), column("label", "text")], r#""id""#, false, false);
    let frozen = text::table(&[column("id", "bigint"), column("user_id", "bigint")], r#""id""#, true, false);
    let pair = text::table(&[column("a", "bigint"), column("b", "bigint")], r#""a", "b""#, false, false);
    let schema = crate::postgres::schema::read(&format!(r#"{{"table": {{"city": {city}, "frozen": {frozen}, "kept": {kept}, "pair": {pair}}}}}"#)).expect("the schema is accepted");
    let with = |route: &str, entry: &str| EMPTY.replace(&format!(r#""{route}": {{}}"#), &format!(r#""{route}": {entry}"#));
    let refused = |route: &str, entry: &str| parse(&with(route, entry), &schema).err().expect("the access is refused");
    assert!(parse(&with(MY_OBJECT_READ, r#"{"city": {"owner_column": ["user_id"]}}"#), &schema).is_ok());
    // a table with created_by_id is the caller's by it unless written; writing exactly that is refused
    let owned = crate::postgres::schema::read(&format!(r#"{{"table": {{"city": {}}}}}"#, text::table(&[column("id", "bigint"), column("created_by_id", "bigint")], r#""id""#, false, false))).unwrap();
    let refused_owned = |entry: &str| parse(&with(MY_OBJECT_READ, entry), &owned).err().expect("the access is refused");
    assert_eq!(read_tables(&parse(&with(MY_OBJECT_READ, r#"{"city": {}}"#), &owned).unwrap(), &owned, MY_OBJECT_READ)["city"].owner.iter().map(|owner| owner.name.as_str()).collect::<Vec<_>>(), ["created_by_id"]);
    assert_eq!(refused_owned(r#"{"city": {"owner_column": ["created_by_id"]}}"#), ["'GET /my/object-read/{table}': 'access': table 'city': \"owner_column\": [\"created_by_id\"] says nothing (a /my route's rows are the caller's by created_by_id unless written): leave it out ('electron format' does it)"]);
    assert_eq!(refused(MY_OBJECT_READ, r#"{"city": {}}"#), ["'GET /my/object-read/{table}': 'access': table 'city' has no created_by_id, so it needs owner_column, the columns that make a row the caller's"]);
    assert_eq!(refused(MY_OBJECT_READ, r#"{"city": {"owner_column": []}}"#), ["'GET /my/object-read/{table}': 'access': table 'city': owner_column names at least one column"]);
    assert_eq!(refused(MY_OBJECT_UPDATE, r#"{"city": {"owner_column": ["label", "nothing", "user_id", "user_id"]}}"#), [
        "'PUT /my/object-update/{table}': 'access': table 'city': owner column 'label' is not a bigint column of the table",
        "'PUT /my/object-update/{table}': 'access': table 'city': owner column 'nothing' is not a bigint column of the table",
        "'PUT /my/object-update/{table}': 'access': table 'city' names owner column 'user_id' twice",
    ]);
    for route in [ADMIN_OBJECT_READ, PUBLIC_OBJECT_CREATE, MY_OBJECT_CREATE, ADMIN_OBJECT_UPDATE] {
        assert_eq!(refused(route, r#"{"city": {"owner_column": ["user_id"]}}"#), [format!("'{route}': 'access': table 'city': owner_column is only for a table under a /my object route")]);
    }
    assert_eq!(refused(ADMIN_OBJECT_DELETE, r#"{"kept": {}, "pair": {}, "city": {"blocked_column": ["label"]}}"#), [
        "'DELETE /admin/object-delete/{table}': 'access': table 'city': a delete takes no column: leave blocked_column out",
        "'DELETE /admin/object-delete/{table}': 'access': table 'kept' is delete disabled in 'schema.json'",
        "'DELETE /admin/object-delete/{table}': 'access': table 'pair' needs a primary key of one column, which names the row",
    ]);
    assert_eq!(refused(MY_OBJECT_DELETE, r#"{"city": {}}"#), ["'DELETE /my/object-delete/{table}': 'access': table 'city' has no created_by_id, so it needs owner_column, the columns that make a row the caller's"]);
    assert_eq!(refused(ADMIN_OBJECT_UPDATE, r#"{"frozen": {}, "pair": {}}"#), ["'PUT /admin/object-update/{table}': 'access': table 'frozen' is update disabled in 'schema.json'", "'PUT /admin/object-update/{table}': 'access': table 'pair' needs a primary key of one column, which names the row"]);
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
    let schema = crate::postgres::schema::read(&format!(r#"{{"table": {{"task": {task}, "plain": {plain}, "dated": {dated}, "frozen": {frozen}, "pair": {pair}}}}}"#)).expect("the schema is accepted");
    let with = |route: &str, entry: &str| EMPTY.replace(&format!(r#""{route}": {{}}"#), &format!(r#""{route}": {entry}"#));
    let refused = |route: &str, entry: &str| parse(&with(route, entry), &schema).err().expect("the access is refused");
    for route in [ADMIN_OBJECT_DEACTIVATE, ADMIN_OBJECT_ACTIVATE] {
        // reached by default; null closes it
        assert_eq!(parse(&with(route, "{}"), &schema).unwrap()[route].keys().collect::<Vec<_>>(), ["task"], "{route}");
        assert!(parse(&with(route, r#"{"task": null}"#), &schema).unwrap()[route].is_empty(), "{route}");
        assert_eq!(refused(route, r#"{"plain": {}, "dated": {}, "frozen": {}, "pair": {}, "task": {"blocked_column": ["user_id"], "owner_column": ["user_id"]}}"#), [
            format!("'{route}': 'access': table 'dated' needs a column 'deactivated_at' of type timestamptz, which says a row is switched off"),
            format!("'{route}': 'access': table 'dated': column 'deactivated_by_id' must be of type bigint, the user who switched the row off"),
            format!("'{route}': 'access': table 'frozen' is update disabled in 'schema.json'"),
            format!("'{route}': 'access': table 'pair' needs a primary key of one column, which names the row"),
            format!("'{route}': 'access': table 'plain' needs a column 'deactivated_at' of type timestamptz, which says a row is switched off"),
            format!("'{route}': 'access': table 'task': a deactivate or activate takes no column: leave blocked_column out"),
            format!("'{route}': 'access': table 'task': owner_column is only for a table under a /my object route"),
        ]);
    }
    assert!(parse(&with(MY_OBJECT_DEACTIVATE, r#"{"task": {"owner_column": ["user_id"]}}"#), &schema).is_ok());
    assert_eq!(refused(MY_OBJECT_DEACTIVATE, r#"{"task": {"buffer_rows": 5}}"#), ["'PUT /my/object-deactivate/{table}': 'access': table 'task': buffer_rows is only for a table under an object create route", "'PUT /my/object-deactivate/{table}': 'access': table 'task' has no created_by_id, so it needs owner_column, the columns that make a row the caller's"]);
    // `users`/log never written here; repo api.json ships `test` under admin's
    let (schema, access) = (self::schema(), parse(&crate::core::repo_access(), &self::schema()).expect("Electron's access is accepted"));
    for route in [ADMIN_OBJECT_DEACTIVATE, ADMIN_OBJECT_ACTIVATE] {
        assert_eq!(access[route].keys().collect::<Vec<_>>(), ["test"], "{route}");
        let text = crate::core::repo_access().replace(&format!(r#""{route}":{{}}"#), &format!(r#""{route}":{{"users":{{"blocked_column":["password","session"]}},"log_api":{{}},"message":{{}}}}"#));
        let errors = parse(&text, &schema).err().expect("the access is refused");
        assert!(errors.contains(&format!("'{route}': 'access': table 'users' is never written through an object route")) && errors.contains(&format!("'{route}': 'access': table 'log_api' is_system in 'schema.json': no object route writes it (the project's own routes and jobs do)")) && errors.contains(&format!("'{route}': 'access': table 'message' needs a column 'deactivated_at' of type timestamptz, which says a row is switched off")), "{errors:?}");
    }
}

// An owner through parents; a sent parent the caller owns.
#[test]
fn whose_row_it_is_reaches_through_parents_and_shapes_what_each_owner_may_do() {
    let schema = crate::function::owner::school();
    let with = |entries: &[(&str, &str)]| entries.iter().fold(EMPTY.to_string(), |text, (route, entry)| text.replace(&format!(r#""{route}": {{}}"#), &format!(r#""{route}": {entry}"#)));
    let refused = |entries: &[(&str, &str)]| parse(&with(entries), &schema).err().expect("the access is refused");
    // a teacher reaches the submissions of their courses; group and export follow with the path
    let access = parse(&with(&[(MY_OBJECT_READ, r#"{"submission": {"owner_column": ["created_by_id", "assignment_id.course_id.teacher_id"]}}"#)]), &schema).unwrap();
    for route in [MY_OBJECT_READ, MY_OBJECT_GROUP, MY_OBJECT_EXPORT] {
        assert_eq!(owners(&read_tables(&access, &schema, route)["submission"]), ["created_by_id", "assignment_id.course_id.teacher_id"], "{route}");
    }
    assert_eq!(refused(&[(MY_OBJECT_DELETE, r#"{"submission": {"owner_column": ["assignment_id.created_by_id.teacher_id", "assignment_id.title"]}}"#)]), [
        "'DELETE /my/object-delete/{table}': 'access': table 'submission': owner column 'assignment_id.created_by_id.teacher_id' 'created_by_id' is not a parent column of table 'assignment' (a step before the last is one, as schema.json's parent writes it)",
        "'DELETE /my/object-delete/{table}': 'access': table 'submission': owner column 'assignment_id.title' 'title' is not a bigint column of table 'assignment'",
    ]);
    // a sent course names one the caller teaches
    assert!(parse(&with(&[(MY_OBJECT_CREATE, r#"{"assignment": {"parent_owner": {"course_id": "teacher_id"}}}"#), (MY_OBJECT_IMPORT_CREATE, r#"{"submission": {"parent_owner": {"assignment_id": "course_id.teacher_id"}}}"#)]), &schema).is_ok());
    assert_eq!(refused(&[(MY_OBJECT_CREATE, r#"{"assignment": {"parent_owner": {"created_by_id": "teacher_id", "course_id": "title"}, "buffer_rows": 5}}"#)]), [
        "'POST /my/object-create/{table}': 'access': table 'assignment': parent_owner is checked with the caller, whom a buffered row's later write has not: leave buffer_rows out",
        "'POST /my/object-create/{table}': 'access': table 'assignment': parent_owner 'course_id' 'title' on table 'course' is not a bigint column of the table",
        "'POST /my/object-create/{table}': 'access': table 'assignment': parent_owner 'created_by_id' is not a parent column of table 'assignment'",
    ]);
    assert_eq!(refused(&[(MY_OBJECT_UPDATE, r#"{"assignment": {"parent_owner": {"course_id": "teacher_id"}, "blocked_column": ["course_id"]}}"#)]), ["'PUT /my/object-update/{table}': 'access': table 'assignment': parent_owner 'course_id' is blocked here, so it is never sent"]);
    assert_eq!(refused(&[(PUBLIC_OBJECT_CREATE, r#"{"assignment": {"parent_owner": {"course_id": "teacher_id"}}}"#)]), ["'POST /public/object-create/{table}': 'access': table 'assignment': parent_owner is only under a /my create, update or import-create (a sent parent the caller must own)"]);
    assert_eq!(refused(&[(MY_OBJECT_CREATE, r#"{"assignment": {"parent_owner": {}}}"#)]), ["'POST /my/object-create/{table}': 'access': table 'assignment': \"parent_owner\": {} says nothing (no sent parent is checked): leave it out"]);
    assert_eq!(refused(&[(PRIVATE_OBJECT_READ, r#"{"reservation": {"owner_column": ["created_by_id"]}}"#)]), ["'GET /private/object-read/{table}': 'access': table 'reservation': owner_column is only for a table under a /my object route"]);
    // a /my write taking the first step of an owner path checks it (parent_owner) or blocks it: else a student points a
    // submission at another teacher's assignment and plants it in that teacher's rows
    let read_entry = (MY_OBJECT_READ, r#"{"submission": {"owner_column": ["created_by_id", "assignment_id.course_id.teacher_id"]}}"#);
    let unchecked = |key: &str| format!("'{key}': 'access': table 'submission' takes column 'assignment_id', the first step of owner path 'assignment_id.course_id.teacher_id', unchecked: a caller could point a row at another's parent; write \"parent_owner\": {{\"assignment_id\": \"course_id.teacher_id\"}}, a check_sql on the route that checks :assignment_id, or block it here");
    // a check_sql on the route sees the sent row (`:assignment_id`): the project's statement decides
    assert!(read(&with(&[read_entry, (MY_OBJECT_CREATE, r#"{"submission": {}}"#)]), &schema, &[MY_OBJECT_CREATE]).is_ok());
    assert_eq!(refused(&[read_entry, (MY_OBJECT_CREATE, r#"{"submission": {}}"#), (MY_OBJECT_UPDATE, r#"{"submission": {"owner_column": ["assignment_id.course_id.teacher_id"]}}"#)]), [unchecked(MY_OBJECT_CREATE), unchecked(MY_OBJECT_UPDATE)]);
    assert!(parse(&with(&[read_entry, (MY_OBJECT_CREATE, r#"{"submission": {"parent_owner": {"assignment_id": "course_id.teacher_id"}}}"#), (MY_OBJECT_UPDATE, r#"{"submission": {"blocked_column": ["assignment_id"]}}"#)]), &schema).is_ok());
    // parent_owner checks the rest of the path itself, not another one
    let created = (MY_OBJECT_CREATE, r#"{"submission": {"parent_owner": {"assignment_id": "course_id.teacher_id"}}}"#);
    assert_eq!(refused(&[read_entry, (MY_OBJECT_CREATE, r#"{"submission": {"parent_owner": {"assignment_id": "created_by_id"}}}"#)]), ["'POST /my/object-create/{table}': 'access': table 'submission': parent_owner 'assignment_id' is 'created_by_id', and the first step of owner path 'assignment_id.course_id.teacher_id' goes on as 'course_id.teacher_id': write \"parent_owner\": {\"assignment_id\": \"course_id.teacher_id\"}"]);
    // each later step is held where it is a column: an assignment moved to another's course takes its submissions along
    let moved = |rule: &str| with(&[read_entry, created, (MY_OBJECT_UPDATE, rule)]);
    assert_eq!(parse(&moved(r#"{"assignment": {}}"#), &schema).err().unwrap(), ["'PUT /my/object-update/{table}': 'access': table 'assignment' takes column 'course_id', step 2 of owner path 'assignment_id.course_id.teacher_id' of table 'submission', unchecked: a caller could point a row at another's parent; write \"parent_owner\": {\"course_id\": \"teacher_id\"}, a check_sql on the route that checks :course_id, or block it here"]);
    assert_eq!(parse(&moved(r#"{"assignment": {"parent_owner": {"course_id": "created_by_id"}}}"#), &schema).err().unwrap(), ["'PUT /my/object-update/{table}': 'access': table 'assignment': parent_owner 'course_id' is 'created_by_id', and step 2 of owner path 'assignment_id.course_id.teacher_id' of table 'submission' goes on as 'teacher_id': write \"parent_owner\": {\"course_id\": \"teacher_id\"}"]);
    assert!(parse(&moved(r#"{"assignment": {"parent_owner": {"course_id": "teacher_id"}}}"#), &schema).is_ok());
    assert!(parse(&moved(r#"{"assignment": {"blocked_column": ["course_id"]}}"#), &schema).is_ok());
    assert!(read(&moved(r#"{"assignment": {}}"#), &schema, &[MY_OBJECT_UPDATE]).is_ok());
}

// An update taking a column its where filters on could move a row out of its reach: refused; the columns a caller never
// sends (Electron's, a switch's, the key) filter freely. A following import-update keeps the update's where, so the same.
#[test]
fn an_update_never_takes_a_column_its_where_filters_on() {
    let schema = schema();
    let with = |entries: serde_json::Value| {
        let mut whole: serde_json::Value = serde_json::from_str(&crate::core::repo_access()).unwrap();
        for (key, rule) in entries.as_object().unwrap() {
            whole[key] = rule.clone();
        }
        parse(&whole.to_string(), &schema)
    };
    let taken = |key: &str, kept: &str| format!("'{key}': 'access': table 'test' takes column 'status', which its where{kept} filters on: a caller could move a row out of the rows it may reach; block it here");
    assert_eq!(with(serde_json::json!({MY_OBJECT_UPDATE: {"test": {"where": [{"or": [["status", "=", 1], ["deactivated_at", "is null"]]}]}}})).err().unwrap(), [taken(MY_OBJECT_UPDATE, "")]);
    assert!(with(serde_json::json!({MY_OBJECT_UPDATE: {"test": {"blocked_column": ["status"], "where": [["status", "=", 1], ["created_at", ">", "2026-01-01"], ["id", ">", 0]]}}})).is_ok());
    assert_eq!(with(serde_json::json!({ADMIN_OBJECT_UPDATE: {"test": {"blocked_column": ["status"], "where": [["status", "=", 1]]}}, ADMIN_OBJECT_IMPORT_UPDATE: {"test": {}}})).err().unwrap(), [taken(ADMIN_OBJECT_IMPORT_UPDATE, &format!(" (with '{ADMIN_OBJECT_UPDATE}''s)"))]);
}

// A copy of one of Electron's routes reaches only the tables it writes: no default reach, nothing followed, never `{}`; its
// rules are the copied route's (owner on a /my copy, no write of a system table).
#[test]
fn a_copy_reaches_only_what_its_access_writes() {
    let schema = schema();
    copy_add("GET /clerk/object-read/{table}", ADMIN_OBJECT_READ).unwrap();
    copy_add("GET /clerk/object-export/{table}", ADMIN_OBJECT_EXPORT).unwrap();
    copy_add("PUT /clerk/object-update/{table}", MY_OBJECT_UPDATE).unwrap();
    let with = |entries: serde_json::Value| {
        let mut whole: serde_json::Value = serde_json::from_str(&crate::core::repo_access()).unwrap();
        for (key, rule) in entries.as_object().unwrap() {
            whole[key] = rule.clone();
        }
        parse(&whole.to_string(), &schema)
    };
    let access = with(serde_json::json!({"GET /clerk/object-read/{table}": {"test": {}}, "GET /clerk/object-export/{table}": {"test": {"allowed_column": ["id"]}}, "PUT /clerk/object-update/{table}": {"test": {}}})).unwrap();
    assert_eq!(read_tables(&access, &schema, "GET /clerk/object-read/{table}").keys().collect::<Vec<_>>(), ["test"]);
    assert_eq!(read_tables(&access, &schema, "GET /clerk/object-export/{table}")["test"].column.len(), 1);
    // a /my copy's rows are the caller's, as the route it copies
    assert_eq!(access["PUT /clerk/object-update/{table}"]["test"].owner_column.as_deref(), Some(&["created_by_id".to_string()][..]));
    assert_eq!(with(serde_json::json!({"GET /clerk/object-read/{table}": {}})).err().unwrap(), ["'GET /clerk/object-read/{table}': 'access': {} reaches no table: a copy of one of Electron's routes names the tables it reaches"]);
    assert_eq!(with(serde_json::json!({"GET /clerk/object-read/{table}": {"test": null}})).err().unwrap(), ["'GET /clerk/object-read/{table}': 'access': table 'test' is null: only an /admin object route, or a group or export route closing a table of its tier's read, closes a table so (the others reach only the tables written)"]);
    assert_eq!(with(serde_json::json!({"GET /clerk/object-read/{table}": {"test": {}}, "PUT /clerk/object-update/{table}": {"log_api": {}}})).err().unwrap()[0], "'PUT /clerk/object-update/{table}': 'access': table 'log_api' is_system in 'schema.json': no object route writes it (the project's own routes and jobs do)");
    // a copy of the admin's user read: staff list colleagues by an allow list, active ones by its where; users required, as there
    copy_add("GET /clerk/user-read", ADMIN_USER_READ).unwrap();
    let colleagues = with(serde_json::json!({"GET /clerk/user-read": {"users": {"allowed_column": ["id", "name"], "where": [["role", "=", 3], ["deactivated_at", "is null"]]}}})).unwrap();
    let listed = &read_tables(&colleagues, &schema, "GET /clerk/user-read")[TABLE_USERS];
    assert!(listed.column.iter().map(|(name, _)| name.as_str()).eq(["id", "name"]) && listed.fixed.is_some());
    assert_eq!(with(serde_json::json!({"GET /clerk/user-read": {"message": {}}})).err().unwrap(), ["'GET /clerk/user-read': 'access': table 'users' has no entry"]);
    // the copy reaches `users` by a relation only as written: an allow list there too
    let related = with(serde_json::json!({"GET /clerk/object-read/{table}": {"test": {}, "users": {"allowed_column": ["id", "name"]}}})).unwrap();
    assert_eq!(read_tables(&related, &schema, "GET /clerk/object-read/{table}")[TABLE_USERS].column.len(), 2);
}

// A read pages by the whole primary key: a table without one is never read or exported (refused where written, left out
// of the admin's default reach), though it is grouped; a composite key ends the order whole.
#[test]
fn a_table_is_read_only_where_it_has_a_primary_key() {
    let column = |name: &str| text::column(name, "bigint", true);
    let loose = text::table(&[column("a"), column("b")], "", false, false);
    let pair = text::table(&[column("a"), column("b")], r#""a", "b""#, false, false);
    let schema = crate::postgres::schema::read(&format!(r#"{{"table": {{"loose": {loose}, "pair": {pair}}}}}"#)).expect("the schema is accepted");
    let with = |route: &str, entry: &str| parse(&EMPTY.replace(&format!(r#""{route}": {{}}"#), &format!(r#""{route}": {entry}"#)), &schema);
    let access = with(ADMIN_OBJECT_GROUP, "{}").unwrap();
    assert_eq!(access[ADMIN_OBJECT_READ].keys().collect::<Vec<_>>(), ["pair"]);
    assert_eq!(access[ADMIN_OBJECT_EXPORT].keys().collect::<Vec<_>>(), ["pair"]);
    assert_eq!(access[ADMIN_OBJECT_GROUP].keys().collect::<Vec<_>>(), ["loose", "pair"]);
    assert_eq!(read_tables(&access, &schema, ADMIN_OBJECT_READ)["pair"].key, ["a", "b"]);
    for route in [PUBLIC_OBJECT_READ, ADMIN_OBJECT_READ, ADMIN_OBJECT_EXPORT] {
        assert_eq!(with(route, r#"{"loose": {"blocked_column": ["b"]}}"#).err().unwrap(), [format!("'{route}': 'access': table 'loose' has no primary key, which ends a read's order so no row is skipped or repeated between pages: give it one in 'schema.json'")]);
    }
}

// a write never allows a column Electron fills or one with its own routes; a user read written names `users`
#[test]
fn a_written_list_names_only_what_its_route_can_use() {
    let schema = crate::postgres::schema::read(&crate::core::repo_schema()).expect("the repo's schema.json is accepted");
    let with = |route: &str, entry: &str| parse(&crate::core::repo_access().replace(&format!(r#""{route}":{{}}"#), &format!(r#""{route}": {entry}"#)), &schema);
    assert_eq!(with(MY_OBJECT_UPDATE, r#"{"test": {"allowed_column": ["title"]}}"#).err(), None);
    assert_eq!(with(MY_OBJECT_UPDATE, r#"{"test": {"allowed_column": ["id", "title", "created_by_id", "deactivated_at"]}}"#).err().unwrap(), [
        "'PUT /my/object-update/{table}': 'access': table 'test' allows column 'id', which Electron fills itself (an update names its row by the key without it): leave it out",
        "'PUT /my/object-update/{table}': 'access': table 'test' allows column 'created_by_id', which Electron fills itself (an update names its row by the key without it): leave it out",
        "'PUT /my/object-update/{table}': 'access': table 'test' allows column 'deactivated_at', which has its own routes (object-deactivate, object-activate): leave it out",
    ]);
    // a read lists them freely
    assert!(with(MY_OBJECT_READ, r#"{"test": {"allowed_column": ["id", "created_by_id", "deactivated_at"]}}"#).is_ok());
    assert_eq!(with(PUBLIC_USER_READ, r#"{"test": {}}"#).err().unwrap(), ["'GET /public/user-read': 'access': a user read answers table 'users': write it beside the tables its relations reach, or leave the access {}"]);
}

pub(super) const EMPTY: &str = r#"{"GET /public/object-export/{table}": {}, "GET /private/object-export/{table}": {}, "POST /admin/object-import-create/{table}": {}, "PUT /admin/object-import-update/{table}": {}, "POST /admin/object-import-delete/{table}": {}, "GET /public/object-group/{table}": {}, "GET /private/object-group/{table}": {}, "GET /my/object-group/{table}": {}, "GET /admin/object-group/{table}": {}, "GET /my/object-export/{table}": {}, "GET /admin/object-export/{table}": {}, "DELETE /my/object-delete/{table}": {}, "DELETE /admin/object-delete/{table}": {}, "PUT /my/object-update/{table}": {}, "PUT /admin/object-update/{table}": {}, "PUT /my/object-deactivate/{table}": {}, "PUT /my/object-activate/{table}": {}, "PUT /admin/object-deactivate/{table}": {}, "PUT /admin/object-activate/{table}": {}, "POST /my/object-import-create/{table}": {}, "POST /public/object-create/{table}": {}, "POST /my/object-create/{table}": {}, "POST /admin/object-create/{table}": {}, "GET /public/object-read/{table}": {}, "GET /private/object-read/{table}": {}, "GET /my/object-read/{table}": {}, "GET /admin/object-read/{table}": {}, "GET /public/user-read": {}, "GET /private/user-read": {}, "GET /my/profile": {}, "PUT /my/profile-update": {}, "GET /admin/user-read": {}, "PUT /admin/user-update": {}}"#;
