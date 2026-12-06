// `electron format`: the three JSON files of the folder rewritten in the one layout every project
// and Electron's own root use, values and key order as written, so a diff shows what changed and
// nothing else. Never checked at start: a difference of whitespace must not stop a server.
//
// The layout, by file (two spaces per level, `", "` and `": "` inside a line, a newline at the end,
// `{}` and `[]` when empty):
// - `api.json`: one line per route, its whole entry on that line (`access` too); the values start
//   in one column, after the longest key.
// - `schema.json`: every object one key per line, down to the lists; a list of objects one item per
//   line, a list of plain values on its key's line.
// - `meta.json`: one line per key, `label` one line per table.
// - `tests.json` (`electron guide test`), laid out too when the folder has one: one line per user,
//   one line per step of each test.

use serde_json::Value;

use crate::constant::{API_FILE, META_FILE, META_KEY_LABEL, SCHEMA_FILE, TESTS_FILE};

const INDENT: &str = "  ";

#[derive(Clone, Copy)]
pub enum Layout {
    Routes,
    Schema,
    Meta,
    Tests,
}

// the three files, in the order they are read at start
pub const FILES: [(&str, Layout); 3] = [(SCHEMA_FILE, Layout::Schema), (META_FILE, Layout::Meta), (API_FILE, Layout::Routes)];

// A file's text in its layout; refused when it is not a JSON object or writes a key twice in one
// object (laid out, the first would be lost without a word).
pub fn layout(text: &str, layout: Layout) -> Result<String, String> {
    let file = crate::core::written(text, "JSON object").map_err(|errors| errors.join("; "))?;
    if file.is_empty() {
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
    };
    Ok(format!("{{\n{}\n}}\n", lines.join(",\n")))
}

// `"key":`, as the key is written in JSON
fn key_text(key: &str) -> String {
    format!("{}:", Value::from(key))
}

// a value on one line
pub fn compact(value: &Value) -> String {
    match value {
        Value::Array(items) => format!("[{}]", items.iter().map(compact).collect::<Vec<_>>().join(", ")),
        Value::Object(map) => format!("{{{}}}", map.iter().map(|(key, value)| format!("{} {}", key_text(key), compact(value))).collect::<Vec<_>>().join(", ")),
        plain => plain.to_string(),
    }
}

// a value of `schema.json` at a depth: objects open, lists of objects one item per line
fn schema(value: &Value, depth: usize) -> String {
    let (inner, outer) = (INDENT.repeat(depth + 1), INDENT.repeat(depth));
    match value {
        Value::Object(map) if !map.is_empty() => format!("{{\n{}\n{outer}}}", map.iter().map(|(key, value)| format!("{inner}{} {}", key_text(key), schema(value, depth + 1))).collect::<Vec<_>>().join(",\n")),
        Value::Array(items) if items.iter().any(|item| item.is_object() || item.is_array()) => format!("[\n{}\n{outer}]", items.iter().map(|item| format!("{inner}{}", compact(item))).collect::<Vec<_>>().join(",\n")),
        other => compact(other),
    }
}

// `label` of `meta.json`: one line per table
fn meta_label(value: &Value) -> String {
    match value {
        Value::Object(map) if !map.is_empty() => format!("{{\n{}\n{INDENT}}}", map.iter().map(|(key, value)| format!("{INDENT}{INDENT}{} {}", key_text(key), compact(value))).collect::<Vec<_>>().join(",\n")),
        other => compact(other),
    }
}

// a key of `tests.json`: one line per user or test, a test's steps one per line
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

// `electron format [--check]` in the current folder: every file read and laid out before any is
// written, so a refused file leaves all three as they were. Answers the files not in layout
// (rewritten unless `is_check`), or every problem.
pub fn run(is_check: bool) -> Result<Vec<&'static str>, Vec<String>> {
    let mut problems = Vec::new();
    let mut differ = Vec::new();
    let tests = std::path::Path::new(TESTS_FILE).exists().then_some((TESTS_FILE, Layout::Tests));
    for (name, kind) in FILES.into_iter().chain(tests) {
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

    // laid out once is laid out for good, and the values and their order are what was written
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

    // what is not one JSON object, or writes a key twice, is refused rather than laid out
    #[test]
    fn what_is_not_one_object_is_refused() {
        for text in ["", "[]", "{\"a\": 1,}", r#"{"a": 1, "a": 2}"#] {
            assert!(layout(text, Layout::Routes).is_err(), "{text}");
        }
    }

    // Electron's own three files, `example/`'s and the guide's examples (each a whole file) are in
    // layout: what every project reads and copies cannot drift from it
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
        let kinds = [Layout::Schema, Layout::Schema, Layout::Meta, Layout::Routes, Layout::Routes, Layout::Routes, Layout::Routes, Layout::Tests];
        assert_eq!(blocks.len(), kinds.len());
        for (block, kind) in blocks.iter().zip(kinds) {
            assert_eq!(layout(block, kind).unwrap(), *block);
        }
    }
}
