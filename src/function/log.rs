// The API log: one line per request to a route whose entry has `is_log`, written to `log_api`.
// A request never waits for it: its line goes into memory and the lines are written together.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use deadpool_postgres::Pool;
use tokio::sync::Notify;

use crate::constant::{tuned, LOG_RETENTION_BATCH_ROWS, LOG_BUFFER_ROWS_MAX, LOG_ERROR_LENGTH_MAX, LOG_FLUSH_ROWS, LOG_FLUSH_SEC, LOG_METHOD, LOG_RETENTION_CHECK_SEC};
use crate::App;

// A request's name, as its two numbers: the text (on the answer, and in the log) is made when it is sent or written.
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

// One request. A line that holds no error takes no memory of its own beyond this, so the many
// that wait under load cost little: the address and the name become text only as they are written.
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

// The code of a method in `log_api.method` (`LOG_METHOD`); HEAD is the GET it is answered by.
pub fn method_code(method: &str) -> i16 {
    let method = if method == "HEAD" { "GET" } else { method };
    LOG_METHOD.iter().find(|(name, _)| *name == method).map_or(0, |(_, code)| *code)
}

// The lines waiting to be written.
pub struct Buffer {
    lines: Mutex<VecDeque<Line>>,
    full: Notify,
    // held by the one write in progress, so the last write as the server stops comes after it
    writing: tokio::sync::Mutex<()>,
}

impl Buffer {
    pub fn new() -> Buffer {
        Buffer { lines: Mutex::new(VecDeque::new()), full: Notify::new(), writing: tokio::sync::Mutex::new(()) }
    }

    pub fn add(&self, mut line: Line) {
        if let Some(error) = &mut line.error {
            // an error may repeat the caller's own words: Postgres stores no \u0000, and one such line would refuse the whole write
            if error.contains('\0') {
                *error = error.replace('\0', "");
            }
            if let Some((cut, _)) = error.char_indices().nth(LOG_ERROR_LENGTH_MAX) {
                error.truncate(cut);
            }
        }
        let mut lines = self.lines.lock().expect("no code panics while holding this lock");
        // the database has been out of reach for long: the oldest line makes room
        if lines.len() >= LOG_BUFFER_ROWS_MAX {
            lines.pop_front();
        }
        lines.push_back(line);
        // said once, as the number is reached: while a write keeps failing the timer alone tries again
        if lines.len() == LOG_FLUSH_ROWS {
            self.full.notify_one();
        }
    }

    // How many lines wait to be written.
    pub fn waiting(&self) -> usize {
        self.lines.lock().expect("no code panics while holding this lock").len()
    }

    fn take(&self) -> Vec<Line> {
        std::mem::take(&mut *self.lines.lock().expect("no code panics while holding this lock")).into()
    }

    // Lines that could not be written wait for the next try, in front of the newer ones.
    fn put_back(&self, failed: Vec<Line>) {
        let mut lines = self.lines.lock().expect("no code panics while holding this lock");
        let mut all = VecDeque::from(failed);
        all.append(&mut lines);
        let extra = all.len().saturating_sub(LOG_BUFFER_ROWS_MAX);
        all.drain(..extra);
        *lines = all;
    }
}

// Writes every waiting line, LOG_FLUSH_ROWS in a statement at most: a statement is held whole in
// memory, here and by the connection that sent it, so its size has a limit however many lines wait.
pub async fn flush(pool: &Pool, buffer: &Buffer) {
    let _writing = buffer.writing.lock().await;
    let mut lines = buffer.take();
    let mut written = 0;
    while written < lines.len() {
        let part = &lines[written..lines.len().min(written + LOG_FLUSH_ROWS)];
        match write(pool, part).await {
            Ok(()) => {}
            // what Postgres refuses for what the lines hold would be refused at every try: they are let go, so the log goes on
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

// One statement for the lines, each column sent as one list. The error says whether a new try
// would be refused the same way (true: what a line holds cannot be stored).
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
                // a day of a busy server is millions of rows: they go LOG_RETENTION_BATCH_ROWS at a
                // time, the oldest first, each batch its own short transaction. One long delete
                // would hold back the cleanup of every table for as long as it ran, and send a
                // read replica all of it at once
                let statement = crate::postgres::kept(&client, "DELETE FROM log_api WHERE id IN (SELECT id FROM log_api WHERE created_at < now() - make_interval(days => $1) ORDER BY created_at LIMIT $2)", &[]).await.map_err(|error| crate::postgres::described(&error))?;
                let mut deleted = 0;
                loop {
                    let batch = client.execute(&statement, &[&tuned().log_retention_day, &LOG_RETENTION_BATCH_ROWS]).await.map_err(|error| crate::postgres::described(&error))?;
                    deleted += batch;
                    if batch < u64::try_from(LOG_RETENTION_BATCH_ROWS).unwrap_or(u64::MAX) {
                        break;
                    }
                }
                Ok::<u64, String>(deleted)
            };
            match deleted.await {
                Ok(0) => {}
                Ok(rows) => crate::command::say(&format!("log: {rows} rows older than {} days deleted", tuned().log_retention_day)),
                Err(error) => eprintln!("electron: log: old rows could not be deleted: {error}"),
            }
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

    // What Postgres cannot store is taken out of a line, so one request cannot stop the log.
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
