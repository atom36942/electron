// What every project has without writing it: Electron's own tables, routes and access rules,
// packed inside the program (the three files of this folder). A project's `schema.json`,
// `api.json` and `access.json` hold only what is its own, and are laid on these at start. Each
// function here answers the whole file as text, which the rest of Electron reads and checks as
// if the project had written all of it. So a new version brings its tables and routes with it,
// and nothing of Electron's can be taken out of a project's files: it is not in them.

use serde_json::{Map, Value};

pub const SCHEMA: &str = include_str!("schema.json");
pub const API: &str = include_str!("api.json");
pub const ACCESS: &str = include_str!("access.json");

// the keys of a project's schema.json, and what it may add to a table of Electron's
const SCHEMA_KEY: [&str; 4] = ["extension", "table", "extend", "sql"];
const EXTEND_KEY: [&str; 4] = ["column", "unique", "index", "check"];
const ID_KEY: &str = "id";

// One of the three files packed inside: checked by the tests, so it is always an object.
fn own(text: &str) -> Map<String, Value> {
    match serde_json::from_str(text) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

fn written(text: &str, kind: &str) -> Result<Map<String, Value>, Vec<String>> {
    match serde_json::from_str::<Value>(text) {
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
        (Some(Value::Array(held)), Some(Value::Array(added))) => held.extend(added),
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

// `api.json`. A project writes a route of Electron's only to change it, with only the keys it
// changes (`{"is_active": false}`); the route's id is Electron's and stays. Any other key is a
// route of the project's own, written whole.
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
                    if name == ID_KEY && entry.get(ID_KEY) != Some(&value) {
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

// `access.json`. A route a project writes takes the place of Electron's entry for it, whole: the
// tables written under it are the ones it reaches. A route it does not write keeps Electron's.
pub fn access(project: &str) -> Result<String, Vec<String>> {
    let file = written(project, "access file")?;
    let mut whole = own(ACCESS);
    for (route, value) in file {
        whole.insert(route, value);
    }
    Ok(Value::Object(whole).to_string())
}

// The repo's own three files laid on Electron's, whole: what the tests of the other files read.
#[cfg(test)]
pub fn repo_schema() -> String {
    schema(include_str!("../../schema.json")).expect("the repo's schema.json is a project's")
}

#[cfg(test)]
pub fn repo_api() -> String {
    api(include_str!("../../api.json")).expect("the repo's api.json is a project's")
}

#[cfg(test)]
pub fn repo_access() -> String {
    access(include_str!("../../access.json")).expect("the repo's access.json is a project's")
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
        assert_eq!(whole["table"].as_object().unwrap().keys().collect::<Vec<_>>(), ["users", "log_api", "message"]);
        assert!(crate::postgres::schema::read(&schema(PLAIN).unwrap()).is_ok());
        // a table of its own is added; a column added to `users` comes after Electron's
        let task = r#"{"task": {"column": [{"name": "id", "datatype": "bigint", "is_not_null": true, "default": null, "identity": "always", "old_name": null}], "primary_key": ["id"], "unique": [], "index": [], "check": [], "is_update_disabled": false, "is_delete_disabled": false}}"#;
        let city = r#"{"users": {"column": [{"name": "city", "datatype": "text", "is_not_null": false, "default": null, "identity": null, "old_name": null}], "unique": [], "index": [{"method": "btree", "on": "city"}], "check": []}}"#;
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
        assert!(refused(&with("extend", r#"{"task": {"column": [], "unique": [], "index": [], "check": []}}"#)).contains("extend 'task': only Electron's own tables are extended (users, log_api, message)"));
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
    fn a_route_written_in_access_takes_the_place_of_electrons() {
        let whole: Value = serde_json::from_str(&access(r#"{"GET /private/user-read": {}, "GET /my/object-read/{table}": {"task": {"blocked_column": []}}}"#).unwrap()).unwrap();
        assert_eq!(whole["GET /private/user-read"], serde_json::json!({}));
        assert!(whole["GET /my/object-read/{table}"].get("task").is_some());
        // one not written keeps Electron's
        assert_eq!(whole["GET /my/profile"], own(ACCESS)["GET /my/profile"]);
    }
}
