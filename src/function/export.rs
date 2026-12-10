// Read as a CSV file via Postgres `COPY`, streamed: only the chunk in flight in memory, so a million rows cost what a hundred do; Electron reads no row.

use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use deadpool_postgres::Pool;
use futures_util::{stream, StreamExt, TryStreamExt};
use tokio::sync::mpsc;
use tokio_postgres::types::{ToSql, Type};

use crate::constant::{EXPORT_ADMIN_KEPT, EXPORT_CALLER_MAX, EXPORT_CHUNK_BYTES, EXPORT_CONCURRENT_MAX, EXPORT_QUEUE_CHUNKS, EXPORT_RATE_MIN_KB_SEC, EXPORT_STALLED_SEC, EXPORT_TIMEOUT_SEC, EXPORT_VALUE_SETTING, KB_BYTES};
use crate::router::middleware::Counted;
use crate::router::response::Failure;

// Turns of work that holds a pool connection a while (exports, imports): capped so the server keeps connections, over the cap
// refused (retry). `admin_kept` of the turns only an /admin caller takes, so callers of the other tiers (a /public one counted by
// address) never hold every turn; `caller_max` per caller (rate-limit identity: user, or address without token).
pub(crate) struct Turns {
    all: tokio::sync::Semaphore,
    not_admin: tokio::sync::Semaphore,
    caller_max: usize,
    callers: std::sync::Mutex<std::collections::HashMap<Counted, usize>>,
}

// why no turn was given
pub(crate) enum Taken {
    // the caller holds `caller_max`
    Caller,
    // every turn its tier may take is held
    All,
}

// released on drop: the turns, and the caller's count unless given back before (`caller_done`)
pub(crate) struct Turn {
    running: Option<Running>,
    _not_admin: Option<tokio::sync::SemaphorePermit<'static>>,
    _all: tokio::sync::SemaphorePermit<'static>,
}

// one of the caller's count
struct Running {
    turns: &'static Turns,
    caller: Counted,
}

impl Turn {
    // the caller may start another while this one ends its work
    pub(crate) fn caller_done(&mut self) {
        self.running = None;
    }
}

impl Turns {
    pub(crate) fn new(all: usize, admin_kept: usize, caller_max: usize) -> Turns {
        Turns { all: tokio::sync::Semaphore::new(all), not_admin: tokio::sync::Semaphore::new(all - admin_kept), caller_max, callers: std::sync::Mutex::default() }
    }

    pub(crate) fn take(&'static self, caller: Counted, is_admin: bool) -> Result<Turn, Taken> {
        let mut callers = self.callers.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if callers.get(&caller).is_some_and(|running| *running >= self.caller_max) {
            return Err(Taken::Caller);
        }
        let not_admin = if is_admin { None } else { Some(self.not_admin.try_acquire().map_err(|_| Taken::All)?) };
        let all = self.all.try_acquire().map_err(|_| Taken::All)?;
        *callers.entry(caller).or_insert(0) += 1;
        Ok(Turn { running: Some(Running { turns: self, caller }), _not_admin: not_admin, _all: all })
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let mut callers = self.turns.callers.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(running) = callers.get_mut(&self.caller) {
            *running -= 1;
            if *running == 0 {
                callers.remove(&self.caller);
            }
        }
    }
}

static EXPORTING: std::sync::LazyLock<Turns> = std::sync::LazyLock::new(|| Turns::new(EXPORT_CONCURRENT_MAX, EXPORT_ADMIN_KEPT, EXPORT_CALLER_MAX));

// `copy_sql`: `COPY ... TO STDOUT`; `values`: its values by number, each set for the transaction as `EXPORT_VALUE_SETTING<n>`
// (`read::export_sql`), since `COPY` takes no parameter. `name`: without `.csv`. `is_callers_sql`: caller-written SQL (`query.rs`), so Postgres
// refusals are answered in its words. `caller`: `middleware::counted`; `is_admin`: an /admin route's (`Turn`).
pub async fn csv(pool: &Pool, copy_sql: String, values: Vec<String>, name: &str, is_callers_sql: bool, caller: Counted, is_admin: bool) -> Result<Response, Failure> {
    let turn = EXPORTING.take(caller, is_admin).map_err(|taken| match taken {
        Taken::Caller => Failure::new(StatusCode::TOO_MANY_REQUESTS, format!("{EXPORT_CALLER_MAX} export of yours is running, the most at once: try again when it ends")),
        Taken::All => Failure::new(StatusCode::SERVICE_UNAVAILABLE, format!("{EXPORT_CONCURRENT_MAX} exports are running, the most at once: try again shortly")),
    })?;
    let client = pool.get().await.map_err(|error| Failure::unreachable("export", error))?;
    // a task owning the connection streams rows; small queue so a slow download doesn't buffer the result in memory.
    // `complete`: set once the last chunk is queued; a file ended without it ends in an error, never cut short as if whole
    let (sender, mut receiver) = mpsc::channel::<Result<Bytes, Failure>>(EXPORT_QUEUE_CHUNKS);
    let complete = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let completed = complete.clone();
    tokio::spawn(async move {
        // held until the connection is free
        let mut turn = turn;
        let cancel = client.cancel_token();
        let ending = crate::postgres::RollbackOnDrop(&client);
        let work = async {
            // READ ONLY: Postgres refuses any write the statement makes. timeout 0: export's own limit applies below.
            // The values sent as parameters, set before the copy reads them. Sent together, in order, the copy kept per shape: one trip
            // (two on a connection's first copy of that shape). ROLLBACK queued after, whatever happens.
            let settings: Vec<String> = (1..=values.len()).map(|number| format!("set_config('{EXPORT_VALUE_SETTING}{number}', ${number}, true)")).collect();
            let typed: Vec<(&(dyn ToSql + Sync), Type)> = values.iter().map(|value| (value as &(dyn ToSql + Sync), Type::TEXT)).collect();
            let set = async { if settings.is_empty() { Ok(Vec::new()) } else { crate::postgres::rows(&client, &format!("SELECT {}", settings.join(", ")), &typed).await } };
            let copy = async { client.copy_out(&crate::postgres::kept(&client, &copy_sql, &[]).await?).await };
            let (started, set, rows) = tokio::join!(client.batch_execute("BEGIN READ ONLY; SET LOCAL statement_timeout = 0"), set, copy);
            started?;
            set?;
            let mut rows = std::pin::pin!(rows?);
            let mut chunk = Vec::with_capacity(EXPORT_CHUNK_BYTES + 4096);
            // caller gone, stalled EXPORT_STALLED_SEC (queue full), or reading slower than EXPORT_RATE_MIN_KB_SEC on average from
            // the first chunk once EXPORT_STALLED_SEC have passed (one that reads a chunk just before each stall): stop, return
            // connection and turn
            let mut first: Option<std::time::Instant> = None;
            let mut sent = 0usize;
            let mut passed = async |chunk: Vec<u8>| {
                sent += chunk.len();
                let since = *first.get_or_insert_with(std::time::Instant::now);
                let is_sent = matches!(tokio::time::timeout(Duration::from_secs(EXPORT_STALLED_SEC), sender.send(Ok(chunk.into()))).await, Ok(Ok(())));
                let elapsed = since.elapsed().as_secs();
                is_sent && (elapsed < EXPORT_STALLED_SEC || sent / KB_BYTES / usize::try_from(elapsed).unwrap_or(usize::MAX) >= EXPORT_RATE_MIN_KB_SEC)
            };
            while let Some(row) = rows.try_next().await? {
                chunk.extend_from_slice(&row);
                if chunk.len() >= EXPORT_CHUNK_BYTES && !passed(std::mem::replace(&mut chunk, Vec::with_capacity(EXPORT_CHUNK_BYTES + 4096))).await {
                    return Ok(false);
                }
            }
            Ok::<bool, tokio_postgres::Error>(passed(chunk).await)
        };
        // the reason is queued only if there is room: a caller not reading never holds the task (the file ends in an error anyway)
        let is_cancelled = match tokio::time::timeout(Duration::from_secs(EXPORT_TIMEOUT_SEC), work).await {
            Ok(Ok(true)) => {
                completed.store(true, std::sync::atomic::Ordering::Release);
                false
            }
            // abandoned midway: cancel, or Postgres writes the whole result for no one
            Ok(Ok(false)) => {
                let _ = cancel.cancel_query(crate::postgres::tls()).await;
                true
            }
            Ok(Err(error)) => {
                let _ = sender.try_send(Err(refused(&error, is_callers_sql)));
                false
            }
            // over time: cancel on the server too
            Err(_) => {
                let _ = cancel.cancel_query(crate::postgres::tls()).await;
                let _ = sender.try_send(Err(Failure::new(StatusCode::GATEWAY_TIMEOUT, format!("the export was stopped after {EXPORT_TIMEOUT_SEC} seconds"))));
                true
            }
        };
        // file complete: caller needn't wait for the transaction end, may request another at once
        drop(sender);
        turn.caller_done();
        // ends the transaction, and anything the statement SET
        drop(ending);
        // a cancel lands whenever Postgres reads it, maybe on the connection's next statement: never reused
        if is_cancelled {
            drop(deadpool_postgres::Object::take(client));
        }
    });
    // Postgres refuses before the first row: answered as a refusal, not a file
    let first = match receiver.recv().await {
        Some(Err(failure)) => return Err(failure),
        first => first,
    };
    let cut = || Err(Failure::new(StatusCode::SERVICE_UNAVAILABLE, "the export was cut off before its end: read it faster, or ask fewer rows".to_string()));
    let ended = stream::once(async move { if complete.load(std::sync::atomic::Ordering::Acquire) { None } else { Some(cut()) } }).filter_map(std::future::ready);
    let chunks = stream::iter(first).chain(stream::unfold(receiver, |mut receiver| async move { receiver.recv().await.map(|chunk| (chunk, receiver)) })).chain(ended).map(|chunk| chunk.map_err(|failure| std::io::Error::other(failure.1)));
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

#[cfg(test)]
mod tests {
    use super::*;

    // Callers outside /admin share all turns but `admin_kept`: when they hold theirs, an /admin caller still runs. One caller
    // holds at most `caller_max`, given back with its turn or before it (`caller_done`).
    #[test]
    fn an_admin_runs_while_other_tiers_hold_their_turns_and_a_caller_holds_one() {
        static TURNS: std::sync::LazyLock<Turns> = std::sync::LazyLock::new(|| Turns::new(EXPORT_CONCURRENT_MAX, EXPORT_ADMIN_KEPT, EXPORT_CALLER_MAX));
        let caller = |id: i64| Counted::User(id);
        let others: Vec<Turn> = (0..EXPORT_CONCURRENT_MAX - EXPORT_ADMIN_KEPT).map(|id| TURNS.take(caller(i64::try_from(id).unwrap()), false).ok().expect("a turn is free")).collect();
        assert!(matches!(TURNS.take(caller(100), false), Err(Taken::All)));
        assert!(matches!(TURNS.take(caller(0), true), Err(Taken::Caller)));
        let mut admins: Vec<Turn> = (0..EXPORT_ADMIN_KEPT).map(|id| TURNS.take(caller(200 + i64::try_from(id).unwrap()), true).ok().expect("the admin's turn is kept")).collect();
        assert!(matches!(TURNS.take(caller(300), true), Err(Taken::All)));
        drop(others);
        assert!(TURNS.take(caller(100), false).is_ok());
        admins[0].caller_done();
        let again = TURNS.take(caller(200), true);
        assert!(again.is_ok());
        drop((admins, again));
    }
}
