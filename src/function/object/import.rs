// Import: a CSV file of rows created, updated or deleted, all or none (`docs/internal/writes.md`).

use std::time::Duration;

use axum::http::StatusCode;
use tokio_postgres::types::{ToSql, Type};

use super::{caller_noted, parent_refused, parents_counted, parents_held, parents_owned, refused, within, writable};
use crate::constant::{CREATOR_COLUMN, IMPORT_ADMIN_KEPT, IMPORT_CALLER_MAX, IMPORT_CONCURRENT_MAX, IMPORT_LINE_COLUMN, IMPORT_ROW_MAX, IMPORT_TABLE, IMPORT_TIMEOUT_SEC, UPDATER_COLUMN};
use crate::function::access::{Route, Tier};
use crate::function::export::{Taken, Turns};
use crate::router::middleware::Counted;
use crate::function::statement::{Checked, ROW_POSITION};
use crate::router::response::{changed_meanwhile, Failure};
use crate::AppState;

#[derive(Clone, Copy, PartialEq)]
pub enum Import {
    Create,
    Update,
    Delete,
}

// What the caller asked: the action, and on a create whether a row a unique or exclusion rule refuses is left out (`on_conflict`
// `skip`: `ON CONFLICT DO NOTHING`, counted as skipped) or stops the import.
#[derive(Clone, Copy)]
pub struct Asked {
    pub mode: Import,
    pub is_skipped: bool,
}

// Each import holds a pool connection and its file while it runs: capped as exports are (`export::Turns`), one per caller,
// IMPORT_ADMIN_KEPT kept for /admin; over the cap refused, retry.
static IMPORTING: std::sync::LazyLock<Turns> = std::sync::LazyLock::new(|| Turns::new(IMPORT_CONCURRENT_MAX, IMPORT_ADMIN_KEPT, IMPORT_CALLER_MAX));

fn turn(caller: i64, is_admin: bool) -> Result<crate::function::export::Turn, Failure> {
    IMPORTING.take(Counted::User(caller), is_admin).map_err(|taken| match taken {
        Taken::Caller => Failure::new(StatusCode::TOO_MANY_REQUESTS, format!("{IMPORT_CALLER_MAX} import of yours is running, the most at once: try again when it ends")),
        Taken::All => Failure::new(StatusCode::SERVICE_UNAVAILABLE, format!("{IMPORT_CONCURRENT_MAX} imports are running, the most at once: try again shortly")),
    })
}

// The first line as COPY reads it (CSV quoting: a name may be double-quoted, holding a comma or a doubled quote), so the
// columns checked are the columns copied.
fn header(body: &[u8]) -> Result<Vec<String>, Failure> {
    let line = body.split(|byte| *byte == b'\n').next().unwrap_or_default();
    let line = std::str::from_utf8(line).map_err(|_| Failure::bad_request("the file is not UTF-8 text"))?.trim_start_matches('\u{feff}').trim_end_matches('\r');
    if line.trim().is_empty() {
        return Err(Failure::bad_request("the file is empty: its first line names the columns"));
    }
    let (mut names, mut name, mut is_quoted, mut characters) = (Vec::new(), String::new(), false, line.chars().peekable());
    while let Some(character) = characters.next() {
        match (character, is_quoted) {
            ('"', true) if characters.peek() == Some(&'"') => {
                characters.next();
                name.push('"');
            }
            ('"', _) => is_quoted = !is_quoted,
            (',', false) => names.push(std::mem::take(&mut name)),
            (other, _) => name.push(other),
        }
    }
    if is_quoted {
        return Err(Failure::bad_request("the first line leaves a quote open"));
    }
    names.push(name);
    Ok(names.iter().map(|name| name.trim().to_string()).collect())
}

// CSV, first line the columns; `COPY` into a call-long temp table, then one statement writes: all or none.
// create: new rows, missing columns take defaults; update: row by key takes the other columns; delete: file holds the key alone.
// Answers the rows written and those skipped (0 unless asked).
pub async fn import(app: &AppState, route: &Route, table: &str, asked: Asked, body: axum::body::Bytes, caller: i64, checked: Option<&Checked>) -> Result<(u64, u64), Failure> {
    let Asked { mode, is_skipped } = asked;
    let action = match mode {
        Import::Create => "created in",
        Import::Update => "updated",
        Import::Delete => "deleted from",
    };
    let writable = writable(app, route, table, action)?;
    let key = writable.key.as_deref();
    let columns = header(&body)?;
    for (position, column) in columns.iter().enumerate() {
        if !writable.fields().iter().any(|field| field.name == *column) {
            return Err(Failure::bad_request(format!("'{column}' is not accepted")));
        }
        if columns[..position].contains(column) {
            return Err(Failure::bad_request(format!("'{column}' is named twice")));
        }
    }
    let others: Vec<&String> = columns.iter().filter(|column| Some(column.as_str()) != key).collect();
    match (mode, key) {
        (Import::Create, _) => {}
        (_, None) => return Err(Failure::bad_request(format!("table '{table}' cannot be {action}"))),
        (_, Some(key)) if !columns.iter().any(|column| column == key) => return Err(Failure::bad_request(format!("'{key}' is required: it names the row"))),
        (Import::Update, _) if others.is_empty() => return Err(Failure::bad_request("the file names no column to change")),
        (Import::Delete, Some(key)) if !others.is_empty() => return Err(Failure::bad_request(format!("a delete takes '{key}' alone, not '{}'", others[0]))),
        _ => {}
    }
    // without a quote every line break ends a row: too many rows are refused before any is copied (with quotes the count is
    // only an upper bound, so the copy counts)
    let lines = body.split(|byte| *byte == b'\n').filter(|line| !line.is_empty() && *line != b"\r").count().saturating_sub(1);
    if !body.contains(&b'"') && lines > usize::try_from(IMPORT_ROW_MAX).unwrap_or(usize::MAX) {
        return Err(too_many(lines));
    }
    let _turn = turn(caller, route.tier == Tier::Admin)?;

    // a transaction needs its own connection; the whole run within IMPORT_TIMEOUT_SEC, cancelled on the server past it
    let mut client = app.pool.get().await.map_err(|error| Failure::unreachable("object", error))?;
    let cancel = client.cancel_token();
    let file = File { table, mode, is_skipped, key, columns: &columns, others: &others, caller, checked };
    match tokio::time::timeout(Duration::from_secs(IMPORT_TIMEOUT_SEC), written(&mut client, writable, &file, body)).await {
        Ok(written) => written,
        Err(_) => {
            let _ = cancel.cancel_query(crate::postgres::tls()).await;
            // the cancel lands whenever Postgres reads it, maybe on the connection's next statement: never reused
            drop(deadpool_postgres::Object::take(client));
            Err(Failure::new(StatusCode::GATEWAY_TIMEOUT, format!("the import was stopped after {IMPORT_TIMEOUT_SEC} seconds: send fewer rows at once")))
        }
    }
}

struct File<'a> {
    table: &'a str,
    mode: Import,
    is_skipped: bool,
    key: Option<&'a str>,
    columns: &'a [String],
    others: &'a [&'a String],
    caller: i64,
    checked: Option<&'a Checked>,
}

fn too_many(rows: impl std::fmt::Display) -> Failure {
    Failure::bad_request(format!("the file holds {rows} rows: at most {IMPORT_ROW_MAX} in one call"))
}

async fn written(client: &mut deadpool_postgres::Object, writable: &super::Writable, file: &File<'_>, body: axum::body::Bytes) -> Result<(u64, u64), Failure> {
    use futures_util::SinkExt;
    let File { table, mode, is_skipped, key, columns, others, caller, checked } = *file;
    let quoted = |names: &[&String]| names.iter().map(|name| format!("\"{name}\"")).collect::<Vec<_>>().join(", ");
    let all: Vec<&String> = columns.iter().collect();
    let mut transaction = client.transaction().await.map_err(refused)?;
    // Temp table has the table's types, none of its rules (met on write), and each row's place in the file
    // (`IMPORT_LINE_COLUMN`, counted in the copy's order) to name a refused line. Sent with the copy's start: one trip
    let setup = format!(
        "SET LOCAL statement_timeout = '{IMPORT_TIMEOUT_SEC}s'; CREATE TEMP TABLE {IMPORT_TABLE} ON COMMIT DROP AS SELECT {} FROM \"{table}\" WITH NO DATA; ALTER TABLE {IMPORT_TABLE} ADD COLUMN {IMPORT_LINE_COLUMN} bigint GENERATED ALWAYS AS IDENTITY",
        quoted(&all)
    );
    let copy = format!("COPY {IMPORT_TABLE} ({}) FROM STDIN WITH (FORMAT csv, HEADER true)", quoted(&all));
    let (set, sink) = tokio::join!(transaction.batch_execute(&setup), transaction.copy_in::<_, axum::body::Bytes>(&copy));
    set.map_err(refused)?;
    let sink = sink.map_err(refused)?;
    let mut sink = std::pin::pin!(sink);
    sink.send(body).await.map_err(refused_line)?;
    let rows = sink.finish().await.map_err(refused_line)?;
    if rows == 0 {
        return Err(Failure::bad_request("the file holds no row"));
    }
    if rows > u64::try_from(IMPORT_ROW_MAX).unwrap_or(u64::MAX) {
        return Err(too_many(rows));
    }
    // each row named once, by a key
    if let Some(key) = key.filter(|_| mode != Import::Create) {
        let named = transaction.query_one(&format!("SELECT count(DISTINCT \"{key}\") FROM {IMPORT_TABLE}"), &[]).await.map_err(refused)?.get::<_, i64>(0);
        if u64::try_from(named).unwrap_or(0) != rows {
            return Err(Failure::bad_request(format!("'{key}' names {named} rows in {rows} lines: each line names one row, once")));
        }
    }
    // text as a JSON write takes it: never empty or only spaces (one query for every text column)
    let texts: Vec<&String> = all.iter().copied().filter(|column| writable.fields().iter().any(|field| field.name == **column && field.datatype == "text")).collect();
    if !texts.is_empty() {
        let first: Vec<String> = texts.iter().map(|column| format!("min({IMPORT_LINE_COLUMN}) FILTER (WHERE \"{column}\" ~ '^[[:space:]]*$')")).collect();
        let found = transaction.query_one(&format!("SELECT {} FROM {IMPORT_TABLE}", first.join(", ")), &[]).await.map_err(refused)?;
        let empty = texts.iter().enumerate().filter_map(|(position, column)| Some((found.get::<_, Option<i64>>(position)?, *column))).min();
        if let Some((line, column)) = empty {
            return Err(Failure::bad_request(format!("line {}: '{column}' cannot be empty or only spaces", line + 1)));
        }
    }
    // the route's check_sql asked of each line's row, before any is written: each column it names the line's, or null where the file has none
    if let Some(checked) = checked {
        let named: Vec<String> = checked.column().iter().map(|(name, datatype)| if columns.contains(name) { format!(", i.\"{name}\"") } else { format!(", NULL::{datatype} AS \"{name}\"") }).collect();
        let source = format!("(SELECT i.{IMPORT_LINE_COLUMN} AS {ROW_POSITION}{} FROM {IMPORT_TABLE} i)", named.concat());
        let found = transaction.query_typed(&checked.statement(&source), &checked.values(&[])).await.map_err(refused)?;
        if let Some(line) = checked.refused_at(&found, usize::try_from(rows).unwrap_or(usize::MAX))? {
            // the header is line 1
            return Err(Failure::new(StatusCode::FORBIDDEN, format!("line {}: not allowed", line + 1)));
        }
    }
    let parents = parents_owned(writable, &columns.iter().collect::<Vec<_>>());
    // the caller is $1; a where's values follow it
    let ([within_t], fixed) = within(writable, ["t"], 1)?;
    // the statement reading the file's rows from `source` (aliased `i`): all of them, or a start of them while a refused line is sought
    let statement = |source: &str| match (mode, key) {
        (Import::Create, _) => {
            let (mut into, mut from) = (quoted(&all), quoted(&all));
            if writable.is_creator_set {
                into.push_str(&format!(", \"{CREATOR_COLUMN}\""));
                from.push_str(", $1::bigint");
            }
            let held = parents_held(&parents, IMPORT_TABLE, "$1::bigint").map(|held| format!(" WHERE {held}")).unwrap_or_default();
            let skipped = if is_skipped { " ON CONFLICT DO NOTHING" } else { "" };
            Ok(format!("INSERT INTO \"{table}\" ({into}) SELECT {from} FROM {source}{held}{skipped}"))
        }
        (Import::Update, Some(key)) => {
            let mut sets: Vec<String> = others.iter().map(|column| format!("\"{column}\" = i.\"{column}\"")).collect();
            if writable.is_updater_set {
                sets.push(format!("\"{UPDATER_COLUMN}\" = $1::bigint"));
            }
            // a logged table's trigger takes the caller from the statement's setting (`log_change`)
            Ok(format!("UPDATE \"{table}\" t SET {} FROM {source} WHERE t.\"{key}\" = i.\"{key}\"{within_t}{}", sets.join(", "), caller_noted(writable, "$1::bigint")))
        }
        (_, Some(key)) => Ok(format!("DELETE FROM \"{table}\" t USING {source} WHERE t.\"{key}\" = i.\"{key}\"{within_t}{}", caller_noted(writable, "$1::bigint"))),
        (_, None) => Err(Failure::bad_request(format!("table '{table}' cannot be changed so"))),
    };
    // caller typed bigint up front, so a statement not naming it still prepares; the where's values text
    let types: Vec<Type> = std::iter::once(Type::INT8).chain(fixed.iter().map(|_| Type::TEXT)).collect();
    let values: Vec<&(dyn ToSql + Sync)> = std::iter::once(&caller as &(dyn ToSql + Sync)).chain(fixed.iter().map(|value| value as &(dyn ToSql + Sync))).collect();
    // written under a savepoint: refused for a line's content, the transaction still seeks which line
    let whole = statement(&format!("{IMPORT_TABLE} i"))?;
    let attempt = transaction.savepoint("electron_write").await.map_err(refused)?;
    let outcome = match attempt.prepare_typed(&whole, &types).await {
        Ok(prepared) => attempt.execute(&prepared, &values).await,
        Err(error) => Err(error),
    };
    let written = match outcome {
        Ok(written) => {
            attempt.commit().await.map_err(refused)?;
            written
        }
        Err(error) if crate::postgres::is_content_refusal(&error) => {
            attempt.rollback().await.map_err(refused)?;
            let mut refusal = refused(error);
            // rows[..taken] are taken, rows[..failing] refused: a start that fails (a value, a check, a unique, a parent) fails
            // in every longer one, so halving finds the first refused line in at most log2(IMPORT_ROW_MAX) tries
            let (mut taken, mut failing) = (0, rows);
            while failing - taken > 1 {
                let middle = taken + (failing - taken) / 2;
                let tried = statement(&format!("(SELECT * FROM {IMPORT_TABLE} WHERE {IMPORT_LINE_COLUMN} <= {middle}) i"))?;
                let attempt = transaction.savepoint("electron_seek").await.map_err(refused)?;
                let outcome = match attempt.prepare_typed(&tried, &types).await {
                    Ok(prepared) => attempt.execute(&prepared, &values).await,
                    Err(error) => Err(error),
                };
                attempt.rollback().await.map_err(refused)?;
                match outcome {
                    Ok(_) => taken = middle,
                    Err(error) if crate::postgres::is_content_refusal(&error) => (failing, refusal) = (middle, refused(error)),
                    Err(_) => return Err(refusal),
                }
            }
            // the header is line 1
            return Err(Failure::new(refusal.0, format!("line {}: {}", failing + 1, refusal.1)));
        }
        Err(error) => return Err(refused(error)),
    };
    if written != rows && !parents.is_empty() {
        let counted = transaction.prepare_typed(&parents_counted(&parents, IMPORT_TABLE, "$1::bigint"), &[Type::INT8]).await.map_err(refused)?;
        if let Some(failure) = parent_refused(&transaction.query_one(&counted, &[&caller]).await.map_err(refused)?, &parents) {
            return Err(failure);
        }
    }
    if written != rows && !is_skipped {
        // dropping the transaction undoes the writes
        return Err(match mode {
            // checked parents counted none outside the caller's this time: one changed between the two statements
            Import::Create => changed_meanwhile(),
            Import::Update => Failure::new(StatusCode::NOT_FOUND, format!("{} of {rows} rows not found: nothing is updated", rows - written)),
            Import::Delete => Failure::new(StatusCode::NOT_FOUND, format!("{} of {rows} rows not found: nothing is deleted", rows - written)),
        });
    }
    transaction.commit().await.map_err(refused)?;
    Ok((written, rows - written))
}

// with its line; no line = not about content (copy stopped, connection lost): answered as any other
fn refused_line(error: tokio_postgres::Error) -> Failure {
    let line = error.as_db_error().and_then(|database| Some((database.message(), database.where_()?.split("line ").nth(1)?.split(|character: char| !character.is_ascii_digit()).next().filter(|line| !line.is_empty())?)));
    match line {
        Some((message, line)) => Failure::bad_request(format!("line {line}: {message}")),
        None => refused(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // the header as COPY reads it: quoted names may hold a comma or a doubled quote
    #[test]
    fn the_first_line_is_read_as_csv() {
        assert_eq!(header(b"\xef\xbb\xbfid, \"title\",code\r\n1,a,b").ok().unwrap(), ["id", "title", "code"]);
        assert_eq!(header(b"\"a,b\",\"say \"\"hi\"\"\"\n").ok().unwrap(), ["a,b", "say \"hi\""]);
        assert_eq!(header(b"\"open,b\n").err().unwrap().1, "the first line leaves a quote open");
        assert_eq!(header(b"\n1").err().unwrap().1, "the file is empty: its first line names the columns");
    }

    // At most IMPORT_CONCURRENT_MAX at once, one per caller, IMPORT_ADMIN_KEPT only for /admin: one role-2 user cannot
    // hold every turn, so an admin import always has one
    #[test]
    fn imports_run_a_few_at_a_time_one_per_caller_with_a_turn_kept_for_admin() {
        let user = turn(1, false).ok().expect("a turn is free");
        assert_eq!(turn(1, false).err().map(|refused| (refused.0, refused.1)), Some((StatusCode::TOO_MANY_REQUESTS, "1 import of yours is running, the most at once: try again when it ends".to_string())));
        assert_eq!(turn(2, false).err().unwrap().0, StatusCode::SERVICE_UNAVAILABLE);
        let admin = turn(3, true).ok().expect("the admin's turn is kept");
        assert_eq!(turn(4, true).err().map(|refused| (refused.0, refused.1)), Some((StatusCode::SERVICE_UNAVAILABLE, "2 imports are running, the most at once: try again shortly".to_string())));
        drop((user, admin));
        assert!(turn(1, false).is_ok());
    }
}
