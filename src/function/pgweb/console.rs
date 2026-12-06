// PgWeb's SQL console: run any SQL and show its rows, and stop a running query (a download of
// every row is `download.rs`). SQL is run as typed, by design; the guards here only stop the
// mistakes that are costly (a DROP, or an UPDATE with no WHERE) until the page confirms them.

use serde_json::{json, Value};
use tokio_postgres::{Row, SimpleQueryMessage};

use deadpool_postgres::GenericClient;

use crate::function::encode::{Style, Writer};
use super::{flag, lock, pool_error, query_error, readable_once, text, timed, Connection};
use crate::constant::{PGWEB_QUERY_TIMEOUT_SEC, PGWEB_RESULT_BYTES_MAX, PGWEB_RESULT_ROWS_MAX};

// SQL that reads rows but cannot be wrapped (SELECT INTO, a WITH that writes, a script) is run as typed.
const SYNTAX_ERROR: &str = "42601";
const FEATURE_NOT_SUPPORTED: &str = "0A000";
const TRANSACTION_CONTROL: [&str; 13] = ["begin", "start transaction", "commit", "end", "rollback", "abort", "savepoint", "release", "prepare transaction", "set transaction", "set session characteristics", "do", "call"];

// The statements of a script, lower case on one line each, with comments removed and string
// literals and quoted names blanked, so a ; or a keyword inside a string never splits or hides one.
fn statements(sql: &str) -> Vec<String> {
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

// Where a quoted piece ends: after its closing quote, with a doubled quote (and, in an E'' string, a backslash) kept inside.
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

// Where a dollar-quoted piece ($$...$$ or $tag$...$tag$) ends, or None when the $ opens none.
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

// Refuses empty SQL; in read-only mode any transaction control, which could end or lift the
// read-only transaction; otherwise DROP, TRUNCATE, or UPDATE/DELETE without WHERE unless confirmed.
// Each statement of a script is checked; EXPLAIN ANALYZE runs its statement, and a WITH can hide
// an UPDATE or DELETE, so both count.
pub(super) fn write_check(sql: &str, is_confirmed: bool, is_read_only: bool) -> Result<(), String> {
    if sql.trim().is_empty() {
        return Err("sql is required".to_string());
    }
    let statements = statements(sql);
    if is_read_only {
        if sql.to_lowercase().contains("transaction_read_only") || statements.iter().any(|statement| TRANSACTION_CONTROL.iter().any(|word| starts_with_word(statement, word))) {
            return Err("read-only mode refuses transaction control (BEGIN, COMMIT, ROLLBACK, SET TRANSACTION, DO, CALL, ...): turn read-only off to run it".to_string());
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

// EXPLAIN ANALYZE executes what follows it: the statement without that prefix.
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

// The SQL without trailing semicolons when it reads rows (SELECT, WITH, VALUES, TABLE, or one in
// parentheses), so it can run inside SELECT * FROM (...) or COPY (...); None for anything else.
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

// Runs the console's SQL and answers {"cols", "rows", "truncated", "limit"}.
// SQL that reads rows runs as SELECT * FROM (<sql>) LIMIT 10001: no cursor, so Postgres may use
// parallel workers, and no transaction. Read-only mode runs on the read-only pool. Other SQL
// (writes, DDL, scripts, EXPLAIN, SHOW) runs as typed; one without rows answers its status.
pub async fn query(connection: &Connection, body: &Value) -> Result<Vec<u8>, String> {
    let (sql, is_read_only, is_explain, query_id) = (text(body, "sql"), flag(body, "is_read_only"), flag(body, "is_explain"), text(body, "query_id"));
    write_check(sql, flag(body, "is_confirmed"), is_read_only)?;
    let client = if is_read_only { &connection.pool_read } else { &connection.pool }.get().await.map_err(pool_error)?;
    if !query_id.is_empty() {
        lock(&connection.running).insert(query_id.to_string(), client.cancel_token());
    }
    let out = timed(client.cancel_token(), PGWEB_QUERY_TIMEOUT_SEC, async {
        if let Some(select) = select_body(sql).filter(|_| !is_explain) {
            let limited = format!("SELECT * FROM ({select}\n) AS pgweb_query LIMIT {}", PGWEB_RESULT_ROWS_MAX + 1);
            // One trip to the database: the rows come back with their column types. Only a result
            // with no row (its columns are then asked for) or with a type to cast goes back a second time.
            let read = async {
                let rows = client.query_typed(&limited, &[]).await?;
                let names: Option<Vec<String>> = rows.first().map(|row| row.columns().iter().map(|column| column.name().to_string()).collect());
                match rows.first().and_then(|row| Writer::new(row.columns(), Style::Page)).zip(names) {
                    Some((writer, names)) => Ok::<_, tokio_postgres::Error>(result(&writer, &names, &rows)),
                    None => {
                        let cast = readable_once(&client, &limited).await?;
                        let rows = if rows.is_empty() { rows } else { client.query(&cast.statement, &[]).await? };
                        Ok(result(&cast.writer, &cast.names, &rows))
                    }
                }
            };
            match read.await {
                Ok(out) => return Ok(out),
                Err(error) if is_wrap_error(&error) => {}
                Err(error) => return Err(query_error(error)),
            }
        }
        // Preparing runs nothing, so a script of several statements is found without running any.
        let statement = match client.prepare(sql).await {
            Ok(statement) => statement,
            Err(error) if query_error_text(&error).contains("multiple commands") => {
                if is_explain {
                    return Err("Explain takes one statement; run the script with Execute".to_string());
                }
                return Ok(script_result(&client.simple_query(sql).await.map_err(query_error)?));
            }
            Err(error) => return Err(query_error(error)),
        };
        // a write without RETURNING, DDL: its status (UPDATE 500), not "0 rows"
        if statement.columns().is_empty() {
            let count = client.execute(&statement, &[]).await.map_err(query_error)?;
            return Ok(status(&status_text(sql, count)));
        }
        // INSERT ... RETURNING, EXPLAIN, SHOW
        let typed = readable_once(&client, sql).await.map_err(query_error)?;
        let rows = client.query(&typed.statement, &[]).await.map_err(query_error)?;
        Ok(result(&typed.writer, &typed.names, &rows))
    })
    .await;
    if !query_id.is_empty() {
        lock(&connection.running).remove(query_id);
    }
    out
}

pub(super) fn query_error_text(error: &tokio_postgres::Error) -> String {
    error.as_db_error().map_or_else(|| error.to_string(), |database_error| database_error.message().to_string()).to_lowercase()
}

// The rows a browser can hold: up to PGWEB_RESULT_ROWS_MAX rows and PGWEB_RESULT_BYTES_MAX of
// JSON, whichever comes first; `truncated` and `limit` say when the result was cut.
fn result(writer: &Writer, names: &[String], rows: &[Row]) -> Vec<u8> {
    let mut out = b"{\"cols\":".to_vec();
    out.extend_from_slice(json!(names).to_string().as_bytes());
    out.extend_from_slice(b",\"rows\":[");
    let rows_start = out.len();
    let mut limit = if rows.len() > PGWEB_RESULT_ROWS_MAX { Some("rows") } else { None };
    for (index, row) in rows.iter().take(PGWEB_RESULT_ROWS_MAX).enumerate() {
        let row_start = out.len();
        if index > 0 {
            out.push(b',');
        }
        writer.row_array(&mut out, row, names.len());
        if out.len() - rows_start > PGWEB_RESULT_BYTES_MAX {
            out.truncate(row_start);
            limit = Some("size");
            break;
        }
    }
    out.extend_from_slice(format!("],\"truncated\":{},\"limit\":{}}}", limit.is_some(), json!(limit)).as_bytes());
    out
}

// What a script of several statements answers: the rows of its last statement when that one
// returned rows (as text, the only form a script's rows come in), else how many statements ran.
fn script_result(messages: &[SimpleQueryMessage]) -> Vec<u8> {
    let mut statement_count = 0;
    let mut current: Option<(Vec<String>, Vec<Value>)> = None;
    let mut last: Option<(Vec<String>, Vec<Value>)> = None;
    for message in messages {
        match message {
            SimpleQueryMessage::RowDescription(columns) => current = Some((columns.iter().map(|column| column.name().to_string()).collect(), Vec::new())),
            SimpleQueryMessage::Row(row) => {
                let (_, rows) = current.get_or_insert_with(|| (row.columns().iter().map(|column| column.name().to_string()).collect(), Vec::new()));
                if rows.len() <= PGWEB_RESULT_ROWS_MAX {
                    rows.push(json!((0..row.len()).map(|index| row.get(index)).collect::<Vec<Option<&str>>>()));
                }
            }
            SimpleQueryMessage::CommandComplete(_) => {
                statement_count += 1;
                last = current.take();
            }
            _ => {}
        }
    }
    match last {
        Some((columns, mut rows)) => {
            let is_truncated = rows.len() > PGWEB_RESULT_ROWS_MAX;
            rows.truncate(PGWEB_RESULT_ROWS_MAX);
            json!({"cols": columns, "rows": rows, "truncated": is_truncated, "limit": if is_truncated { Some("rows") } else { None }}).to_string().into_bytes()
        }
        None => status(&format!("OK: {statement_count} statements")),
    }
}

fn status(text: &str) -> Vec<u8> {
    json!({"cols": ["status"], "rows": [[text]], "truncated": false}).to_string().into_bytes()
}

// The status of a statement without rows, as Postgres words it: "UPDATE 500", "INSERT 0 1", "CREATE TABLE".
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

// Stops a running query, by the id the page gave it.
pub async fn cancel(connection: &Connection, body: &Value) -> Result<Vec<u8>, String> {
    let token = lock(&connection.running).get(text(body, "query_id")).cloned();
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
        for sql in ["BEGIN", "select 1; COMMIT", "start   transaction", "DO $$ begin end $$", "CALL p()", "SET transaction_read_only = off"] {
            assert!(write_check(sql, true, true).is_err(), "{sql}");
        }
        for sql in ["SELECT 1", "SELECT 'commit'", "select * from doings", "DROP TABLE t"] {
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
