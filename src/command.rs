// The words a program is started with, and how it answers on the command line: as text for a
// person, or with `--json` as one JSON object on stdout for an agent (`electron guide errors`).
// A problem is a line of text wherever it is raised; with `--json` it is sent with what the line
// already says of where it is (file, key, topic), read here from the line's own wording.

use serde_json::{json, Value};

use crate::constant::{ACCESS_KEY, COMMAND_CORE, COMMAND_FORMAT, COMMAND_FORMAT_CHECK, COMMAND_GUIDE, COMMAND_JSON, COMMAND_MIGRATE, COMMAND_NEW, COMMAND_NEW_POSTGRES_URL, COMMAND_SCHEMA_PLAN, COMMAND_TEST, ENV_APP_KEY_PREFIX, ENV_CONSTANT_KEY_PREFIX, ENV_FILE, ENV_KEY_PREFIX, API_FILE, API_METHOD};

// What a start was asked to do.
pub enum Word {
    Serve,
    SchemaPlan,
    Core(Option<String>),
    Guide(Option<String>),
    Format { is_check: bool },
    Test,
    New { folder: String, postgres_url: Option<String> },
    Migrate,
}

// The words after the program's name, `--json` left out (it may stand anywhere).
fn words() -> Vec<String> {
    std::env::args().skip(1).filter(|word| word != COMMAND_JSON).collect()
}

// Whether the answer is one JSON object on stdout.
pub fn is_json() -> bool {
    std::env::args().skip(1).any(|word| word == COMMAND_JSON)
}

// The words read, or why they are refused. Each command takes exactly the words it names.
pub fn read() -> Result<Word, String> {
    let words = words();
    let is_json = is_json();
    let more = |command: &str, at: usize, what: &str| words.get(at).map(|other| format!("'{other}' is not a word of '{command}': {what}"));
    let (word, extra) = match words.first().map(String::as_str) {
        None => (Word::Serve, None),
        Some(COMMAND_SCHEMA_PLAN) => (Word::SchemaPlan, more(COMMAND_SCHEMA_PLAN, 1, "it takes none")),
        Some(COMMAND_CORE) => (Word::Core(words.get(1).cloned()), more(COMMAND_CORE, 2, "it takes one word at most (a route's key in quotes)")),
        Some(COMMAND_GUIDE) => (Word::Guide(words.get(1).cloned()), more(COMMAND_GUIDE, 2, "it takes one topic at most")),
        Some(COMMAND_FORMAT) => match words.get(1).map(String::as_str) {
            None => (Word::Format { is_check: false }, None),
            Some(COMMAND_FORMAT_CHECK) => (Word::Format { is_check: true }, more(COMMAND_FORMAT, 2, "it takes one word at most")),
            Some(other) => return Err(format!("'{other}' is not a word of '{COMMAND_FORMAT}': none to lay out the three files, or '{COMMAND_FORMAT_CHECK}' to change nothing and fail when one is not in layout")),
        },
        Some(COMMAND_TEST) => (Word::Test, more(COMMAND_TEST, 1, "it takes none")),
        Some(COMMAND_MIGRATE) => (Word::Migrate, more(COMMAND_MIGRATE, 1, "it takes none")),
        Some(COMMAND_NEW) => {
            let usage = format!("'{COMMAND_NEW}' takes a new folder, then '{COMMAND_NEW_POSTGRES_URL} <url>' when the database is not the local one named after the folder");
            let Some(folder) = words.get(1).filter(|folder| !folder.starts_with('-')) else { return Err(usage) };
            match words.get(2).map(String::as_str) {
                None => (Word::New { folder: folder.clone(), postgres_url: None }, None),
                Some(COMMAND_NEW_POSTGRES_URL) => match words.get(3) {
                    Some(url) => (Word::New { folder: folder.clone(), postgres_url: Some(url.clone()) }, more(COMMAND_NEW, 4, &usage)),
                    None => return Err(usage),
                },
                Some(_) => (Word::New { folder: folder.clone(), postgres_url: None }, more(COMMAND_NEW, 2, &usage)),
            }
        }
        Some(other) => return Err(format!("'{other}' is not a command: start with no word to serve, with '{COMMAND_SCHEMA_PLAN}' to see what a start would change in the database, with '{COMMAND_CORE}' to see what every project inherits, with '{COMMAND_GUIDE}' to read how a project is built, with '{COMMAND_FORMAT}' to lay out the three JSON files, with '{COMMAND_TEST}' to run the project's tests.json, with '{COMMAND_NEW} <folder>' to make a project, or with '{COMMAND_MIGRATE}' to move a folder's access.json into its api.json")),
    };
    if let Some(extra) = extra {
        return Err(extra);
    }
    if is_json && matches!(word, Word::Core(_) | Word::Guide(_)) {
        return Err(format!("'{COMMAND_JSON}' is not a word of '{}': its answer is text", words[0]));
    }
    Ok(word)
}

// What `electron core` prints: with no word, Electron's three files and statements whole; with
// `routes`, one line per route (key, id, who may call, its work, `off` when switched off); with a
// route's key, its entry (its `access` in it) and its statement; with a table's name, the table and
// the `access` of each route that names it. Or why the word is none of these.
pub fn core(word: Option<&str>) -> Result<String, String> {
    use crate::constant::{META_FILE, ROUTE_FOLDER, SCHEMA_FILE};
    use crate::core::{API, META, SCHEMA, STATEMENT};
    use crate::format::compact;
    let version = env!("CARGO_PKG_VERSION");
    let object = |text: &str| -> serde_json::Map<String, Value> { serde_json::from_str(text).unwrap_or_default() };
    let api = object(API);
    let table = object(SCHEMA).get("table").and_then(Value::as_object).cloned().unwrap_or_default();
    let line = |key: &str, value: &Value| format!("{}: {}", Value::from(key), compact(value));
    let Some(word) = word else {
        let mut parts: Vec<String> = [(SCHEMA_FILE, SCHEMA), (API_FILE, API), (META_FILE, META)].iter().map(|(name, text)| format!("# {name}: what Electron {version} holds, which every project inherits\n{}\n", text.trim_end())).collect();
        // and the statements of its routes in SQL, each under the name its entry gives as `sql`
        parts.extend(STATEMENT.iter().map(|(name, text)| format!("# {name}.sql: the statement of the route of Electron's whose entry names it\n{}\n", text.trim_end())));
        return Ok(parts.join("\n"));
    };
    if word == CORE_ROUTES {
        return Ok(api.iter().map(|(key, entry)| {
            let who = match (entry["is_token"].as_bool(), entry["role"].as_array(), entry["is_permission"].as_bool()) {
                (Some(false), _, _) => "public".to_string(),
                (_, None, Some(true)) => "permission".to_string(),
                (_, None, _) => "token".to_string(),
                (_, Some(role), is_permission) => format!("role:{}{}", role.iter().map(Value::to_string).collect::<Vec<_>>().join(","), if is_permission == Some(true) { "+permission" } else { "" }),
            };
            let work = if entry["sql"].is_string() { "sql" } else { "code" };
            let off = if entry["is_active"] == Value::Bool(false) { " off" } else { "" };
            format!("{key} {} {who} {work}{off}", entry["id"])
        }).collect::<Vec<_>>().join("\n"));
    }
    if let Some(entry) = api.get(word) {
        let mut parts = vec![format!("# {API_FILE}\n{}", line(word, entry))];
        if let Some((name, text)) = entry["sql"].as_str().and_then(|name| STATEMENT.iter().find(|(packed, _)| *packed == name)) {
            parts.push(format!("# {ROUTE_FOLDER}/{name}.sql\n{}", text.trim_end()));
        }
        return Ok(parts.join("\n"));
    }
    if let Some(columns) = table.get(word) {
        let laid = crate::format::layout(&json!({word: columns}).to_string(), crate::format::Layout::Schema).unwrap_or_default();
        let mut parts = vec![format!("# {SCHEMA_FILE}: table {word}\n{}", laid.trim_end())];
        let reach: Vec<String> = api.iter().filter_map(|(key, entry)| entry.get(ACCESS_KEY).and_then(|rule| rule.get(word)).map(|rule| line(key, &json!({ACCESS_KEY: {word: rule}})))).collect();
        parts.push(format!("# {API_FILE}: the routes whose {ACCESS_KEY} reaches it ({})\n{}", reach.len(), reach.join("\n")));
        return Ok(parts.join("\n").trim_end().to_string());
    }
    Err(format!("'{word}' is no word of '{COMMAND_CORE}': '{CORE_ROUTES}' (one line per route), a route's key in quotes (\"GET /my/profile\"), or a table ({})", table.keys().cloned().collect::<Vec<_>>().join(", ")))
}

const CORE_ROUTES: &str = "routes";

// A line the program says as it goes: on stdout, or on stderr when stdout is kept for the JSON
// answer; never under `electron test`, whose output is its results.
pub fn say(line: &str) {
    if words().first().is_some_and(|word| word == COMMAND_TEST) {
        return;
    }
    if is_json() {
        eprintln!("electron: {line}");
    } else {
        println!("electron: {line}");
    }
}

// The JSON answer, printed on stdout as one line.
pub fn answer(value: &Value) {
    println!("{value}");
}

// Prints every problem, one per line (with `--json`, one object), and ends the process.
pub fn stop(messages: &[String]) -> ! {
    stop_with(messages, STOP_EXIT_CODE)
}

// The same, ending with this exit code.
pub fn stop_with(messages: &[String], code: i32) -> ! {
    if is_json() {
        answer(&refused(&messages.iter().map(|message| Problem::read(message)).collect::<Vec<_>>()));
    } else {
        for message in messages {
            eprintln!("electron: {message}");
        }
    }
    std::process::exit(code)
}

// what a refused command ends with
const STOP_EXIT_CODE: i32 = 1;

// What a refused command answers with `--json`.
pub fn refused(problems: &[Problem]) -> Value {
    json!({"ok": false, "problems": problems.iter().map(Problem::json).collect::<Vec<_>>()})
}

// One problem with what its line says of its place: the file (`'api.json': ...`, `.env line 3: ...`),
// the key in it (`'GET /x': ...`, `table 'task' ...`, a setting), and the guide's topic (`see
// 'electron guide code'`, an entry's `access`, else the file's). What is not said is null; the message keeps every
// word but the file and key it starts with.
pub struct Problem {
    pub file: Option<String>,
    pub key: Option<String>,
    pub message: String,
    pub topic: Option<String>,
}

const TOPIC_POINTER: &str = "see 'electron guide ";
const KEY_TABLE: &str = "table '";
// a problem of an entry's `access` (`access.rs`), said after the route's key
const KEY_ACCESS: &str = "'access': ";
// a setting's problem said without its file: by the key it names
const SETTING_WORDING: [&str; 3] = ["missing key '", "unknown key '", "key '"];

impl Problem {
    pub fn read(line: &str) -> Problem {
        let mut rest = line;
        let mut file = None;
        // a file first, quoted or not, followed by `: ` (or by ` ` for `.env line 3`)
        let (first, after) = match rest.strip_prefix('\'') {
            Some(quoted) => quoted.split_once('\'').unwrap_or(("", rest)),
            None => rest.find([' ', ':']).map(|at| (&rest[..at], &rest[at..])).unwrap_or(("", rest)),
        };
        if crate::guide::file_topic(first).is_some() {
            file = Some(first.to_string());
            if let Some(after) = after.strip_prefix(": ").or_else(|| after.strip_prefix(' ').filter(|_| first == ENV_FILE)) {
                rest = after;
            }
        }
        let mut key = None;
        if let Some((quoted, after)) = rest.strip_prefix('\'').and_then(|quoted| quoted.split_once("': ")) {
            if !quoted.contains('\'') {
                key = Some(quoted.to_string());
                rest = after;
            }
        } else if let Some(table) = rest.strip_prefix(KEY_TABLE).and_then(|table| table.split_once('\'')) {
            key = Some(table.0.to_string());
        }
        if file.is_none() {
            // a setting: its key named first, or the first quoted word one of the setting prefixes
            let quoted = SETTING_WORDING.iter().find_map(|wording| rest.strip_prefix(wording)).or_else(|| rest.strip_prefix('\'').filter(|word| [ENV_KEY_PREFIX, ENV_CONSTANT_KEY_PREFIX, ENV_APP_KEY_PREFIX].iter().any(|prefix| word.starts_with(prefix))));
            if let Some((setting, _)) = quoted.and_then(|word| word.split_once('\'')) {
                file = Some(ENV_FILE.to_string());
                key = Some(setting.to_string());
            } else if key.as_deref().is_some_and(is_route) {
                // a route's problem found after its file was read (its work made ready)
                file = Some(API_FILE.to_string());
            }
        }
        // an entry's `access` is a topic of its own within its file
        let topic = match line.split_once(TOPIC_POINTER).and_then(|(_, after)| after.split_once('\'')) {
            Some((topic, _)) => Some(topic.to_string()),
            None if rest.starts_with(KEY_ACCESS) => Some(ACCESS_KEY.to_string()),
            None => file.as_deref().and_then(crate::guide::file_topic).map(str::to_string),
        };
        Problem { file, key, message: rest.to_string(), topic }
    }

    pub fn json(&self) -> Value {
        json!({"file": self.file, "key": self.key, "message": self.message, "topic": self.topic})
    }
}

// `METHOD /path`, as an entry's key is written
fn is_route(key: &str) -> bool {
    key.split_once(' ').is_some_and(|(method, path)| API_METHOD.contains(&method) && path.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &str) -> Value {
        Problem::read(line).json()
    }

    // `electron core <word>`: an index of the routes, one route, one table, or the kinds of word
    #[test]
    fn core_answers_one_route_one_table_or_the_index() {
        let index = core(Some(CORE_ROUTES)).unwrap();
        assert_eq!(index.lines().count(), serde_json::from_str::<serde_json::Map<String, Value>>(crate::core::API).unwrap().len());
        assert!(index.lines().any(|line| line == "GET /health 2 public code") && index.lines().any(|line| line == "GET /my/profile 9 token code") && index.lines().any(|line| line == "GET /public/user-read 20 public code off"), "{index}");
        assert!(index.lines().any(|line| line.starts_with("PUT /admin/user-update ") && line.ends_with(" permission code")), "{index}");
        let route = core(Some("POST /my/message-send")).unwrap();
        assert!(route.starts_with("# api.json\n\"POST /my/message-send\": {\"id\": 35,") && route.contains("\"is_one_row\": true, \"access\": null}") && route.contains("\n# sql/my_message_send.sql\n-- POST /my/message-send"), "{route}");
        assert!(core(Some("GET /my/profile")).unwrap().lines().nth(1).is_some_and(|line| line.starts_with(r#""GET /my/profile": {"id": 9,"#) && line.ends_with(r#", "access": {"users": {"blocked_column": ["password"]}}}"#)));
        let table = core(Some("users")).unwrap();
        assert!(table.starts_with("# schema.json: table users\n{\n  \"users\": {") && table.contains("\n# api.json: the routes whose access reaches it (5)\n\"GET /private/user-read\": {\"access\": {\"users\": "), "{table}");
        assert_eq!(core(Some("nope")).unwrap_err(), "'nope' is no word of 'core': 'routes' (one line per route), a route's key in quotes (\"GET /my/profile\"), or a table (users, log_api, message, test)");
        assert!(core(None).unwrap().starts_with("# schema.json: what Electron "));
    }

    // what a problem line says of its place becomes its fields, and no word is lost
    #[test]
    fn a_problem_line_is_read_into_its_place() {
        assert_eq!(read("'api.json': 'GET /x': input must be an object of the values a caller may send ({} for none)"), json!({"file": "api.json", "key": "GET /x", "message": "input must be an object of the values a caller may send ({} for none)", "topic": "routes"}));
        assert_eq!(read("'api.json': 'GET /x': code 'y' is not a route of this program (see 'electron guide code')"), json!({"file": "api.json", "key": "GET /x", "message": "code 'y' is not a route of this program (see 'electron guide code')", "topic": "code"}));
        assert_eq!(read("'schema.json': table 'task' has no column"), json!({"file": "schema.json", "key": "task", "message": "table 'task' has no column", "topic": "schema"}));
        assert_eq!(read("'api.json': 'GET /my/profile': 'access': table 'users' has no column 'x'"), json!({"file": "api.json", "key": "GET /my/profile", "message": "'access': table 'users' has no column 'x'", "topic": "access"}));
        assert_eq!(read("this folder holds access.json, which is no longer read: run 'electron migrate' to move it (see 'electron guide access')"), json!({"file": null, "key": null, "message": "this folder holds access.json, which is no longer read: run 'electron migrate' to move it (see 'electron guide access')", "topic": "access"}));
        assert_eq!(read("missing key 'config_postgres_url'"), json!({"file": ".env", "key": "config_postgres_url", "message": "missing key 'config_postgres_url'", "topic": "settings"}));
        assert_eq!(read("'constant_read_limit_max' must be a whole number from 1 to 10000 (rows), got '0'"), json!({"file": ".env", "key": "constant_read_limit_max", "message": "'constant_read_limit_max' must be a whole number from 1 to 10000 (rows), got '0'", "topic": "settings"}));
        assert_eq!(read(".env line 3: expected key=value"), json!({"file": ".env", "key": null, "message": "line 3: expected key=value", "topic": "settings"}));
        assert_eq!(read("'sql/old.sql' is used by no route"), json!({"file": "sql/old.sql", "key": null, "message": "'sql/old.sql' is used by no route", "topic": "sql"}));
        assert_eq!(read("meta.json: not a valid JSON object: EOF while parsing"), json!({"file": "meta.json", "key": null, "message": "not a valid JSON object: EOF while parsing", "topic": "meta"}));
        assert_eq!(read("'GET /x': code 'y' is not registered"), json!({"file": "api.json", "key": "GET /x", "message": "code 'y' is not registered", "topic": "routes"}));
        assert_eq!(read("postgres cannot be reached: refused"), json!({"file": null, "key": null, "message": "postgres cannot be reached: refused", "topic": null}));
    }
}
