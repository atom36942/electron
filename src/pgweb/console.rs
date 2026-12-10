// PgWeb SQL console: run any SQL on the console's own session (`Connection::console`), show rows, cancel (full download: `download.rs`).
// SQL runs as typed by design; guards only hold costly mistakes (DROP, UPDATE without WHERE) until the page confirms. Read-only mode runs it
// inside BEGIN READ ONLY ... ROLLBACK: Postgres refuses every write, and what it set is undone. Every path reads rows as they stream and keeps
// at most PGWEB_RESULT_ROWS_MAX rows and PGWEB_RESULT_BYTES_MAX bytes of them.

use std::pin::pin;

use futures_util::TryStreamExt;
use serde_json::{json, Value};
use tokio_postgres::types::{ToSql, Type};
use tokio_postgres::{Client, Row, SimpleQueryMessage};

use crate::function::encode::{Style, Writer};
use super::{cast, flag, lock, made, names, query_error, readable_once, text, timed, Connection};
use crate::constant::{PGWEB_QUERY_TIMEOUT_SEC, PGWEB_RESULT_BYTES_MAX, PGWEB_RESULT_ROWS_MAX};

// reads rows but can't be wrapped (SELECT INTO, writing WITH, a script): run as typed
const SYNTAX_ERROR: &str = "42601";
const FEATURE_NOT_SUPPORTED: &str = "0A000";
// would end the read-only transaction, leaving the rest of a script outside it
const TRANSACTION_CONTROL: [&str; 9] = ["begin", "start transaction", "commit", "end", "rollback", "abort", "savepoint", "release", "prepare transaction"];
pub(super) const NO_PARAMETERS: [&(dyn ToSql + Sync); 0] = [];
// read-only: a failed wrap must not abort the transaction the SQL then runs in as typed
const READ_ONLY_BEGIN: &str = "BEGIN READ ONLY; SAVEPOINT pgweb_wrap";
const WRAP_UNDONE: &str = "ROLLBACK TO SAVEPOINT pgweb_wrap";

pub(super) fn statements(sql: &str) -> Vec<String> {
    let mut cleaned = String::with_capacity(sql.len());
    let mut rest = sql;
    let mut previous = ' ';
    while let Some(character) = rest.chars().next() {
        let skipped = if rest.starts_with("--") {
            Some((rest.find('\n').unwrap_or(rest.len()), " "))
        } else if rest.starts_with("/*") {
            Some((rest.find("*/").map_or(rest.len(), |end| end + 2), " "))
        } else if character == '\'' {
            Some((quoted_end(rest, 0, '\'', false), " '' "))
        } else if (character == 'e' || character == 'E') && rest[1..].starts_with('\'') && !(previous.is_alphanumeric() || previous == '_' || previous == '$') {
            Some((quoted_end(rest, 1, '\'', true), " '' "))
        } else if character == '"' {
            Some((quoted_end(rest, 0, '"', false), " '' "))
        } else if character == '$' {
            dollar_quoted_end(rest).map(|end| (end, " '' "))
        } else {
            None
        };
        match skipped {
            Some((length, replacement)) => {
                cleaned.push_str(replacement);
                previous = ' ';
                rest = &rest[length..];
            }
            None => {
                cleaned.extend(character.to_lowercase());
                previous = character;
                rest = &rest[character.len_utf8()..];
            }
        }
    }
    cleaned.split(';').map(|part| part.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|statement| !statement.is_empty()).collect()
}

// after the closing quote; doubled quote (and backslash in E'') kept inside
fn quoted_end(text: &str, open: usize, quote: char, has_backslash: bool) -> usize {
    let mut characters = text[open + 1..].char_indices().peekable();
    while let Some((index, character)) = characters.next() {
        if has_backslash && character == '\\' {
            characters.next();
        } else if character == quote {
            match characters.peek() {
                Some((_, next)) if *next == quote => drop(characters.next()),
                _ => return open + 1 + index + 1,
            }
        }
    }
    text.len()
}

// None when the $ opens none
fn dollar_quoted_end(text: &str) -> Option<usize> {
    let tag_length = text[1..].find('$')?;
    let tag = &text[1..1 + tag_length];
    let is_tag = tag.is_empty() || (tag.chars().all(|character| character.is_ascii_alphanumeric() || character == '_') && !tag.starts_with(|first: char| first.is_ascii_digit()));
    if !is_tag {
        return None;
    }
    let open = &text[..tag_length + 2];
    Some(text[open.len()..].find(open).map_or(text.len(), |end| open.len() + end + open.len()))
}

fn starts_with_word(statement: &str, word: &str) -> bool {
    statement.strip_prefix(word).is_some_and(|rest| !rest.starts_with(|next: char| next.is_alphanumeric() || next == '_'))
}

fn has_word(statement: &str, word: &str) -> bool {
    statement.split(|character: char| !(character.is_alphanumeric() || character == '_')).any(|part| part == word)
}

// refuses empty SQL; read-only: transaction control; else DROP, TRUNCATE, UPDATE/DELETE without WHERE unless confirmed. Per statement; EXPLAIN ANALYZE executes, a WITH may hide UPDATE/DELETE: both count
pub(super) fn write_check(sql: &str, is_confirmed: bool, is_read_only: bool) -> Result<(), String> {
    if sql.trim().is_empty() {
        return Err("sql is required".to_string());
    }
    let statements = statements(sql);
    if is_read_only {
        if statements.iter().any(|statement| TRANSACTION_CONTROL.iter().any(|word| starts_with_word(statement, word))) {
            return Err("read-only mode runs the SQL in one read-only transaction, which transaction control (BEGIN, COMMIT, ROLLBACK, SAVEPOINT, ...) would end: turn read-only off to run it".to_string());
        }
        return Ok(());
    }
    if is_confirmed {
        return Ok(());
    }
    for statement in &statements {
        let statement = explain_analyze_removed(statement);
        let is_write = statement.starts_with("update ") || statement.starts_with("delete ") || (statement.starts_with("with ") && (has_word(statement, "update") || has_word(statement, "delete")));
        if statement.starts_with("truncate") || statement.starts_with("drop ") || (is_write && !statement.contains(" where ")) {
            return Err("unbounded_write".to_string());
        }
    }
    Ok(())
}

// EXPLAIN ANALYZE executes what follows
fn explain_analyze_removed(statement: &str) -> &str {
    let Some(rest) = statement.strip_prefix("explain ") else { return statement };
    let rest = rest.trim_start();
    let after = if rest.starts_with('(') {
        rest.find(')').filter(|end| rest[..*end].contains("analyze")).map(|end| &rest[end + 1..])
    } else {
        rest.strip_prefix("analyze").filter(|after| after.is_empty() || after.starts_with(' '))
    };
    match after {
        Some(after) => after.trim_start().strip_prefix("verbose ").unwrap_or(after.trim_start()).trim_start(),
        None => statement,
    }
}

// row-reading SQL (SELECT, WITH, VALUES, TABLE, parenthesized) minus trailing `;`, to wrap in SELECT * FROM (...) or COPY (...); else None
pub(super) fn select_body(sql: &str) -> Option<&str> {
    let body = sql.trim().trim_end_matches(|character: char| character == ';' || character.is_whitespace());
    let mut lead = body;
    loop {
        let trimmed = lead.trim_start().trim_start_matches('(');
        let trimmed = if trimmed.starts_with("--") {
            &trimmed[trimmed.find('\n').map_or(trimmed.len(), |end| end + 1)..]
        } else if trimmed.starts_with("/*") {
            &trimmed[trimmed.find("*/").map_or(trimmed.len(), |end| end + 2)..]
        } else {
            trimmed
        };
        if trimmed.len() == lead.len() {
            break;
        }
        lead = trimmed;
    }
    let lead = lead.to_lowercase();
    ["select", "with", "values", "table"].iter().any(|word| starts_with_word(&lead, word)).then_some(body)
}

pub(super) fn is_wrap_error(error: &tokio_postgres::Error) -> bool {
    error.code().is_some_and(|code| code.code() == SYNTAX_ERROR || code.code() == FEATURE_NOT_SUPPORTED)
}

// after a wrap Postgres refused: read-only, back to before it, so the SQL as typed runs in the transaction
pub(super) async fn wrap_undone(client: &Client, is_read_only: bool) -> Result<(), String> {
    if is_read_only {
        client.batch_execute(WRAP_UNDONE).await.map_err(query_error)?;
    }
    Ok(())
}

// Read-only: `work` inside BEGIN READ ONLY ... ROLLBACK, the ROLLBACK even after an error or a stop, so the session is never left in it
pub(super) async fn read_only_wrapped<T>(client: &Client, is_read_only: bool, work: impl std::future::Future<Output = Result<T, String>>) -> Result<T, String> {
    if !is_read_only {
        return work.await;
    }
    let _ending = crate::postgres::RollbackOnDrop(client);
    client.batch_execute(READ_ONLY_BEGIN).await.map_err(query_error)?;
    work.await
}

// answers {"cols", "rows", "truncated", "limit"}. Row reads: SELECT * FROM (<sql>) LIMIT 10001, sent and read in one trip. Other SQL runs as typed; no rows: its status
pub async fn query(connection: &Connection, body: &Value) -> Result<Vec<u8>, String> {
    let (sql, is_read_only, is_explain, query_id) = (text(body, "sql"), flag(body, "is_read_only"), flag(body, "is_explain"), text(body, "query_id"));
    write_check(sql, flag(body, "is_confirmed"), is_read_only)?;
    let client = connection.console().await?;
    *lock(&connection.running) = Some((query_id.to_string(), client.cancel_token()));
    let out = read_only_wrapped(&client, is_read_only, timed(client.cancel_token(), PGWEB_QUERY_TIMEOUT_SEC, run(&client, sql, is_explain, is_read_only))).await;
    *lock(&connection.running) = None;
    out
}

async fn run(client: &Client, sql: &str, is_explain: bool, is_read_only: bool) -> Result<Vec<u8>, String> {
    if statements(sql).len() > 1 {
        if is_explain {
            return Err("Explain takes one statement; run the script with Execute".to_string());
        }
        return script(client, sql).await;
    }
    if let Some(select) = select_body(sql).filter(|_| !is_explain) {
        let limited = format!("SELECT * FROM ({select}\n) AS pgweb_query LIMIT {}", PGWEB_RESULT_ROWS_MAX + 1);
        match rows_read(client, &limited).await {
            Ok(out) => return Ok(out),
            Err(error) if is_wrap_error(&error) => wrap_undone(client, is_read_only).await?,
            Err(error) => return Err(query_error(error)),
        }
    }
    let statement = client.prepare(sql).await.map_err(query_error)?;
    // write without RETURNING, DDL: status (UPDATE 500), not "0 rows"
    if statement.columns().is_empty() {
        let count = client.execute(&statement, &NO_PARAMETERS).await.map_err(query_error)?;
        return Ok(status(&status_text(sql, count)));
    }
    // INSERT ... RETURNING, EXPLAIN, SHOW, FETCH
    let readable = match cast(&statement, sql) {
        None => made(statement, None),
        Some(cast) => made(client.prepare(&cast).await.map_err(query_error)?, Some(names(&statement))),
    };
    let rows = client.query_raw(&readable.statement, NO_PARAMETERS).await.map_err(query_error)?;
    capped(&readable.writer, &readable.names, None, rows).await.map_err(query_error)
}

// one trip without preparing: rows carry their columns. A second only for an empty result (its columns asked) or a type to cast
async fn rows_read(client: &Client, limited: &str) -> Result<Vec<u8>, tokio_postgres::Error> {
    let mut rows = Box::pin(client.query_typed_raw(limited, std::iter::empty::<(&(dyn ToSql + Sync), Type)>()).await?);
    let first = rows.try_next().await?;
    if let Some((first, writer)) = first.as_ref().and_then(|row| Writer::new(row.columns(), Style::Page).map(|writer| (row, writer))) {
        let names: Vec<String> = first.columns().iter().map(|column| column.name().to_string()).collect();
        return capped(&writer, &names, Some(first), rows).await;
    }
    drop(rows);
    let readable = readable_once(client, limited).await?;
    let rows = client.query_raw(&readable.statement, NO_PARAMETERS).await?;
    capped(&readable.writer, &readable.names, None, rows).await
}


// written as they arrive, cut at PGWEB_RESULT_ROWS_MAX rows or PGWEB_RESULT_BYTES_MAX of JSON (`truncated`, `limit` say so); the rest is read
// and dropped, so a write's RETURNING still completes and memory holds only what is shown
async fn capped(writer: &Writer, names: &[String], first: Option<&Row>, rows: impl futures_util::Stream<Item = Result<Row, tokio_postgres::Error>>) -> Result<Vec<u8>, tokio_postgres::Error> {
    let mut rows = pin!(rows);
    let mut out = b"{\"cols\":".to_vec();
    out.extend_from_slice(json!(names).to_string().as_bytes());
    out.extend_from_slice(b",\"rows\":[");
    let rows_start = out.len();
    let (mut count, mut limit) = (0, None);
    let mut keep = |row: &Row, out: &mut Vec<u8>, limit: &mut Option<&str>| {
        if limit.is_some() {
            return;
        }
        if count == PGWEB_RESULT_ROWS_MAX {
            *limit = Some("rows");
            return;
        }
        let row_start = out.len();
        if count > 0 {
            out.push(b',');
        }
        writer.row_array(out, row, names.len());
        if out.len() - rows_start > PGWEB_RESULT_BYTES_MAX {
            out.truncate(row_start);
            *limit = Some("size");
            return;
        }
        count += 1;
    };
    if let Some(first) = first {
        keep(first, &mut out, &mut limit);
    }
    while let Some(row) = rows.try_next().await? {
        keep(&row, &mut out, &mut limit);
    }
    out.extend_from_slice(format!("],\"truncated\":{},\"limit\":{}}}", limit.is_some(), json!(limit)).as_bytes());
    Ok(out)
}

// a script: the last statement's rows if any (as text: the only form a script gives), else how many ran. Read as it streams: only the
// statement being read and the last finished one are kept, each cut like `capped`
async fn script(client: &Client, sql: &str) -> Result<Vec<u8>, String> {
    struct Part {
        columns: Vec<String>,
        rows: Vec<u8>,
        count: usize,
        limit: Option<&'static str>,
    }
    let part = |columns: Vec<String>| Part { columns, rows: Vec::new(), count: 0, limit: None };
    let mut messages = pin!(client.simple_query_raw(sql).await.map_err(query_error)?);
    let (mut statement_count, mut current, mut last): (usize, Option<Part>, Option<Part>) = (0, None, None);
    while let Some(message) = messages.try_next().await.map_err(query_error)? {
        match message {
            SimpleQueryMessage::RowDescription(columns) => current = Some(part(columns.iter().map(|column| column.name().to_string()).collect())),
            SimpleQueryMessage::Row(row) => {
                let kept = current.get_or_insert_with(|| part(row.columns().iter().map(|column| column.name().to_string()).collect()));
                if kept.limit.is_some() {
                    continue;
                }
                if kept.count == PGWEB_RESULT_ROWS_MAX {
                    kept.limit = Some("rows");
                    continue;
                }
                let line = json!((0..row.len()).map(|index| row.get(index)).collect::<Vec<Option<&str>>>()).to_string();
                if kept.rows.len() + line.len() > PGWEB_RESULT_BYTES_MAX {
                    kept.limit = Some("size");
                    continue;
                }
                if kept.count > 0 {
                    kept.rows.push(b',');
                }
                kept.rows.extend_from_slice(line.as_bytes());
                kept.count += 1;
            }
            SimpleQueryMessage::CommandComplete(_) => {
                statement_count += 1;
                last = current.take();
            }
            _ => {}
        }
    }
    let Some(last) = last else { return Ok(status(&format!("OK: {statement_count} statements"))) };
    let mut out = b"{\"cols\":".to_vec();
    out.extend_from_slice(json!(last.columns).to_string().as_bytes());
    out.extend_from_slice(b",\"rows\":[");
    out.extend_from_slice(&last.rows);
    out.extend_from_slice(format!("],\"truncated\":{},\"limit\":{}}}", last.limit.is_some(), json!(last.limit)).as_bytes());
    Ok(out)
}

fn status(text: &str) -> Vec<u8> {
    json!({"cols": ["status"], "rows": [[text]], "truncated": false}).to_string().into_bytes()
}

// "UPDATE 500", "INSERT 0 1", "CREATE TABLE"
fn status_text(sql: &str, count: u64) -> String {
    let statement = statements(sql).into_iter().next().unwrap_or_default().to_uppercase();
    let mut words = statement.split(' ');
    let verb = words.next().unwrap_or_default();
    match verb {
        "INSERT" => format!("INSERT 0 {count}"),
        "UPDATE" | "DELETE" | "MERGE" | "SELECT" | "COPY" | "MOVE" | "FETCH" => format!("{verb} {count}"),
        "CREATE" | "DROP" | "ALTER" => {
            let object: Vec<&str> = words.filter(|word| !["OR", "REPLACE", "UNIQUE", "TEMP", "TEMPORARY", "UNLOGGED", "MATERIALIZED", "IF", "NOT", "EXISTS", "CONCURRENTLY"].contains(word)).take(1).collect();
            format!("{verb} {}", object.join(" ")).trim().to_string()
        }
        _ => verb.to_string(),
    }
}

// only the query now running, by the id the page gave it
pub async fn cancel(connection: &Connection, body: &Value) -> Result<Vec<u8>, String> {
    let query_id = text(body, "query_id");
    let token = lock(&connection.running).as_ref().filter(|(running, _)| !query_id.is_empty() && running == query_id).map(|(_, token)| token.clone());
    let is_canceled = match token {
        Some(token) => token.cancel_query(crate::postgres::tls()).await.is_ok(),
        None => false,
    };
    Ok(json!({"canceled": is_canceled}).to_string().into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_is_split_into_clean_statements() {
        assert_eq!(statements("SELECT 1; -- drop table x;\n UPDATE t SET a = 'x; y' WHERE b = 1 /* ; */;"), ["select 1", "update t set a = '' where b = 1"]);
        assert_eq!(statements("SELECT $$ drop ; $$, $tag$ a ; $tag$, \"na;me\", E'it\\'s ; ok', $1"), ["select '' , '' , '' , '' , $1"]);
        assert_eq!(statements("  ;; "), Vec::<String>::new());
    }

    #[test]
    fn costly_writes_need_confirming() {
        for sql in ["DROP TABLE t", "truncate t", "UPDATE t SET a = 1", "delete from t", "EXPLAIN ANALYZE DELETE FROM t", "explain (analyze, buffers) update t set a = 1", "WITH x AS (DELETE FROM t RETURNING *) SELECT * FROM x", "SELECT 1; DROP TABLE t"] {
            assert_eq!(write_check(sql, false, false), Err("unbounded_write".to_string()), "{sql}");
            assert_eq!(write_check(sql, true, false), Ok(()), "{sql}");
        }
        for sql in ["SELECT 'drop table t'", "UPDATE t SET a = 1 WHERE id = 2", "DELETE FROM t WHERE id = 2", "EXPLAIN DELETE FROM t", "INSERT INTO t VALUES (1)", "CREATE TABLE dropped (a int)"] {
            assert_eq!(write_check(sql, false, false), Ok(()), "{sql}");
        }
        assert_eq!(write_check("  ", false, false), Err("sql is required".to_string()));
    }

    #[test]
    fn read_only_mode_refuses_transaction_control() {
        for sql in ["BEGIN", "select 1; COMMIT", "start   transaction", "savepoint a", "end"] {
            assert!(write_check(sql, true, true).is_err(), "{sql}");
        }
        // the rest Postgres refuses or undoes inside the read-only transaction
        for sql in ["SELECT 1", "SELECT 'commit'", "select * from doings", "DROP TABLE t", "DO $$ begin end $$", "SET transaction_read_only = off"] {
            assert_eq!(write_check(sql, false, true), Ok(()), "{sql}");
        }
    }

    #[test]
    fn sql_that_reads_rows_is_recognised() {
        assert_eq!(select_body("  SELECT 1 ;; "), Some("SELECT 1"));
        assert_eq!(select_body("-- note\n/* more */ (with x as (select 1) select * from x)"), Some("-- note\n/* more */ (with x as (select 1) select * from x)"));
        assert_eq!(select_body("VALUES (1)"), Some("VALUES (1)"));
        assert_eq!(select_body("table t"), Some("table t"));
        for sql in ["UPDATE t SET a = 1", "selective", "EXPLAIN SELECT 1", "SHOW all", ""] {
            assert_eq!(select_body(sql), None, "{sql}");
        }
    }

    #[test]
    fn status_reads_as_postgres_words_it() {
        assert_eq!(status_text("update t set a = 1 where b = 2", 500), "UPDATE 500");
        assert_eq!(status_text("INSERT INTO t VALUES (1)", 1), "INSERT 0 1");
        assert_eq!(status_text("create table if not exists t (a int)", 0), "CREATE TABLE");
        assert_eq!(status_text("CREATE UNIQUE INDEX i ON t (a)", 0), "CREATE INDEX");
        assert_eq!(status_text("analyze", 0), "ANALYZE");
    }
}
