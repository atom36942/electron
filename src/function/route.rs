// A project's own routes. A route is an entry of the project's `api.json` whose key is not a
// route of Electron's, with the keys every entry has and three more: `sql` names a file of the
// folder `sql` beside the four files (`"sql": "task_summary"` is `sql/task_summary.sql`), one
// statement that answers rows; `input` names the values a caller may send and what each is
// (`{"status": "smallint"}`); `is_one_row` says whether the answer is the first row or the list.
//
// The statement names its values: `:status` is the value sent (null when it is not), `:caller`
// the caller's id and `:role` their role (null on a route without a token). A GET or DELETE
// route reads them from the query string, a POST or PUT route from a JSON body.
//
// Like every route it is checked by its entry (token, role, rate limit, log, cache) before it
// runs. The statement is the project's, as `schema.json`'s `sql` is: Electron does not look at
// what it reaches, so what a caller may see is decided in it (`WHERE created_by_id = :caller`).
// Every statement is prepared at start, so one Postgres does not take stops the start, named.

use axum::http::{Method, StatusCode};
use deadpool_postgres::Pool;
use serde_json::Value;
use tokio_postgres::types::{ToSql, Type};

use crate::constant::{API_METHOD, POSTGRES_DATATYPE, ROUTE_CALLER, ROUTE_FOLDER, ROUTE_ID_MIN, ROUTE_KEY, ROUTE_PATH_TAKEN, ROUTE_ROLE, ROUTE_SQL_BYTES_MAX};
use crate::function::encode::{Style, Writer};
use crate::router::middleware::{Entry, User};
use crate::router::response::Failure;
use crate::AppState;

// A route as `api.json` writes it.
pub struct Written {
    pub key: String,
    pub entry: Entry,
    sql: String,
    input: Vec<(String, String)>,
    is_one_row: bool,
}

// A route ready to answer: its statement with `$1`, `$2` where the names were.
pub struct Route {
    pub key: String,
    pub method: Method,
    pub path: String,
    pub input: Vec<(String, String)>,
    statement: String,
    // the name each `$n` stands for, in order
    name: Vec<String>,
    is_one_row: bool,
}

fn name_is_valid(name: &str) -> bool {
    name.starts_with(|letter: char| letter.is_ascii_lowercase()) && name.chars().all(|letter| letter.is_ascii_lowercase() || letter.is_ascii_digit() || letter == '_')
}

// The entry of a key that is not a route of Electron's: every problem of it, named.
pub fn written(key: &str, value: Value) -> Result<Written, Vec<String>> {
    let Value::Object(mut entry) = value else { return Err(vec![format!("'{key}': expected an object")]) };
    let mut errors = Vec::new();
    let (method, path) = key.split_once(' ').unwrap_or_default();
    let is_path_valid = path.len() > 1 && path.strip_prefix('/').is_some_and(|rest| rest.split('/').all(|part| !part.is_empty() && part.chars().all(|letter| letter.is_ascii_lowercase() || letter.is_ascii_digit() || letter == '-' || letter == '_')));
    if !API_METHOD.contains(&method) || method == "PATCH" || !is_path_valid {
        errors.push(format!("'{key}': a route of the project's own is GET, POST, PUT or DELETE, a space and a path of lowercase letters, digits, - and _ between its /"));
    }
    if ROUTE_PATH_TAKEN.iter().any(|taken| path.starts_with(taken)) {
        errors.push(format!("'{key}': a path under {} is Electron's", ROUTE_PATH_TAKEN.join(" or ")));
    }
    let mut taken = |name: &str| entry.remove(name).ok_or_else(|| errors.push(format!("'{key}': is not a route of Electron's, so it is the project's own and needs '{name}' ({})", ROUTE_KEY.join(", "))));
    let (sql, input, is_one_row) = (taken("sql"), taken("input"), taken("is_one_row"));
    let sql = match sql {
        Ok(Value::String(name)) if name_is_valid(&name) => name,
        Ok(_) => {
            errors.push(format!("'{key}': sql names a file of the folder '{ROUTE_FOLDER}' without its ending, in lowercase letters, digits and _ (\"task_summary\" is {ROUTE_FOLDER}/task_summary.sql)"));
            String::new()
        }
        Err(()) => String::new(),
    };
    let mut named = Vec::new();
    match input {
        Ok(Value::Object(given)) => {
            for (name, datatype) in given {
                match datatype.as_str() {
                    Some(datatype) if name_is_valid(&name) && name != ROUTE_CALLER && name != ROUTE_ROLE && POSTGRES_DATATYPE.contains(&datatype) => named.push((name, datatype.to_string())),
                    _ => errors.push(format!("'{key}': input '{name}' must be a name in lowercase letters, digits and _ (not {ROUTE_CALLER} or {ROUTE_ROLE}, which Electron gives) with one of the datatypes of schema.json")),
                }
            }
        }
        Ok(_) => errors.push(format!("'{key}': input must be an object of names and datatypes ({{}} for none)")),
        Err(()) => {}
    }
    let is_one_row = match is_one_row {
        Ok(Value::Bool(is_one_row)) => is_one_row,
        Ok(_) => {
            errors.push(format!("'{key}': is_one_row must be true or false"));
            false
        }
        Err(()) => false,
    };
    match serde_json::from_value::<Entry>(Value::Object(entry)) {
        Ok(entry) if entry.id < ROUTE_ID_MIN => errors.push(format!("'{key}': id must be {ROUTE_ID_MIN} or more (the ones below are Electron's)")),
        Ok(entry) if errors.is_empty() => return Ok(Written { key: key.to_string(), entry, sql, input: named, is_one_row }),
        Ok(_) => {}
        Err(error) => errors.push(format!("'{key}': {error}")),
    }
    Err(errors)
}

// The statement with `$1`, `$2` where its names were, each said to be what it is (`$1::smallint`),
// and the names in that order. A name is `:` and a word, outside a text, a quoted name and a
// comment; `::` is Postgres's own and stays.
fn numbered(sql: &str, input: &[(String, String)]) -> Result<(String, Vec<String>), String> {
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
                    _ => input.iter().find(|(known, _)| *known == word).map(|(_, datatype)| datatype.as_str()).ok_or_else(|| format!(":{word} is not in the route's input (and is not :{ROUTE_CALLER} or :{ROUTE_ROLE})"))?,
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

// The statements of the folder that no route names: each stops the start, named. A file left
// behind by a route that was removed or renamed would be read as a part of the project, and is
// none. Only the `.sql` files of the folder itself; a name that starts with a dot is the system's.
pub fn unused(folder: &std::path::Path, written: &[Written]) -> Vec<String> {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        // a project without routes of its own has no folder
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => return vec![format!("'{ROUTE_FOLDER}' cannot be read: {error}")],
    };
    let mut names: Vec<String> = entries.filter_map(Result::ok).filter(|entry| entry.path().is_file()).filter_map(|entry| entry.file_name().into_string().ok()).filter(|name| !name.starts_with('.')).collect();
    names.sort();
    names.iter().filter_map(|name| name.strip_suffix(".sql")).filter(|name| !written.iter().any(|route| route.sql == *name)).map(|name| format!("'{ROUTE_FOLDER}/{name}.sql' is used by no route: remove it, or name it in a route's 'sql' in api.json")).collect()
}

// Each route's file is read and its statement prepared, so a wrong one stops the start.
pub async fn prepare(pool: &Pool, written: Vec<Written>) -> Result<Vec<Route>, Vec<String>> {
    if written.is_empty() {
        return Ok(Vec::new());
    }
    let client = pool.get().await.map_err(|error| vec![format!("postgres cannot be reached: {error}")])?;
    let (mut routes, mut errors) = (Vec::new(), Vec::new());
    for Written { key, entry, sql, input, is_one_row } in written {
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
        match client.prepare_typed(&statement, &vec![Type::TEXT; name.len()]).await {
            Ok(prepared) if prepared.columns().is_empty() => errors.push(format!("'{file}': the statement must answer rows (a SELECT, or a write with RETURNING)")),
            Ok(prepared) if Writer::new(prepared.columns(), Style::Api).is_none() => errors.push(format!("'{file}': a column it answers has a datatype Electron does not write as JSON: say what it is (::text, ::jsonb)")),
            Ok(_) => {
                let (method, path) = key.split_once(' ').unwrap_or_default();
                routes.push(Route { method: method.parse().unwrap_or(Method::GET), path: path.to_string(), key, input, statement, name, is_one_row });
            }
            Err(error) => errors.push(format!("'{file}': {}", error.as_db_error().map_or_else(|| error.to_string(), |database| database.message().to_string()))),
        }
    }
    if errors.is_empty() { Ok(routes) } else { Err(errors) }
}

// What a caller sent, as text by its name: from the query string, or from a JSON body (a text as
// it is, a number or true/false as written, a list or an object as its JSON).
fn sent(route: &Route, pairs: Vec<(String, String)>, body: &str) -> Result<Vec<(String, String)>, Failure> {
    let refuse = |message: String| Failure::new(StatusCode::BAD_REQUEST, message);
    let given: Vec<(String, String)> = if route.method == Method::GET || route.method == Method::DELETE {
        pairs
    } else {
        match serde_json::from_str::<Value>(if body.trim().is_empty() { "{}" } else { body }) {
            Ok(Value::Object(given)) => given
                .into_iter()
                .filter(|(_, value)| !value.is_null())
                .map(|(name, value)| match value {
                    Value::String(text) => (name, text),
                    other => (name, other.to_string()),
                })
                .collect(),
            _ => return Err(refuse("the body must be a JSON object".to_string())),
        }
    };
    for (position, (name, _)) in given.iter().enumerate() {
        if !route.input.iter().any(|(known, _)| known == name) {
            let known: Vec<&str> = route.input.iter().map(|(name, _)| name.as_str()).collect();
            return Err(refuse(format!("unknown key '{name}': {}", if known.is_empty() { "the route takes none".to_string() } else { format!("only {} are accepted", known.join(", ")) })));
        }
        if given[..position].iter().any(|(earlier, _)| earlier == name) {
            return Err(refuse(format!("key '{name}' is sent twice")));
        }
    }
    Ok(given)
}

fn failed(route: &Route, error: &tokio_postgres::Error) -> Failure {
    match error.as_db_error() {
        // a value Postgres cannot read as its datatype, a rule of a table, or the statement's own refusal (RAISE)
        Some(database) if ["22", "23", "P0"].iter().any(|class| database.code().code().starts_with(class)) => Failure::new(StatusCode::BAD_REQUEST, database.message().to_string()),
        _ if error.is_closed() => Failure::new(StatusCode::SERVICE_UNAVAILABLE, "postgres cannot be reached"),
        _ => crate::router::response::stopped(error).unwrap_or_else(|| {
            eprintln!("electron: route '{}': {error}", route.key);
            Failure::new(StatusCode::INTERNAL_SERVER_ERROR, "something went wrong")
        }),
    }
}

// Runs the route's statement with what the caller sent and answers its rows as JSON: the list
// of them, or the first one (`is_one_row`; none is 404). A GET shares a connection as a read of a
// table does, once its statement has shown itself quick; any other goes with the writes.
pub async fn answer(app: &AppState, route: &Route, user: Option<&User>, pairs: Vec<(String, String)>, body: &str) -> Result<Vec<u8>, Failure> {
    let given = sent(route, pairs, body)?;
    let held: Vec<Option<String>> = route
        .name
        .iter()
        .map(|name| match name.as_str() {
            ROUTE_CALLER => user.map(|user| user.id.to_string()),
            ROUTE_ROLE => user.map(|user| user.role.to_string()),
            _ => given.iter().find(|(known, _)| known == name).map(|(_, value)| value.clone()),
        })
        .collect();
    let values: Vec<(&(dyn ToSql + Sync), Type)> = held.iter().map(|value| (value as &(dyn ToSql + Sync), Type::TEXT)).collect();
    let unreachable = |error: String| {
        eprintln!("electron: route '{}': {error}", route.key);
        Failure::new(StatusCode::SERVICE_UNAVAILABLE, "postgres cannot be reached")
    };
    let found = if route.method == Method::GET {
        crate::postgres::rows(&*app.shared.read(&route.statement).await.map_err(unreachable)?, &route.statement, &values).await
    } else {
        crate::postgres::rows(&*app.shared.get(crate::postgres::Lane::Write).await.map_err(unreachable)?, &route.statement, &values).await
    }
    .map_err(|error| failed(route, &error))?;
    let Some(first) = found.first() else {
        return if route.is_one_row { Err(Failure::new(StatusCode::NOT_FOUND, "not found")) } else { Ok(b"[]".to_vec()) };
    };
    let keys = Writer::keys(&first.columns().iter().map(|column| column.name().to_string()).collect::<Vec<_>>());
    let writer = Writer::new(first.columns(), Style::Api).ok_or_else(|| unreachable("a column has a datatype that cannot be written".to_string()))?;
    let mut answer = Vec::with_capacity(found.len() * 128 + 16);
    if route.is_one_row {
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

    fn input() -> Vec<(String, String)> {
        vec![("status".to_string(), "smallint".to_string()), ("title".to_string(), "text".to_string())]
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
        let entry: Entry = serde_json::from_str(r#"{"id": 1000, "is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": null, "is_log": false, "cache": null}"#).unwrap();
        let route = Written { key: "GET /task/summary".to_string(), entry, sql: "task_summary".to_string(), input: Vec::new(), is_one_row: false };
        assert_eq!(unused(&folder, &[route]), ["'sql/also_old.sql' is used by no route: remove it, or name it in a route's 'sql' in api.json", "'sql/old.sql' is used by no route: remove it, or name it in a route's 'sql' in api.json"]);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_name_becomes_a_numbered_value_said_to_be_what_it_is() {
        let (statement, name) = numbered("SELECT id::text, ':status' AS a, \"a:title\" -- :none\n FROM task /* :none */ WHERE status = :status AND created_by_id = :caller AND (:title IS NULL OR title = :title) AND note = $x$ :none $x$;\n", &input()).unwrap();
        assert_eq!(statement, "SELECT id::text, ':status' AS a, \"a:title\" -- :none\n FROM task /* :none */ WHERE status = ($1::smallint) AND created_by_id = ($2::bigint) AND (($3::text) IS NULL OR title = ($3::text)) AND note = $x$ :none $x$");
        assert_eq!(name, ["status", "caller", "title"]);
        assert_eq!(numbered("SELECT :nothing", &input()).unwrap_err(), ":nothing is not in the route's input (and is not :caller or :role)");
        assert_eq!(numbered("SELECT $1", &input()).unwrap_err(), "a value is written by its name (:status), never $1");
    }

    #[test]
    fn every_problem_of_a_route_written_is_named() {
        let entry = |more: &str| serde_json::from_str::<Value>(&format!(r#"{{"id": 1000, "is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": null, "is_log": false, "cache": null{more}}}"#)).unwrap();
        let good = written("GET /task/summary", entry(r#", "sql": "task_summary", "input": {"status": "smallint"}, "is_one_row": false"#)).ok().unwrap();
        assert_eq!((good.sql.as_str(), good.input.len(), good.is_one_row, good.entry.id), ("task_summary", 1, false, 1000));
        let refused = |key: &str, more: &str| written(key, entry(more)).err().unwrap().join("; ");
        assert!(refused("GET /nothing", "").contains("'GET /nothing': is not a route of Electron's, so it is the project's own and needs 'sql' (sql, input, is_one_row)"));
        let all = r#", "sql": "a", "input": {}, "is_one_row": true"#;
        assert!(refused("PATCH /task", all).contains("is GET, POST, PUT or DELETE"));
        assert!(refused("GET /task/{id}", all).contains("a path of lowercase letters"));
        assert!(refused("GET /page/mine", all).contains("a path under /page/ or /static/ is Electron's"));
        assert!(refused("GET /a", r#", "sql": "../a", "input": {"caller": "bigint", "x": "varchar"}, "is_one_row": 1"#).contains("sql names a file of the folder 'sql'"));
        assert!(refused("GET /a", r#", "sql": "a", "input": {"caller": "bigint"}, "is_one_row": true"#).contains("input 'caller' must be a name"));
        assert!(written("GET /a", serde_json::from_str(r#"{"id": 5, "is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": null, "is_log": false, "cache": null, "sql": "a", "input": {}, "is_one_row": true}"#).unwrap()).err().unwrap()[0].contains("id must be 1000 or more"));
    }
}
