// The one shape of every answer: {"status": 1, "message": ...} when it worked,
// {"status": 0, "message": ...} when it did not, with the HTTP code saying why.

use axum::http::StatusCode;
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
