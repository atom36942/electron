// A project's own routes. A route is an entry of the project's `api.json` whose key is not a
// route of Electron's. Its work is one of two things, and the entry says which: `sql` names a
// file of the folder `sql` beside the four files (`"sql": "task_summary"` is
// `sql/task_summary.sql`), one statement that answers rows (`statement.rs`); `code` names a
// function the project's own program registered (`electron::Project::route`). `input` names the
// values a caller may send, what each is and whether it must be sent.
//
// Here: the entry as it is written and checked, what a caller sent read as `input` says, and the
// request handed to the route's work. The same for both kinds of route.
//
// Where a value comes from follows from the route's key: a name in braces in the path
// (`/task/{id}/close`) from the path; any other from the query string on a GET or DELETE route
// and from a JSON body on a POST or PUT route. One input may be a file (datatype ROUTE_FILE): the
// body is then its bytes as sent, and every other value comes from the query string.
//
// Like every route it is checked by its entry (token, role, rate limit, log, cache) before it
// runs. The work is the project's, as `schema.json`'s `sql` is: Electron does not look at what it
// reaches, so what a caller may see is decided in it (`WHERE created_by_id = :caller`).

use std::collections::HashMap;
use std::sync::Arc;

use axum::body::Bytes;
use axum::http::{Method, StatusCode};
use deadpool_postgres::Pool;
use serde_json::{Map, Value};

use crate::constant::{POSTGRES_DATATYPE, ROUTE_CALLER, ROUTE_FILE, ROUTE_FOLDER, ROUTE_ID_MIN, ROUTE_PATH_TAKEN, ROUTE_ROLE};
use crate::function::statement::{self, Statement};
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
    Sql(Statement),
    Code(Handler),
}

// What a request's body is read as: a file's bytes on a route that takes one, text on any other.
pub enum Body {
    Text(String),
    File(Bytes),
}

// A value as it was sent: text from the path or the query string, JSON from a body.
pub enum Given {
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
        let ready = match work {
            Work::Sql { file, is_one_row } => statement::prepare(&client, &key, &entry, &file, &input, is_one_row).await.map(Ready::Sql),
            Work::Code(name) => registered.remove(&name).map(Ready::Code).ok_or_else(|| format!("'{key}': code '{name}' is not a route of this program")),
        };
        match ready {
            Ok(work) => routes.push(Route { key, method, path, input, work }),
            Err(error) => errors.push(error),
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
        Ready::Sql(statement) => {
            let mut text: Vec<(String, String)> = Vec::with_capacity(given.len());
            for (name, value) in given {
                let value = statement::text(taken(&name), value)?;
                text.push((name, value));
            }
            Ok(ok_raw(statement::rows(app, route, statement, user.as_ref(), &text, file.as_deref()).await?))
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
