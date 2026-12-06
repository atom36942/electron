// What every project has without writing it: Electron's own tables, routes and access rules,
// packed inside the program: the three files at the repo's root, the statements of `sql` (the
// work of Electron's routes in SQL) and its pages in `static`, the repo laid out as a project's
// folder is. A project's `schema.json` and `api.json` hold only what is its own, and are laid on
// these at start. Each function here answers the whole file as text, which the rest of Electron reads and checks as
// if the project had written all of it. So a new version brings its tables and routes with it,
// and nothing of Electron's can be taken out of a project's files: it is not in them.

use serde_json::{Map, Value};

use crate::constant::{META_BYTES_MAX, META_KEY_LABEL, ROUTE_KEY};

pub const SCHEMA: &str = include_str!("../schema.json");
pub const API: &str = include_str!("../api.json");
pub const META: &str = include_str!("../meta.json");
// Electron's own statements: each a file of the repo's `sql`, under the name one entry of `api.json`
// gives as its `sql`. They are no files of a project's folder `sql`: the two are apart.
pub const STATEMENT: [(&str, &str); 3] = [
    ("my_message_send", include_str!("../sql/my_message_send.sql")),
    ("my_message_mark_read", include_str!("../sql/my_message_mark_read.sql")),
    ("my_message_thread_delete", include_str!("../sql/my_message_thread_delete.sql")),
];

// The empty project: the three files of a project that holds nothing of its own. What a start in
// the root of Electron's repo runs as (`load::Folder::Electron`), and what the tests lay the other
// files on.
pub const EMPTY_SCHEMA: &str = r#"{"extension": [], "table": {}, "extend": {}, "sql": {}}"#;
pub const EMPTY_API: &str = "{}";
pub const EMPTY_META: &str = r#"{"label": {}}"#;

// Every file packed in the program, by its path in the repo's root, as it was when built: the three
// files, the statements of `sql` and the pages of `static`. How a start knows the root of the repo.
pub fn packed() -> Vec<(String, &'static str)> {
    use crate::constant::{API_FILE, META_FILE, ROUTE_FOLDER, SCHEMA_FILE, STATIC_FOLDER};
    let mut packed: Vec<(String, &'static str)> = [(SCHEMA_FILE, SCHEMA), (API_FILE, API), (META_FILE, META)].into_iter().map(|(name, text)| (name.to_string(), text)).collect();
    packed.extend(STATEMENT.iter().map(|(name, text)| (format!("{ROUTE_FOLDER}/{name}.sql"), *text)));
    for (name, text) in [(crate::router::openapi::PAGE_NAME, crate::router::openapi::PAGE), (crate::function::pgweb::PAGE_NAME, crate::function::pgweb::PAGE), (crate::function::monitor::PAGE_NAME, crate::function::monitor::PAGE)] {
        packed.push((format!("{STATIC_FOLDER}/{name}.html"), text));
    }
    packed
}

// the keys of a project's schema.json, and what it may add to a table of Electron's
const SCHEMA_KEY: [&str; 4] = ["extension", "table", "extend", "sql"];
const LABEL_DATATYPE: [&str; 3] = ["smallint", "integer", "bigint"];
const EXTEND_KEY: [&str; 4] = ["column", "unique", "index", "check"];
const ID_KEY: &str = "id";

// One of the three files packed inside: checked by the tests, so it is always an object.
fn own(text: &str) -> Map<String, Value> {
    match serde_json::from_str(text) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

// A file's JSON, read as `serde_json::Value` is but for one thing: a key written twice in one
// object, at any depth, is refused. serde_json keeps the last and says nothing, so a table, a
// route or a column list written twice would lose the first without a word.
struct Once(Value);

impl<'de> serde::Deserialize<'de> for Once {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Once, D::Error> {
        struct Reader;

        impl<'de> serde::de::Visitor<'de> for Reader {
            type Value = Value;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a JSON value")
            }

            fn visit_bool<E>(self, value: bool) -> Result<Value, E> {
                Ok(Value::Bool(value))
            }

            fn visit_i64<E>(self, value: i64) -> Result<Value, E> {
                Ok(Value::from(value))
            }

            fn visit_u64<E>(self, value: u64) -> Result<Value, E> {
                Ok(Value::from(value))
            }

            fn visit_f64<E>(self, value: f64) -> Result<Value, E> {
                Ok(Value::from(value))
            }

            fn visit_str<E>(self, value: &str) -> Result<Value, E> {
                Ok(Value::from(value))
            }

            fn visit_unit<E>(self) -> Result<Value, E> {
                Ok(Value::Null)
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut list: A) -> Result<Value, A::Error> {
                let mut items = Vec::new();
                while let Some(Once(item)) = list.next_element()? {
                    items.push(item);
                }
                Ok(Value::Array(items))
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut object: A) -> Result<Value, A::Error> {
                let mut map = Map::new();
                while let Some(key) = object.next_key::<String>()? {
                    if map.contains_key(&key) {
                        return Err(serde::de::Error::custom(format!("key '{key}' is written twice")));
                    }
                    let Once(value) = object.next_value()?;
                    map.insert(key, value);
                }
                Ok(Value::Object(map))
            }
        }

        deserializer.deserialize_any(Reader).map(Once)
    }
}

// One of a project's three files: an object, no key of it written twice.
pub fn written(text: &str, kind: &str) -> Result<Map<String, Value>, Vec<String>> {
    match serde_json::from_str::<Once>(text).map(|Once(value)| value) {
        Ok(Value::Object(map)) => Ok(map),
        Ok(_) => Err(vec![format!("not a valid {kind}: expected an object")]),
        Err(error) => Err(vec![format!("not a valid {kind}: {error}")]),
    }
}

// `schema.json`. A project writes its own tables under `table`, whole. What it adds to a table of
// Electron's (a column of `users`, an index, a rule) goes under `extend`, by the table's name:
// the four lists, each holding only what is added. `extension` and `sql` are the project's. What
// holds for the whole database (`control`: the guards, `updated_at`, the root user) is Electron's.
pub fn schema(project: &str) -> Result<String, Vec<String>> {
    let mut file = written(project, "schema")?;
    let mut errors: Vec<String> = SCHEMA_KEY.iter().filter(|key| !file.contains_key(**key)).map(|key| format!("missing key '{key}'")).collect();
    errors.extend(file.keys().filter(|key| !SCHEMA_KEY.contains(&key.as_str())).map(|key| format!("unknown key '{key}'")));
    if !errors.is_empty() {
        return Err(errors);
    }
    let mut electron_file = own(SCHEMA);
    let mut table = match electron_file.remove("table") {
        Some(Value::Object(table)) => table,
        _ => Map::new(),
    };
    let mut control = electron_file.remove("control").unwrap_or_default();
    match (control.get_mut("extension"), file.remove("extension")) {
        // one Electron already names is not named twice
        (Some(Value::Array(held)), Some(Value::Array(added))) => added.into_iter().for_each(|name| if !held.contains(&name) { held.push(name) }),
        _ => errors.push("'extension' must be a list of extension names".to_string()),
    }
    let electron: Vec<String> = table.keys().cloned().collect();
    match file.remove("table") {
        Some(Value::Object(tables)) => {
            for (name, value) in tables {
                if electron.contains(&name) {
                    errors.push(format!("table '{name}' is Electron's own: what a project adds to it is written under 'extend'"));
                } else {
                    table.insert(name, value);
                }
            }
        }
        _ => errors.push("'table' must be an object of tables".to_string()),
    }
    match file.remove("extend") {
        Some(Value::Object(extend)) => {
            for (name, value) in extend {
                if !electron.contains(&name) {
                    errors.push(format!("extend '{name}': only Electron's own tables are extended ({}); a project's table is written under 'table'", electron.join(", ")));
                    continue;
                }
                let Value::Object(mut added) = value else {
                    errors.push(format!("extend '{name}' must be an object of {}", EXTEND_KEY.join(", ")));
                    continue;
                };
                errors.extend(added.keys().filter(|key| !EXTEND_KEY.contains(&key.as_str())).map(|key| format!("extend '{name}': unknown key '{key}' (only {} are added to)", EXTEND_KEY.join(", "))));
                for key in EXTEND_KEY {
                    let Some(Value::Array(items)) = added.remove(key) else {
                        errors.push(format!("extend '{name}': missing list '{key}'"));
                        continue;
                    };
                    let Some(Value::Array(held)) = table.get_mut(&name).and_then(|table| table.get_mut(key)) else { continue };
                    for item in items {
                        let column = item.get("name").filter(|_| key == "column").cloned();
                        if column.as_ref().is_some_and(|column| held.iter().any(|other| other.get("name") == Some(column))) {
                            errors.push(format!("extend '{name}': column {} is Electron's own and cannot be written again", column.unwrap_or_default()));
                        } else {
                            held.push(item);
                        }
                    }
                }
            }
        }
        _ => errors.push("'extend' must be an object of tables".to_string()),
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let mut whole = Map::new();
    whole.insert("control".to_string(), control);
    whole.insert("table".to_string(), Value::Object(table));
    whole.insert("sql".to_string(), file.remove("sql").unwrap_or_default());
    Ok(Value::Object(whole).to_string())
}

// `meta.json`: everything of a project that is not its tables, its routes or who reaches
// what, so a need of this kind is a key here and never one more file. `GET /info` sends it whole
// under `meta`, so what a project writes here its pages read with no route of their own.
// `label` is Electron's key, always written: checked below and laid on Electron's own. Every
// other key is the project's, any JSON, sent as written (a list of countries, a limit of its
// own). `/info` is public, so nothing secret goes here.
pub fn meta(text: &str, schema: &crate::postgres::schema::Schema) -> Result<Map<String, Value>, Vec<String>> {
    if text.len() > META_BYTES_MAX {
        return Err(vec![format!("the file is {} bytes: {META_BYTES_MAX} at most (/info sends it whole)", text.len())]);
    }
    let mut file = written(text, "meta file")?;
    let Some(own) = file.remove(META_KEY_LABEL) else { return Err(vec![format!("missing key '{META_KEY_LABEL}'")]) };
    let mut whole = Map::new();
    whole.insert(META_KEY_LABEL.to_string(), label(own, schema)?);
    whole.extend(file);
    Ok(whole)
}

// The words for the codes a column holds (`"task": {"status": {"1": "To do"}}`), Electron's and the
// project's together: what `GET /info` gives a page, so no page writes them itself. They are not
// SQL: nothing in the database changes with them. A column named must be there and hold whole
// numbers; a code Electron already names keeps its word.
fn label(project: Value, schema: &crate::postgres::schema::Schema) -> Result<Value, Vec<String>> {
    let mut whole = match own(META).remove(META_KEY_LABEL) {
        Some(Value::Object(label)) => label,
        _ => Map::new(),
    };
    let Value::Object(tables) = project else { return Err(vec!["'label' must be an object of tables".to_string()]) };
    let mut errors = Vec::new();
    for (table, columns) in tables {
        let Value::Object(columns) = columns else {
            errors.push(format!("label '{table}' must be an object of columns"));
            continue;
        };
        for (column, codes) in columns {
            let datatype = schema.table.get(&table).and_then(|found| found.column.iter().find(|other| other.name == column)).map(|found| found.datatype.as_str());
            let Value::Object(codes) = codes else {
                errors.push(format!("label '{table}.{column}' must be an object of codes and their words"));
                continue;
            };
            match datatype {
                None => errors.push(format!("label '{table}.{column}': the table has no such column")),
                Some(datatype) if !LABEL_DATATYPE.contains(&datatype) => errors.push(format!("label '{table}.{column}': a column with labels holds whole numbers ({}), not {datatype}", LABEL_DATATYPE.join(", "))),
                Some(_) => {}
            }
            let held = whole.entry(table.clone()).or_insert_with(|| Value::Object(Map::new())).as_object_mut().and_then(|held| held.entry(column.clone()).or_insert_with(|| Value::Object(Map::new())).as_object_mut());
            let Some(held) = held else { continue };
            for (code, word) in codes {
                if code.parse::<i64>().is_err() || !word.as_str().is_some_and(|word| !word.trim().is_empty()) {
                    errors.push(format!("label '{table}.{column}': '{code}' must be a whole number with its word as text"));
                } else if held.contains_key(&code) {
                    errors.push(format!("label '{table}.{column}': code {code} is Electron's own ({})", held[&code]));
                } else {
                    held.insert(code, word);
                }
            }
        }
    }
    if errors.is_empty() { Ok(Value::Object(whole)) } else { Err(errors) }
}

// `api.json`. A project writes a route of Electron's only to change it, with only the keys it
// changes (`{"is_active": false}`); a key written takes the place of Electron's whole, `access`
// too (the tables written under it are the ones the route reaches). The route's id is Electron's
// and stays, and so do its work and what it takes (ROUTE_KEY: Electron's own entry names its
// function and declares its input, as a project's route in code does). Any other key is a route
// of the project's own, written whole.
pub fn api(project: &str) -> Result<String, Vec<String>> {
    let file = written(project, "api file")?;
    let mut whole = own(API);
    let mut errors = Vec::new();
    for (key, value) in file {
        match whole.get_mut(&key) {
            Some(Value::Object(entry)) => {
                let Value::Object(changed) = value else {
                    errors.push(format!("'{key}': expected an object of the keys it changes"));
                    continue;
                };
                for (name, value) in changed {
                    if ROUTE_KEY.contains(&name.as_str()) {
                        errors.push(format!("'{key}': '{name}' is not written on a route of Electron's: its work is Electron's own"));
                    } else if name == ID_KEY && entry.get(ID_KEY) != Some(&value) {
                        errors.push(format!("'{key}': id {} is Electron's own and cannot be changed", entry.get(ID_KEY).cloned().unwrap_or_default()));
                    } else {
                        entry.insert(name, value);
                    }
                }
            }
            _ => drop(whole.insert(key, value)),
        }
    }
    if errors.is_empty() { Ok(Value::Object(whole).to_string()) } else { Err(errors) }
}

// One of Electron's own statements by its name, and the names of them all.
pub fn statement(name: &str) -> Option<&'static str> {
    STATEMENT.iter().find(|(known, _)| *known == name).map(|(_, text)| *text)
}

pub fn statement_names() -> Vec<&'static str> {
    STATEMENT.iter().map(|(name, _)| *name).collect()
}

// The key of every route of Electron's own, in the order of its file.
pub fn api_keys() -> Vec<String> {
    own(API).into_iter().map(|(key, _)| key).collect()
}

// The empty project laid on Electron's, whole: what the tests of the other files read.
#[cfg(test)]
pub fn repo_schema() -> String {
    schema(EMPTY_SCHEMA).expect("the empty project's schema.json is a project's")
}

// The `access` of every entry of Electron's that has one, by route: what `access::parse` reads.
#[cfg(test)]
pub fn repo_access() -> String {
    let reach: Map<String, Value> = own(API).into_iter().filter_map(|(key, mut entry)| entry.get_mut(crate::constant::ACCESS_KEY).map(Value::take).filter(|rule| !rule.is_null()).map(|rule| (key, rule))).collect();
    Value::Object(reach).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: &str = r#"{"extension": [], "table": {}, "extend": {}, "sql": {}}"#;

    fn with(key: &str, value: &str) -> String {
        let mut file: Value = serde_json::from_str(PLAIN).unwrap();
        file[key] = serde_json::from_str(value).unwrap();
        file.to_string()
    }

    #[test]
    fn a_project_inherits_electrons_tables_and_adds_its_own() {
        // nothing written: the tables are Electron's, and the whole is a schema Electron accepts
        let whole: Value = serde_json::from_str(&schema(PLAIN).unwrap()).unwrap();
        assert_eq!(whole["table"].as_object().unwrap().keys().collect::<Vec<_>>(), ["users", "log_api", "message", "test"]);
        assert!(crate::postgres::schema::read(&schema(PLAIN).unwrap()).is_ok());
        // a table of its own is added; a column added to `users` comes after Electron's
        let task = r#"{"task": {"column": [{"name": "id", "datatype": "bigint", "is_not_null": true, "default": null, "identity": "always", "old_name": null}], "primary_key": ["id"], "unique": [], "index": [], "check": [], "parent": [], "is_update_disabled": false, "is_delete_disabled": false}}"#;
        let city = r#"{"users": {"column": [{"name": "city", "datatype": "text", "is_not_null": false, "default": null, "identity": null, "old_name": null}], "unique": [], "index": [{"method": "btree", "on": "city", "where": null}], "check": []}}"#;
        let mut file: Value = serde_json::from_str(&with("table", task)).unwrap();
        file["extend"] = serde_json::from_str(city).unwrap();
        let read = crate::postgres::schema::read(&schema(&file.to_string()).unwrap()).unwrap();
        assert!(read.table.contains_key("task"));
        let users = &read.table["users"];
        assert_eq!(users.column.last().unwrap().name, "city");
        assert!(users.column.iter().any(|column| column.name == "password") && users.index.iter().any(|index| index.on == "city"));
    }

    #[test]
    fn what_is_electrons_cannot_be_written_again() {
        let refused = |text: &str| schema(text).unwrap_err().join("; ");
        assert!(refused(&with("table", r#"{"users": {}}"#)).contains("table 'users' is Electron's own"));
        assert!(refused(&with("extend", r#"{"task": {"column": [], "unique": [], "index": [], "check": []}}"#)).contains("extend 'task': only Electron's own tables are extended (users, log_api, message, test)"));
        assert!(refused(&with("extend", r#"{"users": {"column": [{"name": "password"}], "unique": [], "index": [], "check": []}}"#)).contains(r#"extend 'users': column "password" is Electron's own"#));
        assert!(refused(&with("extend", r#"{"users": {"column": [], "primary_key": []}}"#)).contains("extend 'users': unknown key 'primary_key'"));
        assert!(refused(&with("extend", r#"{"users": {"column": []}}"#)).contains("extend 'users': missing list 'index'"));
        assert!(refused(r#"{"extension": [], "table": {}, "sql": {}, "control": {}}"#).contains("missing key 'extend'; unknown key 'control'"));
        // an extension a project names is added, and what holds for the whole database stays Electron's
        let whole: Value = serde_json::from_str(&schema(&with("extension", r#"["pg_trgm"]"#)).unwrap()).unwrap();
        assert_eq!(whole["control"], serde_json::json!({"extension": ["pg_trgm"], "is_updated_at_set": true, "is_truncate_disabled": true, "is_root_user_set": true}));
        assert!(refused("[]").contains("not a valid schema: expected an object"));
    }

    #[test]
    fn the_words_for_codes_are_electrons_and_the_projects_together() {
        let schema = crate::postgres::schema::read(&schema(PLAIN).unwrap()).unwrap();
        let label = |text: &str| meta(&format!(r#"{{"label": {text}}}"#), &schema).map(|mut whole| whole.remove("label").unwrap());
        assert_eq!(label("{}").unwrap()["users"], serde_json::json!({"role": {"1": "Admin"}}));
        assert_eq!(label(r#"{"users": {"role": {"2": "General"}}}"#).unwrap()["users"], serde_json::json!({"role": {"1": "Admin", "2": "General"}}));
        assert_eq!(meta("[]", &schema).unwrap_err(), ["not a valid meta file: expected an object"]);
        assert_eq!(meta("{}", &schema).unwrap_err(), ["missing key 'label'"]);
        assert_eq!(meta(r#"{"label": []}"#, &schema).unwrap_err(), ["'label' must be an object of tables"]);
        // every other key is the project's own, kept as written beside the labels
        let whole = meta(r#"{"label": {}, "country": ["India", "Japan"], "limit": {"title": 100}}"#, &schema).unwrap();
        assert_eq!((&whole["country"], &whole["limit"]["title"], &whole["label"]["users"]["role"]["1"]), (&serde_json::json!(["India", "Japan"]), &serde_json::json!(100), &serde_json::json!("Admin")));
        let refused = |text: &str| label(text).unwrap_err().join("; ");
        assert!(refused(r#"{"users": {"role": {"1": "Boss"}}}"#).contains(r#"label 'users.role': code 1 is Electron's own ("Admin")"#));
        assert!(refused(r#"{"users": {"city": {"1": "a"}, "username": {"1": "a"}, "role": {"x": "a", "3": ""}}}"#).contains("label 'users.city': the table has no such column; label 'users.username': a column with labels holds whole numbers (smallint, integer, bigint), not text; label 'users.role': 'x' must be a whole number with its word as text; label 'users.role': '3' must be a whole number"));
    }

    #[test]
    fn a_route_of_electrons_is_changed_by_the_keys_written() {
        let whole: Value = serde_json::from_str(&api(r#"{"GET /health": {"is_active": false}, "GET /mine": {"id": 1000}}"#).unwrap()).unwrap();
        // the key written is changed, the rest of the entry and every other entry stay
        assert_eq!((whole["GET /health"]["is_active"].clone(), whole["GET /health"]["id"].clone(), whole["GET /"]["is_active"].clone()), (Value::Bool(false), Value::from(2), Value::Bool(true)));
        assert_eq!(whole["GET /mine"]["id"], Value::from(1000));
        assert_eq!(whole.as_object().unwrap().len(), own(API).len() + 1);
        // the id written as it is passes; another is refused
        assert!(api(r#"{"GET /health": {"id": 2}}"#).is_ok());
        assert_eq!(api(r#"{"GET /health": {"id": 3}, "GET /": 1}"#).unwrap_err(), ["'GET /health': id 2 is Electron's own and cannot be changed", "'GET /': expected an object of the keys it changes"]);
    }

    #[test]
    fn an_access_written_takes_the_place_of_electrons_whole() {
        let whole: Value = serde_json::from_str(&api(r#"{"GET /private/user-read": {"access": {}}, "GET /my/object-read/{table}": {"access": {"task": {"blocked_column": []}}}}"#).unwrap()).unwrap();
        assert_eq!(whole["GET /private/user-read"]["access"], serde_json::json!({}));
        assert!(whole["GET /my/object-read/{table}"]["access"].get("task").is_some() && whole["GET /my/object-read/{table}"]["access"].get("test").is_none());
        // the entry's other keys, and a route not written, keep Electron's
        assert_eq!(whole["GET /private/user-read"]["id"], own(API)["GET /private/user-read"]["id"]);
        assert_eq!(whole["GET /my/profile"]["access"], own(API)["GET /my/profile"]["access"]);
    }

    // A key written twice is refused in each of the three files, at any depth: a table, a column
    // list, a route, a route's key, a label. What is read otherwise is what serde_json reads.
    #[test]
    fn a_key_written_twice_is_refused() {
        let task = r#"{"column": [], "primary_key": [], "unique": [], "index": [], "check": [], "parent": [], "is_update_disabled": false, "is_delete_disabled": false}"#;
        assert_eq!(schema(&format!(r#"{{"extension": [], "table": {{"task": {task}, "task": {task}}}, "extend": {{}}, "sql": {{}}}}"#)).unwrap_err(), ["not a valid schema: key 'task' is written twice at line 1 column 189"]);
        assert_eq!(schema(r#"{"extension": [], "table": {}, "extend": {"users": {"column": [], "unique": [], "index": [], "check": [], "column": []}}, "sql": {}}"#).unwrap_err(), ["not a valid schema: key 'column' is written twice at line 1 column 114"]);
        assert_eq!(api("{\n  \"GET /health\": {\"is_active\": false},\n  \"GET /health\": {\"is_active\": true}\n}").unwrap_err(), ["not a valid api file: key 'GET /health' is written twice at line 3 column 15"]);
        assert_eq!(api(r#"{"GET /health": {"is_active": false, "is_active": true}}"#).unwrap_err(), ["not a valid api file: key 'is_active' is written twice at line 1 column 48"]);
        assert_eq!(api(r#"{"GET /my/profile": {"access": {"users": {}, "users": {}}}}"#).unwrap_err(), ["not a valid api file: key 'users' is written twice at line 1 column 52"]);
        let plain = crate::postgres::schema::read(&schema(PLAIN).unwrap()).unwrap();
        assert_eq!(meta(r#"{"label": {}, "country": {"in": "India", "in": "Indonesia"}}"#, &plain).unwrap_err(), ["not a valid meta file: key 'in' is written twice at line 1 column 45"]);
        // the same key in two objects is two keys; and every kind of value comes through as it is written
        let text = r#"{"a": {"id": 1}, "b": {"id": -2}, "c": [1.5, "x", true, null, {"id": 18446744073709551615}]}"#;
        assert_eq!(Value::Object(written(text, "file").unwrap()), serde_json::from_str::<Value>(text).unwrap());
        // Electron's own three files hold none
        for own in [SCHEMA, API, META] {
            assert!(written(own, "file").is_ok());
        }
    }

    // The closed loop of Electron's own work: an entry names exactly one of `sql` and `code`;
    // every function registered and every statement packed is the work of exactly one entry; and
    // every file of the repo's `sql` is packed under its own name.
    #[test]
    fn every_function_and_statement_of_electrons_is_the_work_of_one_entry() {
        let entries = own(API);
        let named = |key: &str| entries.values().filter_map(|entry| entry[key].as_str().map(str::to_string)).collect::<Vec<_>>();
        for (key, entry) in &entries {
            assert!(entry["sql"].is_string() != entry["code"].is_string() && (entry["sql"].is_null() || entry["code"].is_null()), "{key}: one of sql and code");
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
        assert_eq!(files, once(statement_names().into_iter().map(|name| format!("{name}.sql")).collect()));
        for (name, text) in STATEMENT {
            assert!(statement(name) == Some(text) && text.len() <= crate::constant::ROUTE_SQL_BYTES_MAX, "{name}");
        }
        assert!(statement("nothing").is_none());
    }

    // `src/` is Rust only, with no exception: anything else Electron packs lives at the root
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

    // the guide's own examples are a project Electron takes: a key it gets wrong would be copied
    // into every project built from it
    #[test]
    fn the_guide_examples_are_a_project_electron_takes() {
        let guide = crate::guide::text(Some(crate::constant::COMMAND_GUIDE_ALL)).unwrap();
        let blocks: Vec<&str> = guide.split("```json\n").skip(1).map(|block| block.split("```").next().unwrap()).collect();
        let [tables, own_sql, words, reach, changed, in_sql, in_code, tests] = blocks[..] else { panic!("the guide has {} json examples, not 8", blocks.len()) };
        let schema = crate::postgres::schema::read(&schema(tables).unwrap()).unwrap();
        // a partial unique rule, and SQL of the project's own beside an extension it needs
        assert_eq!(schema.table["task"].unique[0].only.as_deref(), Some("deactivated_at IS NULL"));
        let with_sql = crate::postgres::schema::read(&self::schema(own_sql).unwrap()).unwrap();
        assert!(with_sql.sql["booking_no_overlap"].contains("IF NOT EXISTS") && with_sql.control.extension == ["btree_gist"]);
        assert_eq!(meta(words, &schema).unwrap()["label"]["task"]["status"]["2"], "Done");
        // each file of routes goes through the whole check of a project's api.json: what routes of
        // Electron's reach, Electron's routes changed, a route in SQL with a value of its path, a
        // route in code that is registered
        let keys = crate::router::electron_names();
        // `users` by the columns allowed, where it is shown to others and where it is changed
        let Ok((_, _, reach)) = crate::load::api_read(reach, &keys, &[]) else { panic!("the guide's access is refused") };
        let reached = crate::function::access::parse(&Value::Object(reach).to_string(), &schema).unwrap();
        assert_eq!(crate::function::access::users_update_column(&reached, &schema, crate::function::access::MY_PROFILE_UPDATE).into_iter().map(|(name, _)| name).collect::<Vec<_>>(), ["name", "email", "mobile", "city"]);
        let Ok((api, _, _)) = crate::load::api_read(changed, &keys, &[]) else { panic!("the guide's changed routes are refused") };
        assert_eq!(api["POST /signup"].rate_limit.map(|rate_limit| rate_limit.limit), Some(5));
        let Ok((api, route, _)) = crate::load::api_read(in_sql, &keys, &[]) else { panic!("the guide's routes in SQL are refused") };
        assert_eq!((api["GET /task/summary"].id, api["PUT /task/{id}/close"].sql.as_deref(), route.iter().filter(|written| !written.route.is_core).count()), (1000, Some("task_close"), 2));
        let Ok((api, route, _)) = crate::load::api_read(in_code, &keys, &["report_import".to_string()]) else { panic!("the guide's route in code is refused") };
        let file = route.iter().find(|written| written.route.key == "POST /report/import").is_some_and(|written| written.route.input.body == crate::router::input::Body::File);
        assert!(api["POST /report/import"].code.as_deref() == Some("report_import") && file);
        // the tests call the routes in SQL above and Electron's own
        let Ok((api, _, _)) = crate::load::api_read(in_sql, &keys, &[]) else { panic!("the guide's routes in SQL are refused") };
        assert_eq!(crate::test::parse_count(tests, &api), Ok((1, 2)));
    }
}
