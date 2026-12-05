// Every route of Electron, in one place: its method, path, function and what it takes. A route
// function is thin: it reads the request, calls one function of the subject's file (`function/users.rs`,
// `function/pgweb.rs`, ...) and returns its answer. The logic is never here. Each route's key
// ("GET /health") must have an entry in `api.json`.

pub mod input;
pub mod middleware;
pub mod openapi;
pub mod response;

use std::net::SocketAddr;

use axum::extract::{ConnectInfo, Extension, Path, Query, State};
use axum::handler::Handler;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::routing::{on, MethodFilter};
use axum::Router;

use crate::constant::{tuned, OBJECT_ID_KEY, OBJECT_MODE_BUFFER, OBJECT_MODE_KEY, OBJECT_MODE_NOW, REQUEST_BODY_BYTES_MAX};
use crate::router::input::{Body, Field, Input, Kind, Unsent, NONE};
use crate::router::middleware::{bearer, User};
use crate::router::openapi::Route;
use crate::router::response::{method_not_allowed, ok, ok_raw, route_not_found, Answer, Failure};
use crate::function::users::Changer;
use crate::function::{pgweb, users};
use crate::{postgres, App};

fn routes() -> Routes {
    Routes::new()
        // index
        .add(Method::GET, "/", index, NONE)
        .add(Method::GET, "/health", health, NONE)
        .add(Method::GET, "/info", info, NONE)
        .add(Method::GET, "/openapi.json", openapi_document, NONE)
        .add(Method::POST, "/signup", signup, SIGNUP)
        .add(Method::POST, "/login", login, LOGIN)
        .add(Method::POST, "/token-refresh", token_refresh, TOKEN_REFRESH)
        // page: a page by its name, and every static file by its path
        .add(Method::GET, "/page/{name}", page, PAGE)
        .add(Method::GET, "/static/{*path}", static_file, STATIC_FILE)
        // pgweb
        .add(Method::POST, "/pgweb", pgweb_action, PGWEB)
        // public and private: the users as others may see them (the public one off in api.json until a project needs it)
        .add(Method::GET, "/public/user-read", public_user_read, READ)
        .add(Method::GET, "/private/user-read", private_user_read, READ)
        // the rows of a table written under the route in access.json; never `users`, which has its own routes
        .add(Method::GET, "/public/object-read/{table}", public_object_read, OBJECT_READ)
        .add(Method::GET, "/private/object-read/{table}", private_object_read, OBJECT_READ)
        .add(Method::GET, "/public/object-group/{table}", public_object_group, OBJECT_GROUP)
        .add(Method::GET, "/private/object-group/{table}", private_object_group, OBJECT_GROUP)
        .add(Method::GET, "/public/object-export/{table}", public_object_export, OBJECT_EXPORT)
        .add(Method::GET, "/private/object-export/{table}", private_object_export, OBJECT_EXPORT)
        .add(Method::POST, "/public/object-create/{table}", public_object_create, OBJECT_CREATE)
        // my: the logged-in user; every route here needs the access token
        .add(Method::GET, "/my/profile", my_profile, NONE)
        .add(Method::PUT, "/my/profile-update", my_profile_update, my_profile_update_input())
        .add(Method::PUT, "/my/username-update", my_username_update, MY_USERNAME_UPDATE)
        .add(Method::PUT, "/my/password-update", my_password_update, MY_PASSWORD_UPDATE)
        .add(Method::PUT, "/my/account-deactivate", my_account_deactivate, MY_ACCOUNT_DEACTIVATE)
        .add(Method::POST, "/my/logout", my_logout, NONE)
        .add(Method::GET, "/my/api-usage", my_api_usage, API_USAGE)
        .add(Method::GET, "/my/object-read/{table}", my_object_read, MY_OBJECT_READ)
        .add(Method::GET, "/my/object-group/{table}", my_object_group, MY_OBJECT_GROUP)
        .add(Method::GET, "/my/object-export/{table}", my_object_export, MY_OBJECT_EXPORT)
        .add(Method::POST, "/my/object-create/{table}", my_object_create, OBJECT_CREATE)
        .add(Method::PUT, "/my/object-update/{table}", my_object_update, MY_OBJECT_UPDATE)
        .add(Method::PUT, "/my/object-deactivate/{table}", my_object_deactivate, MY_OBJECT_SWITCH)
        .add(Method::DELETE, "/my/object-delete/{table}", my_object_delete, MY_OBJECT_DELETE)
        // messages between the caller and another user, named `user_id`
        .add(Method::POST, "/my/message-send", my_message_send, MESSAGE_SEND)
        .add(Method::GET, "/my/message-inbox", my_message_inbox, MESSAGE_INBOX)
        .add(Method::GET, "/my/message-thread", my_message_thread, MESSAGE_THREAD)
        .add(Method::PUT, "/my/message-mark-read", my_message_mark_read, MESSAGE_MARK_READ)
        .add(Method::DELETE, "/my/message-thread-delete", my_message_thread_delete, MESSAGE_THREAD_DELETE)
        // admin: another user's row, named by `id` in the body; who may call is in api.json
        .add(Method::GET, "/admin/monitor", admin_monitor, MONITOR)
        // SQL the caller writes, run read-only: the root role's alone
        .add(Method::POST, "/admin/query-read", admin_query_read, QUERY)
        .add(Method::POST, "/admin/query-export", admin_query_export, QUERY)
        .add(Method::GET, "/admin/user-read", admin_user_read, READ)
        .add(Method::POST, "/admin/user-create", admin_user_create, ADMIN_USER_CREATE)
        .add(Method::PUT, "/admin/user-update", admin_user_update, admin_user_update_input())
        .add(Method::PUT, "/admin/user-password-update", admin_user_password_update, ADMIN_USER_PASSWORD_UPDATE)
        .add(Method::PUT, "/admin/user-username-update", admin_user_username_update, ADMIN_USER_USERNAME_UPDATE)
        .add(Method::PUT, "/admin/user-permission-update", admin_user_permission_update, ADMIN_USER_PERMISSION_UPDATE)
        .add(Method::PUT, "/admin/user-role-update", admin_user_role_update, ADMIN_USER_ROLE_UPDATE)
        .add(Method::PUT, "/admin/user-deactivate", admin_user_deactivate, ADMIN_USER_DEACTIVATE)
        .add(Method::PUT, "/admin/user-activate", admin_user_activate, ADMIN_USER_ACTIVATE)
        .add(Method::PUT, "/admin/user-logout", admin_user_logout, ADMIN_USER_LOGOUT)
        .add(Method::GET, "/admin/object-read/{table}", admin_object_read, OBJECT_READ)
        // a CSV file's rows, created, changed or removed in one call: the body may be large
        .add_import(Method::POST, "/admin/object-import-create/{table}", admin_object_import_create)
        .add_import(Method::PUT, "/admin/object-import-update/{table}", admin_object_import_update)
        .add_import(Method::POST, "/admin/object-import-delete/{table}", admin_object_import_delete)
        .add(Method::GET, "/admin/object-group/{table}", admin_object_group, OBJECT_GROUP)
        .add(Method::GET, "/admin/object-export/{table}", admin_object_export, OBJECT_EXPORT)
        .add(Method::POST, "/admin/object-create/{table}", admin_object_create, OBJECT_CREATE)
        .add(Method::PUT, "/admin/object-update/{table}", admin_object_update, OBJECT_UPDATE)
        .add(Method::PUT, "/admin/object-deactivate/{table}", admin_object_deactivate, OBJECT_SWITCH)
        .add(Method::PUT, "/admin/object-activate/{table}", admin_object_activate, OBJECT_SWITCH)
        .add(Method::DELETE, "/admin/object-delete/{table}", admin_object_delete, OBJECT_DELETE)
}

// What the routes take; a route that takes nothing has `NONE`.
const fn text(name: &'static str, is_required: bool) -> Field {
    Field { name, kind: Kind::Text, is_required, default: None, options: &[] }
}
const fn body(field: &'static [Field]) -> Input {
    Input { file: None, path: &[], body: Some(Body { field, is_open: false }), query: &[], is_bearer: false }
}
const USERNAME: Field = text("username", true);
const ROLE: Field = Field { name: "role", kind: Kind::Int, is_required: true, default: None, options: &[] };
const SIGNUP: Input = body(&[USERNAME, text("password", true), ROLE]);
const LOGIN: Input = body(&[USERNAME, text("password", true), ROLE]);
const TOKEN_REFRESH: Input = Input { file: None, path: &[], body: None, query: &[], is_bearer: true };
const PAGE: Input = Input { file: None, path: &[text("name", true)], body: None, query: &[], is_bearer: false };
const STATIC_FILE: Input = Input { file: None, path: &[text("path", true)], body: None, query: &[], is_bearer: false };
const PGWEB: Input = Input { file: None, path: &[], body: Some(Body { field: &[text("action", true)], is_open: true }), query: &[], is_bearer: false };
const USER_ID: Field = Field { name: "id", kind: Kind::Int, is_required: true, default: None, options: &[] };
// What the two update routes of `users` take: the columns `access.json` allows for the route
// (`allowed_column`), each of its own kind (an admin also names the user by `id`). Known only
// once the files are read, so set at startup.
static MY_PROFILE_FIELD: std::sync::OnceLock<&'static [Field]> = std::sync::OnceLock::new();
static ADMIN_USER_FIELD: std::sync::OnceLock<&'static [Field]> = std::sync::OnceLock::new();

pub fn users_columns_set(schema: &crate::postgres::schema::Schema, access: &crate::function::access::Access) {
    let _ = MY_PROFILE_FIELD.set(Box::leak(users_update_fields(schema, access, crate::function::access::MY_PROFILE_UPDATE, &[]).into_boxed_slice()));
    let _ = ADMIN_USER_FIELD.set(Box::leak(users_update_fields(schema, access, crate::function::access::ADMIN_USER_UPDATE, &[USER_ID]).into_boxed_slice()));
}

fn users_update_fields(schema: &crate::postgres::schema::Schema, access: &crate::function::access::Access, route: &str, first: &[Field]) -> Vec<Field> {
    let mut fields = first.to_vec();
    for (name, datatype) in crate::function::access::users_update_column(access, schema, route) {
        // kept for as long as the server runs, like the routes themselves
        fields.push(Field { name: Box::leak(name.into_boxed_str()), kind: Kind::of(&datatype), is_required: false, default: None, options: &[] });
    }
    fields
}

fn my_profile_update_input() -> Input {
    body(MY_PROFILE_FIELD.get().copied().unwrap_or(&[]))
}

fn admin_user_update_input() -> Input {
    body(ADMIN_USER_FIELD.get().copied().unwrap_or(&[USER_ID]))
}
const ADMIN_USER_PASSWORD_UPDATE: Input = body(&[USER_ID, text("password", true)]);
// what a route that reads rows takes in its query string (`read.rs`)
// The defaults are what `read.rs` does when a key is not sent (a test holds the two together).
const READ: Input = Input { file: None, path: &[], query: &[COLUMN, FILTER, ORDER, LIMIT, AFTER, RELATION], body: None, is_bearer: false };
// A table's rows: the table in the path, the rest as any read. No default order is shown: it is
// the table's key, newest first, whatever the key is called.
const OBJECT_READ: Input = Input { file: None, path: &[text("table", true)], query: &[COLUMN, FILTER, ORDER, LIMIT, AFTER, RELATION], body: None, is_bearer: false };
// The caller's own rows: `owner` names the column that says so, one of the table's
// `owner_column` in access.json; not sent, the first of them.
const MY_OBJECT_READ: Input = Input { file: None, path: &[text("table", true)], query: &[OWNER_FIELD, COLUMN, FILTER, ORDER, LIMIT, AFTER, RELATION], body: None, is_bearer: false };
const OWNER: &str = "owner";
// The query fields of a read. Each shows what is used when it is not sent, where that is one
// value: every column, the newest first, a page of 100 (a file of 1000000).
const COLUMN: Field = Field { name: "column", kind: Kind::Text, is_required: false, default: Some(Unsent::Fixed(crate::function::read::COLUMN_ALL)), options: &[] };
const FILTER: Field = text("filter", false);
const ORDER: Field = Field { name: "order", kind: Kind::Text, is_required: false, default: Some(Unsent::Fixed(crate::function::read::ORDER_DEFAULT)), options: &[] };
const LIMIT: Field = Field { name: "limit", kind: Kind::Int, is_required: false, default: Some(Unsent::Tuned(|| tuned().read_limit_default.to_string())), options: &[] };
const EXPORT_LIMIT: Field = Field { name: "limit", kind: Kind::Int, is_required: false, default: Some(Unsent::Tuned(|| tuned().export_row_max.to_string())), options: &[] };
const AFTER: Field = text("after", false);
const RELATION: Field = text("relation", false);
const OWNER_FIELD: Field = text(OWNER, false);

// The other user of a conversation, in a body and in a query string.
const OTHER_USER: Field = Field { name: "user_id", kind: Kind::Int, is_required: true, default: None, options: &[] };
// A page of messages: how many (a read's `limit`), and the id of the last message of the page before.
const MESSAGE_AFTER: Field = Field { name: "after", kind: Kind::Int, is_required: false, default: None, options: &[] };
const MESSAGE_SEND: Input = body(&[OTHER_USER, text("description", true)]);
const MESSAGE_INBOX: Input = Input { file: None, path: &[], query: &[LIMIT, MESSAGE_AFTER], body: None, is_bearer: false };
const MESSAGE_THREAD: Input = Input { file: None, path: &[], query: &[OTHER_USER, LIMIT, MESSAGE_AFTER], body: None, is_bearer: false };
const MESSAGE_MARK_READ: Input = body(&[OTHER_USER]);
const MESSAGE_THREAD_DELETE: Input = Input { file: None, path: &[], query: &[OTHER_USER], body: None, is_bearer: false };
// The caller's calls of the last `day` days; one view of the monitor, and for its users view the
// step it counts over time by.
const API_USAGE: Input = Input { file: None, path: &[], query: &[Field { name: "day", kind: Kind::Int, is_required: false, default: Some(Unsent::Tuned(|| crate::function::monitor::usage_day_default().to_string())), options: &[] }], body: None, is_bearer: false };
const MONITOR: Input = Input { file: None, path: &[], query: &[Field { name: "view", kind: Kind::Text, is_required: true, default: None, options: &crate::constant::MONITOR_VIEW }, Field { name: "group", kind: Kind::Text, is_required: false, default: Some(Unsent::Fixed(crate::constant::MONITOR_GROUP_NAME[0])), options: &crate::constant::MONITOR_GROUP_NAME }], body: None, is_bearer: false };
// One SQL statement that answers rows.
const QUERY: Input = body(&[text("query", true)]);
// A table's rows counted by the values of columns: `group` names them; `sum`, `avg`, `min` and
// `max` each take one column; `limit` is how many groups, the largest first.
const GROUP: Field = text("group", true);
const OBJECT_GROUP: Input = Input { file: None, path: &[text("table", true)], query: &[GROUP, text("sum", false), text("avg", false), text("min", false), text("max", false), FILTER, LIMIT], body: None, is_bearer: false };
const MY_OBJECT_GROUP: Input = Input { file: None, path: &[text("table", true)], query: &[OWNER_FIELD, GROUP, text("sum", false), text("avg", false), text("min", false), text("max", false), FILTER, LIMIT], body: None, is_bearer: false };
// A CSV file as the body (`Content-Type: text/csv`), its first line the columns: not a JSON body,
// so the API list names no field of it.
const OBJECT_IMPORT: Input = Input { file: Some("text/csv"), path: &[text("table", true)], query: &[], body: None, is_bearer: false };
// A table's rows as a CSV file: a read without pages or relations; `limit` is every row unless sent.
const OBJECT_EXPORT: Input = Input { file: None, path: &[text("table", true)], query: &[COLUMN, FILTER, ORDER, EXPORT_LIMIT], body: None, is_bearer: false };
const MY_OBJECT_EXPORT: Input = Input { file: None, path: &[text("table", true)], query: &[OWNER_FIELD, COLUMN, FILTER, ORDER, EXPORT_LIMIT], body: None, is_bearer: false };
// One new row of a table: the table in the path, its columns in the body. Which columns depends
// on the table, so the body is checked against the table's own fields (`object::Writable`).
// `mode=buffer`: written later with other rows, where the table's entry in access.json has `buffer_rows`.
const OBJECT_CREATE: Input = Input { file: None, path: &[text("table", true)], query: &[Field { name: OBJECT_MODE_KEY, kind: Kind::Text, is_required: false, default: Some(Unsent::Fixed(OBJECT_MODE_NOW)), options: &crate::constant::OBJECT_MODE }], body: Some(Body { field: &[], is_open: true }), is_bearer: false };
// A row that is there: the table's key (`id`) in the body with the columns to change. On /my,
// `owner` in the query string as for a read.
const OBJECT_UPDATE: Input = Input { file: None, path: &[text("table", true)], query: &[], body: Some(Body { field: &[], is_open: true }), is_bearer: false };
// Rows removed: their keys in the query string, comma separated (a DELETE has no body a proxy
// must keep). On /my, `owner` as for a read.
const OBJECT_DELETE: Input = Input { file: None, path: &[text("table", true)], query: &[text(OBJECT_ID_KEY, true)], body: None, is_bearer: false };
const MY_OBJECT_DELETE: Input = Input { file: None, path: &[text("table", true)], query: &[text(OBJECT_ID_KEY, true), OWNER_FIELD], body: None, is_bearer: false };
// Rows switched off or on: their keys in the body, a list (`{"id": [5, 6, 7]}`), and nothing
// else. On /my, `owner` as for a read.
const OBJECT_IDS: Field = Field { name: OBJECT_ID_KEY, kind: Kind::List, is_required: true, default: None, options: &[] };
const OBJECT_SWITCH: Input = Input { file: None, path: &[text("table", true)], query: &[], body: Some(Body { field: &[OBJECT_IDS], is_open: false }), is_bearer: false };
const MY_OBJECT_SWITCH: Input = Input { file: None, path: &[text("table", true)], query: &[OWNER_FIELD], body: Some(Body { field: &[OBJECT_IDS], is_open: false }), is_bearer: false };
const MY_OBJECT_UPDATE: Input = Input { file: None, path: &[text("table", true)], query: &[OWNER_FIELD], body: Some(Body { field: &[], is_open: true }), is_bearer: false };
const ADMIN_USER_CREATE: Input = body(&[USERNAME, text("password", true), ROLE]);
// what a user may do, written whole, and which set of users they belong to: a route each
const ADMIN_USER_PERMISSION_UPDATE: Input = body(&[USER_ID, Field { name: "permissions", kind: Kind::List, is_required: true, default: None, options: &[] }]);
const ADMIN_USER_ROLE_UPDATE: Input = body(&[USER_ID, ROLE]);
const MY_ACCOUNT_DEACTIVATE: Input = body(&[text("reason", true)]);
const ADMIN_USER_DEACTIVATE: Input = body(&[USER_ID, text("reason", true)]);
const ADMIN_USER_ACTIVATE: Input = body(&[USER_ID]);
const ADMIN_USER_LOGOUT: Input = body(&[USER_ID]);
const MY_PASSWORD_UPDATE: Input = body(&[text("password", true)]);
const MY_USERNAME_UPDATE: Input = body(&[USERNAME]);
const ADMIN_USER_USERNAME_UPDATE: Input = body(&[USER_ID, USERNAME]);

// Every route with what it takes, in the order listed.
pub fn list() -> Vec<Route> {
    routes().list
}

// Electron's routes and the project's own, for the API list: a project's route shows the values
// its `input` names, each where it is sent (the path, the query string, the body) with whether
// it must be, and a file as the body. Made once, at start, and kept for as long as the server runs.
pub fn list_with(own: &[crate::function::route::Route]) -> Vec<Route> {
    use crate::function::route::Place;
    let mut all = list();
    for route in own {
        let fields = |place: Place| -> &'static [Field] {
            let found: Vec<Field> = route.input.iter().filter(|taken| taken.place == place).map(|taken| Field { name: Box::leak(taken.name.clone().into_boxed_str()), kind: Kind::of(&taken.datatype), is_required: taken.is_required, default: None, options: &[] }).collect();
            Box::leak(found.into_boxed_slice())
        };
        let (takes_file, body) = (route.input.iter().any(|taken| taken.place == Place::File), fields(Place::Body));
        // a POST or PUT route without a file reads a JSON body, also when it names no value of it
        let is_body = !takes_file && (route.method == Method::POST || route.method == Method::PUT);
        all.push(Route { key: route.key.clone(), input: Input { file: takes_file.then_some(crate::constant::ROUTE_FILE_MEDIA), path: fields(Place::Path), query: fields(Place::Query), body: is_body.then_some(Body { field: body, is_open: false }), is_bearer: false } });
    }
    all
}

// The key of every route, as `api.json` names it.
pub fn keys() -> Vec<String> {
    list().into_iter().map(|route| route.key).collect()
}

// Every route runs behind the one middleware; a path or method no route has never reaches it.
// `own`: the project's own routes, which go through the same check as Electron's.
pub fn create(app: App, own: Vec<crate::function::route::Route>) -> Router {
    own.into_iter()
        .fold(routes(), Routes::add_own)
        .router
        .route_layer(axum::middleware::from_fn_with_state(app.clone(), middleware::check))
        .layer(axum::extract::DefaultBodyLimit::max(REQUEST_BODY_BYTES_MAX))
        .fallback(async || route_not_found())
        .method_not_allowed_fallback(async || method_not_allowed())
        // last, so it is around everything: the answers above for no route and no method too
        .layer(axum::middleware::from_fn_with_state(app.clone(), middleware::cors))
        .layer(axum::middleware::from_fn(middleware::outer))
        .with_state(app)
}

// One list gives both the routes the server answers and the keys `api.json` must have.
struct Routes {
    router: Router<App>,
    list: Vec<Route>,
}

impl Routes {
    fn new() -> Routes {
        Routes { router: Router::new(), list: Vec::new() }
    }

    fn add<H: Handler<T, App>, T: 'static>(mut self, method: Method, path: &'static str, handler: H, input: Input) -> Routes {
        self.list.push(Route { key: format!("{method} {path}"), input });
        let filter = MethodFilter::try_from(method).expect("a standard HTTP method");
        self.router = self.router.route(path, on(filter, handler));
        self
    }

    // A route of the project's own: it answers what its statement or its function does
    // (`function/route.rs`). One that takes a file reads its body as bytes, as large as a file
    // may be; any other reads it as text, within the usual limit.
    fn add_own(mut self, route: crate::function::route::Route) -> Routes {
        use crate::function::route::{answer, Body as Sent, Place};
        let filter = MethodFilter::try_from(route.method.clone()).expect("a standard HTTP method");
        let (path, takes_file, route) = (route.path.clone(), route.input.iter().any(|taken| taken.place == Place::File), std::sync::Arc::new(route));
        let handler = if takes_file {
            let handler = move |State(app): State<App>, user: Option<Extension<User>>, Path(path): Path<Vec<(String, String)>>, Query(pairs): Query<Vec<(String, String)>>, body: axum::body::Bytes| async move { answer(&app, &route, user.map(|user| user.0), path, pairs, Sent::File(body)).await };
            on(filter, handler).layer(axum::extract::DefaultBodyLimit::max(tuned().route_file_mb_max * crate::constant::MB_BYTES))
        } else {
            on(filter, move |State(app): State<App>, user: Option<Extension<User>>, Path(path): Path<Vec<(String, String)>>, Query(pairs): Query<Vec<(String, String)>>, body: String| async move { answer(&app, &route, user.map(|user| user.0), path, pairs, Sent::Text(body)).await })
        };
        self.router = self.router.route(&path, handler);
        self
    }

    // A route whose body is a file: it may be as large as an import may be, not as any other body.
    fn add_import<H: Handler<T, App>, T: 'static>(mut self, method: Method, path: &'static str, handler: H) -> Routes {
        self.list.push(Route { key: format!("{method} {path}"), input: OBJECT_IMPORT });
        let filter = MethodFilter::try_from(method).expect("a standard HTTP method");
        self.router = self.router.route(path, on(filter, handler).layer(axum::extract::DefaultBodyLimit::max(crate::constant::IMPORT_BODY_BYTES_MAX)));
        self
    }
}

// index

// The server is running. Touches nothing else.
// `config_root_page` names a page: `/` is that page; `none`: the server only says it is there.
async fn index(State(app): State<App>, headers: HeaderMap) -> Answer {
    match app.page.get(&app.config.config_root_page) {
        Some(page) => Ok(page.answer(&headers)),
        None => Ok(ok("ok")),
    }
}

// The server can do its work: Postgres answers.
async fn health(State(app): State<App>) -> Answer {
    if let Err(error) = postgres::ping(&app.pool).await {
        eprintln!("electron: {error}");
        return Err(Failure::new(StatusCode::SERVICE_UNAVAILABLE, "postgres cannot be reached"));
    }
    Ok(ok("ok"))
}

// What a page needs to know of the server before it shows anything: its version, the roles
// anyone may sign up as, the words for the codes columns hold (`core::label`), and the routes
// that ask for a permission, by id.
async fn info(State(app): State<App>, headers: HeaderMap) -> Answer {
    Ok(app.info.answer(&headers))
}

// The API list, in the OpenAPI format: what the API page and other tools read.
async fn openapi_document(State(app): State<App>, headers: HeaderMap) -> Answer {
    Ok(app.openapi.answer(&headers))
}

// A new user, logged in at once.
async fn signup(State(app): State<App>, body: String) -> Answer {
    let input = SIGNUP.read(&body)?;
    Ok(ok(users::signup(&app, input.text("username"), input.text("password"), input.int("role")).await?))
}

// A token pair for a username, password and role.
async fn login(State(app): State<App>, body: String) -> Answer {
    let input = LOGIN.read(&body)?;
    Ok(ok(users::login(&app, input.text("username"), input.text("password"), input.int("role")).await?))
}

// A new token pair for the refresh token in the Authorization header. Like login, it takes a
// credential and answers tokens, so it is not under /my: the access token may have ended.
async fn token_refresh(State(app): State<App>, headers: HeaderMap) -> Answer {
    Ok(ok(users::token_refresh(&app, bearer(&headers)?).await?))
}

// page

// A page: one packed inside the program, or one of the project's own (`function/page.rs`).
async fn page(State(app): State<App>, Path(name): Path<String>, headers: HeaderMap) -> Answer {
    match app.page.get(&name) {
        Some(page) => Ok(page.answer(&headers)),
        None => Err(Failure::new(StatusCode::NOT_FOUND, "page not found")),
    }
}

// A static file by its path: one of the project's `static` folder (what its pages link), or one
// of Electron's own pages.
async fn static_file(State(app): State<App>, Path(path): Path<String>, headers: HeaderMap) -> Answer {
    match app.file.get(&path) {
        Some(file) => Ok(file.answer(&headers)),
        None => Err(Failure::new(StatusCode::NOT_FOUND, "file not found")),
    }
}

// pgweb

// One PgWeb action, named in the body.
async fn pgweb_action(State(app): State<App>, ConnectInfo(address): ConnectInfo<SocketAddr>, headers: HeaderMap, body: String) -> Answer {
    // behind a proxy every request comes from the proxy, so "from this machine" cannot be told: PgWeb is for a server reached directly
    if app.config.config_is_behind_proxy {
        return Err(Failure::new(StatusCode::FORBIDDEN, "PgWeb answers only on a server reached directly (config_is_behind_proxy is true)"));
    }
    pgweb::action(&app.pgweb, address, &headers, &body).await
}

// object: the rows of a table written under the route in access.json

// `owner` in the query string of a /my route, taken out of it: which of the table's
// `owner_column` says the row is the caller's.
fn owner_named(query: &mut Vec<(String, String)>) -> Result<Option<String>, Failure> {
    match query.iter().filter(|(key, _)| key == OWNER).count() {
        0 => Ok(None),
        1 => {
            let position = query.iter().position(|(key, _)| key == OWNER).expect("the key was counted");
            Ok(Some(query.remove(position).1))
        }
        _ => Err(Failure::new(StatusCode::BAD_REQUEST, format!("'{OWNER}' is sent twice"))),
    }
}

// The query string of a write on a /my route holds nothing but `owner`.
fn owner_only(mut query: Vec<(String, String)>) -> Result<Option<String>, Failure> {
    let named = owner_named(&mut query)?;
    match query.first() {
        Some((key, _)) => Err(Failure::new(StatusCode::BAD_REQUEST, format!("'{key}' is not accepted"))),
        None => Ok(named),
    }
}

// `owner`: on a /my route, the caller, whose rows alone are read.
async fn object_read(app: &App, route: &str, name: &str, query: Vec<(String, String)>, owner: Option<i64>) -> Answer {
    let (tables, table, request) = object_request(app, route, name, query, owner)?;
    Ok(ok_raw(crate::function::read::rows(&app.shared, tables, table, &request).await?))
}

// The same read sent as a CSV file: every row found, passed on as Postgres writes it.
async fn object_export(app: &App, route: &str, name: &str, query: Vec<(String, String)>, owner: Option<i64>) -> Answer {
    let (tables, table, mut request) = object_request(app, route, name, query, owner)?;
    request.is_export = true;
    let copy_sql = crate::function::read::export_sql(table, tables, &request).map_err(|message| Failure::new(StatusCode::BAD_REQUEST, message))?;
    crate::function::export::csv(&app.pool, copy_sql, name, false).await
}

// What a read of a table asks for: the table as the route may read it, and the request.
fn object_request<'a>(app: &'a App, route: &str, name: &str, mut query: Vec<(String, String)>, owner: Option<i64>) -> Result<(&'a crate::function::read::Tables, &'a crate::function::read::Table, crate::function::read::Request), Failure> {
    let refuse = |message: String| Failure::new(StatusCode::BAD_REQUEST, message);
    if name == crate::postgres::schema::TABLE_USERS {
        return Err(refuse(format!("table '{name}' has its own routes (user-read)")));
    }
    let tables = app.read.get(route).ok_or_else(|| Failure::new(StatusCode::NOT_FOUND, "the route reads no table"))?;
    let table = tables.get(name).ok_or_else(|| refuse(format!("table '{name}' cannot be read")))?;
    // which column says the row is the caller's: the one the caller names, or the table's first
    let column = match owner {
        Some(_) => Some(crate::function::object::owner_of(&table.owner, owner_named(&mut query)?.as_deref())?.to_string()),
        None => None,
    };
    let mut request = crate::function::read::Request::read(query).map_err(refuse)?;
    request.owner = owner.zip(column).map(|(id, column)| (column, id));
    Ok((tables, table, request))
}

// The rows of a table counted by the values of columns; the caller's own on /my.
async fn object_group(app: &App, route: &str, name: &str, mut query: Vec<(String, String)>, owner: Option<i64>) -> Answer {
    let refuse = |message: String| Failure::new(StatusCode::BAD_REQUEST, message);
    let table = app.read.get(route).and_then(|tables| tables.get(name)).filter(|_| name != crate::postgres::schema::TABLE_USERS).ok_or_else(|| refuse(format!("table '{name}' cannot be read")))?;
    let column = match owner {
        Some(_) => Some(crate::function::object::owner_of(&table.owner, owner_named(&mut query)?.as_deref())?.to_string()),
        None => None,
    };
    let mut request = crate::function::read::GroupRequest::read(query).map_err(refuse)?;
    request.owner = owner.zip(column).map(|(id, column)| (column, id));
    Ok(ok_raw(crate::function::read::groups(&app.pool, table, &request).await?))
}

async fn public_object_group(State(app): State<App>, Path(table): Path<String>, Query(query): Query<Vec<(String, String)>>) -> Answer {
    object_group(&app, crate::function::access::PUBLIC_OBJECT_GROUP, &table, query, None).await
}

async fn private_object_group(State(app): State<App>, Path(table): Path<String>, Query(query): Query<Vec<(String, String)>>) -> Answer {
    object_group(&app, crate::function::access::PRIVATE_OBJECT_GROUP, &table, query, None).await
}

async fn my_object_group(State(app): State<App>, Extension(user): Extension<User>, Path(table): Path<String>, Query(query): Query<Vec<(String, String)>>) -> Answer {
    object_group(&app, crate::function::access::MY_OBJECT_GROUP, &table, query, Some(user.id)).await
}

async fn admin_object_group(State(app): State<App>, Path(table): Path<String>, Query(query): Query<Vec<(String, String)>>) -> Answer {
    object_group(&app, crate::function::access::ADMIN_OBJECT_GROUP, &table, query, None).await
}

async fn public_object_export(State(app): State<App>, Path(table): Path<String>, Query(query): Query<Vec<(String, String)>>) -> Answer {
    object_export(&app, crate::function::access::PUBLIC_OBJECT_EXPORT, &table, query, None).await
}

async fn private_object_export(State(app): State<App>, Path(table): Path<String>, Query(query): Query<Vec<(String, String)>>) -> Answer {
    object_export(&app, crate::function::access::PRIVATE_OBJECT_EXPORT, &table, query, None).await
}

async fn my_object_export(State(app): State<App>, Extension(user): Extension<User>, Path(table): Path<String>, Query(query): Query<Vec<(String, String)>>) -> Answer {
    object_export(&app, crate::function::access::MY_OBJECT_EXPORT, &table, query, Some(user.id)).await
}

async fn admin_object_export(State(app): State<App>, Path(table): Path<String>, Query(query): Query<Vec<(String, String)>>) -> Answer {
    object_export(&app, crate::function::access::ADMIN_OBJECT_EXPORT, &table, query, None).await
}

async fn public_object_read(State(app): State<App>, Path(table): Path<String>, Query(query): Query<Vec<(String, String)>>) -> Answer {
    object_read(&app, crate::function::access::PUBLIC_OBJECT_READ, &table, query, None).await
}

async fn private_object_read(State(app): State<App>, Path(table): Path<String>, Query(query): Query<Vec<(String, String)>>) -> Answer {
    object_read(&app, crate::function::access::PRIVATE_OBJECT_READ, &table, query, None).await
}

async fn my_object_read(State(app): State<App>, Extension(user): Extension<User>, Path(table): Path<String>, Query(query): Query<Vec<(String, String)>>) -> Answer {
    object_read(&app, crate::function::access::MY_OBJECT_READ, &table, query, Some(user.id)).await
}

async fn admin_object_read(State(app): State<App>, Path(table): Path<String>, Query(query): Query<Vec<(String, String)>>) -> Answer {
    object_read(&app, crate::function::access::ADMIN_OBJECT_READ, &table, query, None).await
}

// One new row of a table written under the route in access.json; answers the row.

async fn public_object_create(State(app): State<App>, Path(table): Path<String>, Query(query): Query<Vec<(String, String)>>, body: String) -> Answer {
    Ok(ok_raw(crate::function::object::create(&app, crate::function::access::PUBLIC_OBJECT_CREATE, &table, &body, None, is_buffered(query)?).await?))
}

async fn my_object_create(State(app): State<App>, Extension(user): Extension<User>, Path(table): Path<String>, Query(query): Query<Vec<(String, String)>>, body: String) -> Answer {
    Ok(ok_raw(crate::function::object::create(&app, crate::function::access::MY_OBJECT_CREATE, &table, &body, Some(user.id), is_buffered(query)?).await?))
}

async fn admin_object_create(State(app): State<App>, Extension(user): Extension<User>, Path(table): Path<String>, Query(query): Query<Vec<(String, String)>>, body: String) -> Answer {
    Ok(ok_raw(crate::function::object::create(&app, crate::function::access::ADMIN_OBJECT_CREATE, &table, &body, Some(user.id), is_buffered(query)?).await?))
}

// What a create takes in its query string: `mode`, once, `now` (when not sent) or `buffer`.
fn is_buffered(query: Vec<(String, String)>) -> Result<bool, Failure> {
    let refuse = |message: String| Err(Failure::new(StatusCode::BAD_REQUEST, message));
    match query.as_slice() {
        [] => Ok(false),
        [(key, mode)] if key == OBJECT_MODE_KEY => match mode.as_str() {
            OBJECT_MODE_NOW => Ok(false),
            OBJECT_MODE_BUFFER => Ok(true),
            _ => refuse(format!("'{OBJECT_MODE_KEY}' is {OBJECT_MODE_NOW} or {OBJECT_MODE_BUFFER}")),
        },
        [(key, _), ..] if key != OBJECT_MODE_KEY => refuse(format!("'{key}' is not accepted")),
        _ => refuse(format!("'{OBJECT_MODE_KEY}' is sent twice")),
    }
}

// A row of a table written under the route in access.json, changed; answers the row as it is now.

async fn my_object_update(State(app): State<App>, Extension(user): Extension<User>, Path(table): Path<String>, Query(query): Query<Vec<(String, String)>>, body: String) -> Answer {
    let named = owner_only(query)?;
    Ok(ok_raw(crate::function::object::update(&app, crate::function::access::MY_OBJECT_UPDATE, &table, &body, user.id, Some(named.as_deref())).await?))
}

async fn admin_object_update(State(app): State<App>, Extension(user): Extension<User>, Path(table): Path<String>, body: String) -> Answer {
    Ok(ok_raw(crate::function::object::update(&app, crate::function::access::ADMIN_OBJECT_UPDATE, &table, &body, user.id, None).await?))
}

// Rows of a table written under the route in access.json, switched off or on again; answers how
// many. Only an admin switches a row on again, as for a user.

async fn my_object_deactivate(State(app): State<App>, Extension(user): Extension<User>, Path(table): Path<String>, Query(query): Query<Vec<(String, String)>>, body: String) -> Answer {
    use crate::function::object::{switch, Switch};
    let named = owner_only(query)?;
    let input = MY_OBJECT_SWITCH.read(&body)?;
    Ok(ok(serde_json::json!({"deactivated": switch(&app, crate::function::access::MY_OBJECT_DEACTIVATE, &table, input.list(OBJECT_ID_KEY), Switch::Off, user.id, Some(named.as_deref())).await?})))
}

async fn admin_object_deactivate(State(app): State<App>, Extension(user): Extension<User>, Path(table): Path<String>, body: String) -> Answer {
    use crate::function::object::{switch, Switch};
    let input = OBJECT_SWITCH.read(&body)?;
    Ok(ok(serde_json::json!({"deactivated": switch(&app, crate::function::access::ADMIN_OBJECT_DEACTIVATE, &table, input.list(OBJECT_ID_KEY), Switch::Off, user.id, None).await?})))
}

async fn admin_object_activate(State(app): State<App>, Extension(user): Extension<User>, Path(table): Path<String>, body: String) -> Answer {
    use crate::function::object::{switch, Switch};
    let input = OBJECT_SWITCH.read(&body)?;
    Ok(ok(serde_json::json!({"activated": switch(&app, crate::function::access::ADMIN_OBJECT_ACTIVATE, &table, input.list(OBJECT_ID_KEY), Switch::On, user.id, None).await?})))
}

// Rows of a table written under the route in access.json, removed; answers how many.

// The query string of a delete: `id` once, on /my also `owner`, and nothing else.
fn delete_query(mut query: Vec<(String, String)>, is_owned: bool) -> Result<(String, Option<String>), Failure> {
    let refuse = |message: String| Failure::new(StatusCode::BAD_REQUEST, message);
    let named = if is_owned { owner_named(&mut query)? } else { None };
    if let Some((key, _)) = query.iter().find(|(key, _)| key != OBJECT_ID_KEY) {
        return Err(refuse(format!("'{key}' is not accepted")));
    }
    match query.len() {
        0 => Err(refuse(format!("'{OBJECT_ID_KEY}' is required"))),
        1 => Ok((query.remove(0).1, named)),
        _ => Err(refuse(format!("'{OBJECT_ID_KEY}' is sent twice"))),
    }
}

async fn my_object_delete(State(app): State<App>, Extension(user): Extension<User>, Path(table): Path<String>, Query(query): Query<Vec<(String, String)>>) -> Answer {
    let (ids, named) = delete_query(query, true)?;
    Ok(ok(serde_json::json!({"deleted": crate::function::object::delete(&app, crate::function::access::MY_OBJECT_DELETE, &table, &ids, user.id, Some(named.as_deref())).await?})))
}

async fn admin_object_delete(State(app): State<App>, Extension(user): Extension<User>, Path(table): Path<String>, Query(query): Query<Vec<(String, String)>>) -> Answer {
    let (ids, _) = delete_query(query, false)?;
    Ok(ok(serde_json::json!({"deleted": crate::function::object::delete(&app, crate::function::access::ADMIN_OBJECT_DELETE, &table, &ids, user.id, None).await?})))
}

// message: between the caller and another user (`message.rs`)

async fn my_message_send(State(app): State<App>, Extension(user): Extension<User>, body: String) -> Answer {
    let input = MESSAGE_SEND.read(&body)?;
    Ok(ok_raw(crate::function::message::send(&app, user.id, input.int("user_id"), input.text("description")).await?))
}

async fn my_message_inbox(State(app): State<App>, Extension(user): Extension<User>, Query(query): Query<Vec<(String, String)>>) -> Answer {
    Ok(ok_raw(crate::function::message::inbox(&app, user.id, &crate::function::message::Query::read(query, &["limit", "after"])?).await?))
}

async fn my_message_thread(State(app): State<App>, Extension(user): Extension<User>, Query(query): Query<Vec<(String, String)>>) -> Answer {
    Ok(ok_raw(crate::function::message::thread(&app, user.id, &crate::function::message::Query::read(query, &["user_id", "limit", "after"])?).await?))
}

async fn my_message_mark_read(State(app): State<App>, Extension(user): Extension<User>, body: String) -> Answer {
    let input = MESSAGE_MARK_READ.read(&body)?;
    Ok(ok(crate::function::message::mark_read(&app, user.id, input.int("user_id")).await?))
}

async fn my_message_thread_delete(State(app): State<App>, Extension(user): Extension<User>, Query(query): Query<Vec<(String, String)>>) -> Answer {
    let other = crate::function::message::Query::read(query, &["user_id"])?.user(user.id)?;
    Ok(ok(crate::function::message::thread_delete(&app, user.id, other).await?))
}

// A CSV file's rows written to a table in one call, all or none; answers how many.

async fn admin_object_import_create(State(app): State<App>, Extension(user): Extension<User>, Path(table): Path<String>, body: axum::body::Bytes) -> Answer {
    Ok(ok(serde_json::json!({"created": crate::function::object::import(&app, crate::function::access::ADMIN_OBJECT_IMPORT_CREATE, &table, crate::function::object::Import::Create, body, user.id).await?})))
}

async fn admin_object_import_update(State(app): State<App>, Extension(user): Extension<User>, Path(table): Path<String>, body: axum::body::Bytes) -> Answer {
    Ok(ok(serde_json::json!({"updated": crate::function::object::import(&app, crate::function::access::ADMIN_OBJECT_IMPORT_UPDATE, &table, crate::function::object::Import::Update, body, user.id).await?})))
}

async fn admin_object_import_delete(State(app): State<App>, Extension(user): Extension<User>, Path(table): Path<String>, body: axum::body::Bytes) -> Answer {
    Ok(ok(serde_json::json!({"deleted": crate::function::object::import(&app, crate::function::access::ADMIN_OBJECT_IMPORT_DELETE, &table, crate::function::object::Import::Delete, body, user.id).await?})))
}

// my

// The caller's own calls, counted by route (`monitor.rs`).
async fn my_api_usage(State(app): State<App>, Extension(user): Extension<User>, Query(query): Query<Vec<(String, String)>>) -> Answer {
    Ok(ok_raw(crate::function::monitor::usage(&app, user.id, query).await?))
}

// The user's own row.
async fn my_profile(State(app): State<App>, Extension(user): Extension<User>) -> Answer {
    Ok(ok_raw(users::profile(&app, user.id).await?))
}

// The user's own profile columns; answers the row as it is now.
async fn my_profile_update(State(app): State<App>, Extension(user): Extension<User>, body: String) -> Answer {
    let input = my_profile_update_input().read(&body)?;
    Ok(ok_raw(users::update(&app, user.id, Changer::Owner, &input.object("")).await?))
}

// The user's own login name: what they log in with, so its own route, apart from the profile.
// The rules of the table hold (lowercase, not taken in the role). Answers their row.
async fn my_username_update(State(app): State<App>, Extension(user): Extension<User>, body: String) -> Answer {
    let input = MY_USERNAME_UPDATE.read(&body)?;
    Ok(ok_raw(users::update(&app, user.id, Changer::Owner, &input.object("")).await?))
}

// The user's own password; answers a new token pair.
async fn my_password_update(State(app): State<App>, Extension(user): Extension<User>, body: String) -> Answer {
    let input = MY_PASSWORD_UPDATE.read(&body)?;
    Ok(ok(users::password_update(&app, user.id, Changer::Owner, input.text("password")).await?))
}

// The user's own account, switched off, with the reason; only an admin switches it on again.
async fn my_account_deactivate(State(app): State<App>, Extension(user): Extension<User>, body: String) -> Answer {
    let input = MY_ACCOUNT_DEACTIVATE.read(&body)?;
    users::deactivate(&app, user.id, Changer::Owner, input.text("reason")).await?;
    Ok(ok("deactivated"))
}

// The user's own sessions, ended: every token made before now stops (`users::logout`).
async fn my_logout(State(app): State<App>, Extension(user): Extension<User>) -> Answer {
    users::logout(&app, user.id, Changer::Owner).await?;
    Ok(ok("logged out"))
}

// admin

// The server, the database and the traffic, as the monitor page shows them (`monitor.rs`).
async fn admin_monitor(State(app): State<App>, Query(query): Query<Vec<(String, String)>>) -> Answer {
    Ok(ok_raw(crate::function::monitor::report(&app, query).await?))
}

// One SQL statement of the caller's, run so that it can only read (`query.rs`): its rows, or
// the same as a CSV file.
async fn admin_query_read(State(app): State<App>, body: String) -> Answer {
    let input = QUERY.read(&body)?;
    Ok(ok_raw(crate::function::query::read(&app, input.text("query")).await?))
}

async fn admin_query_export(State(app): State<App>, body: String) -> Answer {
    let input = QUERY.read(&body)?;
    crate::function::query::export(&app, input.text("query")).await
}

// Another user's columns, the ones the route's entry allows; answers their row as it is now.
async fn admin_user_update(State(app): State<App>, Extension(user): Extension<User>, body: String) -> Answer {
    let input = admin_user_update_input().read(&body)?;
    let id = input.int("id");
    Ok(ok_raw(users::update(&app, id, Changer::Admin(user.id), &input.object("id")).await?))
}

// Another user's password. They log in again: their refresh tokens made before stop working.
async fn admin_user_password_update(State(app): State<App>, Extension(user): Extension<User>, body: String) -> Answer {
    let input = ADMIN_USER_PASSWORD_UPDATE.read(&body)?;
    users::password_update(&app, input.int("id"), Changer::Admin(user.id), input.text("password")).await?;
    Ok(ok("password updated"))
}

// The users, a page at a time: the columns, filter, order and limit the caller asks for; never
// the password. Which columns, and which other tables through `relation`, is the route's entry in
// `access.json`.
async fn user_read(app: &App, route: &str, query: Vec<(String, String)>) -> Answer {
    let request = crate::function::read::Request::read(query).map_err(|message| Failure::new(StatusCode::BAD_REQUEST, message))?;
    let tables = app.read.get(route).ok_or_else(|| Failure::new(StatusCode::NOT_FOUND, "the route reads no table"))?;
    let table = tables.get(crate::postgres::schema::TABLE_USERS).ok_or_else(|| Failure::new(StatusCode::NOT_FOUND, "table users is not written under this route in access.json"))?;
    Ok(ok_raw(crate::function::read::rows(&app.shared, tables, table, &request).await?))
}

async fn admin_user_read(State(app): State<App>, Query(query): Query<Vec<(String, String)>>) -> Answer {
    user_read(&app, crate::function::access::ADMIN_USER_READ, query).await
}

// public and private: the users as others may see them, never a deactivated one

async fn public_user_read(State(app): State<App>, Query(query): Query<Vec<(String, String)>>) -> Answer {
    user_read(&app, crate::function::access::PUBLIC_USER_READ, query).await
}

async fn private_user_read(State(app): State<App>, Query(query): Query<Vec<(String, String)>>) -> Answer {
    user_read(&app, crate::function::access::PRIVATE_USER_READ, query).await
}

// A new user: a login name, a password and a role. Answers their row.
async fn admin_user_create(State(app): State<App>, Extension(user): Extension<User>, body: String) -> Answer {
    let input = ADMIN_USER_CREATE.read(&body)?;
    Ok(ok_raw(users::create(&app, user.id, input.text("username"), input.text("password"), input.int("role")).await?))
}

// Another user's login name. Answers their row as it is now.
async fn admin_user_username_update(State(app): State<App>, Extension(user): Extension<User>, body: String) -> Answer {
    let input = ADMIN_USER_USERNAME_UPDATE.read(&body)?;
    let id = input.int("id");
    Ok(ok_raw(users::update(&app, id, Changer::Admin(user.id), &input.object("id")).await?))
}

// What another user may do inside their role: their permissions (the ids of the routes they may
// call where a route asks for one), written whole. Answers their row as it is now.
async fn admin_user_permission_update(State(app): State<App>, Extension(user): Extension<User>, body: String) -> Answer {
    let input = ADMIN_USER_PERMISSION_UPDATE.read(&body)?;
    let id = input.int("id");
    let given = input.object("id");
    permissions_check(&given["permissions"], &crate::router::middleware::permission_ids(&app.api))?;
    Ok(ok_raw(users::update(&app, id, Changer::Admin(user.id), &given).await?))
}

// Which set of users another user belongs to: their role. Its own route, so the permission to
// hand out permissions is not the permission to move a user to another role.
async fn admin_user_role_update(State(app): State<App>, Extension(user): Extension<User>, body: String) -> Answer {
    let input = ADMIN_USER_ROLE_UPDATE.read(&body)?;
    let id = input.int("id");
    Ok(ok_raw(users::update(&app, id, Changer::Admin(user.id), &input.object("id")).await?))
}

// A permission list is the ids of routes that ask for a permission, each a whole number, each
// once: anything else (a text, a fraction, an id no such route has) is a mistake, refused here.
fn permissions_check(permissions: &serde_json::Value, known: &[i32]) -> Result<(), Failure> {
    let refused = |message: String| Err(Failure::new(StatusCode::BAD_REQUEST, message));
    let mut seen = Vec::new();
    for item in permissions.as_array().into_iter().flatten() {
        let Some(id) = item.as_i64().filter(|_| item.is_i64() || item.is_u64()) else {
            return refused(format!("'permissions' must hold whole numbers, not {item}"));
        };
        if !i32::try_from(id).is_ok_and(|id| known.contains(&id)) {
            return refused(format!("'permissions' has an unknown id: {id} (no route with is_permission true has it)"));
        }
        if seen.contains(&id) {
            return refused(format!("'permissions' has {id} more than once"));
        }
        seen.push(id);
    }
    Ok(())
}

// Another user's account, switched off, with the reason.
async fn admin_user_deactivate(State(app): State<App>, Extension(user): Extension<User>, body: String) -> Answer {
    let input = ADMIN_USER_DEACTIVATE.read(&body)?;
    users::deactivate(&app, input.int("id"), Changer::Admin(user.id), input.text("reason")).await?;
    Ok(ok("deactivated"))
}

// A deactivated account, switched on again.
async fn admin_user_activate(State(app): State<App>, Extension(user): Extension<User>, body: String) -> Answer {
    let input = ADMIN_USER_ACTIVATE.read(&body)?;
    users::activate(&app, input.int("id"), user.id).await?;
    Ok(ok("activated"))
}

// Another user's sessions, ended: they log in again.
async fn admin_user_logout(State(app): State<App>, Extension(user): Extension<User>, body: String) -> Answer {
    let input = ADMIN_USER_LOGOUT.read(&body)?;
    users::logout(&app, input.int("id"), Changer::Admin(user.id)).await?;
    Ok(ok("logged out"))
}

#[cfg(test)]
mod tests {
    use super::*;

    // The defaults the API list shows for a read are the ones the read engine uses.
    #[test]
    fn the_read_defaults_shown_are_the_ones_used() {
        let default = |name: &str| READ.query.iter().find(|field| field.name == name).and_then(|field| field.default).map(Unsent::text);
        assert_eq!(default("limit"), Some(tuned().read_limit_default.to_string()));
        assert_eq!((default("column").as_deref(), default("order").as_deref()), (Some("*"), Some("id desc")));
        // every read and export shows the same three: the columns, the order, the limit
        for route in list().iter().filter(|route| route.key.ends_with("/user-read") || route.key.contains("/object-read/") || route.key.contains("/object-export/")) {
            for name in ["column", "order", "limit"] {
                assert!(route.input.query.iter().any(|field| field.name == name && field.default.is_some()), "'{}': '{name}' shows no default", route.key);
            }
        }
        let export = |name: &str| OBJECT_EXPORT.query.iter().find(|field| field.name == name).and_then(|field| field.default).map(Unsent::text);
        assert_eq!(export("limit"), Some(tuned().export_row_max.to_string()));
    }

    // What a route's path names between { } is what the route says it takes there.
    #[test]
    fn every_path_name_is_declared() {
        for route in list() {
            // `{*path}` takes the rest of the address
            let named: Vec<&str> = route.key.split('/').filter_map(|part| part.strip_prefix('{')?.strip_suffix('}')).map(|name| name.trim_start_matches('*')).collect();
            let declared: Vec<&str> = route.input.path.iter().map(|field| field.name).collect();
            assert_eq!(named, declared, "{}", route.key);
        }
    }

    // The fields of the two user updates are the columns their entries allow, each of its
    // column's kind: a column added to `users` is a field once the entry names it, with no code,
    // and never before.
    #[test]
    fn a_users_update_takes_the_columns_its_entry_allows() {
        let text = crate::core::repo_schema().replace(r#"{"name":"parent_id","datatype":"bigint","#, r#"{"name": "city", "datatype": "text", "is_not_null": false, "default": null, "identity": null, "old_name": null}, {"name": "tags", "datatype": "text[]", "is_not_null": false, "default": null, "identity": null, "old_name": null}, {"name": "parent_id", "datatype": "bigint","#);
        let schema = crate::postgres::schema::read(&text).expect("the schema with two more columns is accepted");
        let names = |access: &crate::function::access::Access, route: &str, first: &[Field]| users_update_fields(&schema, access, route, first).iter().map(|field| field.name).collect::<Vec<_>>();
        let shipped = crate::function::access::parse(&crate::core::repo_access(), &schema).expect("the repo's access.json is accepted");
        assert_eq!(names(&shipped, crate::function::access::MY_PROFILE_UPDATE, &[]), ["name", "email", "mobile"]);
        assert_eq!(names(&shipped, crate::function::access::ADMIN_USER_UPDATE, &[USER_ID]), ["id", "name", "email", "mobile", "parent_id"]);
        let mut whole: serde_json::Value = serde_json::from_str(&crate::core::repo_access()).unwrap();
        whole[crate::function::access::ADMIN_USER_UPDATE] = serde_json::json!({"users": {"allowed_column": ["name", "city", "tags", "parent_id"]}});
        let access = crate::function::access::parse(&whole.to_string(), &schema).expect("the changed access.json is accepted");
        let fields = users_update_fields(&schema, &access, crate::function::access::ADMIN_USER_UPDATE, &[USER_ID]);
        let kind = |name: &str| fields.iter().find(|field| field.name == name).map(|field| field.kind);
        assert!(kind("id") == Some(Kind::Int) && fields[0].is_required);
        assert!(kind("city") == Some(Kind::Text) && kind("tags") == Some(Kind::List));
        assert!(kind("parent_id") == Some(Kind::Int) && kind("name") == Some(Kind::Text) && kind("email").is_none());
        for never in crate::constant::SYSTEM_COLUMN.iter().filter(|name| **name != "id").chain(&crate::constant::USERS_SYSTEM_COLUMN).chain(&crate::constant::USERS_OWN_ROUTE_COLUMN) {
            assert!(kind(never).is_none(), "{never}");
        }
        // the owner's fields are their own entry's: what an admin was given is not theirs
        assert_eq!(names(&access, crate::function::access::MY_PROFILE_UPDATE, &[]), ["name", "email", "mobile"]);
    }
}
