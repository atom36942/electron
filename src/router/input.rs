// Route inputs: each `api.json` entry's `input` (datatype, required, place: path/query/body). `Input::read` checks every
// request against it and `openapi.rs` lists the same declaration, so they can't differ.

use axum::body::Bytes;
use serde_json::{Map, Value};

use crate::router::response::Failure;

// A file is the raw body.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Place {
    Path,
    Query,
    Body,
    File,
}

pub struct Taken {
    pub name: String,
    pub datatype: String,
    pub is_required: bool,
    pub place: Place,
}

// None (GET/DELETE), JSON object (POST/PUT), or file bytes (file input).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Body {
    None,
    Json,
    File,
}

pub struct Input {
    pub taken: Vec<Taken>,
    pub body: Body,
    // input `*`: undeclared body keys passed to the function as sent
    pub is_open: bool,
    // query string not the route's (a page's own, a file's version mark)
    pub is_query_open: bool,
}

// Checked value as JSON of its datatype. `written`: caller's own text for non-text values (path/query, body number or JSON),
// sent to the statement so no `numeric` digit is lost.
#[derive(Clone)]
pub struct Given {
    pub value: Value,
    pub written: Option<String>,
}

// Unchecked: path/query text, or body JSON with its source text.
enum Came<'a> {
    Text(String),
    Json(Value, &'a str),
}

// Body keys with raw values; a duplicate key keeps first position and last value, like a whole-object parse. Found by a map: a
// body of many keys costs its length, never its square.
struct Written<'a>(Vec<(String, &'a serde_json::value::RawValue)>);

impl<'de: 'a, 'a> serde::Deserialize<'de> for Written<'a> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Written<'a>, D::Error> {
        struct Reader<'a>(std::marker::PhantomData<&'a ()>);

        impl<'de: 'a, 'a> serde::de::Visitor<'de> for Reader<'a> {
            type Value = Written<'a>;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("a JSON object")
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut object: A) -> Result<Written<'a>, A::Error> {
                let mut held: Vec<(String, &'a serde_json::value::RawValue)> = Vec::new();
                let mut position: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
                while let Some((key, value)) = object.next_entry::<String, &'de serde_json::value::RawValue>()? {
                    match position.get(&key) {
                        Some(&at) => held[at].1 = value,
                        None => {
                            position.insert(key.clone(), held.len());
                            held.push((key, value));
                        }
                    }
                }
                Ok(Written(held))
            }
        }

        deserializer.deserialize_map(Reader(std::marker::PhantomData))
    }
}

// Declared values in input order (None if unsent), open-body extras, the file.
pub struct Sent {
    pub value: Vec<Option<Given>>,
    pub rest: Map<String, Value>,
    pub file: Option<Bytes>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Text,
    Int,
    Number,
    Bool,
    List,
    Json,
}

impl Kind {
    // date/time sent as text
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

// Kind right, also within datatype: integer in range, list items of its kind.
fn fits(datatype: &str, value: &Value) -> bool {
    match datatype {
        "smallint" => value.as_i64().is_some_and(|number| i16::try_from(number).is_ok()),
        "integer" => value.as_i64().is_some_and(|number| i32::try_from(number).is_ok()),
        "integer[]" => value.as_array().is_some_and(|items| items.iter().all(|item| item.as_i64().is_some_and(|number| i32::try_from(number).is_ok()))),
        "bigint[]" => value.as_array().is_some_and(|items| items.iter().all(Value::is_i64)),
        "text[]" => value.as_array().is_some_and(|items| items.iter().all(Value::is_string)),
        _ => true,
    }
}

// blank text (empty/spaces), from a body, a path or a query string, is refused: null (not sent) says nothing
fn blank(taken: &Taken, value: &Value) -> Option<String> {
    match value {
        Value::String(text) if Kind::of(&taken.datatype) == Kind::Text && text.trim().is_empty() => Some(format!("'{}' cannot be empty or only spaces", taken.name)),
        _ => None,
    }
}

// The one wording for a bad JSON value, route input and table column alike: blank text, wrong kind, out of datatype
// (`fits`; any other datatype's limits are Postgres's).
fn problem(taken: &Taken, value: &Value) -> Option<String> {
    let kind = Kind::of(&taken.datatype);
    if !kind.accepts(value) {
        return Some(format!("'{}' must be {}", taken.name, kind.words()));
    }
    if !fits(&taken.datatype, value) {
        return Some(format!("'{}' must be {} ({})", taken.name, kind.words(), taken.datatype));
    }
    blank(taken, value)
}

// Path/query text to its datatype: text as is, else parsed as JSON (`5`, `true`, `["a","b"]`), source kept.
fn typed(taken: &Taken, text: String) -> Result<Given, String> {
    let kind = Kind::of(&taken.datatype);
    if kind == Kind::Text {
        let value = Value::String(text);
        return match blank(taken, &value) {
            Some(wrong) => Err(wrong),
            None => Ok(Given { value, written: None }),
        };
    }
    let Ok(value) = serde_json::from_str::<Value>(&text) else { return Err(format!("'{}' must be {}", taken.name, kind.words())) };
    match problem(taken, &value) {
        Some(wrong) => Err(wrong),
        None => Ok(Given { value, written: Some(text) }),
    }
}

// NUL: Postgres stores it in no text; checked at any depth
fn has_nul(value: &Value) -> bool {
    match value {
        Value::String(text) => text.contains('\0'),
        Value::Array(items) => items.iter().any(has_nul),
        Value::Object(object) => object.iter().any(|(key, value)| key.contains('\0') || has_nul(value)),
        _ => false,
    }
}

impl Input {
    pub fn has_path(&self) -> bool {
        self.taken.iter().any(|taken| taken.place == Place::Path)
    }

    pub fn reads_query(&self) -> bool {
        !self.is_query_open || self.taken.iter().any(|taken| taken.place == Place::Query)
    }

    // Reads path, query, body (JSON or file) per the declared input, every route. Errors, one wording: key not taken there,
    // sent twice, required missing, wrong datatype. Null = not sent. Text never blank, no \u0000 anywhere.
    // Values handed are of their datatype whether a function reads them or a statement gets them as text.
    pub fn read(&self, path: Vec<(String, String)>, pairs: Vec<(String, String)>, body: Bytes) -> Result<Sent, Failure> {
        let at = |name: &str, place: Place| self.taken.iter().position(|taken| taken.place == place && taken.name == name);
        let mut came: Vec<Option<Came>> = self.taken.iter().map(|_| None).collect();
        // each once, in the order found
        let mut problems: Vec<String> = Vec::new();
        let mut said: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut say = |problems: &mut Vec<String>, problem: String| {
            if said.insert(problem.clone()) {
                problems.push(problem);
            }
        };
        for (name, text) in path {
            if let Some(position) = at(&name, Place::Path) {
                came[position] = Some(Came::Text(text));
            }
        }
        for (name, text) in pairs {
            match at(&name, Place::Query) {
                Some(position) if came[position].is_some() => say(&mut problems, format!("'{name}' is sent twice")),
                Some(position) => came[position] = Some(Came::Text(text)),
                None if self.is_query_open => {}
                None => say(&mut problems, format!("'{name}' is not accepted")),
            }
        }
        let (mut rest, mut file, mut is_nul_held) = (Map::new(), None, false);
        match self.body {
            Body::None => {}
            Body::File => file = Some(body).filter(|bytes| !bytes.is_empty()),
            Body::Json => {
                // no body = empty
                let not_object = || Failure::bad_request("the body must be a JSON object".to_string());
                let given = if body.iter().all(u8::is_ascii_whitespace) { Vec::new() } else { serde_json::from_slice::<Written>(&body).map_err(|_| not_object())?.0 };
                for (name, written) in given {
                    let sent = serde_json::from_str::<Value>(written.get()).map_err(|_| not_object())?;
                    is_nul_held |= name.contains('\0') || has_nul(&sent);
                    match at(&name, Place::Body) {
                        Some(position) if !sent.is_null() => came[position] = Some(Came::Json(sent, written.get())),
                        Some(_) => {}
                        None if self.is_open => drop(rest.insert(name, sent)),
                        None => say(&mut problems, format!("'{name}' is not accepted")),
                    }
                }
            }
        }
        let mut value: Vec<Option<Given>> = Vec::with_capacity(self.taken.len());
        for (taken, came) in self.taken.iter().zip(came) {
            let checked = match came {
                None if taken.is_required && (taken.place != Place::File || file.is_none()) => Err(format!("'{}' is required", taken.name)),
                None => Ok(None),
                Some(Came::Json(sent, written)) => match problem(taken, &sent) {
                    Some(wrong) => Err(wrong),
                    // number/JSON keep caller's text: parsing a long number loses digits
                    None => Ok(Some(Given { written: matches!(Kind::of(&taken.datatype), Kind::Number | Kind::Json).then(|| written.to_string()), value: sent })),
                },
                Some(Came::Text(text)) => typed(taken, text).map(Some),
            };
            match checked {
                Ok(given) => value.push(given),
                Err(wrong) => {
                    problems.push(wrong);
                    value.push(None);
                }
            }
        }
        if is_nul_held {
            problems.push("the body has a character that cannot be stored (\\u0000)".to_string());
        }
        if problems.is_empty() { Ok(Sent { value, rest, file }) } else { Err(Failure::bad_request(problems.join("; "))) }
    }
}

// Checks a JSON object against fields known only after files load (table columns, `users` columns a route changes),
// same refusals and wording as `Input::read`. Non-required may be null.
pub fn check(field: &[Taken], given: &Map<String, Value>) -> Result<(), Failure> {
    let mut problems: Vec<String> = given.keys().filter(|key| !field.iter().any(|taken| taken.name == **key)).map(|key| format!("'{key}' is not accepted")).collect();
    for taken in field {
        match given.get(&taken.name) {
            None | Some(Value::Null) if taken.is_required => problems.push(format!("'{}' is required", taken.name)),
            None | Some(Value::Null) => {}
            Some(value) => problems.extend(problem(taken, value)),
        }
    }
    if problems.is_empty() { Ok(()) } else { Err(Failure::bad_request(problems.join("; "))) }
}

#[cfg(test)]
pub fn taken(name: &str, datatype: &str, is_required: bool, place: Place) -> Taken {
    Taken { name: name.to_string(), datatype: datatype.to_string(), is_required, place }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(taken: Vec<Taken>, body: Body) -> Input {
        Input { taken, body, is_open: false, is_query_open: false }
    }

    fn login() -> Input {
        input(vec![taken("username", "text", true, Place::Body), taken("role", "smallint", true, Place::Body), taken("name", "text", false, Place::Body)], Body::Json)
    }

    fn pairs(given: &[(&str, &str)]) -> Vec<(String, String)> {
        given.iter().map(|(name, value)| (name.to_string(), value.to_string())).collect()
    }

    fn body(text: &str) -> Bytes {
        Bytes::from(text.to_string())
    }

    fn refused(input: &Input, query: &[(&str, &str)], text: &str) -> String {
        input.read(Vec::new(), pairs(query), body(text)).err().expect("the request is refused").1
    }

    fn json(sent: &Sent) -> Vec<Option<Value>> {
        sent.value.iter().map(|given| given.as_ref().map(|given| given.value.clone())).collect()
    }

    #[test]
    fn a_request_is_read_as_declared() {
        let sent = login().read(Vec::new(), Vec::new(), body(r#"{"username": "ravi", "role": 2, "name": null}"#)).ok().expect("the body is accepted");
        // null = not sent
        assert_eq!(json(&sent), [Some(serde_json::json!("ravi")), Some(serde_json::json!(2)), None]);
        assert!(sent.rest.is_empty() && sent.file.is_none());
        // each from its place; unsent body = empty
        let mixed = input(vec![taken("id", "bigint", true, Place::Path), taken("owner", "text", false, Place::Query), taken("title", "text", false, Place::Body)], Body::Json);
        let sent = mixed.read(pairs(&[("id", "5")]), pairs(&[("owner", "created_by_id")]), body(r#"{"title": "x"}"#)).ok().unwrap();
        assert_eq!(json(&sent), [Some(serde_json::json!(5)), Some(serde_json::json!("created_by_id")), Some(serde_json::json!("x"))]);
        assert_eq!(json(&mixed.read(pairs(&[("id", "5")]), Vec::new(), body("  ")).ok().unwrap()), [Some(serde_json::json!(5)), None, None]);
        // taken only where declared
        assert_eq!(mixed.read(pairs(&[("id", "5")]), pairs(&[("title", "x")]), body(r#"{"owner": "x"}"#)).err().unwrap().1, "'title' is not accepted; 'owner' is not accepted");
        // GET reads no body
        let read = input(vec![taken("limit", "integer", false, Place::Query)], Body::None);
        assert_eq!(json(&read.read(Vec::new(), pairs(&[("limit", "5")]), body("not read")).ok().unwrap()), [Some(serde_json::json!(5))]);
    }

    #[test]
    fn every_problem_of_a_request_is_named() {
        let login = login();
        assert_eq!(refused(&login, &[], "[1]"), "the body must be a JSON object");
        assert_eq!(refused(&login, &[], "not json"), "the body must be a JSON object");
        assert_eq!(refused(&login, &[], r#"{"username": 5, "role": "2", "name": 1, "extra": true}"#), "'extra' is not accepted; 'username' must be text; 'role' must be a whole number; 'name' must be text");
        assert_eq!(refused(&login, &[], r#"{"username": null, "role": 2.5}"#), "'username' is required; 'role' must be a whole number");
        assert_eq!(refused(&login, &[], ""), "'username' is required; 'role' is required");
        assert_eq!(refused(&login, &[], r#"{"username": "", "role": 2, "name": "   "}"#), "'username' cannot be empty or only spaces; 'name' cannot be empty or only spaces");
        assert_eq!(refused(&login, &[], r#"{"username": "ra\u0000vi", "role": 2}"#), "the body has a character that cannot be stored (\\u0000)");
        // right kind, wrong datatype: error names the datatype
        assert_eq!(refused(&login, &[("page", "2"), ("page", "3")], r#"{"username": "ravi", "role": 40000}"#), "'page' is not accepted; 'role' must be a whole number (smallint)");
        let read = input(vec![taken("limit", "integer", false, Place::Query), taken("group", "text", true, Place::Query)], Body::None);
        assert_eq!(refused(&read, &[("limit", "2"), ("limit", "3"), ("limit", "4"), ("order", "id")], ""), "'limit' is sent twice; 'order' is not accepted; 'group' is required");
        assert_eq!(refused(&read, &[("limit", "many"), ("group", "")], ""), "'limit' must be a whole number; 'group' cannot be empty or only spaces");
    }

    // a key sent twice keeps its first place and its last value; a body of 200 000 keys (2 MB) is read in its length, not its
    // square (which took 22 s of one core), on a closed input naming each once and on an open one
    #[test]
    fn a_body_of_many_keys_is_read_at_once() {
        let sent = login().read(Vec::new(), Vec::new(), body(r#"{"username": "a", "role": 2, "username": "b"}"#)).ok().unwrap();
        assert_eq!(json(&sent)[0], Some(serde_json::json!("b")));
        let many = format!("{{{}}}", (0..200_000).map(|key| format!("\"{key}\":0")).collect::<Vec<_>>().join(","));
        let started = std::time::Instant::now();
        let refusal = refused(&login(), &[], &many);
        assert!(refusal.starts_with("'0' is not accepted; '1' is not accepted") && refusal.matches("is not accepted").count() == 200_000);
        let open = Input { is_open: true, ..input(Vec::new(), Body::Json) };
        assert_eq!(open.read(Vec::new(), Vec::new(), body(&many)).ok().unwrap().rest.len(), 200_000);
        assert!(started.elapsed() < std::time::Duration::from_secs(1), "{:?}", started.elapsed());
    }

    // open body keeps extras as sent (nulls too); open query not read
    #[test]
    fn an_open_body_keeps_its_other_keys() {
        let open = Input { is_open: true, ..input(vec![taken("id", "bigint", true, Place::Body)], Body::Json) };
        let sent = open.read(Vec::new(), Vec::new(), body(r#"{"name": null, "id": 5, "tags": ["a"]}"#)).ok().unwrap();
        assert_eq!((json(&sent), Value::Object(sent.rest)), (vec![Some(serde_json::json!(5))], serde_json::json!({"name": null, "tags": ["a"]})));
        assert_eq!(refused(&open, &[], r#"{"more": {"deep": ["a\u0000"]}}"#), "'id' is required; the body has a character that cannot be stored (\\u0000)");
        let page = Input { is_query_open: true, ..input(vec![taken("name", "text", true, Place::Path)], Body::None) };
        assert!(!page.reads_query() && page.has_path() && page.read(pairs(&[("name", "api")]), pairs(&[("task", "5"), ("task", "6")]), Bytes::new()).is_ok());
    }

    // file = body as sent; empty = none
    #[test]
    fn a_file_is_the_body() {
        let filed = input(vec![taken("file", "file", true, Place::File), taken("prefix", "text", false, Place::Query)], Body::File);
        let sent = filed.read(Vec::new(), pairs(&[("prefix", "a")]), body("a,b\n")).ok().unwrap();
        assert_eq!((sent.file.as_deref(), json(&sent)), (Some(&b"a,b\n"[..]), vec![None, Some(serde_json::json!("a"))]));
        assert_eq!(refused(&filed, &[("other", "1")], ""), "'other' is not accepted; 'file' is required");
    }

    // Values are of the declared datatype whether sent as JSON or text.
    #[test]
    fn a_value_is_of_its_datatype_on_every_route() {
        let value = |datatype: &str, text: &str| typed(&taken("x", datatype, false, Place::Query), text.to_string()).map(|given| given.value);
        assert_eq!(value("bigint", "5").unwrap(), serde_json::json!(5));
        assert_eq!(value("boolean", "true").unwrap(), serde_json::json!(true));
        assert_eq!(value("numeric", "1.5").unwrap(), serde_json::json!(1.5));
        assert_eq!(value("text", "5").unwrap(), serde_json::json!("5"));
        assert_eq!(value("date", "2026-01-31").unwrap(), serde_json::json!("2026-01-31"));
        assert_eq!(value("text[]", r#"["a","b"]"#).unwrap(), serde_json::json!(["a", "b"]));
        assert_eq!(value("jsonb", r#"{"a": 1}"#).unwrap(), serde_json::json!({"a": 1}));
        assert_eq!(value("bigint", "five").unwrap_err(), "'x' must be a whole number");
        assert_eq!(value("smallint", "40000").unwrap_err(), "'x' must be a whole number (smallint)");
        assert_eq!(value("integer[]", "[1, 3000000000]").unwrap_err(), "'x' must be a list (integer[])");
        assert_eq!(value("jsonb", "{not json").unwrap_err(), "'x' must be JSON");
        let sent = |datatype: &str, value: Value| problem(&taken("x", datatype, false, Place::Body), &value);
        assert_eq!(sent("integer[]", serde_json::json!([1, 2])), None);
        assert_eq!(sent("integer", serde_json::json!(1.5)).unwrap(), "'x' must be a whole number");
        assert_eq!(sent("boolean", serde_json::json!(1)).unwrap(), "'x' must be true or false");
        assert_eq!(sent("text", serde_json::json!(5)).unwrap(), "'x' must be text");
        assert_eq!(sent("text[]", serde_json::json!(["a", 1])).unwrap(), "'x' must be a list (text[])");
        // in a body a number as text is refused; blank text is refused wherever it comes from
        let mixed = input(vec![taken("type", "smallint", false, Place::Body), taken("title", "text", false, Place::Body), taken("code", "text", false, Place::Query)], Body::Json);
        assert_eq!(refused(&mixed, &[("code", "")], r#"{"type": "5", "title": 7}"#), "'type' must be a whole number; 'title' must be text; 'code' cannot be empty or only spaces");
        assert_eq!(refused(&mixed, &[("code", " ")], r#"{"title": " "}"#), "'title' cannot be empty or only spaces; 'code' cannot be empty or only spaces");
        assert!(mixed.read(Vec::new(), pairs(&[("code", "a")]), body(r#"{"type": 5}"#)).is_ok());
    }

    // Caller's text kept where parsing loses: number digits and JSON, from body and query alike.
    #[test]
    fn a_value_keeps_the_text_it_was_written_as() {
        const LONG: &str = "12345678901234567890.123456789012345678901234567890";
        let taking = input(vec![taken("price", "numeric", false, Place::Body), taken("rate", "numeric", false, Place::Query), taken("count", "bigint", false, Place::Body), taken("title", "text", false, Place::Body), taken("detail", "jsonb", false, Place::Body), taken("flag", "boolean", false, Place::Query), taken("code", "text", false, Place::Query), taken("tags", "text[]", false, Place::Body)], Body::Json);
        let sent = taking.read(Vec::new(), pairs(&[("rate", LONG), ("flag", "true"), ("code", "5")]), body(&format!(r#"{{"price": {LONG}, "count": 9007199254740993, "title": "x", "detail": {{"n": 1.10, "big": {LONG}}}, "tags": ["a"]}}"#))).ok().unwrap();
        let written: Vec<Option<&str>> = sent.value.iter().map(|given| given.as_ref().and_then(|given| given.written.as_deref())).collect();
        let detail = format!(r#"{{"n": 1.10, "big": {LONG}}}"#);
        assert_eq!(written, [Some(LONG), Some(LONG), None, None, Some(detail.as_str()), Some("true"), None, None]);
        // integer parsed exactly, so value suffices
        assert_eq!(json(&sent)[2], Some(serde_json::json!(9_007_199_254_740_993_i64)));
        // duplicate key: last value wins; non-object still refused
        let twice = taking.read(Vec::new(), Vec::new(), body(r#"{"price": 1.50, "title": "a", "price": 2.50}"#)).ok().unwrap();
        assert_eq!(twice.value[0].as_ref().and_then(|given| given.written.as_deref()), Some("2.50"));
        for wrong in ["[1]", "5", r#"{"price": 1} x"#, r#"{"price": }"#] {
            assert_eq!(refused(&taking, &[], wrong), "the body must be a JSON object", "{wrong}");
        }
    }

    #[test]
    fn an_object_is_checked_against_its_fields() {
        let field = [taken("id", "bigint", true, Place::Body), taken("a", "numeric", false, Place::Body), taken("b", "boolean", false, Place::Body), taken("c", "text[]", false, Place::Body), taken("d", "jsonb", false, Place::Body), taken("e", "smallint", false, Place::Body), taken("f", "text", false, Place::Body)];
        let checked = |text: &str| check(&field, serde_json::from_str::<Value>(text).unwrap().as_object().unwrap()).map_err(|failure| failure.1);
        // kind and range checked, as a route's input; non-required may be null
        assert_eq!(checked(r#"{"id": 1, "a": 1.5, "b": true, "c": ["x", "y"], "d": {"x": 1}, "e": 5, "f": null}"#), Ok(()));
        assert_eq!(checked(r#"{"id": 1, "c": [1, 2], "e": 40000}"#).unwrap_err(), "'c' must be a list (text[]); 'e' must be a whole number (smallint)");
        assert_eq!(checked(r#"{"a": "1.5", "b": 1, "c": "x", "d": "anything", "e": 1.5, "f": " ", "g": 1}"#).unwrap_err(), "'g' is not accepted; 'id' is required; 'a' must be a number; 'b' must be true or false; 'c' must be a list; 'e' must be a whole number; 'f' cannot be empty or only spaces");
        assert!([("smallint", Kind::Int), ("numeric", Kind::Number), ("boolean", Kind::Bool), ("jsonb", Kind::Json), ("integer[]", Kind::List), ("timestamptz", Kind::Text), ("text", Kind::Text)].iter().all(|(datatype, kind)| Kind::of(datatype) == *kind));
    }
}
