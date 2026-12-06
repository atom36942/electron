// The one shape of every answer: {"status": 1, "message": ...} when it worked,
// {"status": 0, "message": ...} when it did not, with the HTTP code saying why.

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

// The same answer when the message is already JSON, as bytes: it is sent without being read again.
pub fn ok_raw(message: Vec<u8>) -> Response {
    let mut body = Vec::with_capacity(message.len() + 32);
    body.extend_from_slice(b"{\"status\":1,\"message\":");
    body.extend_from_slice(&message);
    body.push(b'}');
    ([(header::CONTENT_TYPE, "application/json")], body).into_response()
}

// An answer that is the same for every caller until the server starts again: a page, the API
// list. It is made once, compressed once, and a browser that already holds it is told so (304)
// and gets no body.
#[derive(Clone)]
pub struct Kept {
    body: Bytes,
    // the same body compressed, kept only when that is smaller; sent to a caller that accepts it
    compressed: Option<Bytes>,
    content_type: HeaderValue,
    mark: HeaderValue,
}

impl Kept {
    // What it takes in memory: the body, and the compressed one where kept.
    pub fn bytes(&self) -> usize {
        self.body.len() + self.compressed.as_ref().map_or(0, Bytes::len)
    }

    pub fn new(body: impl Into<Bytes>, content_type: &'static str) -> Kept {
        let body = body.into();
        // the mark changes whenever the body does: its length and a sum over its bytes
        let sum = body.iter().fold(0xcbf2_9ce4_8422_2325_u64, |sum, byte| (sum ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3));
        let mark = HeaderValue::from_str(&format!("\"{:x}-{sum:x}\"", body.len())).expect("a mark is plain text");
        let compressed = compress(&body).filter(|compressed| compressed.len() < body.len());
        Kept { body, compressed, content_type: HeaderValue::from_static(content_type), mark }
    }

    pub fn answer(&self, request: &HeaderMap) -> Response {
        // the answer depends on what the caller accepts, which anything storing it must know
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

// The caller says it reads a gzip body.
pub fn accepts_gzip(request: &HeaderMap) -> bool {
    request.get(header::ACCEPT_ENCODING).and_then(|value| value.to_str().ok()).is_some_and(|value| value.split(',').any(|part| part.trim().split(';').next() == Some(COMPRESSION)))
}

// A body of COMPRESS_BYTES_MIN or more compressed for one answer, where that makes it smaller:
// quickly, since it is done as the answer is made. What compresses is built once per thread and
// used again for every answer: building it costs more than compressing a small answer does.
pub fn compressed(body: &[u8]) -> Option<Bytes> {
    use flate2::{Compress, Compression, Crc, FlushCompress, Status};
    thread_local! {
        static DEFLATE: std::cell::RefCell<Compress> = std::cell::RefCell::new(Compress::new(Compression::fast(), false));
    }
    if body.len() < COMPRESS_BYTES_MIN {
        return None;
    }
    // gzip is its head, the body deflated, then the body's checksum and its length
    let mut gzip = Vec::with_capacity(body.len() / 3 + GZIP_HEAD.len() + GZIP_TAIL_BYTES);
    gzip.extend_from_slice(&GZIP_HEAD);
    DEFLATE.with_borrow_mut(|deflate| {
        deflate.reset();
        loop {
            let read = usize::try_from(deflate.total_in()).ok()?;
            if deflate.compress_vec(&body[read..], &mut gzip, FlushCompress::Finish).ok()? == Status::StreamEnd {
                return Some(());
            }
            // no smaller than the body itself: it is sent as it is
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

// The head of every gzip body: its two marks, deflate, no flags, no time, no hint, any system.
const GZIP_HEAD: [u8; 10] = [0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff];
const GZIP_TAIL_BYTES: usize = 8;

// Done once per kept answer at startup, so the strongest level costs nothing per request.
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

    // 400: what the caller sent cannot be used, said in the words given.
    pub(crate) fn bad_request(message: impl Into<String>) -> Failure {
        Failure(StatusCode::BAD_REQUEST, message.into())
    }

    // 503: Postgres did not answer. Why is printed with whose work it was (`context`), never sent.
    pub(crate) fn unreachable(context: &str, error: impl std::fmt::Display) -> Failure {
        eprintln!("electron: {context}: {error}");
        Failure(StatusCode::SERVICE_UNAVAILABLE, "postgres cannot be reached".to_string())
    }

    // 500: the server's own fault. What explains it is printed where it happened, never sent.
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

// The message of a failure, kept beside its answer so the log can write it without reading the body.
#[derive(Clone)]
pub struct FailureMessage(pub String);

// What a refusal of a write says on a server that only reads (`config_is_read_only`): one message,
// whichever route was asked and whether Electron or Postgres refused it.
pub fn read_only() -> Failure {
    Failure::new(StatusCode::FORBIDDEN, "nothing is written here (config_is_read_only)")
}

// A statement Postgres itself stopped: it ran past its time, or waited too long for a lock
// another change holds. Said plainly, so the caller knows to narrow the request or try again.
pub fn stopped(error: &tokio_postgres::Error) -> Option<Failure> {
    use tokio_postgres::error::SqlState;
    match error.code() {
        Some(code) if code == &SqlState::QUERY_CANCELED => Some(Failure::new(StatusCode::GATEWAY_TIMEOUT, "the database took too long and the statement was stopped: narrow the request")),
        Some(code) if code == &SqlState::LOCK_NOT_AVAILABLE => Some(Failure::new(StatusCode::SERVICE_UNAVAILABLE, "the rows are locked by another change: try again")),
        _ => None,
    }
}

// What Postgres refused, as every route answers it: Electron's own routes, a project's route in
// SQL and a query of its code (`Failure::postgres`) alike. What the caller sent or a rule of the
// schema refused is the caller's to correct: a rule that has a name is said by it, anything else
// in Postgres's words.
//   409  a unique rule (`already exists: <rule>`), an exclusion rule (`conflicts with another
//        row: <rule>`), a row other rows still belong to, a change made at the same moment
//   400  a check (`check failed: <rule>`), a null (`'<column>' cannot be null`), a parent that
//        is not there (`no such parent row: <rule>`); and Postgres's own words for any other
//        refusal of the classes REFUSED_CLASS: a value that is not its datatype, a rule of a
//        table, a trigger's or a statement's own RAISE, a row too large for an index
//   403  a write on a server that only reads
//   400, 403, 404, 409  a statement's own refusal, with its own words (`electron_refuse`)
//   504, 503  a statement stopped, rows locked, Postgres out of reach
// Anything else is the server's or the schema's fault, not the caller's: printed whole
// (`context`: whose work it was) and answered 500 without its words.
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

// A statement refuses with a status and words of its own by calling the function Electron makes
// in every database, `electron_refuse(404, 'task not found')` (`refuse_function`; `postgres/apply.rs`
// makes it beside the guards). It raises with a state of Electron's own, REFUSE_CLASS and the
// status, which `refused` answers as that status with the statement's words: so it holds for a
// route in SQL, for a function's statement (`Failure::postgres`) and for a trigger alike. Only
// the statuses of REFUSE_STATUS can be chosen. Any other, or no words, is the statement's
// mistake: raised under REFUSE_CLASS with no status, which is no state `chosen` knows, so it is
// printed and answered 500 like any fault of the schema. No 5xx can be chosen, and the words are
// the statement author's own.
pub const REFUSE_FUNCTION: &str = "electron_refuse(integer, text)";
const REFUSE_CLASS: &str = "EL";
const REFUSE_STATUS: [u16; 4] = [400, 403, 404, 409];

// The SQL that makes the function, run at every start that applies the schema.
pub fn refuse_function() -> String {
    let status = REFUSE_STATUS.map(|status| status.to_string()).join(", ");
    format!(
        "CREATE OR REPLACE FUNCTION electron_refuse(code integer, message text) RETURNS boolean LANGUAGE plpgsql AS $$ BEGIN \
         IF code IN ({status}) AND message IS NOT NULL THEN RAISE EXCEPTION USING ERRCODE = '{REFUSE_CLASS}' || code, MESSAGE = message; END IF; \
         RAISE EXCEPTION USING ERRCODE = '{REFUSE_CLASS}000', MESSAGE = format('electron_refuse(%s, %L): the code is one of {status}, and the message is not null', coalesce(code::text, 'null'), message); END $$;"
    )
}

// The status a state of Postgres names, when it is one a statement chose with `electron_refuse`.
fn chosen(state: &str) -> Option<StatusCode> {
    let status = state.strip_prefix(REFUSE_CLASS)?.parse::<u16>().ok().filter(|status| REFUSE_STATUS.contains(status))?;
    StatusCode::from_u16(status).ok()
}

// The SQLSTATE classes whose refusal is the caller's or the schema's doing, answered 400 in
// Postgres's words: 22 a value (not its datatype, out of range, too long), 23 a rule of a table,
// P0 a RAISE of a trigger or of the statement itself, 44 a view's check, 54 a limit of Postgres a
// value passed (a row too large for its index). And the class of two changes that met: 40.
const REFUSED_CLASS: [&str; 5] = ["22", "23", "P0", "44", "54"];
const CHANGED_CLASS: &str = "40";
// how Postgres starts its words when a row names a parent that is not there (the other foreign
// key refusal is a parent removed while rows still belong to it)
const FOREIGN_KEY_CHILD: &str = "insert or update";

// A route the server has, whose `api.json` entry has `is_active` false: said so, since "not
// found" sends whoever set it up looking for a wrong path.
pub fn route_off() -> Failure {
    Failure::new(StatusCode::NOT_FOUND, "route is switched off")
}

// A path no route has.
pub fn route_not_found() -> Failure {
    Failure::new(StatusCode::NOT_FOUND, "route not found")
}

// A path a route has, called with another method.
pub fn method_not_allowed() -> Failure {
    Failure::new(StatusCode::METHOD_NOT_ALLOWED, "method not allowed")
}

#[cfg(test)]
mod tests {
    use super::*;

    // A statement chooses its refusal among four statuses, and nothing else: no state names a
    // 5xx, a 2xx or a status the function does not raise, and no state of Postgres's own is one.
    #[test]
    fn a_statement_refuses_with_one_of_four_statuses() {
        assert_eq!([chosen("EL400"), chosen("EL403"), chosen("EL404"), chosen("EL409")], [Some(StatusCode::BAD_REQUEST), Some(StatusCode::FORBIDDEN), Some(StatusCode::NOT_FOUND), Some(StatusCode::CONFLICT)]);
        for state in ["EL000", "EL500", "EL503", "EL200", "EL401", "EL40", "EL4040", "EL", "P0001", "23505", "22003", "el404", "XX404"] {
            assert_eq!(chosen(state), None, "{state}");
        }
        // the class is no class whose words `refused` passes on as a 400
        assert!(!REFUSED_CLASS.contains(&REFUSE_CLASS) && REFUSE_CLASS != CHANGED_CLASS);
        // the function raises exactly the states read here, and its mistake under one that is none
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
        // another body has another mark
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
        // only a caller that says it accepts gzip gets it
        let mut accepts = HeaderMap::new();
        accepts.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("br;q=1.0, gzip;q=0.8"));
        assert_eq!(kept.answer(&accepts).headers().get(header::CONTENT_ENCODING), Some(&HeaderValue::from_static("gzip")));
        assert_eq!(kept.answer(&HeaderMap::new()).headers().get(header::CONTENT_ENCODING), None);
        // something too small to gain from it is kept as it is
        assert!(Kept::new("ok", "text/plain").compressed.is_none());
    }

    // One answer after another on the same thread: each is read back as it was, and what does not get smaller is not compressed.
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
        // bytes with no pattern do not get smaller
        let mut state = 1u32;
        let noise: Vec<u8> = (0..50_000).map(|_| { state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); state.to_be_bytes()[0] }).collect();
        assert!(compressed(&noise).is_none());
    }

}
