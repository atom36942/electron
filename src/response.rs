// The one shape of every answer: {"status": 1, "message": ...} when it worked,
// {"status": 0, "message": ...} when it did not, with the HTTP code saying why.

use axum::body::Bytes;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;

use crate::constant::{RESPONSE_STATUS_FAILURE, RESPONSE_STATUS_OK};

#[derive(serde::Serialize)]
struct Body<Message> {
    status: u8,
    message: Message,
}

// What a route returns: `Ok(ok(...))`, or a `Failure` (also through `?`).
pub type Answer = Result<Response, Failure>;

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
// list. It is made once, and a browser that already holds it is told so (304) and gets no body.
pub struct Kept {
    body: Bytes,
    content_type: HeaderValue,
    mark: HeaderValue,
}

impl Kept {
    pub fn new(body: impl Into<Bytes>, content_type: &'static str) -> Kept {
        let body = body.into();
        // the mark changes whenever the body does: its length and a sum over its bytes
        let sum = body.iter().fold(0xcbf2_9ce4_8422_2325_u64, |sum, byte| (sum ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3));
        let mark = HeaderValue::from_str(&format!("\"{:x}-{sum:x}\"", body.len())).expect("a mark is plain text");
        Kept { body, content_type: HeaderValue::from_static(content_type), mark }
    }

    pub fn answer(&self, request: &HeaderMap) -> Response {
        let head = [(header::ETAG, self.mark.clone()), (header::CACHE_CONTROL, HeaderValue::from_static("no-cache"))];
        if request.get(header::IF_NONE_MATCH) == Some(&self.mark) {
            return (StatusCode::NOT_MODIFIED, head).into_response();
        }
        (head, [(header::CONTENT_TYPE, self.content_type.clone())], self.body.clone()).into_response()
    }
}

pub struct Failure(pub StatusCode, pub String);

impl Failure {
    pub fn new(code: StatusCode, message: impl Into<String>) -> Failure {
        Failure(code, message.into())
    }
}

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        (self.0, Json(Body { status: RESPONSE_STATUS_FAILURE, message: self.1 })).into_response()
    }
}

// A path no route has, or a route that is switched off.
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
}
