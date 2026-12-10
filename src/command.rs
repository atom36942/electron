// Command words and CLI output: text, or `--json` = one JSON object on stdout for an agent (`electron guide errors`).
// Problems are text lines everywhere; `--json` adds the place (file, key, topic) parsed here from the line's wording.

use serde_json::{json, Value};

use crate::constant::{ACCESS_KEY, COMMAND_CORE, COMMAND_FORMAT, COMMAND_FORMAT_CHECK, COMMAND_GUIDE, COMMAND_JSON, COMMAND_NEW, COMMAND_NEW_POSTGRES_URL, COMMAND_PGWEB, COMMAND_PGWEB_PORT, COMMAND_SCHEMA_PLAN, COMMAND_TEST, APP_KEY_PREFIX, ENV_FILE, ENV_KEY_PREFIX, SETTINGS_FILE, API_FILE, API_METHOD};

pub enum Word {
    Serve,
    SchemaPlan,
    Core(Option<String>),
    Guide(Option<String>),
    Format { is_check: bool },
    Test,
    New { folder: String, postgres_url: Option<String> },
    Pgweb { port: Option<u16> },
}

// `--json` dropped (it may stand anywhere)
fn words() -> Vec<String> {
    std::env::args().skip(1).filter(|word| word != COMMAND_JSON).collect()
}

pub fn is_json() -> bool {
    std::env::args().skip(1).any(|word| word == COMMAND_JSON)
}

// each command takes exactly the words it names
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
            Some(other) => return Err(format!("'{other}' is not a word of '{COMMAND_FORMAT}': none to lay out the JSON files, or '{COMMAND_FORMAT_CHECK}' to change nothing and fail when one is not in layout")),
        },
        Some(COMMAND_TEST) => (Word::Test, more(COMMAND_TEST, 1, "it takes none")),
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
        Some(COMMAND_PGWEB) => {
            let usage = format!("'{COMMAND_PGWEB}' takes nothing, or '{COMMAND_PGWEB_PORT} <port>' (1 to 65535) to listen on that port");
            match words.get(1).map(String::as_str) {
                None => (Word::Pgweb { port: None }, None),
                Some(COMMAND_PGWEB_PORT) => match words.get(2).and_then(|port| port.parse::<u16>().ok()).filter(|port| *port > 0) {
                    Some(port) => (Word::Pgweb { port: Some(port) }, more(COMMAND_PGWEB, 3, &usage)),
                    None => return Err(usage),
                },
                Some(_) => return Err(usage),
            }
        }
        Some(other) => return Err(format!("'{other}' is not a command: start with no word to serve, with '{COMMAND_SCHEMA_PLAN}' to see what a start would change in the database, with '{COMMAND_CORE}' to see what every project inherits, with '{COMMAND_GUIDE}' to read how a project is built, with '{COMMAND_FORMAT}' to lay out the JSON files, with '{COMMAND_TEST}' to run the project's tests.json, with '{COMMAND_NEW} <folder>' to make a project, or with '{COMMAND_PGWEB}' to browse a database in a page on this machine")),
    };
    if let Some(extra) = extra {
        return Err(extra);
    }
    if is_json && matches!(word, Word::Core(_) | Word::Guide(_) | Word::Pgweb { .. }) {
        return Err(format!("'{COMMAND_JSON}' is not a word of '{}': its answer is text", words[0]));
    }
    Ok(word)
}

// no word: Electron's files, its labels and its routes' and jobs' statements whole; `routes`: one line per route (key, id, who, work, `off`); a route key: its entry (with `access`) and statement; a table: it and each naming route's `access`
pub fn core(word: Option<&str>) -> Result<String, String> {
    use crate::constant::{ROUTE_FOLDER, SCHEMA_FILE};
    use crate::core::{API, JOB_STATEMENT, LABEL, SCHEMA, STATEMENT};
    use crate::format::compact;
    let version = env!("CARGO_PKG_VERSION");
    let object = |text: &str| -> serde_json::Map<String, Value> { serde_json::from_str(text).unwrap_or_default() };
    let api = object(API);
    let table = object(SCHEMA).get("table").and_then(Value::as_object).cloned().unwrap_or_default();
    let line = |key: &str, value: &Value| format!("{}: {}", Value::from(key), compact(value));
    let Some(word) = word else {
        let mut parts: Vec<String> = [(SCHEMA_FILE, SCHEMA), (API_FILE, API)].iter().map(|(name, text)| format!("# {name}: what Electron {version} holds, which every project inherits\n{}\n", text.trim_end())).collect();
        parts.push(format!("# {SETTINGS_FILE}: every setting of Electron's at its default, which a key a project leaves out holds\n{}\n", crate::core::SETTINGS.trim_end()));
        parts.push(format!("# {SETTINGS_FILE} label: Electron's words for its codes, which a project's label is laid on\n{}\n", compact(&serde_json::from_str(LABEL).unwrap_or_default())));
        parts.extend(STATEMENT.iter().map(|(name, text)| format!("# {ROUTE_FOLDER}/{name}.sql: the statement of the route of Electron's whose {API_FILE} entry names it\n{}\n", text.trim_end())));
        parts.extend(JOB_STATEMENT.iter().map(|(name, text)| format!("# {ROUTE_FOLDER}/{name}.sql: the statement of Electron's job whose {SETTINGS_FILE} entry names it\n{}\n", text.trim_end())));
        return Ok(parts.join("\n"));
    };
    if word == CORE_ROUTES {
        return Ok(api.iter().map(|(key, entry)| {
            let who = match (entry["is_public"].as_bool(), entry["role"].as_array(), entry["is_permission"].as_bool()) {
                (Some(true), _, _) => "public".to_string(),
                (_, None, Some(true)) => "permission".to_string(),
                (_, None, _) => "token".to_string(),
                (_, Some(role), is_permission) => format!("role:{}{}", role.iter().map(Value::to_string).collect::<Vec<_>>().join(","), if is_permission == Some(true) { "+permission" } else { "" }),
            };
            let work = if entry["sql"].is_string() { "sql" } else { "code" };
            let off = if entry["is_off"] == Value::Bool(true) { " off" } else { "" };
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
        let laid = crate::format::schema_text(&[(word.to_string(), columns.clone())].into_iter().collect());
        let mut parts = vec![format!("# {SCHEMA_FILE}: table {word}\n{}", laid.trim_end())];
        let reach: Vec<String> = api.iter().filter_map(|(key, entry)| entry.get(ACCESS_KEY).and_then(|rule| rule.get(word)).map(|rule| line(key, &json!({ACCESS_KEY: {word: rule}})))).collect();
        parts.push(format!("# {API_FILE}: the routes whose {ACCESS_KEY} reaches it ({})\n{}", reach.len(), reach.join("\n")));
        return Ok(parts.join("\n").trim_end().to_string());
    }
    Err(format!("'{word}' is no word of '{COMMAND_CORE}': '{CORE_ROUTES}' (one line per route), a route's key in quotes (\"GET /my/profile\"), or a table ({})", table.keys().cloned().collect::<Vec<_>>().join(", ")))
}

const CORE_ROUTES: &str = "routes";

// on stderr always (keeps stdout for `--json`): running version and where a project's rules are. Not for `guide` (its output is the guide)
pub fn introduce() {
    if words().first().is_some_and(|word| word == COMMAND_GUIDE) {
        return;
    }
    eprintln!("electron {}: this project's rules are in 'electron {COMMAND_GUIDE}'", env!("CARGO_PKG_VERSION"));
}

// stdout, or stderr when stdout is kept for JSON; silent under `electron test` (its output is its results)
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

pub fn answer(value: &Value) {
    println!("{value}");
}

// one per line (`--json`: one object), then exit
pub fn stop(messages: &[String]) -> ! {
    stop_with(messages, STOP_EXIT_CODE)
}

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

const STOP_EXIT_CODE: i32 = 1;

pub fn refused(problems: &[Problem]) -> Value {
    json!({"ok": false, "problems": problems.iter().map(Problem::json).collect::<Vec<_>>()})
}

// file (`'api.json': ...`, `.env line 3: ...`), key (`'GET /x': ...`, `table 'task' ...`, a setting), guide topic (`see 'electron guide code'`, `access`, else the file's). Unsaid: null; message keeps every word but the leading file and key
pub struct Problem {
    pub file: Option<String>,
    pub key: Option<String>,
    pub message: String,
    pub topic: Option<String>,
}

const TOPIC_POINTER: &str = "see 'electron guide ";
const KEY_TABLE: &str = "table '";
// said after the route key (`access.rs`)
const KEY_ACCESS: &str = "'access': ";
// setting problems name no file, only the key
const SETTING_WORDING: [&str; 5] = ["missing key '", "unknown key '", "key '", "missing group '", "unknown group '"];

impl Problem {
    pub fn read(line: &str) -> Problem {
        let mut rest = line;
        let mut file = None;
        // file first, quoted or not, then `: ` (or ` ` for `.env line 3`)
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
        let is_settings = file.as_deref().is_none_or(|file| [ENV_FILE, SETTINGS_FILE].contains(&file));
        // setting: named after a wording (`missing key '…'`), or quoted first
        let quoted = SETTING_WORDING.iter().find_map(|wording| rest.strip_prefix(wording)).or_else(|| rest.strip_prefix('\'').filter(|word| word.split_once('\'').is_some_and(|(word, _)| is_setting(word))));
        if let Some((setting, _)) = quoted.filter(|_| is_settings).and_then(|word| word.split_once('\'')) {
            // unnamed: `.env` for a flat key (a secret), settings.json for a path
            file.get_or_insert_with(|| setting_file(setting).to_string());
            key = Some(setting.to_string());
        } else if file.is_none() {
            // a setting named before its problem (`'job_x': 'hourly' is no schedule`), or a route problem found after reading (work made ready)
            file = match key.as_deref() {
                Some(named) if is_setting(named) => Some(setting_file(named).to_string()),
                Some(named) if is_route(named) => Some(API_FILE.to_string()),
                _ => None,
            };
        }
        // an entry's `access` is its own topic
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

fn setting_file(key: &str) -> &'static str {
    if key.contains('.') { SETTINGS_FILE } else { ENV_FILE }
}

fn is_setting(key: &str) -> bool {
    [ENV_KEY_PREFIX, APP_KEY_PREFIX].iter().any(|prefix| key.starts_with(prefix)) || key.split_once('.').is_some_and(|(group, _)| crate::load::GROUP.contains(&group))
}

fn is_route(key: &str) -> bool {
    key.split_once(' ').is_some_and(|(method, path)| API_METHOD.contains(&method) && path.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &str) -> Value {
        Problem::read(line).json()
    }

    #[test]
    fn core_answers_one_route_one_table_or_the_index() {
        let index = core(Some(CORE_ROUTES)).unwrap();
        assert_eq!(index.lines().count(), serde_json::from_str::<serde_json::Map<String, Value>>(crate::core::API).unwrap().len());
        assert!(index.lines().any(|line| line == "GET /health 2 public code") && index.lines().any(|line| line == "GET /my/profile 9 token code") && index.lines().any(|line| line == "GET /public/user-read 20 public code off") && index.lines().any(|line| line == "POST /my/message-send 35 token sql off"), "{index}");
        assert!(index.lines().any(|line| line.starts_with("PUT /admin/user-update ") && line.ends_with(" permission code")), "{index}");
        let route = core(Some("POST /my/logout")).unwrap();
        assert!(route.starts_with("# api.json\n\"POST /my/logout\": {\"id\": 61,") && !route.contains("\"access\"") && !route.contains("# sql/"), "{route}");
        let route = core(Some("POST /my/message-send")).unwrap();
        assert!(route.starts_with("# api.json\n\"POST /my/message-send\": {\"id\": 35,") && route.contains("\"is_one_row\": true, \"input\": {") && route.contains("\n# sql/my_message_send.sql\n-- POST /my/message-send"), "{route}");
        assert!(core(Some("GET /my/profile")).unwrap().lines().nth(1).is_some_and(|line| line.starts_with(r#""GET /my/profile": {"id": 9,"#) && line.ends_with(r#", "access": {"users": {"blocked_column": ["password", "session"]}}}"#)));
        let table = core(Some("users")).unwrap();
        assert!(table.starts_with("# schema.json: table users\n{\n  \"users\": {") && table.contains("\n# api.json: the routes whose access reaches it (5)\n\"GET /private/user-read\": {\"access\": {\"users\": "), "{table}");
        assert_eq!(core(Some("nope")).unwrap_err(), "'nope' is no word of 'core': 'routes' (one line per route), a route's key in quotes (\"GET /my/profile\"), or a table (users, log_api, job_run, log_change, message, test)");
        assert!(core(None).unwrap().starts_with("# schema.json: what Electron "));
    }

    // place becomes fields, no word lost
    #[test]
    fn a_problem_line_is_read_into_its_place() {
        assert_eq!(read("'api.json': 'GET /x': input must be an object of the values a caller may send ({} for none)"), json!({"file": "api.json", "key": "GET /x", "message": "input must be an object of the values a caller may send ({} for none)", "topic": "routes"}));
        assert_eq!(read("'api.json': 'GET /x': code 'y' is not a route of this program (see 'electron guide code')"), json!({"file": "api.json", "key": "GET /x", "message": "code 'y' is not a route of this program (see 'electron guide code')", "topic": "code"}));
        assert_eq!(read("'schema.json': table 'task' has no column"), json!({"file": "schema.json", "key": "task", "message": "table 'task' has no column", "topic": "schema"}));
        assert_eq!(read("'api.json': 'GET /my/profile': 'access': table 'users' has no column 'x'"), json!({"file": "api.json", "key": "GET /my/profile", "message": "'access': table 'users' has no column 'x'", "topic": "access"}));
        assert_eq!(read(".env: missing key 'config_postgres_url'"), json!({"file": ".env", "key": "config_postgres_url", "message": "missing key 'config_postgres_url'", "topic": "settings"}));
        assert_eq!(read("'config_token_secret_key' must be at least 32 characters, got 5"), json!({"file": ".env", "key": "config_token_secret_key", "message": "'config_token_secret_key' must be at least 32 characters, got 5", "topic": "settings"}));
        assert_eq!(read("'limit.read_limit_max' must be a whole number from 1 to 10000 (rows), got 0"), json!({"file": "settings.json", "key": "limit.read_limit_max", "message": "'limit.read_limit_max' must be a whole number from 1 to 10000 (rows), got 0", "topic": "settings"}));
        assert_eq!(read("settings.json: unknown key 'limit.read_limit_mx': limit holds"), json!({"file": "settings.json", "key": "limit.read_limit_mx", "message": "unknown key 'limit.read_limit_mx': limit holds", "topic": "settings"}));
        assert_eq!(read("'job.sales_sync.schedule': 'hourly' is no schedule"), json!({"file": "settings.json", "key": "job.sales_sync.schedule", "message": "'hourly' is no schedule", "topic": "settings"}));
        assert_eq!(read("settings.json: missing key 'partner.url'"), json!({"file": "settings.json", "key": "partner.url", "message": "missing key 'partner.url'", "topic": "settings"}));
        assert_eq!(read("'label.task.status': the table has no such column"), json!({"file": "settings.json", "key": "label.task.status", "message": "the table has no such column", "topic": "settings"}));
        assert_eq!(read(".env: unknown key 'app_other': a secret"), json!({"file": ".env", "key": "app_other", "message": "unknown key 'app_other': a secret", "topic": "settings"}));
        assert_eq!(read(".env line 3: expected key=value"), json!({"file": ".env", "key": null, "message": "line 3: expected key=value", "topic": "settings"}));
        assert_eq!(read("'sql/old.sql' is used by no route"), json!({"file": "sql/old.sql", "key": null, "message": "'sql/old.sql' is used by no route", "topic": "sql"}));
        assert_eq!(read("'GET /x': code 'y' is not registered"), json!({"file": "api.json", "key": "GET /x", "message": "code 'y' is not registered", "topic": "routes"}));
        assert_eq!(read("postgres cannot be reached: refused"), json!({"file": null, "key": null, "message": "postgres cannot be reached: refused", "topic": null}));
    }
}
