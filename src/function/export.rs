// Read as a CSV file via Postgres `COPY`, streamed: only the chunk in flight in memory, so a million rows cost what a hundred do; Electron reads no row.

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

// Each export holds a connection while its caller reads: capped so the server keeps connections; over the cap refused, retry.
static EXPORTING: std::sync::LazyLock<std::sync::Arc<tokio::sync::Semaphore>> = std::sync::LazyLock::new(|| std::sync::Arc::new(tokio::sync::Semaphore::new(EXPORT_CONCURRENT_MAX)));

// Per-caller count (rate-limit identity: user, or address without token), so one caller can't take every turn.
static CALLERS: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<Counted, usize>>> = std::sync::LazyLock::new(std::sync::Mutex::default);

// released on drop, with the connection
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

// `copy_sql`: `COPY ... TO STDOUT`. `name`: without `.csv`. `is_callers_sql`: caller-written SQL (`query.rs`), so Postgres
// refusals are answered in its words. `caller`: `middleware::counted`.
pub async fn csv(pool: &Pool, copy_sql: String, name: &str, is_callers_sql: bool, caller: Counted) -> Result<Response, Failure> {
    let Some(running) = Running::take(caller) else {
        return Err(Failure::new(StatusCode::TOO_MANY_REQUESTS, format!("{EXPORT_CALLER_MAX} export of yours is running, the most at once: try again when it ends")));
    };
    let Ok(turn) = EXPORTING.clone().try_acquire_owned() else {
        return Err(Failure::new(StatusCode::SERVICE_UNAVAILABLE, format!("{EXPORT_CONCURRENT_MAX} exports are running, the most at once: try again shortly")));
    };
    let client = pool.get().await.map_err(|error| Failure::unreachable("export", error))?;
    // a task owning the connection streams rows; small queue so a slow download doesn't buffer the result in memory
    let (sender, mut receiver) = mpsc::channel::<Result<Bytes, Failure>>(EXPORT_QUEUE_CHUNKS);
    tokio::spawn(async move {
        // held until the connection is free
        let _turn = turn;
        let cancel = client.cancel_token();
        let work = async {
            // READ ONLY: Postgres refuses any write the statement makes. timeout 0: export's own limit applies below.
            // Sent together, in order: one trip.
            let (started, rows) = tokio::join!(client.batch_execute("BEGIN READ ONLY; SET LOCAL statement_timeout = 0"), client.copy_out(copy_sql.as_str()));
            started?;
            let mut rows = std::pin::pin!(rows?);
            let mut chunk = Vec::with_capacity(EXPORT_CHUNK_BYTES + 4096);
            // caller gone, or stalled EXPORT_STALLED_SEC (queue full): stop, return connection and turn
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
            // abandoned midway: cancel, or Postgres writes the whole result for no one
            Ok(Ok(false)) => drop(cancel.cancel_query(crate::postgres::tls()).await),
            Ok(Err(error)) => drop(sender.send(Err(refused(&error, is_callers_sql))).await),
            // over time: cancel on the server too
            Err(_) => {
                let _ = cancel.cancel_query(crate::postgres::tls()).await;
                let _ = sender.send(Err(Failure::new(StatusCode::GATEWAY_TIMEOUT, format!("the export was stopped after {EXPORT_TIMEOUT_SEC} seconds")))).await;
            }
        }
        // file complete: caller needn't wait for the transaction end, may request another at once
        drop(sender);
        drop(running);
        // always ends the transaction, and anything the statement SET
        let _ = client.batch_execute("ROLLBACK").await;
    });
    // Postgres refuses before the first row: answered as a refusal, not a file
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
        // unconvertible value: Postgres's own words say which and why
        _ => crate::router::response::refused("export", error),
    }
}
