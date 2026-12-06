// The routes, Electron's own and a project's, all of one kind. A route is an entry of `api.json`:
// Electron's in the file packed inside (the repo's own `api.json`), a project's in its own. Its work is one
// of two things, and the entry says which: `sql` names one statement that answers rows
// (`statement.rs`), a project's a file of the folder `sql` beside the four files (`"sql":
// "task_summary"` is `sql/task_summary.sql`) and Electron's own one packed inside (the repo's `sql`);
// `code` names a function registered by name, Electron's own in `router/mod.rs` and a project's
// by its program (`electron::Project::route`). `input` names the values a caller
// may send: what each is, whether it must be sent, and where (`in`: the path, the query string
// or the body).
//
// Here: the entry as it is written and checked, and the request handed to the route's work once
// `router/input.rs` has read what the caller sent. The same for every route.
//
// Like every route it is checked by its entry (token, role, rate limit, log, cache) before it
// runs. The work of a project's route is the project's, as `schema.json`'s `sql` is: Electron
// does not look at what it reaches, so what a caller may see is decided in it
// (`WHERE created_by_id = :caller`).

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Bytes;
use axum::http::{HeaderMap, Method};
use deadpool_postgres::Pool;
use serde_json::Value;

use crate::constant::{tuned, IMPORT_BODY_BYTES_MAX, MB_BYTES, REQUEST_BODY_BYTES_MAX, POSTGRES_DATATYPE, ROUTE_CALLER, ROUTE_FILE, ROUTE_FOLDER, ROUTE_ID_MIN, ROUTE_INPUT_OPEN, ROUTE_PATH_TAKEN, ROUTE_ROLE};
use crate::function::statement::{self, Statement};
use crate::project::{Call, Handler};
use crate::router::input::{Body, Input, Place, Taken};
use crate::router::middleware::{Entry, User};
use crate::router::response::{ok_raw, Failure};
use crate::App;

const METHOD: [&str; 4] = ["GET", "POST", "PUT", "DELETE"];
const INPUT_KEY: [&str; 3] = ["datatype", "is_required", "in"];
// where a value is sent, as `in` writes it
const IN: [(&str, Place); 3] = [("path", Place::Path), ("query", Place::Query), ("body", Place::Body)];

// What a route does, as its entry says it.
pub enum Work {
    Sql { file: String, is_one_row: bool },
    Code(String),
}

// A route: its key, and what it takes. `is_core`: one of Electron's own.
pub struct Route {
    pub key: String,
    pub method: Method,
    pub path: String,
    pub input: Input,
    pub is_core: bool,
}

impl Route {
    // The largest body the route takes: a file's where its body is one (an import of Electron's,
    // a project's file route by its tunable size), the usual one otherwise. The router reads no
    // more, and the middleware says so when a body is larger.
    pub fn body_bytes_max(&self) -> usize {
        match (self.input.body, self.is_core) {
            (Body::File, true) => IMPORT_BODY_BYTES_MAX,
            (Body::File, false) => tuned().route_file_mb_max * MB_BYTES,
            (Body::Json | Body::None, _) => REQUEST_BODY_BYTES_MAX,
        }
    }
}

// A route as `api.json` writes it.
pub struct Written {
    pub route: Route,
    pub entry: Entry,
    pub work: Work,
}

// A route ready to answer.
pub struct Ready {
    pub route: Arc<Route>,
    work: Run,
}

enum Run {
    Sql(Statement),
    Code(Handler),
}

// A request as it reaches a route, past the middleware: who calls, and what was sent.
pub struct Asked {
    pub user: Option<User>,
    pub path: Vec<(String, String)>,
    pub pairs: Vec<(String, String)>,
    pub body: Bytes,
    pub head: HeaderMap,
    pub address: Option<SocketAddr>,
}

fn name_is_valid(name: &str) -> bool {
    name.starts_with(|letter: char| letter.is_ascii_lowercase()) && name.chars().all(|letter| letter.is_ascii_lowercase() || letter.is_ascii_digit() || letter == '_')
}

// The name of a path part that is a value (`{id}`); `{*path}`, the rest of the address, is Electron's alone.
fn path_value(part: &str) -> Option<&str> {
    part.strip_prefix('{')?.strip_suffix('}')
}

// The entry of a route: every problem of it, named. `is_core`: a route of Electron's own, whose
// key and id are Electron's to choose (`/`, `/openapi.json`, `/static/{*path}`, an id below
// ROUTE_ID_MIN); a project's key and id keep their rules.
pub fn written(key: &str, entry: Entry, is_core: bool) -> Result<Written, Vec<String>> {
    let mut errors = Vec::new();
    let (method, path) = key.split_once(' ').unwrap_or_default();
    if !is_core {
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
    } else if !METHOD.contains(&method) || !path.starts_with('/') {
        errors.push(format!("'{key}': a route is {}, a space and a path", METHOD.join(", ")));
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
    let is_code = matches!(work, Some(Work::Code(_)));
    let is_body_read = method == "POST" || method == "PUT";
    // the values: each says where it is sent. A name in braces in the path comes from the path,
    // and no other does; the body is read only on a POST or PUT route; a file is the whole body
    let in_path: Vec<&str> = path.split('/').filter_map(path_value).map(|name| if is_core { name.trim_start_matches('*') } else { name }).collect();
    let (mut taken, mut is_open, mut is_query_open) = (Vec::new(), false, false);
    match &entry.input {
        None => errors.push(format!("'{key}': input must be an object of the values a caller may send ({{}} for none)")),
        Some(given) => {
            for (name, value) in given {
                let datatype = value.get(INPUT_KEY[0]).and_then(Value::as_str).filter(|datatype| POSTGRES_DATATYPE.contains(datatype) || *datatype == ROUTE_FILE);
                let is_required = value.get(INPUT_KEY[1]).and_then(Value::as_bool);
                let place = value.get(INPUT_KEY[2]).and_then(Value::as_str).and_then(|written| IN.iter().find(|(word, _)| *word == written)).map(|(_, place)| *place);
                let is_whole = value.as_object().is_some_and(|object| object.len() == INPUT_KEY.len());
                // `*`: the JSON body may hold other keys than the ones named (on a route of
                // Electron's that serves a page or a file, the query string may: it is the page's own)
                if name == ROUTE_INPUT_OPEN {
                    match (datatype, is_required, place, is_whole) {
                        (Some("jsonb"), Some(false), Some(Place::Body), true) => is_open = true,
                        (Some("jsonb"), Some(false), Some(Place::Query), true) if is_core => is_query_open = true,
                        _ => errors.push(format!("'{key}': input '{ROUTE_INPUT_OPEN}' is written {{\"datatype\": \"jsonb\", \"is_required\": false, \"in\": \"body\"}}: it says the JSON body may hold other keys than the ones named")),
                    }
                    continue;
                }
                let is_name_valid = name_is_valid(name) && (is_core || (name != ROUTE_CALLER && name != ROUTE_ROLE));
                let (Some(datatype), Some(is_required), Some(place), true, true) = (datatype, is_required, place, is_whole, is_name_valid) else {
                    errors.push(format!("'{key}': input '{name}' must be a name in lowercase letters, digits and _ (not {ROUTE_CALLER} or {ROUTE_ROLE}, which Electron gives) with {{\"datatype\": one of the datatypes of schema.json or \"{ROUTE_FILE}\", \"is_required\": true or false, \"in\": \"path\", \"query\" or \"body\"}}"));
                    continue;
                };
                let is_file = datatype == ROUTE_FILE;
                if in_path.contains(&name.as_str()) != (place == Place::Path) {
                    errors.push(if place == Place::Path { format!("'{key}': input '{name}' is in the path, and the path has no '{{{name}}}'") } else { format!("'{key}': input '{name}' is the path's '{{{name}}}', so its 'in' must be \"path\"") });
                }
                if place == Place::Path && (is_file || !is_required) {
                    errors.push(format!("'{key}': input '{name}' comes from the path, so it is always sent: is_required must be true, and it is no file"));
                }
                if is_file && place == Place::Query {
                    errors.push(format!("'{key}': input '{name}' is a file, so its 'in' must be \"body\" (a file is the whole body)"));
                }
                if place == Place::Body && !is_body_read && !is_file {
                    errors.push(format!("'{key}': input '{name}' is in the body, and only a POST or PUT route reads one"));
                }
                taken.push(Taken { name: name.clone(), datatype: datatype.to_string(), is_required, place: if is_file { Place::File } else { place } });
            }
            let file: Vec<&str> = taken.iter().filter(|taken| taken.place == Place::File).map(|taken| taken.name.as_str()).collect();
            if file.len() > 1 {
                errors.push(format!("'{key}': at most one input is a file (it is the whole body)"));
            }
            if let Some(file) = file.first() {
                if !is_body_read {
                    errors.push(format!("'{key}': a file is the body of a POST or PUT route"));
                }
                errors.extend(taken.iter().filter(|taken| taken.place == Place::Body).map(|taken| format!("'{key}': input '{}' is in the body, and the body is the file '{file}': beside a file a value is in the query string or the path", taken.name)));
                if is_open {
                    errors.push(format!("'{key}': input '{ROUTE_INPUT_OPEN}' is never beside a file (the body is the file '{file}')"));
                }
            }
            if is_open && !is_code {
                errors.push(format!("'{key}': input '{ROUTE_INPUT_OPEN}' is only for a route in code: a statement takes the values its input names"));
            }
            if is_open && !is_body_read {
                errors.push(format!("'{key}': input '{ROUTE_INPUT_OPEN}' is in the body, and only a POST or PUT route reads one"));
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
    let body = match (taken.iter().any(|taken| taken.place == Place::File), is_body_read) {
        (true, _) => Body::File,
        (false, true) => Body::Json,
        (false, false) => Body::None,
    };
    match work {
        Some(work) if errors.is_empty() => {
            let route = Route { key: key.to_string(), method: method.parse().unwrap_or(Method::GET), path: path.to_string(), input: Input { taken, body, is_open, is_query_open }, is_core };
            Ok(Written { route, entry, work })
        }
        _ => Err(errors),
    }
}

// Whether a route's work is the function of this name, of Electron's own or of the project's.
fn is_work_of(route: &Written, name: &str, is_core: bool) -> bool {
    route.route.is_core == is_core && matches!(&route.work, Work::Code(named) if named == name)
}

// Whether a route of Electron's own has the statement of this name as its work.
fn is_statement_of(route: &Written, name: &str) -> bool {
    route.route.is_core && matches!(&route.work, Work::Sql { file, .. } if file == name)
}

// What holds between the routes, and between them and the functions registered: every problem,
// named. Two paths that differ only in how they name a value (`/task/{id}`, `/task/{task}`) are
// one path to the server, written two ways. And the closed loop of the code, for Electron's
// functions (`electron`) and the project's (`project`) alike: every `code` an entry names is a
// function registered, and every function registered is named by exactly one entry. The same
// loop for Electron's statements (`statement`: the ones packed inside, `core::statement_names`):
// every `sql` an entry of Electron's names is packed, and each packed is named by exactly one. A
// project's statements are files, checked where they are read (`statement::unused`, `prepare`).
pub fn together(written: &[Written], electron: &[String], project: &[String], statement: &[&str]) -> Vec<String> {
    let mut errors = Vec::new();
    let shape = |path: &str| path.split('/').map(|part| if path_value(part).is_some() { "{}" } else { part }).collect::<Vec<_>>().join("/");
    for (position, Written { route, work, .. }) in written.iter().enumerate() {
        if let Some(other) = written[..position].iter().find(|other| other.route.path != route.path && shape(&other.route.path) == shape(&route.path)) {
            errors.push(format!("'{}': its path is the path of '{}' with its values named differently: write the same path the same way", route.key, other.route.key));
        }
        let name = match work {
            Work::Code(name) => name,
            Work::Sql { file, .. } => {
                if route.is_core && !statement.contains(&file.as_str()) {
                    errors.push(format!("'{}': sql '{file}' is not a statement of Electron's: core.rs packs each by its name", route.key));
                }
                if let Some(other) = written[..position].iter().filter(|_| route.is_core).find(|other| is_statement_of(other, file)) {
                    errors.push(format!("'{}': sql '{file}' is already the work of '{}': one entry names it", route.key, other.route.key));
                }
                continue;
            }
        };
        match route.is_core {
            true if !electron.contains(name) => errors.push(format!("'{}': code '{name}' is not a function of Electron's: router/mod.rs registers each by its name", route.key)),
            false if !project.contains(name) => errors.push(format!("'{}': code '{name}' is not a route of this program: a project with routes in code is started by its own program, which names each with .route(\"{name}\", ...) (see GUIDE.md, A route in code)", route.key)),
            _ => {}
        }
        if let Some(other) = written[..position].iter().find(|other| is_work_of(other, name, route.is_core)) {
            errors.push(format!("'{}': code '{name}' is already the work of '{}': one entry names it", route.key, other.route.key));
        }
    }
    for name in electron {
        if !written.iter().any(|route| is_work_of(route, name, true)) {
            errors.push(format!("Electron's function '{name}' is registered (router/mod.rs) and no entry of its api.json names it: a route is served only with its entry"));
        }
    }
    for name in statement {
        if !written.iter().any(|route| is_statement_of(route, name)) {
            errors.push(format!("Electron's statement '{name}' is packed (core.rs) and no entry of its api.json names it: a statement is the work of one route"));
        }
    }
    for name in project {
        if !written.iter().any(|route| is_work_of(route, name, false)) {
            errors.push(format!("code route '{name}' is registered by the program (.route) and no entry of api.json names it: a route is served only with its entry"));
        }
    }
    errors
}

// Each route is made ready: a statement is read (a project's from its file, Electron's from the
// ones packed inside) and prepared, so a wrong one stops the start; a route in code takes its function from the ones registered, Electron's
// from its own and a project's from its program's.
pub async fn prepare(pool: &Pool, written: Vec<Written>, mut electron: HashMap<String, Handler>, mut project: HashMap<String, Handler>) -> Result<Vec<Ready>, Vec<String>> {
    // a connection is taken only where a statement is to be prepared
    let mut client = None;
    let (mut routes, mut errors) = (Vec::new(), Vec::new());
    for Written { route, entry, work } in written {
        let ready = match work {
            Work::Sql { file, is_one_row } => {
                if client.is_none() {
                    client = Some(pool.get().await.map_err(|error| vec![format!("postgres cannot be reached: {error}")])?);
                }
                let client = client.as_ref().expect("the connection was just taken");
                statement::prepare(client, &route, &entry, &file, is_one_row).await.map(Run::Sql)
            }
            Work::Code(name) => if route.is_core { &mut electron } else { &mut project }.remove(&name).map(Run::Code).ok_or_else(|| format!("'{}': code '{name}' is not registered", route.key)),
        };
        match ready {
            Ok(work) => routes.push(Ready { route: Arc::new(route), work }),
            Err(error) => errors.push(error),
        }
    }
    if errors.is_empty() { Ok(routes) } else { Err(errors) }
}

// Answers a request to a route, Electron's or a project's: what the caller sent is read as the
// route's `input` says, each value of its datatype, then the route's work runs: its statement is
// sent the values as text, its function is handed them.
pub async fn answer(app: &App, ready: &Ready, asked: Asked) -> Result<axum::response::Response, Failure> {
    let Asked { user, path, pairs, body, head, address } = asked;
    let route = &ready.route;
    let sent = route.input.read(path, pairs, body)?;
    match &ready.work {
        Run::Sql(statement) => {
            let text: Vec<Option<String>> = route.input.taken.iter().zip(sent.value).map(|(taken, given)| given.map(|given| statement::text(taken, given))).collect();
            Ok(ok_raw(statement::rows(app, route, statement, user.as_ref(), &text, sent.file.as_deref()).await?))
        }
        Run::Code(handler) => {
            let input = sent.value.into_iter().map(|given| given.map(|given| given.value)).collect();
            let answer = handler(Call::new(app.clone(), route.clone(), user, input, sent.rest, sent.file, head, address)).await?;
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

    fn code(name: &str, input: &str) -> String {
        format!(r#""sql": null, "code": "{name}", "input": {input}, "is_one_row": null"#)
    }

    fn taken(name: &str, datatype: &str, is_required: bool, place: &str) -> String {
        format!(r#""{name}": {{"datatype": "{datatype}", "is_required": {is_required}, "in": "{place}"}}"#)
    }

    #[test]
    fn every_problem_of_a_route_written_is_named() {
        let good = written("GET /task/summary", entry(&format!(r#""sql": "task_summary", "code": null, "input": {{{}}}, "is_one_row": false"#, taken("status", "smallint", false, "query"))), false).ok().unwrap();
        assert!(matches!(&good.work, Work::Sql { file, is_one_row: false } if file == "task_summary") && good.route.input.taken.len() == 1 && good.entry.id == 1000 && !good.route.is_core);
        let in_code = written("POST /report/import", entry(&code("report_import", "{}")), false).ok().unwrap();
        assert!(matches!(&in_code.work, Work::Code(name) if name == "report_import") && (in_code.route.method.as_str(), in_code.route.path.as_str()) == ("POST", "/report/import"));
        let refused = |key: &str, work: &str| written(key, entry(work), false).err().unwrap().join("; ");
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
        assert!(written("GET /a", serde_json::from_str(&format!("{{{}, {}}}", ENTRY.replace("1000", "5"), sql("{}"))).unwrap(), false).err().unwrap()[0].contains("id must be 1000 or more"));
        // the values: the three keys of each, a datatype and a place there are, and never a name Electron gives
        for wrong in [r#"{"x": "smallint"}"#, r#"{"x": {"datatype": "varchar", "is_required": true, "in": "query"}}"#, r#"{"x": {"datatype": "text", "in": "query"}}"#, r#"{"x": {"datatype": "text", "is_required": true}}"#, r#"{"x": {"datatype": "text", "is_required": true, "in": "header"}}"#, r#"{"x": {"datatype": "text", "is_required": true, "in": "query", "default": 1}}"#, r#"{"caller": {"datatype": "bigint", "is_required": true, "in": "query"}}"#] {
            assert!(refused("GET /a", &sql(wrong)).contains("must be a name in lowercase letters, digits and _ (not caller or role, which Electron gives) with {\"datatype\": one of the datatypes of schema.json or \"file\", \"is_required\": true or false, \"in\": \"path\", \"query\" or \"body\"}"), "{wrong}");
        }
    }

    // Each value says where it is sent, and the route's key decides what it may say.
    #[test]
    fn a_value_is_in_the_path_the_query_string_or_the_body() {
        let places = |key: &str, input: &str| written(key, entry(&sql(input)), false).ok().unwrap().route.input;
        let is = |input: &Input, expected: &[(&str, Place)], body: Body| input.body == body && input.taken.len() == expected.len() && input.taken.iter().zip(expected).all(|(taken, (wanted, at))| taken.name == *wanted && taken.place == *at);
        let id = taken("id", "bigint", true, "path");
        let photo = taken("photo", "file", true, "body");
        assert!(is(&places("GET /task/{id}", &format!("{{{id}, {}}}", taken("note", "text", false, "query"))), &[("id", Place::Path), ("note", Place::Query)], Body::None));
        // a POST or PUT route takes values in its query string and in its body, each as written
        assert!(is(&places("PUT /task/{id}/close", &format!("{{{id}, {}, {}}}", taken("note", "text", false, "body"), taken("owner", "text", false, "query"))), &[("id", Place::Path), ("note", Place::Body), ("owner", Place::Query)], Body::Json));
        // with a file as the body, every other value is in the query string or the path
        assert!(is(&places("POST /task/{id}/photo", &format!("{{{id}, {}, {photo}}}", taken("note", "text", false, "query"))), &[("id", Place::Path), ("note", Place::Query), ("photo", Place::File)], Body::File));
        let refused = |key: &str, input: &str| written(key, entry(&sql(input)), false).err().unwrap().join("; ");
        assert!(refused("GET /task/{id}", &format!("{{{}}}", taken("note", "text", false, "query"))).contains("the path's '{id}' is not in the route's input"));
        assert!(refused("GET /task/{id}/{id}", &format!("{{{id}}}")).contains("the path names '{id}' twice"));
        assert!(refused("GET /task/{id}", &format!("{{{}}}", taken("id", "bigint", false, "path"))).contains("input 'id' comes from the path, so it is always sent: is_required must be true"));
        assert_eq!(refused("GET /task/{id}", &format!("{{{}}}", taken("id", "bigint", true, "query"))), "'GET /task/{id}': input 'id' is the path's '{id}', so its 'in' must be \"path\"");
        assert_eq!(refused("GET /task", &format!("{{{id}}}")), "'GET /task': input 'id' is in the path, and the path has no '{id}'");
        assert_eq!(refused("GET /task", &format!("{{{}}}", taken("note", "text", false, "body"))), "'GET /task': input 'note' is in the body, and only a POST or PUT route reads one");
        assert!(refused("GET /task/photo", &format!("{{{photo}}}")).contains("a file is the body of a POST or PUT route"));
        assert!(refused("POST /task/photo", &format!("{{{photo}, {}}}", taken("other", "file", false, "body"))).contains("at most one input is a file"));
        assert_eq!(refused("POST /task/photo", &format!("{{{}}}", taken("photo", "file", true, "query"))), "'POST /task/photo': input 'photo' is a file, so its 'in' must be \"body\" (a file is the whole body)");
        assert_eq!(refused("POST /task/photo", &format!("{{{photo}, {}}}", taken("note", "text", false, "body"))), "'POST /task/photo': input 'note' is in the body, and the body is the file 'photo': beside a file a value is in the query string or the path");
    }

    // `*`: the body of a route in code may hold other keys than the ones named.
    #[test]
    fn an_open_body_is_declared_by_its_marker() {
        const OPEN: &str = r#""*": {"datatype": "jsonb", "is_required": false, "in": "body"}"#;
        let open = written("PUT /note/{id}", entry(&code("note_update", &format!("{{{}, {OPEN}}}", taken("id", "bigint", true, "path")))), false).ok().unwrap().route.input;
        assert!(open.is_open && !open.is_query_open && open.taken.len() == 1 && open.body == Body::Json);
        let refused = |key: &str, work: &str| written(key, entry(work), false).err().unwrap().join("; ");
        assert_eq!(refused("PUT /note", &sql(&format!("{{{OPEN}}}"))), "'PUT /note': input '*' is only for a route in code: a statement takes the values its input names");
        assert_eq!(refused("GET /note", &code("a", &format!("{{{OPEN}}}"))), "'GET /note': input '*' is in the body, and only a POST or PUT route reads one");
        assert_eq!(refused("POST /note", &code("a", &format!("{{{OPEN}, {}}}", taken("photo", "file", true, "body")))), "'POST /note': input '*' is never beside a file (the body is the file 'photo')");
        for wrong in [r#"{"*": {"datatype": "text", "is_required": false, "in": "body"}}"#, r#"{"*": {"datatype": "jsonb", "is_required": true, "in": "body"}}"#, r#"{"*": {"datatype": "jsonb", "is_required": false, "in": "query"}}"#, r#"{"*": true}"#] {
            assert_eq!(refused("POST /note", &code("a", wrong)), "'POST /note': input '*' is written {\"datatype\": \"jsonb\", \"is_required\": false, \"in\": \"body\"}: it says the JSON body may hold other keys than the ones named", "{wrong}");
        }
        // Electron's own routes that serve a page or a file leave the query string to it, and
        // their keys and ids are Electron's to choose
        let page = written("GET /static/{*path}", entry(&code("static_file", &format!(r#"{{{}, "*": {{"datatype": "jsonb", "is_required": false, "in": "query"}}}}"#, taken("path", "text", true, "path")))), true);
        assert!(page.ok().is_some_and(|page| page.route.input.is_query_open && page.route.is_core && page.route.input.has_path()));
        assert!(written("GET /", entry(&code("index", &format!("{{{}}}", taken("role", "smallint", false, "query")))), true).is_ok());
    }

    // Between the routes: one path is written one way, and the code named and the code registered
    // are the same list, each name once, for Electron's functions and the project's alike.
    #[test]
    fn the_routes_agree_with_each_other_and_with_the_code() {
        let id = |name: &str| format!("{{{}}}", taken(name, "bigint", true, "path"));
        let route = |key: &str, work: &str| written(key, entry(work), false).ok().unwrap();
        let core = |key: &str, name: &str| written(key, entry(&code(name, "{}")), true).ok().unwrap();
        let registered = |names: &[&str]| names.iter().map(|name| name.to_string()).collect::<Vec<_>>();
        let whole = [route("GET /task/{id}", &sql(&id("id"))), route("PUT /task/{id}", &sql(&id("id"))), route("GET /task/summary", &sql("{}")), route("POST /report/import", &code("report_import", "{}")), core("GET /health", "health")];
        assert!(together(&whole, &registered(&["health"]), &registered(&["report_import"]), &[]).is_empty());
        assert_eq!(together(&[route("GET /task/{id}", &sql(&id("id"))), route("PUT /task/{task}", &sql(&id("task")))], &[], &[], &[]), ["'PUT /task/{task}': its path is the path of 'GET /task/{id}' with its values named differently: write the same path the same way"]);
        // an entry whose code no program registered: what the files-only program says of every such entry
        assert_eq!(together(&whole[..4], &[], &[], &[]), ["'POST /report/import': code 'report_import' is not a route of this program: a project with routes in code is started by its own program, which names each with .route(\"report_import\", ...) (see GUIDE.md, A route in code)"]);
        assert_eq!(together(&whole[..3], &[], &registered(&["report_import"]), &[]), ["code route 'report_import' is registered by the program (.route) and no entry of api.json names it: a route is served only with its entry"]);
        assert_eq!(together(&[route("POST /a", &code("same", "{}")), route("POST /b", &code("same", "{}"))], &[], &registered(&["same"]), &[]), ["'POST /b': code 'same' is already the work of 'POST /a': one entry names it"]);
        // the same loop for Electron's own, apart from the project's: a name of one is no name of the other
        assert_eq!(together(&whole[4..], &[], &registered(&["health"]), &[]), ["'GET /health': code 'health' is not a function of Electron's: router/mod.rs registers each by its name", "code route 'health' is registered by the program (.route) and no entry of api.json names it: a route is served only with its entry"]);
        assert_eq!(together(&[], &registered(&["health"]), &[], &[]), ["Electron's function 'health' is registered (router/mod.rs) and no entry of its api.json names it: a route is served only with its entry"]);
        assert_eq!(together(&[core("GET /health", "health"), core("GET /info", "health"), route("GET /mine", &code("health", "{}"))], &registered(&["health"]), &registered(&["health"]), &[]), ["'GET /info': code 'health' is already the work of 'GET /health': one entry names it"]);
        // and for Electron's statements: each `sql` its entries name is packed, and each packed
        // is the work of exactly one entry. A project's statement of the same name is its own file
        let in_sql = |key: &str, name: &str, is_core: bool| written(key, entry(&sql("{}").replace(r#""sql": "a""#, &format!(r#""sql": "{name}""#))), is_core).ok().unwrap();
        assert!(together(&[in_sql("GET /a", "sent", true), in_sql("GET /b", "sent", false), in_sql("GET /c", "sent", false)], &[], &[], &["sent"]).is_empty());
        assert_eq!(together(&[in_sql("GET /a", "sent", true)], &[], &[], &[]), ["'GET /a': sql 'sent' is not a statement of Electron's: core.rs packs each by its name"]);
        assert_eq!(together(&[in_sql("GET /a", "sent", true), in_sql("GET /b", "sent", true)], &[], &[], &["sent"]), ["'GET /b': sql 'sent' is already the work of 'GET /a': one entry names it"]);
        assert_eq!(together(&[in_sql("GET /b", "sent", false)], &[], &[], &["sent"]), ["Electron's statement 'sent' is packed (core.rs) and no entry of its api.json names it: a statement is the work of one route"]);
    }
}
