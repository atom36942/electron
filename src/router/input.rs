// What a route takes, and what a caller sent read as that. Every route, Electron's and a
// project's, declares its values in its entry of `api.json` (`input`: for each name its datatype,
// whether it must be sent, and where it is sent: the path, the query string or the body). The
// one function here (`Input::read`) reads every request against that, and the API list is made
// from the same declaration (`openapi.rs`), so the two cannot differ.

use axum::body::Bytes;
use axum::http::StatusCode;
use serde_json::{Map, Value};

use crate::router::response::Failure;

// Where a value of a route comes from. A file is the body itself, as sent.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Place {
    Path,
    Query,
    Body,
    File,
}

// One value a caller may send.
pub struct Taken {
    pub name: String,
    pub datatype: String,
    pub is_required: bool,
    pub place: Place,
}

// What a route reads its body as: nothing (a GET or DELETE route), a JSON object (a POST or PUT
// route), or a file's bytes (a route with a file input).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Body {
    None,
    Json,
    File,
}

// What a route takes, as its entry declares it.
pub struct Input {
    pub taken: Vec<Taken>,
    pub body: Body,
    // the JSON body may hold other keys than the ones named (the input `*`): they are handed to
    // the route's function as they were sent
    pub is_open: bool,
    // the query string is not the route's to read (a page's own, a file's version mark)
    pub is_query_open: bool,
}

// A value as it was sent, checked: the JSON value of its datatype, which a function is handed.
// `written` is the caller's own text of a value that is no text, where it says more than the
// value read from it: one of the path or the query string, and a number or JSON of a body. A
// statement is sent that text, so no digit of a `numeric` is lost on its way to Postgres.
pub struct Given {
    pub value: Value,
    pub written: Option<String>,
}

// A value before it is checked: text from the path or the query string, or JSON from a body
// with the text it was read from.
enum Came<'a> {
    Text(String),
    Json(Value, &'a str),
}

// The keys of a JSON body, each with its value as it was written. A key written twice keeps its
// first place and its last value, as a JSON object read whole does.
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
                while let Some((key, value)) = object.next_entry::<String, &'de serde_json::value::RawValue>()? {
                    match held.iter_mut().find(|(known, _)| *known == key) {
                        Some(slot) => slot.1 = value,
                        None => held.push((key, value)),
                    }
                }
                Ok(Written(held))
            }
        }

        deserializer.deserialize_map(Reader(std::marker::PhantomData))
    }
}

// What a request gave: the declared values in the order of the route's input (none where one was
// not sent), the other keys of an open body, and the file.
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

// A value of the right kind is also within its datatype: a whole number in its range, a list of
// values of its kind.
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

// A text of a body that is empty or only spaces: nothing is said with it (null says nothing).
fn blank(taken: &Taken, value: &Value) -> Option<String> {
    match value {
        Value::String(text) if Kind::of(&taken.datatype) == Kind::Text && text.trim().is_empty() => Some(format!("'{}' cannot be empty or only spaces", taken.name)),
        _ => None,
    }
}

// What is wrong with a JSON value sent under a name, in the one wording of every route: a blank
// text, a value of another kind, and with `is_exact` (a value of a route's input) a value of the
// kind that is not of the datatype, said with the datatype. Without it (a column of a table,
// `check`) the datatype is Postgres's to say as it writes the row.
fn problem(taken: &Taken, value: &Value, is_exact: bool) -> Option<String> {
    let kind = Kind::of(&taken.datatype);
    if !kind.accepts(value) {
        return Some(format!("'{}' must be {}", taken.name, kind.words()));
    }
    if is_exact && !fits(&taken.datatype, value) {
        return Some(format!("'{}' must be {} ({})", taken.name, kind.words(), taken.datatype));
    }
    blank(taken, value)
}

// A text of the path or the query string as the value of its datatype: a text is taken as it
// is, and anything else is read as it would be written in JSON (`5`, `true`, `["a","b"]`) and
// kept beside what was read from it.
fn typed(taken: &Taken, text: String) -> Result<Given, String> {
    let kind = Kind::of(&taken.datatype);
    if kind == Kind::Text {
        return Ok(Given { value: Value::String(text), written: None });
    }
    let Ok(value) = serde_json::from_str::<Value>(&text) else { return Err(format!("'{}' must be {}", taken.name, kind.words())) };
    match problem(taken, &value, true) {
        Some(wrong) => Err(wrong),
        None => Ok(Given { value, written: Some(text) }),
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

fn refuse(message: String) -> Failure {
    Failure::new(StatusCode::BAD_REQUEST, message)
}

impl Input {
    // Whether the route names a value of its path, and whether it reads its query string at all.
    pub fn has_path(&self) -> bool {
        self.taken.iter().any(|taken| taken.place == Place::Path)
    }

    pub fn reads_query(&self) -> bool {
        !self.is_query_open || self.taken.iter().any(|taken| taken.place == Place::Query)
    }

    // What a caller sent, read as the route's input says, for every route: each value of the
    // path, what the query string holds, and the body (a JSON object, or the file). Every problem
    // is named, in one wording: a key the route does not take there, one sent twice, a required
    // one not sent, a value that is not of its datatype. A declared value sent as null is not
    // sent. A text of a body is never empty or only spaces, and nothing in a body holds \u0000.
    // What a route is handed is of its datatype whatever its work is: a function reads the
    // values, a statement is sent them as text.
    pub fn read(&self, path: Vec<(String, String)>, pairs: Vec<(String, String)>, body: Bytes) -> Result<Sent, Failure> {
        let at = |name: &str, place: Place| self.taken.iter().position(|taken| taken.place == place && taken.name == name);
        let mut came: Vec<Option<Came>> = self.taken.iter().map(|_| None).collect();
        let mut problems: Vec<String> = Vec::new();
        let say = |problems: &mut Vec<String>, problem: String| {
            if !problems.contains(&problem) {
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
                // a body not sent is one that holds nothing
                let not_object = || refuse("the body must be a JSON object".to_string());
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
                Some(Came::Json(sent, written)) => match problem(taken, &sent, true) {
                    Some(wrong) => Err(wrong),
                    // a number, and JSON, as the caller wrote them: read as a value, a long number has lost digits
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
        if problems.is_empty() { Ok(Sent { value, rest, file }) } else { Err(refuse(problems.join("; "))) }
    }
}

// A JSON object checked against the fields it may hold, where they are known only once the
// project's files are read (a table's columns, the columns of `users` a route may change): the
// same refusals in the same wording as `Input::read`. No key that is not a field, every required
// one there, every value of its field's kind; a field that is not required may be null. What is
// exactly of a column's datatype is Postgres's to say, as it writes the row.
pub fn check(field: &[Taken], given: &Map<String, Value>) -> Result<(), Failure> {
    let mut problems: Vec<String> = given.keys().filter(|key| !field.iter().any(|taken| taken.name == **key)).map(|key| format!("'{key}' is not accepted")).collect();
    for taken in field {
        match given.get(&taken.name) {
            None | Some(Value::Null) if taken.is_required => problems.push(format!("'{}' is required", taken.name)),
            None | Some(Value::Null) => {}
            Some(value) => problems.extend(problem(taken, value, false)),
        }
    }
    if problems.is_empty() { Ok(()) } else { Err(refuse(problems.join("; "))) }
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
        // a declared value sent as null is not sent
        assert_eq!(json(&sent), [Some(serde_json::json!("ravi")), Some(serde_json::json!(2)), None]);
        assert!(sent.rest.is_empty() && sent.file.is_none());
        // each value from its place: the path, the query string, the body; a body not sent holds nothing
        let mixed = input(vec![taken("id", "bigint", true, Place::Path), taken("owner", "text", false, Place::Query), taken("title", "text", false, Place::Body)], Body::Json);
        let sent = mixed.read(pairs(&[("id", "5")]), pairs(&[("owner", "created_by_id")]), body(r#"{"title": "x"}"#)).ok().unwrap();
        assert_eq!(json(&sent), [Some(serde_json::json!(5)), Some(serde_json::json!("created_by_id")), Some(serde_json::json!("x"))]);
        assert_eq!(json(&mixed.read(pairs(&[("id", "5")]), Vec::new(), body("  ")).ok().unwrap()), [Some(serde_json::json!(5)), None, None]);
        // a value is taken only where it is declared
        assert_eq!(mixed.read(pairs(&[("id", "5")]), pairs(&[("title", "x")]), body(r#"{"owner": "x"}"#)).err().unwrap().1, "'title' is not accepted; 'owner' is not accepted");
        // a GET route does not read a body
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
        // a value of the kind that is not of its datatype says the datatype
        assert_eq!(refused(&login, &[("page", "2"), ("page", "3")], r#"{"username": "ravi", "role": 40000}"#), "'page' is not accepted; 'role' must be a whole number (smallint)");
        let read = input(vec![taken("limit", "integer", false, Place::Query), taken("group", "text", true, Place::Query)], Body::None);
        assert_eq!(refused(&read, &[("limit", "2"), ("limit", "3"), ("limit", "4"), ("order", "id")], ""), "'limit' is sent twice; 'order' is not accepted; 'group' is required");
        assert_eq!(refused(&read, &[("limit", "many"), ("group", "")], ""), "'limit' must be a whole number");
    }

    // An open body (`*`) keeps its other keys as they were sent, nulls too; an open query string is not read.
    #[test]
    fn an_open_body_keeps_its_other_keys() {
        let open = Input { is_open: true, ..input(vec![taken("id", "bigint", true, Place::Body)], Body::Json) };
        let sent = open.read(Vec::new(), Vec::new(), body(r#"{"name": null, "id": 5, "tags": ["a"]}"#)).ok().unwrap();
        assert_eq!((json(&sent), Value::Object(sent.rest)), (vec![Some(serde_json::json!(5))], serde_json::json!({"name": null, "tags": ["a"]})));
        assert_eq!(refused(&open, &[], r#"{"more": {"deep": ["a\u0000"]}}"#), "'id' is required; the body has a character that cannot be stored (\\u0000)");
        let page = Input { is_query_open: true, ..input(vec![taken("name", "text", true, Place::Path)], Body::None) };
        assert!(!page.reads_query() && page.has_path() && page.read(pairs(&[("name", "api")]), pairs(&[("task", "5"), ("task", "6")]), Bytes::new()).is_ok());
    }

    // A file is the body as sent; an empty one is none.
    #[test]
    fn a_file_is_the_body() {
        let filed = input(vec![taken("file", "file", true, Place::File), taken("prefix", "text", false, Place::Query)], Body::File);
        let sent = filed.read(Vec::new(), pairs(&[("prefix", "a")]), body("a,b\n")).ok().unwrap();
        assert_eq!((sent.file.as_deref(), json(&sent)), (Some(&b"a,b\n"[..]), vec![None, Some(serde_json::json!("a"))]));
        assert_eq!(refused(&filed, &[("other", "1")], ""), "'other' is not accepted; 'file' is required");
    }

    // Every route is handed values of the datatype its input says, whether they came as JSON or
    // as text.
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
        let sent = |datatype: &str, value: Value| problem(&taken("x", datatype, false, Place::Body), &value, true);
        assert_eq!(sent("integer[]", serde_json::json!([1, 2])), None);
        assert_eq!(sent("integer", serde_json::json!(1.5)).unwrap(), "'x' must be a whole number");
        assert_eq!(sent("boolean", serde_json::json!(1)).unwrap(), "'x' must be true or false");
        assert_eq!(sent("text", serde_json::json!(5)).unwrap(), "'x' must be text");
        assert_eq!(sent("text[]", serde_json::json!(["a", 1])).unwrap(), "'x' must be a list (text[])");
        // a number sent as a text is no number, in a body; a text of the query string may be empty
        let mixed = input(vec![taken("type", "smallint", false, Place::Body), taken("title", "text", false, Place::Body), taken("code", "text", false, Place::Query)], Body::Json);
        assert_eq!(refused(&mixed, &[("code", "")], r#"{"type": "5", "title": 7}"#), "'type' must be a whole number; 'title' must be text");
        assert_eq!(refused(&mixed, &[], r#"{"title": " "}"#), "'title' cannot be empty or only spaces");
        assert!(mixed.read(Vec::new(), pairs(&[("code", "")]), body(r#"{"type": 5}"#)).is_ok());
    }

    // What the caller wrote is kept beside the value read from it, where reading loses something:
    // every digit of a number and JSON as written, from a body and from a query string alike.
    #[test]
    fn a_value_keeps_the_text_it_was_written_as() {
        const LONG: &str = "12345678901234567890.123456789012345678901234567890";
        let taking = input(vec![taken("price", "numeric", false, Place::Body), taken("rate", "numeric", false, Place::Query), taken("count", "bigint", false, Place::Body), taken("title", "text", false, Place::Body), taken("detail", "jsonb", false, Place::Body), taken("flag", "boolean", false, Place::Query), taken("code", "text", false, Place::Query), taken("tags", "text[]", false, Place::Body)], Body::Json);
        let sent = taking.read(Vec::new(), pairs(&[("rate", LONG), ("flag", "true"), ("code", "5")]), body(&format!(r#"{{"price": {LONG}, "count": 9007199254740993, "title": "x", "detail": {{"n": 1.10, "big": {LONG}}}, "tags": ["a"]}}"#))).ok().unwrap();
        let written: Vec<Option<&str>> = sent.value.iter().map(|given| given.as_ref().and_then(|given| given.written.as_deref())).collect();
        let detail = format!(r#"{{"n": 1.10, "big": {LONG}}}"#);
        assert_eq!(written, [Some(LONG), Some(LONG), None, None, Some(detail.as_str()), Some("true"), None, None]);
        // a whole number is read exactly, so its value says all of it
        assert_eq!(json(&sent)[2], Some(serde_json::json!(9_007_199_254_740_993_i64)));
        // a key written twice keeps its last value, and what is not an object is refused as before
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
        // a kind is checked, a range is Postgres's to say; a field that is not required may be null
        assert_eq!(checked(r#"{"id": 1, "a": 1.5, "b": true, "c": [1, 2], "d": {"x": 1}, "e": 40000, "f": null}"#), Ok(()));
        assert_eq!(checked(r#"{"a": "1.5", "b": 1, "c": "x", "d": "anything", "e": 1.5, "f": " ", "g": 1}"#).unwrap_err(), "'g' is not accepted; 'id' is required; 'a' must be a number; 'b' must be true or false; 'c' must be a list; 'e' must be a whole number; 'f' cannot be empty or only spaces");
        assert!([("smallint", Kind::Int), ("numeric", Kind::Number), ("boolean", Kind::Bool), ("jsonb", Kind::Json), ("integer[]", Kind::List), ("timestamptz", Kind::Text), ("text", Kind::Text)].iter().all(|(datatype, kind)| Kind::of(datatype) == *kind));
    }
}
