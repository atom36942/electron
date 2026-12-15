use super::*;

const PLAIN: &str = "{}";

fn with(key: &str, value: &str) -> String {
    let mut file: Value = serde_json::from_str(PLAIN).unwrap();
    file[key] = serde_json::from_str(value).unwrap();
    file.to_string()
}

// the username's length is one fact: schema.json's check, and the constants `electron test` checks its users by
#[test]
fn a_usernames_length_is_the_schemas() {
    let users: Value = serde_json::from_str(SCHEMA).unwrap();
    assert_eq!(users["table"]["users"]["check"]["users_username_length"], json!(format!("length(username) between {} and {}", crate::constant::USERNAME_LENGTH_MIN, crate::constant::USERNAME_LENGTH_MAX)));
}

#[test]
fn a_project_inherits_electrons_tables_and_adds_its_own() {
    // nothing written: Electron's tables, a valid schema
    let whole: Value = serde_json::from_str(&schema(PLAIN).unwrap()).unwrap();
    assert_eq!(whole["table"].as_object().unwrap().keys().collect::<Vec<_>>(), ["users", "log_api", "job_run", "log_change", "message", "test"]);
    // Electron's other top keys are written empty: they are the project's alone
    let electron = own(SCHEMA);
    assert_eq!(electron.keys().collect::<Vec<_>>(), SCHEMA_KEY);
    assert!(SCHEMA_KEY.iter().filter(|key| **key != "table").all(|key| is_nothing(&electron[*key])));
    assert!(crate::postgres::schema::read(&schema(PLAIN).unwrap()).is_ok());
    // own table added, Electron's columns by bare name; a `users` column comes after Electron's
    let tables = r#"{"task": {"column": ["id", "created_at", {"name": "title", "datatype": "text"}], "check": {"task_title_length": "char_length(title) <= 100"}}, "users": {"column": [{"name": "city", "datatype": "text"}], "index": [{"method": "btree", "on": "city"}]}}"#;
    let read = crate::postgres::schema::read(&schema(&with("table", tables)).unwrap()).unwrap();
    let task = &read.table["task"];
    assert_eq!((task.primary_key.as_slice(), task.column[0].identity, task.column[1].default.as_deref(), task.column[1].is_not_null), (&["id".to_string()][..], Some(crate::postgres::schema::Identity::Always), Some("now()"), true));
    assert_eq!((task.check[0].name.as_str(), task.check[0].sql.as_str()), ("task_title_length", "char_length(title) <= 100"));
    let users = &read.table["users"];
    assert_eq!(users.column.last().unwrap().name, "city");
    assert!(users.column.iter().any(|column| column.name == "password") && users.index.iter().any(|index| index.on == "city, id"));
}

#[test]
fn what_is_electrons_cannot_be_written_again() {
    let refused = |text: &str| schema(text).unwrap_err().join("; ");
    assert_eq!(refused(&with("table", r#"{"users": {"primary_key": ["id"]}}"#)), "table 'users' is Electron's own: 'primary_key' is not added to (only column, unique, index, check are)");
    assert!(refused(&with("table", r#"{"users": {"column": [{"name": "password"}]}}"#)).contains(r#"table 'users': column "password" is Electron's own"#));
    assert!(refused(&with("table", r#"{"users": {"column": ["created_at"]}}"#)).contains(r#"table 'users': column "created_at" is Electron's own"#));
    assert_eq!(refused(r#"{"control": {"x": 1}}"#), "unknown key 'control'");
    // a bare name is one of Electron's; one written whole as its shape, a primary key a bare "id" already is, a check list: each named
    let id = r#"{"name": "id", "datatype": "bigint", "is_not_null": true, "identity": "always"}"#;
    assert_eq!(schema(&with("table", &format!(r#"{{"task": {{"column": ["id", "title", {id}], "primary_key": ["id"], "check": [{{"name": "x", "sql": "true"}}]}}}}"#))).unwrap_err(), [
        "table 'task' column \"title\": a bare name is one of Electron's columns (id, created_at, created_by_id, updated_at, updated_by_id, deactivated_at, deactivated_by_id); write another whole, {\"name\": \"title\", \"datatype\": ...}",
        "table 'task' column 'id' is written whole as Electron's shape: write it as \"id\"",
        "table 'task' primary_key [\"id\"] says nothing: a bare \"id\" is the primary key; leave it out ('electron format' does it)",
        "table 'task' check must be an object of names and their SQL: {\"task_title_length\": \"char_length(title) <= 100\"}",
    ]);
    // another key beside a bare "id"; an Electron column written whole otherwise is that shape
    let read = crate::postgres::schema::read(&schema(&with("table", r#"{"task": {"column": ["id", {"name": "code", "datatype": "text", "is_not_null": true}, {"name": "created_by_id", "datatype": "bigint"}], "primary_key": ["code"]}}"#)).unwrap()).unwrap();
    assert_eq!((read.table["task"].primary_key.as_slice(), read.table["task"].column[2].is_not_null), (&["code".to_string()][..], false));
    // a key that says nothing is left out, never written: every one named by its path; a top key written empty means none
    assert_eq!(schema(r#"{"extension": [], "table": {"task": {"column": [{"name": "id", "datatype": "bigint", "default": null, "is_not_null": false}], "unique": []}}, "sql": null}"#).unwrap_err(), [
        "'sql' is null: write it empty ({}) for none",
        "'table.task.column.id.default' says nothing (null, false, [] or {}): leave it out, a missing key means nothing ('electron format' does it)",
        "'table.task.column.id.is_not_null' says nothing (null, false, [] or {}): leave it out, a missing key means nothing ('electron format' does it)",
        "'table.task.unique' says nothing (null, false, [] or {}): leave it out, a missing key means nothing ('electron format' does it)",
    ]);
    assert_eq!(schema(r#"{"extension": [], "table": {}, "sql": {}, "message": {}}"#).unwrap(), schema(PLAIN).unwrap());
    assert_eq!(schema(r#"{"extension": {}, "table": []}"#).unwrap_err(), ["'extension' must be a list of extension names", "'table' must be an object of tables"]);
    // extension the project's alone, each once
    let whole: Value = serde_json::from_str(&schema(&with("extension", r#"["pg_trgm"]"#)).unwrap()).unwrap();
    assert_eq!(whole["extension"], serde_json::json!(["pg_trgm"]));
    assert_eq!(crate::postgres::schema::read(&schema(&with("extension", r#"["pg_trgm", "btree_gist", "pg_trgm"]"#)).unwrap()).unwrap_err(), ["'extension' lists 'pg_trgm' twice"]);
    assert_eq!(refused(&with("extension", r#""pg_trgm""#)), "'extension' must be a list of extension names");
    assert!(refused("[]").contains("not a valid schema: expected an object"));
}

#[test]
fn the_words_for_codes_are_electrons_and_the_projects_together() {
    let schema = crate::postgres::schema::read(&schema(PLAIN).unwrap()).unwrap();
    let label = |text: &str| label(serde_json::from_str(text).unwrap(), &schema);
    assert_eq!(label("{}").unwrap()["users"], serde_json::json!({"role": {"1": "Admin"}}));
    assert_eq!(label(r#"{"users": {"role": {"2": "General"}}}"#).unwrap()["users"], serde_json::json!({"role": {"1": "Admin", "2": "General"}}));
    assert_eq!(label("[]").unwrap_err(), ["'label' must be an object of tables ({} for none)"]);
    let refused = |text: &str| label(text).unwrap_err().join("; ");
    assert!(refused(r#"{"users": {"role": {"1": "Boss"}}}"#).contains(r#"'label.users.role': code 1 is Electron's own ("Admin")"#));
    assert!(refused(r#"{"users": {"city": {"1": "a"}, "username": {"1": "a"}, "role": {"x": "a", "3": ""}}}"#).contains("'label.users.city': the table has no such column; 'label.users.username': a column with labels holds whole numbers (smallint, integer, bigint), not text; 'label.users.role': 'x' must be a whole number with its word as text; 'label.users.role': '3' must be a whole number"));
    assert_eq!(refused(r#"{"users": {}, "job_run": {"status": {}}}"#), "'label.users' says nothing ({}): leave it out; 'label.job_run.status' says nothing ({}): leave it out");
}

#[test]
fn a_route_of_electrons_is_changed_by_the_keys_written() {
    let whole: Value = serde_json::from_str(&api(r#"{"GET /health": {"is_off": true}, "GET /mine": {"id": 1000}}"#).unwrap()).unwrap();
    // changed key changes, the rest stays
    assert_eq!((whole["GET /health"]["is_off"].clone(), whole["GET /health"]["id"].clone(), whole["GET /"].get("is_off")), (Value::Bool(true), Value::from(2), None));
    assert_eq!(whole["GET /mine"]["id"], Value::from(1000));
    assert_eq!(whole.as_object().unwrap().len(), own(API).len() + 1);
    // a key at Electron's own value says nothing and is refused; another id is refused
    assert_eq!(api(r#"{"GET /health": {"id": 2}}"#).unwrap_err(), ["'GET /health': 'id' is written at Electron's own value: leave it out, a key left out keeps it ('electron format' does it)"]);
    assert_eq!(api(r#"{"GET /health": {"id": 3}, "GET /": 1}"#).unwrap_err(), ["'GET /health': id 2 is Electron's own and cannot be changed", "'GET /': expected an object of the keys it changes"]);
}

#[test]
fn an_access_written_takes_the_place_of_electrons_whole() {
    let whole: Value = serde_json::from_str(&api(r#"{"GET /private/user-read": {"access": {}}, "GET /my/object-read/{table}": {"access": {"task": {}}}}"#).unwrap()).unwrap();
    assert_eq!(whole["GET /private/user-read"]["access"], serde_json::json!({}));
    assert!(whole["GET /my/object-read/{table}"]["access"].get("task").is_some() && whole["GET /my/object-read/{table}"]["access"].get("test").is_none());
    assert_eq!(whole["GET /private/user-read"]["id"], own(API)["GET /private/user-read"]["id"]);
    assert_eq!(whole["GET /my/profile"]["access"], own(API)["GET /my/profile"]["access"]);
}

// What says nothing is left out, and a second run changes nothing; an admin route's unlisted tables are never closed.
#[test]
fn what_says_nothing_in_an_api_file_is_left_out() {
    let schema = crate::postgres::schema::read(&schema(r#"{"table": {"task": {"column": ["id", "created_by_id", {"name": "title", "datatype": "text"}]}, "note": {"column": ["id", {"name": "body", "datatype": "text"}]}}}"#).unwrap()).unwrap();
    let rewritten = |text: &str| Value::Object(api_rewritten(written(text, "file").unwrap(), Some(&schema)));
    let said = r#"{"PUT /admin/object-update/{table}": {"access": {"task": {"blocked_column": []}}}, "GET /my/object-read/{table}": {"access": {"task": {"blocked_column": [], "owner_column": ["created_by_id"]}}}, "GET /task": {"id": 1000, "user_check_mode": "token", "body_mb": 2, "sql": "task", "is_one_row": false, "input": {"title": {"datatype": "text", "is_required": false, "in": "query"}}}}"#;
    let present = serde_json::json!({"GET /my/object-read/{table}": {"access": {"task": {}}}, "GET /task": {"id": 1000, "sql": "task", "is_one_row": false, "input": {"title": {"datatype": "text"}}}});
    assert_eq!(rewritten(said), present);
    assert_eq!(rewritten(&present.to_string()), present);
    let limited = serde_json::json!({"PUT /admin/object-update/{table}": {"access": {"task": {"blocked_column": ["title"]}}}});
    assert_eq!(rewritten(&limited.to_string()), limited);
    // a where with no condition says nothing
    let unfiltered = serde_json::json!({"GET /my/object-read/{table}": {"access": {"task": {"where": []}}}, "PUT /admin/object-update/{table}": {"access": {"task": {"where": []}, "note": {"where": [["body", "is null"]]}}}});
    assert_eq!(rewritten(&unfiltered.to_string()), serde_json::json!({"GET /my/object-read/{table}": {"access": {"task": {}}}, "PUT /admin/object-update/{table}": {"access": {"note": {"where": [["body", "is null"]]}}}}));
    // import-update follows update: a table written as update writes it, null included, dropped; `{}` kept where update limits it
    let update = serde_json::json!({"task": {"blocked_column": ["title"]}, "note": null});
    let copied = serde_json::json!({"PUT /admin/object-update/{table}": {"access": update}, "PUT /admin/object-import-update/{table}": {"access": update}});
    let followed = serde_json::json!({"PUT /admin/object-update/{table}": {"access": update}});
    assert_eq!(rewritten(&copied.to_string()), followed);
    let opened = serde_json::json!({"PUT /admin/object-update/{table}": {"access": update}, "PUT /admin/object-import-update/{table}": {"access": {"task": {}, "note": {}}}});
    assert_eq!(rewritten(&opened.to_string()), opened);
    // "mode": "memory" says nothing: left out, and an Electron route's cache then at its value with it
    let memory = serde_json::json!({"GET /public/object-group/{table}": {"cache": {"ttl_sec": 10, "is_per_user": false, "mode": "memory"}}, "GET /task": {"id": 1000, "sql": "task", "cache": {"ttl_sec": 5, "is_per_user": true, "mode": "memory"}, "rate_limit": {"limit": 5, "window_sec": 60, "mode": "redis"}}});
    let kept = serde_json::json!({"GET /task": {"id": 1000, "sql": "task", "cache": {"ttl_sec": 5, "is_per_user": true}, "rate_limit": {"limit": 5, "window_sec": 60, "mode": "redis"}}});
    assert_eq!(rewritten(&memory.to_string()), kept);
    assert_eq!(rewritten(&kept.to_string()), kept);
    // `users` under the admin's object read listed as the admin's user read lists it (either list) says nothing; another list is kept
    let listed = serde_json::json!({"allowed_column": ["id", "name"]});
    let users = |object_read: &Value| serde_json::json!({"GET /admin/user-read": {"access": {"users": listed}}, "GET /admin/object-read/{table}": {"access": {"users": object_read}}});
    assert_eq!(rewritten(&users(&listed).to_string()), serde_json::json!({"GET /admin/user-read": {"access": {"users": listed}}}));
    let other = serde_json::json!({"allowed_column": ["id"]});
    assert_eq!(rewritten(&users(&other).to_string()), users(&other));
}

// A check is its SQL as text; its refusal's words are the top "message" map's.
#[test]
fn a_check_is_its_sql_as_text() {
    let task = |check: &str| with("table", &format!(r#"{{"task": {{"column": ["id"], "check": {{"task_id_positive": {check}}}}}}}"#));
    assert_eq!(crate::postgres::schema::read(&schema(&task(r#""id > 0""#)).unwrap()).unwrap().table["task"].check[0].sql, "id > 0");
    assert_eq!(schema(&task(r#"{"sql": "id > 0", "message": "an id is positive"}"#)).unwrap_err(), [r#"table 'task' check 'task_id_positive' must be its SQL as text (its refusal's words are schema.json's "message" map, by this name), got {"sql":"id > 0","message":"an id is positive"}"#]);
}

// Repeated key refused in each file at any depth; otherwise read as serde_json reads.
#[test]
fn a_key_written_twice_is_refused() {
    let task = r#"{"column": [], "primary_key": []}"#;
    assert_eq!(schema(&format!(r#"{{"table": {{"task": {task}, "task": {task}}}}}"#)).unwrap_err(), ["not a valid schema: key 'task' is written twice at line 1 column 60"]);
    assert_eq!(schema(r#"{"table": {"users": {"column": [], "column": []}}}"#).unwrap_err(), ["not a valid schema: key 'column' is written twice at line 1 column 43"]);
    assert_eq!(api("{\n  \"GET /health\": {\"is_off\": false},\n  \"GET /health\": {\"is_off\": true}\n}").unwrap_err(), ["not a valid api file: key 'GET /health' is written twice at line 3 column 15"]);
    assert_eq!(api(r#"{"GET /health": {"is_off": false, "is_off": true}}"#).unwrap_err(), ["not a valid api file: key 'is_off' is written twice at line 1 column 42"]);
    assert_eq!(api(r#"{"GET /my/profile": {"access": {"users": {}, "users": {}}}}"#).unwrap_err(), ["not a valid api file: key 'users' is written twice at line 1 column 52"]);
    // same key in two objects is fine; every value kind round-trips
    let text = r#"{"a": {"id": 1}, "b": {"id": -2}, "c": [1.5, "x", true, null, {"id": 18446744073709551615}]}"#;
    assert_eq!(Value::Object(written(text, "file").unwrap()), serde_json::from_str::<Value>(text).unwrap());
    for own in [SCHEMA, API, LABEL] {
        assert!(written(own, "file").is_ok());
    }
}

// Closed loop: each entry has exactly one of `sql`/`code`; every registered function and packed statement belongs to exactly one entry; every `sql/` file is packed under its name.
#[test]
fn every_function_and_statement_of_electrons_is_the_work_of_one_entry() {
    let entries = own(API);
    let named = |key: &str| entries.values().filter_map(|entry| entry[key].as_str().map(str::to_string)).collect::<Vec<_>>();
    for (key, entry) in &entries {
        assert!(entry["sql"].is_string() != entry["code"].is_string(), "{key}: one of sql and code");
        assert_eq!(entry["is_one_row"].is_boolean(), entry["sql"].is_string(), "{key}: is_one_row goes with sql");
    }
    let once = |mut names: Vec<String>| {
        names.sort();
        names
    };
    assert_eq!(once(named("code")), once(crate::router::electron_names()));
    assert_eq!(once(named("sql")), once(statement_names().into_iter().map(str::to_string).collect()));
    let mut files: Vec<String> = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/sql")).unwrap().map(|file| file.unwrap().file_name().into_string().unwrap()).collect();
    files.sort();
    assert_eq!(files, once(statement_names().into_iter().chain(JOB_STATEMENT.iter().map(|(name, _)| *name)).map(|name| format!("{name}.sql")).collect()));
    for (name, text) in JOB_STATEMENT {
        assert!(job_statement(name) == Some(text) && crate::job::ELECTRON_SQL.contains(&name), "{name}");
    }
    for (name, text) in STATEMENT {
        assert!(statement(name) == Some(text) && text.len() <= crate::constant::ROUTE_SQL_BYTES_MAX, "{name}");
    }
    assert!(job_statement("nothing").is_none() && statement("nothing").is_none());
}

// `src/` is Rust only, no exception: anything else packed lives at the root
#[test]
fn src_holds_only_rust() {
    let mut folders = vec![std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/src"))];
    let mut other = Vec::new();
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_none_or(|extension| extension != "rs") {
                other.push(path.display().to_string());
            }
        }
    }
    assert!(other.is_empty(), "src/ holds files that are not Rust: {other:?}");
}

// AGENTS.md's cap on a file: past it, a file is split along a real seam
const FILE_LINES_MAX: usize = 600;

// every Rust file of Electron and of `example/` is at most FILE_LINES_MAX lines, its tests counted
#[test]
fn no_file_is_over_the_line_cap() {
    let mut folders = vec![std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/src")), std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/example/src"))];
    let mut over = Vec::new();
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                let lines = std::fs::read_to_string(&path).unwrap().lines().count();
                if lines > FILE_LINES_MAX {
                    over.push(format!("{} ({lines})", path.display()));
                }
            }
        }
    }
    assert!(over.is_empty(), "files over {FILE_LINES_MAX} lines, each to split along a real seam (AGENTS.md): {over:?}");
}

// the guide's examples must load: a wrong key would be copied into every project
#[test]
fn the_guide_examples_are_a_project_electron_takes() {
    let guide = crate::guide::text(Some(crate::constant::COMMAND_GUIDE_ALL)).unwrap();
    let blocks: Vec<&str> = guide.split("```json\n").skip(1).map(|block| block.split("```").next().unwrap()).collect();
    let [settings, tables, own_sql, transitions, computed, outbox, reach, copies, changed, in_sql, several, hand_in, in_code, upload, messages, tests] = blocks[..] else { panic!("the guide has {} json examples, not 16", blocks.len()) };
    let env = "config_postgres_url=postgres://localhost/x\nconfig_token_secret_key=0123456789abcdef0123456789abcdef\nconfig_root_user_password=password-1\n";
    // the code guide's program: a key of limit, a group of its own, a job with values, one without
    #[derive(serde::Deserialize, serde::Serialize)]
    struct Partner {
        url: String,
        region: String,
    }
    #[derive(serde::Deserialize, serde::Serialize)]
    struct PartnerSync {
        timeout_sec: u32,
    }
    let setting = [("limit.upload_row_max".to_string(), crate::project::reader::<u32>()), ("partner".to_string(), crate::project::reader::<Partner>())];
    let job = [("partner_sync".to_string(), crate::project::reader::<PartnerSync>()), ("cleanup".to_string(), crate::project::reader::<()>())];
    let own = crate::load::Own { setting: &setting, secret: &[], job: &job };
    assert_eq!(crate::load::settings_checked(env, settings, &own).map(|config| config.root_page).ok().flatten().as_deref(), Some("monitor"), "the guide's settings.json is refused: {:?}", crate::load::settings_checked(env, settings, &own).err());
    let schema = crate::postgres::schema::read(&schema(tables).unwrap()).unwrap();
    assert_eq!(schema.table["task"].unique[0].only.as_deref(), Some("deactivated_at IS NULL"));
    let with_sql = crate::postgres::schema::read(&self::schema(own_sql).unwrap()).unwrap();
    assert!(with_sql.sql["booking_no_overlap"].contains("IF NOT EXISTS") && with_sql.extension == ["btree_gist"]);
    // the trigger recipes: each a schema.json of its own (`tests/api.rs` runs them together)
    for (recipe, table, entry) in [(transitions, "ticket", "ticket_status_move"), (computed, "order_line", "order_line_total"), (outbox, "outbox", "ticket_outbox")] {
        let read = crate::postgres::schema::read(&self::schema(recipe).unwrap()).unwrap();
        assert!(read.table.contains_key(table) && read.sql[entry].starts_with("CREATE OR REPLACE FUNCTION") && read.sql[entry].contains("CREATE OR REPLACE TRIGGER"), "{entry}");
    }
    let words = written(settings, "settings file").unwrap().remove("label").unwrap();
    assert_eq!(label(words, &schema).unwrap()["task"]["status"]["2"], "Done");
    // each routes file passes the full api.json check: Electron routes' reach, changed Electron routes, an SQL route with a path value, a registered code route
    let keys = crate::router::electron_names();
    let Ok((_, _, reach)) = crate::load::api_read(reach, &keys, &[]) else { panic!("the guide's access is refused") };
    let reached = crate::function::access::parse(&Value::Object(reach).to_string(), &schema).unwrap();
    assert_eq!(crate::function::access::Users::new(&reached, &schema).my_update_column, ["name", "email", "mobile", "city"]);
    let Ok((api, _, _)) = crate::load::api_read(changed, &keys, &[]) else { panic!("the guide's changed routes are refused") };
    assert_eq!(api["POST /signup"].rate_limit.map(|rate_limit| rate_limit.limit), Some(3));
    let Ok((api, route, _)) = crate::load::api_read(in_sql, &keys, &[]) else { panic!("the guide's routes in SQL are refused") };
    assert_eq!((api["GET /task/summary"].id, api["PUT /task/{id}/close"].sql.as_deref(), route.iter().filter(|written| !written.route.is_core).count()), (1000, Some("task_close"), 2));
    let Ok((api, _, _)) = crate::load::api_read(several, &keys, &[]) else { panic!("the guide's checkout route is refused") };
    assert!(api["POST /order/place"].sql.as_deref() == Some("order_place") && api["POST /order/place"].is_one_row);
    let Ok((api, route, _)) = crate::load::api_read(in_code, &keys, &["report_import".to_string()]) else { panic!("the guide's route in code is refused") };
    let file = route.iter().find(|written| written.route.key == "POST /report/import").is_some_and(|written| written.route.input.body == crate::router::input::Body::File);
    assert!(api["POST /report/import"].code.as_deref() == Some("report_import") && file);
    let Ok((api, _, _)) = crate::load::api_read(upload, &keys, &["upload_start".to_string(), "upload_link".to_string()]) else { panic!("the guide's upload routes are refused") };
    assert_eq!((api["POST /upload"].code.as_deref(), api["GET /upload/{id}"].code.as_deref()), (Some("upload_start"), Some("upload_link")));
    let Ok((api, _, _)) = crate::load::api_read(messages, &keys, &[]) else { panic!("the guide's messages are refused") };
    let message: Vec<_> = api.iter().filter(|(key, _)| key.contains(" /my/message-")).collect();
    assert!(message.len() == 5 && message.iter().all(|(_, entry)| !entry.is_off) && api["POST /my/message-send"].check_sql.as_deref() == Some("message_check") && api["GET /my/message-thread"].check_sql.as_deref() == Some("message_thread_check"));
    let Ok((api, _, _)) = crate::load::api_read(in_sql, &keys, &[]) else { panic!("the guide's routes in SQL are refused") };
    assert_eq!(crate::test::parse_count(tests, &api), Ok((2, 2)));
    // the recipes, on the tables they describe: copies for staff, a hand-in whose check decides the owner path's first step
    let recipe = |text: &str, tables: serde_json::Value| {
        let schema = crate::postgres::schema::read(&self::schema(&serde_json::json!({"table": tables}).to_string()).unwrap()).unwrap();
        let Ok((_, route, reach)) = crate::load::api_read(text, &keys, &[]) else { panic!("the guide's recipe is refused: {text}") };
        let checked: Vec<&str> = route.iter().filter(|written| written.entry.check_sql.is_some()).map(|written| written.route.key.as_str()).collect();
        (crate::function::access::read(&Value::Object(reach.clone()).to_string(), &schema, &checked), crate::function::access::read(&Value::Object(reach).to_string(), &schema, &[]))
    };
    let column = |name: &str, datatype: &str| serde_json::json!({"name": name, "datatype": datatype});
    let (copied, _) = recipe(copies, serde_json::json!({"product": {"column": ["id", column("name", "text"), column("stock", "integer")]}, "ticket": {"column": ["id", "created_by_id", column("status", "smallint"), column("assigned_to_id", "bigint")]}}));
    let copied = copied.expect("the copies' access is accepted");
    assert!(copied["GET /stock/object-read/{table}"].keys().eq(["product"]) && copied["PUT /support/object-update/{table}"].keys().eq(["ticket"]));
    let index = |column: &str| serde_json::json!([{"method": "btree", "on": column}]);
    let (checked, unchecked) = recipe(hand_in, serde_json::json!({
        "course": {"column": ["id", column("teacher_id", "bigint")]},
        "enrolment": {"column": ["id", column("course_id", "bigint"), column("student_id", "bigint")]},
        "assignment": {"column": ["id", column("course_id", "bigint")], "index": index("course_id"), "parent": [{"column": "course_id", "table": "course"}]},
        "submission": {"column": ["id", "created_by_id", column("assignment_id", "bigint"), column("answer", "text")], "index": index("assignment_id"), "parent": [{"column": "assignment_id", "table": "assignment"}]}
    }));
    assert!(checked.is_ok() && unchecked.err().is_some_and(|errors| errors[0].contains("the first step of owner path 'assignment_id.course_id.teacher_id', unchecked")));
}
