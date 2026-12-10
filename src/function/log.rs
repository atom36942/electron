// API log: one `log_api` row per request to a route not `is_unlogged`. Buffered in memory and written by COPY; requests never wait.

use std::collections::VecDeque;
use std::io::Write;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use axum::body::Bytes;
use deadpool_postgres::Pool;
use tokio::sync::Notify;

use crate::constant::{KB_BYTES, LOG_BUFFER_MB, LOG_CHUNK_KB, LOG_ERROR_LENGTH_MAX, LOG_FLUSH_SEC, LOG_METHOD, MB_BYTES};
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

// Borrowed: nothing is copied for a line; it is written at once in COPY's binary form (`Buffer::add`).
pub struct Line<'a> {
    pub created_at: SystemTime,
    pub created_by_id: Option<i64>,
    pub api_id: i16,
    pub method: i16,
    pub status_code: i16,
    pub response_time_ms: i32,
    // none on a buffered row's refusal, written after its call (`buffer.rs`)
    pub ip_address: Option<std::net::IpAddr>,
    pub error: Option<&'a str>,
    pub request_id: Option<RequestId>,
}

// `LOG_METHOD` code; HEAD logs as GET
pub fn method_code(method: &str) -> i16 {
    let method = if method == "HEAD" { "GET" } else { method };
    LOG_METHOD.iter().find(|(name, _)| *name == method).map_or(0, |(_, code)| *code)
}

// Lines wait as the bytes `COPY ... FROM STDIN BINARY` reads, in chunks of about LOG_CHUNK_KB: one chunk is one statement, so a
// line costs its bytes and no heap of its own, and memory is bounded by bytes (LOG_BUFFER_MB; past it the oldest chunk drops).
pub struct Buffer {
    waiting: Mutex<Waiting>,
    full: Notify,
    // held by the write in progress, so the final write at stop comes after it
    writing: tokio::sync::Mutex<()>,
}

#[derive(Default)]
struct Waiting {
    chunks: VecDeque<Chunk>,
    rows: usize,
    bytes: usize,
    // dropped since last said (`flush`)
    dropped: usize,
}

struct Chunk {
    bytes: Vec<u8>,
    rows: usize,
}

const CHUNK_BYTES: usize = LOG_CHUNK_KB * KB_BYTES;
const BUFFER_BYTES_MAX: usize = LOG_BUFFER_MB * MB_BYTES;
// a line's most: count, lengths and numbers (64), the longest address (45) and id (33), the error at 4 bytes a character
const LINE_BYTES_MAX: usize = 64 + 45 + 33 + 4 * LOG_ERROR_LENGTH_MAX;
// COPY's binary head (signature, flags, no extension) and end
const COPY_HEAD: &[u8] = b"PGCOPY\n\xff\r\n\0\0\0\0\0\0\0\0\0";
const COPY_END: &[u8] = &(-1_i16).to_be_bytes();
const COPY_COLUMNS: i16 = 9;
// timestamptz on the wire: microseconds from 2000-01-01 UTC
const UNIX_TO_POSTGRES_EPOCH_MICROS: i64 = 946_684_800_000_000;

impl Chunk {
    fn new() -> Chunk {
        let mut bytes = Vec::with_capacity(CHUNK_BYTES + LINE_BYTES_MAX);
        bytes.extend_from_slice(COPY_HEAD);
        Chunk { bytes, rows: 0 }
    }
}

impl Buffer {
    pub fn new() -> Buffer {
        Buffer { waiting: Mutex::new(Waiting::default()), full: Notify::new(), writing: tokio::sync::Mutex::new(()) }
    }

    pub fn add(&self, line: Line) {
        let mut waiting = self.waiting.lock().expect("no code panics while holding this lock");
        if waiting.chunks.back().is_none_or(|chunk| chunk.bytes.len() >= CHUNK_BYTES) {
            waiting.chunks.push_back(Chunk::new());
        }
        let chunk = waiting.chunks.back_mut().expect("one made above");
        let before = chunk.bytes.len();
        encode(&mut chunk.bytes, &line);
        chunk.rows += 1;
        let (after, is_full) = (chunk.bytes.len(), before < CHUNK_BYTES && chunk.bytes.len() >= CHUNK_BYTES);
        waiting.rows += 1;
        waiting.bytes += after - before;
        // once per chunk; while writes fail, the timer alone retries
        if is_full {
            self.full.notify_one();
        }
        // database long unreachable or slower than the requests: the oldest drop
        while waiting.bytes > BUFFER_BYTES_MAX && waiting.chunks.len() > 1 {
            let oldest = waiting.chunks.pop_front().expect("more than one");
            waiting.forget(&oldest);
            waiting.dropped += oldest.rows;
        }
    }

    // lines and bytes waiting, the most bytes held
    pub fn waiting(&self) -> (usize, usize, usize) {
        let waiting = self.waiting.lock().expect("no code panics while holding this lock");
        (waiting.rows, waiting.bytes, BUFFER_BYTES_MAX)
    }

    // every chunk, the open one too; and the lines dropped since last asked
    fn take(&self) -> (VecDeque<Chunk>, usize) {
        let mut waiting = self.waiting.lock().expect("no code panics while holding this lock");
        let dropped = std::mem::take(&mut waiting.dropped);
        (std::mem::take(&mut *waiting).chunks, dropped)
    }

    // unwritten chunks go before newer ones; the oldest drop past the most bytes
    fn put_back(&self, mut failed: VecDeque<Chunk>) {
        let mut waiting = self.waiting.lock().expect("no code panics while holding this lock");
        for chunk in &failed {
            waiting.rows += chunk.rows;
            waiting.bytes += chunk.bytes.len() - COPY_HEAD.len();
        }
        failed.append(&mut waiting.chunks);
        waiting.chunks = failed;
        while waiting.bytes > BUFFER_BYTES_MAX && waiting.chunks.len() > 1 {
            let oldest = waiting.chunks.pop_front().expect("more than one");
            waiting.forget(&oldest);
            waiting.dropped += oldest.rows;
        }
    }
}

impl Waiting {
    fn forget(&mut self, chunk: &Chunk) {
        self.rows -= chunk.rows;
        self.bytes -= chunk.bytes.len() - COPY_HEAD.len();
    }
}

// One row of COPY binary: field count, then each field's length (-1 null) and bytes.
fn encode(out: &mut Vec<u8>, line: &Line) {
    out.extend_from_slice(&COPY_COLUMNS.to_be_bytes());
    let micros = line.created_at.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |since| i64::try_from(since.as_micros()).unwrap_or(i64::MAX));
    field(out, &(micros - UNIX_TO_POSTGRES_EPOCH_MICROS).to_be_bytes());
    match line.created_by_id {
        Some(id) => field(out, &id.to_be_bytes()),
        None => out.extend_from_slice(&NULL),
    }
    field(out, &line.api_id.to_be_bytes());
    field(out, &line.method.to_be_bytes());
    field(out, &line.status_code.to_be_bytes());
    field(out, &line.response_time_ms.to_be_bytes());
    match line.ip_address {
        Some(address) => written(out, |out| write!(out, "{address}")),
        None => out.extend_from_slice(&NULL),
    }
    match line.error {
        // may echo caller text: Postgres stores no \u0000, and one such line would fail its whole chunk
        Some(error) => written(out, |out| {
            let cut = error.char_indices().nth(LOG_ERROR_LENGTH_MAX).map_or(error.len(), |(cut, _)| cut);
            error[..cut].split('\0').try_for_each(|piece| out.write_all(piece.as_bytes()))
        }),
        None => out.extend_from_slice(&NULL),
    }
    match line.request_id {
        Some(id) => written(out, |out| write!(out, "{id}")),
        None => out.extend_from_slice(&NULL),
    }
}

const NULL: [u8; 4] = (-1_i32).to_be_bytes();

fn field(out: &mut Vec<u8>, value: &[u8]) {
    out.extend_from_slice(&u32::try_from(value.len()).expect("a field is small").to_be_bytes());
    out.extend_from_slice(value);
}

// a text field written in place, its length set after
fn written(out: &mut Vec<u8>, write: impl FnOnce(&mut Vec<u8>) -> std::io::Result<()>) {
    let at = out.len();
    out.extend_from_slice(&[0; 4]);
    write(out).expect("writing to memory cannot fail");
    let length = u32::try_from(out.len() - at - 4).expect("a field is small");
    out[at..at + 4].copy_from_slice(&length.to_be_bytes());
}

// One COPY per chunk, oldest first: a chunk is held whole in memory (here and by its connection), so bounded.
pub async fn flush(pool: &Pool, buffer: &Buffer) {
    let _writing = buffer.writing.lock().await;
    let (mut chunks, dropped) = buffer.take();
    if dropped > 0 {
        eprintln!("electron: log: {dropped} lines were dropped: more than {LOG_BUFFER_MB} MB waited to be written");
    }
    while let Some(mut chunk) = chunks.pop_front() {
        // sent without a copy; kept for a retry
        let bytes = Bytes::from(std::mem::take(&mut chunk.bytes));
        match write(pool, bytes.clone()).await {
            Ok(()) => {}
            // content refused would fail every retry: drop them so the log goes on
            Err((true, error)) => eprintln!("electron: log: {} lines cannot be written and are dropped: {error}", chunk.rows),
            Err((false, error)) => {
                chunk.bytes = Vec::from(bytes);
                chunks.push_front(chunk);
                eprintln!("electron: log: {} lines wait for the next try: {error}", chunks.iter().map(|chunk| chunk.rows).sum::<usize>());
                buffer.put_back(chunks);
                return;
            }
        }
    }
}

// Error bool: true = content can't be stored (retry would fail the same).
async fn write(pool: &Pool, bytes: Bytes) -> Result<(), (bool, String)> {
    use futures_util::SinkExt;
    const SQL: &str = "COPY log_api (created_at, created_by_id, api_id, method, status_code, response_time_ms, ip_address, error, request_id) FROM STDIN (FORMAT binary)";
    let refused = |error: tokio_postgres::Error| (crate::postgres::is_content_refusal(&error), crate::postgres::described(&error));
    let client = pool.get().await.map_err(|error| (false, error.to_string()))?;
    let statement = crate::postgres::kept(&client, SQL, &[]).await.map_err(|error| (false, crate::postgres::described(&error)))?;
    let sink = client.copy_in::<_, Bytes>(&statement).await.map_err(refused)?;
    let mut sink = std::pin::pin!(sink);
    sink.send(bytes).await.map_err(refused)?;
    sink.send(Bytes::from_static(COPY_END)).await.map_err(refused)?;
    sink.finish().await.map(|_| ()).map_err(refused)
}

// every LOG_FLUSH_SEC, or sooner when a chunk is full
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

    fn line(api_id: i16, error: Option<&str>) -> Line<'_> {
        Line { created_at: SystemTime::UNIX_EPOCH + Duration::from_micros(1_765_000_000_000_001), created_by_id: None, api_id, method: 1, status_code: 200, response_time_ms: 7, ip_address: Some(std::net::IpAddr::from([127, 0, 0, 1])), error, request_id: Some(RequestId { start: 1, number: 26 }) }
    }

    // the rows as COPY reads them: each field's bytes, None for null
    fn rows(chunks: &VecDeque<Chunk>) -> Vec<Vec<Option<Vec<u8>>>> {
        let mut rows = Vec::new();
        for chunk in chunks {
            assert!(chunk.bytes.starts_with(COPY_HEAD));
            let mut rest = &chunk.bytes[COPY_HEAD.len()..];
            let mut take = |count: usize| {
                let (taken, left) = rest.split_at(count);
                rest = left;
                taken
            };
            let mut count = 0;
            while count < chunk.rows {
                assert_eq!(take(2), COPY_COLUMNS.to_be_bytes());
                rows.push((0..COPY_COLUMNS).map(|_| match i32::from_be_bytes(take(4).try_into().unwrap()) {
                    -1 => None,
                    length => Some(take(usize::try_from(length).unwrap()).to_vec()),
                }).collect());
                count += 1;
            }
            assert!(rest.is_empty() && count == chunk.rows);
        }
        rows
    }

    fn api_ids(chunks: &VecDeque<Chunk>) -> Vec<i16> {
        rows(chunks).iter().map(|row| i16::from_be_bytes(row[2].as_deref().unwrap().try_into().unwrap())).collect()
    }

    #[test]
    fn a_line_is_written_as_copy_reads_it() {
        let buffer = Buffer::new();
        buffer.add(line(4, Some("route not found")));
        buffer.add(Line { created_by_id: Some(9), ip_address: None, error: None, request_id: None, ..line(5, None) });
        let row = |values: &[Option<&[u8]>]| values.iter().map(|value| value.map(<[u8]>::to_vec)).collect::<Vec<_>>();
        let micros = (1_765_000_000_000_001_i64 - UNIX_TO_POSTGRES_EPOCH_MICROS).to_be_bytes();
        assert_eq!(rows(&buffer.take().0), [
            row(&[Some(&micros), None, Some(&4_i16.to_be_bytes()), Some(&1_i16.to_be_bytes()), Some(&200_i16.to_be_bytes()), Some(&7_i32.to_be_bytes()), Some(b"127.0.0.1"), Some(b"route not found"), Some(b"00000000000001-1a")]),
            row(&[Some(&micros), Some(&9_i64.to_be_bytes()), Some(&5_i16.to_be_bytes()), Some(&1_i16.to_be_bytes()), Some(&200_i16.to_be_bytes()), Some(&7_i32.to_be_bytes()), None, None, None]),
        ]);
    }

    #[test]
    fn lines_wait_in_order_and_a_long_error_is_cut() {
        let buffer = Buffer::new();
        let long = "é".repeat(LOG_ERROR_LENGTH_MAX + 10);
        buffer.add(line(1, None));
        buffer.add(line(2, Some(&long)));
        assert_eq!(buffer.waiting().0, 2);
        let (chunks, dropped) = buffer.take();
        assert_eq!((api_ids(&chunks), dropped), (vec![1, 2], 0));
        assert_eq!(String::from_utf8(rows(&chunks)[1][7].clone().unwrap()).unwrap().chars().count(), LOG_ERROR_LENGTH_MAX);
        assert!(buffer.take().0.is_empty() && buffer.waiting() == (0, 0, BUFFER_BYTES_MAX));
    }

    // a chunk is one COPY of about LOG_CHUNK_KB, made at its full size: never grown
    #[test]
    fn lines_fill_chunks_of_one_size() {
        let buffer = Buffer::new();
        let lines = 3 * CHUNK_BYTES / 60;
        for position in 0..lines {
            buffer.add(line(i16::try_from(position % 1000).unwrap(), None));
        }
        let (chunks, _) = buffer.take();
        assert!(chunks.len() >= 3 && chunks.iter().rev().skip(1).all(|chunk| (CHUNK_BYTES..CHUNK_BYTES + LINE_BYTES_MAX).contains(&chunk.bytes.len()) && chunk.bytes.capacity() == CHUNK_BYTES + LINE_BYTES_MAX));
        assert_eq!(api_ids(&chunks).len(), lines);
    }

    #[test]
    fn lines_that_were_not_written_go_first_and_the_oldest_make_room() {
        let buffer = Buffer::new();
        buffer.add(line(1, None));
        buffer.add(line(2, None));
        let (failed, _) = buffer.take();
        buffer.add(line(3, None));
        buffer.put_back(failed);
        assert_eq!(buffer.waiting().0, 3);
        assert_eq!(api_ids(&buffer.take().0), [1, 2, 3]);
        // past the most bytes: whole chunks drop, oldest first, and are counted
        let added = 2 * BUFFER_BYTES_MAX / 60;
        for position in 0..added {
            buffer.add(line(i16::try_from(position % 1000).unwrap(), None));
        }
        let (rows, bytes, bytes_max) = buffer.waiting();
        assert!(bytes <= bytes_max && bytes + CHUNK_BYTES + LINE_BYTES_MAX > bytes_max);
        let (chunks, dropped) = buffer.take();
        assert!(dropped > 0 && rows + dropped == added && api_ids(&chunks).len() == rows);
        assert_eq!(api_ids(&chunks).last(), Some(&i16::try_from((added - 1) % 1000).unwrap()));
    }

    // unstorable content removed from a line, so one request can't stop the log
    #[test]
    fn a_character_that_cannot_be_stored_is_taken_out() {
        let buffer = Buffer::new();
        buffer.add(line(1, Some("table 'a\0b' cannot be read")));
        assert_eq!(rows(&buffer.take().0)[0][7].as_deref(), Some(&b"table 'ab' cannot be read"[..]));
    }

    #[test]
    fn a_method_has_its_code() {
        assert_eq!(["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE"].map(method_code), [1, 1, 2, 3, 4, 5]);
    }
}
