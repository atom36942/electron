// The API list: every route with its `api.json` entry and its inputs, in the OpenAPI format, and
// the page that shows it and runs a route. Made once at startup; nothing here reads a request.

use serde_json::{json, Map, Value};

use crate::constant::{API_TITLE, OPENAPI_VERSION};
use crate::router::input::{Input, Kind, Unsent};
use crate::router::middleware::Api;

pub const PAGE_NAME: &str = "api";
const PAGE_ROUTE: &str = "GET /page/{name}";
pub const PAGE: &str = include_str!("../static/api.html");

// A route as `router/mod.rs` lists it: its key ("GET /health") and what it takes.
pub struct Route {
    pub key: String,
    pub input: Input,
}

// The schema of a field: its JSON type, or nothing said for one that takes any value.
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

// A field's schema with what the route uses when it is not sent, so the page can show it.
fn schema(field: &crate::router::input::Field) -> Value {
    let mut schema = kind(field.kind);
    if let Some(default) = field.default.map(Unsent::text) {
        schema["default"] = if field.kind == Kind::Int { default.parse::<i64>().map_or(json!(default), |number| json!(number)) } else { json!(default) };
    }
    if !field.options.is_empty() {
        schema["enum"] = json!(field.options);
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
        let named: std::collections::BTreeMap<&str, Value> = found.iter().filter(|(name, _)| **name != crate::postgres::schema::TABLE_USERS).map(|(name, table)| (*name, json!({"owner_column": table.owner}))).collect();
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
                let properties: Map<String, Value> = table.fields().iter().map(|field| (field.name.to_string(), if field.kind == Kind::Json { json!({"type": "object"}) } else { kind(field.kind) })).collect();
                let required: Vec<&str> = table.fields().iter().filter(|field| field.is_required).map(|field| field.name).collect();
                (name.as_str(), json!({"properties": properties, "required": required, "owner_column": table.owner()}))
            })
            .collect();
        all.insert(route.to_string(), json!(named));
    }
    all
}

// Each entry's own keys are given as `x-` keys, which is how OpenAPI carries what it has no word for.
// `pages`: the name of every page, Electron's and the project's: the page lists them, and the box
// of the route that opens one is a list of them.
pub fn document(routes: &[Route], api: &Api, tables: &Tables, pages: &[String]) -> Vec<u8> {
    let mut paths: Map<String, Value> = Map::new();
    for route in routes {
        let (method, path) = route.key.split_once(' ').expect("a route key is a method, a space and a path");
        let entry = &api[&route.key];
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
            "security": if entry.is_token || route.input.is_bearer { json!([{"bearer": []}]) } else { json!([]) },
            "parameters": route.input.path.iter().map(|field| (field, "path")).chain(route.input.query.iter().map(|field| (field, "query"))).map(|(field, place)| json!({"name": field.name, "in": place, "required": field.is_required, "schema": schema(field)})).collect::<Vec<_>>(),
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
        // a route whose body is a file: the page offers to pick one, and sends it as it is
        if let Some(media) = route.input.file {
            operation["requestBody"] = json!({"required": true, "content": {media: {"schema": {"type": "string", "format": "binary"}}}});
        }
        if let Some(body) = &route.input.body {
            let properties: Map<String, Value> = body.field.iter().map(|field| (field.name.to_string(), kind(field.kind))).collect();
            let required: Vec<&str> = body.field.iter().filter(|field| field.is_required).map(|field| field.name).collect();
            operation["requestBody"] = json!({"required": true, "content": {"application/json": {"schema": {"type": "object", "properties": properties, "required": required, "additionalProperties": body.is_open}}}});
        }
        paths.entry(path).or_insert_with(|| json!({}))[method.to_lowercase()] = operation;
    }
    let document = json!({"openapi": OPENAPI_VERSION, "info": {"title": API_TITLE, "version": env!("CARGO_PKG_VERSION")}, "x-page": pages, "paths": paths});
    serde_json::to_vec(&document).expect("a JSON value is written as JSON")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::router::input::{Body, Field, NONE};

    #[test]
    fn a_route_is_listed_with_its_entry_and_its_inputs() {
        const TAKES: Input = Input {
            file: None,
            path: &[Field { name: "name", kind: Kind::Text, is_required: true, default: None, options: &[] }],
            query: &[],
            body: Some(Body { field: &[Field { name: "action", kind: Kind::Text, is_required: true, default: None, options: &[] }, Field { name: "note", kind: Kind::Text, is_required: false, default: None, options: &[] }], is_open: true }),
            is_bearer: false,
        };
        let routes = [Route { key: "GET /a".to_string(), input: NONE }, Route { key: "POST /a/{name}".to_string(), input: TAKES }];
        let api: Api = serde_json::from_str(r#"{"GET /a": {"id": 1, "is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": null, "is_log": false, "cache": null, "sql": null, "code": null, "input": null, "is_one_row": null}, "POST /a/{name}": {"id": 2, "is_active": false, "is_token": true, "role": [1, 2], "is_permission": true, "user_check_mode": "postgres", "rate_limit": {"limit": 5, "window_sec": 60}, "is_log": false, "cache": null, "sql": null, "code": null, "input": null, "is_one_row": null}}"#).unwrap();
        let document: Value = serde_json::from_slice(&document(&routes, &api, &Tables::new(), &[])).unwrap();
        assert_eq!(document["info"]["title"], API_TITLE);
        assert_eq!(document["paths"]["/a"]["get"]["x-id"], 1);
        assert_eq!(document["paths"]["/a"]["get"]["x-rate-limit"], Value::Null);
        assert!(document["paths"]["/a"]["get"].get("requestBody").is_none());
        let operation = &document["paths"]["/a/{name}"]["post"];
        assert_eq!(operation["x-active"], false);
        assert_eq!((&operation["x-auth-required"], &operation["x-roles-allowed"], &operation["x-permission"], &operation["x-user-check-mode"]), (&json!(true), &json!({"roles": [1, 2]}), &json!(2), &json!("postgres")));
        assert_eq!(operation["security"], json!([{"bearer": []}]));
        assert_eq!(document["paths"]["/a"]["get"]["security"], json!([]));
        assert_eq!(operation["x-rate-limit"], json!({"limit": 5, "window_sec": 60}));
        assert_eq!(operation["parameters"], json!([{"name": "name", "in": "path", "required": true, "schema": {"type": "string"}}]));
        assert_eq!(schema(&Field { name: "limit", kind: Kind::Int, is_required: false, default: Some(Unsent::Fixed("100")), options: &[] }), json!({"type": "integer", "default": 100}));
        assert_eq!(schema(&Field { name: "order", kind: Kind::Text, is_required: false, default: Some(Unsent::Fixed("id desc")), options: &[] }), json!({"type": "string", "default": "id desc"}));
        let schema = &operation["requestBody"]["content"]["application/json"]["schema"];
        assert_eq!(schema["required"], json!(["action"]));
        assert_eq!(schema["properties"]["note"]["type"], "string");
        assert_eq!(schema["additionalProperties"], true);
    }
}
