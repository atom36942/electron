// A read sent as a file: every row the read finds, as CSV, written by Postgres itself (`COPY`)
// and passed on as it arrives. Nothing is held in memory but the chunk on its way, so a million
// rows cost what a hundred do; no row is read by Electron.

use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use deadpool_postgres::Pool;
use futures_util::{stream, StreamExt, TryStreamExt};
use tokio::sync::mpsc;

use crate::constant::{EXPORT_CALLER_MAX, EXPORT_CHUNK_BYTES, EXPORT_CONCURRENT_MAX, EXPORT_QUEUE_CHUNKS, EXPORT_STALLED_SEC, EXPORT_TIMEOUT_SEC};
use crate::router::middleware::Counted;
use crate::router::response::Failure;

// An export holds a connection for as long as its caller reads, so only so many run at once:
// the rest of the server always has connections left. One more is refused, to be asked again.
static EXPORTING: std::sync::LazyLock<std::sync::Arc<tokio::sync::Semaphore>> = std::sync::LazyLock::new(|| std::sync::Arc::new(tokio::sync::Semaphore::new(EXPORT_CONCURRENT_MAX)));

// How many exports each caller runs (counted as the rate limit counts: the user, or the address
// without a token), so one caller cannot hold every turn and leave the others none.
static CALLERS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<Counted, usize>>> = std::sync::LazyLock::new(std::sync::Mutex::default);

// One caller's export while it runs; given back when dropped, with the connection.
struct Running(Counted);

impl Running {
    fn take(caller: Counted) -> Option<Running> {
        let mut callers = CALLERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let running = callers.entry(caller).or_insert(0);
        if *running >= EXPORT_CALLER_MAX {
            return None;
        }
        *running += 1;
        Some(Running(caller))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let mut callers = CALLERS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(running) = callers.get_mut(&self.0) {
            *running -= 1;
            if *running == 0 {
                callers.remove(&self.0);
            }
        }
    }
}

// `copy_sql`: the `COPY ... TO STDOUT` statement. `name`: the file's name, without `.csv`.
// `is_callers_sql`: the statement holds SQL the caller wrote (`query.rs`), so whatever Postgres
// refuses in it is answered in its own words. `caller`: who asks (`middleware::counted`).
pub async fn csv(pool: &Pool, copy_sql: String, name: &str, is_callers_sql: bool, caller: Counted) -> Result<Response, Failure> {
    let Some(running) = Running::take(caller) else {
        return Err(Failure::new(StatusCode::TOO_MANY_REQUESTS, format!("{EXPORT_CALLER_MAX} export of yours is running, the most at once: try again when it ends")));
    };
    let Ok(turn) = EXPORTING.clone().try_acquire_owned() else {
        return Err(Failure::new(StatusCode::SERVICE_UNAVAILABLE, format!("{EXPORT_CONCURRENT_MAX} exports are running, the most at once: try again shortly")));
    };
    let client = pool.get().await.map_err(|error| Failure::unreachable("export", error))?;
    // The rows are passed on by a task that owns the connection; a small queue keeps a slow
    // download from collecting the result in memory.
    let (sender, mut receiver) = mpsc::channel::<Result<Bytes, Failure>>(EXPORT_QUEUE_CHUNKS);
    tokio::spawn(async move {
        // held until the connection is free again
        let _turn = turn;
        let cancel = client.cancel_token();
        let work = async {
            // an export only reads, whatever its statement calls: Postgres refuses a write in it
            // (it runs as long as an export may: stopped below, not by the connection's own limit)
            // (both are sent together, in this order: one trip to the database, not two)
            let (started, rows) = tokio::join!(client.batch_execute("BEGIN READ ONLY; SET LOCAL statement_timeout = 0"), client.copy_out(copy_sql.as_str()));
            started?;
            let mut rows = std::pin::pin!(rows?);
            let mut chunk = Vec::with_capacity(EXPORT_CHUNK_BYTES + 4096);
            // the caller went away, or stopped reading for EXPORT_STALLED_SEC (the queue stays
            // full): the rest is not wanted, and the connection and the turn go back
            let passed = |chunk: Vec<u8>| async { matches!(tokio::time::timeout(Duration::from_secs(EXPORT_STALLED_SEC), sender.send(Ok(chunk.into()))).await, Ok(Ok(()))) };
            while let Some(row) = rows.try_next().await? {
                chunk.extend_from_slice(&row);
                if chunk.len() >= EXPORT_CHUNK_BYTES && !passed(std::mem::replace(&mut chunk, Vec::with_capacity(EXPORT_CHUNK_BYTES + 4096))).await {
                    return Ok(false);
                }
            }
            Ok::<bool, tokio_postgres::Error>(passed(chunk).await)
        };
        match tokio::time::timeout(Duration::from_secs(EXPORT_TIMEOUT_SEC), work).await {
            Ok(Ok(true)) => {}
            // left half way: Postgres is told to stop, or it would write the whole result for no one
            Ok(Ok(false)) => drop(cancel.cancel_query(crate::postgres::tls()).await),
            Ok(Err(error)) => drop(sender.send(Err(refused(&error, is_callers_sql))).await),
            // over the time: the statement is stopped on the server too
            Err(_) => {
                let _ = cancel.cancel_query(crate::postgres::tls()).await;
                let _ = sender.send(Err(Failure::new(StatusCode::GATEWAY_TIMEOUT, format!("the export was stopped after {EXPORT_TIMEOUT_SEC} seconds")))).await;
            }
        }
        // the file is whole: its caller does not wait for the transaction to end, and may ask for
        // another at once
        drop(sender);
        drop(running);
        // the transaction ends here whatever happened, and with it anything the statement set
        let _ = client.batch_execute("ROLLBACK").await;
    });
    // what Postgres refuses, it refuses before the first row: answered as a refusal, not as a file
    let first = match receiver.recv().await {
        Some(Err(failure)) => return Err(failure),
        first => first,
    };
    let chunks = stream::iter(first).chain(stream::unfold(receiver, |mut receiver| async move { receiver.recv().await.map(|chunk| (chunk, receiver)) })).map(|chunk| chunk.map_err(|failure| std::io::Error::other(failure.1)));
    let headers = [(header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()), (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}.csv\"")), (header::CACHE_CONTROL, "no-store".to_string())];
    Ok((headers, Body::from_stream(chunks)).into_response())
}

fn refused(error: &tokio_postgres::Error, is_callers_sql: bool) -> Failure {
    match error.as_db_error() {
        Some(database) if is_callers_sql => Failure::new(StatusCode::BAD_REQUEST, database.message().to_string()),
        // (a value Postgres cannot turn into the column's type: its own words say which and why)
        _ => crate::router::response::refused("export", error),
    }
}
