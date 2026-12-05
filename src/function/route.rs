// A project's own routes. A route is an entry of the project's `api.json` whose key is not a
// route of Electron's. Its work is one of two things, and the entry says which: `sql` names a
// file of the folder `sql` beside the four files (`"sql": "task_summary"` is
// `sql/task_summary.sql`), one statement that answers rows; `code` names a function the project's
// own program registered (`electron::Project::route`). `input` names the values a caller may
// send, what each is and whether it must be sent; `is_one_row` says whether an SQL route answers
// the first row or the list.
//
// Where a value comes from follows from the route's key: a name in braces in the path
// (`/task/{id}/close`) from the path; any other from the query string on a GET or DELETE route
// and from a JSON body on a POST or PUT route. One input may be a file (datatype ROUTE_FILE): the
// body is then its bytes as sent, and every other value comes from the query string.
//
// A statement names its values: `:status` is the value sent (null when it is not), `:caller` the
// caller's id and `:role` their role (null on a route without a token).
//
// Like every route it is checked by its entry (token, role, rate limit, log, cache) before it
// runs. The work is the project's, as `schema.json`'s `sql` is: Electron does not look at what it
// reaches, so what a caller may see is decided in it (`WHERE created_by_id = :caller`).
// Every statement is prepared at start, so one Postgres does not take stops the start, named.

use std::collections::HashMap;
use std::sync::Arc;

use axum::body::Bytes;
use axum::http::{Method, StatusCode};
use deadpool_postgres::Pool;
use serde_json::{Map, Value};
use tokio_postgres::types::{ToSql, Type};

use crate::constant::{POSTGRES_DATATYPE, ROUTE_CALLER, ROUTE_FILE, ROUTE_FOLDER, ROUTE_ID_MIN, ROUTE_PATH_TAKEN, ROUTE_ROLE, ROUTE_SQL_BYTES_MAX};
use crate::function::encode::{Style, Writer};
use crate::project::{Call, Handler};
use crate::router::input::Kind;
use crate::router::middleware::{Entry, User};
use crate::router::response::{ok_raw, Failure};
use crate::App;

const METHOD: [&str; 4] = ["GET", "POST", "PUT", "DELETE"];
const INPUT_KEY: [&str; 2] = ["datatype", "is_required"];

// Where a value of a route comes from.
#[derive(Clone, Copy, PartialEq)]
pub enum Place {
    Path,
    Query,
    Body,
    File,
}

// One value a caller may send.
pub struct Taken {
    pub name: String,
    pub datatype: String,
    pub is_required: bool,
    pub place: Place,
}

// What a route does, as its entry says it.
pub enum Work {
    Sql { file: String, is_one_row: bool },
    Code(String),
}

// A route as `api.json` writes it.
pub struct Written {
    pub key: String,
    pub entry: Entry,
    input: Vec<Taken>,
    pub work: Work,
}

// A route ready to answer.
pub struct Route {
    pub key: String,
    pub method: Method,
    pub path: String,
    pub input: Vec<Taken>,
    work: Ready,
}

enum Ready {
    // the statement with `$1`, `$2` where the names were, the name each stands for in order, and
    // what each is sent as (a file as bytes, any other as text)
    Sql { statement: String, name: Vec<String>, kind: Vec<Type>, is_one_row: bool },
    Code(Handler),
}

// What a request's body is read as: a file's bytes on a route that takes one, text on any other.
pub enum Body {
    Text(String),
    File(Bytes),
}

// A value as it was sent: text from the path or the query string, JSON from a body.
enum Given {
    Text(String),
    Json(Value),
}

fn name_is_valid(name: &str) -> bool {
    name.starts_with(|letter: char| letter.is_ascii_lowercase()) && name.chars().all(|letter| letter.is_ascii_lowercase() || letter.is_ascii_digit() || letter == '_')
}

// The name of a path part that is a value (`{id}`).
fn path_value(part: &str) -> Option<&str> {
    part.strip_prefix('{')?.strip_suffix('}')
}

// The entry of a key that is not a route of Electron's: every problem of it, named.
pub fn written(key: &str, entry: Entry) -> Result<Written, Vec<String>> {
    let mut errors = Vec::new();
    let (method, path) = key.split_once(' ').unwrap_or_default();
    let part_is_valid = |part: &str| match path_value(part) {
        Some(name) => name_is_valid(name),
        None => !part.is_empty() && part.chars().all(|letter| letter.is_ascii_lowercase() || letter.is_ascii_digit() || letter == '-' || letter == '_'),
    };
    if !METHOD.contains(&method) || path.len() < 2 || !path.strip_prefix('/').is_some_and(|rest| rest.split('/').all(part_is_valid)) {
        errors.push(format!("'{key}': a route of the project's own is {}, a space and a path whose parts between its / are lowercase letters, digits, - and _, or the name of a value in braces ({{id}})", METHOD.join(", ")));
    }
    if ROUTE_PATH_TAKEN.iter().any(|taken| path.starts_with(taken)) {
        errors.push(format!("'{key}': a path under {} is Electron's", ROUTE_PATH_TAKEN.join(" or ")));
    }
    if entry.id < ROUTE_ID_MIN {
        errors.push(format!("'{key}': id must be {ROUTE_ID_MIN} or more (the ones below are Electron's)"));
    }
    // the work: one statement or one function, never both and never neither
    let work = match (&entry.sql, &entry.code) {
        (Some(file), None) => {
            if !name_is_valid(file) {
                errors.push(format!("'{key}': sql names a file of the folder '{ROUTE_FOLDER}' without its ending, in lowercase letters, digits and _ (\"task_summary\" is {ROUTE_FOLDER}/task_summary.sql)"));
            }
            if entry.is_one_row.is_none() {
                errors.push(format!("'{key}': is_one_row must be true or false on a route in SQL"));
            }
            Some(Work::Sql { file: file.clone(), is_one_row: entry.is_one_row.unwrap_or_default() })
        }
        (None, Some(name)) => {
            if !name_is_valid(name) {
                errors.push(format!("'{key}': code names a route of the project's program, in lowercase letters, digits and _ (\"report_import\")"));
            }
            if entry.is_one_row.is_some() {
                errors.push(format!("'{key}': is_one_row must be null on a route in code (it says how an SQL route answers)"));
            }
            Some(Work::Code(name.clone()))
        }
        (Some(_), Some(_)) => {
            errors.push(format!("'{key}': sql and code are both written: a route's work is one of them, and the other is null"));
            None
        }
        (None, None) => {
            errors.push(format!("'{key}': is not a route of Electron's, so it is the project's own and needs its work: sql (a file of the folder '{ROUTE_FOLDER}') or code (a route of the project's program)"));
            None
        }
    };
    // the values: a name in the path comes from the path; a file is the body; any other comes
    // from the query string, or from a JSON body on a POST or PUT route that takes no file
    let in_path: Vec<&str> = path.split('/').filter_map(path_value).collect();
    let mut input = Vec::new();
    match &entry.input {
        None => errors.push(format!("'{key}': input must be an object of the values a caller may send ({{}} for none)")),
        Some(given) => {
            let has_file = given.values().any(|value| value.get(INPUT_KEY[0]).and_then(Value::as_str) == Some(ROUTE_FILE));
            let elsewhere = if method == "GET" || method == "DELETE" || has_file { Place::Query } else { Place::Body };
            for (name, value) in given {
                let datatype = value.get(INPUT_KEY[0]).and_then(Value::as_str).filter(|datatype| POSTGRES_DATATYPE.contains(datatype) || *datatype == ROUTE_FILE);
                let is_required = value.get(INPUT_KEY[1]).and_then(Value::as_bool);
                let is_whole = value.as_object().is_some_and(|object| object.len() == INPUT_KEY.len());
                let (Some(datatype), Some(is_required), true, true) = (datatype, is_required, is_whole, name_is_valid(name) && name != ROUTE_CALLER && name != ROUTE_ROLE) else {
                    errors.push(format!("'{key}': input '{name}' must be a name in lowercase letters, digits and _ (not {ROUTE_CALLER} or {ROUTE_ROLE}, which Electron gives) with {{\"datatype\": one of the datatypes of schema.json or \"{ROUTE_FILE}\", \"is_required\": true or false}}"));
                    continue;
                };
                let place = if in_path.contains(&name.as_str()) {
                    Place::Path
                } else if datatype == ROUTE_FILE {
                    Place::File
                } else {
                    elsewhere
                };
                if place == Place::Path && (datatype == ROUTE_FILE || !is_required) {
                    errors.push(format!("'{key}': input '{name}' comes from the path, so it is always sent: is_required must be true, and it is no file"));
                }
                input.push(Taken { name: name.clone(), datatype: datatype.to_string(), is_required, place });
            }
            if input.iter().filter(|taken| taken.place == Place::File).count() > 1 {
                errors.push(format!("'{key}': at most one input is a file (it is the whole body)"));
            }
            if has_file && method != "POST" && method != "PUT" {
                errors.push(format!("'{key}': a file is the body of a POST or PUT route"));
            }
            for (position, name) in in_path.iter().enumerate() {
                if !given.contains_key(*name) {
                    errors.push(format!("'{key}': the path's '{{{name}}}' is not in the route's input"));
                }
                if in_path[..position].contains(name) {
                    errors.push(format!("'{key}': the path names '{{{name}}}' twice"));
                }
            }
        }
    }
    match work {
        Some(work) if errors.is_empty() => Ok(Written { key: key.to_string(), entry, input, work }),
        _ => Err(errors),
    }
}

// What holds between the routes, and between them and the program: every problem, named. Two
// paths that differ only in how they name a value (`/task/{id}`, `/task/{task}`) are one path to
// the server, written two ways. And the closed loop of the code: every `code` an entry names is a
// route the program registered, and every route registered is named by exactly one entry.
pub fn together(written: &[Written], registered: &[String]) -> Vec<String> {
    let mut errors = Vec::new();
    let path = |route: &Written| route.key.split_once(' ').map_or(String::new(), |(_, path)| path.to_string());
    let shape = |path: &str| path.split('/').map(|part| if path_value(part).is_some() { "{}" } else { part }).collect::<Vec<_>>().join("/");
    for (position, route) in written.iter().enumerate() {
        if let Some(other) = written[..position].iter().find(|other| path(other) != path(route) && shape(&path(other)) == shape(&path(route))) {
            errors.push(format!("'{}': its path is the path of '{}' with its values named differently: write the same path the same way", route.key, other.key));
        }
        let Work::Code(name) = &route.work else { continue };
        if !registered.contains(name) {
            errors.push(format!("'{}': code '{name}' is not a route of this program: a project with routes in code is started by its own program, which names each with .route(\"{name}\", ...) (see GUIDE.md, A route in code)", route.key));
        }
        if let Some(other) = written[..position].iter().find(|other| matches!(&other.work, Work::Code(earlier) if earlier == name)) {
            errors.push(format!("'{}': code '{name}' is already the work of '{}': one entry names it", route.key, other.key));
        }
    }
    for name in registered {
        if !written.iter().any(|route| matches!(&route.work, Work::Code(named) if named == name)) {
            errors.push(format!("code route '{name}' is registered by the program (.route) and no entry of api.json names it: a route is served only with its entry"));
        }
    }
    errors
}

// The statement with `$1`, `$2` where its names were, each said to be what it is (`$1::smallint`;
// a file is `bytea`), and the names in that order. A name is `:` and a word, outside a text, a
// quoted name and a comment; `::` is Postgres's own and stays.
fn numbered(sql: &str, input: &[Taken]) -> Result<(String, Vec<String>), String> {
    let text: Vec<char> = sql.chars().collect();
    let (mut out, mut name, mut at) = (String::with_capacity(sql.len() + 32), Vec::<String>::new(), 0);
    // what closes the part that started at `at`, copied as it is
    let copy_until = |at: usize, end: &[char]| (at + 1..text.len()).find(|position| text[*position..].starts_with(end)).map_or(text.len(), |position| position + end.len());
    while at < text.len() {
        let (letter, next) = (text[at], text.get(at + 1).copied());
        let end = match (letter, next) {
            ('\'', _) => copy_until(at, &['\'']),
            ('"', _) => copy_until(at, &['"']),
            ('-', Some('-')) => copy_until(at, &['\n']),
            ('/', Some('*')) => copy_until(at + 1, &['*', '/']),
            (':', Some(':')) => at + 2,
            ('$', Some(digit)) if digit.is_ascii_digit() => return Err("a value is written by its name (:status), never $1".to_string()),
            ('$', _) => {
                // $tag$ ... $tag$: a text, as a function's body is written
                match (at + 1..text.len()).find(|position| !(text[*position].is_ascii_alphanumeric() || text[*position] == '_')) {
                    Some(close) if text[close] == '$' => copy_until(close, &text[at..=close]),
                    _ => at + 1,
                }
            }
            (':', Some(first)) if first.is_ascii_lowercase() => {
                let close = (at + 1..text.len()).find(|position| !(text[*position].is_ascii_lowercase() || text[*position].is_ascii_digit() || text[*position] == '_')).unwrap_or(text.len());
                let word: String = text[at + 1..close].iter().collect();
                let datatype = match word.as_str() {
                    ROUTE_CALLER => "bigint",
                    ROUTE_ROLE => "smallint",
                    _ => match input.iter().find(|taken| taken.name == word) {
                        Some(taken) if taken.place == Place::File => FILE_DATATYPE,
                        Some(taken) => taken.datatype.as_str(),
                        None => return Err(format!(":{word} is not in the route's input (and is not :{ROUTE_CALLER} or :{ROUTE_ROLE})")),
                    },
                };
                let position = name.iter().position(|known| *known == word).unwrap_or_else(|| {
                    name.push(word);
                    name.len() - 1
                });
                out.push_str(&format!("(${}::{datatype})", position + 1));
                at = close;
                continue;
            }
            _ => at + 1,
        };
        out.extend(&text[at..end.min(text.len())]);
        at = end;
    }
    Ok((out.trim().trim_end_matches(|letter: char| letter == ';' || letter.is_whitespace()).to_string(), name))
}

// what a file is to a statement
const FILE_DATATYPE: &str = "bytea";

// The statements of the folder that no route names: each stops the start, named. A file left
// behind by a route that was removed or renamed would be read as a part of the project, and is
// none. Only the `.sql` files of the folder itself; a name that starts with a dot is the system's.
pub fn unused(folder: &std::path::Path, written: &[Written]) -> Vec<String> {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        // a project without routes in SQL has no folder
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => return vec![format!("'{ROUTE_FOLDER}' cannot be read: {error}")],
    };
    let mut names: Vec<String> = entries.filter_map(Result::ok).filter(|entry| entry.path().is_file()).filter_map(|entry| entry.file_name().into_string().ok()).filter(|name| !name.starts_with('.')).collect();
    names.sort();
    let is_named = |name: &str| written.iter().any(|route| matches!(&route.work, Work::Sql { file, .. } if file == name));
    names.iter().filter_map(|name| name.strip_suffix(".sql")).filter(|name| !is_named(name)).map(|name| format!("'{ROUTE_FOLDER}/{name}.sql' is used by no route: remove it, or name it in a route's 'sql' in api.json")).collect()
}

// Each route is made ready: a statement's file is read and the statement prepared, so a wrong
// one stops the start; a route in code takes its function from the ones the program registered.
pub async fn prepare(pool: &Pool, written: Vec<Written>, mut registered: HashMap<String, Handler>) -> Result<Vec<Route>, Vec<String>> {
    if written.is_empty() {
        return Ok(Vec::new());
    }
    let client = pool.get().await.map_err(|error| vec![format!("postgres cannot be reached: {error}")])?;
    let (mut routes, mut errors) = (Vec::new(), Vec::new());
    for Written { key, entry, input, work } in written {
        let (method, path) = key.split_once(' ').unwrap_or_default();
        let (method, path) = (method.parse().unwrap_or(Method::GET), path.to_string());
        let (sql, is_one_row) = match work {
            Work::Sql { file, is_one_row } => (file, is_one_row),
            Work::Code(name) => {
                match registered.remove(&name) {
                    Some(handler) => routes.push(Route { key, method, path, input, work: Ready::Code(handler) }),
                    None => errors.push(format!("'{key}': code '{name}' is not a route of this program")),
                }
                continue;
            }
        };
        let file = format!("{ROUTE_FOLDER}/{sql}.sql");
        let text = match std::fs::read_to_string(&file) {
            Ok(text) if text.len() <= ROUTE_SQL_BYTES_MAX => text,
            Ok(text) => {
                errors.push(format!("'{file}' is {} bytes: a statement is {ROUTE_SQL_BYTES_MAX} at most", text.len()));
                continue;
            }
            Err(error) => {
                errors.push(format!("'{key}': '{file}' cannot be read: {error}"));
                continue;
            }
        };
        let (statement, name) = match numbered(&text, &input) {
            Ok(numbered) => numbered,
            Err(error) => {
                errors.push(format!("'{file}': {error}"));
                continue;
            }
        };
        // who calls is known only with a token, and an answer made for one caller is not another's
        if name.iter().any(|name| name == ROUTE_CALLER || name == ROUTE_ROLE) {
            if !entry.is_token {
                errors.push(format!("'{key}': '{file}' uses :{ROUTE_CALLER} or :{ROUTE_ROLE}, which only a token gives: is_token must be true"));
                continue;
            }
            if entry.cache.as_ref().is_some_and(|cache| !cache.is_per_user) {
                errors.push(format!("'{key}': '{file}' uses :{ROUTE_CALLER} or :{ROUTE_ROLE}, so cache is_per_user must be true (one caller would be answered another's rows)"));
                continue;
            }
        }
        let kind: Vec<Type> = name.iter().map(|name| if input.iter().any(|taken| taken.name == *name && taken.place == Place::File) { Type::BYTEA } else { Type::TEXT }).collect();
        match client.prepare_typed(&statement, &kind).await {
            Ok(prepared) if prepared.columns().is_empty() => errors.push(format!("'{file}': the statement must answer rows (a SELECT, or a write with RETURNING)")),
            Ok(prepared) if Writer::new(prepared.columns(), Style::Api).is_none() => errors.push(format!("'{file}': a column it answers has a datatype Electron does not write as JSON: say what it is (::text, ::jsonb)")),
            Ok(_) => routes.push(Route { key, method, path, input, work: Ready::Sql { statement, name, kind, is_one_row } }),
            Err(error) => errors.push(format!("'{file}': {}", error.as_db_error().map_or_else(|| error.to_string(), |database| database.message().to_string()))),
        }
    }
    if errors.is_empty() { Ok(routes) } else { Err(errors) }
}

// What `sent` answers: the values by their name, and the file.
type Sent = (Vec<(String, Given)>, Option<Bytes>);

// What a caller sent, by its name: each path value, then what the query string holds (a GET or
// DELETE route, and one that takes a file) or the JSON body (any other), and the file. A key the
// route does not take there, one sent twice and a required one not sent are refused.
fn sent(route: &Route, path: Vec<(String, String)>, pairs: Vec<(String, String)>, body: Body) -> Result<Sent, Failure> {
    let refuse = |message: String| Failure::new(StatusCode::BAD_REQUEST, message);
    let (text, file) = match body {
        Body::Text(text) => (text, None),
        Body::File(bytes) => (String::new(), Some(bytes).filter(|bytes| !bytes.is_empty())),
    };
    let is_query = route.method == Method::GET || route.method == Method::DELETE || route.input.iter().any(|taken| taken.place == Place::File);
    let mut given: Vec<(String, Given)> = if is_query {
        pairs.into_iter().map(|(name, value)| (name, Given::Text(value))).collect()
    } else {
        match serde_json::from_str::<Value>(if text.trim().is_empty() { "{}" } else { &text }) {
            Ok(Value::Object(given)) => given.into_iter().filter(|(_, value)| !value.is_null()).map(|(name, value)| (name, Given::Json(value))).collect(),
            _ => return Err(refuse("the body must be a JSON object".to_string())),
        }
    };
    let known: Vec<&str> = route.input.iter().filter(|taken| taken.place == Place::Query || taken.place == Place::Body).map(|taken| taken.name.as_str()).collect();
    for (position, (name, _)) in given.iter().enumerate() {
        if !known.contains(&name.as_str()) {
            return Err(refuse(format!("unknown key '{name}': {}", if known.is_empty() { "the route takes none".to_string() } else { format!("only {} are accepted", known.join(", ")) })));
        }
        if given[..position].iter().any(|(earlier, _)| earlier == name) {
            return Err(refuse(format!("key '{name}' is sent twice")));
        }
    }
    given.extend(path.into_iter().map(|(name, value)| (name, Given::Text(value))));
    let missing: Vec<String> = route
        .input
        .iter()
        .filter(|taken| taken.is_required && if taken.place == Place::File { file.is_none() } else { !given.iter().any(|(name, _)| *name == taken.name) })
        .map(|taken| format!("'{}' is required", taken.name))
        .collect();
    if missing.is_empty() { Ok((given, file)) } else { Err(refuse(missing.join("; "))) }
}

// A JSON list as Postgres reads a list (`{"a","b"}`): its values are texts, numbers, true, false
// or null. Nothing else is a list of values.
fn list_text(value: &Value) -> Option<String> {
    let mut out = String::from("{");
    for (position, item) in value.as_array()?.iter().enumerate() {
        if position > 0 {
            out.push(',');
        }
        match item {
            Value::Null => out.push_str("NULL"),
            Value::String(text) => {
                out.push('"');
                text.chars().for_each(|letter| {
                    if letter == '"' || letter == '\\' {
                        out.push('\\');
                    }
                    out.push(letter);
                });
                out.push('"');
            }
            Value::Number(_) | Value::Bool(_) => out.push_str(&item.to_string()),
            Value::Array(_) | Value::Object(_) => return None,
        }
    }
    out.push('}');
    Some(out)
}

// A value as a statement takes it: text, which Postgres turns into the value's datatype and
// refuses in its own words. A list is sent as a JSON list, in a body and in a query string alike
// (`tags=["a","b"]`); a JSON value in a body is sent as its JSON.
fn statement_text(taken: &Taken, given: Given) -> Result<String, Failure> {
    let is_list = Kind::of(&taken.datatype) == Kind::List;
    let listed = |value: Option<Value>| value.as_ref().and_then(list_text).ok_or_else(|| Failure::new(StatusCode::BAD_REQUEST, format!("'{}' must be a JSON list of values ([\"a\", \"b\"])", taken.name)));
    match given {
        Given::Text(text) if is_list => listed(serde_json::from_str(&text).ok()),
        Given::Text(text) => Ok(text),
        Given::Json(value) if is_list => listed(Some(value)),
        Given::Json(Value::String(text)) if Kind::of(&taken.datatype) != Kind::Json => Ok(text),
        Given::Json(value) => Ok(value.to_string()),
    }
}

// A value as a function takes it: a JSON value of the kind its datatype says, checked here since
// no statement stands behind it. From a path or a query string a text is taken as it is, and
// anything else is read as it would be written in JSON (`5`, `true`, `["a","b"]`).
fn function_value(taken: &Taken, given: Given) -> Result<Value, Failure> {
    let kind = Kind::of(&taken.datatype);
    let value = match given {
        Given::Json(value) => Some(value),
        Given::Text(text) if kind == Kind::Text => Some(Value::String(text)),
        Given::Text(text) => serde_json::from_str(&text).ok(),
    };
    let fits = |value: &Value| match taken.datatype.as_str() {
        "smallint" => value.as_i64().is_some_and(|number| i16::try_from(number).is_ok()),
        "integer" => value.as_i64().is_some_and(|number| i32::try_from(number).is_ok()),
        "integer[]" => value.as_array().is_some_and(|items| items.iter().all(|item| item.as_i64().is_some_and(|number| i32::try_from(number).is_ok()))),
        "bigint[]" => value.as_array().is_some_and(|items| items.iter().all(Value::is_i64)),
        "text[]" => value.as_array().is_some_and(|items| items.iter().all(Value::is_string)),
        _ => true,
    };
    value.filter(|value| kind.accepts(value) && fits(value)).ok_or_else(|| Failure::new(StatusCode::BAD_REQUEST, format!("'{}' must be {} ({})", taken.name, kind.words(), taken.datatype)))
}

// Answers a request to a route of the project's own: what the caller sent is read as the route's
// `input` says, then the route's work runs, its statement or its function.
pub async fn answer(app: &App, route: &Arc<Route>, user: Option<User>, path: Vec<(String, String)>, pairs: Vec<(String, String)>, body: Body) -> crate::router::response::Answer {
    let (given, file) = sent(route, path, pairs, body)?;
    let taken = |name: &str| route.input.iter().find(|taken| taken.name == name).expect("a value that was read is one the route takes");
    match &route.work {
        Ready::Sql { statement, name, kind, is_one_row } => {
            let mut text: Vec<(String, String)> = Vec::with_capacity(given.len());
            for (name, value) in given {
                let value = statement_text(taken(&name), value)?;
                text.push((name, value));
            }
            Ok(ok_raw(rows(app, route, (statement, name, kind, *is_one_row), user.as_ref(), &text, file.as_deref()).await?))
        }
        Ready::Code(handler) => {
            let mut input = Map::new();
            for (name, value) in given {
                let value = function_value(taken(&name), value)?;
                input.insert(name, value);
            }
            let answer = handler(Call::new(app.clone(), route.clone(), user, input, file)).await?;
            answer.response(&route.key)
        }
    }
}

// Runs the route's statement with what the caller sent and answers its rows as JSON: the list
// of them, or the first one (`is_one_row`; none is 404). A GET shares a connection as a read of a
// table does, once its statement has shown itself quick; any other goes with the writes.
async fn rows(app: &App, route: &Route, (statement, name, kind, is_one_row): (&str, &[String], &[Type], bool), user: Option<&User>, given: &[(String, String)], file: Option<&[u8]>) -> Result<Vec<u8>, Failure> {
    let held: Vec<Option<String>> = name
        .iter()
        .map(|name| match name.as_str() {
            ROUTE_CALLER => user.map(|user| user.id.to_string()),
            ROUTE_ROLE => user.map(|user| user.role.to_string()),
            _ => given.iter().find(|(known, _)| known == name).map(|(_, value)| value.clone()),
        })
        .collect();
    let values: Vec<(&(dyn ToSql + Sync), Type)> = held.iter().zip(kind).map(|(value, kind)| (if *kind == Type::BYTEA { &file as &(dyn ToSql + Sync) } else { value as &(dyn ToSql + Sync) }, kind.clone())).collect();
    let unreachable = |error: String| {
        eprintln!("electron: route '{}': {error}", route.key);
        Failure::new(StatusCode::SERVICE_UNAVAILABLE, "postgres cannot be reached")
    };
    let found = if route.method == Method::GET {
        crate::postgres::rows(&*app.shared.read(statement).await.map_err(unreachable)?, statement, &values).await
    } else {
        crate::postgres::rows(&*app.shared.get(crate::postgres::Lane::Write).await.map_err(unreachable)?, statement, &values).await
    }
    .map_err(|error| crate::router::response::refused(&format!("route '{}'", route.key), &error))?;
    let Some(first) = found.first() else {
        return if is_one_row { Err(Failure::new(StatusCode::NOT_FOUND, "not found")) } else { Ok(b"[]".to_vec()) };
    };
    let keys = Writer::keys(&first.columns().iter().map(|column| column.name().to_string()).collect::<Vec<_>>());
    let writer = Writer::new(first.columns(), Style::Api).ok_or_else(|| unreachable("a column has a datatype that cannot be written".to_string()))?;
    let mut answer = Vec::with_capacity(found.len() * 128 + 16);
    if is_one_row {
        writer.row_keyed(&mut answer, first, &keys);
        return Ok(answer);
    }
    answer.push(b'[');
    for (position, row) in found.iter().enumerate() {
        if position > 0 {
            answer.push(b',');
        }
        writer.row_keyed(&mut answer, row, &keys);
    }
    answer.push(b']');
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENTRY: &str = r#""id": 1000, "is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": null, "is_log": false, "cache": null"#;

    fn entry(work: &str) -> Entry {
        serde_json::from_str(&format!("{{{ENTRY}, {work}}}")).expect("every key of the entry is written")
    }

    fn sql(input: &str) -> String {
        format!(r#""sql": "a", "code": null, "input": {input}, "is_one_row": false"#)
    }

    fn code(name: &str) -> String {
        format!(r#""sql": null, "code": "{name}", "input": {{}}, "is_one_row": null"#)
    }

    fn input() -> Vec<Taken> {
        let taken = |name: &str, datatype: &str, place| Taken { name: name.to_string(), datatype: datatype.to_string(), is_required: false, place };
        vec![taken("status", "smallint", Place::Query), taken("title", "text", Place::Query), taken("photo", ROUTE_FILE, Place::File)]
    }

    // A statement of the folder that no route names stops the start; what is not a statement of
    // the folder itself is not looked at.
    #[test]
    fn a_statement_no_route_names_is_reported() {
        let folder = std::env::temp_dir().join(format!("electron_route_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        assert!(unused(&folder, &[]).is_empty());
        std::fs::create_dir_all(folder.join("kept.sql")).unwrap();
        for name in ["task_summary.sql", "old.sql", "also_old.sql", ".hidden.sql", "notes.txt", "kept.sql/inner.sql"] {
            std::fs::write(folder.join(name), "SELECT 1").unwrap();
        }
        let route = written("GET /task/summary", entry(r#""sql": "task_summary", "code": null, "input": {}, "is_one_row": false"#)).ok().unwrap();
        assert_eq!(unused(&folder, &[route]), ["'sql/also_old.sql' is used by no route: remove it, or name it in a route's 'sql' in api.json", "'sql/old.sql' is used by no route: remove it, or name it in a route's 'sql' in api.json"]);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_name_becomes_a_numbered_value_said_to_be_what_it_is() {
        let (statement, name) = numbered("SELECT id::text, ':status' AS a, \"a:title\" -- :none\n FROM task /* :none */ WHERE status = :status AND created_by_id = :caller AND (:title IS NULL OR title = :title) AND note = $x$ :none $x$ AND length(:photo) > 0;\n", &input()).unwrap();
        assert_eq!(statement, "SELECT id::text, ':status' AS a, \"a:title\" -- :none\n FROM task /* :none */ WHERE status = ($1::smallint) AND created_by_id = ($2::bigint) AND (($3::text) IS NULL OR title = ($3::text)) AND note = $x$ :none $x$ AND length(($4::bytea)) > 0");
        assert_eq!(name, ["status", "caller", "title", "photo"]);
        assert_eq!(numbered("SELECT :nothing", &input()).unwrap_err(), ":nothing is not in the route's input (and is not :caller or :role)");
        assert_eq!(numbered("SELECT $1", &input()).unwrap_err(), "a value is written by its name (:status), never $1");
    }

    #[test]
    fn every_problem_of_a_route_written_is_named() {
        let good = written("GET /task/summary", entry(r#""sql": "task_summary", "code": null, "input": {"status": {"datatype": "smallint", "is_required": false}}, "is_one_row": false"#)).ok().unwrap();
        assert!(matches!(&good.work, Work::Sql { file, is_one_row: false } if file == "task_summary") && good.input.len() == 1 && good.entry.id == 1000);
        assert!(matches!(written("POST /report/import", entry(&code("report_import"))).ok().unwrap().work, Work::Code(name) if name == "report_import"));
        let refused = |key: &str, work: &str| written(key, entry(work)).err().unwrap().join("; ");
        // the work is one of the two
        assert!(refused("GET /nothing", r#""sql": null, "code": null, "input": {}, "is_one_row": null"#).contains("'GET /nothing': is not a route of Electron's, so it is the project's own and needs its work: sql (a file of the folder 'sql') or code (a route of the project's program)"));
        assert!(refused("GET /a", r#""sql": "a", "code": "a", "input": {}, "is_one_row": true"#).contains("sql and code are both written"));
        assert!(refused("GET /a", r#""sql": "a", "code": null, "input": {}, "is_one_row": null"#).contains("is_one_row must be true or false on a route in SQL"));
        assert!(refused("GET /a", r#""sql": null, "code": "a", "input": {}, "is_one_row": true"#).contains("is_one_row must be null on a route in code"));
        assert!(refused("GET /a", r#""sql": null, "code": "Not-A-Name", "input": {}, "is_one_row": null"#).contains("code names a route of the project's program"));
        assert!(refused("GET /a", r#""sql": "../a", "code": null, "input": {}, "is_one_row": true"#).contains("sql names a file of the folder 'sql'"));
        assert!(refused("GET /a", r#""sql": "a", "code": null, "input": null, "is_one_row": true"#).contains("input must be an object of the values a caller may send ({} for none)"));
        // the key
        assert!(refused("PATCH /task", &sql("{}")).contains("is GET, POST, PUT, DELETE, a space and a path"));
        assert!(refused("GET /task/{Id}", &sql("{}")).contains("or the name of a value in braces"));
        assert!(refused("GET /page/mine", &sql("{}")).contains("a path under /page/ or /static/ is Electron's"));
        assert!(written("GET /a", serde_json::from_str(&format!("{{{}, {}}}", ENTRY.replace("1000", "5"), sql("{}"))).unwrap()).err().unwrap()[0].contains("id must be 1000 or more"));
        // the values: both keys of each, a datatype there is, and never a name Electron gives
        for wrong in [r#"{"x": "smallint"}"#, r#"{"x": {"datatype": "varchar", "is_required": true}}"#, r#"{"x": {"datatype": "text"}}"#, r#"{"x": {"datatype": "text", "is_required": true, "default": 1}}"#, r#"{"caller": {"datatype": "bigint", "is_required": true}}"#] {
            assert!(refused("GET /a", &sql(wrong)).contains("must be a name in lowercase letters, digits and _ (not caller or role, which Electron gives) with {\"datatype\": one of the datatypes of schema.json or \"file\", \"is_required\": true or false}"), "{wrong}");
        }
    }

    #[test]
    fn a_value_comes_from_the_path_the_query_string_the_body_or_is_the_file() {
        let places = |key: &str, input: &str| written(key, entry(&sql(input))).ok().unwrap().input.iter().map(|taken| (taken.name.clone(), taken.place)).collect::<Vec<_>>();
        let id = r#""id": {"datatype": "bigint", "is_required": true}"#;
        let note = r#""note": {"datatype": "text", "is_required": false}"#;
        let photo = r#""photo": {"datatype": "file", "is_required": true}"#;
        let is = |found: Vec<(String, Place)>, expected: &[(&str, Place)]| found.len() == expected.len() && found.iter().zip(expected).all(|((name, place), (wanted, at))| name == wanted && place == at);
        assert!(is(places("GET /task/{id}", &format!("{{{id}, {note}}}")), &[("id", Place::Path), ("note", Place::Query)]));
        assert!(is(places("PUT /task/{id}/close", &format!("{{{id}, {note}}}")), &[("id", Place::Path), ("note", Place::Body)]));
        // with a file as the body, every other value is in the query string
        assert!(is(places("POST /task/{id}/photo", &format!("{{{id}, {note}, {photo}}}")), &[("id", Place::Path), ("note", Place::Query), ("photo", Place::File)]));
        let refused = |key: &str, input: &str| written(key, entry(&sql(input))).err().unwrap().join("; ");
        assert!(refused("GET /task/{id}", &format!("{{{note}}}")).contains("the path's '{id}' is not in the route's input"));
        assert!(refused("GET /task/{id}/{id}", &format!("{{{id}}}")).contains("the path names '{id}' twice"));
        assert!(refused("GET /task/{id}", r#"{"id": {"datatype": "bigint", "is_required": false}}"#).contains("input 'id' comes from the path, so it is always sent: is_required must be true"));
        assert!(refused("GET /task/photo", &format!("{{{photo}}}")).contains("a file is the body of a POST or PUT route"));
        assert!(refused("POST /task/photo", &format!(r#"{{{photo}, "other": {{"datatype": "file", "is_required": false}}}}"#)).contains("at most one input is a file"));
    }

    // Between the routes: one path is written one way, and the code named and the code registered
    // are the same list, each name once.
    #[test]
    fn the_routes_agree_with_each_other_and_with_the_program() {
        let id = |name: &str| format!(r#"{{"{name}": {{"datatype": "bigint", "is_required": true}}}}"#);
        let route = |key: &str, work: &str| written(key, entry(work)).ok().unwrap();
        let registered = |names: &[&str]| names.iter().map(|name| name.to_string()).collect::<Vec<_>>();
        let whole = [route("GET /task/{id}", &sql(&id("id"))), route("PUT /task/{id}", &sql(&id("id"))), route("GET /task/summary", &sql("{}")), route("POST /report/import", &code("report_import"))];
        assert!(together(&whole, &registered(&["report_import"])).is_empty());
        assert_eq!(together(&[route("GET /task/{id}", &sql(&id("id"))), route("PUT /task/{task}", &sql(&id("task")))], &[]), ["'PUT /task/{task}': its path is the path of 'GET /task/{id}' with its values named differently: write the same path the same way"]);
        // an entry whose code no program registered: what the files-only program says of every such entry
        assert_eq!(together(&whole, &[]), ["'POST /report/import': code 'report_import' is not a route of this program: a project with routes in code is started by its own program, which names each with .route(\"report_import\", ...) (see GUIDE.md, A route in code)"]);
        assert_eq!(together(&whole[..3], &registered(&["report_import"])), ["code route 'report_import' is registered by the program (.route) and no entry of api.json names it: a route is served only with its entry"]);
        assert_eq!(together(&[route("POST /a", &code("same")), route("POST /b", &code("same"))], &registered(&["same"])), ["'POST /b': code 'same' is already the work of 'POST /a': one entry names it"]);
    }

    fn taken(datatype: &str) -> Taken {
        Taken { name: "x".to_string(), datatype: datatype.to_string(), is_required: false, place: Place::Body }
    }

    // A list reaches a statement as Postgres reads one, from a body and from a query string alike.
    #[test]
    fn a_list_is_sent_to_a_statement_as_postgres_reads_one() {
        let text = |datatype: &str, given: Given| statement_text(&taken(datatype), given).map_err(|failure| failure.1);
        assert_eq!(text("text[]", Given::Json(serde_json::json!(["a", "b c", "say \"hi\"", "back\\slash", null, "{x,y}"]))).unwrap(), r#"{"a","b c","say \"hi\"","back\\slash",NULL,"{x,y}"}"#);
        assert_eq!(text("bigint[]", Given::Text("[1, 2, 3]".to_string())).unwrap(), "{1,2,3}");
        assert_eq!(text("text[]", Given::Json(serde_json::json!([]))).unwrap(), "{}");
        for wrong in [Given::Text("{a,b}".to_string()), Given::Text("a".to_string()), Given::Json(serde_json::json!("a")), Given::Json(serde_json::json!([["a"]])), Given::Json(serde_json::json!([{"a": 1}]))] {
            assert_eq!(text("text[]", wrong).unwrap_err(), "'x' must be a JSON list of values ([\"a\", \"b\"])");
        }
        // any other value is text; JSON in a body is sent as its JSON, a text of it too
        assert_eq!(text("smallint", Given::Json(serde_json::json!(5))).unwrap(), "5");
        assert_eq!(text("text", Given::Json(serde_json::json!("five"))).unwrap(), "five");
        assert_eq!(text("jsonb", Given::Json(serde_json::json!({"a": [1]}))).unwrap(), r#"{"a":[1]}"#);
        assert_eq!(text("jsonb", Given::Json(serde_json::json!("five"))).unwrap(), r#""five""#);
        assert_eq!(text("jsonb", Given::Text(r#"{"a": 1}"#.to_string())).unwrap(), r#"{"a": 1}"#);
    }

    // A function is handed values of the kind its input says, whether they came as JSON or as text.
    #[test]
    fn a_function_is_given_values_of_their_datatype() {
        let value = |datatype: &str, given: Given| function_value(&taken(datatype), given).map_err(|failure| failure.1);
        let sent = |text: &str| Given::Text(text.to_string());
        assert_eq!(value("bigint", sent("5")).unwrap(), serde_json::json!(5));
        assert_eq!(value("boolean", sent("true")).unwrap(), serde_json::json!(true));
        assert_eq!(value("numeric", sent("1.5")).unwrap(), serde_json::json!(1.5));
        assert_eq!(value("text", sent("5")).unwrap(), serde_json::json!("5"));
        assert_eq!(value("date", sent("2026-01-31")).unwrap(), serde_json::json!("2026-01-31"));
        assert_eq!(value("text[]", sent(r#"["a","b"]"#)).unwrap(), serde_json::json!(["a", "b"]));
        assert_eq!(value("jsonb", sent(r#"{"a": 1}"#)).unwrap(), serde_json::json!({"a": 1}));
        assert_eq!(value("integer[]", Given::Json(serde_json::json!([1, 2]))).unwrap(), serde_json::json!([1, 2]));
        assert_eq!(value("bigint", sent("five")).unwrap_err(), "'x' must be a whole number (bigint)");
        assert_eq!(value("smallint", sent("40000")).unwrap_err(), "'x' must be a whole number (smallint)");
        assert_eq!(value("integer", Given::Json(serde_json::json!(1.5))).unwrap_err(), "'x' must be a whole number (integer)");
        assert_eq!(value("boolean", Given::Json(serde_json::json!(1))).unwrap_err(), "'x' must be true or false (boolean)");
        assert_eq!(value("text", Given::Json(serde_json::json!(5))).unwrap_err(), "'x' must be text (text)");
        assert_eq!(value("text[]", Given::Json(serde_json::json!(["a", 1]))).unwrap_err(), "'x' must be a list (text[])");
        assert_eq!(value("integer[]", sent("[1, 3000000000]")).unwrap_err(), "'x' must be a list (integer[])");
        assert_eq!(value("jsonb", sent("{not json")).unwrap_err(), "'x' must be JSON (jsonb)");
    }
}
