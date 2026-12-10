// SQL route: one statement answering rows (`route.rs` reads the entry and input). Project's from its `sql/` folder,
// Electron's packed in the binary (repo `sql/`, `core::statement`); only the source differs.
// Named values: `:status` (sent value, null if unsent), `:caller` id, `:role` (null without token). Each becomes `$n`
// cast to its datatype, sent as text; already checked by `Input::read`.
// Custom refusal: `electron_refuse(404, 'task not found')` (made in `postgres/apply.rs`, answered by `response::refused`).
// A `check_sql` of one of Electron's routes is read and bound the same way (project's file, the route's input), answering one
// boolean, always after Electron's own refusals: in one of Electron's statements, written in at its `CHECK_MARK`; in code, asked
// by the work once its own refusals are done (`Allowed`); on a write of rows, once per row sent, its `:<column>` the row's values
// (`RowCheck`).
// All prepared at start: one Postgres rejects stops the start, named.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use axum::body::Bytes;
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
// comments; `::` is Postgres's cast and stays. `row`: a check's columns of the written row (name, datatype), each read from
// the rows' source (`ROW_ALIAS`), not a value; the route's input wins a name both have. Answers the text, the values' names
// and the row's columns named.
fn numbered(sql: &str, input: &[Taken], row: &[(String, String)]) -> Result<(String, Vec<String>, Columns), String> {
    let text: Vec<char> = sql.chars().collect();
    let (mut out, mut name, mut at) = (String::with_capacity(sql.len() + 32), Vec::<String>::new(), 0);
    let mut row_named: Columns = Vec::new();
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
                    _ => match (input.iter().find(|taken| taken.name == word), row.iter().find(|(column, _)| *column == word)) {
                        (Some(taken), _) if taken.place == Place::File => FILE_DATATYPE,
                        (Some(taken), _) => taken.datatype.as_str(),
                        (None, Some(column)) => {
                            if !row_named.contains(column) {
                                row_named.push(column.clone());
                            }
                            out.push_str(&format!("({ROW_ALIAS}.\"{word}\")"));
                            at = close;
                            continue;
                        }
                        (None, None) if !row.is_empty() => return Err(format!(":{word} is not in the route's input, a column of a row the route writes, :{ROUTE_CALLER} or :{ROUTE_ROLE}")),
                        (None, None) => return Err(format!(":{word} is not in the route's input (and is not :{ROUTE_CALLER} or :{ROUTE_ROLE})")),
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
    Ok((out.trim().trim_end_matches(|letter: char| letter == ';' || letter.is_whitespace()).to_string(), name, row_named))
}

const FILE_DATATYPE: &str = "bytea";
// a row's columns a check names, each with its datatype
pub type Columns = Vec<(String, String)>;
// a row check's rows, each with its place among those sent (from 1) and the columns the check names
const ROW_ALIAS: &str = "electron_row";
pub const ROW_POSITION: &str = "electron_position";

// `.sql` files of the folder no route names: each stops the start (leftover of a removed/renamed route).
// Top-level only; dot-names are system files. Electron's own statement names never match files here.
pub fn unused(folder: &std::path::Path, written: &[Written], job: &[String]) -> Vec<String> {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        // no SQL routes: no folder
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => return vec![format!("'{ROUTE_FOLDER}' cannot be read: {error}")],
    };
    let mut names: Vec<String> = entries.filter_map(Result::ok).filter(|entry| entry.path().is_file()).filter_map(|entry| entry.file_name().into_string().ok()).filter(|name| !name.starts_with('.')).collect();
    names.sort();
    let is_named = |name: &str| job.iter().any(|job| job == name) || written.iter().any(|route| (!route.route.is_core && matches!(&route.work, Work::Sql { file, .. } if file == name)) || route.entry.check_sql.as_deref() == Some(name));
    names.iter().filter_map(|name| name.strip_suffix(".sql")).filter(|name| !is_named(name)).map(|name| format!("'{ROUTE_FOLDER}/{name}.sql' is used by no route or job: remove it, or name it in a route's 'sql' or 'check_sql' in api.json or a job's 'sql' in settings.json")).collect()
}

// Statement text and its name in messages: the project's from file, Electron's packed.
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

// A job in SQL: its text with each `:name` the entry's value of that name, written in as a literal (a number, true/false,
// 'text', 'json'::jsonb), so Postgres types it as it would a constant. Values are the project's own file's, fixed at
// start. No caller, no role (no one starts a scheduled run); every value used, every name a value.
pub fn job_text(file: &str, text: &str, values: &serde_json::Map<String, Value>) -> Result<String, String> {
    const MARK: &str = "electron_job_value";
    let taken: Vec<Taken> = values.keys().map(|name| Taken { name: name.clone(), datatype: MARK.to_string(), is_required: false, place: Place::Query }).collect();
    if text.len() > ROUTE_SQL_BYTES_MAX {
        return Err(format!("'{file}' is {} bytes: a statement is {ROUTE_SQL_BYTES_MAX} at most", text.len()));
    }
    let (mut sql, names, _) = numbered(text, &taken, &[]).map_err(|error| format!("'{file}': {}", error.replace("the route's input (and is not :caller or :role)", "the job's values (its entry's keys beside schedule and sql)")))?;
    if names.iter().any(|name| name == ROUTE_CALLER || name == ROUTE_ROLE) {
        return Err(format!("'{file}': :{ROUTE_CALLER} and :{ROUTE_ROLE} are a caller's, and no one calls a job"));
    }
    if let Some(unused) = values.keys().find(|name| !names.contains(name)) {
        return Err(format!("'{file}': the job's value '{unused}' is used by no :{unused}: use it, or leave it out of the entry"));
    }
    let literal = |value: &Value| match value {
        Value::String(text) => format!("'{}'", text.replace('\'', "''")),
        Value::Array(_) | Value::Object(_) => format!("'{}'::jsonb", value.to_string().replace('\'', "''")),
        Value::Null => "NULL".to_string(),
        plain => plain.to_string(),
    };
    for (position, name) in names.iter().enumerate().rev() {
        sql = sql.replace(&format!("(${}::{MARK})", position + 1), &format!("({})", literal(&values[name])));
    }
    Ok(sql)
}

// Where one of Electron's statements takes its route's check_sql: after its own refusals (on a send, after the row's own rules:
// the row written, refused after, so undone), one statement, one snapshot. `true` without a check; each of Electron's route
// statements holds it once (`tests`).
const CHECK_MARK: &str = "/* check_sql */";

// the check written in at the mark: false, null or no row refuses (403), its own `electron_refuse` in its own words
fn check_written(text: &str, check: &str) -> String {
    text.replacen(CHECK_MARK, &format!("CASE WHEN coalesce((\n{}\n), false) THEN true ELSE electron_refuse(403, 'not allowed') END", check.trim().trim_end_matches(|letter: char| letter == ';' || letter.is_whitespace())), 1)
}

// Read and number; :caller and :role need a token and an answer kept per user. The text, its names, how each is sent and the
// written row's columns it names (`row`: a row check's). One of Electron's statements takes its route's check at its mark.
type Bound = (String, String, Vec<String>, Vec<Type>, Columns);
fn bound(route: &Route, entry: &Entry, name: &str, is_core: bool, row: &[(String, String)]) -> Result<Bound, String> {
    let (key, input) = (route.key.as_str(), route.input.taken.as_slice());
    let (file, mut text) = source(key, name, is_core)?;
    if is_core {
        text = match (&entry.check_sql, text.matches(CHECK_MARK).count()) {
            (Some(check), 1) => check_written(&text, &source(key, check, false)?.1),
            (None, 1) => text.replacen(CHECK_MARK, "true", 1),
            (_, _) => return Err(format!("'{key}': '{file}' holds {CHECK_MARK} once, where its route's check_sql goes")),
        };
    }
    let (sql, name, row_named) = numbered(&text, input, row).map_err(|error| format!("'{key}': '{file}': {error}"))?;
    // caller known only with a token; an answer for one caller isn't another's
    if name.iter().any(|name| name == ROUTE_CALLER || name == ROUTE_ROLE) {
        if entry.is_public {
            return Err(format!("'{key}': '{file}' uses :{ROUTE_CALLER} or :{ROUTE_ROLE}, which only a token gives: the route cannot be is_public"));
        }
        if entry.cache.as_ref().is_some_and(|cache| !cache.is_per_user) {
            return Err(format!("'{key}': '{file}' uses :{ROUTE_CALLER} or :{ROUTE_ROLE}, so cache is_per_user must be true (one caller would be answered another's rows)"));
        }
    }
    let kind: Vec<Type> = name.iter().map(|name| if input.iter().any(|taken| taken.name == *name && taken.place == Place::File) { Type::BYTEA } else { Type::TEXT }).collect();
    Ok((file, sql, name, kind, row_named))
}

// A route's `check_sql` beside a code route's work: once, asked by the work (`Allowed`), or, on a write of rows (create, update,
// import), on each row it sends. On one of Electron's statements it is in the statement (`CHECK_MARK`).
pub enum Check {
    Once(Arc<Statement>),
    Rows(Arc<RowCheck>),
}

// A check on each row: `:<column>` is the row's value (the rows' source, `ROW_ALIAS`, holds each column named: sent, or null),
// the route's input, `:caller`, `:role` its values. One statement for every row: each answered with its place and verdict.
pub struct RowCheck {
    // `ROW_SOURCE` where the rows' source goes
    sql: String,
    name: Vec<String>,
    // the columns it names, with datatype: the rows' source gives each
    column: Columns,
}

const ROW_SOURCE: &str = "electron_rows_source";

// the check's own text inside the statement asking it of every row; the line breaks stop a closing `--` comment from taking
// what follows
fn row_statement(check: &str) -> String {
    format!("SELECT {ROW_ALIAS}.{ROW_POSITION}, electron_check.* FROM {ROW_SOURCE} {ROW_ALIAS} CROSS JOIN LATERAL (\n{check}\n) electron_check")
}

// A route's `check_sql`: always the project's file, on one of Electron's routes; one row of one boolean column. `row`: on a
// write of rows, the columns the route takes of every table it reaches (`object::row_columns`)
pub async fn prepare_check(client: &deadpool_postgres::Object, route: &Route, entry: &Entry, name: &str, row: Option<&[(String, String)]>) -> Result<Check, String> {
    let (file, sql, name, kind, column) = bound(route, entry, name, false, row.unwrap_or_default())?;
    let refused = |error: tokio_postgres::Error| format!("'{}': '{file}': {}", route.key, error.as_db_error().map_or_else(|| error.to_string(), |database| database.message().to_string()));
    let shape = format!("'{}': '{file}' is its check_sql, which answers one row of one boolean column (SELECT ... AS is_allowed)", route.key);
    if row.is_none() {
        return match client.prepare_typed(&sql, &kind).await {
            Ok(prepared) if prepared.columns().len() == 1 && *prepared.columns()[0].type_() == Type::BOOL => Ok(Check::Once(Arc::new(Statement { sql, name, kind, is_one_row: true }))),
            Ok(_) => Err(shape),
            Err(error) => Err(refused(error)),
        };
    }
    if kind.contains(&Type::BYTEA) {
        return Err(format!("'{}': '{file}' is a check of each row the file holds: it reads the rows' columns, never the file", route.key));
    }
    // tried on one typed row of nulls: what Postgres refuses, or not one boolean, stops the start
    let tried: Vec<String> = column.iter().map(|(name, datatype)| format!(", NULL::{datatype} AS \"{name}\"")).collect();
    let statement = row_statement(&sql);
    match client.prepare_typed(&statement.replace(ROW_SOURCE, &format!("(SELECT 1::bigint AS {ROW_POSITION}{})", tried.concat())), &kind).await {
        Ok(prepared) if prepared.columns().len() == 2 && *prepared.columns()[1].type_() == Type::BOOL => Ok(Check::Rows(Arc::new(RowCheck { sql: statement, name, column }))),
        Ok(_) => Err(shape),
        Err(error) => Err(refused(error)),
    }
}

// A row check bound to one call's values; the work gives the rows (`object.rs`).
pub struct Checked {
    check: Arc<RowCheck>,
    held: Vec<Option<String>>,
    key: String,
}

impl Checked {
    pub fn new(check: Arc<RowCheck>, route: &Route, user: Option<&User>, given: &[Option<String>]) -> Checked {
        Checked { held: held(&check.name, route, user, given), check, key: route.key.clone() }
    }

    // the columns the rows' source names, each with its datatype
    pub fn column(&self) -> &[(String, String)] {
        &self.check.column
    }

    // the place of the source's first value: after the check's own
    pub fn next_place(&self) -> usize {
        self.held.len() + 1
    }

    // `source`: the rows as a sub-select naming `ROW_POSITION` and each of `column`
    pub fn statement(&self, source: &str) -> String {
        self.check.sql.replace(ROW_SOURCE, source)
    }

    // the check's values, then the source's
    pub fn values<'a>(&'a self, source: &[(&'a (dyn ToSql + Sync), Type)]) -> Vec<(&'a (dyn ToSql + Sync), Type)> {
        self.held.iter().map(|value| (value as &(dyn ToSql + Sync), Type::TEXT)).chain(source.iter().cloned()).collect()
    }

    // the first row refused (its place), or none; a row answered not once is the project's statement wrong (500, named)
    pub fn refused_at(&self, found: &[tokio_postgres::Row], sent: usize) -> Result<Option<i64>, Failure> {
        let mut verdicts: Vec<(i64, Option<bool>)> = found.iter().map(|row| (row.get(0), row.get(1))).collect();
        verdicts.sort_by_key(|(position, _)| *position);
        let is_each_once = verdicts.len() == sent && verdicts.iter().enumerate().all(|(at, (position, _))| usize::try_from(*position).is_ok_and(|position| position == at + 1));
        if !is_each_once {
            eprintln!("electron: route '{}': its check_sql answered {} rows for {sent} rows sent, not one each", self.key, found.len());
            return Err(Failure::internal());
        }
        Ok(verdicts.into_iter().find(|(_, verdict)| *verdict != Some(true)).map(|(position, _)| position))
    }
}

// Read and prepare; every problem stops the start, named by route or file.
pub async fn prepare(client: &deadpool_postgres::Object, route: &Route, entry: &Entry, name: &str, is_one_row: bool) -> Result<Statement, String> {
    let (file, sql, name, kind, _) = bound(route, entry, name, route.is_core, &[])?;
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

// each name's value as text: the caller's id and role, else the input's (None if unsent)
fn held(name: &[String], route: &Route, user: Option<&User>, given: &[Option<String>]) -> Vec<Option<String>> {
    name.iter()
        .map(|name| match name.as_str() {
            ROUTE_CALLER => user.map(|user| user.id.to_string()),
            ROUTE_ROLE => user.map(|user| user.role.to_string()),
            _ => route.input.taken.iter().position(|taken| taken.name == *name).and_then(|position| given[position].clone()),
        })
        .collect()
}

// Runs with caller values. GET shares a connection like a table read once proven quick; others go with writes. `given`: text
// values in input order (None if unsent).
async fn run(app: &App, route: &Route, statement: &Statement, user: Option<&User>, given: &[Option<String>], file: Option<&[u8]>) -> Result<Vec<tokio_postgres::Row>, Failure> {
    let Statement { sql: statement, name, kind, .. } = statement;
    let held = held(name, route, user, given);
    let values: Vec<(&(dyn ToSql + Sync), Type)> = held.iter().zip(kind).map(|(value, kind)| (if *kind == Type::BYTEA { &file as &(dyn ToSql + Sync) } else { value as &(dyn ToSql + Sync) }, kind.clone())).collect();
    let unreachable = |error: String| Failure::unreachable(&format!("route '{}'", route.key), error);
    if route.method == Method::GET {
        crate::postgres::rows(&*app.shared.read(statement).await.map_err(unreachable)?, statement, &values).await
    } else {
        crate::postgres::rows(&*app.shared.get(crate::postgres::Lane::Write).await.map_err(unreachable)?, statement, &values).await
    }
    .map_err(|error| crate::router::response::refused(&format!("route '{}'", route.key), &error))
}

// A `check_sql`: true lets the work run; false or null is 403 `not allowed`, unless the statement refused in its own words
// (`electron_refuse`); not one row is the project's statement wrong (500, named in the server output).
async fn allowed(app: &App, route: &Route, statement: &Statement, user: Option<&User>, given: &[Option<String>], file: Option<&[u8]>) -> Result<(), Failure> {
    let found = run(app, route, statement, user, given, file).await?;
    match found.as_slice() {
        [row] if row.get::<_, Option<bool>>(0) == Some(true) => Ok(()),
        [_] => Err(Failure::new(StatusCode::FORBIDDEN, "not allowed")),
        _ => {
            eprintln!("electron: route '{}': its check_sql answered {} rows, not one", route.key, found.len());
            Err(Failure::internal())
        }
    }
}

// A code route's check_sql bound to one call. The work asks it once its own refusals are done (`Call::allowed`), so a caller
// hears Electron's refusal first; `route::answer` refuses an answer given without asking it (500, named).
pub struct Allowed {
    once: Option<Once>,
    asked: Arc<AtomicBool>,
}

struct Once {
    app: App,
    route: Arc<Route>,
    statement: Arc<Statement>,
    user: Option<User>,
    given: Vec<Option<String>>,
    file: Option<Bytes>,
}

impl Allowed {
    pub fn none() -> Allowed {
        Allowed { once: None, asked: Arc::new(AtomicBool::new(false)) }
    }

    pub fn new(app: App, route: Arc<Route>, statement: Arc<Statement>, user: Option<User>, given: Vec<Option<String>>, file: Option<Bytes>) -> Allowed {
        Allowed { once: Some(Once { app, route, statement, user, given, file }), asked: Arc::new(AtomicBool::new(false)) }
    }

    // a check is written: the work reads what Electron refuses before asking it (a row there, a user in reach)
    pub fn is_written(&self) -> bool {
        self.once.is_some()
    }

    pub async fn ask(&self) -> Result<(), Failure> {
        let Some(once) = &self.once else { return Ok(()) };
        self.asked.store(true, Ordering::Relaxed);
        allowed(&once.app, &once.route, &once.statement, once.user.as_ref(), &once.given, once.file.as_deref()).await
    }

    // kept by `route::answer` while the work holds the call: true once asked, or when there is nothing to ask
    pub fn is_asked(&self) -> impl Fn() -> bool + use<> {
        let (asked, is_written) = (self.asked.clone(), self.once.is_some());
        move || !is_written || asked.load(Ordering::Relaxed)
    }
}

// Answers JSON: list, or first row (`is_one_row`; none -> 404).
pub async fn rows(app: &App, route: &Route, statement: &Statement, user: Option<&User>, given: &[Option<String>], file: Option<&[u8]>) -> Result<Vec<u8>, Failure> {
    let found = run(app, route, statement, user, given, file).await?;
    let unreachable = |error: String| Failure::unreachable(&format!("route '{}'", route.key), error);
    let is_one_row = &statement.is_one_row;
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
        let before = answer.len();
        writer.row_keyed(&mut answer, row, &keys);
        if position == 0 {
            Writer::reserve_rest(&mut answer, before, found.len() - 1, usize::MAX);
        }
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

    // a job's values written in as literals, typed by Postgres as constants; no caller, every value used, every name a value
    #[test]
    fn a_job_in_sql_takes_its_values_by_name() {
        let values = |json: serde_json::Value| json.as_object().unwrap().clone();
        let text = "DELETE FROM t WHERE at < now() - make_interval(days => :day) AND name = :name AND tags @> :tags AND x = ':day' -- :day";
        assert_eq!(job_text("sql/a.sql", text, &values(serde_json::json!({"day": 30, "name": "o'k", "tags": ["a"]}))).unwrap(), "DELETE FROM t WHERE at < now() - make_interval(days => (30)) AND name = ('o''k') AND tags @> ('[\"a\"]'::jsonb) AND x = ':day' -- :day");
        assert_eq!(job_text("sql/a.sql", "SELECT :caller", &values(serde_json::json!({}))).unwrap_err(), "'sql/a.sql': :caller and :role are a caller's, and no one calls a job");
        assert_eq!(job_text("sql/a.sql", "SELECT 1", &values(serde_json::json!({"day": 1}))).unwrap_err(), "'sql/a.sql': the job's value 'day' is used by no :day: use it, or leave it out of the entry");
        assert_eq!(job_text("sql/a.sql", "SELECT :other", &values(serde_json::json!({}))).unwrap_err(), "'sql/a.sql': :other is not in the job's values (its entry's keys beside schedule and sql)");
    }

    // each of Electron's route statements takes its route's check at one place, after its own refusals
    #[test]
    fn a_check_is_written_into_electrons_statement_at_its_mark() {
        for (name, text) in crate::core::STATEMENT {
            assert_eq!(text.matches(CHECK_MARK).count(), 1, "{name}");
        }
        assert_eq!(check_written("WHERE /* check_sql */", "SELECT :caller > 0 AS is_allowed -- why\n;\n"), "WHERE CASE WHEN coalesce((\nSELECT :caller > 0 AS is_allowed -- why\n), false) THEN true ELSE electron_refuse(403, 'not allowed') END");
    }

    // unnamed folder statement stops the start; non-statement files ignored
    #[test]
    fn a_statement_no_route_names_is_reported() {
        let folder = std::env::temp_dir().join(format!("electron_route_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        assert!(unused(&folder, &[], &[]).is_empty());
        std::fs::create_dir_all(folder.join("kept.sql")).unwrap();
        for name in ["task_summary.sql", "old.sql", "also_old.sql", ".hidden.sql", "notes.txt", "kept.sql/inner.sql"] {
            std::fs::write(folder.join(name), "SELECT 1").unwrap();
        }
        let entry = |name: &str| serde_json::from_value::<Entry>(serde_json::json!({"id": 1000, "is_public": true, "sql": name})).expect("every key of the entry is written");
        // Electron's own statement names no file of the folder
        let route = [written("GET /task/summary", entry("task_summary"), false).ok().unwrap(), written("GET /old", entry("old"), true).ok().unwrap()];
        let unnamed = |name: &str| format!("'sql/{name}.sql' is used by no route or job: remove it, or name it in a route's 'sql' or 'check_sql' in api.json or a job's 'sql' in settings.json");
        assert_eq!(unused(&folder, &route, &[]), [unnamed("also_old"), unnamed("old")]);
        // a job in SQL names its file too
        assert_eq!(unused(&folder, &route, &["old".to_string()]), [unnamed("also_old")]);
        // and a check_sql of one of Electron's routes
        let checked = serde_json::from_value::<Entry>(serde_json::json!({"id": 61, "code": "a", "check_sql": "also_old"})).unwrap();
        let route = [route.into_iter().next().unwrap(), written("POST /my/logout", checked, true).ok().unwrap()];
        assert_eq!(unused(&folder, &route, &["old".to_string()]), Vec::<String>::new());
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_name_becomes_a_numbered_value_said_to_be_what_it_is() {
        let (statement, name, _) = numbered("SELECT id::text, ':status' AS a, \"a:title\" -- :none\n FROM task /* :none */ WHERE status = :status AND created_by_id = :caller AND (:title IS NULL OR title = :title) AND note = $x$ :none $x$ AND length(:photo) > 0;\n", &input(), &[]).unwrap();
        assert_eq!(statement, "SELECT id::text, ':status' AS a, \"a:title\" -- :none\n FROM task /* :none */ WHERE status = ($1::smallint) AND created_by_id = ($2::bigint) AND (($3::text) IS NULL OR title = ($3::text)) AND note = $x$ :none $x$ AND length(($4::bytea)) > 0");
        assert_eq!(name, ["status", "caller", "title", "photo"]);
        assert_eq!(numbered("SELECT :nothing", &input(), &[]).unwrap_err(), ":nothing is not in the route's input (and is not :caller or :role)");
        // a row check: a written row's column is read from the rows' source, the input winning a name both have
        let row = [("receiver_id".to_string(), "bigint".to_string()), ("status".to_string(), "integer".to_string())];
        let (statement, name, named) = numbered("SELECT :receiver_id <> :caller AND :status = 1 AND :receiver_id > 0", &input(), &row).unwrap();
        assert_eq!(statement, "SELECT (electron_row.\"receiver_id\") <> ($1::bigint) AND ($2::smallint) = 1 AND (electron_row.\"receiver_id\") > 0");
        assert_eq!((name, named), (vec!["caller".to_string(), "status".to_string()], vec![row[0].clone()]));
        assert_eq!(numbered("SELECT :nothing", &input(), &row).unwrap_err(), ":nothing is not in the route's input, a column of a row the route writes, :caller or :role");
        assert_eq!(numbered("SELECT $1", &input(), &[]).unwrap_err(), "a value is written by its name (:status), never $1");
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
