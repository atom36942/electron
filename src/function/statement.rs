// SQL route: one statement answering rows (`route.rs` reads the entry and input). Project's from its `sql/` folder,
// Electron's packed in the binary (repo `sql/`, `core::statement`); only the source differs.
// Named values: `:status` (sent value, null if unsent), `:caller` id, `:role` (null without token). Each becomes `$n`
// cast to its datatype, sent as text; already checked by `Input::read`.
// Custom refusal: `electron_refuse(404, 'task not found')` (made in `postgres/apply.rs`, answered by `response::refused`).
// All prepared at start: one Postgres rejects stops the start, named.

use axum::http::{Method, StatusCode};
use serde_json::Value;
use tokio_postgres::types::{ToSql, Type};

use crate::constant::{ROUTE_CALLER, ROUTE_FOLDER, ROUTE_ROLE, ROUTE_SQL_BYTES_MAX};
use crate::function::encode::{Style, Writer};
use crate::function::route::{Route, Work, Written};
use crate::router::input::{Given, Kind, Place, Taken};
use crate::router::middleware::{Entry, User};
use crate::router::response::Failure;
use crate::App;

// Text with `$n`, the name of each in order, how each is sent (file as bytes, else text), one row or list.
pub struct Statement {
    sql: String,
    name: Vec<String>,
    kind: Vec<Type>,
    is_one_row: bool,
}

// Names -> `$n::datatype` (file `bytea`), names in order. A name is `:word` outside strings, quoted identifiers and
// comments; `::` is Postgres's cast and stays.
fn numbered(sql: &str, input: &[Taken]) -> Result<(String, Vec<String>), String> {
    let text: Vec<char> = sql.chars().collect();
    let (mut out, mut name, mut at) = (String::with_capacity(sql.len() + 32), Vec::<String>::new(), 0);
    // copies up to the closer of the part opened at `at`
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
                // $tag$ ... $tag$: dollar-quoted text (function bodies)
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

const FILE_DATATYPE: &str = "bytea";

// `.sql` files of the folder no route names: each stops the start (leftover of a removed/renamed route).
// Top-level only; dot-names are system files. Electron's own statement names never match files here.
pub fn unused(folder: &std::path::Path, written: &[Written]) -> Vec<String> {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        // no SQL routes: no folder
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => return vec![format!("'{ROUTE_FOLDER}' cannot be read: {error}")],
    };
    let mut names: Vec<String> = entries.filter_map(Result::ok).filter(|entry| entry.path().is_file()).filter_map(|entry| entry.file_name().into_string().ok()).filter(|name| !name.starts_with('.')).collect();
    names.sort();
    let is_named = |name: &str| written.iter().any(|route| !route.route.is_core && matches!(&route.work, Work::Sql { file, .. } if file == name));
    names.iter().filter_map(|name| name.strip_suffix(".sql")).filter(|name| !is_named(name)).map(|name| format!("'{ROUTE_FOLDER}/{name}.sql' is used by no route: remove it, or name it in a route's 'sql' in api.json")).collect()
}

// Statement text and its name in messages: project's from file, Electron's packed.
fn source(key: &str, name: &str, is_core: bool) -> Result<(String, String), String> {
    if is_core {
        let file = format!("Electron's {ROUTE_FOLDER}/{name}.sql");
        return crate::core::statement(name).map(|text| (file, text.to_string())).ok_or_else(|| format!("'{key}': sql '{name}' is not a statement of Electron's"));
    }
    let file = format!("{ROUTE_FOLDER}/{name}.sql");
    match std::fs::read_to_string(&file) {
        Ok(text) if text.len() <= ROUTE_SQL_BYTES_MAX => Ok((file, text)),
        Ok(text) => Err(format!("'{file}' is {} bytes: a statement is {ROUTE_SQL_BYTES_MAX} at most", text.len())),
        Err(error) => Err(format!("'{key}': '{file}' cannot be read: {error}")),
    }
}

// Read and prepare; every problem stops the start, named by route or file.
pub async fn prepare(client: &deadpool_postgres::Object, route: &Route, entry: &Entry, name: &str, is_one_row: bool) -> Result<Statement, String> {
    let (key, input) = (route.key.as_str(), route.input.taken.as_slice());
    let (file, text) = source(key, name, route.is_core)?;
    let (sql, name) = numbered(&text, input).map_err(|error| format!("'{file}': {error}"))?;
    // caller known only with a token; an answer for one caller isn't another's
    if name.iter().any(|name| name == ROUTE_CALLER || name == ROUTE_ROLE) {
        if !entry.is_token {
            return Err(format!("'{key}': '{file}' uses :{ROUTE_CALLER} or :{ROUTE_ROLE}, which only a token gives: is_token must be true"));
        }
        if entry.cache.as_ref().is_some_and(|cache| !cache.is_per_user) {
            return Err(format!("'{key}': '{file}' uses :{ROUTE_CALLER} or :{ROUTE_ROLE}, so cache is_per_user must be true (one caller would be answered another's rows)"));
        }
    }
    let kind: Vec<Type> = name.iter().map(|name| if input.iter().any(|taken| taken.name == *name && taken.place == Place::File) { Type::BYTEA } else { Type::TEXT }).collect();
    match client.prepare_typed(&sql, &kind).await {
        Ok(prepared) if prepared.columns().is_empty() => Err(format!("'{file}': the statement must answer rows (a SELECT, or a write with RETURNING)")),
        Ok(prepared) if Writer::new(prepared.columns(), Style::Api).is_none() => Err(format!("'{file}': a column it answers has a datatype Electron does not write as JSON: say what it is (::text, ::jsonb)")),
        Ok(_) => Ok(Statement { sql, name, kind, is_one_row }),
        Err(error) => Err(format!("'{file}': {}", error.as_db_error().map_or_else(|| error.to_string(), |database| database.message().to_string()))),
    }
}

// Postgres array literal (`{"a","b"}`); already checked: items are texts or integers.
fn list_text(value: &Value) -> String {
    let mut out = String::from("{");
    for (position, item) in value.as_array().into_iter().flatten().enumerate() {
        if position > 0 {
            out.push(',');
        }
        match item {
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
            other => out.push_str(&other.to_string()),
        }
    }
    out.push('}');
    out
}

// Value as statement text, cast by Postgres (already of its datatype, `Input::read`): text as is, list as array literal,
// else caller's own text if kept (all digits, JSON), else the value (integer, bool).
pub fn text(taken: &Taken, given: Given) -> String {
    match (Kind::of(&taken.datatype), given.value, given.written) {
        (Kind::List, value, _) => list_text(&value),
        (_, _, Some(written)) => written,
        (_, Value::String(text), None) => text,
        (_, value, None) => value.to_string(),
    }
}

// Runs with caller values, answers JSON: list, or first row (`is_one_row`; none -> 404). GET shares a connection like
// a table read once proven quick; others go with writes. `given`: text values in input order (None if unsent).
pub async fn rows(app: &App, route: &Route, statement: &Statement, user: Option<&User>, given: &[Option<String>], file: Option<&[u8]>) -> Result<Vec<u8>, Failure> {
    let Statement { sql: statement, name, kind, is_one_row } = statement;
    let held: Vec<Option<String>> = name
        .iter()
        .map(|name| match name.as_str() {
            ROUTE_CALLER => user.map(|user| user.id.to_string()),
            ROUTE_ROLE => user.map(|user| user.role.to_string()),
            _ => route.input.taken.iter().position(|taken| taken.name == *name).and_then(|position| given[position].clone()),
        })
        .collect();
    let values: Vec<(&(dyn ToSql + Sync), Type)> = held.iter().zip(kind).map(|(value, kind)| (if *kind == Type::BYTEA { &file as &(dyn ToSql + Sync) } else { value as &(dyn ToSql + Sync) }, kind.clone())).collect();
    let unreachable = |error: String| Failure::unreachable(&format!("route '{}'", route.key), error);
    let found = if route.method == Method::GET {
        crate::postgres::rows(&*app.shared.read(statement).await.map_err(unreachable)?, statement, &values).await
    } else {
        crate::postgres::rows(&*app.shared.get(crate::postgres::Lane::Write).await.map_err(unreachable)?, statement, &values).await
    }
    .map_err(|error| crate::router::response::refused(&format!("route '{}'", route.key), &error))?;
    let Some(first) = found.first() else {
        return if *is_one_row { Err(Failure::new(StatusCode::NOT_FOUND, "not found")) } else { Ok(b"[]".to_vec()) };
    };
    let keys = Writer::keys(&first.columns().iter().map(|column| column.name().to_string()).collect::<Vec<_>>());
    let writer = Writer::new(first.columns(), Style::Api).ok_or_else(|| unreachable("a column has a datatype that cannot be written".to_string()))?;
    let mut answer = Vec::with_capacity(found.len() * 128 + 16);
    if *is_one_row {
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
    use crate::constant::ROUTE_FILE;
    use crate::function::route::written;
    use crate::router::input::taken;

    fn input() -> Vec<Taken> {
        vec![taken("status", "smallint", false, Place::Query), taken("title", "text", false, Place::Query), taken("photo", ROUTE_FILE, false, Place::File)]
    }

    // unnamed folder statement stops the start; non-statement files ignored
    #[test]
    fn a_statement_no_route_names_is_reported() {
        let folder = std::env::temp_dir().join(format!("electron_route_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        assert!(unused(&folder, &[]).is_empty());
        std::fs::create_dir_all(folder.join("kept.sql")).unwrap();
        for name in ["task_summary.sql", "old.sql", "also_old.sql", ".hidden.sql", "notes.txt", "kept.sql/inner.sql"] {
            std::fs::write(folder.join(name), "SELECT 1").unwrap();
        }
        let entry = |name: &str| serde_json::from_value::<Entry>(serde_json::json!({"id": 1000, "is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": null, "is_log": false, "cache": null, "sql": name, "code": null, "input": {}, "is_one_row": false})).expect("every key of the entry is written");
        // Electron's own statement names no file of the folder
        let route = [written("GET /task/summary", entry("task_summary"), false).ok().unwrap(), written("GET /old", entry("old"), true).ok().unwrap()];
        assert_eq!(unused(&folder, &route), ["'sql/also_old.sql' is used by no route: remove it, or name it in a route's 'sql' in api.json", "'sql/old.sql' is used by no route: remove it, or name it in a route's 'sql' in api.json"]);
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

    // Caller values reach statements as text of their datatype, via the one reader, body and query alike.
    #[test]
    fn a_value_is_sent_to_a_statement_as_postgres_reads_it() {
        use crate::router::input::{Body, Input};
        const LONG: &str = "12345678901234567890.123456789012345678901234567890";
        let sent = |datatype: &str, place: Place, written: &str| {
            let input = Input { taken: vec![taken("x", datatype, false, place)], body: Body::Json, is_open: false, is_query_open: false };
            let (pairs, body) = if place == Place::Query { (vec![("x".to_string(), written.to_string())], String::new()) } else { (Vec::new(), format!(r#"{{"x": {written}}}"#)) };
            let given = input.read(Vec::new(), pairs, body.into()).map_err(|failure| failure.1)?.value.remove(0).expect("the value was sent");
            Ok::<String, String>(text(&input.taken[0], given))
        };
        assert_eq!(sent("text[]", Place::Body, r#"["a", "b c", "say \"hi\"", "back\\slash", "{x,y}"]"#).unwrap(), r#"{"a","b c","say \"hi\"","back\\slash","{x,y}"}"#);
        assert_eq!(sent("bigint[]", Place::Query, "[1, 2, 3]").unwrap(), "{1,2,3}");
        assert_eq!(sent("text[]", Place::Body, "[]").unwrap(), "{}");
        for wrong in ["{a,b}", "a"] {
            assert_eq!(sent("text[]", Place::Query, wrong).unwrap_err(), "'x' must be a list");
        }
        assert_eq!(sent("text[]", Place::Body, r#"["a", null]"#).unwrap_err(), "'x' must be a list (text[])");
        // all digits kept, body and query
        assert_eq!(sent("numeric", Place::Body, LONG).unwrap(), LONG);
        assert_eq!(sent("numeric", Place::Query, LONG).unwrap(), LONG);
        assert_eq!(sent("numeric", Place::Body, "1.50").unwrap(), "1.50");
        assert_eq!(sent("bigint", Place::Body, "9223372036854775807").unwrap(), "9223372036854775807");
        assert_eq!(sent("smallint", Place::Body, "5").unwrap(), "5");
        assert_eq!(sent("boolean", Place::Body, "true").unwrap(), "true");
        // wrong datatype never reaches the statement
        assert_eq!(sent("numeric", Place::Body, r#""1.50""#).unwrap_err(), "'x' must be a number");
        assert_eq!(sent("smallint", Place::Query, "40000").unwrap_err(), "'x' must be a whole number (smallint)");
        // text as is; JSON as written, text inside too
        assert_eq!(sent("text", Place::Body, r#""five""#).unwrap(), "five");
        assert_eq!(sent("date", Place::Query, "2026-01-31").unwrap(), "2026-01-31");
        assert_eq!(sent("jsonb", Place::Body, r#"{"a": [1.10]}"#).unwrap(), r#"{"a": [1.10]}"#);
        assert_eq!(sent("jsonb", Place::Body, r#""five""#).unwrap(), r#""five""#);
        assert_eq!(sent("jsonb", Place::Query, r#"{"a": 1}"#).unwrap(), r#"{"a": 1}"#);
    }
}
