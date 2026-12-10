// Deferred creates (`mode=buffer`): caller answered at once, rows written in batches. For many low-value rows (events, readings).
// Opt-in per table via `access` `buffer_rows`, because the answer has no row/id and table refusals at write time
// (check, unique, parent, bad value) reach no caller: printed, and a `log_api` line for the sender's call (where its route
// logs) in the words and code the call would have had. Knowable-on-arrival errors refused at once (`object::create`: not-null column left empty).
// Safety:
// - worker writes when `buffer_rows` wait, and every object_buffer_flush_sec regardless;
// - rows unwritten (Postgres unreachable, or refusing for its own state: read-only, shutting down, a timeout, a lock) go back
//   in front, retried; only a refusal of the row's content (`postgres::is_content_refusal`) drops it;
// - one write at a time; on stop, the running write ends, then all left are written, OBJECT_BUFFER_STOP_TRIES tries;
// - at OBJECT_BUFFER_ROWS_MAX or OBJECT_BUFFER_BYTES_MAX waiting (being written counts as waiting), creates are refused, never dropped;
// - a row the table refuses is dropped alone, not its batch: a refused batch is halved until each refused row stands alone.
// Only kill or machine loss loses rows: at most the last object_buffer_flush_sec.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use axum::http::{Method, StatusCode};
use deadpool_postgres::Pool;
use tokio::sync::Notify;

use crate::constant::{tuned, MB_BYTES, OBJECT_BUFFER_BYTES_MAX, OBJECT_BUFFER_REFUSAL_RESPONSE_TIME_MS, OBJECT_BUFFER_ROWS_MAX, OBJECT_BUFFER_STATEMENT_ROWS, OBJECT_BUFFER_STOP_PAUSE_MS, OBJECT_BUFFER_STOP_TRIES};
use crate::function::log::{self, RequestId};
use crate::router::response::{refused, Failure};
use crate::App;

// who sent a row: the call its refusal at write time is logged for
#[derive(Clone, Copy)]
pub struct Sender {
    pub created_by_id: Option<i64>,
    // the create route's
    pub api_id: i16,
    pub request_id: Option<RequestId>,
    // the create route writes `log_api` rows (not `is_unlogged`)
    pub is_logged: bool,
}

// the JSON object the statement reads, and its sender
#[derive(Clone)]
struct Row {
    json: String,
    sender: Sender,
}

// why rows were not written
enum Unwritten {
    // the table refused their content: retrying would fail the same
    Refused(Failure),
    Unreachable(String),
}

// one statement's rows: same table, same columns
#[derive(Clone, PartialEq, Eq, Hash)]
struct Group {
    table: String,
    columns: Vec<String>,
}

#[derive(Default)]
struct Waiting {
    rows: HashMap<Group, Vec<Row>>,
    // of the rows waiting and those being written: lowered once written or dropped
    count: usize,
    // the same rows' JSON
    bytes: usize,
}

pub struct Buffer {
    waiting: Mutex<Waiting>,
    full: Notify,
    // held by the single write in progress (worker's, or the last at stop)
    writing: tokio::sync::Mutex<()>,
}

impl Buffer {
    pub fn new() -> Buffer {
        Buffer { waiting: Mutex::new(Waiting::default()), full: Notify::new(), writing: tokio::sync::Mutex::new(()) }
    }

    // Refused whole past OBJECT_BUFFER_ROWS_MAX or OBJECT_BUFFER_BYTES_MAX (database long unreachable): never drop a row
    // silently. `rows_wanted`: `buffer_rows`.
    pub fn add(&self, table: &str, mut columns: Vec<String>, rows: Vec<String>, sender: Sender, rows_wanted: usize) -> Result<(), Failure> {
        // the same columns in any order: one statement
        columns.sort();
        let bytes: usize = rows.iter().map(String::len).sum();
        let mut waiting = self.waiting.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if waiting.count + rows.len() > OBJECT_BUFFER_ROWS_MAX {
            return Err(Failure::new(StatusCode::SERVICE_UNAVAILABLE, format!("{OBJECT_BUFFER_ROWS_MAX} rows wait to be written, the most that may: try again shortly")));
        }
        if waiting.bytes + bytes > OBJECT_BUFFER_BYTES_MAX {
            return Err(Failure::new(StatusCode::SERVICE_UNAVAILABLE, format!("{} MB of rows wait to be written, the most that may: try again shortly", OBJECT_BUFFER_BYTES_MAX / MB_BYTES)));
        }
        waiting.count += rows.len();
        waiting.bytes += bytes;
        let group = waiting.rows.entry(Group { table: table.to_string(), columns }).or_default();
        let before = group.len();
        group.extend(rows.into_iter().map(|json| Row { json, sender }));
        // log once on reaching it; while writes fail, the timer alone retries
        if before < rows_wanted && group.len() >= rows_wanted {
            self.full.notify_one();
        }
        Ok(())
    }

    pub fn waiting(&self) -> usize {
        self.waiting.lock().unwrap_or_else(std::sync::PoisonError::into_inner).count
    }

    // still counted until `done`
    fn take(&self) -> HashMap<Group, Vec<Row>> {
        std::mem::take(&mut self.waiting.lock().unwrap_or_else(std::sync::PoisonError::into_inner).rows)
    }

    // written, or dropped as refused
    fn done(&self, rows: &[Row]) {
        let mut waiting = self.waiting.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        waiting.count -= rows.len();
        waiting.bytes -= rows.iter().map(|row| row.json.len()).sum::<usize>();
    }

    // unwritten rows go before newer ones (counted since taken)
    fn put_back(&self, group: Group, mut rows: Vec<Row>) {
        let mut waiting = self.waiting.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let newer = waiting.rows.entry(group).or_default();
        rows.append(newer);
        *newer = rows;
    }
}

// At most OBJECT_BUFFER_STATEMENT_ROWS per statement, one write at a time. Unreachable: rest go back.
// Statement refused for row content: halved, each half written or halved again, so a refused row stands alone and only it is
// dropped, printed and logged (`refusal`): one bad row of a full statement costs about 2 x log2(OBJECT_BUFFER_STATEMENT_ROWS) statements.
pub async fn flush(pool: &Pool, buffer: &Buffer, log: &log::Buffer) {
    let _writing = buffer.writing.lock().await;
    let mut groups = buffer.take().into_iter();
    while let Some((group, rows)) = groups.next() {
        let columns = group.columns.iter().map(|column| format!("\"{column}\"")).collect::<Vec<_>>().join(", ");
        let from = group.columns.iter().map(|column| format!("r.\"{column}\"")).collect::<Vec<_>>().join(", ");
        let sql = format!("INSERT INTO \"{}\" ({columns}) SELECT {from} FROM jsonb_populate_recordset(NULL::\"{}\", $1::text::jsonb) r", group.table, group.table);
        // parts in the order sent: the stack holds only rows after the one being written, so every row before it is done
        let mut parts: Vec<(usize, usize)> = (0..rows.len()).step_by(OBJECT_BUFFER_STATEMENT_ROWS).map(|start| (start, rows.len().min(start + OBJECT_BUFFER_STATEMENT_ROWS))).rev().collect();
        while let Some((start, end)) = parts.pop() {
            let part = &rows[start..end];
            match write(pool, &sql, part).await {
                Ok(()) => buffer.done(part),
                Err(Unwritten::Refused(failure)) if part.len() == 1 => {
                    refusal(log, &group.table, part[0].sender, &failure);
                    buffer.done(part);
                }
                Err(Unwritten::Refused(_)) => {
                    let middle = start + part.len() / 2;
                    parts.extend([(middle, end), (start, middle)]);
                }
                Err(Unwritten::Unreachable(error)) => {
                    eprintln!("electron: buffer: {} rows of '{}' wait for the next try: {error}", rows.len() - start, group.table);
                    buffer.put_back(group, rows[start..].to_vec());
                    // and the tables not reached yet
                    for (group, rows) in groups {
                        buffer.put_back(group, rows);
                    }
                    return;
                }
            }
        }
    }
}

// a row the table refused: printed, and logged for its sender as the call would have been answered
fn refusal(log: &log::Buffer, table: &str, sender: Sender, failure: &Failure) {
    eprintln!("electron: buffer: a row of '{table}' cannot be written and is left out: {}", failure.1);
    if !sender.is_logged {
        return;
    }
    log.add(log::Line {
        created_at: std::time::SystemTime::now(),
        created_by_id: sender.created_by_id,
        api_id: sender.api_id,
        method: log::method_code(Method::POST.as_str()),
        status_code: i16::try_from(failure.0.as_u16()).unwrap_or(i16::MAX),
        response_time_ms: OBJECT_BUFFER_REFUSAL_RESPONSE_TIME_MS,
        ip_address: None,
        error: Some(&format!("buffer: a row of '{table}' was left out: {}", failure.1)),
        request_id: sender.request_id,
    });
}

// At stop: after the running write, all left, OBJECT_BUFFER_STOP_TRIES tries; what remains is lost, logged.
pub async fn flush_last(pool: &Pool, buffer: &Buffer, log: &log::Buffer) {
    for attempt in 0..OBJECT_BUFFER_STOP_TRIES {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(OBJECT_BUFFER_STOP_PAUSE_MS)).await;
        }
        flush(pool, buffer, log).await;
        if buffer.waiting() == 0 {
            return;
        }
    }
    eprintln!("electron: buffer: {} rows could not be written before the server stopped, and are lost", buffer.waiting());
}

// A refusal of the rows' content in the words and code the route answers (`response::refused`); every other error leaves
// them to wait.
async fn write(pool: &Pool, sql: &str, rows: &[Row]) -> Result<(), Unwritten> {
    let unwritten = |error: tokio_postgres::Error| if crate::postgres::is_content_refusal(&error) { Unwritten::Refused(refused("buffer", &error)) } else { Unwritten::Unreachable(crate::postgres::described(&error)) };
    let client = pool.get().await.map_err(|error| Unwritten::Unreachable(error.to_string()))?;
    let statement = crate::postgres::kept(&client, sql, &[]).await.map_err(unwritten)?;
    let body = format!("[{}]", rows.iter().map(|row| row.json.as_str()).collect::<Vec<_>>().join(","));
    client.execute(&statement, &[&body]).await.map(|_| ()).map_err(unwritten)
}

// every object_buffer_flush_sec, or sooner when `buffer_rows` wait
pub fn flush_start(app: App) {
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(Duration::from_secs(tuned().object_buffer_flush_sec));
        loop {
            tokio::select! {
                _ = timer.tick() => {}
                _ = app.buffer.full.notified() => {}
            }
            flush(&app.pool, &app.buffer, &app.log).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(count: usize) -> Vec<String> {
        (0..count).map(|position| format!(r#"{{"title":"{position}"}}"#)).collect()
    }

    const SENDER: Sender = Sender { created_by_id: Some(7), api_id: 27, request_id: None, is_logged: true };

    #[test]
    fn rows_wait_by_table_and_columns_and_go_back_in_front() {
        let buffer = Buffer::new();
        let title = || vec!["title".to_string()];
        assert!(buffer.add("event", title(), rows(2), SENDER, 10).is_ok());
        assert!(buffer.add("event", vec!["title".to_string(), "code".to_string()], rows(1), SENDER, 10).is_ok());
        assert!(buffer.add("other", title(), rows(3), SENDER, 10).is_ok());
        assert_eq!(buffer.waiting(), 6);
        // the same columns in another order: the same statement
        assert!(buffer.add("event", vec!["title".to_string(), "code".to_string()].into_iter().rev().collect(), rows(1), SENDER, 10).is_ok());
        let taken = buffer.take();
        // taken rows count until written or dropped
        assert_eq!((taken.len(), buffer.waiting()), (3, 7));
        // unwritten: back in front of newer rows
        let group = Group { table: "event".to_string(), columns: title() };
        assert!(buffer.add("event", title(), vec!["new".to_string()], SENDER, 10).is_ok());
        buffer.put_back(group.clone(), taken[&group].clone());
        assert_eq!(buffer.take()[&group].iter().map(|row| row.json.as_str()).collect::<Vec<_>>(), [r#"{"title":"0"}"#, r#"{"title":"1"}"#, "new"]);
    }

    #[test]
    fn past_the_most_that_may_wait_rows_are_refused_not_dropped() {
        let buffer = Buffer::new();
        assert!(buffer.add("event", vec!["title".to_string()], rows(OBJECT_BUFFER_ROWS_MAX), SENDER, 10).is_ok());
        let Err(refused) = buffer.add("event", vec!["title".to_string()], rows(1), SENDER, 10) else { panic!("one more is refused") };
        assert_eq!((refused.0, buffer.waiting()), (StatusCode::SERVICE_UNAVAILABLE, OBJECT_BUFFER_ROWS_MAX));
        // by bytes too: a few wide rows fill it before the count does
        let buffer = Buffer::new();
        let wide = || vec!["x".repeat(OBJECT_BUFFER_BYTES_MAX / 2)];
        assert!(buffer.add("event", vec!["title".to_string()], wide(), SENDER, 10).is_ok());
        assert!(buffer.add("event", vec!["title".to_string()], wide(), SENDER, 10).is_ok());
        let Err(refused) = buffer.add("event", vec!["title".to_string()], rows(1), SENDER, 10) else { panic!("one more byte is refused") };
        assert_eq!((refused.0, buffer.waiting()), (StatusCode::SERVICE_UNAVAILABLE, 2));
        // rows being written still count (before, taking them freed room for as many again); written, they free it
        let group = Group { table: "event".to_string(), columns: vec!["title".to_string()] };
        let taken = buffer.take();
        assert!(buffer.add("event", vec!["title".to_string()], rows(1), SENDER, 10).is_err());
        buffer.put_back(group.clone(), taken[&group].clone());
        assert!(buffer.add("event", vec!["title".to_string()], rows(1), SENDER, 10).is_err());
        buffer.done(&buffer.take()[&group]);
        assert!(buffer.add("event", vec!["title".to_string()], rows(1), SENDER, 10).is_ok());
        assert_eq!(buffer.waiting(), 1);
    }

    // a refused row's line: its sender's call, the code and words the call would have had, no time or address of its own
    #[test]
    fn a_refused_row_is_logged_for_its_sender() {
        let log = log::Buffer::new();
        let failure = Failure::new(StatusCode::CONFLICT, "already exists: event_code_key");
        refusal(&log, "event", Sender { request_id: Some(RequestId { start: 1, number: 2 }), ..SENDER }, &failure);
        refusal(&log, "event", Sender { is_logged: false, ..SENDER }, &failure);
        assert_eq!(log.waiting().0, 1);
    }
}
