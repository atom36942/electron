// Every route of Electron's own, added the way a project adds a route in code: each is a function
// of one shape (`project::Handler`), registered here by the name its entry in the repo's `api.json`
// gives as `code`. The entry also declares what the route takes (`input`), which is read and
// checked before the function runs (`input.rs`), for Electron's routes and a project's alike. A
// route function is thin: it takes its values from the call, calls one function of the subject's
// file (`function/users.rs`, `function/pgweb.rs`, ...) and returns its answer. The logic is never
// here. Every function registered is named by exactly one entry, and every entry names one, or
// a statement packed inside (the repo's `sql`): a route that is one statement has no function here.

pub mod input;
pub mod middleware;
pub mod openapi;
pub mod response;

use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{ConnectInfo, FromRequest, FromRequestParts, Path, Query, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{on, MethodFilter};
use axum::Router;
use serde_json::{Map, Value};

use crate::constant::{OBJECT_ID_KEY, OBJECT_MODE_BUFFER, OBJECT_MODE_KEY, OBJECT_MODE_NOW, REQUEST_BODY_BYTES_MAX};
use crate::function::object::{Import, Switch};
use crate::function::route::{Asked, Ready};
use crate::function::users::Changer;
use crate::function::access::{self, Route, Work};
use crate::function::{group, message, monitor, object, pgweb, read, users};
use crate::project::{Answer, Call, Handler};
use crate::router::input::Body;
use crate::router::middleware::{bearer, User};
use crate::router::response::{method_not_allowed, ok, ok_raw, route_not_found, Failure};
use crate::{postgres, App};

// What a route function returns, as a project's does.
type Done = Result<Answer, Failure>;

// Electron's functions, each under the name its entry gives as `code`.
pub fn electron() -> Vec<(&'static str, Handler)> {
    vec![
        // index
        named("index", index),
        named("health", health),
        named("info", info),
        named("openapi", openapi_document),
        named("signup", signup),
        named("login", login),
        named("token_refresh", token_refresh),
        // page: a page by its name, and every static file by its path
        named("page", page),
        named("static_file", static_file),
        // pgweb
        named("pgweb", pgweb_action),
        // public and private: the users as others may see them (the public one off in api.json until a project needs it)
        named("public_user_read", user_read),
        named("private_user_read", user_read),
        // the rows of a table written under the route in access.json; never `users`, which has its
        // own routes. What each does, and whether its rows are the caller's own, is its route in
        // `access::ROUTE`
        named("public_object_read", object_read),
        named("private_object_read", object_read),
        named("public_object_group", object_group),
        named("private_object_group", object_group),
        named("public_object_export", object_read),
        named("private_object_export", object_read),
        named("public_object_create", object_create),
        // my: the logged-in user; every route here needs the access token
        named("my_profile", my_profile),
        named("my_profile_update", my_profile_update),
        named("my_username_update", my_username_update),
        named("my_password_update", my_password_update),
        named("my_account_deactivate", my_account_deactivate),
        named("my_logout", my_logout),
        named("my_api_usage", my_api_usage),
        named("my_object_read", object_read),
        named("my_object_group", object_group),
        named("my_object_export", object_read),
        named("my_object_create", object_create),
        named("my_object_update", object_update),
        named("my_object_deactivate", object_switch),
        named("my_object_delete", object_delete),
        // messages between the caller and another user, named `user_id`: the two reads (to send
        // one, mark a conversation read and delete it are statements, the repo's `sql`)
        named("my_message_inbox", my_message_inbox),
        named("my_message_thread", my_message_thread),
        // admin: another user's row, named by `id` in the body; who may call is in api.json
        named("admin_monitor", admin_monitor),
        // SQL the caller writes, run read-only: the root role's alone
        named("admin_query_read", admin_query_read),
        named("admin_query_export", admin_query_export),
        named("admin_user_read", user_read),
        named("admin_user_create", admin_user_create),
        named("admin_user_update", admin_user_update),
        named("admin_user_password_update", admin_user_password_update),
        named("admin_user_username_update", |call| admin_user_column_update(call, "username")),
        named("admin_user_permission_update", admin_user_permission_update),
        named("admin_user_role_update", |call| admin_user_column_update(call, "role")),
        named("admin_user_deactivate", admin_user_deactivate),
        named("admin_user_activate", admin_user_activate),
        named("admin_user_logout", admin_user_logout),
        named("admin_object_read", object_read),
        named("admin_object_group", object_group),
        named("admin_object_export", object_read),
        named("admin_object_create", object_create),
        named("admin_object_update", object_update),
        named("admin_object_deactivate", object_switch),
        named("admin_object_activate", object_switch),
        named("admin_object_delete", object_delete),
        // a CSV file's rows, created, changed or removed in one call: the body may be large
        named("admin_object_import_create", object_import),
        named("admin_object_import_update", object_import),
        named("admin_object_import_delete", object_import),
    ]
}

// A function under its name, as `Project::route` registers a project's.
fn named<Function, Running>(name: &'static str, function: Function) -> (&'static str, Handler)
where
    Function: Fn(Call) -> Running + Send + Sync + 'static,
    Running: Future<Output = Done> + Send + 'static,
{
    (name, Arc::new(move |call| Box::pin(function(call))))
}

// The name of every function of Electron's: what the entries of the repo's `api.json` may name as `code`.
#[cfg(test)]
pub fn electron_names() -> Vec<String> {
    electron().into_iter().map(|(name, _)| name.to_string()).collect()
}

// Every route, Electron's and the project's, built from its entry, runs behind the one
// middleware; a path or method no route has never reaches it.
pub fn create(app: App, routes: Vec<Ready>) -> Router {
    routes
        .into_iter()
        .fold(Router::new(), |router, ready| add(router, &app, ready))
        .layer(axum::extract::DefaultBodyLimit::max(REQUEST_BODY_BYTES_MAX))
        .fallback(async || route_not_found())
        .method_not_allowed_fallback(async || method_not_allowed())
        // last, so it is around everything: the answers above for no route and no method too
        .layer(axum::middleware::from_fn_with_state(app.clone(), middleware::cors))
        .layer(axum::middleware::from_fn(middleware::outer))
        .with_state(app)
}

// One route, behind the middleware, which is handed the route it checks. A body that is a file
// may be as large as a file may be (`Route::body_bytes_max`), not as any other body.
fn add(router: Router<App>, app: &App, ready: Ready) -> Router<App> {
    let filter = MethodFilter::try_from(ready.route.method.clone()).expect("a standard HTTP method");
    let path = ready.route.path.clone();
    let checked = axum::middleware::from_fn_with_state((app.clone(), ready.route.clone()), middleware::check);
    let file_bytes_max = (ready.route.input.body == Body::File).then(|| ready.route.body_bytes_max());
    let ready = Arc::new(ready);
    let served = on(filter, move |State(app): State<App>, request: Request| {
        let ready = ready.clone();
        async move { serve(&app, &ready, request).await }
    });
    let served = match file_bytes_max {
        Some(bytes_max) => served.layer(axum::extract::DefaultBodyLimit::max(bytes_max)),
        None => served,
    };
    router.route(&path, served.route_layer(checked))
}

// A request taken apart for its route: the values of its path, its query string, who calls and
// its body, each only where the route reads it, and nothing copied. What cannot be read (a query
// string, a body over the limit) is refused before the route's own check.
async fn serve(app: &App, ready: &Ready, request: Request) -> Response {
    let input = &ready.route.input;
    let (mut parts, body) = request.into_parts();
    let path = if input.has_path() {
        match Path::<Vec<(String, String)>>::from_request_parts(&mut parts, app).await {
            Ok(Path(path)) => path,
            Err(refused) => return refused.into_response(),
        }
    } else {
        Vec::new()
    };
    let pairs = if input.reads_query() && parts.uri.query().is_some_and(|query| !query.is_empty()) {
        match Query::<Vec<(String, String)>>::try_from_uri(&parts.uri) {
            Ok(Query(pairs)) => pairs,
            Err(refused) => return refused.into_response(),
        }
    } else {
        Vec::new()
    };
    let user = parts.extensions.remove::<User>();
    let address = parts.extensions.get::<ConnectInfo<SocketAddr>>().map(|connected| connected.0);
    let head = std::mem::take(&mut parts.headers);
    let body = if input.body == Body::None {
        Bytes::new()
    } else {
        match Bytes::from_request(Request::from_parts(parts, body), app).await {
            Ok(body) => body,
            Err(refused) => return refused.into_response(),
        }
    };
    match crate::function::route::answer(app, ready, Asked { user, path, pairs, body, head, address }).await {
        Ok(response) => response,
        Err(failure) => failure.into_response(),
    }
}

// What the functions below share.

fn done(response: Response) -> Done {
    Ok(Answer::ready(response))
}

// A required text or whole number: there, because the route's input was checked.
fn text<'a>(call: &'a Call, name: &str) -> &'a str {
    call.text(name).unwrap_or_default()
}

fn int(call: &Call, name: &str) -> i64 {
    call.int(name).unwrap_or_default()
}

// The caller of a route with a token. (An entry changed to `is_token: false` has none.)
fn caller(call: &Call) -> Result<i64, Failure> {
    call.user().map(|user| user.id).ok_or_else(|| Failure::new(StatusCode::UNAUTHORIZED, "token missing"))
}

// The caller of an /admin route, whose permissions decide which users it reaches (`users::reach`).
fn admin(call: &Call) -> Result<&middleware::User, Failure> {
    call.user().ok_or_else(|| Failure::new(StatusCode::UNAUTHORIZED, "token missing"))
}

// Who the call is counted as, for a limit a route keeps itself (`middleware::counted`). Every
// call passed the middleware, which reads who connected, so it is there.
fn counted_as(call: &Call) -> Result<middleware::Counted, Failure> {
    let connecting = call.address().ok_or_else(|| {
        eprintln!("electron: route '{}' was called without the address that connected", call.key());
        Failure::internal()
    })?;
    Ok(middleware::counted(call.app().config.config_is_behind_proxy, call.user(), connecting, call.headers()))
}

// One value of the body as the object a users update takes: the column and its new value.
fn column(call: &mut Call, name: &str) -> Map<String, Value> {
    call.take(name).map(|value| (name.to_string(), value)).into_iter().collect()
}

// How many rows a write changed, under the word for what was done to them (`{"deleted": 2}`).
fn counted(word: &str, rows: impl Into<Value>) -> Response {
    ok(Map::from_iter([(word.to_string(), rows.into())]))
}

// index

// The server is running. Touches nothing else.
// `config_root_page` names a page: `/` is that page; `none`: the server only says it is there.
async fn index(call: Call) -> Done {
    let app = call.app();
    match app.page.get(&app.config.config_root_page) {
        Some(page) => done(page.answer(call.headers())),
        None => done(ok("ok")),
    }
}

// The server can do its work: Postgres answers. Asked on the health check's own connection, so
// a pool busy to its last connection does not make a running server look down.
async fn health(call: Call) -> Done {
    if let Err(error) = postgres::ping(&call.app().health).await {
        eprintln!("electron: {error}");
        return Err(Failure::new(StatusCode::SERVICE_UNAVAILABLE, "postgres cannot be reached"));
    }
    done(ok("ok"))
}

// What a page needs to know of the server before it shows anything: its version, the roles
// anyone may sign up as, the words for the codes columns hold (`core::label`), and the routes
// that ask for a permission, by id.
async fn info(call: Call) -> Done {
    done(call.app().info.answer(call.headers()))
}

// The API list, in the OpenAPI format: what the API page and other tools read.
async fn openapi_document(call: Call) -> Done {
    done(call.app().openapi.answer(call.headers()))
}

// A new user, logged in at once.
async fn signup(call: Call) -> Done {
    done(ok(users::signup(call.app(), text(&call, "username"), text(&call, "password"), int(&call, "role")).await?))
}

// A token pair for a username, password and role.
async fn login(call: Call) -> Done {
    done(ok(users::login(call.app(), text(&call, "username"), text(&call, "password"), int(&call, "role")).await?))
}

// A new token pair for the refresh token in the Authorization header. Like login, it takes a
// credential and answers tokens, so it is not under /my: the access token may have ended.
async fn token_refresh(call: Call) -> Done {
    done(ok(users::token_refresh(call.app(), bearer(call.headers())?).await?))
}

// page

// A page: one packed inside the program, or one of the project's own (`function/page.rs`).
async fn page(call: Call) -> Done {
    match call.app().page.get(text(&call, "name")) {
        Some(page) => done(page.answer(call.headers())),
        None => Err(Failure::new(StatusCode::NOT_FOUND, "page not found")),
    }
}

// A static file by its path: one of the project's `static` folder (what its pages link), or one
// of Electron's own pages.
async fn static_file(call: Call) -> Done {
    match call.app().file.get(text(&call, "path")) {
        Some(file) => done(file.answer(call.headers())),
        None => Err(Failure::new(StatusCode::NOT_FOUND, "file not found")),
    }
}

// pgweb

// One PgWeb action, named in the body; the body's other keys are the action's own.
async fn pgweb_action(mut call: Call) -> Done {
    // behind a proxy every request comes from the proxy, so "from this machine" cannot be told:
    // PgWeb is a tool for the machine that runs the server, and says so (`Pgweb::local_only`)
    let Some(address) = call.address().filter(|_| !call.app().config.config_is_behind_proxy) else { return Err(call.app().pgweb.local_only()) };
    let body = Value::Object(call.take_rest());
    done(pgweb::action(&call.app().pgweb, address, call.headers(), text(&call, "action"), &body).await?)
}

// object: the rows of a table written under the route in access.json, which names its rules by
// the route's key

// The route in `access::ROUTE` of an object function: its work and whether its rows are the caller's.
fn object_route(call: &Call) -> &'static Route {
    access::route(call.key()).expect("every object route of Electron's is in access::ROUTE")
}

// What a read takes in its query string. An export is a read without pages or relations: its
// entry takes neither.
fn read_request(call: &mut Call, is_export: bool) -> read::Request {
    let (after, relation) = if is_export { (None, None) } else { (call.take_text("after"), call.take_text("relation")) };
    read::Request { column: call.take_text("column"), filter: call.take_text("filter"), order: call.take_text("order"), limit: call.int("limit").map(|limit| limit.to_string()), after, relation, owner: None, is_export }
}

// On a /my route, the owner column the caller names (`owner`); only those routes take one.
fn owner_named<'a>(call: &'a Call, route: &Route) -> Option<&'a str> {
    if route.is_owned { call.text("owner") } else { None }
}

// On a /my route, the column that says a row is the caller's (the one `owner` names, or the
// table's first) with the caller: only those rows are read.
fn owned(call: &Call, route: &Route, listed: &[String]) -> Result<Option<(String, i64)>, Failure> {
    if !route.is_owned {
        return Ok(None);
    }
    Ok(Some((object::owner_of(listed, owner_named(call, route))?.to_string(), caller(call)?)))
}

// The rows of a table, a page at a time, or the same read sent as a CSV file: every row found,
// passed on as Postgres writes it.
async fn object_read(mut call: Call) -> Done {
    let route = object_route(&call);
    let is_export = route.work == Work::Export;
    let mut request = read_request(&mut call, is_export);
    let (app, name) = (call.app(), text(&call, "table"));
    if name == crate::postgres::schema::TABLE_USERS {
        return Err(Failure::bad_request(format!("table '{name}' has its own routes (user-read)")));
    }
    let tables = app.read.get(call.key()).ok_or_else(|| Failure::new(StatusCode::NOT_FOUND, "the route reads no table"))?;
    let table = tables.get(name).ok_or_else(|| Failure::bad_request(format!("table '{name}' cannot be read")))?;
    request.owner = owned(&call, route, &table.owner)?;
    if is_export {
        let copy_sql = read::export_sql(table, tables, &request).map_err(Failure::bad_request)?;
        return done(crate::function::export::csv(&app.pool, copy_sql, name, false, counted_as(&call)?).await?);
    }
    done(ok_raw(read::rows(&app.shared, tables, table, &request).await?))
}

// The rows of a table counted by the values of columns; the caller's own on /my. (`users` is
// never under a group route: startup refuses it there.)
async fn object_group(mut call: Call) -> Done {
    let route = object_route(&call);
    let mut request = group::Request { group: call.take_text("group"), sum: call.take_text("sum"), avg: call.take_text("avg"), min: call.take_text("min"), max: call.take_text("max"), filter: call.take_text("filter"), limit: call.int("limit").map(|limit| limit.to_string()), owner: None };
    let (app, name) = (call.app(), text(&call, "table"));
    let table = app.read.get(call.key()).and_then(|tables| tables.get(name)).ok_or_else(|| Failure::bad_request(format!("table '{name}' cannot be read")))?;
    request.owner = owned(&call, route, &table.owner)?;
    done(ok_raw(group::groups(&app.pool, table, &request).await?))
}

// New rows of a table: its columns in the body, which is checked against the table's own fields
// (`object.rs`). `mode` in the query string: `now` (when not sent), or `buffer`: written later
// with other rows, where the table's entry in access.json has `buffer_rows`. Answers the row.
async fn object_create(mut call: Call) -> Done {
    let is_buffered = match call.text(OBJECT_MODE_KEY) {
        None | Some(OBJECT_MODE_NOW) => false,
        Some(OBJECT_MODE_BUFFER) => true,
        Some(_) => return Err(Failure::bad_request(format!("'{OBJECT_MODE_KEY}' is {OBJECT_MODE_NOW} or {OBJECT_MODE_BUFFER}"))),
    };
    let given = call.take_rest();
    done(ok_raw(object::create(call.app(), object_route(&call), text(&call, "table"), given, call.user().map(|user| user.id), is_buffered).await?))
}

// A row that is there, changed: the table's key (`id`) in the body with the columns to change. On
// /my, `owner` in the query string as for a read. Answers the row as it is now.
async fn object_update(mut call: Call) -> Done {
    let route = object_route(&call);
    let given = call.take_rest();
    done(ok_raw(object::update(call.app(), route, text(&call, "table"), given, caller(&call)?, owner_named(&call, route)).await?))
}

// Rows switched off or on again: their keys in the body, a list (`{"id": [5, 6, 7]}`), and
// nothing else. Only an admin switches a row on again, as for a user. Answers how many.
async fn object_switch(call: Call) -> Done {
    let route = object_route(&call);
    let Work::Switch(to) = route.work else { unreachable!("'{}' switches no rows", route.key) };
    let ids = call.value(OBJECT_ID_KEY).and_then(Value::as_array).ok_or_else(|| Failure::bad_request(format!("'{OBJECT_ID_KEY}' must be a list")))?;
    let changed = object::switch(call.app(), route, text(&call, "table"), ids, to, caller(&call)?, owner_named(&call, route)).await?;
    done(counted(if to == Switch::Off { "deactivated" } else { "activated" }, changed))
}

// Rows removed: their keys in the query string, comma separated (a DELETE has no body a proxy
// must keep). Answers how many.
async fn object_delete(call: Call) -> Done {
    let route = object_route(&call);
    let removed = object::delete(call.app(), route, text(&call, "table"), text(&call, OBJECT_ID_KEY), caller(&call)?, owner_named(&call, route)).await?;
    done(counted("deleted", removed))
}

// A CSV file's rows written to a table in one call, all or none; answers how many, under the
// word for what was done to them.
async fn object_import(mut call: Call) -> Done {
    let route = object_route(&call);
    let Work::Import(mode) = route.work else { unreachable!("'{}' imports no file", route.key) };
    let file = call.take_file();
    let rows = object::import(call.app(), route, text(&call, "table"), mode, file, caller(&call)?).await?;
    let word = match mode {
        Import::Create => "created",
        Import::Update => "updated",
        Import::Delete => "deleted",
    };
    done(counted(word, rows))
}

// message: between the caller and another user (`message.rs`)

async fn my_message_inbox(call: Call) -> Done {
    done(ok_raw(message::inbox(call.app(), caller(&call)?, call.int("limit"), call.int("after")).await?))
}

async fn my_message_thread(call: Call) -> Done {
    done(ok_raw(message::thread(call.app(), caller(&call)?, int(&call, "user_id"), call.int("limit"), call.int("after")).await?))
}

// my

// The caller's own calls of the last `day` days, counted by route (`monitor.rs`).
async fn my_api_usage(call: Call) -> Done {
    done(ok_raw(monitor::usage(call.app(), caller(&call)?, call.int("day")).await?))
}

// The user's own row.
async fn my_profile(call: Call) -> Done {
    done(ok_raw(users::profile(call.app(), caller(&call)?).await?))
}

// The user's own profile columns: the body's keys, each a column `access.json` allows for the
// route (`allowed_column`). Answers the row as it is now.
async fn my_profile_update(mut call: Call) -> Done {
    let given = call.take_rest();
    input::check(&call.app().users.my_update, &given)?;
    done(ok_raw(users::update(call.app(), caller(&call)?, Changer::Owner, &given).await?))
}

// The user's own login name: what they log in with, so its own route, apart from the profile.
// The rules of the table hold (lowercase, not taken in the role). Answers their row.
async fn my_username_update(mut call: Call) -> Done {
    let given = column(&mut call, "username");
    done(ok_raw(users::update(call.app(), caller(&call)?, Changer::Owner, &given).await?))
}

// The user's own password; answers a new token pair.
async fn my_password_update(call: Call) -> Done {
    done(ok(users::password_update(call.app(), caller(&call)?, Changer::Owner, text(&call, "password")).await?))
}

// The user's own account, switched off, with the reason; only an admin switches it on again.
async fn my_account_deactivate(call: Call) -> Done {
    users::deactivate(call.app(), caller(&call)?, Changer::Owner, text(&call, "reason")).await?;
    done(ok("deactivated"))
}

// The user's own sessions, ended: every token made before now stops (`users::logout`).
async fn my_logout(call: Call) -> Done {
    users::logout(call.app(), caller(&call)?, Changer::Owner).await?;
    done(ok("logged out"))
}

// admin

// The server, the database and the traffic, as the monitor page shows them (`monitor.rs`): one
// view of it, and for its users view the step it counts over time by.
async fn admin_monitor(call: Call) -> Done {
    done(ok_raw(monitor::report(call.app(), text(&call, "view"), call.text("group")).await?))
}

// One SQL statement of the caller's, run so that it can only read (`query.rs`): its rows, or
// the same as a CSV file.
async fn admin_query_read(call: Call) -> Done {
    done(ok_raw(crate::function::query::read(call.app(), text(&call, "query")).await?))
}

async fn admin_query_export(call: Call) -> Done {
    done(crate::function::query::export(call.app(), text(&call, "query"), counted_as(&call)?).await?)
}

// The users, a page at a time: the columns, filter, order and limit the caller asks for; never
// the password. Which columns, and which other tables through `relation`, is the route's entry in
// `access.json`. For others (/public, /private) never a deactivated one.
async fn user_read(mut call: Call) -> Done {
    let request = read_request(&mut call, false);
    let app = call.app();
    let tables = app.read.get(call.key()).ok_or_else(|| Failure::new(StatusCode::NOT_FOUND, "the route reads no table"))?;
    let table = tables.get(crate::postgres::schema::TABLE_USERS).ok_or_else(|| Failure::new(StatusCode::NOT_FOUND, "table users is not written under this route in access.json"))?;
    done(ok_raw(read::rows(&app.shared, tables, table, &request).await?))
}

// A new user: a login name, a password and a role. Answers their row.
async fn admin_user_create(call: Call) -> Done {
    done(ok_raw(users::create(call.app(), caller(&call)?, text(&call, "username"), text(&call, "password"), int(&call, "role")).await?))
}

// Another user's columns: the body's keys beside `id`, each a column the route's entry in
// `access.json` allows. Answers their row as it is now.
async fn admin_user_update(mut call: Call) -> Done {
    let given = call.take_rest();
    input::check(&call.app().users.admin_update, &given)?;
    done(ok_raw(users::update(call.app(), int(&call, "id"), Changer::Admin(admin(&call)?), &given).await?))
}

// Another user's password. They log in again: their refresh tokens made before stop working.
async fn admin_user_password_update(call: Call) -> Done {
    users::password_update(call.app(), int(&call, "id"), Changer::Admin(admin(&call)?), text(&call, "password")).await?;
    done(ok("password updated"))
}

// One column of another user that has a route of its own: their login name, or their role (which
// set of users they belong to: its own route, so the permission to hand out permissions is not
// the permission to move a user to another role). Answers their row as it is now.
async fn admin_user_column_update(mut call: Call, name: &'static str) -> Done {
    let given = column(&mut call, name);
    done(ok_raw(users::update(call.app(), int(&call, "id"), Changer::Admin(admin(&call)?), &given).await?))
}

// What another user may do inside their role: their permissions (the ids of the routes they may
// call where a route asks for one), written whole; an admin other than the root user gives only
// permissions it holds (`users::grant_check`). Answers their row as it is now.
async fn admin_user_permission_update(mut call: Call) -> Done {
    let given = column(&mut call, "permissions");
    permissions_check(&given["permissions"], &middleware::permission_ids(&call.app().api))?;
    let given_ids: Vec<i32> = given["permissions"].as_array().into_iter().flatten().filter_map(Value::as_i64).filter_map(|id| i32::try_from(id).ok()).collect();
    users::grant_check(admin(&call)?, &given_ids)?;
    done(ok_raw(users::update(call.app(), int(&call, "id"), Changer::Admin(admin(&call)?), &given).await?))
}

// A permission list is the ids of routes that ask for a permission, each once (that each is a
// whole number is its datatype's to say, checked with the route's input): an id no such route
// has is a mistake, refused here.
fn permissions_check(permissions: &Value, known: &[i32]) -> Result<(), Failure> {
    let mut seen = Vec::new();
    for id in permissions.as_array().into_iter().flatten().filter_map(Value::as_i64) {
        if !i32::try_from(id).is_ok_and(|id| known.contains(&id)) {
            return Err(Failure::bad_request(format!("'permissions' has an unknown id: {id} (no route with is_permission true has it)")));
        }
        if seen.contains(&id) {
            return Err(Failure::bad_request(format!("'permissions' has {id} more than once")));
        }
        seen.push(id);
    }
    Ok(())
}

// Another user's account, switched off, with the reason.
async fn admin_user_deactivate(call: Call) -> Done {
    users::deactivate(call.app(), int(&call, "id"), Changer::Admin(admin(&call)?), text(&call, "reason")).await?;
    done(ok("deactivated"))
}

// A deactivated account, switched on again.
async fn admin_user_activate(call: Call) -> Done {
    users::activate(call.app(), int(&call, "id"), admin(&call)?).await?;
    done(ok("activated"))
}

// Another user's sessions, ended: they log in again.
async fn admin_user_logout(call: Call) -> Done {
    users::logout(call.app(), int(&call, "id"), Changer::Admin(admin(&call)?)).await?;
    done(ok("logged out"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::router::input::Place;

    // The closed loop of Electron's own work: every entry of its api.json names a function
    // registered here or a statement packed inside, and each of those is named by exactly one entry.
    #[test]
    fn every_function_of_electrons_is_the_work_of_one_entry() {
        let (names, statements) = (electron_names(), crate::core::statement_names());
        for (position, name) in names.iter().enumerate() {
            assert!(!names[..position].contains(name), "'{name}' is registered twice");
        }
        let written = crate::load::repo_routes();
        assert_eq!(written.len(), names.len() + statements.len());
        assert_eq!(crate::function::route::together(&written, &names, &[], &statements), Vec::<String>::new());
        // one taken out of either side is named
        assert_eq!(crate::function::route::together(&written, &names[1..], &[], &statements), ["'GET /': code 'index' is not a function of Electron's: router/mod.rs registers each by its name"]);
        assert_eq!(crate::function::route::together(&written[1..], &names, &[], &statements), ["Electron's function 'index' is registered (router/mod.rs) and no entry of its api.json names it: a route is served only with its entry"]);
        assert_eq!(crate::function::route::together(&written, &names, &[], &statements[1..]), ["'POST /my/message-send': sql 'my_message_send' is not a statement of Electron's: core.rs packs each by its name"]);
        let without: Vec<_> = crate::load::repo_routes().into_iter().filter(|written| written.route.key != "POST /my/message-send").collect();
        assert_eq!(crate::function::route::together(&without, &names, &[], &statements), ["Electron's statement 'my_message_send' is packed (core.rs) and no entry of its api.json names it: a statement is the work of one route"]);
    }

    // What a route's key names between { } is what its entry says it takes from the path, and
    // every other value says the query string or the body.
    #[test]
    fn every_path_name_is_declared() {
        for written in crate::load::repo_routes() {
            let route = &written.route;
            // `{*path}` takes the rest of the address
            let named: Vec<&str> = route.key.split('/').filter_map(|part| part.strip_prefix('{')?.strip_suffix('}')).map(|name| name.trim_start_matches('*')).collect();
            let declared: Vec<&str> = route.input.taken.iter().filter(|taken| taken.place == Place::Path).map(|taken| taken.name.as_str()).collect();
            assert_eq!(named, declared, "{}", route.key);
            assert!(route.is_core, "{}", route.key);
        }
    }

    // The two user updates take the columns their entries in access.json allow, each of its
    // column's kind: a column added to `users` is a field once the entry names it, with no code,
    // and never before.
    #[test]
    fn a_users_update_takes_the_columns_its_entry_allows() {
        use crate::function::access::{parse, users_update_taken, ADMIN_USER_UPDATE, MY_PROFILE_UPDATE};
        use crate::router::input::Kind;
        let text = crate::core::repo_schema().replace(r#"{"name":"parent_id","datatype":"bigint","#, r#"{"name": "city", "datatype": "text", "is_not_null": false, "default": null, "identity": null, "old_name": null}, {"name": "tags", "datatype": "text[]", "is_not_null": false, "default": null, "identity": null, "old_name": null}, {"name": "parent_id", "datatype": "bigint","#);
        let schema = crate::postgres::schema::read(&text).expect("the schema with two more columns is accepted");
        let names = |access: &crate::function::access::Access, route: &str| users_update_taken(access, &schema, route).iter().map(|field| field.name.clone()).collect::<Vec<_>>();
        let shipped = parse(&crate::core::repo_access(), &schema).expect("the repo's access.json is accepted");
        assert_eq!(names(&shipped, MY_PROFILE_UPDATE), ["name", "email", "mobile"]);
        assert_eq!(names(&shipped, ADMIN_USER_UPDATE), ["name", "email", "mobile", "parent_id"]);
        let mut whole: Value = serde_json::from_str(&crate::core::repo_access()).unwrap();
        whole[ADMIN_USER_UPDATE] = serde_json::json!({"users": {"allowed_column": ["name", "city", "tags", "parent_id"]}});
        let access = parse(&whole.to_string(), &schema).expect("the changed access.json is accepted");
        let fields = users_update_taken(&access, &schema, ADMIN_USER_UPDATE);
        let kind = |name: &str| fields.iter().find(|field| field.name == name).map(|field| Kind::of(&field.datatype));
        assert!(kind("city") == Some(Kind::Text) && kind("tags") == Some(Kind::List) && fields.iter().all(|field| !field.is_required && field.place == Place::Body));
        assert!(kind("parent_id") == Some(Kind::Int) && kind("name") == Some(Kind::Text) && kind("email").is_none());
        // the row is named by `id`, which the route's entry declares: never one of the columns
        for never in crate::constant::SYSTEM_COLUMN.iter().chain(&crate::constant::USERS_SYSTEM_COLUMN).chain(&crate::constant::USERS_OWN_ROUTE_COLUMN) {
            assert!(kind(never).is_none(), "{never}");
        }
        let admin = crate::load::repo_routes().into_iter().find(|written| written.route.key == ADMIN_USER_UPDATE).expect("the route has its entry");
        assert!(admin.route.input.is_open && admin.route.input.taken.iter().map(|taken| (taken.name.as_str(), taken.is_required)).collect::<Vec<_>>() == [("id", true)]);
        // the owner's fields are their own entry's: what an admin was given is not theirs
        assert_eq!(names(&access, MY_PROFILE_UPDATE), ["name", "email", "mobile"]);
    }

    #[test]
    fn a_permission_list_names_known_ids_each_once() {
        let checked = |permissions: Value| permissions_check(&permissions, &[12, 15]).map_err(|failure| failure.1);
        assert_eq!(checked(serde_json::json!([15, 12])), Ok(()));
        assert_eq!(checked(serde_json::json!([])), Ok(()));
        assert_eq!(checked(serde_json::json!([9])).unwrap_err(), "'permissions' has an unknown id: 9 (no route with is_permission true has it)");
        assert_eq!(checked(serde_json::json!([15, 15])).unwrap_err(), "'permissions' has 15 more than once");
    }
}
