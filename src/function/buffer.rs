// Deferred creates (`mode=buffer`): caller answered at once, rows written in batches. For many low-value rows (events, readings).
// Opt-in per table via `access` `buffer_rows`, because the answer has no row/id and table refusals at write time
// (check, unique, parent, bad value) go to server output, not the caller. Knowable-on-arrival errors refused at once
// (`object::create`: not-null column left empty).
// Safety:
// - worker writes when `buffer_rows` wait, and every object_buffer_flush_sec regardless;
// - rows unwritten (Postgres unreachable) go back in front, retried;
// - one write at a time; on stop, the running write ends, then all left are written, OBJECT_BUFFER_STOP_TRIES tries;
// - at OBJECT_BUFFER_ROWS_MAX waiting, creates are refused, never dropped;
// - a row the table refuses is dropped alone, not its batch.
// Only kill or machine loss loses rows: at most the last object_buffer_flush_sec.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use axum::http::StatusCode;
use deadpool_postgres::Pool;
use tokio::sync::Notify;

use crate::constant::{tuned, OBJECT_BUFFER_ROWS_MAX, OBJECT_BUFFER_STATEMENT_ROWS, OBJECT_BUFFER_STOP_PAUSE_MS, OBJECT_BUFFER_STOP_TRIES};
use crate::router::response::Failure;
use crate::App;

// one statement's rows: same table, same columns
#[derive(Clone, PartialEq, Eq, Hash)]
struct Group {
    table: String,
    columns: Vec<String>,
}

#[derive(Default)]
struct Waiting {
    // each row as the JSON object the statement reads
    rows: HashMap<Group, Vec<String>>,
    count: usize,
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

    // Refused whole past OBJECT_BUFFER_ROWS_MAX (database long unreachable): never drop a row silently. `rows_wanted`: `buffer_rows`.
    pub fn add(&self, table: &str, columns: Vec<String>, rows: Vec<String>, rows_wanted: usize) -> Result<(), Failure> {
        let mut waiting = self.waiting.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if waiting.count + rows.len() > OBJECT_BUFFER_ROWS_MAX {
            return Err(Failure::new(StatusCode::SERVICE_UNAVAILABLE, format!("{OBJECT_BUFFER_ROWS_MAX} rows wait to be written, the most that may: try again shortly")));
        }
        waiting.count += rows.len();
        let group = waiting.rows.entry(Group { table: table.to_string(), columns }).or_default();
        let before = group.len();
        group.extend(rows);
        // log once on reaching it; while writes fail, the timer alone retries
        if before < rows_wanted && group.len() >= rows_wanted {
            self.full.notify_one();
        }
        Ok(())
    }

    pub fn waiting(&self) -> usize {
        self.waiting.lock().unwrap_or_else(std::sync::PoisonError::into_inner).count
    }

    fn take(&self) -> HashMap<Group, Vec<String>> {
        let mut waiting = self.waiting.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        waiting.count = 0;
        std::mem::take(&mut waiting.rows)
    }

    // unwritten rows go before newer ones
    fn put_back(&self, group: Group, mut rows: Vec<String>) {
        let mut waiting = self.waiting.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        waiting.count += rows.len();
        let newer = waiting.rows.entry(group).or_default();
        rows.append(newer);
        *newer = rows;
    }
}

// At most OBJECT_BUFFER_STATEMENT_ROWS per statement, one write at a time. Unreachable: rest go back.
// Statement refused for row content: retry row by row, so only the bad row is dropped, logged.
pub async fn flush(pool: &Pool, buffer: &Buffer) {
    let _writing = buffer.writing.lock().await;
    let mut groups = buffer.take().into_iter();
    while let Some((group, rows)) = groups.next() {
        let columns = group.columns.iter().map(|column| format!("\"{column}\"")).collect::<Vec<_>>().join(", ");
        let from = group.columns.iter().map(|column| format!("r.\"{column}\"")).collect::<Vec<_>>().join(", ");
        let sql = format!("INSERT INTO \"{}\" ({columns}) SELECT {from} FROM jsonb_populate_recordset(NULL::\"{}\", $1::text::jsonb) r", group.table, group.table);
        let mut written = 0;
        while written < rows.len() {
            let part = &rows[written..rows.len().min(written + OBJECT_BUFFER_STATEMENT_ROWS)];
            let mut unreachable = match write(pool, &sql, part).await {
                Ok(()) => None,
                Err((false, error)) => Some(error),
                Err((true, _)) => {
                    let mut unreachable = None;
                    for (position, row) in part.iter().enumerate() {
                        match write(pool, &sql, std::slice::from_ref(row)).await {
                            Ok(()) => {}
                            Err((true, error)) => eprintln!("electron: buffer: a row of '{}' cannot be written and is left out: {error}", group.table),
                            // unreachable midway: earlier rows written or dropped, rest wait
                            Err((false, error)) => {
                                written += position;
                                unreachable = Some(error);
                                break;
                            }
                        }
                    }
                    unreachable
                }
            };
            if let Some(error) = unreachable.take() {
                eprintln!("electron: buffer: {} rows of '{}' wait for the next try: {error}", rows.len() - written, group.table);
                buffer.put_back(group, rows[written..].to_vec());
                // and the tables not reached yet
                for (group, rows) in groups {
                    buffer.put_back(group, rows);
                }
                return;
            }
            written += part.len();
        }
    }
}

// At stop: after the running write, all left, OBJECT_BUFFER_STOP_TRIES tries; what remains is lost, logged.
pub async fn flush_last(pool: &Pool, buffer: &Buffer) {
    for attempt in 0..OBJECT_BUFFER_STOP_TRIES {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(OBJECT_BUFFER_STOP_PAUSE_MS)).await;
        }
        flush(pool, buffer).await;
        if buffer.waiting() == 0 {
            return;
        }
    }
    eprintln!("electron: buffer: {} rows could not be written before the server stopped, and are lost", buffer.waiting());
}

// Error bool: true = row content refused (retrying would fail the same).
async fn write(pool: &Pool, sql: &str, rows: &[String]) -> Result<(), (bool, String)> {
    let client = pool.get().await.map_err(|error| (false, error.to_string()))?;
    let statement = crate::postgres::kept(&client, sql, &[]).await.map_err(|error| (error.as_db_error().is_some(), error.to_string()))?;
    let body = format!("[{}]", rows.join(","));
    client.execute(&statement, &[&body]).await.map(|_| ()).map_err(|error| (error.as_db_error().is_some(), error.as_db_error().map_or(error.to_string(), |database| database.message().to_string())))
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
            flush(&app.pool, &app.buffer).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(count: usize) -> Vec<String> {
        (0..count).map(|position| format!(r#"{{"title":"{position}"}}"#)).collect()
    }

    #[test]
    fn rows_wait_by_table_and_columns_and_go_back_in_front() {
        let buffer = Buffer::new();
        let title = || vec!["title".to_string()];
        assert!(buffer.add("event", title(), rows(2), 10).is_ok());
        assert!(buffer.add("event", vec!["title".to_string(), "code".to_string()], rows(1), 10).is_ok());
        assert!(buffer.add("other", title(), rows(3), 10).is_ok());
        assert_eq!(buffer.waiting(), 6);
        let taken = buffer.take();
        assert_eq!((taken.len(), buffer.waiting()), (3, 0));
        // unwritten: back in front of newer rows
        let group = Group { table: "event".to_string(), columns: title() };
        assert!(buffer.add("event", title(), vec!["new".to_string()], 10).is_ok());
        buffer.put_back(group.clone(), taken[&group].clone());
        assert_eq!(buffer.take()[&group], [r#"{"title":"0"}"#, r#"{"title":"1"}"#, "new"]);
    }

    #[test]
    fn past_the_most_that_may_wait_rows_are_refused_not_dropped() {
        let buffer = Buffer::new();
        assert!(buffer.add("event", vec!["title".to_string()], rows(OBJECT_BUFFER_ROWS_MAX), 10).is_ok());
        let Err(refused) = buffer.add("event", vec!["title".to_string()], rows(1), 10) else { panic!("one more is refused") };
        assert_eq!((refused.0, buffer.waiting()), (StatusCode::SERVICE_UNAVAILABLE, OBJECT_BUFFER_ROWS_MAX));
    }
}
