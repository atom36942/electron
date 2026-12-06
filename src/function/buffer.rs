// Rows a create was asked to write later (`mode=buffer`): the caller is answered at once and the
// rows are written together. For rows that arrive in great number and are each worth little
// (events, readings): many small writes become a few large ones. The price is the caller's to
// take, and is why a table is written later only where a route's `access` says so (`buffer_rows`): the
// answer holds no row and no id, and a row the table refuses when it is written (a check, a
// unique rule, a parent, a value Postgres cannot read) is said in the server's output, not to its
// caller. What can be known as the row arrives is refused then (`object::create`: a column that
// holds no null left empty).
//
// The rows are kept as safe as rows in memory can be:
// - a worker writes them when a table's `buffer_rows` wait, and every
//   OBJECT_BUFFER_FLUSH_SEC whatever their number, so none waits longer than that;
// - rows that could not be written (Postgres out of reach) go back in front and are tried again;
// - one write runs at a time, so when the server is asked to stop, the write in progress ends
//   first and then every row left is written, tried OBJECT_BUFFER_STOP_TRIES times;
// - when OBJECT_BUFFER_ROWS_MAX wait, a create is refused, never dropped;
// - a row the table itself refuses is left out alone, and takes no other with it.
// Only a server that is killed, or loses its machine, loses the rows that wait: at most those of
// the last OBJECT_BUFFER_FLUSH_SEC.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use axum::http::StatusCode;
use deadpool_postgres::Pool;
use tokio::sync::Notify;

use crate::constant::{tuned, OBJECT_BUFFER_ROWS_MAX, OBJECT_BUFFER_STATEMENT_ROWS, OBJECT_BUFFER_STOP_PAUSE_MS, OBJECT_BUFFER_STOP_TRIES};
use crate::router::response::Failure;
use crate::App;

// The rows that are written by one statement: of one table, naming the same columns.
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
    // held by the one write in progress: the worker's, or the last one as the server stops
    writing: tokio::sync::Mutex<()>,
}

impl Buffer {
    pub fn new() -> Buffer {
        Buffer { waiting: Mutex::new(Waiting::default()), full: Notify::new(), writing: tokio::sync::Mutex::new(()) }
    }

    // Rows of a table, each a JSON object of `columns`. Refused whole when the rows that wait
    // would pass OBJECT_BUFFER_ROWS_MAX: the database has been out of reach, and a row is never
    // dropped without its caller being told. `rows_wanted`: the table's `buffer_rows`.
    pub fn add(&self, table: &str, columns: Vec<String>, rows: Vec<String>, rows_wanted: usize) -> Result<(), Failure> {
        let mut waiting = self.waiting.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if waiting.count + rows.len() > OBJECT_BUFFER_ROWS_MAX {
            return Err(Failure::new(StatusCode::SERVICE_UNAVAILABLE, format!("{OBJECT_BUFFER_ROWS_MAX} rows wait to be written, the most that may: try again shortly")));
        }
        waiting.count += rows.len();
        let group = waiting.rows.entry(Group { table: table.to_string(), columns }).or_default();
        let before = group.len();
        group.extend(rows);
        // said once, as the number is reached: while a write keeps failing the timer alone tries again
        if before < rows_wanted && group.len() >= rows_wanted {
            self.full.notify_one();
        }
        Ok(())
    }

    // How many rows wait to be written.
    pub fn waiting(&self) -> usize {
        self.waiting.lock().unwrap_or_else(std::sync::PoisonError::into_inner).count
    }

    fn take(&self) -> HashMap<Group, Vec<String>> {
        let mut waiting = self.waiting.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        waiting.count = 0;
        std::mem::take(&mut waiting.rows)
    }

    // Rows that could not be written wait for the next try, in front of the newer ones.
    fn put_back(&self, group: Group, mut rows: Vec<String>) {
        let mut waiting = self.waiting.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        waiting.count += rows.len();
        let newer = waiting.rows.entry(group).or_default();
        rows.append(newer);
        *newer = rows;
    }
}

// Writes every row that waits, OBJECT_BUFFER_STATEMENT_ROWS a statement at most; one write at a
// time. When Postgres cannot be reached, the rows not written yet go back and wait for the next
// try. When it refuses a statement for what a row holds, the rows of that statement are written
// one by one, so a row the table refuses takes no other with it: it alone is left out, and said.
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
                            // out of reach in the middle: the rows before this one are written or left out, the rest wait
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
                // and so do the tables not reached yet
                for (group, rows) in groups {
                    buffer.put_back(group, rows);
                }
                return;
            }
            written += part.len();
        }
    }
}

// The last write, as the server stops: after the one in progress, every row left, tried
// OBJECT_BUFFER_STOP_TRIES times. What still waits then is lost with the process, and said.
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

// One statement for the rows. The error says whether a new try would be refused the same way
// (true: what a row holds is refused by the table).
async fn write(pool: &Pool, sql: &str, rows: &[String]) -> Result<(), (bool, String)> {
    let client = pool.get().await.map_err(|error| (false, error.to_string()))?;
    let statement = crate::postgres::kept(&client, sql, &[]).await.map_err(|error| (error.as_db_error().is_some(), error.to_string()))?;
    let body = format!("[{}]", rows.join(","));
    client.execute(&statement, &[&body]).await.map(|_| ()).map_err(|error| (error.as_db_error().is_some(), error.as_db_error().map_or(error.to_string(), |database| database.message().to_string())))
}

// The worker: writes the rows every OBJECT_BUFFER_FLUSH_SEC, or sooner when a table's `buffer_rows` wait.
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
        // not written: back in front of what came meanwhile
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
