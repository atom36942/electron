// Routes, Electron's and a project's, one kind: an `api.json` entry (Electron's packed). Work: `sql` = one statement (`statement.rs`; project: `sql/<name>.sql`, Electron: packed) or `code` = a registered function (`router/mod.rs`, `electron::Project::route`).
// `input`: each value's datatype; `is_required` only when true (a path value always is); `in` only where the route does not say it (a path brace is the path, a POST or PUT takes the body, a GET or DELETE the query string: so only "query" on a POST or PUT).
// Here: the written entry and its check, and the request handed to the work after `router/input.rs`.
// Entry checks (token, role, rate limit, log, cache) run first; a project route's work decides what a caller may see (`WHERE created_by_id = :caller`): Electron does not look.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Bytes;
use axum::http::{HeaderMap, Method};
use deadpool_postgres::Pool;
use serde_json::Value;

use crate::constant::{tuned, API_METHOD, IMPORT_BODY_BYTES_MAX, MB_BYTES, REQUEST_BODY_BYTES_MAX, REQUEST_BODY_MB, ROUTE_BODY_MB_MAX, POSTGRES_DATATYPE, ROUTE_CALLER, ROUTE_FILE, ROUTE_FOLDER, ROUTE_ID_MIN, ROUTE_INPUT_OPEN, ROUTE_PATH_TAKEN, ROUTE_ROLE};
use crate::function::statement::{self, Allowed, Check, Checked, Statement};
use crate::project::{Call, Handler};
use crate::router::input::{Body, Input, Place, Taken};
use crate::router::middleware::{Entry, User};
use crate::router::response::{ok_raw, Failure};
use crate::App;

const INPUT_KEY: [&str; 3] = ["datatype", "is_required", "in"];
const IN: [(&str, Place); 3] = [("path", Place::Path), ("query", Place::Query), ("body", Place::Body)];

pub enum Work {
    Sql { file: String, is_one_row: bool },
    Code(String),
}

// `is_core`: Electron's own
pub struct Route {
    pub key: String,
    pub method: Method,
    pub path: String,
    pub input: Input,
    pub is_core: bool,
    // the entry's `body_mb`: a project's JSON-body route only
    pub body_mb: Option<usize>,
    // the entry's `core`: a project's copy of this Electron route, doing its work
    pub core: Option<String>,
    // the object route or user read it is (Electron's or a copy), found once when the routes are made: none per request
    pub object: Option<&'static crate::function::access::Route>,
}

impl Route {
    // a file body's (Electron import, or a project's file route by its tunable), a project's JSON body by its `body_mb`, else the usual;
    // the router reads no more, the middleware refuses larger
    pub fn body_bytes_max(&self) -> usize {
        match (self.input.body, self.is_core || self.core.is_some()) {
            (Body::File, true) => IMPORT_BODY_BYTES_MAX,
            (Body::File, false) => tuned().route_file_mb_max * MB_BYTES,
            (Body::Json | Body::None, _) => self.body_mb.map_or(REQUEST_BODY_BYTES_MAX, |mb| mb * MB_BYTES),
        }
    }
}

pub struct Written {
    pub route: Route,
    pub entry: Entry,
    pub work: Work,
}

pub struct Ready {
    pub route: Arc<Route>,
    work: Run,
    // a code route's `check_sql`: asked by the work after its own refusals, which goes on only on its true; on a write of rows,
    // by the work on each row. A statement holds its own (`statement::CHECK_MARK`)
    check: Option<Check>,
}

enum Run {
    Sql(Statement),
    Code(Handler),
}

// past the middleware
pub struct Asked {
    pub user: Option<User>,
    pub path: Vec<(String, String)>,
    pub pairs: Vec<(String, String)>,
    pub body: Bytes,
    pub head: HeaderMap,
    pub address: Option<SocketAddr>,
    // the middleware's, for what is written after the answer (a buffered row's refusal)
    pub request_id: Option<crate::function::log::RequestId>,
}

fn name_is_valid(name: &str) -> bool {
    name.starts_with(|letter: char| letter.is_ascii_lowercase()) && name.chars().all(|letter| letter.is_ascii_lowercase() || letter.is_ascii_digit() || letter == '_')
}

// `{id}`; `{*path}` (rest of the address) is Electron's alone
fn path_value(part: &str) -> Option<&str> {
    part.strip_prefix('{')?.strip_suffix('}')
}

// every problem named. `is_core`: key and id are Electron's to choose (`/`, `/openapi.json`, `/static/{*path}`, id below ROUTE_ID_MIN)
pub fn written(key: &str, entry: Entry, is_core: bool) -> Result<Written, Vec<String>> {
    let mut errors = Vec::new();
    let (method, path) = key.split_once(' ').unwrap_or_default();
    if !is_core {
        let part_is_valid = |part: &str| match path_value(part) {
            Some(name) => name_is_valid(name),
            None => !part.is_empty() && part.chars().all(|letter| letter.is_ascii_lowercase() || letter.is_ascii_digit() || letter == '-' || letter == '_'),
        };
        if !API_METHOD.contains(&method) || path.len() < 2 || !path.strip_prefix('/').is_some_and(|rest| rest.split('/').all(part_is_valid)) {
            errors.push(format!("'{key}': a route of the project's own is {}, a space and a path whose parts between its / are lowercase letters, digits, - and _, or the name of a value in braces ({{id}})", API_METHOD.join(", ")));
        }
        if ROUTE_PATH_TAKEN.iter().any(|taken| path.starts_with(taken)) {
            errors.push(format!("'{key}': a path under {} is Electron's", ROUTE_PATH_TAKEN.join(" or ")));
        }
        if entry.id < ROUTE_ID_MIN {
            errors.push(format!("'{key}': id must be {ROUTE_ID_MIN} or more (the ones below are Electron's)"));
        }
    } else if !API_METHOD.contains(&method) || !path.starts_with('/') {
        errors.push(format!("'{key}': a route is {}, a space and a path", API_METHOD.join(", ")));
    }
    // exactly one of statement or function
    let work = match (&entry.sql, &entry.code) {
        (Some(file), None) => {
            if !name_is_valid(file) {
                errors.push(format!("'{key}': sql names a file of the folder '{ROUTE_FOLDER}' without its ending, in lowercase letters, digits and _ (\"task_summary\" is {ROUTE_FOLDER}/task_summary.sql)"));
            }
            Some(Work::Sql { file: file.clone(), is_one_row: entry.is_one_row })
        }
        (None, Some(name)) => {
            if !name_is_valid(name) {
                errors.push(format!("'{key}': code names a route of the project's program, in lowercase letters, digits and _ (\"report_import\")"));
            }
            if entry.is_one_row {
                errors.push(format!("'{key}': is_one_row is only on a route in SQL (it says how its statement answers): leave it out"));
            }
            Some(Work::Code(name.clone()))
        }
        (Some(_), Some(_)) => {
            errors.push(format!("'{key}': sql and code are both written: a route's work is one of them, the other left out"));
            None
        }
        (None, None) => {
            errors.push(format!("'{key}': is not a route of Electron's, so it is the project's own, and a route's work is sql (a file of the folder '{ROUTE_FOLDER}') or code (a route of the project's program)"));
            None
        }
    };
    let is_code = matches!(work, Some(Work::Code(_)));
    let is_body_read = method == "POST" || method == "PUT";
    // a braced path name comes from the path, no other does; body only on POST/PUT; a file is the whole body
    let in_path: Vec<&str> = path.split('/').filter_map(path_value).map(|name| if is_core { name.trim_start_matches('*') } else { name }).collect();
    let (mut taken, mut is_open, mut is_query_open) = (Vec::new(), false, false);
    let given = &entry.input;
    for (name, value) in given {
        let object = value.as_object();
        let datatype = value.get(INPUT_KEY[0]).and_then(Value::as_str).filter(|datatype| POSTGRES_DATATYPE.contains(datatype) || *datatype == ROUTE_FILE);
        let required = value.get(INPUT_KEY[1]);
        let written_in = value.get(INPUT_KEY[2]);
        let is_shape_valid = object.is_some_and(|object| object.keys().all(|key| INPUT_KEY.contains(&key.as_str()))) && required.is_none_or(Value::is_boolean) && written_in.is_none_or(|written| written.as_str().is_some_and(|written| IN.iter().any(|(word, _)| *word == written)));
        let is_in_path = in_path.contains(&name.as_str());
        // where a value comes from unless written: a path brace, else the body of a POST or PUT, else the query string
        let derived = if is_in_path { Place::Path } else if is_body_read { Place::Body } else { Place::Query };
        let place = written_in.and_then(Value::as_str).and_then(|written| IN.iter().find(|(word, _)| *word == written)).map_or(derived, |(_, place)| *place);
        // `*`: the JSON body may hold unnamed keys (on Electron's page/file routes, the query string: it is the page's)
        if name == ROUTE_INPUT_OPEN {
            match (datatype, object.map(serde_json::Map::len), derived) {
                (Some("jsonb"), Some(1), Place::Body) => is_open = true,
                (Some("jsonb"), Some(1), Place::Query) if is_core => is_query_open = true,
                _ => errors.push(format!("'{key}': input '{ROUTE_INPUT_OPEN}' is written {{\"datatype\": \"jsonb\"}} on a POST or PUT route: it says the JSON body may hold other keys than the ones named")),
            }
            continue;
        }
        let is_name_valid = name_is_valid(name) && (is_core || (name != ROUTE_CALLER && name != ROUTE_ROLE));
        let (Some(datatype), true, true) = (datatype, is_shape_valid, is_name_valid) else {
            errors.push(format!("'{key}': input '{name}' must be a name in lowercase letters, digits and _ (not {ROUTE_CALLER} or {ROUTE_ROLE}, which Electron gives) with {{\"datatype\": one of the datatypes of schema.json or \"{ROUTE_FILE}\"}}, plus \"is_required\": true when it must be sent, and \"in\": \"query\" for a query-string value of a POST or PUT route"));
            continue;
        };
        let is_file = datatype == ROUTE_FILE;
        // a key that says what Electron already knows is left out ('electron format' does it)
        if required == Some(&Value::Bool(false)) {
            errors.push(format!("'{key}': input '{name}': \"is_required\": false says nothing (a value is optional unless written true): leave it out ('electron format' does it)"));
        }
        if is_in_path && required.is_some() {
            errors.push(format!("'{key}': input '{name}' is the path's '{{{name}}}', always sent: leave \"is_required\" out ('electron format' does it)"));
        }
        if written_in.is_some() && (place == derived || (is_file && place == Place::Body)) {
            errors.push(format!("'{key}': input '{name}': \"in\" says what the route already says (a path brace is the path, a POST or PUT takes the body, a GET or DELETE the query string): leave it out ('electron format' does it)"));
        } else if is_in_path != (place == Place::Path) {
            errors.push(if place == Place::Path { format!("'{key}': input '{name}' is in the path, and the path has no '{{{name}}}'") } else { format!("'{key}': input '{name}' is the path's '{{{name}}}': leave \"in\" out") });
        } else if is_file && written_in.is_some() {
            errors.push(format!("'{key}': input '{name}' is a file, the whole body: leave \"in\" out"));
        } else if place == Place::Body && !is_body_read && !is_file {
            errors.push(format!("'{key}': input '{name}' is in the body, and only a POST or PUT route reads one"));
        }
        if is_in_path && is_file {
            errors.push(format!("'{key}': input '{name}' comes from the path, so it is no file"));
        }
        let is_required = is_in_path || required == Some(&Value::Bool(true));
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
    let body = match (taken.iter().any(|taken| taken.place == Place::File), is_body_read) {
        (true, _) => Body::File,
        (false, true) => Body::Json,
        (false, false) => Body::None,
    };
    if let Some(mb) = entry.body_mb {
        if is_core {
            errors.push(format!("'{key}': 'body_mb' is only on a route of the project's own: Electron's routes keep their body cap"));
        } else if body == Body::File {
            errors.push(format!("'{key}': 'body_mb' is not on a file route: its cap is settings.json limit.route_file_mb_max"));
        } else if body == Body::None {
            errors.push(format!("'{key}': 'body_mb' raises the cap of a JSON body, and only a POST or PUT route reads one"));
        } else if (1..=REQUEST_BODY_MB).contains(&mb) {
            errors.push(format!("'{key}': 'body_mb' {mb} says nothing (a body is up to {REQUEST_BODY_MB} MB unless raised): leave it out ('electron format' does it)"));
        } else if mb > ROUTE_BODY_MB_MAX || mb == 0 {
            errors.push(format!("'{key}': 'body_mb' is a whole number from {} to {ROUTE_BODY_MB_MAX}, the body's cap in MB", REQUEST_BODY_MB + 1));
        }
    }
    if let Some(check) = &entry.check_sql {
        if !is_core && entry.core.is_none() {
            errors.push(format!("'{key}': 'check_sql' is only on a route of Electron's: a route of the project's own checks in its own statement or code"));
        } else if !name_is_valid(check) {
            errors.push(format!("'{key}': check_sql names a file of the folder '{ROUTE_FOLDER}' without its ending, in lowercase letters, digits and _ (\"message_check\" is {ROUTE_FOLDER}/message_check.sql)"));
        }
    }
    match work {
        Some(work) if errors.is_empty() => {
            let route = Route { key: key.to_string(), method: method.parse().unwrap_or(Method::GET), path: path.to_string(), input: Input { taken, body, is_open, is_query_open }, is_core, body_mb: entry.body_mb, core: entry.core.clone(), object: None };
            Ok(Written { route, entry, work })
        }
        _ => Err(errors),
    }
}

fn is_work_of(route: &Written, name: &str, is_core: bool) -> bool {
    route.route.is_core == is_core && route.route.core.is_none() && matches!(&route.work, Work::Code(named) if named == name)
}

fn is_statement_of(route: &Written, name: &str) -> bool {
    route.route.is_core && matches!(&route.work, Work::Sql { file, .. } if file == name)
}

// `/task/{id}` and `/task/{task}` are one path. Closed loop for Electron's (`electron`) and project (`project`) functions: each `code` registered, each registered named once. Same for Electron's packed statements (`core::statement_names`). Project statements are files, checked where read (`statement::unused`, `prepare`).
pub fn together(written: &[Written], electron: &[String], project: &[String], statement: &[&str]) -> Vec<String> {
    let mut errors = Vec::new();
    let shape = |path: &str| path.split('/').map(|part| if path_value(part).is_some() { "{}" } else { part }).collect::<Vec<_>>().join("/");
    for (position, Written { route, work, entry }) in written.iter().enumerate() {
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
        // a copy (`core`) does the work of the Electron route it copies, which names it too
        if entry.core.is_some() {
            continue;
        }
        match route.is_core {
            true if !electron.contains(name) => errors.push(format!("'{}': code '{name}' is not a function of Electron's: router/mod.rs registers each by its name", route.key)),
            false if !project.contains(name) => errors.push(format!("'{}': code '{name}' is not a route of this program: a project with routes in code is started by its own program, which names each with .route(\"{name}\", ...) (see 'electron guide code')", route.key)),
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

// statements read and prepared, so a wrong one stops the start; code takes its registered function (Electron's or the program's).
// `row`: by route key, a write of rows' columns (`object::row_columns`): its check_sql is asked of each row
// All prepared together on one connection: every Parse sent before any answer is read, one wait at a far database, not one per statement.
pub async fn prepare(pool: &Pool, written: Vec<Written>, electron: HashMap<String, Handler>, project: HashMap<String, Handler>, row: &HashMap<String, statement::Columns>) -> Result<Vec<Ready>, Vec<String>> {
    let is_prepared = written.iter().any(|Written { entry, work, .. }| matches!(work, Work::Sql { .. }) || entry.check_sql.is_some());
    let client = if is_prepared { Some(pool.get().await.map_err(|error| vec![format!("postgres cannot be reached: {error}")])?) } else { None };
    let client = client.as_ref();
    let (electron, project) = (&electron, &project);
    let prepared = futures_util::future::join_all(written.into_iter().map(|Written { mut route, entry, work }| async move {
        route.object = crate::function::access::route(&route.key);
        // the check alone first, so a wrong one is named as such; a statement then holds it, code asks it
        let check = match &entry.check_sql {
            Some(file) => statement::prepare_check(client.expect("taken when a route has a statement"), &route, &entry, file, row.get(&route.key).map(Vec::as_slice)).await.map(Some),
            None => Ok(None),
        };
        if let (Work::Sql { .. }, Err(error)) = (&work, &check) {
            return (route, Err(error.clone()), Ok(None));
        }
        let ready = match work {
            Work::Sql { file, is_one_row } => statement::prepare(client.expect("taken when a route has a statement"), &route, &entry, &file, is_one_row).await.map(Run::Sql),
            // a copy (`core`) takes the function of the Electron route it copies
            Work::Code(name) => if route.is_core || route.core.is_some() { electron } else { project }.get(&name).cloned().map(Run::Code).ok_or_else(|| format!("'{}': code '{name}' is not registered", route.key)),
        };
        let check = check.map(|check| check.filter(|_| matches!(ready, Ok(Run::Code(_)))));
        (route, ready, check)
    }))
    .await;
    let (mut routes, mut errors) = (Vec::new(), Vec::new());
    for (route, ready, check) in prepared {
        match (ready, check) {
            (Ok(work), Ok(check)) => routes.push(Ready { route: Arc::new(route), work, check }),
            (ready, check) => errors.extend(ready.err().into_iter().chain(check.err())),
        }
    }
    if errors.is_empty() { Ok(routes) } else { Err(errors) }
}

// input read per `input`, typed; a statement gets values as text, a function gets them handed, with its check to ask
pub async fn answer(app: &App, ready: &Ready, asked: Asked) -> Result<axum::response::Response, Failure> {
    let Asked { user, path, pairs, body, head, address, request_id } = asked;
    let route = &ready.route;
    let sent = route.input.read(path, pairs, body)?;
    let text = || -> Vec<Option<String>> { route.input.taken.iter().zip(&sent.value).map(|(taken, given)| given.clone().map(|given| statement::text(taken, given))).collect() };
    match &ready.work {
        Run::Sql(statement) => Ok(ok_raw(statement::rows(app, route, statement, user.as_ref(), &text(), sent.file.as_deref()).await?)),
        Run::Code(handler) => {
            let (allowed, checked) = match &ready.check {
                Some(Check::Once(check)) => (Allowed::new(app.clone(), route.clone(), check.clone(), user.clone(), text(), sent.file.clone()), None),
                Some(Check::Rows(check)) => (Allowed::none(), Some(Checked::new(check.clone(), route, user.as_ref(), &text()))),
                None => (Allowed::none(), None),
            };
            let is_asked = allowed.is_asked();
            let input = sent.value.into_iter().map(|given| given.map(|given| given.value)).collect();
            let answer = handler(Call::new(app.clone(), route.clone(), user, input, sent.rest, sent.file, head, address, request_id, checked, allowed)).await?;
            if !is_asked() {
                eprintln!("electron: route '{}' answered without asking its check_sql: its function asks it (Call::allowed) after its own refusals", route.key);
                return Err(Failure::internal());
            }
            answer.response(&route.key)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ENTRY: &str = r#""id": 1000, "is_public": true"#;

    fn entry(work: &str) -> Entry {
        serde_json::from_str(&format!("{{{ENTRY}, {work}}}")).expect("every key of the entry is written")
    }

    fn sql(input: &str) -> String {
        format!(r#""sql": "a", "input": {input}"#)
    }

    fn code(name: &str, input: &str) -> String {
        format!(r#""code": "{name}", "input": {input}"#)
    }

    // a value as written: `is_required` only when true, `in` only where given
    fn taken(name: &str, datatype: &str, is_required: bool, place: &str) -> String {
        let required = if is_required { r#", "is_required": true"# } else { "" };
        let at = if place.is_empty() { String::new() } else { format!(r#", "in": "{place}""#) };
        format!(r#""{name}": {{"datatype": "{datatype}"{required}{at}}}"#)
    }

    #[test]
    fn every_problem_of_a_route_written_is_named() {
        let good = written("GET /task/summary", entry(&format!(r#""sql": "task_summary", "input": {{{}}}"#, taken("status", "smallint", false, ""))), false).ok().unwrap();
        assert!(matches!(&good.work, Work::Sql { file, is_one_row: false } if file == "task_summary") && good.route.input.taken.len() == 1 && good.entry.id == 1000 && !good.route.is_core);
        let in_code = written("POST /report/import", entry(&code("report_import", "{}")), false).ok().unwrap();
        assert!(matches!(&in_code.work, Work::Code(name) if name == "report_import") && (in_code.route.method.as_str(), in_code.route.path.as_str()) == ("POST", "/report/import"));
        let refused = |key: &str, work: &str| written(key, entry(work), false).err().unwrap().join("; ");
        assert!(refused("GET /nothing", r#""input": {}"#).contains("'GET /nothing': is not a route of Electron's, so it is the project's own, and a route's work is sql (a file of the folder 'sql') or code (a route of the project's program)"));
        assert!(refused("GET /a", r#""sql": "a", "code": "a", "input": {}, "is_one_row": true"#).contains("sql and code are both written"));
        assert!(refused("GET /a", r#""code": "a", "input": {}, "is_one_row": true"#).contains("is_one_row is only on a route in SQL"));
        assert!(refused("GET /a", r#""code": "Not-A-Name", "input": {}"#).contains("code names a route of the project's program"));
        assert!(refused("GET /a", r#""sql": "../a", "input": {}, "is_one_row": true"#).contains("sql names a file of the folder 'sql'"));
        assert!(refused("PATCH /task", &sql("{}")).contains("is GET, POST, PUT, DELETE, a space and a path"));
        assert!(refused("GET /task/{Id}", &sql("{}")).contains("or the name of a value in braces"));
        assert!(refused("GET /page/mine", &sql("{}")).contains("a path under /page/ or /static/ is Electron's"));
        assert!(written("GET /a", serde_json::from_str(&format!("{{{}, {}}}", ENTRY.replace("1000", "5"), sql("{}"))).unwrap(), false).err().unwrap()[0].contains("id must be 1000 or more"));
        // a real datatype, known keys of the right kind, never a name Electron gives
        // body_mb: a project's JSON-body route, 3 to 50
        assert_eq!(written("POST /a", entry(&format!(r#"{}, "body_mb": 5"#, sql("{}"))), false).ok().unwrap().route.body_bytes_max(), 5 * MB_BYTES);
        assert!(refused("POST /a", &format!(r#"{}, "body_mb": 2"#, sql("{}"))).contains("'POST /a': 'body_mb' 2 says nothing (a body is up to 2 MB unless raised): leave it out ('electron format' does it)"));
        for wrong in [0, 51] {
            assert!(refused("POST /a", &format!(r#"{}, "body_mb": {wrong}"#, sql("{}"))).contains("'POST /a': 'body_mb' is a whole number from 3 to 50, the body's cap in MB"), "{wrong}");
        }
        assert!(refused("GET /a", &format!(r#"{}, "body_mb": 5"#, sql("{}"))).contains("'GET /a': 'body_mb' raises the cap of a JSON body, and only a POST or PUT route reads one"));
        assert!(refused("POST /a", &format!(r#"{}, "body_mb": 5"#, sql(&format!("{{{}}}", taken("photo", "file", true, ""))))).contains("'body_mb' is not on a file route"));
        assert!(written("POST /signup", entry(&format!(r#"{}, "body_mb": 5"#, code("signup", "{}"))), true).err().unwrap()[0].contains("'POST /signup': 'body_mb' is only on a route of the project's own"));
        // check_sql: Electron's routes only, a file name
        assert!(written("POST /my/logout", entry(&format!(r#"{}, "check_sql": "message_check""#, code("a", "{}"))), true).is_ok());
        assert_eq!(refused("POST /a", &format!(r#"{}, "check_sql": "a_check""#, sql("{}"))), "'POST /a': 'check_sql' is only on a route of Electron's: a route of the project's own checks in its own statement or code");
        assert!(written("POST /my/logout", entry(&format!(r#"{}, "check_sql": "../a""#, code("a", "{}"))), true).err().unwrap()[0].contains("check_sql names a file of the folder 'sql'"));
        for wrong in [r#"{"x": "smallint"}"#, r#"{"x": {"datatype": "varchar"}}"#, r#"{"x": {"is_required": true}}"#, r#"{"x": {"datatype": "text", "is_required": "yes"}}"#, r#"{"x": {"datatype": "text", "in": "header"}}"#, r#"{"x": {"datatype": "text", "default": 1}}"#, r#"{"caller": {"datatype": "bigint"}}"#] {
            assert!(refused("GET /a", &sql(wrong)).contains("must be a name in lowercase letters, digits and _ (not caller or role, which Electron gives) with {\"datatype\": one of the datatypes of schema.json or \"file\"}"), "{wrong}");
        }
    }

    #[test]
    fn a_value_is_in_the_path_the_query_string_or_the_body() {
        let places = |key: &str, input: &str| written(key, entry(&sql(input)), false).ok().unwrap().route.input;
        let is = |input: &Input, expected: &[(&str, Place, bool)], body: Body| input.body == body && input.taken.len() == expected.len() && input.taken.iter().zip(expected).all(|(taken, (wanted, at, is_required))| taken.name == *wanted && taken.place == *at && taken.is_required == *is_required);
        let id = taken("id", "bigint", false, "");
        let photo = taken("photo", "file", true, "");
        // the route says where: path brace, GET/DELETE query string, POST/PUT body; a path value always required
        assert!(is(&places("GET /task/{id}", &format!("{{{id}, {}}}", taken("note", "text", false, ""))), &[("id", Place::Path, true), ("note", Place::Query, false)], Body::None));
        assert!(is(&places("DELETE /task", &format!("{{{}}}", taken("id", "bigint", true, ""))), &[("id", Place::Query, true)], Body::None));
        // POST/PUT: the body, unless "in": "query"
        assert!(is(&places("PUT /task/{id}/close", &format!("{{{id}, {}, {}}}", taken("note", "text", false, ""), taken("owner", "text", false, "query"))), &[("id", Place::Path, true), ("note", Place::Body, false), ("owner", Place::Query, false)], Body::Json));
        // file body: other values in the query string or path
        assert!(is(&places("POST /task/{id}/photo", &format!("{{{id}, {}, {photo}}}", taken("note", "text", false, "query"))), &[("id", Place::Path, true), ("note", Place::Query, false), ("photo", Place::File, true)], Body::File));
        let refused = |key: &str, input: &str| written(key, entry(&sql(input)), false).err().unwrap().join("; ");
        assert!(refused("GET /task/{id}", &format!("{{{}}}", taken("note", "text", false, ""))).contains("the path's '{id}' is not in the route's input"));
        assert!(refused("GET /task/{id}/{id}", &format!("{{{id}}}")).contains("the path names '{id}' twice"));
        // a key that says what the route says is refused
        assert_eq!(refused("GET /task/{id}", &format!("{{{}}}", taken("id", "bigint", true, ""))), "'GET /task/{id}': input 'id' is the path's '{id}', always sent: leave \"is_required\" out ('electron format' does it)");
        assert_eq!(refused("GET /task", r#"{"note": {"datatype": "text", "is_required": false}}"#), "'GET /task': input 'note': \"is_required\": false says nothing (a value is optional unless written true): leave it out ('electron format' does it)");
        for (key, place) in [("GET /task/{id}", "path"), ("GET /task", "query"), ("POST /task", "body")] {
            let name = if place == "path" { "id" } else { "note" };
            assert!(refused(key, &format!("{{{}}}", taken(name, "text", false, place))).contains("\"in\" says what the route already says"), "{key}");
        }
        assert_eq!(refused("GET /task/{id}", &format!("{{{}}}", taken("id", "bigint", false, "query"))), "'GET /task/{id}': input 'id' is the path's '{id}': leave \"in\" out");
        assert_eq!(refused("POST /task", &format!("{{{}}}", taken("id", "bigint", true, "path"))), "'POST /task': input 'id' is in the path, and the path has no '{id}'");
        assert_eq!(refused("GET /task", &format!("{{{}}}", taken("note", "text", false, "body"))), "'GET /task': input 'note' is in the body, and only a POST or PUT route reads one");
        assert!(refused("GET /task/photo", &format!("{{{photo}}}")).contains("a file is the body of a POST or PUT route"));
        assert!(refused("POST /task/photo", &format!("{{{photo}, {}}}", taken("other", "file", false, ""))).contains("at most one input is a file"));
        assert_eq!(refused("POST /task/photo", &format!("{{{}}}", taken("photo", "file", true, "query"))), "'POST /task/photo': input 'photo' is a file, the whole body: leave \"in\" out");
        assert_eq!(refused("POST /task/photo", &format!("{{{photo}, {}}}", taken("note", "text", false, ""))), "'POST /task/photo': input 'note' is in the body, and the body is the file 'photo': beside a file a value is in the query string or the path");
    }

    #[test]
    fn an_open_body_is_declared_by_its_marker() {
        const OPEN: &str = r#""*": {"datatype": "jsonb"}"#;
        let open = written("PUT /note/{id}", entry(&code("note_update", &format!("{{{}, {OPEN}}}", taken("id", "bigint", false, "")))), false).ok().unwrap().route.input;
        assert!(open.is_open && !open.is_query_open && open.taken.len() == 1 && open.body == Body::Json);
        let refused = |key: &str, work: &str| written(key, entry(work), false).err().unwrap().join("; ");
        assert_eq!(refused("PUT /note", &sql(&format!("{{{OPEN}}}"))), "'PUT /note': input '*' is only for a route in code: a statement takes the values its input names");
        assert_eq!(refused("GET /note", &code("a", &format!("{{{OPEN}}}"))), "'GET /note': input '*' is written {\"datatype\": \"jsonb\"} on a POST or PUT route: it says the JSON body may hold other keys than the ones named");
        assert_eq!(refused("POST /note", &code("a", &format!("{{{OPEN}, {}}}", taken("photo", "file", true, "")))), "'POST /note': input '*' is never beside a file (the body is the file 'photo')");
        for wrong in [r#"{"*": {"datatype": "text"}}"#, r#"{"*": {"datatype": "jsonb", "is_required": true}}"#, r#"{"*": {"datatype": "jsonb", "in": "query"}}"#, r#"{"*": true}"#] {
            assert_eq!(refused("POST /note", &code("a", wrong)), "'POST /note': input '*' is written {\"datatype\": \"jsonb\"} on a POST or PUT route: it says the JSON body may hold other keys than the ones named", "{wrong}");
        }
        // Electron's page/file routes leave the query string to the page; their keys and ids are Electron's to choose
        let page = written("GET /static/{*path}", entry(&code("static_file", &format!(r#"{{{}, "*": {{"datatype": "jsonb"}}}}"#, taken("path", "text", false, "")))), true);
        assert!(page.ok().is_some_and(|page| page.route.input.is_query_open && page.route.is_core && page.route.input.has_path()));
        assert!(written("GET /", entry(&code("index", &format!("{{{}}}", taken("role", "smallint", false, "")))), true).is_ok());
    }

    // one path one way; named and registered code the same list, each once
    #[test]
    fn the_routes_agree_with_each_other_and_with_the_code() {
        let id = |name: &str| format!("{{{}}}", taken(name, "bigint", false, ""));
        let route = |key: &str, work: &str| written(key, entry(work), false).ok().unwrap();
        let core = |key: &str, name: &str| written(key, entry(&code(name, "{}")), true).ok().unwrap();
        let registered = |names: &[&str]| names.iter().map(|name| name.to_string()).collect::<Vec<_>>();
        let whole = [route("GET /task/{id}", &sql(&id("id"))), route("PUT /task/{id}", &sql(&id("id"))), route("GET /task/summary", &sql("{}")), route("POST /report/import", &code("report_import", "{}")), core("GET /health", "health")];
        assert!(together(&whole, &registered(&["health"]), &registered(&["report_import"]), &[]).is_empty());
        assert_eq!(together(&[route("GET /task/{id}", &sql(&id("id"))), route("PUT /task/{task}", &sql(&id("task")))], &[], &[], &[]), ["'PUT /task/{task}': its path is the path of 'GET /task/{id}' with its values named differently: write the same path the same way"]);
        // what the files-only program says of every code entry
        assert_eq!(together(&whole[..4], &[], &[], &[]), ["'POST /report/import': code 'report_import' is not a route of this program: a project with routes in code is started by its own program, which names each with .route(\"report_import\", ...) (see 'electron guide code')"]);
        assert_eq!(together(&whole[..3], &[], &registered(&["report_import"]), &[]), ["code route 'report_import' is registered by the program (.route) and no entry of api.json names it: a route is served only with its entry"]);
        assert_eq!(together(&[route("POST /a", &code("same", "{}")), route("POST /b", &code("same", "{}"))], &[], &registered(&["same"]), &[]), ["'POST /b': code 'same' is already the work of 'POST /a': one entry names it"]);
        // Electron's loop apart from the project's: names never cross
        assert_eq!(together(&whole[4..], &[], &registered(&["health"]), &[]), ["'GET /health': code 'health' is not a function of Electron's: router/mod.rs registers each by its name", "code route 'health' is registered by the program (.route) and no entry of api.json names it: a route is served only with its entry"]);
        assert_eq!(together(&[], &registered(&["health"]), &[], &[]), ["Electron's function 'health' is registered (router/mod.rs) and no entry of its api.json names it: a route is served only with its entry"]);
        assert_eq!(together(&[core("GET /health", "health"), core("GET /info", "health"), route("GET /mine", &code("health", "{}"))], &registered(&["health"]), &registered(&["health"]), &[]), ["'GET /info': code 'health' is already the work of 'GET /health': one entry names it"]);
        // Electron's statements: each named `sql` packed, each packed named once; a same-named project statement is its own file
        let in_sql = |key: &str, name: &str, is_core: bool| written(key, entry(&sql("{}").replace(r#""sql": "a""#, &format!(r#""sql": "{name}""#))), is_core).ok().unwrap();
        assert!(together(&[in_sql("GET /a", "sent", true), in_sql("GET /b", "sent", false), in_sql("GET /c", "sent", false)], &[], &[], &["sent"]).is_empty());
        assert_eq!(together(&[in_sql("GET /a", "sent", true)], &[], &[], &[]), ["'GET /a': sql 'sent' is not a statement of Electron's: core.rs packs each by its name"]);
        assert_eq!(together(&[in_sql("GET /a", "sent", true), in_sql("GET /b", "sent", true)], &[], &[], &["sent"]), ["'GET /b': sql 'sent' is already the work of 'GET /a': one entry names it"]);
        assert_eq!(together(&[in_sql("GET /b", "sent", false)], &[], &[], &["sent"]), ["Electron's statement 'sent' is packed (core.rs) and no entry of its api.json names it: a statement is the work of one route"]);
    }
}
