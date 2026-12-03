// What a route takes, written once beside the route in `router.rs`. The same declaration checks
// the request (`read`) and feeds the API list (`openapi.rs`), so the two cannot differ.

use axum::http::StatusCode;
use serde_json::{Map, Value};

use crate::response::Failure;

pub struct Input {
    pub path: &'static [Field],
    pub body: Option<Body>,
    // true: the route itself reads a token from the Authorization header (the refresh token)
    pub is_bearer: bool,
}

// A JSON body. `is_open`: it may hold more keys than the ones listed.
pub struct Body {
    pub field: &'static [Field],
    pub is_open: bool,
}

pub struct Field {
    pub name: &'static str,
    pub kind: Kind,
    pub is_required: bool,
    pub description: &'static str,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Text,
    Int,
}

pub const NONE: Input = Input { path: &[], body: None, is_bearer: false };

// A body that passed the check. A value is asked for by the name it was declared with.
pub struct Values(Map<String, Value>);

impl Input {
    // The body as declared: a JSON object, no key that is not declared, every required key
    // there, every value of its kind. A key that is not required may be left out or null.
    pub fn read(&self, body: &str) -> Result<Values, Failure> {
        let refuse = |message: String| Failure::new(StatusCode::BAD_REQUEST, message);
        let declared = self.body.as_ref().map_or(&[][..], |body| body.field);
        let is_open = self.body.as_ref().is_some_and(|body| body.is_open);
        let Ok(Value::Object(given)) = serde_json::from_str::<Value>(body) else { return Err(refuse("the body must be a JSON object".to_string())) };
        let mut problems = Vec::new();
        if !is_open {
            for key in given.keys().filter(|key| !declared.iter().any(|field| field.name == key.as_str())) {
                problems.push(format!("'{key}' is not accepted"));
            }
        }
        for field in declared {
            match given.get(field.name) {
                None | Some(Value::Null) if field.is_required => problems.push(format!("'{}' is required", field.name)),
                None | Some(Value::Null) => {}
                Some(Value::String(_)) if field.kind == Kind::Text => {}
                Some(Value::Number(number)) if field.kind == Kind::Int && number.is_i64() => {}
                Some(_) => problems.push(format!("'{}' must be {}", field.name, if field.kind == Kind::Text { "text" } else { "a whole number" })),
            }
        }
        if problems.is_empty() { Ok(Values(given)) } else { Err(refuse(problems.join("; "))) }
    }
}

impl Values {
    // A required text or number: there, because `read` checked it.
    pub fn text(&self, name: &str) -> &str {
        self.0.get(name).and_then(Value::as_str).unwrap_or_default()
    }

    pub fn int(&self, name: &str) -> i64 {
        self.0.get(name).and_then(Value::as_i64).unwrap_or_default()
    }

    // A text that is not required: `None` when the key was left out, `Some(None)` when it is null.
    pub fn text_given(&self, name: &str) -> Option<Option<&str>> {
        self.0.get(name).map(Value::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TAKES: Input = Input {
        path: &[],
        body: Some(Body { field: &[Field { name: "username", kind: Kind::Text, is_required: true, description: "" }, Field { name: "role", kind: Kind::Int, is_required: true, description: "" }, Field { name: "name", kind: Kind::Text, is_required: false, description: "" }], is_open: false }),
        is_bearer: false,
    };

    fn refused(body: &str) -> String {
        TAKES.read(body).err().expect("the body is refused").1
    }

    #[test]
    fn a_body_is_read_as_declared() {
        let values = TAKES.read(r#"{"username": "ravi", "role": 2, "name": null}"#).ok().expect("the body is accepted");
        assert_eq!((values.text("username"), values.int("role"), values.text_given("name")), ("ravi", 2, Some(None)));
        let values = TAKES.read(r#"{"username": "ravi", "role": 2}"#).ok().expect("the body is accepted");
        assert_eq!(values.text_given("name"), None);
    }

    #[test]
    fn every_problem_of_a_body_is_named() {
        assert_eq!(refused("[1]"), "the body must be a JSON object");
        assert_eq!(refused("not json"), "the body must be a JSON object");
        assert_eq!(refused(r#"{"username": 5, "role": "2", "name": 1, "extra": true}"#), "'extra' is not accepted; 'username' must be text; 'role' must be a whole number; 'name' must be text");
        assert_eq!(refused(r#"{"username": null, "role": 2.5}"#), "'username' is required; 'role' must be a whole number");
    }
}
