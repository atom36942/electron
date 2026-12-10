// Electron's own tables, routes, access, packed in the binary: the three root files, `sql/` statements, `static/` pages (repo laid out as a project).
// A project's `schema.json`/`api.json` hold only its own, laid on these at start; each fn returns the merged file as text, checked as if the project wrote it all.
// So a new version brings its tables and routes, and a project cannot remove Electron's.

use serde_json::{json, Map, Value};

use crate::constant::ROUTE_KEY;

pub const SCHEMA: &str = include_str!("../schema.json");
pub const API: &str = include_str!("../api.json");
// every setting of Electron's at its default: what a key a project leaves out holds
pub const SETTINGS: &str = include_str!("../settings.json");
// Electron's words for its own codes; a project's `label` (settings.json) is laid on them and re-names none
pub const LABEL: &str = r#"{"users": {"role": {"1": "Admin"}}, "test": {"status": {"1": "Active", "2": "Closed"}}, "job_run": {"started_by": {"1": "Schedule", "2": "Manual"}, "status": {"1": "Running", "2": "Ok", "3": "Error"}}}"#;
// Electron's routes in SQL, named by their `api.json` entry's `sql`; apart from a project's `sql/` folder.
pub const STATEMENT: [(&str, &str); 2] = [("my_message_send", include_str!("../sql/my_message_send.sql")), ("my_message_mark_read", include_str!("../sql/my_message_mark_read.sql"))];

// Electron's jobs in SQL (`job::ELECTRON_SQL`), named by their settings.json entry's `sql`.
pub const JOB_STATEMENT: [(&str, &str); 1] = [("job_run_cleanup", include_str!("../sql/job_run_cleanup.sql"))];

// A project with nothing of its own: what a start in Electron's repo root runs as (`load::Folder::Electron`), and the tests' base.
pub const EMPTY_SCHEMA: &str = "{}";
pub const EMPTY_API: &str = "{}";
pub const EMPTY_SETTINGS: &str = "{}";

// Every packed file by repo-root path, as built; how a start recognizes the repo root.
pub fn packed() -> Vec<(String, &'static str)> {
    use crate::constant::{API_FILE, ROUTE_FOLDER, SCHEMA_FILE, SETTINGS_FILE, STATIC_FOLDER};
    let mut packed: Vec<(String, &'static str)> = [(SCHEMA_FILE, SCHEMA), (API_FILE, API), (SETTINGS_FILE, SETTINGS)].into_iter().map(|(name, text)| (name.to_string(), text)).collect();
    packed.extend(STATEMENT.iter().chain(&JOB_STATEMENT).map(|(name, text)| (format!("{ROUTE_FOLDER}/{name}.sql"), *text)));
    // pgweb's page: Electron's file, served only by `electron pgweb`, never by a server
    for (name, text) in [(crate::router::openapi::PAGE_NAME, crate::router::openapi::PAGE), (crate::function::monitor::PAGE_NAME, crate::function::monitor::PAGE), (crate::pgweb::PAGE_NAME, crate::pgweb::PAGE)] {
        packed.push((format!("{STATIC_FOLDER}/{name}.html"), text));
    }
    packed
}

pub const SCHEMA_KEY: [&str; 4] = ["extension", "table", "sql", "message"];

// a top key's value when it holds none: `extension` a list, the others objects
pub fn schema_key_empty(key: &str) -> Value {
    if key == "extension" { json!([]) } else { json!({}) }
}
const LABEL_DATATYPE: [&str; 3] = ["smallint", "integer", "bigint"];
// what a project adds to one of Electron's tables
const EXTEND_KEY: [&str; 4] = ["column", "unique", "index", "check"];
const ID_KEY: &str = "id";
const PRIMARY_KEY: &str = "primary_key";
// Electron's columns, written by bare name (`"created_at"`): the shape each holds. One written whole as this shape says nothing.
pub const ELECTRON_COLUMN: [(&str, &str); 7] = [
    ("id", r#"{"name": "id", "datatype": "bigint", "is_not_null": true, "identity": "always"}"#),
    ("created_at", r#"{"name": "created_at", "datatype": "timestamptz", "is_not_null": true, "default": "now()"}"#),
    ("created_by_id", r#"{"name": "created_by_id", "datatype": "bigint", "is_not_null": true}"#),
    ("updated_at", r#"{"name": "updated_at", "datatype": "timestamptz"}"#),
    ("updated_by_id", r#"{"name": "updated_by_id", "datatype": "bigint"}"#),
    ("deactivated_at", r#"{"name": "deactivated_at", "datatype": "timestamptz"}"#),
    ("deactivated_by_id", r#"{"name": "deactivated_by_id", "datatype": "bigint"}"#),
];

fn electron_column(name: &str) -> Option<Value> {
    ELECTRON_COLUMN.iter().find(|(known, _)| *known == name).and_then(|(_, shape)| serde_json::from_str(shape).ok())
}

fn electron_column_names() -> String {
    ELECTRON_COLUMN.iter().map(|(name, _)| *name).collect::<Vec<_>>().join(", ")
}

// A table as written read whole: a bare name its Electron shape, bare `"id"` the primary key unless another is named,
// `check` from `{"<name>": "<sql>"}` to Postgres's list. Each problem named by `at` (`table 'task'`).
fn table_read(at: &str, table: Value, errors: &mut Vec<String>) -> Value {
    let Value::Object(mut table) = table else {
        errors.push(format!("{at} must be an object"));
        return Value::Object(Map::new());
    };
    let mut is_id_bare = false;
    if let Some(Value::Array(columns)) = table.get_mut("column") {
        for column in columns.iter_mut() {
            match column {
                Value::String(name) => match electron_column(name) {
                    Some(shape) => {
                        is_id_bare |= name == ID_KEY;
                        *column = shape;
                    }
                    None => errors.push(format!("{at} column \"{name}\": a bare name is one of Electron's columns ({}); write another whole, {{\"name\": \"{name}\", \"datatype\": ...}}", electron_column_names())),
                },
                Value::Object(written) => {
                    let name = written.get("name").and_then(Value::as_str).unwrap_or_default();
                    if electron_column(name).is_some_and(|shape| shape.as_object() == Some(&*written)) {
                        errors.push(format!("{at} column '{name}' is written whole as Electron's shape: write it as \"{name}\""));
                    }
                }
                _ => errors.push(format!("{at}: a column is a bare name of Electron's or an object {{\"name\", \"datatype\", ...}}")),
            }
        }
    }
    if is_id_bare {
        match table.get(PRIMARY_KEY) {
            None => drop(table.insert(PRIMARY_KEY.to_string(), json!([ID_KEY]))),
            Some(key) if *key == json!([ID_KEY]) => errors.push(format!("{at} primary_key [\"id\"] says nothing: a bare \"id\" is the primary key; leave it out ('electron format' does it)")),
            Some(_) => {}
        }
    }
    if let Some(check) = table.remove("check") {
        match check {
            Value::Object(rules) => {
                let mut list = Vec::new();
                for (name, rule) in rules {
                    match rule {
                        Value::String(sql) => list.push(json!({"name": name, "sql": sql})),
                        other => errors.push(format!("{at} check '{name}' must be its SQL as text (its refusal's words are schema.json's \"message\" map, by this name), got {other}")),
                    }
                }
                table.insert("check".to_string(), Value::Array(list));
            }
            _ => errors.push(format!("{at} check must be an object of names and their SQL: {{\"task_title_length\": \"char_length(title) <= 100\"}}")),
        }
    }
    Value::Object(table)
}

// `electron format`'s `schema.json`, what says nothing left out (both refused at start): a column written as Electron's shape to
// its bare name, `primary_key` ["id"] beside a bare `"id"`.
pub fn schema_rewritten(mut file: Map<String, Value>) -> Map<String, Value> {
    let Some(Value::Object(tables)) = file.get_mut("table") else { return file };
    for table in tables.values_mut() {
        let Value::Object(table) = table else { continue };
        if let Some(Value::Array(columns)) = table.get_mut("column") {
            for column in columns.iter_mut() {
                let name = column.get("name").and_then(Value::as_str).unwrap_or_default().to_string();
                if electron_column(&name).is_some_and(|shape| shape == *column) {
                    *column = Value::String(name);
                }
            }
        }
        let is_id_bare = table.get("column").and_then(Value::as_array).is_some_and(|columns| columns.contains(&json!(ID_KEY)));
        if is_id_bare && table.get(PRIMARY_KEY) == Some(&json!([ID_KEY])) {
            table.shift_remove(PRIMARY_KEY);
        }
    }
    file
}

// A key holding null, false, [] or {} says nothing: it is left out, never written (`electron format` drops it).
pub fn is_nothing(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => true,
        Value::Array(items) => items.is_empty(),
        Value::Object(map) => map.is_empty(),
        _ => false,
    }
}

// Every key written as nothing, by path (`table.task.column.title.default`; a list item by its `name`, else its place).
pub fn nothing_written(value: &Value, at: &str, found: &mut Vec<String>) {
    let path = |key: &str| if at.is_empty() { key.to_string() } else { format!("{at}.{key}") };
    match value {
        Value::Object(map) => map.iter().for_each(|(key, value)| if is_nothing(value) { found.push(path(key)) } else { nothing_written(value, &path(key), found) }),
        Value::Array(items) => items.iter().enumerate().for_each(|(place, item)| nothing_written(item, &path(item.get("name").and_then(Value::as_str).map_or_else(|| place.to_string(), str::to_string).as_str()), found)),
        _ => {}
    }
}

// The same value with every key that says nothing left out, at any depth.
// an object's keys that say nothing dropped, at its own level only (an `api.json` entry: `access` `{}` kept, it says "none")
pub fn without_nothing_keys(value: Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(map.into_iter().filter(|(key, value)| !is_nothing(value) || (key == crate::constant::ACCESS_KEY && value.is_object())).collect()),
        plain => plain,
    }
}

pub fn without_nothing(value: Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(map.into_iter().filter(|(_, value)| !is_nothing(value)).map(|(key, value)| (key, without_nothing(value))).collect()),
        Value::Array(items) => Value::Array(items.into_iter().map(without_nothing).collect()),
        plain => plain,
    }
}

// Packed files are tests-checked to be objects.
fn own(text: &str) -> Map<String, Value> {
    match serde_json::from_str(text) {
        Ok(Value::Object(map)) => map,
        _ => Map::new(),
    }
}

// Like `serde_json::Value`, but a key repeated in one object (any depth) is refused: serde_json silently keeps the last.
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

pub fn written(text: &str, kind: &str) -> Result<Map<String, Value>, Vec<String>> {
    match serde_json::from_str::<Once>(text).map(|Once(value)| value) {
        Ok(Value::Object(map)) => Ok(map),
        Ok(_) => Err(vec![format!("not a valid {kind}: expected an object")]),
        Err(error) => Err(vec![format!("not a valid {kind}: {error}")]),
    }
}

// `schema.json`: tables under `table`, the project's whole, one of Electron's only what is added to it (the four lists).
// `extension`, `sql` and `message` are the project's alone (Electron's file writes them empty).
pub fn schema(project: &str) -> Result<String, Vec<String>> {
    let mut file = written(project, "schema")?;
    let (mut said, mut errors) = (Vec::new(), Vec::new());
    for (key, value) in &file {
        // a top key written empty (`[]`, `{}`) means none, as left out: the file shows every top key ('electron format' adds them)
        match value {
            Value::Null | Value::Bool(false) if SCHEMA_KEY.contains(&key.as_str()) => errors.push(format!("'{key}' is {value}: write it empty ({}) for none", schema_key_empty(key))),
            Value::Array(_) | Value::Object(_) if SCHEMA_KEY.contains(&key.as_str()) && is_nothing(value) => {}
            _ if is_nothing(value) => said.push(key.clone()),
            _ => nothing_written(value, key, &mut said),
        }
    }
    errors.extend(said.iter().map(|path| format!("'{path}' says nothing (null, false, [] or {{}}): leave it out, a missing key means nothing ('electron format' does it)")));
    errors.extend(file.keys().filter(|key| !SCHEMA_KEY.contains(&key.as_str())).map(|key| format!("unknown key '{key}'")));
    if !errors.is_empty() {
        return Err(errors);
    }
    let mut electron_file = own(SCHEMA);
    let mut table: Map<String, Value> = match electron_file.remove("table") {
        Some(Value::Object(table)) => table.into_iter().map(|(name, value)| {
            let read = table_read(&format!("Electron's table '{name}'"), value, &mut errors);
            (name, read)
        }).collect(),
        _ => Map::new(),
    };
    let extension = file.remove("extension").unwrap_or_else(|| Value::Array(Vec::new()));
    if !extension.is_array() {
        errors.push("'extension' must be a list of extension names".to_string());
    }
    let electron: Vec<String> = table.keys().cloned().collect();
    match file.remove("table").unwrap_or_else(|| Value::Object(Map::new())) {
        Value::Object(tables) => {
            for (name, value) in tables {
                let at = format!("table '{name}'");
                if !electron.contains(&name) {
                    let read = table_read(&at, value, &mut errors);
                    table.insert(name, read);
                    continue;
                }
                // one of Electron's: what the project adds to it, the four lists only
                let Value::Object(added) = value else {
                    errors.push(format!("{at} is Electron's own: write an object of what is added to it ({})", EXTEND_KEY.join(", ")));
                    continue;
                };
                errors.extend(added.keys().filter(|key| !EXTEND_KEY.contains(&key.as_str())).map(|key| format!("{at} is Electron's own: '{key}' is not added to (only {} are)", EXTEND_KEY.join(", "))));
                let added = table_read(&at, Value::Object(added.into_iter().filter(|(key, _)| EXTEND_KEY.contains(&key.as_str())).collect()), &mut errors);
                let Value::Object(mut added) = added else { continue };
                // a bare "id" never makes a primary key here
                added.remove(PRIMARY_KEY);
                for key in EXTEND_KEY {
                    let Some(value) = added.remove(key) else { continue };
                    let Value::Array(items) = value else {
                        errors.push(format!("{at}: '{key}' must be a list"));
                        continue;
                    };
                    let Some(Value::Object(held_table)) = table.get_mut(&name) else { continue };
                    let Value::Array(held) = held_table.entry(key).or_insert_with(|| Value::Array(Vec::new())) else { continue };
                    for item in items {
                        let column = item.get("name").filter(|_| key == "column").cloned();
                        if column.as_ref().is_some_and(|column| held.iter().any(|other| other.get("name") == Some(column))) {
                            errors.push(format!("{at}: column {} is Electron's own and cannot be written again", column.unwrap_or_default()));
                        } else {
                            held.push(item);
                        }
                    }
                }
            }
        }
        _ => errors.push("'table' must be an object of tables".to_string()),
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let mut whole = Map::new();
    whole.insert("extension".to_string(), extension);
    whole.insert("table".to_string(), Value::Object(table));
    whole.insert("sql".to_string(), file.remove("sql").unwrap_or_else(|| Value::Object(Map::new())));
    whole.insert("message".to_string(), file.remove("message").unwrap_or_else(|| Value::Object(Map::new())));
    Ok(Value::Object(whole).to_string())
}

// settings.json's `label`: words for codes (`"task": {"status": {"1": "To do"}}`), laid on Electron's (`LABEL`), sent by `GET /info`; not SQL.
// Column must exist and hold integers; Electron's codes keep their word; a table or column with no words says nothing.
pub fn label(project: Value, schema: &crate::postgres::schema::Schema) -> Result<Map<String, Value>, Vec<String>> {
    let mut whole = own(LABEL);
    let Value::Object(tables) = project else { return Err(vec!["'label' must be an object of tables ({} for none)".to_string()]) };
    let mut errors = Vec::new();
    for (table, columns) in tables {
        let at = format!("label.{table}");
        let Value::Object(columns) = columns else {
            errors.push(format!("'{at}' must be an object of columns"));
            continue;
        };
        if columns.is_empty() {
            errors.push(format!("'{at}' says nothing ({{}}): leave it out"));
        }
        for (column, codes) in columns {
            let at = format!("{at}.{column}");
            let datatype = schema.table.get(&table).and_then(|found| found.column.iter().find(|other| other.name == column)).map(|found| found.datatype.as_str());
            let Value::Object(codes) = codes else {
                errors.push(format!("'{at}' must be an object of codes and their words"));
                continue;
            };
            if codes.is_empty() {
                errors.push(format!("'{at}' says nothing ({{}}): leave it out"));
            }
            match datatype {
                None => errors.push(format!("'{at}': the table has no such column")),
                Some(datatype) if !LABEL_DATATYPE.contains(&datatype) => errors.push(format!("'{at}': a column with labels holds whole numbers ({}), not {datatype}", LABEL_DATATYPE.join(", "))),
                Some(_) => {}
            }
            let held = whole.entry(table.clone()).or_insert_with(|| Value::Object(Map::new())).as_object_mut().and_then(|held| held.entry(column.clone()).or_insert_with(|| Value::Object(Map::new())).as_object_mut());
            let Some(held) = held else { continue };
            for (code, word) in codes {
                if code.parse::<i64>().is_err() || !word.as_str().is_some_and(|word| !word.trim().is_empty()) {
                    errors.push(format!("'{at}': '{code}' must be a whole number with its word as text"));
                } else if held.contains_key(&code) {
                    errors.push(format!("'{at}': code {code} is Electron's own ({})", held[&code]));
                } else {
                    held.insert(code, word);
                }
            }
        }
    }
    if errors.is_empty() { Ok(whole) } else { Err(errors) }
}

// `api.json`: a project writes Electron's route only to change it, only the changed keys (`{"is_off": true}`; there `false` and `null` say "Electron's value no more" too); a key replaces Electron's whole, `access` too.
// Id, work and input stay Electron's (ROUTE_KEY). Any other key is a project route, written whole.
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
                    } else if entry.get(&name) == Some(&value) || (entry.get(&name).is_none() && (value.is_null() || value == Value::Bool(false))) {
                        errors.push(format!("'{key}': '{name}' is written at Electron's own value: leave it out, a key left out keeps it ('electron format' does it)"));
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

// `electron format`'s `api.json`, what says nothing left out (each refused at start), meaning kept:
// - an input's `is_required` false (or on a path value) and an `in` the route already says left out; `"*"` is `{"datatype": "jsonb"}`;
// - `user_check_mode` "token" left out; `body_mb` at or under the usual cap (2) left out; `"mode": "memory"` of `cache` and `rate_limit` left out;
// - under `access`: `"blocked_column": []` and `"where": []` left out; on a /my route `owner_column` ["created_by_id"] left out where the table has it;
//   on an /admin object route a table at every column left out; `users` under the admin's object read listed as the admin's
//   user read lists it left out (its default); a table a following route writes as the route it follows does left out;
// - on Electron's routes a key at Electron's value left out, an entry left empty left out.
// `schema`: the project's, read; None (unreadable, or Electron's repo): what needs it is left as written.
pub fn api_rewritten(file: Map<String, Value>, schema: Option<&crate::postgres::schema::Schema>) -> Map<String, Value> {
    let electron = own(API);
    // each route's access rewritten, before what follows it is: a following route's table written the same says nothing
    let file_reads: Map<String, Value> = file.iter().filter_map(|(key, entry)| Some((key.clone(), entry.get(crate::constant::ACCESS_KEY)?.clone()))).collect();
    let file_reads: std::collections::HashMap<String, Map<String, Value>> = file_reads
        .into_iter()
        .filter_map(|(key, access)| {
            Some((key.clone(), rewritten_access(&key, access.as_object()?.clone(), schema)))
        })
        .collect();
    // `users` under the admin's object read as the admin's user read lists it: its default
    let admin_users = file_reads.get(crate::function::access::ADMIN_USER_READ).map(|access| access.get("users").cloned()).unwrap_or_else(|| electron.get(crate::function::access::ADMIN_USER_READ).and_then(|entry| entry.get(crate::constant::ACCESS_KEY)?.get("users").cloned())).and_then(|users| crate::function::access::admin_users_list(&users));
    let mut out = Map::new();
    for (key, mut entry) in file {
        let Value::Object(fields) = &mut entry else {
            out.insert(key, entry);
            continue;
        };
        let (method, path) = key.split_once(' ').unwrap_or_default();
        let braces: Vec<&str> = path.split('/').filter_map(|part| part.strip_prefix('{')?.strip_suffix('}')).map(|name| name.trim_start_matches('*')).collect();
        let is_body_read = method == "POST" || method == "PUT";
        if fields.get("user_check_mode").and_then(Value::as_str) == Some("token") {
            fields.shift_remove("user_check_mode");
        }
        if fields.get("body_mb").and_then(Value::as_u64).is_some_and(|mb| (1..=crate::constant::REQUEST_BODY_MB as u64).contains(&mb)) {
            fields.shift_remove("body_mb");
        }
        for kept in crate::load::KEPT_KEY {
            if let Some(Value::Object(fields)) = fields.get_mut(kept).filter(|fields| fields.get(crate::load::MODE_KEY).and_then(Value::as_str) == Some(crate::load::MODE_MEMORY)) {
                fields.shift_remove(crate::load::MODE_KEY);
            }
        }
        if let Some(Value::Object(input)) = fields.get_mut("input") {
            for (name, taken) in input.iter_mut() {
                let Value::Object(taken) = taken else { continue };
                if name == "*" {
                    taken.shift_remove("is_required");
                    taken.shift_remove("in");
                    continue;
                }
                let is_in_path = braces.contains(&name.as_str());
                let derived = if is_in_path { "path" } else if is_body_read { "body" } else { "query" };
                if is_in_path || taken.get("is_required") == Some(&Value::Bool(false)) {
                    taken.shift_remove("is_required");
                }
                let is_file = taken.get("datatype").and_then(Value::as_str) == Some("file");
                if taken.get("in").and_then(Value::as_str).is_some_and(|written| written == derived || (is_file && written == "body")) {
                    taken.shift_remove("in");
                }
            }
        }
        // a copy of one of Electron's routes (`core`): that route's rules, its access as written (no default reach, nothing followed)
        let core = fields.get("core").and_then(Value::as_str).map(str::to_string);
        if let (Some(Value::Object(access)), Some(_)) = (fields.get_mut(crate::constant::ACCESS_KEY), crate::function::access::route(core.as_deref().unwrap_or(&key))) {
            let is_admin_object = core.is_none() && crate::function::access::is_admin_object(&key);
            *access = rewritten_access(core.as_deref().unwrap_or(&key), std::mem::take(access), schema);
            let followed = crate::function::access::follows(&key).filter(|_| core.is_none()).and_then(|read| file_reads.get(read));
            if let Some(read) = followed {
                access.retain(|table, rule| read.get(table) != Some(rule));
            }
            if is_admin_object {
                // `{}` says nothing unless the followed route limits or closes the table
                access.retain(|table, rule| crate::function::access::ADMIN_UNREACHED.contains(&table.as_str()) || !rule.as_object().is_some_and(Map::is_empty) || followed.is_some_and(|read| read.contains_key(table)));
                if key == crate::function::access::ADMIN_OBJECT_READ && access.get("users") == admin_users.as_ref() {
                    access.shift_remove("users");
                }
            }
        }
        // on Electron's route a key at its value says nothing
        if let Some(Value::Object(known)) = electron.get(&key) {
            fields.retain(|name, value| known.get(name) != Some(value) && !(known.get(name).is_none() && (value.is_null() || *value == Value::Bool(false))));
            if fields.is_empty() {
                continue;
            }
        }
        out.insert(key, entry);
    }
    out
}

// one route's access in the present form: `"blocked_column": []` and `"where": []` left out; on a /my route `owner_column` ["created_by_id"] left
// out where the table has it
fn rewritten_access(key: &str, mut access: Map<String, Value>, schema: Option<&crate::postgres::schema::Schema>) -> Map<String, Value> {
    let is_owned = crate::function::access::route(key).is_some_and(|route| route.is_owned);
    for (table, rule) in access.iter_mut() {
        let Value::Object(rule) = rule else { continue };
        for empty in ["blocked_column", "where"] {
            if rule.get(empty).is_some_and(|listed| listed.as_array().is_some_and(Vec::is_empty)) {
                rule.shift_remove(empty);
            }
        }
        let has_creator = schema.and_then(|schema| schema.table.get(table.as_str())).is_some_and(|known| known.column.iter().any(|column| column.name == "created_by_id" && column.datatype == "bigint"));
        if is_owned && has_creator && rule.get("owner_column") == Some(&json!(["created_by_id"])) {
            rule.shift_remove("owner_column");
        }
    }
    access
}

pub fn statement(name: &str) -> Option<&'static str> {
    STATEMENT.iter().find(|(known, _)| *known == name).map(|(_, text)| *text)
}

pub fn statement_names() -> Vec<&'static str> {
    STATEMENT.iter().map(|(name, _)| *name).collect()
}

pub fn job_statement(name: &str) -> Option<&'static str> {
    JOB_STATEMENT.iter().find(|(known, _)| *known == name).map(|(_, text)| *text)
}

// In file order.
pub fn api_keys() -> Vec<String> {
    own(API).into_iter().map(|(key, _)| key).collect()
}

// Electron's schema as the empty project has it.
#[cfg(test)]
pub fn repo_schema() -> String {
    schema(EMPTY_SCHEMA).expect("the empty project's schema.json is a project's")
}

// What `access::read` reads.
#[cfg(test)]
pub fn repo_access() -> String {
    let reach: Map<String, Value> = own(API).into_iter().filter_map(|(key, mut entry)| entry.get_mut(crate::constant::ACCESS_KEY).map(Value::take).filter(|rule| !rule.is_null()).map(|rule| (key, rule))).collect();
    Value::Object(reach).to_string()
}

#[cfg(test)]
mod tests;
