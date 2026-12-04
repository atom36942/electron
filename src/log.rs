// The API log: one line per request to a route whose entry has `is_log`, written to `log_api`.
// A request never waits for it: its line goes into memory and the lines are written together.

use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use deadpool_postgres::Pool;
use tokio::sync::Notify;

use crate::constant::{LOG_BUFFER_ROWS_MAX, LOG_ERROR_LENGTH_MAX, LOG_FLUSH_ROWS, LOG_FLUSH_SEC, LOG_METHOD, LOG_RETENTION_CHECK_SEC, LOG_RETENTION_DAY};
use crate::App;

pub struct Line {
    pub created_at: SystemTime,
    pub created_by_id: Option<i64>,
    pub api_id: i16,
    pub method: i16,
    pub status_code: i16,
    pub response_time_ms: i32,
    pub ip_address: String,
    pub error: Option<String>,
    pub request_id: String,
}

// The code of a method in `log_api.method` (`LOG_METHOD`); HEAD is the GET it is answered by.
pub fn method_code(method: &str) -> i16 {
    let method = if method == "HEAD" { "GET" } else { method };
    LOG_METHOD.iter().find(|(name, _)| *name == method).map_or(0, |(_, code)| *code)
}

// The lines waiting to be written.
pub struct Buffer {
    lines: Mutex<Vec<Line>>,
    full: Notify,
}

impl Buffer {
    pub fn new() -> Buffer {
        Buffer { lines: Mutex::new(Vec::new()), full: Notify::new() }
    }

    pub fn add(&self, mut line: Line) {
        if let Some(error) = &mut line.error {
            if let Some((cut, _)) = error.char_indices().nth(LOG_ERROR_LENGTH_MAX) {
                error.truncate(cut);
            }
        }
        let mut lines = self.lines.lock().expect("no code panics while holding this lock");
        // the database has been out of reach for long: the oldest line makes room
        if lines.len() >= LOG_BUFFER_ROWS_MAX {
            lines.remove(0);
        }
        lines.push(line);
        if lines.len() >= LOG_FLUSH_ROWS {
            self.full.notify_one();
        }
    }

    // How many lines wait to be written.
    pub fn waiting(&self) -> usize {
        self.lines.lock().expect("no code panics while holding this lock").len()
    }

    fn take(&self) -> Vec<Line> {
        std::mem::take(&mut *self.lines.lock().expect("no code panics while holding this lock"))
    }

    // Lines that could not be written wait for the next try, in front of the newer ones.
    fn put_back(&self, mut failed: Vec<Line>) {
        let mut lines = self.lines.lock().expect("no code panics while holding this lock");
        failed.append(&mut lines);
        let extra = failed.len().saturating_sub(LOG_BUFFER_ROWS_MAX);
        failed.drain(..extra);
        *lines = failed;
    }
}

// Writes every waiting line in one statement, each column sent as one list.
pub async fn flush(pool: &Pool, buffer: &Buffer) {
    let lines = buffer.take();
    if lines.is_empty() {
        return;
    }
    let written = async {
        let client = pool.get().await.map_err(|error| error.to_string())?;
        let statement = client
            .prepare_cached(
                "INSERT INTO log_api (created_at, created_by_id, api_id, method, status_code, response_time_ms, ip_address, error, request_id)
                 SELECT * FROM unnest($1::timestamptz[], $2::bigint[], $3::smallint[], $4::smallint[], $5::smallint[], $6::integer[], $7::text[], $8::text[], $9::text[])",
            )
            .await
            .map_err(|error| error.to_string())?;
        let created_at: Vec<SystemTime> = lines.iter().map(|line| line.created_at).collect();
        let created_by_id: Vec<Option<i64>> = lines.iter().map(|line| line.created_by_id).collect();
        let api_id: Vec<i16> = lines.iter().map(|line| line.api_id).collect();
        let method: Vec<i16> = lines.iter().map(|line| line.method).collect();
        let status_code: Vec<i16> = lines.iter().map(|line| line.status_code).collect();
        let response_time_ms: Vec<i32> = lines.iter().map(|line| line.response_time_ms).collect();
        let ip_address: Vec<&str> = lines.iter().map(|line| line.ip_address.as_str()).collect();
        let error: Vec<Option<&str>> = lines.iter().map(|line| line.error.as_deref()).collect();
        let request_id: Vec<&str> = lines.iter().map(|line| line.request_id.as_str()).collect();
        client.execute(&statement, &[&created_at, &created_by_id, &api_id, &method, &status_code, &response_time_ms, &ip_address, &error, &request_id]).await.map_err(|error| error.to_string())
    };
    if let Err(error) = written.await {
        eprintln!("electron: log: {} lines wait for the next try: {error}", lines.len());
        buffer.put_back(lines);
    }
}

// Writes the lines every LOG_FLUSH_SEC, or sooner when LOG_FLUSH_ROWS wait.
pub fn flush_start(app: App) {
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(Duration::from_secs(LOG_FLUSH_SEC));
        loop {
            tokio::select! {
                _ = timer.tick() => {}
                _ = app.log.full.notified() => {}
            }
            flush(&app.pool, &app.log).await;
        }
    });
}

// Deletes the rows older than LOG_RETENTION_DAY, at start and then once every LOG_RETENTION_CHECK_SEC.
pub fn retention_start(app: App) {
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(Duration::from_secs(LOG_RETENTION_CHECK_SEC));
        loop {
            timer.tick().await;
            let deleted = async {
                let client = app.pool.get().await.map_err(|error| error.to_string())?;
                let mut client = client;
                // many rows may go at once: this has no time limit of the connection's
                let transaction = client.transaction().await.map_err(|error| error.to_string())?;
                transaction.batch_execute("SET LOCAL statement_timeout = 0").await.map_err(|error| error.to_string())?;
                let deleted = transaction.execute("DELETE FROM log_api WHERE created_at < now() - make_interval(days => $1)", &[&LOG_RETENTION_DAY]).await.map_err(|error| error.to_string())?;
                transaction.commit().await.map_err(|error| error.to_string())?;
                Ok::<u64, String>(deleted)
            };
            match deleted.await {
                Ok(0) => {}
                Ok(rows) => println!("electron: log: {rows} rows older than {LOG_RETENTION_DAY} days deleted"),
                Err(error) => eprintln!("electron: log: old rows could not be deleted: {error}"),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(api_id: i16, error: Option<&str>) -> Line {
        Line { created_at: SystemTime::now(), created_by_id: None, api_id, method: 1, status_code: 200, response_time_ms: 1, ip_address: "127.0.0.1".to_string(), error: error.map(str::to_string), request_id: String::new() }
    }

    #[test]
    fn lines_wait_in_order_and_a_long_error_is_cut() {
        let buffer = Buffer::new();
        buffer.add(line(1, None));
        buffer.add(line(2, Some(&"é".repeat(LOG_ERROR_LENGTH_MAX + 10))));
        let lines = buffer.take();
        assert_eq!(lines.iter().map(|line| line.api_id).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(lines[1].error.as_ref().unwrap().chars().count(), LOG_ERROR_LENGTH_MAX);
        assert!(buffer.take().is_empty());
    }

    #[test]
    fn lines_that_were_not_written_go_first_and_the_oldest_make_room() {
        let buffer = Buffer::new();
        buffer.add(line(3, None));
        buffer.put_back(vec![line(1, None), line(2, None)]);
        assert_eq!(buffer.take().iter().map(|line| line.api_id).collect::<Vec<_>>(), [1, 2, 3]);
        for position in 0..LOG_BUFFER_ROWS_MAX + 5 {
            buffer.add(line(i16::try_from(position % 100).unwrap(), None));
        }
        assert_eq!(buffer.take().len(), LOG_BUFFER_ROWS_MAX);
    }

    #[test]
    fn a_method_has_its_code() {
        assert_eq!(["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE"].map(method_code), [1, 1, 2, 3, 4, 5]);
    }
}
