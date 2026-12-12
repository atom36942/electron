// `electron test`: runs the project's `tests.json` against itself (`electron guide test`). Never on the `.env` database:
// makes a throwaway database on the same server, starts the project in-process on a free local port, calls over HTTP,
// drops the database at the end, also on refused start, panic or Ctrl+C.

use std::collections::HashMap;

use serde_json::{json, Map, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::command::{self, stop_with};
use crate::constant::{API_METHOD, POSTGRES_NAME_LENGTH_MAX, ROOT_USER_ID, ROOT_USER_ROLE, ROOT_USER_USERNAME, ROUTE_FILE, USERNAME_LENGTH_MAX, USERNAME_LENGTH_MIN, TESTS_FILE, TEST_ANSWER_SHOWN_CHARS_MAX, TEST_BIND_ADDRESS, TEST_CALL_TIMEOUT_SEC, TEST_DATABASE_PREFIX, TEST_EXIT_FAILED, TEST_LOCAL_HOST, TEST_URL_SCHEME, TEST_EXIT_NOT_RUN, TEST_EXIT_PASSED, TEST_MAINTENANCE_DATABASE, TEST_PASSWORD_BYTES};
use crate::project::Project;
use crate::router::middleware::Api;

// allowed keys of the file, a user, a step, and those required; any other left out means nothing, written as nothing is refused
const FILE_KEY: [&str; 2] = ["user", "test"];
const FILE_REQUIRED: [&str; 1] = ["test"];
const USER_KEY: [&str; 2] = ["role", "permissions"];
const USER_REQUIRED: [&str; 1] = ["role"];
const STEP_KEY: [&str; 7] = ["as", "call", "query", "body", "status", "answer", "keep"];
const STEP_REQUIRED: [&str; 2] = ["call", "status"];
// `{ravi.id}`: a test user's id (`{admin.id}` the root user's)
const ID_SUFFIX: &str = ".id";
// (`electron guide inputs`)
const METHOD_WITHOUT_BODY: [&str; 2] = ["GET", "DELETE"];

// nobody (no token), root, or a `tests.json` user
enum Caller {
    Nobody,
    Root,
    User(String),
}

struct Step {
    caller: Caller,
    call: String,
    query: Map<String, Value>,
    body: Option<Value>,
    status: u16,
    answer: Option<Value>,
    keep: Vec<(String, String)>,
}

struct User {
    name: String,
    role: i16,
    permissions: Vec<i32>,
}

struct Tests {
    user: Vec<User>,
    test: Vec<(String, Vec<Step>)>,
}

// Failed step: where (`status`, `answer.message.id`, `keep.task_id`, `call`), expected vs got, the answer (cut).
struct Failure {
    test: String,
    step: usize,
    call: String,
    at: String,
    expected: Value,
    got: Value,
    answer: String,
}

// returns the exit code
pub async fn run(project: Project) -> i32 {
    let not_run = |problems: Vec<String>| -> ! { stop_with(&problems, TEST_EXIT_NOT_RUN) };
    let text = std::fs::read_to_string(TESTS_FILE).unwrap_or_else(|error| not_run(vec![format!("'{TESTS_FILE}' cannot be read: {error} (see 'electron guide test')")]));
    let mut read = crate::start::read(project).unwrap_or_else(|problems| not_run(problems));
    let tests = parse(&text, &read.loaded.api).unwrap_or_else(|problems| not_run(problems.into_iter().map(|problem| format!("'{TESTS_FILE}': {problem}")).collect()));
    local(&read.loaded.config.config_postgres_url).unwrap_or_else(|problem| not_run(vec![problem]));
    let (url, name, maintenance) = throwaway(&read.loaded.config.config_postgres_url).unwrap_or_else(|problem| not_run(vec![problem]));
    if let Err(problem) = database(&maintenance, &format!("CREATE DATABASE \"{name}\"")).await {
        not_run(vec![format!("the tests need a database of their own on the server of 'config_postgres_url', and it cannot be made ({problem}): point .env at a local Postgres server where its user may create databases (see 'electron guide test')")]);
    }
    // from here the database is dropped whatever happens
    read.loaded.config.config_postgres_url = url;
    read.loaded.config.is_read_only = false;
    let running = tokio::spawn(async move {
        let (pool, health) = crate::start::connect(&read.loaded.config).await?;
        let listener = tokio::net::TcpListener::bind((TEST_BIND_ADDRESS, 0)).await.map_err(|error| vec![format!("no local port can be opened: {error}")])?;
        let port = listener.local_addr().map_err(|error| vec![format!("no local port can be opened: {error}")])?.port();
        let ready = crate::start::prepare(read, pool, health).await?;
        let app = ready.app.clone();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(crate::start::serve_until(ready, listener, async move { let _ = stopped.await; }, false));
        let result = match users(&app.pool, &tests.user).await {
            Ok(ids) => Ok(calls(port, &app.config.config_token_secret_key, &app.pool, &ids, &tests.test).await),
            Err(problem) => Err(vec![problem]),
        };
        let _ = stop.send(());
        let _ = server.await;
        result.map(|failures| (tests.test.len(), failures))
    });
    let outcome = tokio::select! {
        joined = running => match joined {
            Ok(outcome) => outcome,
            Err(error) => Err(vec![format!("the test run stopped: {}", panic_text(error))]),
        },
        _ = tokio::signal::ctrl_c() => Err(vec!["the test run was stopped (Ctrl+C)".to_string()]),
    };
    let dropped = database(&maintenance, &format!("DROP DATABASE IF EXISTS \"{name}\" WITH (FORCE)")).await.map_err(|problem| format!("the test database '{name}' cannot be dropped ({problem}): drop it by hand"));
    let (count, failures) = match (outcome, dropped) {
        (Err(mut problems), dropped) => {
            problems.extend(dropped.err());
            not_run(problems)
        }
        (Ok(_), Err(problem)) => not_run(vec![problem]),
        (Ok(done), Ok(())) => done,
    };
    let passed = count - failures.len();
    if command::is_json() {
        command::answer(&json!({"ok": failures.is_empty(), "passed": passed, "failed": failures.len(), "failures": failures.iter().map(|failure| json!({"test": failure.test, "step": failure.step, "call": failure.call, "at": failure.at, "expected": failure.expected, "got": failure.got, "answer": failure.answer})).collect::<Vec<_>>()}));
    } else {
        for failure in &failures {
            println!("FAIL '{}' step {} {}: {} expected {}, got {}; answer {}", failure.test, failure.step, failure.call, failure.at, failure.expected, failure.got, failure.answer);
        }
        println!("tests: {passed} passed, {} failed", failures.len());
    }
    if failures.is_empty() { TEST_EXIT_PASSED } else { TEST_EXIT_FAILED }
}

fn panic_text(error: tokio::task::JoinError) -> String {
    match error.try_into_panic() {
        Ok(panic) => panic.downcast_ref::<String>().cloned().or_else(|| panic.downcast_ref::<&str>().map(|text| text.to_string())).unwrap_or_else(|| "a panic".to_string()),
        Err(error) => error.to_string(),
    }
}

// Local server only: the run creates/drops databases, never allowed on hosted (production). Read as the connection reads it
// (`tokio_postgres::Config`: `host` and `hostaddr` parameters, percent-decoded): every host must be `TEST_LOCAL_HOST` or a
// socket folder, every `hostaddr` a loopback address.
fn local(postgres_url: &str) -> Result<(), String> {
    let refused = |what: &str| format!("'config_postgres_url' {what}: electron test makes and drops databases on its server, so it runs only on a local Postgres ({}, or a unix socket), never a hosted one: point .env at a local server (see 'electron guide test')", TEST_LOCAL_HOST.join(", "));
    // never echo the URL: an unreadable one may hold its password anywhere
    let config = Some(postgres_url).filter(|url| TEST_URL_SCHEME.iter().any(|scheme| url.starts_with(scheme))).and_then(|url| url.parse::<tokio_postgres::Config>().ok()).ok_or_else(|| refused("is no URL whose host can be read"))?;
    let hosted = config.get_hosts().iter().find_map(|host| match host {
        tokio_postgres::config::Host::Tcp(name) if !TEST_LOCAL_HOST.contains(&name.as_str()) => Some(name.clone()),
        _ => None,
    });
    match hosted.or_else(|| config.get_hostaddrs().iter().find(|address| !address.is_loopback()).map(ToString::to_string)) {
        Some(host) => Err(refused(&format!("names the host '{host}'"))),
        None => Ok(()),
    }
}

// (test db URL, name, maintenance db URL); name `<prefix><.env database>_<random>`, within Postgres name length.
fn throwaway(postgres_url: &str) -> Result<(String, String, String), String> {
    let (address, options) = postgres_url.split_once('?').map_or((postgres_url, None), |(address, options)| (address, Some(options)));
    let named = address.split_once("://").and_then(|(_, rest)| rest.split_once('/')).map(|(_, database)| database).filter(|database| !database.is_empty());
    let Some(database) = named else { return Err("'config_postgres_url' names no database: the tests' own is made beside it (see 'electron guide test')".to_string()) };
    let server = &address[..address.len() - database.len() - 1];
    let suffix = format!("_{:016x}", { let mut bytes = [0u8; 8]; getrandom::fill(&mut bytes).expect("the system gives random bytes"); u64::from_ne_bytes(bytes) });
    let mut name: String = format!("{TEST_DATABASE_PREFIX}{database}").chars().map(|letter| if letter.is_ascii_alphanumeric() { letter.to_ascii_lowercase() } else { '_' }).collect();
    name.truncate(POSTGRES_NAME_LENGTH_MAX - suffix.len());
    name.push_str(&suffix);
    let url = |database: &str| format!("{server}/{database}{}", options.map(|options| format!("?{options}")).unwrap_or_default());
    let (made, maintenance) = (url(&name), url(TEST_MAINTENANCE_DATABASE));
    // as the connection reads them: a `dbname` parameter would put the run on another database (the one of .env)
    let reads = |url: &str| url.parse::<tokio_postgres::Config>().ok().and_then(|config| config.get_dbname().map(str::to_string));
    if reads(&made).as_deref() != Some(name.as_str()) || reads(&maintenance).as_deref() != Some(TEST_MAINTENANCE_DATABASE) {
        return Err("'config_postgres_url' names its database again in a parameter (dbname): name it only in the path, so the tests' own is made beside it (see 'electron guide test')".to_string());
    }
    Ok((made, name, maintenance))
}

// on the maintenance db: create/drop the test db
async fn database(maintenance: &str, statement: &str) -> Result<(), String> {
    let pool = crate::postgres::pool_create(maintenance, false, 1, false)?;
    let client = pool.get().await.map_err(|error| error.to_string())?;
    client.batch_execute(statement).await.map_err(|error| crate::postgres::described(&error))
}

// checked against routes, every problem named, nothing run
fn parse(text: &str, api: &Api) -> Result<Tests, Vec<String>> {
    let file = crate::core::written(text, "tests file")?;
    let mut errors = keys(&file, &FILE_KEY, &FILE_REQUIRED, "");
    let mut user = Vec::new();
    match file.get("user") {
        None => {}
        Some(users) if crate::core::is_nothing(users) => {}
        Some(Value::Object(users)) => {
            for (name, value) in users {
                let at = format!("user '{name}'");
                let Value::Object(value) = value else {
                    errors.push(format!("{at} must be {{\"role\": 2, \"permissions\": [\"<route>\"]}}"));
                    continue;
                };
                errors.extend(keys(value, &USER_KEY, &USER_REQUIRED, &format!("{at}: ")));
                if !is_name(name) || name == ROOT_USER_USERNAME || !(USERNAME_LENGTH_MIN..=USERNAME_LENGTH_MAX).contains(&name.chars().count()) {
                    errors.push(format!("{at}: a user is named in lowercase letters, digits and _, starting with a letter, {USERNAME_LENGTH_MIN} to {USERNAME_LENGTH_MAX} characters (a username), and is not '{ROOT_USER_USERNAME}' (the root user, named by \"as\": \"{ROOT_USER_USERNAME}\")"));
                }
                let role = value.get("role").and_then(Value::as_i64).and_then(|role| i16::try_from(role).ok()).filter(|role| *role > ROOT_USER_ROLE);
                if role.is_none() {
                    errors.push(format!("{at}: role must be a whole number from {} to {}", ROOT_USER_ROLE + 1, i16::MAX));
                }
                let mut permissions = Vec::new();
                match value.get("permissions") {
                    None => {}
                    Some(keys) if crate::core::is_nothing(keys) => {}
                    Some(Value::Array(keys)) => {
                        for key in keys {
                            match key.as_str().and_then(|key| api.get(key).filter(|entry| entry.is_permission).map(|entry| (key, entry.id))) {
                                Some((_, id)) if permissions.contains(&i32::from(id)) => errors.push(format!("{at}: permission {key} is listed twice")),
                                Some((_, id)) => permissions.push(i32::from(id)),
                                None => errors.push(format!("{at}: permission {key} is no route with is_permission true")),
                            }
                        }
                    }
                    _ => errors.push(format!("{at}: permissions must be a list of route keys with is_permission true (left out for none)")),
                }
                user.push(User { name: name.clone(), role: role.unwrap_or_default(), permissions });
            }
        }
        _ => errors.push("user must be an object of users by name (left out for none)".to_string()),
    }
    let mut test = Vec::new();
    match file.get("test") {
        Some(Value::Object(tests)) if !tests.is_empty() => {
            for (name, steps) in tests {
                match steps {
                    Value::Array(steps) if !steps.is_empty() => {
                        let mut kept: Vec<String> = Vec::new();
                        let mut read = Vec::new();
                        for (index, step) in steps.iter().enumerate() {
                            let at = format!("'{name}': step {}: ", index + 1);
                            match step_read(step, api, &user, &mut kept) {
                                Ok(step) => read.push(step),
                                Err(problems) => errors.extend(problems.into_iter().map(|problem| format!("{at}{problem}"))),
                            }
                        }
                        test.push((name.clone(), read));
                    }
                    _ => errors.push(format!("'{name}': a test is a list of one step or more")),
                }
            }
        }
        _ => errors.push("test must be an object of tests by name, one at least".to_string()),
    }
    if errors.is_empty() { Ok(Tests { user, test }) } else { Err(errors) }
}

// for the guide's example (`core::tests`)
#[cfg(test)]
pub fn parse_count(text: &str, api: &Api) -> Result<(usize, usize), Vec<String>> {
    parse(text, api).map(|tests| (tests.user.len(), tests.test.len()))
}

// only `allowed` keys, every `required` one; one not required written as nothing is refused (`electron format` drops it)
fn keys(object: &Map<String, Value>, allowed: &[&str], required: &[&str], at: &str) -> Vec<String> {
    let mut errors: Vec<String> = required.iter().filter(|key| !object.contains_key(**key)).map(|key| format!("{at}missing key '{key}'")).collect();
    for (key, value) in object {
        if !allowed.contains(&key.as_str()) {
            errors.push(format!("{at}unknown key '{key}'"));
        } else if !required.contains(&key.as_str()) && crate::core::is_nothing(value) {
            errors.push(format!("{at}'{key}' says nothing (null, false, [] or {{}}): leave it out, a missing key means nothing ('electron format' does it)"));
        }
    }
    errors
}

fn is_name(name: &str) -> bool {
    name.starts_with(|letter: char| letter.is_ascii_lowercase()) && name.chars().all(|letter| letter.is_ascii_lowercase() || letter.is_ascii_digit() || letter == '_')
}

// `kept`: names earlier steps keep, usable as `{name}`; this step's are added.
fn step_read(step: &Value, api: &Api, users: &[User], kept: &mut Vec<String>) -> Result<Step, Vec<String>> {
    let Value::Object(step) = step else { return Err(vec![format!("a step is an object of {}", STEP_KEY.join(", "))]) };
    let mut errors = keys(step, &STEP_KEY, &STEP_REQUIRED, "");
    if !errors.is_empty() {
        return Err(errors);
    }
    let nothing = Value::Null;
    let key = |name: &str| step.get(name).unwrap_or(&nothing);
    let caller = match key("as") {
        Value::Null => Caller::Nobody,
        Value::String(name) if name == ROOT_USER_USERNAME => Caller::Root,
        Value::String(name) if users.iter().any(|user| &user.name == name) => Caller::User(name.clone()),
        other => {
            errors.push(format!("'as' must be \"{ROOT_USER_USERNAME}\" or a user of 'user' (left out: no token), got {other}"));
            Caller::Nobody
        }
    };
    let call = step["call"].as_str().unwrap_or_default().to_string();
    match call.split_once(' ') {
        Some((method, path)) if API_METHOD.contains(&method) && path.starts_with('/') && !path.contains('?') => match api.iter().find(|(key, _)| is_route(key, method, path)) {
            None => errors.push(format!("'call' {call} is no route of api.json (Electron's or the project's)")),
            Some((key, entry)) => {
                if entry.input.iter().any(|(_, input)| input["datatype"] == ROUTE_FILE) {
                    errors.push(format!("'call' {call}: route {key} takes a file, which a test does not send"));
                }
                if METHOD_WITHOUT_BODY.contains(&method) && step.contains_key("body") {
                    errors.push(format!("'body' is left out on a {method} route (it reads no body)"));
                }
            }
        },
        _ => errors.push(format!("'call' must be a method ({}), a space and a path starting with / (the query string goes in 'query'), got {}", API_METHOD.join(", "), step["call"])),
    }
    let query = match key("query") {
        Value::Null => Map::new(),
        Value::Object(query) if query.values().all(|value| !value.is_null()) => query.clone(),
        _ => {
            errors.push("'query' must be an object of values by name: a text, number or boolean as it is, a list or object as its JSON text (left out for none)".to_string());
            Map::new()
        }
    };
    let status = step["status"].as_u64().and_then(|status| u16::try_from(status).ok()).filter(|status| (100..=599).contains(status));
    if status.is_none() {
        errors.push("'status' must be an HTTP status code (200)".to_string());
    }
    // every `{name}` used was kept earlier, every `{user.id}` names a user
    let mut used = names(&Value::from(call.clone()));
    for name in ["query", "body", "answer"] {
        used.extend(names(key(name)));
    }
    used.sort();
    used.dedup();
    for name in used {
        match name.strip_suffix(ID_SUFFIX) {
            Some(user) if user != ROOT_USER_USERNAME && !users.iter().any(|known| known.name == user) => errors.push(format!("{{{name}}} names no user of 'user' (nor \"{ROOT_USER_USERNAME}\")")),
            Some(_) => {}
            None if !kept.contains(&name) => errors.push(format!("{{{name}}} is used and no earlier step keeps '{name}'")),
            None => {}
        }
    }
    let mut keep = Vec::new();
    match key("keep") {
        Value::Null => {}
        Value::Object(map) => {
            for (name, path) in map {
                match path.as_str().filter(|path| path.split('.').all(|part| !part.is_empty())) {
                    Some(path) if is_name(name) => {
                        keep.push((name.clone(), path.to_string()));
                        kept.push(name.clone());
                    }
                    _ => errors.push(format!("'keep' {name}: a name in lowercase letters, digits and _, to a path in the answer (\"message.id\", \"message.0.id\")")),
                }
            }
        }
        _ => errors.push("'keep' must be an object of names to paths in the answer (left out for none)".to_string()),
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(Step { caller, call, query, body: step.get("body").cloned(), status: status.unwrap_or_default(), answer: step.get("answer").cloned(), keep })
}

// `GET /task/12` or `GET /task/{task_id}` matches `GET /task/{id}`
fn is_route(key: &str, method: &str, path: &str) -> bool {
    let Some((key_method, pattern)) = key.split_once(' ') else { return false };
    let (pattern, path): (Vec<&str>, Vec<&str>) = (pattern.split('/').collect(), path.split('/').collect());
    key_method == method && pattern.len() == path.len() && pattern.iter().zip(&path).all(|(part, given)| part == given || (part.starts_with('{') && !given.is_empty()))
}

// any depth
fn names(value: &Value) -> Vec<String> {
    match value {
        Value::String(text) => pieces(text).into_iter().filter_map(|piece| match piece {
            Piece::Name(name) => Some(name.to_string()),
            Piece::Text(_) => None,
        }).collect(),
        Value::Array(items) => items.iter().flat_map(names).collect(),
        Value::Object(map) => map.values().flat_map(names).collect(),
        _ => Vec::new(),
    }
}

enum Piece<'a> {
    Text(&'a str),
    Name(&'a str),
}

// literal and `{name}` pieces (name: lowercase, digits, _; or `user.id`)
fn pieces(text: &str) -> Vec<Piece<'_>> {
    let mut pieces = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        match after.find('}').filter(|close| *close > 0 && is_name(after[..*close].strip_suffix(ID_SUFFIX).unwrap_or(&after[..*close]))) {
            Some(close) => {
                pieces.push(Piece::Text(&rest[..open]));
                pieces.push(Piece::Name(&after[..close]));
                rest = &after[close + 1..];
            }
            None => {
                pieces.push(Piece::Text(&rest[..=open]));
                rest = after;
            }
        }
    }
    pieces.push(Piece::Text(rest));
    pieces
}

// `{name}` alone -> kept value with its kind; inside a longer text -> as text.
fn fill(value: &Value, kept: &HashMap<String, Value>, is_path: bool) -> Value {
    match value {
        Value::String(text) => {
            let pieces = pieces(text);
            if let [Piece::Text(""), Piece::Name(name), Piece::Text("")] = pieces.as_slice()
                && !is_path {
                    return kept.get(*name).cloned().unwrap_or(Value::Null);
                }
            Value::String(pieces.iter().map(|piece| match piece {
                Piece::Text(text) => text.to_string(),
                Piece::Name(name) => {
                    let text = kept.get(*name).map(plain).unwrap_or_default();
                    if is_path { encoded(&text) } else { text }
                }
            }).collect())
        }
        Value::Array(items) => Value::Array(items.iter().map(|item| fill(item, kept, is_path)).collect()),
        Value::Object(map) => Value::Object(map.iter().map(|(key, item)| (key.clone(), fill(item, kept, is_path))).collect()),
        other => other.clone(),
    }
}

// text unquoted
fn plain(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

// percent-encode all but unreserved
pub fn encoded(text: &str) -> String {
    text.bytes().map(|byte| if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) { (byte as char).to_string() } else { format!("%{byte:02X}") }).collect()
}

// created with an unknown password; ids by name
async fn users(pool: &deadpool_postgres::Pool, users: &[User]) -> Result<HashMap<String, i64>, String> {
    let client = pool.get().await.map_err(|error| format!("postgres cannot be reached: {error}"))?;
    let mut ids = HashMap::new();
    for user in users {
        let mut bytes = [0u8; TEST_PASSWORD_BYTES];
        getrandom::fill(&mut bytes).expect("the system gives random bytes");
        let password = crate::function::users::password_hash(&bytes.iter().map(|byte| format!("{byte:02x}")).collect::<String>())?;
        let row = client
            .query_one("INSERT INTO users (username, password, role, permissions, password_changed_at) VALUES ($1, $2, $3, $4, now()) RETURNING id", &[&user.name, &password, &user.role, &user.permissions])
            .await
            .map_err(|error| format!("'{TESTS_FILE}': user '{}' cannot be made: {}", user.name, crate::postgres::described(&error)))?;
        ids.insert(user.name.clone(), row.get(0));
    }
    Ok(ids)
}

// Tests and steps in order; a test stops at its first failed step. One failure per failed test.
async fn calls(port: u16, secret: &str, pool: &deadpool_postgres::Pool, ids: &HashMap<String, i64>, tests: &[(String, Vec<Step>)]) -> Vec<Failure> {
    let mut failures = Vec::new();
    for (test, steps) in tests {
        // `{ravi.id}` and `{admin.id}` from the start; kept names hold no dot
        let mut kept: HashMap<String, Value> = ids.iter().map(|(name, id)| (format!("{name}{ID_SUFFIX}"), Value::from(*id))).collect();
        kept.insert(format!("{ROOT_USER_USERNAME}{ID_SUFFIX}"), Value::from(ROOT_USER_ID));
        for (index, step) in steps.iter().enumerate() {
            let filled = plain(&fill(&Value::from(step.call.clone()), &kept, true));
            let (method, path) = filled.split_once(' ').unwrap_or_default();
            let query: Vec<String> = step.query.iter().map(|(name, value)| format!("{}={}", encoded(name), encoded(&plain(&fill(value, &kept, false))))).collect();
            let target = if query.is_empty() { path.to_string() } else { format!("{path}?{}", query.join("&")) };
            // with query string
            let call = format!("{method} {target}");
            let failed = |at: &str, expected: Value, got: Value, answer: &str| Failure { test: test.clone(), step: index + 1, call: call.clone(), at: at.to_string(), expected, got, answer: answer.chars().take(TEST_ANSWER_SHOWN_CHARS_MAX).collect() };
            let id = match &step.caller {
                Caller::Nobody => None,
                Caller::Root => Some(ROOT_USER_ID),
                Caller::User(name) => ids.get(name).copied(),
            };
            let token = match id {
                None => Ok(None),
                Some(id) => token(pool, secret, id).await.map(Some),
            };
            let token = match token {
                Ok(token) => token,
                Err(problem) => {
                    failures.push(failed("as", Value::Null, Value::from(problem), ""));
                    break;
                }
            };
            let body = step.body.as_ref().map(|body| fill(body, &kept, false));
            let (status, text) = match send(port, method, &target, token.as_deref(), body.as_ref()).await {
                Ok(answer) => answer,
                Err(problem) => {
                    failures.push(failed("call", Value::Null, Value::from(problem), ""));
                    break;
                }
            };
            if status != step.status {
                failures.push(failed("status", Value::from(step.status), Value::from(status), &text));
                break;
            }
            let answer: Value = serde_json::from_str(&text).unwrap_or_else(|_| Value::String(text.clone()));
            if let Some((at, expected, got)) = step.answer.as_ref().and_then(|expected| differs(&fill(expected, &kept, false), &answer, "answer".to_string())) {
                failures.push(failed(&at, expected, got, &text));
                break;
            }
            let missing = step.keep.iter().find_map(|(name, path)| match path.split('.').try_fold(&answer, |value, part| part.parse::<usize>().ok().and_then(|at| value.get(at)).or_else(|| value.get(part))) {
                Some(value) => {
                    kept.insert(name.clone(), value.clone());
                    None
                }
                None => Some((name, path)),
            });
            if let Some((name, path)) = missing {
                failures.push(failed(&format!("keep.{name}"), Value::from(path.clone()), Value::Null, &text));
                break;
            }
        }
    }
    failures
}

// as a login would issue now: stored role and permissions
async fn token(pool: &deadpool_postgres::Pool, secret: &str, id: i64) -> Result<String, String> {
    let client = pool.get().await.map_err(|error| format!("postgres cannot be reached: {error}"))?;
    let row = client.query_opt("SELECT role, permissions, session FROM users WHERE id = $1", &[&id]).await.map_err(|error| crate::postgres::described(&error))?.ok_or_else(|| format!("user {id} is not in the database"))?;
    Ok(crate::function::token::pair(secret, id, row.get(0), &row.get::<_, Vec<i32>>(1), row.get(2), crate::function::token::now_sec()).access_token)
}

// First difference: objects hold at least the written keys, lists exactly as many items, else equal.
fn differs(expected: &Value, got: &Value, at: String) -> Option<(String, Value, Value)> {
    match (expected, got) {
        (Value::Object(expected), Value::Object(got)) => expected.iter().find_map(|(key, value)| match got.get(key) {
            Some(item) => differs(value, item, format!("{at}.{key}")),
            None => Some((format!("{at}.{key}"), value.clone(), Value::from("(missing)"))),
        }),
        (Value::Array(expected), Value::Array(got)) if expected.len() != got.len() => Some((format!("{at} length"), Value::from(expected.len()), Value::from(got.len()))),
        (Value::Array(expected), Value::Array(got)) => expected.iter().zip(got).enumerate().find_map(|(index, (value, item))| differs(value, item, format!("{at}.{index}"))),
        (expected, got) if expected == got => None,
        (expected, got) => Some((at, expected.clone(), got.clone())),
    }
}

// HTTP/1.1; returns status and body
async fn send(port: u16, method: &str, target: &str, token: Option<&str>, body: Option<&Value>) -> Result<(u16, String), String> {
    let body = body.map(Value::to_string).unwrap_or_default();
    let mut request = format!("{method} {target} HTTP/1.1\r\nHost: {TEST_BIND_ADDRESS}:{port}\r\nConnection: close\r\nContent-Length: {}\r\n", body.len());
    if let Some(token) = token {
        request.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    if !body.is_empty() {
        request.push_str("Content-Type: application/json\r\n");
    }
    request.push_str("\r\n");
    request.push_str(&body);
    let exchange = async {
        let mut stream = tokio::net::TcpStream::connect((TEST_BIND_ADDRESS, port)).await?;
        stream.write_all(request.as_bytes()).await?;
        let mut answer = Vec::new();
        stream.read_to_end(&mut answer).await?;
        Ok::<Vec<u8>, std::io::Error>(answer)
    };
    let answer = tokio::time::timeout(std::time::Duration::from_secs(TEST_CALL_TIMEOUT_SEC), exchange).await.map_err(|_| format!("no answer within {TEST_CALL_TIMEOUT_SEC} seconds"))?.map_err(|error| error.to_string())?;
    let end = answer.windows(HEAD_END.len()).position(|window| window == HEAD_END).ok_or("the answer has no end of its headers")?;
    let (head, body) = (String::from_utf8_lossy(&answer[..end]), &answer[end + HEAD_END.len()..]);
    let status = head.split(' ').nth(1).and_then(|code| code.parse().ok()).ok_or("the answer has no status code")?;
    let is_chunked = head.lines().any(|line| line.to_ascii_lowercase().replace(' ', "") == "transfer-encoding:chunked");
    // bytes joined first, read as text once: a chunk may end inside a character
    Ok((status, String::from_utf8_lossy(&if is_chunked { unchunked(body) } else { body.to_vec() }).into_owned()))
}

const HEAD_END: &[u8] = b"\r\n\r\n";
const LINE_END: &[u8] = b"\r\n";

// de-chunks: hex length, line, bytes, line
fn unchunked(mut body: &[u8]) -> Vec<u8> {
    let mut joined = Vec::new();
    while let Some(end) = body.windows(LINE_END.len()).position(|window| window == LINE_END) {
        let size = std::str::from_utf8(&body[..end]).ok().and_then(|size| usize::from_str_radix(size.split(';').next().unwrap_or_default().trim(), 16).ok()).unwrap_or_default();
        let rest = &body[end + LINE_END.len()..];
        if size == 0 || rest.len() < size {
            break;
        }
        joined.extend_from_slice(&rest[..size]);
        body = rest[size..].strip_prefix(LINE_END).unwrap_or(&rest[size..]);
    }
    joined
}

#[cfg(test)]
mod tests;
