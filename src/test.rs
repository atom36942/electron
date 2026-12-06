// `electron test`: the project's `tests.json` run against the project itself, so an agent proves it
// works without writing a script (`electron guide test`). Never on the database `.env` names: a
// database of its own is made on the same server, the project started there in this process on a
// free local port, the tests called over HTTP, and the database dropped at the end, also when the
// start is refused, a test panics or Ctrl+C stops the run.

use std::collections::HashMap;

use argon2::password_hash::rand_core::{OsRng, RngCore};
use serde_json::{json, Map, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::command::{self, stop_with};
use crate::constant::{API_METHOD, ROOT_USER_ID, ROOT_USER_ROLE, ROOT_USER_USERNAME, ROUTE_FILE, TESTS_FILE, TEST_ANSWER_SHOWN_CHARS_MAX, TEST_BIND_ADDRESS, TEST_CALL_TIMEOUT_SEC, TEST_DATABASE_NAME_BYTES_MAX, TEST_DATABASE_PREFIX, TEST_EXIT_FAILED, TEST_LOCAL_HOST, TEST_EXIT_NOT_RUN, TEST_EXIT_PASSED, TEST_MAINTENANCE_DATABASE, TEST_PASSWORD_BYTES};
use crate::project::Project;
use crate::router::middleware::Api;

// the keys of `tests.json`, of a user and of a step: each written, no other
const FILE_KEY: [&str; 2] = ["user", "test"];
const USER_KEY: [&str; 2] = ["role", "permissions"];
const STEP_KEY: [&str; 7] = ["as", "call", "query", "body", "status", "answer", "keep"];
// the methods that read no body (`electron guide inputs`)
const METHOD_WITHOUT_BODY: [&str; 2] = ["GET", "DELETE"];

// Who calls in a step: nobody (no token), the root user, or a user of `tests.json`.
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

// A step that did not answer as written: where (`status`, `answer.message.id`, `keep.task_id`,
// `call`), what was written and what came, and the answer as it came (cut).
struct Failure {
    test: String,
    step: usize,
    call: String,
    at: String,
    expected: Value,
    got: Value,
    answer: String,
}

// The whole run; answers the exit code.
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
    read.loaded.config.config_is_read_only = false;
    let running = tokio::spawn(async move {
        let (pool, health) = crate::start::connect(&read.loaded.config).await?;
        let listener = tokio::net::TcpListener::bind((TEST_BIND_ADDRESS, 0)).await.map_err(|error| vec![format!("no local port can be opened: {error}")])?;
        let port = listener.local_addr().map_err(|error| vec![format!("no local port can be opened: {error}")])?.port();
        let ready = crate::start::prepare(read, pool, health, port).await?;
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

// Only a local server: the run makes and drops databases on it, which must never happen on a hosted
// (production) one, whatever its user may do. Every host the URL names, in its address or as
// `host`/`hostaddr` after `?`, is `TEST_LOCAL_HOST`, a unix socket's folder (`/tmp`, `%2Ftmp`) or none.
fn local(postgres_url: &str) -> Result<(), String> {
    let refused = |what: &str| format!("'config_postgres_url' {what}: electron test makes and drops databases on its server, so it runs only on a local Postgres ({}, or a unix socket), never a hosted one: point .env at a local server (see 'electron guide test')", TEST_LOCAL_HOST.join(", "));
    // never shown: a URL that cannot be read may hold its password anywhere
    let Some((_, rest)) = postgres_url.split_once("://") else { return Err(refused("is no URL whose host can be read")) };
    let (address, options) = rest.split_once('?').map_or((rest, ""), |(address, options)| (address, options));
    let authority = address.split('/').next().unwrap_or_default();
    let hosts = authority.rsplit_once('@').map_or(authority, |(_, hosts)| hosts);
    let mut named: Vec<String> = hosts.split(',').map(|host| match host.strip_prefix('[') {
        Some(bracketed) => bracketed.split(']').next().unwrap_or_default().to_string(),
        None => host.split(':').next().unwrap_or_default().to_string(),
    }).collect();
    named.extend(options.split('&').filter_map(|pair| pair.split_once('=')).filter(|(key, _)| ["host", "hostaddr"].contains(key)).flat_map(|(_, value)| value.split(',').map(str::to_string)));
    match named.iter().map(|host| decoded(host)).find(|host| !(host.is_empty() || host.starts_with('/') || TEST_LOCAL_HOST.contains(&host.as_str()))) {
        Some(host) => Err(refused(&format!("names the host '{host}'"))),
        None => Ok(()),
    }
}

// a part of a URL with its `%XX` written back as the bytes they stand for
fn decoded(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        match (bytes[at], text.get(at + 1..at + 3).and_then(|hex| u8::from_str_radix(hex, 16).ok())) {
            (b'%', Some(byte)) => {
                out.push(byte);
                at += 3;
            }
            (byte, _) => {
                out.push(byte);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

// The URL of the tests' own database, its name, and the URL of the server's maintenance database
// that makes and drops it: `<prefix><the .env database>_<random>`, at most a Postgres name long.
fn throwaway(postgres_url: &str) -> Result<(String, String, String), String> {
    let (address, options) = postgres_url.split_once('?').map_or((postgres_url, None), |(address, options)| (address, Some(options)));
    let named = address.split_once("://").and_then(|(_, rest)| rest.split_once('/')).map(|(_, database)| database).filter(|database| !database.is_empty());
    let Some(database) = named else { return Err("'config_postgres_url' names no database: the tests' own is made beside it (see 'electron guide test')".to_string()) };
    let server = &address[..address.len() - database.len() - 1];
    let suffix = format!("_{:016x}", OsRng.next_u64());
    let mut name: String = format!("{TEST_DATABASE_PREFIX}{database}").chars().map(|letter| if letter.is_ascii_alphanumeric() { letter.to_ascii_lowercase() } else { '_' }).collect();
    name.truncate(TEST_DATABASE_NAME_BYTES_MAX - suffix.len());
    name.push_str(&suffix);
    let url = |database: &str| format!("{server}/{database}{}", options.map(|options| format!("?{options}")).unwrap_or_default());
    Ok((url(&name), name, url(TEST_MAINTENANCE_DATABASE)))
}

// One statement on the maintenance database (making or dropping the tests' own).
async fn database(maintenance: &str, statement: &str) -> Result<(), String> {
    let pool = crate::postgres::pool_create(maintenance, false, 1, false)?;
    let client = pool.get().await.map_err(|error| error.to_string())?;
    client.batch_execute(statement).await.map_err(|error| crate::postgres::described(&error))
}

// `tests.json` read and checked against the routes: every problem named, nothing run.
fn parse(text: &str, api: &Api) -> Result<Tests, Vec<String>> {
    let file = crate::core::written(text, "tests file")?;
    let mut errors = keys(&file, &FILE_KEY, "");
    let mut user = Vec::new();
    match file.get("user") {
        Some(Value::Object(users)) => {
            for (name, value) in users {
                let at = format!("user '{name}'");
                let Value::Object(value) = value else {
                    errors.push(format!("{at} must be {{\"role\": 2, \"permissions\": []}}"));
                    continue;
                };
                errors.extend(keys(value, &USER_KEY, &format!("{at}: ")));
                if !is_name(name) || name == ROOT_USER_USERNAME {
                    errors.push(format!("{at}: a user is named in lowercase letters, digits and _, starting with a letter, and is not '{ROOT_USER_USERNAME}' (the root user, named by \"as\": \"{ROOT_USER_USERNAME}\")"));
                }
                let role = value.get("role").and_then(Value::as_i64).and_then(|role| i16::try_from(role).ok()).filter(|role| *role > ROOT_USER_ROLE);
                if role.is_none() {
                    errors.push(format!("{at}: role must be a whole number from {} to {}", ROOT_USER_ROLE + 1, i16::MAX));
                }
                let mut permissions = Vec::new();
                match value.get("permissions") {
                    Some(Value::Array(keys)) => {
                        for key in keys {
                            match key.as_str().and_then(|key| api.get(key).filter(|entry| entry.is_permission).map(|entry| (key, entry.id))) {
                                Some((_, id)) if permissions.contains(&(id as i32)) => errors.push(format!("{at}: permission {key} is listed twice")),
                                Some((_, id)) => permissions.push(id as i32),
                                None => errors.push(format!("{at}: permission {key} is no route with is_permission true")),
                            }
                        }
                    }
                    _ => errors.push(format!("{at}: permissions must be a list of route keys with is_permission true ([] for none)")),
                }
                user.push(User { name: name.clone(), role: role.unwrap_or_default(), permissions });
            }
        }
        _ => errors.push("user must be an object of users by name ({} for none)".to_string()),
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

// The users and tests a file holds, or its problems: for the guide's example (`core::tests`).
#[cfg(test)]
pub fn parse_count(text: &str, api: &Api) -> Result<(usize, usize), Vec<String>> {
    parse(text, api).map(|tests| (tests.user.len(), tests.test.len()))
}

// Every key of `expected` written in `object`, and no other.
fn keys(object: &Map<String, Value>, expected: &[&str], at: &str) -> Vec<String> {
    let mut errors: Vec<String> = expected.iter().filter(|key| !object.contains_key(**key)).map(|key| format!("{at}missing key '{key}'")).collect();
    errors.extend(object.keys().filter(|key| !expected.contains(&key.as_str())).map(|key| format!("{at}unknown key '{key}'")));
    errors
}

fn is_name(name: &str) -> bool {
    name.starts_with(|letter: char| letter.is_ascii_lowercase()) && name.chars().all(|letter| letter.is_ascii_lowercase() || letter.is_ascii_digit() || letter == '_')
}

// One step checked: who, which route, what is sent and expected, what is kept. `kept`: the names
// earlier steps of the test keep, which this one may use as `{name}`; its own are added.
fn step_read(step: &Value, api: &Api, users: &[User], kept: &mut Vec<String>) -> Result<Step, Vec<String>> {
    let Value::Object(step) = step else { return Err(vec![format!("a step is an object of {}", STEP_KEY.join(", "))]) };
    let mut errors = keys(step, &STEP_KEY, "");
    if !errors.is_empty() {
        return Err(errors);
    }
    let caller = match &step["as"] {
        Value::Null => Caller::Nobody,
        Value::String(name) if name == ROOT_USER_USERNAME => Caller::Root,
        Value::String(name) if users.iter().any(|user| &user.name == name) => Caller::User(name.clone()),
        other => {
            errors.push(format!("'as' must be null, \"{ROOT_USER_USERNAME}\" or a user of 'user', got {other}"));
            Caller::Nobody
        }
    };
    let call = step["call"].as_str().unwrap_or_default().to_string();
    match call.split_once(' ') {
        Some((method, path)) if API_METHOD.contains(&method) && path.starts_with('/') && !path.contains('?') => match api.iter().find(|(key, _)| is_route(key, method, path)) {
            None => errors.push(format!("'call' {call} is no route of api.json (Electron's or the project's)")),
            Some((key, entry)) => {
                if entry.input.iter().flatten().any(|(_, input)| input["datatype"] == ROUTE_FILE) {
                    errors.push(format!("'call' {call}: route {key} takes a file, which a test does not send"));
                }
                if METHOD_WITHOUT_BODY.contains(&method) && !step["body"].is_null() {
                    errors.push(format!("'body' must be null on a {method} route (it reads no body)"));
                }
            }
        },
        _ => errors.push(format!("'call' must be a method ({}), a space and a path starting with / (the query string goes in 'query'), got {}", API_METHOD.join(", "), step["call"])),
    }
    let query = match &step["query"] {
        Value::Object(query) if query.values().all(|value| value.is_string() || value.is_number() || value.is_boolean()) => query.clone(),
        _ => {
            errors.push("'query' must be an object of texts, numbers or booleans ({} for none)".to_string());
            Map::new()
        }
    };
    let status = step["status"].as_u64().and_then(|status| u16::try_from(status).ok()).filter(|status| (100..=599).contains(status));
    if status.is_none() {
        errors.push("'status' must be an HTTP status code (200)".to_string());
    }
    // every `{name}` used is kept by an earlier step
    let mut used = names(&Value::from(call.clone()));
    used.extend(names(&step["query"]));
    used.extend(names(&step["body"]));
    used.extend(names(&step["answer"]));
    used.sort();
    used.dedup();
    for name in used.iter().filter(|name| !kept.contains(name)) {
        errors.push(format!("{{{name}}} is used and no earlier step keeps '{name}'"));
    }
    let mut keep = Vec::new();
    match &step["keep"] {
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
        _ => errors.push("'keep' must be an object of names to paths in the answer ({} for none)".to_string()),
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(Step { caller, call, query, body: Some(step["body"].clone()).filter(|body| !body.is_null()), status: status.unwrap_or_default(), answer: Some(step["answer"].clone()).filter(|answer| !answer.is_null()), keep })
}

// Whether a call (`GET /task/12`, `GET /task/{task_id}`) is answered by a route key (`GET /task/{id}`).
fn is_route(key: &str, method: &str, path: &str) -> bool {
    let Some((key_method, pattern)) = key.split_once(' ') else { return false };
    let (pattern, path): (Vec<&str>, Vec<&str>) = (pattern.split('/').collect(), path.split('/').collect());
    key_method == method && pattern.len() == path.len() && pattern.iter().zip(&path).all(|(part, given)| part == given || (part.starts_with('{') && !given.is_empty()))
}

// The `{name}` written in a value's texts, at any depth.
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

// A text cut into what is written and the `{name}` in it (a name: lowercase letters, digits, _).
fn pieces(text: &str) -> Vec<Piece<'_>> {
    let mut pieces = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        match after.find('}').filter(|close| *close > 0 && is_name(&after[..*close])) {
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

// A value with each `{name}` filled: a text that is only `{name}` becomes the kept value as it
// is (a number stays a number); inside a longer text it is written as text.
fn fill(value: &Value, kept: &HashMap<String, Value>, is_path: bool) -> Value {
    match value {
        Value::String(text) => {
            let pieces = pieces(text);
            if let [Piece::Text(""), Piece::Name(name), Piece::Text("")] = pieces.as_slice() {
                if !is_path {
                    return kept.get(*name).cloned().unwrap_or(Value::Null);
                }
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

// a value as text: a text without its quotes
fn plain(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

// as a path part or a query value is written: every byte but the unreserved ones as %XX
fn encoded(text: &str) -> String {
    text.bytes().map(|byte| if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) { (byte as char).to_string() } else { format!("%{byte:02X}") }).collect()
}

// The users of `tests.json`, made before the tests with a password nobody knows; their ids by name.
async fn users(pool: &deadpool_postgres::Pool, users: &[User]) -> Result<HashMap<String, i64>, String> {
    let client = pool.get().await.map_err(|error| format!("postgres cannot be reached: {error}"))?;
    let mut ids = HashMap::new();
    for user in users {
        let mut bytes = [0u8; TEST_PASSWORD_BYTES];
        OsRng.fill_bytes(&mut bytes);
        let password = crate::function::users::password_hash(&bytes.iter().map(|byte| format!("{byte:02x}")).collect::<String>())?;
        let row = client
            .query_one("INSERT INTO users (username, password, role, permissions, password_changed_at) VALUES ($1, $2, $3, $4, now()) RETURNING id", &[&user.name, &password, &user.role, &user.permissions])
            .await
            .map_err(|error| format!("'{TESTS_FILE}': user '{}' cannot be made: {}", user.name, crate::postgres::described(&error)))?;
        ids.insert(user.name.clone(), row.get(0));
    }
    Ok(ids)
}

// Every test in order, each step in order; a test ends at its first step that fails. Answers
// the failures, one per failed test.
async fn calls(port: u16, secret: &str, pool: &deadpool_postgres::Pool, ids: &HashMap<String, i64>, tests: &[(String, Vec<Step>)]) -> Vec<Failure> {
    let mut failures = Vec::new();
    for (test, steps) in tests {
        let mut kept: HashMap<String, Value> = HashMap::new();
        for (index, step) in steps.iter().enumerate() {
            let filled = plain(&fill(&Value::from(step.call.clone()), &kept, true));
            let (method, path) = filled.split_once(' ').unwrap_or_default();
            let query: Vec<String> = step.query.iter().map(|(name, value)| format!("{}={}", encoded(name), encoded(&plain(&fill(value, &kept, false))))).collect();
            let target = if query.is_empty() { path.to_string() } else { format!("{path}?{}", query.join("&")) };
            // the call as sent, its query string with it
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

// An access token for the user as a login would give it now: its role and permissions as stored.
async fn token(pool: &deadpool_postgres::Pool, secret: &str, id: i64) -> Result<String, String> {
    let client = pool.get().await.map_err(|error| format!("postgres cannot be reached: {error}"))?;
    let row = client.query_opt("SELECT role, permissions FROM users WHERE id = $1", &[&id]).await.map_err(|error| crate::postgres::described(&error))?.ok_or_else(|| format!("user {id} is not in the database"))?;
    Ok(crate::function::token::pair(secret, id, row.get(0), &row.get::<_, Vec<i32>>(1), crate::function::token::now_sec()).access_token)
}

// Where an answer differs from what is written: an object holds at least the keys written (each as
// written), a list exactly as many items (each as written), anything else equals. The first difference.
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

// One HTTP/1.1 call to the server under test; answers its status code and body.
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
    let text = String::from_utf8_lossy(&answer);
    let (head, body) = text.split_once("\r\n\r\n").ok_or("the answer has no end of its headers")?;
    let status = head.split(' ').nth(1).and_then(|code| code.parse().ok()).ok_or("the answer has no status code")?;
    let is_chunked = head.lines().any(|line| line.to_ascii_lowercase().replace(' ', "") == "transfer-encoding:chunked");
    Ok((status, if is_chunked { unchunked(body) } else { body.to_string() }))
}

// A body sent in chunks, joined: each chunk is its length in hex, a line, the bytes, a line.
fn unchunked(mut body: &str) -> String {
    let mut joined = String::new();
    while let Some((size, rest)) = body.split_once("\r\n") {
        let size = usize::from_str_radix(size.split(';').next().unwrap_or_default().trim(), 16).unwrap_or_default();
        if size == 0 || rest.len() < size {
            break;
        }
        joined.push_str(&rest[..size]);
        body = rest[size..].trim_start_matches("\r\n");
    }
    joined
}

#[cfg(test)]
mod tests {
    use super::*;

    fn api() -> Api {
        crate::load::api_read(crate::core::EMPTY_API, &crate::router::electron_names(), &[]).expect("the empty project's api.json is accepted").0
    }

    const GOOD: &str = r#"{
      "user": {"ravi": {"role": 2, "permissions": ["GET /admin/user-read"]}},
      "test": {
        "send and read": [
          {"as": "ravi", "call": "POST /my/message-send", "query": {}, "body": {"user_id": 1, "description": "hi"}, "status": 200, "answer": {"status": 1}, "keep": {"message_id": "message.id"}},
          {"as": "admin", "call": "GET /my/message-thread", "query": {"user_id": "{message_id}"}, "body": null, "status": 200, "answer": null, "keep": {}}
        ]
      }
    }"#;

    #[test]
    fn a_good_file_is_read() {
        let tests = parse(GOOD, &api()).unwrap();
        assert_eq!((tests.user.len(), tests.user[0].role, tests.test.len(), tests.test[0].1.len()), (1, 2, 1, 2));
        assert_eq!(tests.user[0].permissions.len(), 1);
        assert_eq!(tests.test[0].1[0].keep, vec![("message_id".to_string(), "message.id".to_string())]);
    }

    // every problem is named at once, by test and step, before anything runs
    #[test]
    fn a_bad_file_is_refused_with_every_problem() {
        let bad = r#"{"user": {"admin": {"role": 1, "permissions": ["GET /health"]}, "ravi": {"role": 2}}, "test": {"t": [
            {"as": "nobody", "call": "GET /nothing", "query": {"a": [1]}, "body": {"x": 1}, "status": 1000, "answer": null, "keep": {"Bad": "message"}},
            {"as": null, "call": "GET /health", "query": {}, "body": null, "status": 200, "answer": {"id": "{unkept}"}, "keep": {}, "more": 1}
        ]}, "extra": 1}"#;
        let problems = parse(bad, &api()).err().expect("refused");
        for problem in [
            "unknown key 'extra'",
            "user 'admin': a user is named in lowercase letters, digits and _, starting with a letter, and is not 'admin' (the root user, named by \"as\": \"admin\")",
            "user 'admin': role must be a whole number from 2 to 32767",
            "user 'admin': permission \"GET /health\" is no route with is_permission true",
            "user 'ravi': missing key 'permissions'",
            "'t': step 1: 'as' must be null, \"admin\" or a user of 'user', got \"nobody\"",
            "'t': step 1: 'call' GET /nothing is no route of api.json (Electron's or the project's)",
            "'t': step 1: 'query' must be an object of texts, numbers or booleans ({} for none)",
            "'t': step 1: 'status' must be an HTTP status code (200)",
            "'t': step 1: 'keep' Bad: a name in lowercase letters, digits and _, to a path in the answer (\"message.id\", \"message.0.id\")",
            "'t': step 2: unknown key 'more'",
        ] {
            assert!(problems.contains(&problem.to_string()), "{problem} not in {problems:#?}");
        }
        assert!(parse(r#"{"user": {}, "test": {"t": [{"as": null, "call": "GET /health", "query": {}, "body": {"a": 1}, "status": 200, "answer": {"x": "{nope}"}, "keep": {}}]}}"#, &api()).err().expect("refused") == ["'t': step 1: 'body' must be null on a GET route (it reads no body)", "'t': step 1: {nope} is used and no earlier step keeps 'nope'"]);
        assert!(parse(r#"{"user": {"a1": {"role": 2, "permissions": []}, "a1": {"role": 3, "permissions": []}}, "test": {}}"#, &api()).err().expect("refused")[0].contains("key 'a1' is written twice"));
        assert_eq!(parse(r#"{"user": {}, "test": {}}"#, &api()).err().expect("refused"), ["test must be an object of tests by name, one at least"]);
    }

    // a route key's braces take any value; the call's own `{name}` stands for one
    #[test]
    fn a_call_is_matched_to_its_route() {
        assert!(is_route("GET /my/object-read/{table}", "GET", "/my/object-read/task"));
        assert!(is_route("PUT /task/{id}/close", "PUT", "/task/{task_id}/close"));
        assert!(!is_route("PUT /task/{id}/close", "PUT", "/task//close"));
        assert!(!is_route("GET /task/{id}", "POST", "/task/1"));
    }

    // a kept value fills a text: alone it keeps its kind, inside a text it is written as text
    #[test]
    fn kept_values_fill_texts() {
        let kept = HashMap::from([("id".to_string(), json!(7)), ("name".to_string(), json!("a b"))]);
        assert_eq!(fill(&json!({"id": "{id}", "list": ["#{id}", "{name}"], "raw": "{x", "json": "{\"a\": 1}"}), &kept, false), json!({"id": 7, "list": ["#7", "a b"], "raw": "{x", "json": "{\"a\": 1}"}));
        assert_eq!(fill(&json!("PUT /task/{id}/{name}"), &kept, true), json!("PUT /task/7/a%20b"));
        assert_eq!(names(&json!({"a": ["{one}", "x{two}y"], "b": "{Three}"})), ["one", "two"]);
    }

    // an answer holds what is written: object keys as a subset, lists item by item and of the same length
    #[test]
    fn an_answer_is_matched_as_written() {
        let got = json!({"status": 1, "message": [{"id": 1, "title": "a"}, {"id": 2, "title": "b"}]});
        assert_eq!(differs(&json!({"message": [{"id": 1}, {"title": "b"}]}), &got, "answer".to_string()), None);
        assert_eq!(differs(&json!({"message": [{"id": 1}]}), &got, "answer".to_string()), Some(("answer.message length".to_string(), json!(1), json!(2))));
        assert_eq!(differs(&json!({"message": [{"id": 1}, {"title": "c"}]}), &got, "answer".to_string()), Some(("answer.message.1.title".to_string(), json!("c"), json!("b"))));
        assert_eq!(differs(&json!({"nope": null}), &got, "answer".to_string()), Some(("answer.nope".to_string(), json!(null), json!("(missing)"))));
    }

    #[test]
    fn the_tests_database_is_named_beside_the_one_of_env() {
        let (url, name, maintenance) = throwaway("postgresql://user:secret@localhost:5432/shop?sslmode=disable").unwrap();
        assert!(name.starts_with("electron_test_shop_") && name.len() == "electron_test_shop_".len() + 16, "{name}");
        assert_eq!(url, format!("postgresql://user:secret@localhost:5432/{name}?sslmode=disable"));
        assert_eq!(maintenance, "postgresql://user:secret@localhost:5432/postgres?sslmode=disable");
        assert!(throwaway(&format!("postgres://localhost/{}", "a".repeat(80))).unwrap().1.len() <= TEST_DATABASE_NAME_BYTES_MAX);
        assert!(throwaway("postgres://localhost").is_err() && throwaway("postgres://localhost/").is_err());
    }

    // only on a local server: it makes and drops databases there
    #[test]
    fn only_a_local_server_is_tested_on() {
        for url in ["postgres://localhost/shop", "postgresql://u:p@127.0.0.1:5432/shop?sslmode=disable", "postgres://u@[::1]:5432/shop", "postgres://%2Ftmp/shop", "postgres:///shop", "postgres://u@/shop?host=/var/run/postgresql", "postgres://localhost,127.0.0.1:5433/shop"] {
            assert_eq!(local(url), Ok(()), "{url}");
        }
        for (url, host) in [("postgres://u:p@db.example.com:5432/shop?sslmode=require", "db.example.com"), ("postgres://10.0.0.5/shop", "10.0.0.5"), ("postgres://localhost,db.example.com/shop", "db.example.com"), ("postgres://localhost/shop?host=db.example.com", "db.example.com"), ("postgres://[2001:db8::1]/shop", "2001:db8::1"), ("postgres://localhost/shop?hostaddr=10.1.2.3", "10.1.2.3"), ("postgres://local%68ost.example.com/shop", "localhost.example.com")] {
            assert_eq!(local(url), Err(format!("'config_postgres_url' names the host '{host}': electron test makes and drops databases on its server, so it runs only on a local Postgres (localhost, 127.0.0.1, ::1, or a unix socket), never a hosted one: point .env at a local server (see 'electron guide test')")), "{url}");
        }
        assert!(local("host=localhost password=secret dbname=shop").unwrap_err().starts_with("'config_postgres_url' is no URL whose host can be read: "));
    }

    #[test]
    fn a_chunked_body_is_joined() {
        assert_eq!(unchunked("5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n"), "hello world");
    }
}
