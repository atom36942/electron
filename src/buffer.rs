// Rows a create was asked to write later (`mode=buffer`): the caller is answered at once and the
// rows are written together, when a table's `buffer_rows` wait or every OBJECT_BUFFER_FLUSH_SEC.
// For rows that arrive in great number and are each worth little (events, readings): many small
// writes become a few large ones. The price is the caller's to take, and is why a table is
// buffered only where `access.json` says so: the answer holds no row and no id; a row the table
// refuses is said in the server's output, not to its caller; and rows that wait are lost if the
// server stops without being asked to.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use axum::http::StatusCode;
use deadpool_postgres::Pool;
use tokio::sync::Notify;

use crate::constant::{OBJECT_BUFFER_FLUSH_SEC, OBJECT_BUFFER_ROWS_MAX, OBJECT_BUFFER_STATEMENT_ROWS};
use crate::response::Failure;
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
}

impl Buffer {
    pub fn new() -> Buffer {
        Buffer { waiting: Mutex::new(Waiting::default()), full: Notify::new() }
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

// Writes every row that waits, OBJECT_BUFFER_STATEMENT_ROWS a statement at most. When Postgres
// cannot be reached the rows wait for the next try. When it refuses a statement for what a row
// holds, the rows of that statement are written one by one, so a row the table refuses takes no
// other with it: it alone is left out, and said.
pub async fn flush(pool: &Pool, buffer: &Buffer) {
    for (group, rows) in buffer.take() {
        let columns = group.columns.iter().map(|column| format!("\"{column}\"")).collect::<Vec<_>>().join(", ");
        let from = group.columns.iter().map(|column| format!("r.\"{column}\"")).collect::<Vec<_>>().join(", ");
        let sql = format!("INSERT INTO \"{}\" ({columns}) SELECT {from} FROM jsonb_populate_recordset(NULL::\"{}\", $1::text::jsonb) r", group.table, group.table);
        let mut written = 0;
        while written < rows.len() {
            let part = &rows[written..rows.len().min(written + OBJECT_BUFFER_STATEMENT_ROWS)];
            match write(pool, &sql, part).await {
                Ok(()) => {}
                Err((true, _)) => {
                    for row in part {
                        match write(pool, &sql, std::slice::from_ref(row)).await {
                            Ok(()) => {}
                            Err((true, error)) => eprintln!("electron: buffer: a row of '{}' cannot be written and is left out: {error}", group.table),
                            // out of reach in the middle: what is left of this statement's rows is not tried again one by one
                            Err((false, error)) => eprintln!("electron: buffer: a row of '{}' is lost: {error}", group.table),
                        }
                    }
                }
                Err((false, error)) => {
                    eprintln!("electron: buffer: {} rows of '{}' wait for the next try: {error}", rows.len() - written, group.table);
                    buffer.put_back(group, rows[written..].to_vec());
                    break;
                }
            }
            written += part.len();
        }
    }
}

// One statement for the rows. The error says whether a new try would be refused the same way
// (true: what a row holds is refused by the table).
async fn write(pool: &Pool, sql: &str, rows: &[String]) -> Result<(), (bool, String)> {
    let client = pool.get().await.map_err(|error| (false, error.to_string()))?;
    let statement = crate::postgres::kept(&client, sql, &[]).await.map_err(|error| (error.as_db_error().is_some(), error.to_string()))?;
    let body = format!("[{}]", rows.join(","));
    client.execute(&statement, &[&body]).await.map(|_| ()).map_err(|error| (error.as_db_error().is_some(), error.as_db_error().map_or(error.to_string(), |database| database.message().to_string())))
}

// Writes the rows every OBJECT_BUFFER_FLUSH_SEC, or sooner when a table's `buffer_rows` wait.
pub fn flush_start(app: App) {
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(Duration::from_secs(OBJECT_BUFFER_FLUSH_SEC));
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
