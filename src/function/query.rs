// SQL an admin writes, run so that it can only read: `POST /admin/query-read` answers its rows,
// `POST /admin/query-export` sends them as a CSV file. `access.json` does not apply here: the
// statement reaches every table and column the database user does, so both routes ship switched
// off and are for the root role alone.
//
// What keeps it a read:
// - it is one statement that answers rows: Postgres itself is asked (the statement is prepared,
//   never run, before anything else), so nothing is decided by looking at the text;
// - it runs inside a read-only transaction, where Postgres refuses every write, whatever the
//   statement calls;
// - the transaction is always rolled back, so nothing the statement set stays on the connection;
// - it is stopped past its time, and answers no more rows than a read or an export does.

use axum::http::StatusCode;
use axum::response::Response;
use deadpool_postgres::Object;

use crate::constant::{EXPORT_ROW_MAX, QUERY_FILE_NAME, QUERY_TIMEOUT_SEC, READ_LIMIT_MAX};
use crate::router::response::Failure;
use crate::AppState;

fn refuse(message: impl Into<String>) -> Failure {
    Failure::new(StatusCode::BAD_REQUEST, message.into())
}

// What Postgres says of the caller's statement is the answer: it is theirs to correct.
fn failed(error: tokio_postgres::Error) -> Failure {
    match error.as_db_error() {
        Some(database) if database.code() == &tokio_postgres::error::SqlState::QUERY_CANCELED => Failure::new(StatusCode::GATEWAY_TIMEOUT, format!("the query was stopped after {QUERY_TIMEOUT_SEC} seconds")),
        Some(database) => refuse(database.message()),
        None => {
            eprintln!("electron: query: {error}");
            Failure::new(StatusCode::INTERNAL_SERVER_ERROR, "something went wrong")
        }
    }
}

async fn client(app: &AppState) -> Result<Object, Failure> {
    app.pool.get().await.map_err(|error| {
        eprintln!("electron: query: {error}");
        Failure::new(StatusCode::SERVICE_UNAVAILABLE, "postgres cannot be reached")
    })
}

// The statement as it is put inside another: without the `;` that may end it. Postgres prepares
// it alone first, which it does only for one whole statement; so its brackets, quotes and
// comments all close, and it cannot end the statement it is put inside and start another.
async fn checked<'a>(client: &Object, sql: &'a str) -> Result<&'a str, Failure> {
    let sql = sql.trim().trim_end_matches(|letter: char| letter == ';' || letter.is_whitespace());
    if sql.is_empty() {
        return Err(refuse("'query' is empty"));
    }
    let statement = client.prepare(sql).await.map_err(failed)?;
    if statement.columns().is_empty() {
        return Err(refuse("'query' must be a statement that answers rows (SELECT)"));
    }
    if !statement.params().is_empty() {
        return Err(refuse("'query' takes no $1: write the value in the statement"));
    }
    // it is read as a table (`rows_of`): what Postgres takes alone but not there is no SELECT
    client.prepare(&rows_of(sql, 1)).await.map_err(|error| match error.code() {
        Some(code) if code == &tokio_postgres::error::SqlState::SYNTAX_ERROR => refuse("'query' must be a SELECT"),
        _ => failed(error),
    })?;
    Ok(sql)
}

// The caller's statement as a table to read from. The line break keeps a `--` comment at its
// end from taking what follows.
fn rows_of(sql: &str, limit: usize) -> String {
    format!("SELECT * FROM ({sql}\n) electron_query LIMIT {limit}")
}

// `POST /admin/query-read`: the rows as JSON, at most READ_LIMIT_MAX of them.
pub async fn read(app: &AppState, sql: &str) -> Result<Vec<u8>, Failure> {
    let mut client = client(app).await?;
    let sql = checked(&client, sql).await?;
    let statement = format!("SELECT coalesce(json_agg(row_to_json(q)), '[]')::text FROM ({}) q", rows_of(sql, READ_LIMIT_MAX));
    // dropped without a commit, the transaction is rolled back
    let transaction = client.build_transaction().read_only(true).start().await.map_err(failed)?;
    transaction.batch_execute(&format!("SET LOCAL statement_timeout = {}", QUERY_TIMEOUT_SEC * 1000)).await.map_err(failed)?;
    let rows: String = transaction.query_one(&statement, &[]).await.map_err(failed)?.get(0);
    transaction.rollback().await.map_err(failed)?;
    let mut answer = Vec::with_capacity(rows.len() + 16);
    answer.extend_from_slice(b"{\"rows\":");
    answer.extend_from_slice(rows.as_bytes());
    answer.push(b'}');
    Ok(answer)
}

// `POST /admin/query-export`: the rows as a CSV file, sent as an export sends a table's.
pub async fn export(app: &AppState, sql: &str) -> Result<Response, Failure> {
    let copy_sql = {
        let client = client(app).await?;
        format!("COPY ({}) TO STDOUT WITH (FORMAT csv, HEADER true)", rows_of(checked(&client, sql).await?, EXPORT_ROW_MAX))
    };
    crate::function::export::csv(&app.pool, copy_sql, QUERY_FILE_NAME, true).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_comment_at_the_end_of_the_statement_takes_nothing_after_it() {
        assert_eq!(rows_of("SELECT 1 -- one", 5), "SELECT * FROM (SELECT 1 -- one\n) electron_query LIMIT 5");
    }
}
