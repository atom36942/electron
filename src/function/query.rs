// Admin SQL run read-only: `POST /admin/query-read` (rows), `POST /admin/query-export` (CSV). No `access` applies: it reaches all the database user does, so both ship off, root role only.
// Read kept by: Postgres prepares it first (never run) as one row-answering statement, no text sniffing; read-only transaction (Postgres refuses any write, whatever it calls); always rolled back (nothing stays on the connection); timeout and the read/export row limit.

use axum::http::StatusCode;
use axum::response::Response;
use deadpool_postgres::Object;

use crate::constant::{tuned, QUERY_FILE_NAME, QUERY_TIMEOUT_SEC};
use crate::router::response::Failure;
use crate::AppState;

// Postgres's words are the answer: the caller's to fix
fn failed(error: tokio_postgres::Error) -> Failure {
    match error.as_db_error() {
        Some(database) if database.code() == &tokio_postgres::error::SqlState::QUERY_CANCELED => Failure::new(StatusCode::GATEWAY_TIMEOUT, format!("the query was stopped after {QUERY_TIMEOUT_SEC} seconds")),
        Some(database) => Failure::bad_request(database.message()),
        None => {
            eprintln!("electron: query: {error}");
            Failure::internal()
        }
    }
}

async fn client(app: &AppState) -> Result<Object, Failure> {
    app.pool.get().await.map_err(|error| Failure::unreachable("query", error))
}

// without a trailing `;`. Prepared alone first, which only a whole statement passes: brackets, quotes, comments close, so it can't end the wrapper and start another
async fn checked<'a>(client: &Object, sql: &'a str) -> Result<&'a str, Failure> {
    let sql = sql.trim().trim_end_matches(|letter: char| letter == ';' || letter.is_whitespace());
    if sql.is_empty() {
        return Err(Failure::bad_request("'query' is empty"));
    }
    let statement = client.prepare(sql).await.map_err(failed)?;
    if statement.columns().is_empty() {
        return Err(Failure::bad_request("'query' must be a statement that answers rows (SELECT)"));
    }
    if !statement.params().is_empty() {
        return Err(Failure::bad_request("'query' takes no $1: write the value in the statement"));
    }
    // read as a table (`rows_of`): accepted alone but not there = not a SELECT
    client.prepare(&rows_of(sql, 1)).await.map_err(|error| match error.code() {
        Some(code) if code == &tokio_postgres::error::SqlState::SYNTAX_ERROR => Failure::bad_request("'query' must be a SELECT"),
        _ => failed(error),
    })?;
    Ok(sql)
}

// the line break stops a trailing `--` comment from swallowing what follows
fn rows_of(sql: &str, limit: usize) -> String {
    format!("SELECT * FROM ({sql}\n) electron_query LIMIT {limit}")
}

// at most read_limit_max rows
// `allowed`: a project's check, asked once the statement is checked (its refusals first)
pub async fn read(app: &AppState, sql: &str, allowed: &crate::function::statement::Allowed) -> Result<Vec<u8>, Failure> {
    let mut client = client(app).await?;
    let sql = checked(&client, sql).await?;
    allowed.ask().await?;
    let statement = format!("SELECT coalesce(json_agg(row_to_json(q)), '[]')::text FROM ({}) q", rows_of(sql, tuned().read_limit_max));
    // dropped without commit: rolled back
    let transaction = client.build_transaction().read_only(true).start().await.map_err(failed)?;
    transaction.batch_execute(&format!("SET LOCAL statement_timeout = '{QUERY_TIMEOUT_SEC}s'")).await.map_err(failed)?;
    let rows: String = transaction.query_one(&statement, &[]).await.map_err(failed)?.get(0);
    transaction.rollback().await.map_err(failed)?;
    let mut answer = Vec::with_capacity(rows.len() + 16);
    answer.extend_from_slice(b"{\"rows\":");
    answer.extend_from_slice(rows.as_bytes());
    answer.push(b'}');
    Ok(answer)
}

// sent as a table export is
pub async fn export(app: &AppState, sql: &str, caller: crate::router::middleware::Counted, allowed: &crate::function::statement::Allowed) -> Result<Response, Failure> {
    let copy_sql = {
        let client = client(app).await?;
        format!("COPY ({}) TO STDOUT WITH (FORMAT csv, HEADER true)", rows_of(checked(&client, sql).await?, tuned().export_row_max))
    };
    allowed.ask().await?;
    crate::function::export::csv(&app.pool, copy_sql, Vec::new(), QUERY_FILE_NAME, true, caller, true).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_comment_at_the_end_of_the_statement_takes_nothing_after_it() {
        assert_eq!(rows_of("SELECT 1 -- one", 5), "SELECT * FROM (SELECT 1 -- one\n) electron_query LIMIT 5");
    }
}
