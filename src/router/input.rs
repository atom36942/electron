// What a route takes, written once beside the route in `router/mod.rs`. The same declaration checks
// the request (`read`) and feeds the API list (`openapi.rs`), so the two cannot differ.

use axum::http::StatusCode;
use serde_json::{Map, Value};

use crate::router::response::Failure;

pub struct Input {
    // the body is a file of this media type (`text/csv`), not JSON: the API page offers to pick one
    pub file: Option<&'static str>,
    pub path: &'static [Field],
    // what the query string may hold; a route that reads rows checks it in `read.rs`
    pub query: &'static [Field],
    pub body: Option<Body>,
    // true: the route itself reads a token from the Authorization header (the refresh token)
    pub is_bearer: bool,
}

// A JSON body. `is_open`: it may hold more keys than the ones listed.
pub struct Body {
    pub field: &'static [Field],
    pub is_open: bool,
}

#[derive(Clone, Copy)]
pub struct Field {
    pub name: &'static str,
    pub kind: Kind,
    pub is_required: bool,
    // what the route uses when the field is not sent: shown by the API list
    pub default: Option<Unsent>,
    // the only values it takes, where they are a fixed few: the API list shows them as a choice.
    // Empty: any value of its kind. (The route itself refuses another value.)
    pub options: &'static [&'static str],
}

// What a route uses for a field that is not sent, written as it would be sent: a fixed text, or a
// tunable constant's value, known once the settings are read (the API list is made after them).
#[derive(Clone, Copy)]
pub enum Unsent {
    Fixed(&'static str),
    Tuned(fn() -> String),
}

impl Unsent {
    pub fn text(self) -> String {
        match self {
            Unsent::Fixed(text) => text.to_string(),
            Unsent::Tuned(value) => value(),
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Text,
    Int,
    Number,
    Bool,
    List,
    // any JSON value
    Json,
}

impl Kind {
    // The kind of value a column of this datatype takes; a date or a time is sent as text.
    pub fn of(datatype: &str) -> Kind {
        match datatype {
            "smallint" | "integer" | "bigint" => Kind::Int,
            "numeric" | "double precision" => Kind::Number,
            "boolean" => Kind::Bool,
            "jsonb" => Kind::Json,
            array if array.ends_with("[]") => Kind::List,
            _ => Kind::Text,
        }
    }

    pub fn accepts(self, value: &Value) -> bool {
        match self {
            Kind::Text => value.is_string(),
            Kind::Int => value.is_i64(),
            Kind::Number => value.is_number(),
            Kind::Bool => value.is_boolean(),
            Kind::List => value.is_array(),
            Kind::Json => true,
        }
    }

    pub fn words(self) -> &'static str {
        match self {
            Kind::Text => "text",
            Kind::Int => "a whole number",
            Kind::Number => "a number",
            Kind::Bool => "true or false",
            Kind::List => "a list",
            Kind::Json => "JSON",
        }
    }
}

pub const NONE: Input = Input { file: None, path: &[], body: None, query: &[], is_bearer: false };

// A body that passed the check. A value is asked for by the name it was declared with.
pub struct Values(Map<String, Value>);

impl Input {
    // The body as declared: a JSON object, no key that is not declared, every required key
    // there, every value of its kind. A key that is not required may be left out or null. A text
    // is never empty or only spaces (nothing is said with null), and nothing holds \u0000.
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
                Some(Value::String(text)) if field.kind == Kind::Text && text.trim().is_empty() => problems.push(format!("'{}' cannot be empty or only spaces", field.name)),
                Some(value) if field.kind.accepts(value) => {}
                Some(_) => problems.push(format!("'{}' must be {}", field.name, field.kind.words())),
            }
        }
        if given.iter().any(|(key, value)| key.contains('\0') || has_nul(value)) {
            problems.push("the body has a character that cannot be stored (\\u0000)".to_string());
        }
        if problems.is_empty() { Ok(Values(given)) } else { Err(refuse(problems.join("; "))) }
    }
}

// The one character Postgres stores in no text: found anywhere in a value, however deep.
fn has_nul(value: &Value) -> bool {
    match value {
        Value::String(text) => text.contains('\0'),
        Value::Array(items) => items.iter().any(has_nul),
        Value::Object(object) => object.iter().any(|(key, value)| key.contains('\0') || has_nul(value)),
        _ => false,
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

    // A required list: there, because `read` checked it.
    pub fn list(&self, name: &str) -> &[Value] {
        self.0.get(name).and_then(Value::as_array).map_or(&[], Vec::as_slice)
    }

    // What the body gave, key by key as it was sent (a key left out is not there; one sent as
    // null is), without the key that only says which row.
    pub fn object(mut self, without: &str) -> Map<String, Value> {
        self.0.remove(without);
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TAKES: Input = Input {
        file: None,
        path: &[],
        query: &[],
        body: Some(Body { field: &[Field { name: "username", kind: Kind::Text, is_required: true, default: None, options: &[] }, Field { name: "role", kind: Kind::Int, is_required: true, default: None, options: &[] }, Field { name: "name", kind: Kind::Text, is_required: false, default: None, options: &[] }], is_open: false }),
        is_bearer: false,
    };

    const PGWEB_LIKE: Input = Input { file: None, path: &[], query: &[], body: Some(Body { field: &[Field { name: "action", kind: Kind::Text, is_required: true, default: None, options: &[] }], is_open: true }), is_bearer: false };

    fn refused(body: &str) -> String {
        TAKES.read(body).err().expect("the body is refused").1
    }

    #[test]
    fn a_body_is_read_as_declared() {
        let values = TAKES.read(r#"{"username": "ravi", "role": 2, "name": null}"#).ok().expect("the body is accepted");
        assert_eq!((values.text("username"), values.int("role")), ("ravi", 2));
        assert_eq!(Value::Object(values.object("role")), serde_json::json!({"username": "ravi", "name": null}));
        let values = TAKES.read(r#"{"username": "ravi", "role": 2}"#).ok().expect("the body is accepted");
        assert_eq!(Value::Object(values.object("username")), serde_json::json!({"role": 2}));
    }

    #[test]
    fn every_problem_of_a_body_is_named() {
        assert_eq!(refused("[1]"), "the body must be a JSON object");
        assert_eq!(refused("not json"), "the body must be a JSON object");
        assert_eq!(refused(r#"{"username": 5, "role": "2", "name": 1, "extra": true}"#), "'extra' is not accepted; 'username' must be text; 'role' must be a whole number; 'name' must be text");
        assert_eq!(refused(r#"{"username": null, "role": 2.5}"#), "'username' is required; 'role' must be a whole number");
        assert_eq!(refused(r#"{"username": "", "role": 2, "name": "   "}"#), "'username' cannot be empty or only spaces; 'name' cannot be empty or only spaces");
        assert_eq!(refused(r#"{"username": "ra\u0000vi", "role": 2}"#), "the body has a character that cannot be stored (\\u0000)");
        assert_eq!(PGWEB_LIKE.read(r#"{"action": "run", "more": {"deep": ["a\u0000"]}}"#).err().unwrap().1, "the body has a character that cannot be stored (\\u0000)");
    }

    #[test]
    fn each_kind_takes_its_own_values() {
        const FIELDS: [Field; 5] = [Field { name: "a", kind: Kind::Number, is_required: false, default: None, options: &[] }, Field { name: "b", kind: Kind::Bool, is_required: false, default: None, options: &[] }, Field { name: "c", kind: Kind::List, is_required: false, default: None, options: &[] }, Field { name: "d", kind: Kind::Json, is_required: false, default: None, options: &[] }, Field { name: "e", kind: Kind::Int, is_required: false, default: None, options: &[] }];
        let takes = Input { file: None, path: &[], body: Some(Body { field: &FIELDS, is_open: false }), query: &[], is_bearer: false };
        assert!(takes.read(r#"{"a": 1.5, "b": true, "c": [1, 2], "d": {"x": 1}, "e": 3}"#).is_ok());
        assert_eq!(takes.read(r#"{"a": "1.5", "b": 1, "c": "x", "d": "anything", "e": 1.5}"#).err().unwrap().1, "'a' must be a number; 'b' must be true or false; 'c' must be a list; 'e' must be a whole number");
        assert!([("smallint", Kind::Int), ("numeric", Kind::Number), ("boolean", Kind::Bool), ("jsonb", Kind::Json), ("integer[]", Kind::List), ("timestamptz", Kind::Text), ("text", Kind::Text)].iter().all(|(datatype, kind)| Kind::of(datatype) == *kind));
    }
}
