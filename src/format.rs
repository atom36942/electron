// `electron format`: rewrites the project's JSON files in the one layout (values and key order kept; in `schema.json` keys that say
// nothing dropped) so diffs show only changes.
// Never checked at start: whitespace must not stop a server.
// Layout: two-space indent, `", "` and `": "` inline, trailing newline, `{}`/`[]` when empty.
// - `api.json`: one line per route (entry whole, `access` too), values aligned after the longest key; in a route of the project's own
//   every key that says nothing dropped (`access` `{}` kept).
// - `schema.json`: every top key shown, in `core::SCHEMA_KEY`'s order, empty (`[]`, `{}`) when none, a missing one added; below them
//   every key that says nothing (null, false, [], {}) dropped; objects one key per line down to lists; list of objects one item per
//   line, plain lists inline.
// - `tests.json` (`electron guide test`), if present: one line per user, one per test step.
// - `settings.json`: one group per line block, inside it one line per key (a setting, a job, a label's table, a public value), each value
//   inline; a key at Electron's default left out; Electron's groups and keys first in their order, then the rest as written (the start
//   refuses what is unknown).

use serde_json::Value;

use crate::constant::{API_FILE, SCHEMA_FILE, SETTINGS_FILE, TESTS_FILE};

const INDENT: &str = "  ";

#[derive(Clone, Copy)]
pub enum Layout {
    Routes,
    Schema,
    Tests,
    Settings,
    // Electron's own settings.json: every key at its default, kept whole
    ElectronSettings,
}

// in start read order
pub const FILES: [(&str, Layout); 2] = [(SCHEMA_FILE, Layout::Schema), (API_FILE, Layout::Routes)];

// Refused if not a JSON object or a key repeats in one object (layout would silently drop the first).
pub fn layout(text: &str, layout: Layout) -> Result<String, String> {
    let mut file = crate::core::written(text, "JSON object").map_err(|errors| errors.join("; "))?;
    if matches!(layout, Layout::Schema) {
        // what says nothing left out: Electron's shapes and keys at null, false, [] or {}
        let serde_json::Value::Object(mut said) = crate::core::without_nothing(serde_json::Value::Object(crate::core::schema_rewritten(file))) else { unreachable!("an object stays one") };
        // then every top key, empty when none; another key after them as written (the start refuses it)
        file = crate::core::SCHEMA_KEY.iter().map(|key| (key.to_string(), said.shift_remove(*key).unwrap_or_else(|| crate::core::schema_key_empty(key)))).collect();
        file.extend(said);
    }
    // what says nothing left out (the project's schema.json read for what needs it); a route of the project's own: keys that say
    // nothing dropped; on Electron's a key written replaces its value, `false` too
    if matches!(layout, Layout::Routes) {
        // Electron's repo: its api.json is Electron's own, never laid on itself
        if !crate::load::is_electron_root() {
            let schema = std::fs::read_to_string(SCHEMA_FILE).ok().and_then(|text| crate::core::schema(&text).ok()).and_then(|whole| crate::postgres::schema::read(&whole).ok());
            file = crate::core::api_rewritten(file, schema.as_ref());
        }
        let electron = crate::core::api_keys();
        file = file.into_iter().map(|(key, entry)| if electron.contains(&key) { (key, entry) } else { (key, crate::core::without_nothing_keys(entry)) }).collect();
    }
    // a test user's or step's keys that say nothing dropped, and `user` when it holds none
    if matches!(layout, Layout::Tests) {
        for (name, value) in file.iter_mut() {
            match (name.as_str(), value) {
                ("user", serde_json::Value::Object(users)) => users.values_mut().for_each(|user| *user = crate::core::without_nothing_keys(user.take())),
                ("test", serde_json::Value::Object(tests)) => tests.values_mut().filter_map(serde_json::Value::as_array_mut).flatten().for_each(|step| *step = crate::core::without_nothing_keys(step.take())),
                _ => {}
            }
        }
        if file.get("user").is_some_and(crate::core::is_nothing) {
            file.remove("user");
        }
    }
    // settings.json: what is at Electron's default left out
    if matches!(layout, Layout::Settings) {
        file = match without_default(Value::Object(file), &Value::Object(crate::load::settings_default())) {
            Some(Value::Object(file)) => file,
            _ => serde_json::Map::new(),
        };
    }
    if file.is_empty() {
        return Ok("{}\n".to_string());
    }
    let lines: Vec<String> = match layout {
        Layout::Routes => {
            let width = file.keys().map(|key| key_text(key).chars().count()).max().unwrap_or_default();
            file.iter().map(|(key, value)| format!("{INDENT}{:width$} {}", key_text(key), compact(value))).collect()
        }
        Layout::Schema => return Ok(schema_text(&file)),
        Layout::Tests => file.iter().map(|(key, value)| format!("{INDENT}{} {}", key_text(key), tests(value))).collect(),
        Layout::Settings | Layout::ElectronSettings => file.iter().map(|(name, value)| format!("{INDENT}{} {}", key_text(name), settings(value, 1))).collect(),
    };
    Ok(format!("{{\n{}\n}}\n", lines.join(",\n")))
}

fn key_text(key: &str) -> String {
    format!("{}:", Value::from(key))
}

pub fn compact(value: &Value) -> String {
    match value {
        Value::Array(items) => format!("[{}]", items.iter().map(compact).collect::<Vec<_>>().join(", ")),
        Value::Object(map) => format!("{{{}}}", map.iter().map(|(key, value)| format!("{} {}", key_text(key), compact(value))).collect::<Vec<_>>().join(", ")),
        plain => plain.to_string(),
    }
}

// a schema file's object laid out (`electron core <table>` shows one table so)
pub fn schema_text(file: &serde_json::Map<String, Value>) -> String {
    if file.is_empty() {
        return "{}\n".to_string();
    }
    format!("{{\n{}\n}}\n", file.iter().map(|(key, value)| format!("{INDENT}{} {}", key_text(key), schema(value, 1))).collect::<Vec<_>>().join(",\n"))
}

// objects open, lists of objects one item per line
fn schema(value: &Value, depth: usize) -> String {
    let (inner, outer) = (INDENT.repeat(depth + 1), INDENT.repeat(depth));
    match value {
        Value::Object(map) if !map.is_empty() => format!("{{\n{}\n{outer}}}", map.iter().map(|(key, value)| format!("{inner}{} {}", key_text(key), schema(value, depth + 1))).collect::<Vec<_>>().join(",\n")),
        Value::Array(items) if items.iter().any(|item| item.is_object() || item.is_array()) => format!("[\n{}\n{outer}]", items.iter().map(|item| format!("{inner}{}", compact(item))).collect::<Vec<_>>().join(",\n")),
        other => compact(other),
    }
}

// Electron's keys first, in its order, each left out at its default and a group of Electron's left out when empty; the others
// as written. None: nothing left.
fn without_default(written: Value, default: &Value) -> Option<Value> {
    match (written, default) {
        (Value::Object(mut keys), Value::Object(defaults)) => {
            let mut kept: serde_json::Map<String, Value> = defaults.iter().filter_map(|(key, default)| keys.shift_remove(key).and_then(|value| without_default(value, default)).map(|value| (key.clone(), value))).collect();
            kept.extend(keys);
            (!kept.is_empty()).then_some(Value::Object(kept))
        }
        (written, default) => (written != *default).then_some(written),
    }
}

// open down to a group's keys, each inline
fn settings(value: &Value, depth: usize) -> String {
    let (inner, outer) = (INDENT.repeat(depth + 1), INDENT.repeat(depth));
    match value {
        Value::Object(map) if !map.is_empty() && depth < 2 => format!("{{\n{}\n{outer}}}", map.iter().map(|(key, value)| format!("{inner}{} {}", key_text(key), settings(value, depth + 1))).collect::<Vec<_>>().join(",\n")),
        other => compact(other),
    }
}


// one line per user or test, a test's steps one per line
fn tests(value: &Value) -> String {
    let (inner, step) = (INDENT.repeat(2), INDENT.repeat(3));
    match value {
        Value::Object(map) if !map.is_empty() => format!("{{\n{}\n{INDENT}}}", map.iter().map(|(key, value)| format!("{inner}{} {}", key_text(key), match value {
            Value::Array(items) if !items.is_empty() => format!("[\n{}\n{inner}]", items.iter().map(|item| format!("{step}{}", compact(item))).collect::<Vec<_>>().join(",\n")),
            other => compact(other),
        })).collect::<Vec<_>>().join(",\n")),
        other => compact(other),
    }
}

// `electron format [--check]` in cwd: all read and laid out before any write, so a refused file leaves every file unchanged.
// Returns files not in layout (rewritten unless `is_check`), or every problem.
pub fn run(is_check: bool) -> Result<Vec<&'static str>, Vec<String>> {
    let mut problems = Vec::new();
    let mut differ = Vec::new();
    let tests = std::path::Path::new(TESTS_FILE).exists().then_some((TESTS_FILE, Layout::Tests));
    let settings = if crate::load::is_electron_root() { Layout::ElectronSettings } else { Layout::Settings };
    for (name, kind) in FILES.into_iter().chain([(SETTINGS_FILE, settings)]).chain(tests) {
        match std::fs::read_to_string(name) {
            Err(error) => problems.push(format!("{name}: cannot be read ({error})")),
            Ok(text) => match layout(&text, kind) {
                Err(error) => problems.push(format!("{name}: {error}")),
                Ok(laid) if laid != text => differ.push((name, laid)),
                Ok(_) => {}
            },
        }
    }
    if !problems.is_empty() {
        return Err(problems);
    }
    if !is_check {
        for (name, laid) in &differ {
            std::fs::write(name, laid).map_err(|error| vec![format!("{name}: cannot be written ({error})")])?;
        }
    }
    Ok(differ.into_iter().map(|(name, _)| name).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    // idempotent, values and order kept
    fn holds(text: &str, kind: Layout) -> String {
        let laid = layout(text, kind).unwrap();
        assert_eq!(layout(&laid, kind).unwrap(), laid);
        let (before, after): (Value, Value) = (serde_json::from_str(text).unwrap(), serde_json::from_str(&laid).unwrap());
        assert_eq!(serde_json::to_string(&before).unwrap(), serde_json::to_string(&after).unwrap());
        laid
    }

    #[test]
    fn routes_are_one_line_each_with_values_in_one_column() {
        let text = r#"{"GET /b": {"id":1000,"input":{"x":{"in":"query"}}},
            "DELETE /longer/{id}" :{"role" : [2,3], "cache": null, "s": "a \"q\" é"}}"#;
        assert_eq!(layout(text, Layout::Routes).unwrap(), "{\n  \"GET /b\":              {\"id\": 1000, \"input\": {\"x\": {\"in\": \"query\"}}},\n  \"DELETE /longer/{id}\": {\"role\": [2, 3], \"s\": \"a \\\"q\\\" é\"}\n}\n");
        // a project's own route drops what says nothing; on Electron's a key written stays, `false` too
        assert_eq!(holds(r#"{"GET /health": {"is_off": false, "role": null}, "GET /mine": {"id": 1000, "access": {}}}"#, Layout::Routes), "{\n  \"GET /health\": {\"is_off\": false, \"role\": null},\n  \"GET /mine\":   {\"id\": 1000, \"access\": {}}\n}\n");
        assert_eq!(holds(" { } ", Layout::Routes), "{}\n");
    }

    #[test]
    fn schema_objects_open_down_to_lists_of_items_one_per_line() {
        let text = r#"{"extension": ["pg_trgm"], "table": {"t": {"column": [{"name": "id", "default": null, "is_not_null": true}], "primary_key": ["id"], "unique": [], "parent": [{"column": "a", "table": "b"}, {"column": "c", "table": "d"}], "is_update_disabled": false}}, "message": {}, "sql": {"x": "SELECT 1"}}"#;
        let laid = "{\n  \"extension\": [\"pg_trgm\"],\n  \"table\": {\n    \"t\": {\n      \"column\": [\n        {\"name\": \"id\", \"is_not_null\": true}\n      ],\n      \"primary_key\": [\"id\"],\n      \"parent\": [\n        {\"column\": \"a\", \"table\": \"b\"},\n        {\"column\": \"c\", \"table\": \"d\"}\n      ]\n    }\n  },\n  \"sql\": {\n    \"x\": \"SELECT 1\"\n  },\n  \"message\": {}\n}\n";
        assert_eq!(layout(text, Layout::Schema).unwrap(), laid);
        assert_eq!(holds(laid, Layout::Schema), laid);
        // every top key shown in its order, empty when none, a missing one added; another kept after them
        let empty = "{\n  \"extension\": [],\n  \"table\": {},\n  \"sql\": {},\n  \"message\": {}\n}\n";
        assert_eq!(layout(r#"{"message": {}, "extension": []}"#, Layout::Schema).unwrap(), empty);
        assert_eq!(layout("{}", Layout::Schema).unwrap(), empty);
        assert_eq!(layout(r#"{"sql": null, "other": 1}"#, Layout::Schema).unwrap(), empty.replace("{}\n}", "{},\n  \"other\": 1\n}"));
        assert_eq!(holds(empty, Layout::Schema), empty);
    }

    #[test]
    fn tests_are_one_line_per_user_and_per_step() {
        let text = r#"{"user": {"ravi": {"role": 2, "permissions": []}}, "test": {"t": [{"as": null, "call": "GET /health", "query": {}, "body": {"a": []}, "keep": {}}, {"as": "ravi"}], "u": []}}"#;
        assert_eq!(layout(text, Layout::Tests).unwrap(), "{\n  \"user\": {\n    \"ravi\": {\"role\": 2}\n  },\n  \"test\": {\n    \"t\": [\n      {\"call\": \"GET /health\", \"body\": {\"a\": []}},\n      {\"as\": \"ravi\"}\n    ],\n    \"u\": []\n  }\n}\n");
        assert_eq!(layout(r#"{"user": {}, "test": {}}"#, Layout::Tests).unwrap(), "{\n  \"test\": {}\n}\n");
    }

    // Electron's shapes written whole to bare names, `primary_key` ["id"] beside a bare "id" left out; a column of Electron's name
    // in another shape kept
    #[test]
    fn electrons_shapes_are_written_by_name() {
        let whole = r#"{"table": {"task": {"column": [{"name": "id", "datatype": "bigint", "is_not_null": true, "identity": "always"}, {"name": "created_by_id", "datatype": "bigint"}, {"name": "updated_at", "datatype": "timestamptz"}], "primary_key": ["id"], "check": {"task_ok": "true"}}, "code": {"column": [{"name": "id", "datatype": "bigint", "is_not_null": true, "identity": "by_default"}], "primary_key": ["id"]}}}"#;
        let laid = layout(whole, Layout::Schema).unwrap();
        assert_eq!(laid, "{\n  \"extension\": [],\n  \"table\": {\n    \"task\": {\n      \"column\": [\n        \"id\",\n        {\"name\": \"created_by_id\", \"datatype\": \"bigint\"},\n        \"updated_at\"\n      ],\n      \"check\": {\n        \"task_ok\": \"true\"\n      }\n    },\n    \"code\": {\n      \"column\": [\n        {\"name\": \"id\", \"datatype\": \"bigint\", \"is_not_null\": true, \"identity\": \"by_default\"}\n      ],\n      \"primary_key\": [\"id\"]\n    }\n  },\n  \"sql\": {},\n  \"message\": {}\n}\n");
        assert_eq!(layout(&laid, Layout::Schema).unwrap(), laid);
        assert!(crate::core::schema(&laid).is_ok());
    }

    #[test]
    fn settings_are_one_line_per_key_of_a_group_electrons_first_and_defaults_left_out() {
        let laid = layout(r#"{"partner": {"url": "https://x", "is_on": false}, "public": {}, "job": {"sales_sync": {"schedule": "every 15m", "url": "https://x"}, "job_run_cleanup": {"retention_day": 7, "schedule": "daily 02:00"}, "log_api_cleanup": {"retention_day": 30}}, "label": {"task": {"status": {"1": "To do"}}}, "limit": {"title_max": 100, "read_limit_max": 50, "export_row_max": 1000000}, "user": {"signup_role": []}, "server": {"timezone": "UTC", "is_read_only": true}}"#, Layout::Settings).unwrap();
        assert_eq!(layout(&laid, Layout::Settings).unwrap(), laid);
        assert_eq!(laid, "{\n  \"server\": {\n    \"is_read_only\": true\n  },\n  \"limit\": {\n    \"read_limit_max\": 50,\n    \"title_max\": 100\n  },\n  \"label\": {\n    \"task\": {\"status\": {\"1\": \"To do\"}}\n  },\n  \"job\": {\n    \"job_run_cleanup\": {\"retention_day\": 7},\n    \"sales_sync\": {\"schedule\": \"every 15m\", \"url\": \"https://x\"}\n  },\n  \"partner\": {\n    \"url\": \"https://x\",\n    \"is_on\": false\n  }\n}\n");
        assert_eq!(layout(&serde_json::Value::Object(crate::load::settings_default()).to_string(), Layout::Settings).unwrap(), "{}\n");
    }

    #[test]
    fn what_is_not_one_object_is_refused() {
        for text in ["", "[]", "{\"a\": 1,}", r#"{"a": 1, "a": 2}"#] {
            assert!(layout(text, Layout::Routes).is_err(), "{text}");
        }
    }

    // Electron's files, `example/`'s and the guide's examples are in layout: what projects copy cannot drift
    #[test]
    fn electrons_files_and_the_guides_examples_are_in_layout() {
        for ((name, kind), text) in FILES.iter().zip([crate::core::SCHEMA, crate::core::API]) {
            assert!(layout(text, *kind).unwrap() == text, "{name} is not in layout: run `electron format` in the repo's root");
            let example = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("example").join(name)).unwrap();
            assert!(layout(&example, *kind).unwrap() == example, "example/{name} is not in layout: run `electron format` in example/");
        }
        assert!(layout(crate::core::SETTINGS, Layout::ElectronSettings).unwrap() == crate::core::SETTINGS, "{SETTINGS_FILE} is not in layout: run `electron format` in the repo's root");
        let example = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("example").join(TESTS_FILE)).unwrap();
        assert!(layout(&example, Layout::Tests).unwrap() == example, "example/{TESTS_FILE} is not in layout: run `electron format` in example/");
        let guide = crate::guide::text(Some(crate::constant::COMMAND_GUIDE_ALL)).unwrap();
        let blocks: Vec<&str> = guide.split("```json\n").skip(1).map(|block| block.split("```").next().unwrap()).collect();
        let kinds = [Layout::Settings, Layout::Schema, Layout::Schema, Layout::Schema, Layout::Schema, Layout::Schema, Layout::Routes, Layout::Routes, Layout::Routes, Layout::Routes, Layout::Routes, Layout::Routes, Layout::Routes, Layout::Routes, Layout::Routes, Layout::Tests];
        assert_eq!(blocks.len(), kinds.len());
        for (block, kind) in blocks.iter().zip(kinds) {
            assert_eq!(layout(block, kind).unwrap(), *block);
        }
    }
}
