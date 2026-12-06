// `electron format`: rewrites the project's JSON files in the one layout (values and key order kept) so diffs show only changes.
// Never checked at start: whitespace must not stop a server.
// Layout: two-space indent, `", "` and `": "` inline, trailing newline, `{}`/`[]` when empty.
// - `api.json`: one line per route (entry whole, `access` too), values aligned after the longest key.
// - `schema.json`: objects one key per line down to lists; list of objects one item per line, plain lists inline.
// - `meta.json`: one line per key, `label` one per table.
// - `tests.json` (`electron guide test`), if present: one line per user, one per test step.
// - `settings.json`: its groups in order, one key per line inside each; Electron's keys first in their order, a missing one added at
//   its default; then the rest as written (the start refuses what is unknown).

use serde_json::Value;

use crate::constant::{API_FILE, META_FILE, META_KEY_LABEL, SCHEMA_FILE, SETTINGS_FILE, TESTS_FILE};

const INDENT: &str = "  ";

#[derive(Clone, Copy)]
pub enum Layout {
    Routes,
    Schema,
    Meta,
    Tests,
    Settings,
}

// in start read order
pub const FILES: [(&str, Layout); 3] = [(SCHEMA_FILE, Layout::Schema), (META_FILE, Layout::Meta), (API_FILE, Layout::Routes)];

// Refused if not a JSON object or a key repeats in one object (layout would silently drop the first).
pub fn layout(text: &str, layout: Layout) -> Result<String, String> {
    let file = crate::core::written(text, "JSON object").map_err(|errors| errors.join("; "))?;
    if file.is_empty() && !matches!(layout, Layout::Settings) {
        return Ok("{}\n".to_string());
    }
    let lines: Vec<String> = match layout {
        Layout::Routes => {
            let width = file.keys().map(|key| key_text(key).chars().count()).max().unwrap_or_default();
            file.iter().map(|(key, value)| format!("{INDENT}{:width$} {}", key_text(key), compact(value))).collect()
        }
        Layout::Schema => file.iter().map(|(key, value)| format!("{INDENT}{} {}", key_text(key), schema(value, 1))).collect(),
        Layout::Meta => file.iter().map(|(key, value)| format!("{INDENT}{} {}", key_text(key), if key == META_KEY_LABEL { meta_label(value) } else { compact(value) })).collect(),
        Layout::Tests => file.iter().map(|(key, value)| format!("{INDENT}{} {}", key_text(key), tests(value))).collect(),
        Layout::Settings => {
            let electron = crate::load::settings_default(None);
            let groups = electron.iter().map(|(name, default)| (name, settings_group(file.get(name), default))).chain(file.iter().filter(|(name, _)| !electron.contains_key(*name)).map(|(name, value)| (name, value.clone())));
            groups.map(|(name, value)| format!("{INDENT}{} {}", key_text(name), match &value {
                Value::Object(keys) if !keys.is_empty() => format!("{{\n{}\n{INDENT}}}", keys.iter().map(|(key, value)| format!("{INDENT}{INDENT}{} {}", key_text(key), compact(value))).collect::<Vec<_>>().join(",\n")),
                other => compact(other),
            })).collect()
        }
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

// objects open, lists of objects one item per line
fn schema(value: &Value, depth: usize) -> String {
    let (inner, outer) = (INDENT.repeat(depth + 1), INDENT.repeat(depth));
    match value {
        Value::Object(map) if !map.is_empty() => format!("{{\n{}\n{outer}}}", map.iter().map(|(key, value)| format!("{inner}{} {}", key_text(key), schema(value, depth + 1))).collect::<Vec<_>>().join(",\n")),
        Value::Array(items) if items.iter().any(|item| item.is_object() || item.is_array()) => format!("[\n{}\n{outer}]", items.iter().map(|item| format!("{inner}{}", compact(item))).collect::<Vec<_>>().join(",\n")),
        other => compact(other),
    }
}

// Electron's keys of a group first (written, or the default), then the group's others as written; a group not an object stays as written
fn settings_group(written: Option<&Value>, default: &Value) -> Value {
    match (written, default) {
        (None, default) => default.clone(),
        (Some(Value::Object(keys)), Value::Object(defaults)) => {
            let mut group: serde_json::Map<String, Value> = defaults.iter().map(|(key, default)| (key.clone(), keys.get(key).unwrap_or(default).clone())).collect();
            group.extend(keys.iter().filter(|(key, _)| !defaults.contains_key(*key)).map(|(key, value)| (key.clone(), value.clone())));
            Value::Object(group)
        }
        (Some(other), _) => other.clone(),
    }
}

fn meta_label(value: &Value) -> String {
    match value {
        Value::Object(map) if !map.is_empty() => format!("{{\n{}\n{INDENT}}}", map.iter().map(|(key, value)| format!("{INDENT}{INDENT}{} {}", key_text(key), compact(value))).collect::<Vec<_>>().join(",\n")),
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
    for (name, kind) in FILES.into_iter().chain([(SETTINGS_FILE, Layout::Settings)]).chain(tests) {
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
        assert_eq!(holds(text, Layout::Routes), "{\n  \"GET /b\":              {\"id\": 1000, \"input\": {\"x\": {\"in\": \"query\"}}},\n  \"DELETE /longer/{id}\": {\"role\": [2, 3], \"cache\": null, \"s\": \"a \\\"q\\\" é\"}\n}\n");
        assert_eq!(holds(" { } ", Layout::Routes), "{}\n");
    }

    #[test]
    fn schema_objects_open_down_to_lists_of_items_one_per_line() {
        let text = r#"{"extension": ["pg_trgm"], "table": {"t": {"column": [{"name": "id", "default": null}], "primary_key": ["id"], "unique": [], "parent": [{"column": "a", "table": "b"}, {"column": "c", "table": "d"}], "is_update_disabled": false}}, "extend": {}, "sql": {"x": "SELECT 1"}}"#;
        let laid = "{\n  \"extension\": [\"pg_trgm\"],\n  \"table\": {\n    \"t\": {\n      \"column\": [\n        {\"name\": \"id\", \"default\": null}\n      ],\n      \"primary_key\": [\"id\"],\n      \"unique\": [],\n      \"parent\": [\n        {\"column\": \"a\", \"table\": \"b\"},\n        {\"column\": \"c\", \"table\": \"d\"}\n      ],\n      \"is_update_disabled\": false\n    }\n  },\n  \"extend\": {},\n  \"sql\": {\n    \"x\": \"SELECT 1\"\n  }\n}\n";
        assert_eq!(holds(text, Layout::Schema), laid);
    }

    #[test]
    fn meta_is_one_line_per_key_and_per_table_of_labels() {
        let text = r#"{"label": {"task": {"status": {"1": "To do", "2": "Done"}}, "users": {"role": {"2": "Member"}}}, "limit": {"title": 100.5}, "country": ["India"]}"#;
        assert_eq!(holds(text, Layout::Meta), "{\n  \"label\": {\n    \"task\": {\"status\": {\"1\": \"To do\", \"2\": \"Done\"}},\n    \"users\": {\"role\": {\"2\": \"Member\"}}\n  },\n  \"limit\": {\"title\": 100.5},\n  \"country\": [\"India\"]\n}\n");
        assert_eq!(holds(r#"{"label": {}}"#, Layout::Meta), "{\n  \"label\": {}\n}\n");
    }

    #[test]
    fn tests_are_one_line_per_user_and_per_step() {
        let text = r#"{"user": {"ravi": {"role": 2, "permissions": []}}, "test": {"t": [{"as": null, "call": "GET /health"}, {"as": "ravi"}], "u": []}}"#;
        assert_eq!(holds(text, Layout::Tests), "{\n  \"user\": {\n    \"ravi\": {\"role\": 2, \"permissions\": []}\n  },\n  \"test\": {\n    \"t\": [\n      {\"as\": null, \"call\": \"GET /health\"},\n      {\"as\": \"ravi\"}\n    ],\n    \"u\": []\n  }\n}\n");
    }

    #[test]
    fn settings_are_groups_with_one_key_per_line_electrons_first_and_missing_ones_added() {
        let laid = layout(r#"{"app": {"region": "south"}, "limit": {"read_limit_max": 50}, "server": {"is_read_only": true}, "schedule": {"sales_sync": "every 15m"}}"#, Layout::Settings).unwrap();
        assert_eq!(layout(&laid, Layout::Settings).unwrap(), laid);
        assert!(laid.starts_with("{\n  \"server\": {\n    \"is_behind_proxy\": false,\n    \"cors_origin\": [],\n    \"is_read_only\": true,\n    \"root_page\": null,\n    \"timezone\": \"UTC\",\n"), "{laid}");
        assert!(laid.contains("    \"read_limit_max\": 50,\n") && laid.contains("  \"user\": {\n    \"signup_role\": [],\n"), "{laid}");
        assert!(laid.ends_with("  \"schedule\": {\n    \"log_api_cleanup\": \"daily 02:00\",\n    \"job_run_cleanup\": \"daily 02:00\",\n    \"sales_sync\": \"every 15m\"\n  },\n  \"app\": {\n    \"region\": \"south\"\n  }\n}\n"), "{laid}");
        assert_eq!(layout("{}", Layout::Settings).unwrap(), layout(&serde_json::Value::Object(crate::load::settings_default(None)).to_string(), Layout::Settings).unwrap());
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
        for ((name, kind), text) in FILES.iter().zip([crate::core::SCHEMA, crate::core::META, crate::core::API]) {
            assert!(layout(text, *kind).unwrap() == text, "{name} is not in layout: run `electron format` in the repo's root");
            let example = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("example").join(name)).unwrap();
            assert!(layout(&example, *kind).unwrap() == example, "example/{name} is not in layout: run `electron format` in example/");
        }
        let example = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("example").join(TESTS_FILE)).unwrap();
        assert!(layout(&example, Layout::Tests).unwrap() == example, "example/{TESTS_FILE} is not in layout: run `electron format` in example/");
        let guide = crate::guide::text(Some(crate::constant::COMMAND_GUIDE_ALL)).unwrap();
        let blocks: Vec<&str> = guide.split("```json\n").skip(1).map(|block| block.split("```").next().unwrap()).collect();
        let kinds = [Layout::Settings, Layout::Schema, Layout::Schema, Layout::Meta, Layout::Routes, Layout::Routes, Layout::Routes, Layout::Routes, Layout::Tests];
        assert_eq!(blocks.len(), kinds.len());
        for (block, kind) in blocks.iter().zip(kinds) {
            assert_eq!(layout(block, kind).unwrap(), *block);
        }
    }
}
