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

use crate::constant::{EXPORT_CHUNK_BYTES, EXPORT_QUEUE_CHUNKS, EXPORT_TIMEOUT_SEC};
use crate::response::Failure;

// `copy_sql`: the statement `read::export_sql` made. `name`: the file's name, without `.csv`.
pub async fn csv(pool: &Pool, copy_sql: String, name: &str) -> Result<Response, Failure> {
    let client = pool.get().await.map_err(|error| {
        eprintln!("electron: export: {error}");
        Failure::new(StatusCode::SERVICE_UNAVAILABLE, "postgres cannot be reached")
    })?;
    // The rows are passed on by a task that owns the connection; a small queue keeps a slow
    // download from collecting the result in memory.
    let (sender, mut receiver) = mpsc::channel::<Result<Bytes, Failure>>(EXPORT_QUEUE_CHUNKS);
    tokio::spawn(async move {
        let cancel = client.cancel_token();
        let work = async {
            let mut rows = std::pin::pin!(client.copy_out(copy_sql.as_str()).await?);
            let mut chunk = Vec::with_capacity(EXPORT_CHUNK_BYTES + 4096);
            while let Some(row) = rows.try_next().await? {
                chunk.extend_from_slice(&row);
                // the caller went away: Postgres is told to stop below, by the stream being dropped
                if chunk.len() >= EXPORT_CHUNK_BYTES && sender.send(Ok(std::mem::replace(&mut chunk, Vec::with_capacity(EXPORT_CHUNK_BYTES + 4096)).into())).await.is_err() {
                    return Ok(());
                }
            }
            let _ = sender.send(Ok(chunk.into())).await;
            Ok::<(), tokio_postgres::Error>(())
        };
        match tokio::time::timeout(Duration::from_secs(EXPORT_TIMEOUT_SEC), work).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => drop(sender.send(Err(refused(&error))).await),
            // over the time: the statement is stopped on the server too
            Err(_) => {
                let _ = cancel.cancel_query(crate::postgres::tls()).await;
                let _ = sender.send(Err(Failure::new(StatusCode::GATEWAY_TIMEOUT, format!("the export was stopped after {EXPORT_TIMEOUT_SEC} seconds")))).await;
            }
        }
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

fn refused(error: &tokio_postgres::Error) -> Failure {
    match error.as_db_error() {
        // a value Postgres cannot turn into the column's type: its own words say which and why
        Some(database) if database.code().code().starts_with("22") => Failure::new(StatusCode::BAD_REQUEST, database.message().to_string()),
        _ => {
            eprintln!("electron: export: {error}");
            Failure::new(StatusCode::INTERNAL_SERVER_ERROR, "something went wrong")
        }
    }
}
