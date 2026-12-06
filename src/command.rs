// The words a program is started with, and how it answers on the command line: as text for a
// person, or with `--json` as one JSON object on stdout for an agent (`electron guide errors`).
// A problem is a line of text wherever it is raised; with `--json` it is sent with what the line
// already says of where it is (file, key, topic), read here from the line's own wording.

use serde_json::{json, Value};

use crate::constant::{COMMAND_CORE, COMMAND_FORMAT, COMMAND_FORMAT_CHECK, COMMAND_GUIDE, COMMAND_JSON, COMMAND_SCHEMA_PLAN, ENV_APP_KEY_PREFIX, ENV_CONSTANT_KEY_PREFIX, ENV_FILE, ENV_KEY_PREFIX, API_FILE, API_METHOD};

// What a start was asked to do.
pub enum Word {
    Serve,
    SchemaPlan,
    Core,
    Guide(Option<String>),
    Format { is_check: bool },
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
        Some(COMMAND_CORE) => (Word::Core, more(COMMAND_CORE, 1, "it takes none")),
        Some(COMMAND_GUIDE) => (Word::Guide(words.get(1).cloned()), more(COMMAND_GUIDE, 2, "it takes one topic at most")),
        Some(COMMAND_FORMAT) => match words.get(1).map(String::as_str) {
            None => (Word::Format { is_check: false }, None),
            Some(COMMAND_FORMAT_CHECK) => (Word::Format { is_check: true }, more(COMMAND_FORMAT, 2, "it takes one word at most")),
            Some(other) => return Err(format!("'{other}' is not a word of '{COMMAND_FORMAT}': none to lay out the four files, or '{COMMAND_FORMAT_CHECK}' to change nothing and fail when one is not in layout")),
        },
        Some(other) => return Err(format!("'{other}' is not a command: start with no word to serve, with '{COMMAND_SCHEMA_PLAN}' to see what a start would change in the database, with '{COMMAND_CORE}' to see what every project inherits, with '{COMMAND_GUIDE}' to read how a project is built, or with '{COMMAND_FORMAT}' to lay out the four JSON files")),
    };
    if let Some(extra) = extra {
        return Err(extra);
    }
    if is_json && matches!(word, Word::Core | Word::Guide(_)) {
        return Err(format!("'{COMMAND_JSON}' is not a word of '{}': its answer is text", words[0]));
    }
    Ok(word)
}

// A line the program says as it goes: on stdout, or on stderr when stdout is kept for the JSON answer.
pub fn say(line: &str) {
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
    if is_json() {
        answer(&refused(&messages.iter().map(|message| Problem::read(message)).collect::<Vec<_>>()));
    } else {
        for message in messages {
            eprintln!("electron: {message}");
        }
    }
    std::process::exit(1)
}

// What a refused command answers with `--json`.
pub fn refused(problems: &[Problem]) -> Value {
    json!({"ok": false, "problems": problems.iter().map(Problem::json).collect::<Vec<_>>()})
}

// One problem with what its line says of its place: the file (`'api.json': ...`, `.env line 3: ...`),
// the key in it (`'GET /x': ...`, `table 'task' ...`, a setting), and the guide's topic (`see
// 'electron guide code'`, else the file's). What is not said is null; the message keeps every
// word but the file and key it starts with.
pub struct Problem {
    pub file: Option<String>,
    pub key: Option<String>,
    pub message: String,
    pub topic: Option<String>,
}

const TOPIC_POINTER: &str = "see 'electron guide ";
const KEY_TABLE: &str = "table '";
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
        let topic = match line.split_once(TOPIC_POINTER).and_then(|(_, after)| after.split_once('\'')) {
            Some((topic, _)) => Some(topic.to_string()),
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

    // what a problem line says of its place becomes its fields, and no word is lost
    #[test]
    fn a_problem_line_is_read_into_its_place() {
        assert_eq!(read("'api.json': 'GET /x': input must be an object of the values a caller may send ({} for none)"), json!({"file": "api.json", "key": "GET /x", "message": "input must be an object of the values a caller may send ({} for none)", "topic": "routes"}));
        assert_eq!(read("'api.json': 'GET /x': code 'y' is not a route of this program (see 'electron guide code')"), json!({"file": "api.json", "key": "GET /x", "message": "code 'y' is not a route of this program (see 'electron guide code')", "topic": "code"}));
        assert_eq!(read("'schema.json': table 'task' has no column"), json!({"file": "schema.json", "key": "task", "message": "table 'task' has no column", "topic": "schema"}));
        assert_eq!(read("'access.json': unknown key 'x'"), json!({"file": "access.json", "key": null, "message": "unknown key 'x'", "topic": "access"}));
        assert_eq!(read("missing key 'config_postgres_url'"), json!({"file": ".env", "key": "config_postgres_url", "message": "missing key 'config_postgres_url'", "topic": "settings"}));
        assert_eq!(read("'constant_read_limit_max' must be a whole number from 1 to 10000 (rows), got '0'"), json!({"file": ".env", "key": "constant_read_limit_max", "message": "'constant_read_limit_max' must be a whole number from 1 to 10000 (rows), got '0'", "topic": "settings"}));
        assert_eq!(read(".env line 3: expected key=value"), json!({"file": ".env", "key": null, "message": "line 3: expected key=value", "topic": "settings"}));
        assert_eq!(read("'sql/old.sql' is used by no route"), json!({"file": "sql/old.sql", "key": null, "message": "'sql/old.sql' is used by no route", "topic": "sql"}));
        assert_eq!(read("meta.json: not a valid JSON object: EOF while parsing"), json!({"file": "meta.json", "key": null, "message": "not a valid JSON object: EOF while parsing", "topic": "meta"}));
        assert_eq!(read("'GET /x': code 'y' is not registered"), json!({"file": "api.json", "key": "GET /x", "message": "code 'y' is not registered", "topic": "routes"}));
        assert_eq!(read("postgres cannot be reached: refused"), json!({"file": null, "key": null, "message": "postgres cannot be reached: refused", "topic": null}));
    }
}
