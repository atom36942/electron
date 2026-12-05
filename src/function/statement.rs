// A project's route in SQL (`route.rs` reads its entry and what a caller sent): one statement of
// the folder `sql` that answers rows.
//
// A statement names its values: `:status` is the value sent (null when it is not), `:caller` the
// caller's id and `:role` their role (null on a route without a token). Each becomes a numbered
// value said to be its datatype, sent as text and cast by Postgres, which refuses a wrong one in
// its own words.
//
// Every statement is prepared at start, so one Postgres does not take stops the start, named.

use axum::http::{Method, StatusCode};
use serde_json::Value;
use tokio_postgres::types::{ToSql, Type};

use crate::constant::{ROUTE_CALLER, ROUTE_FOLDER, ROUTE_ROLE, ROUTE_SQL_BYTES_MAX};
use crate::function::encode::{Style, Writer};
use crate::function::route::{Given, Place, Route, Taken, Work, Written};
use crate::router::input::Kind;
use crate::router::middleware::{Entry, User};
use crate::router::response::Failure;
use crate::App;

// A statement ready to run: its text with `$1`, `$2` where the names were, the name each stands
// for in order, what each is sent as (a file as bytes, any other as text), and whether it answers
// the first row or the list.
pub struct Statement {
    sql: String,
    name: Vec<String>,
    kind: Vec<Type>,
    is_one_row: bool,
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

// The statement of a route, read from its file and prepared: every problem of it stops the
// start, named by the route or the file.
pub async fn prepare(client: &deadpool_postgres::Object, key: &str, entry: &Entry, name: &str, input: &[Taken], is_one_row: bool) -> Result<Statement, String> {
    let file = format!("{ROUTE_FOLDER}/{name}.sql");
    let text = match std::fs::read_to_string(&file) {
        Ok(text) if text.len() <= ROUTE_SQL_BYTES_MAX => text,
        Ok(text) => return Err(format!("'{file}' is {} bytes: a statement is {ROUTE_SQL_BYTES_MAX} at most", text.len())),
        Err(error) => return Err(format!("'{key}': '{file}' cannot be read: {error}")),
    };
    let (sql, name) = numbered(&text, input).map_err(|error| format!("'{file}': {error}"))?;
    // who calls is known only with a token, and an answer made for one caller is not another's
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
pub fn text(taken: &Taken, given: Given) -> Result<String, Failure> {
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

// Runs the route's statement with what the caller sent and answers its rows as JSON: the list
// of them, or the first one (`is_one_row`; none is 404). A GET shares a connection as a read of a
// table does, once its statement has shown itself quick; any other goes with the writes.
pub async fn rows(app: &App, route: &Route, statement: &Statement, user: Option<&User>, given: &[(String, String)], file: Option<&[u8]>) -> Result<Vec<u8>, Failure> {
    let Statement { sql: statement, name, kind, is_one_row } = statement;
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
        let entry: Entry = serde_json::from_str(r#"{"id": 1000, "is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": null, "is_log": false, "cache": null, "sql": "task_summary", "code": null, "input": {}, "is_one_row": false}"#).expect("every key of the entry is written");
        let route = written("GET /task/summary", entry).ok().unwrap();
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

    // A list reaches a statement as Postgres reads one, from a body and from a query string alike.
    #[test]
    fn a_list_is_sent_to_a_statement_as_postgres_reads_one() {
        let text = |datatype: &str, given: Given| text(&Taken { name: "x".to_string(), datatype: datatype.to_string(), is_required: false, place: Place::Body }, given).map_err(|failure| failure.1);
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

}
