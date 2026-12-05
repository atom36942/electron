// What every project has without writing it: Electron's own tables, routes and access rules,
// packed inside the program (the four files of this folder). A project's `schema.json`,
// `api.json` and `access.json` hold only what is its own, and are laid on these at start. Each
// function here answers the whole file as text, which the rest of Electron reads and checks as
// if the project had written all of it. So a new version brings its tables and routes with it,
// and nothing of Electron's can be taken out of a project's files: it is not in them.

use serde_json::{Map, Value};

use crate::constant::{INFO_BYTES_MAX, INFO_KEY_TAKEN, PROJECT_KEY_INFO, PROJECT_KEY_LABEL};

pub const SCHEMA: &str = include_str!("schema.json");
pub const API: &str = include_str!("api.json");
pub const ACCESS: &str = include_str!("access.json");
pub const PROJECT: &str = include_str!("project.json");
// how a project is built on this version, for the agent that builds it: `electron guide` prints it
pub const GUIDE: &str = include_str!("guide.md");

// the keys of a project's schema.json, and what it may add to a table of Electron's
const SCHEMA_KEY: [&str; 4] = ["extension", "table", "extend", "sql"];
const LABEL_DATATYPE: [&str; 3] = ["smallint", "integer", "bigint"];
const EXTEND_KEY: [&str; 4] = ["column", "unique", "index", "check"];
const ID_KEY: &str = "id";

// One of the four files packed inside: checked by the tests, so it is always an object.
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

// `project.json`: everything of a project that is not its tables, its routes or who reaches
// what, so a need of this kind is a key here and never one more file. Its keys are Electron's,
// all written: `label` (checked below, laid on Electron's own) and `info`, the project's own keys
// of `GET /info`, any JSON, sent as written (a list of countries, a limit of its own). `/info`
// is public, so nothing secret goes under `info`. Answers the labels and the keys of `info`.
pub fn project(text: &str, schema: &crate::postgres::schema::Schema) -> Result<(Value, Map<String, Value>), Vec<String>> {
    let mut file = written(text, "project file")?;
    let mut errors: Vec<String> = file.keys().filter(|key| ![PROJECT_KEY_LABEL, PROJECT_KEY_INFO].contains(&key.as_str())).map(|key| format!("unknown key '{key}': only {PROJECT_KEY_LABEL} and {PROJECT_KEY_INFO} are accepted")).collect();
    let info = match file.remove(PROJECT_KEY_INFO) {
        Some(Value::Object(info)) => info,
        Some(_) => {
            errors.push(format!("'{PROJECT_KEY_INFO}' must be an object of the keys /info sends"));
            Map::new()
        }
        None => {
            errors.push(format!("missing key '{PROJECT_KEY_INFO}'"));
            Map::new()
        }
    };
    errors.extend(info.keys().filter(|key| INFO_KEY_TAKEN.contains(&key.as_str())).map(|key| format!("{PROJECT_KEY_INFO} '{key}' is what Electron says in /info itself: choose another key")));
    let size = Value::Object(info.clone()).to_string().len();
    if size > INFO_BYTES_MAX {
        errors.push(format!("'{PROJECT_KEY_INFO}' is {size} bytes: {INFO_BYTES_MAX} at most (/info sends it whole)"));
    }
    let label = match file.remove(PROJECT_KEY_LABEL) {
        Some(written) => label(written, schema).unwrap_or_else(|problems| {
            errors.extend(problems);
            Value::Null
        }),
        None => {
            errors.push(format!("missing key '{PROJECT_KEY_LABEL}'"));
            Value::Null
        }
    };
    if errors.is_empty() { Ok((label, info)) } else { Err(errors) }
}

// The words for the codes a column holds (`"task": {"status": {"1": "To do"}}`), Electron's and the
// project's together: what `GET /info` gives a page, so no page writes them itself. They are not
// SQL: nothing in the database changes with them. A column named must be there and hold whole
// numbers; a code Electron already names keeps its word.
fn label(project: Value, schema: &crate::postgres::schema::Schema) -> Result<Value, Vec<String>> {
    let mut whole = match own(PROJECT).remove(PROJECT_KEY_LABEL) {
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

// The repo's own four files laid on Electron's, whole: what the tests of the other files read.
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
        assert_eq!(whole["table"].as_object().unwrap().keys().collect::<Vec<_>>(), ["users", "log_api", "message", "test"]);
        assert!(crate::postgres::schema::read(&schema(PLAIN).unwrap()).is_ok());
        // a table of its own is added; a column added to `users` comes after Electron's
        let task = r#"{"task": {"column": [{"name": "id", "datatype": "bigint", "is_not_null": true, "default": null, "identity": "always", "old_name": null}], "primary_key": ["id"], "unique": [], "index": [], "check": [], "parent": [], "is_update_disabled": false, "is_delete_disabled": false}}"#;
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
        let label = |text: &str| project(&format!(r#"{{"label": {text}, "info": {{}}}}"#), &schema).map(|(label, _)| label);
        assert_eq!(label("{}").unwrap()["users"], serde_json::json!({"role": {"1": "Admin"}}));
        assert_eq!(label(r#"{"users": {"role": {"2": "General"}}}"#).unwrap()["users"], serde_json::json!({"role": {"1": "Admin", "2": "General"}}));
        assert_eq!(project("[]", &schema).unwrap_err(), ["not a valid project file: expected an object"]);
        // `info` is the project's own keys of /info, sent as written; Electron's own are not its to write
        let (_, info) = project(r#"{"label": {}, "info": {"country": ["India", "Japan"], "limit": {"title": 100}}}"#, &schema).unwrap();
        assert_eq!((&info["country"], &info["limit"]["title"]), (&serde_json::json!(["India", "Japan"]), &serde_json::json!(100)));
        assert_eq!(project(r#"{"label": [], "info": {"version": "9"}, "job": {}}"#, &schema).unwrap_err(), ["unknown key 'job': only label and info are accepted", "info 'version' is what Electron says in /info itself: choose another key", "'label' must be an object of tables"]);
        assert_eq!(project("{}", &schema).unwrap_err(), ["missing key 'info'", "missing key 'label'"]);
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
    fn a_route_written_in_access_takes_the_place_of_electrons() {
        let whole: Value = serde_json::from_str(&access(r#"{"GET /private/user-read": {}, "GET /my/object-read/{table}": {"task": {"blocked_column": []}}}"#).unwrap()).unwrap();
        assert_eq!(whole["GET /private/user-read"], serde_json::json!({}));
        assert!(whole["GET /my/object-read/{table}"].get("task").is_some());
        // one not written keeps Electron's
        assert_eq!(whole["GET /my/profile"], own(ACCESS)["GET /my/profile"]);
    }

    // the guide's own examples are a project Electron takes: a key it gets wrong would be copied
    // into every project built from it
    #[test]
    fn the_guide_examples_are_a_project_electron_takes() {
        let blocks: Vec<&str> = GUIDE.split("```json\n").skip(1).map(|block| block.split("```").next().unwrap()).collect();
        let [tables, words, reach, changed, own] = blocks[..] else { panic!("the guide has {} json examples, not 5", blocks.len()) };
        let schema = crate::postgres::schema::read(&schema(tables).unwrap()).unwrap();
        assert_eq!(project(words, &schema).unwrap().0["task"]["status"]["2"], "Done");
        crate::function::access::parse(&access(reach).unwrap(), &schema).unwrap();
        let whole: Value = serde_json::from_str(&api(changed).unwrap()).unwrap();
        assert_eq!(whole["POST /signup"]["rate_limit"]["limit"], 5);
        let whole: Value = serde_json::from_str(&api(own).unwrap()).unwrap();
        assert_eq!(whole["GET /task/summary"]["id"], 1000);
    }
}
