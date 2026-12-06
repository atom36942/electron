// The API list: every route with its `api.json` entry and its inputs, in the OpenAPI format, and
// the page that shows it and runs a route. Made once at startup; nothing here reads a request.

use serde_json::{json, Map, Value};

use crate::constant::{tuned, API_TITLE, MONITOR_GROUP_NAME, MONITOR_VIEW, OBJECT_ID_KEY, OBJECT_MODE, OBJECT_MODE_KEY, OBJECT_MODE_NOW, OPENAPI_VERSION, ROUTE_FILE_MEDIA};
use crate::function::access::{self, Work};
use crate::function::route::Route;
use crate::router::input::{Body, Kind, Place, Taken};
use crate::router::middleware::Api;

pub const PAGE_NAME: &str = "api";
const PAGE_ROUTE: &str = "GET /page/{name}";
pub const PAGE: &str = include_str!("../../static/api.html");

// What the list shows of a value of one of Electron's routes beside what its entry declares.
// Only shown, never checked here: the route's function is what uses or refuses a value.
#[derive(Default, PartialEq, Debug)]
pub struct Shown {
    // what the route uses when the value is not sent, written as it would be sent
    pub default: Option<String>,
    // the only values it takes, where they are a fixed few: the page shows them as a choice
    pub options: &'static [&'static str],
    // a list whatever it holds (the keys of a table's rows, of the key's own datatype)
    pub is_list: bool,
}

// The order a user read uses when none is sent: the key of `users`, newest first. An object read's
// is its table's key, which the list cannot know before a table is chosen, so it shows none.
const USERS_ORDER_DEFAULT: &str = "id desc";

// The one table of what is only shown, by the route's key and the value's name: the defaults of
// a read (what `read.rs` does when a key is not sent; a test holds the two together), of a page
// of messages, of a count of groups and of the caller's usage; the choices of `mode`, and of the
// monitor's `view` and `group`; the keys of the rows to switch off or on. What a route of
// `access.json` does is its route there (`access::route`).
pub fn shown(key: &str, name: &str) -> Shown {
    let (_, path) = key.split_once(' ').unwrap_or_default();
    let work = access::route(key).map(|route| route.work);
    let is_export = work == Some(Work::Export);
    let is_read = matches!(work, Some(Work::UserRead | Work::ObjectRead));
    let default = |text: String| Shown { default: Some(text), ..Shown::default() };
    match name {
        "column" if is_read || is_export => default(crate::function::read::COLUMN_ALL.to_string()),
        "order" if work == Some(Work::UserRead) => default(USERS_ORDER_DEFAULT.to_string()),
        "limit" if is_export => default(tuned().export_row_max.to_string()),
        "limit" if is_read || work == Some(Work::Group) || path == "/my/message-inbox" || path == "/my/message-thread" => default(tuned().read_limit_default.to_string()),
        "day" if path == "/my/api-usage" => default(crate::function::monitor::usage_day_default().to_string()),
        OBJECT_MODE_KEY if work == Some(Work::Create) => Shown { default: Some(OBJECT_MODE_NOW.to_string()), options: &OBJECT_MODE, is_list: false },
        "view" if path == "/admin/monitor" => Shown { options: &MONITOR_VIEW, ..Shown::default() },
        "group" if path == "/admin/monitor" => Shown { default: Some(MONITOR_GROUP_NAME[0].to_string()), options: &MONITOR_GROUP_NAME, is_list: false },
        OBJECT_ID_KEY if matches!(work, Some(Work::Switch(_))) => Shown { is_list: true, ..Shown::default() },
        _ => Shown::default(),
    }
}

// The route itself reads a token from the Authorization header (the refresh token): the page
// gives it an Authorization row.
fn is_bearer(key: &str) -> bool {
    key == "POST /token-refresh"
}

// What a route's file is said to be: a CSV file for an import of Electron's, any bytes for a project's.
fn file_media(route: &Route) -> &'static str {
    if route.is_core { "text/csv" } else { ROUTE_FILE_MEDIA }
}

// The schema of a value: its JSON type, or nothing said for one that takes any value.
fn kind(kind: Kind) -> Value {
    let name = match kind {
        Kind::Text => "string",
        Kind::Int => "integer",
        Kind::Number => "number",
        Kind::Bool => "boolean",
        Kind::List => "array",
        Kind::Json => return json!({}),
    };
    json!({"type": name})
}

// A value's schema with what is shown beside it: what the route uses when it is not sent, and
// its choices.
fn schema(taken: &Taken, shown: Shown) -> Value {
    let of = if shown.is_list { Kind::List } else { Kind::of(&taken.datatype) };
    let mut schema = kind(of);
    if let Some(default) = shown.default {
        schema["default"] = if of == Kind::Int { default.parse::<i64>().map_or(json!(default), |number| json!(number)) } else { json!(default) };
    }
    if !shown.options.is_empty() {
        schema["enum"] = json!(shown.options);
    }
    schema
}

// The tables `access.json` writes under each object route, by the route's key: for each table the
// columns its body takes (a write route) and its owner columns (a /my route). The page makes the
// `table` box a list of them, and fills what depends on the table chosen.
pub type Tables = std::collections::BTreeMap<String, Value>;

pub fn tables(read: &std::collections::HashMap<&'static str, crate::function::read::Tables>, write: &crate::function::object::Writables) -> Tables {
    let mut all = Tables::new();
    let is_object = |key: &str| key.contains("{table}");
    for (route, found) in read.iter().filter(|(route, _)| is_object(route)) {
        // `users` under an object route is only what a relation may bring, never the table read
        let named: std::collections::BTreeMap<&str, Value> = found.iter().filter(|(name, _)| name.as_str() != crate::postgres::schema::TABLE_USERS).map(|(name, table)| (name.as_str(), json!({"owner_column": table.owner}))).collect();
        all.insert(route.to_string(), json!(named));
    }
    for (route, found) in write.iter().filter(|(route, _)| is_object(route)) {
        let named: std::collections::BTreeMap<&str, Value> = found
            .iter()
            .map(|(name, table)| {
                // a route that takes no column of the table (it names rows by their key alone: a
                // delete in its query string, a deactivate or activate in its body) says only
                // whose rows they are: the page then keeps what the route itself declares
                if table.fields().is_empty() {
                    return (name.as_str(), json!({"owner_column": table.owner()}));
                }
                let properties: Map<String, Value> = table.fields().iter().map(|field| (field.name.clone(), if Kind::of(&field.datatype) == Kind::Json { json!({"type": "object"}) } else { kind(Kind::of(&field.datatype)) })).collect();
                let required: Vec<&str> = table.fields().iter().filter(|field| field.is_required).map(|field| field.name.as_str()).collect();
                (name.as_str(), json!({"properties": properties, "required": required, "owner_column": table.owner()}))
            })
            .collect();
        all.insert(route.to_string(), json!(named));
    }
    all
}

// Each entry's own keys are given as `x-` keys, which is how OpenAPI carries what it has no word for.
// `routes`: every route, Electron's and the project's, each with the input its entry declares.
// `pages`: the name of every page, Electron's and the project's: the page lists them, and the box
// of the route that opens one is a list of them. `open`: for a route whose body takes other keys
// than its entry names (`*`), the fields those keys are checked against, where they are known.
pub fn document(routes: &[&Route], api: &Api, tables: &Tables, pages: &[String], open: &[(&str, &[Taken])]) -> Vec<u8> {
    let mut paths: Map<String, Value> = Map::new();
    for route in routes {
        let (method, path) = (route.method.as_str(), route.path.clone());
        let entry = &api[&route.key];
        // what is only shown is Electron's routes' alone
        let shown = |taken: &Taken| if route.is_core { shown(&route.key, &taken.name) } else { Shown::default() };
        let at = |place: Place| route.input.taken.iter().filter(move |taken| taken.place == place);
        let mut operation = json!({
            "x-id": entry.id,
            "x-active": entry.is_active,
            "x-auth-required": entry.is_token,
            "x-roles-allowed": entry.role.as_ref().map(|roles| json!({"roles": roles})),
            "x-permission": entry.is_permission.then_some(entry.id),
            "x-user-check-mode": entry.user_check_mode,
            "x-log": entry.is_log,
            "x-cache": entry.cache,
            "x-rate-limit": entry.rate_limit.map(|rate_limit| json!({"limit": rate_limit.limit, "window_sec": rate_limit.window_sec})),
            // a route that reads a token: the page gives it an Authorization row
            "security": if entry.is_token || (route.is_core && is_bearer(&route.key)) { json!([{"bearer": []}]) } else { json!([]) },
            "parameters": at(Place::Path).map(|taken| (taken, "path")).chain(at(Place::Query).map(|taken| (taken, "query"))).map(|(taken, place)| json!({"name": taken.name, "in": place, "required": taken.is_required, "schema": schema(taken, shown(taken))})).collect::<Vec<_>>(),
            "responses": {"200": {"description": "ok"}},
        });
        // an object route: the tables it takes, and its `table` box a list of them, the first shown
        if let Some(Value::Object(named)) = tables.get(&route.key) {
            let names: Vec<&String> = named.keys().collect();
            // with no table written under it, the box stays a plain one
            if let Some(parameter) = operation["parameters"].as_array_mut().and_then(|parameters| parameters.iter_mut().find(|parameter| !names.is_empty() && parameter["in"] == "path" && parameter["name"] == "table")) {
                parameter["schema"]["enum"] = json!(names);
                parameter["schema"]["default"] = json!(names.first());
            }
            operation["x-tables"] = json!(named);
        }
        if route.key == PAGE_ROUTE {
            operation["parameters"][0]["schema"]["enum"] = json!(pages);
        }
        match route.input.body {
            Body::None => {}
            // a route whose body is a file: the page offers to pick one, and sends it as it is
            Body::File => operation["requestBody"] = json!({"required": true, "content": {file_media(route): {"schema": {"type": "string", "format": "binary"}}}}),
            // a JSON body: the values the entry names, then the fields its other keys are checked
            // against; open to any key where those are not known here (a table's columns come
            // with `x-tables`). A route that takes nothing in its body shows none
            Body::Json => {
                let known = open.iter().find(|(key, _)| *key == route.key).map(|(_, field)| *field);
                let fields: Vec<&Taken> = at(Place::Body).chain(known.into_iter().flatten()).collect();
                if !fields.is_empty() || route.input.is_open {
                    let properties: Map<String, Value> = fields.iter().map(|taken| (taken.name.clone(), schema(taken, shown(taken)))).collect();
                    let required: Vec<&str> = fields.iter().filter(|taken| taken.is_required).map(|taken| taken.name.as_str()).collect();
                    operation["requestBody"] = json!({"required": true, "content": {"application/json": {"schema": {"type": "object", "properties": properties, "required": required, "additionalProperties": route.input.is_open && known.is_none()}}}});
                }
            }
        }
        paths.entry(path).or_insert_with(|| json!({}))[method.to_lowercase()] = operation;
    }
    let document = json!({"openapi": OPENAPI_VERSION, "info": {"title": API_TITLE, "version": env!("CARGO_PKG_VERSION")}, "x-page": pages, "paths": paths});
    serde_json::to_vec(&document).expect("a JSON value is written as JSON")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::function::route::written;

    const ENTRY: &str = r#""is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": null, "is_log": false, "cache": null, "sql": null, "is_one_row": null"#;

    #[test]
    fn a_route_is_listed_with_its_entry_and_its_inputs() {
        let text = format!(
            r#"{{"GET /a": {{"id": 1000, {ENTRY}, "code": "a", "input": {{}}}}, "POST /a/{{name}}": {{"id": 1001, {}, "code": "b", "input": {{"action": {{"datatype": "text", "is_required": true, "in": "body"}}, "name": {{"datatype": "text", "is_required": true, "in": "path"}}, "note": {{"datatype": "text", "is_required": false, "in": "body"}}, "mode": {{"datatype": "text", "is_required": false, "in": "query"}}, "*": {{"datatype": "jsonb", "is_required": false, "in": "body"}}}}}}, "POST /b": {{"id": 1002, {ENTRY}, "code": "c", "input": {{}}}}, "POST /c": {{"id": 1003, {ENTRY}, "code": "d", "input": {{"file": {{"datatype": "file", "is_required": true, "in": "body"}}}}}}}}"#,
            ENTRY.replace(r#""is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": null"#, r#""is_active": false, "is_token": true, "role": [1, 2], "is_permission": true, "user_check_mode": "postgres", "rate_limit": {"limit": 5, "window_sec": 60}"#)
        );
        let api: Api = serde_json::from_str(&text).unwrap();
        let routes: Vec<Route> = api.iter().map(|(key, entry)| written(key, entry.clone(), false).expect("the entry is a route").route).collect();
        let listed = |open: &[(&str, &[Taken])]| serde_json::from_slice::<Value>(&document(&routes.iter().collect::<Vec<_>>(), &api, &Tables::new(), &[], open)).unwrap();
        let document = listed(&[]);
        assert_eq!(document["info"]["title"], API_TITLE);
        assert_eq!(document["paths"]["/a"]["get"]["x-id"], 1000);
        assert_eq!(document["paths"]["/a"]["get"]["x-rate-limit"], Value::Null);
        // a route that takes nothing in a body shows none, a GET and a POST alike
        assert!(document["paths"]["/a"]["get"].get("requestBody").is_none() && document["paths"]["/b"]["post"].get("requestBody").is_none());
        let operation = &document["paths"]["/a/{name}"]["post"];
        assert_eq!(operation["x-active"], false);
        assert_eq!((&operation["x-auth-required"], &operation["x-roles-allowed"], &operation["x-permission"], &operation["x-user-check-mode"]), (&json!(true), &json!({"roles": [1, 2]}), &json!(1001), &json!("postgres")));
        assert_eq!(operation["security"], json!([{"bearer": []}]));
        assert_eq!(document["paths"]["/a"]["get"]["security"], json!([]));
        assert_eq!(operation["x-rate-limit"], json!({"limit": 5, "window_sec": 60}));
        // each value where its entry says it is sent: the path, then the query string, and the body
        assert_eq!(operation["parameters"], json!([{"name": "name", "in": "path", "required": true, "schema": {"type": "string"}}, {"name": "mode", "in": "query", "required": false, "schema": {"type": "string"}}]));
        let schema = &operation["requestBody"]["content"]["application/json"]["schema"];
        assert_eq!((&schema["required"], &schema["properties"]["note"]["type"], &schema["additionalProperties"]), (&json!(["action"]), &json!("string"), &json!(true)));
        assert_eq!(document["paths"]["/c"]["post"]["requestBody"], json!({"required": true, "content": {ROUTE_FILE_MEDIA: {"schema": {"type": "string", "format": "binary"}}}}));
        // the fields an open body is checked against, where they are known, are listed and close it
        let field = [crate::router::input::taken("city", "text", false, Place::Body), crate::router::input::taken("tags", "text[]", false, Place::Body)];
        let schema = listed(&[("POST /a/{name}", &field)])["paths"]["/a/{name}"]["post"]["requestBody"]["content"]["application/json"]["schema"].clone();
        assert_eq!(schema, json!({"type": "object", "properties": {"action": {"type": "string"}, "note": {"type": "string"}, "city": {"type": "string"}, "tags": {"type": "array"}}, "required": ["action"], "additionalProperties": false}));
    }

    // What is only shown is written as it would be sent, a number as a number.
    #[test]
    fn what_is_shown_beside_a_value() {
        let limit = crate::router::input::taken("limit", "integer", false, Place::Query);
        assert_eq!(schema(&limit, Shown { default: Some("100".to_string()), ..Shown::default() }), json!({"type": "integer", "default": 100}));
        assert_eq!(schema(&crate::router::input::taken("order", "text", false, Place::Query), Shown { default: Some("id desc".to_string()), ..Shown::default() }), json!({"type": "string", "default": "id desc"}));
        assert_eq!(schema(&crate::router::input::taken("id", "jsonb", true, Place::Body), shown("PUT /my/object-deactivate/{table}", "id")), json!({"type": "array"}));
        assert_eq!(schema(&crate::router::input::taken("mode", "text", false, Place::Query), shown("POST /my/object-create/{table}", "mode")), json!({"type": "string", "default": "now", "enum": ["now", "buffer"]}));
        assert_eq!(shown("GET /my/object-group/{table}", "group"), Shown::default());
        assert_eq!(shown("GET /admin/monitor", "group").options, ["day", "week", "month"]);
    }

    // The defaults the API list shows for a read are the ones the read engine uses, and every
    // read and export of Electron's shows its columns and its limit, and a user read its order
    // (an object read's is its table's key, known only once a table is chosen).
    #[test]
    fn the_read_defaults_shown_are_the_ones_used() {
        let default = |key: &str, name: &str| shown(key, name).default;
        assert_eq!(default("GET /admin/user-read", "limit"), Some(tuned().read_limit_default.to_string()));
        assert_eq!((default("GET /admin/user-read", "column").as_deref(), default("GET /admin/user-read", "order").as_deref()), (Some("*"), Some("id desc")));
        let schema = crate::postgres::schema::read(&crate::core::repo_schema()).expect("the repo's schema.json is accepted");
        assert_eq!(schema.table[crate::postgres::schema::TABLE_USERS].primary_key, ["id"]);
        let routes = crate::load::repo_routes();
        let reads: Vec<(&Route, Work)> = routes.iter().filter_map(|written| Some((&written.route, access::route(&written.route.key)?.work))).filter(|(_, work)| matches!(work, Work::UserRead | Work::ObjectRead | Work::Export)).collect();
        assert_eq!(reads.len(), 11);
        for (route, work) in reads {
            for name in ["column", "order", "limit"] {
                assert!(route.input.taken.iter().any(|taken| taken.name == name && taken.place == Place::Query), "'{}' takes no '{name}'", route.key);
                assert_eq!(default(&route.key, name).is_some(), name != "order" || work == Work::UserRead, "'{}': '{name}'", route.key);
            }
        }
        assert_eq!(default("GET /admin/object-export/{table}", "limit"), Some(tuned().export_row_max.to_string()));
        // and nothing is shown for a value no route declares
        for route in routes.iter().map(|written| &written.route) {
            for name in ["column", "order", "limit", "day", "mode", "view", "group", "id"] {
                assert!(shown(&route.key, name) == Shown::default() || route.input.taken.iter().any(|taken| taken.name == name), "'{}' shows '{name}', which it does not take", route.key);
            }
        }
    }
}
