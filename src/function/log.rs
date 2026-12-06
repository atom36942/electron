// API log: one `log_api` row per request to a route with `is_log`. Buffered in memory and batch-written; requests never wait.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use deadpool_postgres::Pool;
use tokio::sync::Notify;

use crate::constant::{LOG_BUFFER_ROWS_MAX, LOG_ERROR_LENGTH_MAX, LOG_FLUSH_ROWS, LOG_FLUSH_SEC, LOG_METHOD};
use crate::App;

// two numbers; text made only when sent or written
#[derive(Clone, Copy)]
pub struct RequestId {
    pub start: u64,
    pub number: u64,
}

impl std::fmt::Display for RequestId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:014x}-{:x}", self.start, self.number)
    }
}

// Errorless line owns no heap beyond this, so many queued under load are cheap: address and name become text only when written.
pub struct Line {
    pub created_at: SystemTime,
    pub created_by_id: Option<i64>,
    pub api_id: i16,
    pub method: i16,
    pub status_code: i16,
    pub response_time_ms: i32,
    pub ip_address: std::net::IpAddr,
    pub error: Option<String>,
    pub request_id: RequestId,
}

// `LOG_METHOD` code; HEAD logs as GET
pub fn method_code(method: &str) -> i16 {
    let method = if method == "HEAD" { "GET" } else { method };
    LOG_METHOD.iter().find(|(name, _)| *name == method).map_or(0, |(_, code)| *code)
}

pub struct Buffer {
    lines: Mutex<VecDeque<Line>>,
    full: Notify,
    // held by the write in progress, so the final write at stop comes after it
    writing: tokio::sync::Mutex<()>,
}

impl Buffer {
    pub fn new() -> Buffer {
        Buffer { lines: Mutex::new(VecDeque::new()), full: Notify::new(), writing: tokio::sync::Mutex::new(()) }
    }

    pub fn add(&self, mut line: Line) {
        if let Some(error) = &mut line.error {
            // error may echo caller text: Postgres stores no \u0000, and one such line would fail the whole batch
            if error.contains('\0') {
                *error = error.replace('\0', "");
            }
            if let Some((cut, _)) = error.char_indices().nth(LOG_ERROR_LENGTH_MAX) {
                error.truncate(cut);
            }
        }
        let mut lines = self.lines.lock().expect("no code panics while holding this lock");
        // database long unreachable: drop the oldest
        if lines.len() >= LOG_BUFFER_ROWS_MAX {
            lines.pop_front();
        }
        lines.push_back(line);
        // log once on reaching it; while writes fail, the timer alone retries
        if lines.len() == LOG_FLUSH_ROWS {
            self.full.notify_one();
        }
    }

    pub fn waiting(&self) -> usize {
        self.lines.lock().expect("no code panics while holding this lock").len()
    }

    fn take(&self) -> Vec<Line> {
        std::mem::take(&mut *self.lines.lock().expect("no code panics while holding this lock")).into()
    }

    // unwritten lines go before newer ones
    fn put_back(&self, failed: Vec<Line>) {
        let mut lines = self.lines.lock().expect("no code panics while holding this lock");
        let mut all = VecDeque::from(failed);
        all.append(&mut lines);
        let extra = all.len().saturating_sub(LOG_BUFFER_ROWS_MAX);
        all.drain(..extra);
        *lines = all;
    }
}

// At most LOG_FLUSH_ROWS per statement: a statement is held whole in memory (here and by its connection), so bounded.
pub async fn flush(pool: &Pool, buffer: &Buffer) {
    let _writing = buffer.writing.lock().await;
    let mut lines = buffer.take();
    let mut written = 0;
    while written < lines.len() {
        let part = &lines[written..lines.len().min(written + LOG_FLUSH_ROWS)];
        match write(pool, part).await {
            Ok(()) => {}
            // content refused would fail every retry: drop them so the log goes on
            Err((true, error)) => eprintln!("electron: log: {} lines cannot be written and are dropped: {error}", part.len()),
            Err((false, error)) => {
                lines.drain(..written);
                eprintln!("electron: log: {} lines wait for the next try: {error}", lines.len());
                buffer.put_back(lines);
                return;
            }
        }
        written += part.len();
    }
}

// Each column sent as one array. Error bool: true = content can't be stored (retry would fail the same).
async fn write(pool: &Pool, lines: &[Line]) -> Result<(), (bool, String)> {
    let client = pool.get().await.map_err(|error| (false, error.to_string()))?;
    const SQL: &str = "INSERT INTO log_api (created_at, created_by_id, api_id, method, status_code, response_time_ms, ip_address, error, request_id)
         SELECT * FROM unnest($1::timestamptz[], $2::bigint[], $3::smallint[], $4::smallint[], $5::smallint[], $6::integer[], $7::text[], $8::text[], $9::text[])";
    let statement = crate::postgres::kept(&client, SQL, &[])
        .await
        .map_err(|error| (false, crate::postgres::described(&error)))?;
    let created_at: Vec<SystemTime> = lines.iter().map(|line| line.created_at).collect();
    let created_by_id: Vec<Option<i64>> = lines.iter().map(|line| line.created_by_id).collect();
    let api_id: Vec<i16> = lines.iter().map(|line| line.api_id).collect();
    let method: Vec<i16> = lines.iter().map(|line| line.method).collect();
    let status_code: Vec<i16> = lines.iter().map(|line| line.status_code).collect();
    let response_time_ms: Vec<i32> = lines.iter().map(|line| line.response_time_ms).collect();
    let ip_address: Vec<String> = lines.iter().map(|line| line.ip_address.to_string()).collect();
    let error: Vec<Option<&str>> = lines.iter().map(|line| line.error.as_deref()).collect();
    let request_id: Vec<String> = lines.iter().map(|line| line.request_id.to_string()).collect();
    client
        .execute(&statement, &[&created_at, &created_by_id, &api_id, &method, &status_code, &response_time_ms, &ip_address, &error, &request_id])
        .await
        .map(|_| ())
        .map_err(|error| (error.code().is_some_and(|code| code.code().starts_with("22") || code.code().starts_with("23")), crate::postgres::described(&error)))
}

// every LOG_FLUSH_SEC, or sooner when LOG_FLUSH_ROWS wait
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

#[cfg(test)]
mod tests {
    use super::*;

    fn line(api_id: i16, error: Option<&str>) -> Line {
        Line { created_at: SystemTime::now(), created_by_id: None, api_id, method: 1, status_code: 200, response_time_ms: 1, ip_address: std::net::IpAddr::from([127, 0, 0, 1]), error: error.map(str::to_string), request_id: RequestId { start: 1, number: 1 } }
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

    // unstorable content removed from a line, so one request can't stop the log
    #[test]
    fn a_character_that_cannot_be_stored_is_taken_out() {
        let buffer = Buffer::new();
        buffer.add(line(1, Some("table 'a\0b' cannot be read")));
        assert_eq!(buffer.take()[0].error.as_deref(), Some("table 'ab' cannot be read"));
    }

    #[test]
    fn a_method_has_its_code() {
        assert_eq!(["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE"].map(method_code), [1, 1, 2, 3, 4, 5]);
    }
}
