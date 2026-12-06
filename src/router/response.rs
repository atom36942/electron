// Every answer: {"status": 1, "message": ...} ok, {"status": 0, "message": ...} failed, HTTP code says why.

use axum::body::Bytes;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;

use crate::constant::{COMPRESS_BYTES_MIN, RESPONSE_STATUS_FAILURE, RESPONSE_STATUS_OK};

#[derive(serde::Serialize)]
struct Body<Message> {
    status: u8,
    message: Message,
}

pub fn ok<Message: serde::Serialize>(message: Message) -> Response {
    (StatusCode::OK, Json(Body { status: RESPONSE_STATUS_OK, message })).into_response()
}

// message already JSON bytes: sent without re-reading
pub fn ok_raw(message: Vec<u8>) -> Response {
    let mut body = Vec::with_capacity(message.len() + 32);
    body.extend_from_slice(b"{\"status\":1,\"message\":");
    body.extend_from_slice(&message);
    body.push(b'}');
    ([(header::CONTENT_TYPE, "application/json")], body).into_response()
}

// same for every caller until restart (a page, the API list): made and compressed once; a browser holding it gets 304, no body
#[derive(Clone)]
pub struct Kept {
    body: Bytes,
    // kept only when smaller; sent if the caller accepts gzip
    compressed: Option<Bytes>,
    content_type: HeaderValue,
    mark: HeaderValue,
}

impl Kept {
    // memory held
    pub fn bytes(&self) -> usize {
        self.body.len() + self.compressed.as_ref().map_or(0, Bytes::len)
    }

    pub fn new(body: impl Into<Bytes>, content_type: &'static str) -> Kept {
        let body = body.into();
        // ETag changes with the body: its length and an FNV sum
        let sum = body.iter().fold(0xcbf2_9ce4_8422_2325_u64, |sum, byte| (sum ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3));
        let mark = HeaderValue::from_str(&format!("\"{:x}-{sum:x}\"", body.len())).expect("a mark is plain text");
        let compressed = compress(&body).filter(|compressed| compressed.len() < body.len());
        Kept { body, compressed, content_type: HeaderValue::from_static(content_type), mark }
    }

    pub fn answer(&self, request: &HeaderMap) -> Response {
        // Vary: the answer depends on Accept-Encoding
        let head = [(header::ETAG, self.mark.clone()), (header::CACHE_CONTROL, HeaderValue::from_static("no-cache")), (header::VARY, HeaderValue::from_static("accept-encoding"))];
        if request.get(header::IF_NONE_MATCH) == Some(&self.mark) {
            return (StatusCode::NOT_MODIFIED, head).into_response();
        }
        let accepts = accepts_gzip(request);
        let content_type = [(header::CONTENT_TYPE, self.content_type.clone())];
        match &self.compressed {
            Some(compressed) if accepts => (head, content_type, [(header::CONTENT_ENCODING, HeaderValue::from_static(COMPRESSION))], compressed.clone()).into_response(),
            _ => (head, content_type, self.body.clone()).into_response(),
        }
    }
}

pub const COMPRESSION: &str = "gzip";

pub fn accepts_gzip(request: &HeaderMap) -> bool {
    request.get(header::ACCEPT_ENCODING).and_then(|value| value.to_str().ok()).is_some_and(|value| value.split(',').any(|part| part.trim().split(';').next() == Some(COMPRESSION)))
}

// bodies >= COMPRESS_BYTES_MIN, only if smaller; fast level (done per answer). Compressor built once per thread: building costs more than a small compress
pub fn compressed(body: &[u8]) -> Option<Bytes> {
    use flate2::{Compress, Compression, Crc, FlushCompress, Status};
    thread_local! {
        static DEFLATE: std::cell::RefCell<Compress> = std::cell::RefCell::new(Compress::new(Compression::fast(), false));
    }
    if body.len() < COMPRESS_BYTES_MIN {
        return None;
    }
    // gzip = head, deflate, CRC32, length
    let mut gzip = Vec::with_capacity(body.len() / 3 + GZIP_HEAD.len() + GZIP_TAIL_BYTES);
    gzip.extend_from_slice(&GZIP_HEAD);
    DEFLATE.with_borrow_mut(|deflate| {
        deflate.reset();
        loop {
            let read = usize::try_from(deflate.total_in()).ok()?;
            if deflate.compress_vec(&body[read..], &mut gzip, FlushCompress::Finish).ok()? == Status::StreamEnd {
                return Some(());
            }
            // not smaller: sent as is
            if gzip.len() + GZIP_TAIL_BYTES >= body.len() {
                return None;
            }
            gzip.reserve(body.len() / 3);
        }
    })?;
    let mut checksum = Crc::new();
    checksum.update(body);
    gzip.extend_from_slice(&checksum.sum().to_le_bytes());
    gzip.extend_from_slice(&checksum.amount().to_le_bytes());
    Some(Bytes::from(gzip)).filter(|gzip| gzip.len() < body.len())
}

// magic, deflate, no flags, no mtime, no hint, any OS
const GZIP_HEAD: [u8; 10] = [0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff];
const GZIP_TAIL_BYTES: usize = 8;

// once per kept answer at startup, so the strongest level costs nothing per request
fn compress(body: &[u8]) -> Option<Bytes> {
    use std::io::Write;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    encoder.write_all(body).ok()?;
    encoder.finish().ok().map(Bytes::from)
}

pub struct Failure(pub StatusCode, pub String);

impl Failure {
    pub fn new(code: StatusCode, message: impl Into<String>) -> Failure {
        Failure(code, message.into())
    }

    pub(crate) fn bad_request(message: impl Into<String>) -> Failure {
        Failure(StatusCode::BAD_REQUEST, message.into())
    }

    // 503: Postgres did not answer; why printed with `context`, never sent
    pub(crate) fn unreachable(context: &str, error: impl std::fmt::Display) -> Failure {
        eprintln!("electron: {context}: {error}");
        Failure(StatusCode::SERVICE_UNAVAILABLE, "postgres cannot be reached".to_string())
    }

    // 500: printed where it happened, never sent
    pub(crate) fn internal() -> Failure {
        Failure(StatusCode::INTERNAL_SERVER_ERROR, "something went wrong".to_string())
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let mut response = (self.0, Json(Body { status: RESPONSE_STATUS_FAILURE, message: &self.1 })).into_response();
        response.extensions_mut().insert(FailureMessage(self.1));
        response
    }
}

// kept beside the answer so the log needn't read the body
#[derive(Clone)]
pub struct FailureMessage(pub String);

// one message on `is_read_only`, whoever refused (route, Electron or Postgres)
pub fn read_only() -> Failure {
    Failure::new(StatusCode::FORBIDDEN, "nothing is written here (server.is_read_only)")
}

// timeout or lock wait: said plainly so the caller narrows or retries
pub fn stopped(error: &tokio_postgres::Error) -> Option<Failure> {
    use tokio_postgres::error::SqlState;
    match error.code() {
        Some(code) if code == &SqlState::QUERY_CANCELED => Some(Failure::new(StatusCode::GATEWAY_TIMEOUT, "the database took too long and the statement was stopped: narrow the request")),
        Some(code) if code == &SqlState::LOCK_NOT_AVAILABLE => Some(Failure::new(StatusCode::SERVICE_UNAVAILABLE, "the rows are locked by another change: try again")),
        _ => None,
    }
}

// Postgres refusals, as every route answers them (own routes, SQL routes, `Failure::postgres`): caller's to fix, said by rule name, else Postgres's words.
// 409  unique (`already exists: <rule>`), exclusion (`conflicts with another row: <rule>`), row still referenced, concurrent change
// 400  check (`check failed: <rule>`), null (`'<column>' cannot be null`), missing parent (`no such parent row: <rule>`); Postgres's words for other REFUSED_CLASS
// 403  write on a read-only server
// 400, 403, 404, 409  a statement's own `electron_refuse`, its words
// 504, 503  statement stopped, rows locked, Postgres unreachable
// else: server or schema fault: printed whole (`context`), 500 without its words.
pub fn refused(context: &str, error: &tokio_postgres::Error) -> Failure {
    use tokio_postgres::error::SqlState;
    let Some(database) = error.as_db_error() else {
        if error.is_closed() {
            return Failure::unreachable(context, error);
        }
        eprintln!("electron: {context}: {error}");
        return Failure::internal();
    };
    let (code, rule) = (database.code(), database.constraint());
    let named = |words: &str, unnamed: &str| format!("{words}: {}", rule.unwrap_or(unnamed));
    if let Some(status) = chosen(code.code()) {
        Failure::new(status, database.message().to_string())
    } else if code == &SqlState::UNIQUE_VIOLATION {
        Failure::new(StatusCode::CONFLICT, named("already exists", "a unique rule"))
    } else if code == &SqlState::EXCLUSION_VIOLATION {
        Failure::new(StatusCode::CONFLICT, named("conflicts with another row", "an exclusion rule"))
    } else if code == &SqlState::FOREIGN_KEY_VIOLATION && database.message().starts_with(FOREIGN_KEY_CHILD) {
        Failure::new(StatusCode::BAD_REQUEST, named("no such parent row", "a parent"))
    } else if code == &SqlState::FOREIGN_KEY_VIOLATION {
        Failure::new(StatusCode::CONFLICT, named("rows of another table still belong to it", "a foreign key"))
    } else if code == &SqlState::CHECK_VIOLATION {
        Failure::new(StatusCode::BAD_REQUEST, named("check failed", "unknown"))
    } else if code == &SqlState::NOT_NULL_VIOLATION {
        Failure::new(StatusCode::BAD_REQUEST, format!("'{}' cannot be null", database.column().unwrap_or("a column")))
    } else if code == &SqlState::READ_ONLY_SQL_TRANSACTION {
        read_only()
    } else if code.code().starts_with(CHANGED_CLASS) {
        Failure::new(StatusCode::CONFLICT, "another change was made at the same moment: try again")
    } else if REFUSED_CLASS.iter().any(|class| code.code().starts_with(class)) {
        Failure::new(StatusCode::BAD_REQUEST, database.message().to_string())
    } else {
        stopped(error).unwrap_or_else(|| {
            eprintln!("electron: {context}: {}", crate::postgres::described(error));
            Failure::internal()
        })
    }
}

// `electron_refuse(404, 'task not found')`, made in every database (`refuse_function`; `postgres/apply.rs`, beside the guards): raises REFUSE_CLASS+status, which `refused` answers with its words, for SQL routes, `Failure::postgres` and triggers alike.
// Only REFUSE_STATUS can be chosen (no 5xx); any other status or no words raises REFUSE_CLASS with no status: unknown to `chosen`, printed, 500.
pub const REFUSE_FUNCTION: &str = "electron_refuse(integer, text)";
const REFUSE_CLASS: &str = "EL";
const REFUSE_STATUS: [u16; 4] = [400, 403, 404, 409];

// run at every start that applies the schema
pub fn refuse_function() -> String {
    let status = REFUSE_STATUS.map(|status| status.to_string()).join(", ");
    format!(
        "CREATE OR REPLACE FUNCTION electron_refuse(code integer, message text) RETURNS boolean LANGUAGE plpgsql AS $$ BEGIN \
         IF code IN ({status}) AND message IS NOT NULL THEN RAISE EXCEPTION USING ERRCODE = '{REFUSE_CLASS}' || code, MESSAGE = message; END IF; \
         RAISE EXCEPTION USING ERRCODE = '{REFUSE_CLASS}000', MESSAGE = format('electron_refuse(%s, %L): the code is one of {status}, and the message is not null', coalesce(code::text, 'null'), message); END $$;"
    )
}

fn chosen(state: &str) -> Option<StatusCode> {
    let status = state.strip_prefix(REFUSE_CLASS)?.parse::<u16>().ok().filter(|status| REFUSE_STATUS.contains(status))?;
    StatusCode::from_u16(status).ok()
}

// answered 400 in Postgres's words: 22 value (type, range, length), 23 table rule, P0 RAISE, 44 view check, 54 limit (row too large for its index). 40 (concurrent changes) is CHANGED_CLASS
const REFUSED_CLASS: [&str; 5] = ["22", "23", "P0", "44", "54"];
const CHANGED_CLASS: &str = "40";
// Postgres's prefix when a row names a missing parent (the other FK refusal: parent removed while referenced)
const FOREIGN_KEY_CHILD: &str = "insert or update";

// not 404: "not found" would send whoever set `is_active` false looking for a wrong path
pub fn route_off() -> Failure {
    Failure::new(StatusCode::NOT_FOUND, "route is switched off")
}

pub fn route_not_found() -> Failure {
    Failure::new(StatusCode::NOT_FOUND, "route not found")
}

pub fn method_not_allowed() -> Failure {
    Failure::new(StatusCode::METHOD_NOT_ALLOWED, "method not allowed")
}

#[cfg(test)]
mod tests {
    use super::*;

    // a statement chooses among four statuses only: no 5xx, 2xx, unraised status, or Postgres state
    #[test]
    fn a_statement_refuses_with_one_of_four_statuses() {
        assert_eq!([chosen("EL400"), chosen("EL403"), chosen("EL404"), chosen("EL409")], [Some(StatusCode::BAD_REQUEST), Some(StatusCode::FORBIDDEN), Some(StatusCode::NOT_FOUND), Some(StatusCode::CONFLICT)]);
        for state in ["EL000", "EL500", "EL503", "EL200", "EL401", "EL40", "EL4040", "EL", "P0001", "23505", "22003", "el404", "XX404"] {
            assert_eq!(chosen(state), None, "{state}");
        }
        // not a class whose words `refused` passes on as 400
        assert!(!REFUSED_CLASS.contains(&REFUSE_CLASS) && REFUSE_CLASS != CHANGED_CLASS);
        // the function raises exactly the states read here, its mistake under one that is none
        let function = refuse_function();
        assert!(function.contains("electron_refuse(code integer, message text) RETURNS boolean") && function.contains("IF code IN (400, 403, 404, 409) AND message IS NOT NULL THEN RAISE EXCEPTION USING ERRCODE = 'EL' || code, MESSAGE = message;") && function.contains("ERRCODE = 'EL000'"));
        assert!(REFUSE_FUNCTION.starts_with("electron_refuse("));
    }

    #[test]
    fn a_kept_answer_is_sent_once_per_browser() {
        let kept = Kept::new("<p>page</p>", "text/html; charset=utf-8");
        let first = kept.answer(&HeaderMap::new());
        assert_eq!(first.status(), StatusCode::OK);
        let mark = first.headers()[header::ETAG].clone();
        let mut again = HeaderMap::new();
        again.insert(header::IF_NONE_MATCH, mark);
        assert_eq!(kept.answer(&again).status(), StatusCode::NOT_MODIFIED);
        again.insert(header::IF_NONE_MATCH, Kept::new("<p>other</p>", "text/html; charset=utf-8").mark);
        assert_eq!(kept.answer(&again).status(), StatusCode::OK);
    }

    #[test]
    fn a_kept_answer_is_sent_compressed_to_a_caller_that_accepts_it() {
        use std::io::Read;
        let page = "<p>the same words again and again</p>".repeat(200);
        let kept = Kept::new(page.clone(), "text/html; charset=utf-8");
        let compressed = kept.compressed.clone().expect("a long page compresses");
        assert!(compressed.len() * 10 < page.len());
        let mut read = String::new();
        flate2::read::GzDecoder::new(&compressed[..]).read_to_string(&mut read).unwrap();
        assert_eq!(read, page);
        let mut accepts = HeaderMap::new();
        accepts.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("br;q=1.0, gzip;q=0.8"));
        assert_eq!(kept.answer(&accepts).headers().get(header::CONTENT_ENCODING), Some(&HeaderValue::from_static("gzip")));
        assert_eq!(kept.answer(&HeaderMap::new()).headers().get(header::CONTENT_ENCODING), None);
        // too small to gain: kept as is
        assert!(Kept::new("ok", "text/plain").compressed.is_none());
    }

    // same thread, one after another: each reads back intact; incompressible is not compressed
    #[test]
    fn an_answer_is_compressed_and_read_back_as_it_was() {
        use std::io::Read;
        for size in [COMPRESS_BYTES_MIN, 5_000, 300_000, 2_000] {
            let row = r#"{"id": 1, "title": "row"} "#;
            let body: String = row.chars().cycle().take(size).collect();
            let gzip = compressed(body.as_bytes()).expect("text that repeats compresses");
            let mut read = String::new();
            flate2::read::GzDecoder::new(&gzip[..]).read_to_string(&mut read).unwrap();
            assert!(read == body && gzip.len() < body.len() / 5, "{size}");
        }
        assert!(compressed(&[b'a'; COMPRESS_BYTES_MIN - 1]).is_none());
        let mut state = 1u32;
        let noise: Vec<u8> = (0..50_000).map(|_| { state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); state.to_be_bytes()[0] }).collect();
        assert!(compressed(&noise).is_none());
    }

}
