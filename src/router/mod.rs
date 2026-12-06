// Electron's own routes, registered as a project's: each a thin `project::Handler` under the `code` its api.json entry names; input checked before it runs (`input.rs`); logic in `function/*`, never here.
// Closed loop: each function named by exactly one entry, each entry names one or a packed statement (`sql`).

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

type Done = Result<Answer, Failure>;

pub fn electron() -> Vec<(&'static str, Handler)> {
    vec![
        named("index", index),
        named("health", health),
        named("info", info),
        named("openapi", openapi_document),
        named("signup", signup),
        named("login", login),
        named("token_refresh", token_refresh),
        named("page", page),
        named("static_file", static_file),
        named("pgweb", pgweb_action),
        // public one off in api.json until a project needs it
        named("public_user_read", user_read),
        named("private_user_read", user_read),
        // never `users` (own routes); each one's work and owner rule: `access::ROUTE`
        named("public_object_read", object_read),
        named("private_object_read", object_read),
        named("public_object_group", object_group),
        named("private_object_group", object_group),
        named("public_object_export", object_read),
        named("private_object_export", object_read),
        named("public_object_create", object_create),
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
        // reads only; send, mark read, delete are packed statements (`sql`)
        named("my_message_inbox", my_message_inbox),
        named("my_message_thread", my_message_thread),
        named("admin_monitor", admin_monitor),
        // root role only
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
        named("admin_job_run", admin_job_run),
        named("admin_job_read", admin_job_read),
        named("admin_object_read", object_read),
        named("admin_object_group", object_group),
        named("admin_object_export", object_read),
        named("admin_object_create", object_create),
        named("admin_object_update", object_update),
        named("admin_object_deactivate", object_switch),
        named("admin_object_activate", object_switch),
        named("admin_object_delete", object_delete),
        named("admin_object_import_create", object_import),
        named("admin_object_import_update", object_import),
        named("admin_object_import_delete", object_import),
    ]
}

fn named<Function, Running>(name: &'static str, function: Function) -> (&'static str, Handler)
where
    Function: Fn(Call) -> Running + Send + Sync + 'static,
    Running: Future<Output = Done> + Send + 'static,
{
    (name, Arc::new(move |call| Box::pin(function(call))))
}

#[cfg(test)]
pub fn electron_names() -> Vec<String> {
    electron().into_iter().map(|(name, _)| name.to_string()).collect()
}

pub fn create(app: App, routes: Vec<Ready>) -> Router {
    routes
        .into_iter()
        .fold(Router::new(), |router, ready| add(router, &app, ready))
        .layer(axum::extract::DefaultBodyLimit::max(REQUEST_BODY_BYTES_MAX))
        .fallback(async || route_not_found())
        .method_not_allowed_fallback(async || method_not_allowed())
        // last = outermost: wraps the no-route and no-method answers too
        .layer(axum::middleware::from_fn_with_state(app.clone(), middleware::cors))
        .layer(axum::middleware::from_fn(middleware::outer))
        .with_state(app)
}

// a file body may be up to `Route::body_bytes_max`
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

// reads only what the route reads, no copies; an unreadable query string or over-limit body is refused before the route's check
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


fn done(response: Response) -> Done {
    Ok(Answer::ready(response))
}

// there: input already checked
fn text<'a>(call: &'a Call, name: &str) -> &'a str {
    call.text(name).unwrap_or_default()
}

fn int(call: &Call, name: &str) -> i64 {
    call.int(name).unwrap_or_default()
}

// none if an entry is changed to `is_token: false`
fn caller(call: &Call) -> Result<i64, Failure> {
    call.user().map(|user| user.id).ok_or_else(|| Failure::new(StatusCode::UNAUTHORIZED, "token missing"))
}

// its permissions decide which users it reaches (`users::reach`)
fn admin(call: &Call) -> Result<&middleware::User, Failure> {
    call.user().ok_or_else(|| Failure::new(StatusCode::UNAUTHORIZED, "token missing"))
}

// for a limit a route keeps itself (`middleware::counted`); always set: the middleware read who connected
fn counted_as(call: &Call) -> Result<middleware::Counted, Failure> {
    let connecting = call.address().ok_or_else(|| {
        eprintln!("electron: route '{}' was called without the address that connected", call.key());
        Failure::internal()
    })?;
    Ok(middleware::counted(call.app().config.is_behind_proxy, call.user(), connecting, call.headers()))
}

fn column(call: &mut Call, name: &str) -> Map<String, Value> {
    call.take(name).map(|value| (name.to_string(), value)).into_iter().collect()
}

// e.g. `{"deleted": 2}`
fn counted(word: &str, rows: impl Into<Value>) -> Response {
    ok(Map::from_iter([(word.to_string(), rows.into())]))
}


// touches nothing else; `server.root_page` names the page for `/`; null: only says it is up
async fn index(call: Call) -> Done {
    let app = call.app();
    match app.config.root_page.as_ref().and_then(|page| app.page.get(page)) {
        Some(page) => done(page.answer(call.headers())),
        None => done(ok("ok")),
    }
}

// on the health check's own connection: a pool busy to its last connection must not look down
async fn health(call: Call) -> Done {
    if let Err(error) = postgres::ping(&call.app().health).await {
        eprintln!("electron: {error}");
        return Err(Failure::new(StatusCode::SERVICE_UNAVAILABLE, "postgres cannot be reached"));
    }
    done(ok("ok"))
}

async fn info(call: Call) -> Done {
    done(call.app().info.answer(call.headers()))
}

async fn openapi_document(call: Call) -> Done {
    done(call.app().openapi.answer(call.headers()))
}

async fn signup(call: Call) -> Done {
    done(ok(users::signup(call.app(), text(&call, "username"), text(&call, "password"), int(&call, "role")).await?))
}

async fn login(call: Call) -> Done {
    done(ok(users::login(call.app(), text(&call, "username"), text(&call, "password"), int(&call, "role")).await?))
}

// not under /my: like login it takes a credential, and the access token may have expired
async fn token_refresh(call: Call) -> Done {
    done(ok(users::token_refresh(call.app(), bearer(call.headers())?).await?))
}


// packed or the project's own (`function/page.rs`)
async fn page(call: Call) -> Done {
    match call.app().page.get(text(&call, "name")) {
        Some(page) => done(page.answer(call.headers())),
        None => Err(Failure::new(StatusCode::NOT_FOUND, "page not found")),
    }
}

// project's `static` folder or Electron's own pages
async fn static_file(call: Call) -> Done {
    match call.app().file.get(text(&call, "path")) {
        Some(file) => done(file.answer(call.headers())),
        None => Err(Failure::new(StatusCode::NOT_FOUND, "file not found")),
    }
}


async fn pgweb_action(mut call: Call) -> Done {
    // behind a proxy every request comes from the proxy, so local cannot be told: refuse (`Pgweb::local_only`)
    let Some(address) = call.address().filter(|_| !call.app().config.is_behind_proxy) else { return Err(call.app().pgweb.local_only()) };
    let body = Value::Object(call.take_rest());
    done(pgweb::action(&call.app().pgweb, address, call.headers(), text(&call, "action"), &body).await?)
}


fn object_route(call: &Call) -> &'static Route {
    access::route(call.key()).expect("every object route of Electron's is in access::ROUTE")
}

// an export: no pages or relations (its entry takes neither)
fn read_request(call: &mut Call, is_export: bool) -> read::Request {
    let (after, relation) = if is_export { (None, None) } else { (call.take_text("after"), call.take_text("relation")) };
    read::Request { column: call.take_text("column"), filter: call.take_text("filter"), order: call.take_text("order"), limit: call.int("limit").map(|limit| limit.to_string()), after, relation, owner: None, is_export }
}

fn owner_named<'a>(call: &'a Call, route: &Route) -> Option<&'a str> {
    if route.is_owned { call.text("owner") } else { None }
}

// /my: only rows whose owner column (`owner` or the table's first) is the caller
fn owned(call: &Call, route: &Route, listed: &[String]) -> Result<Option<(String, i64)>, Failure> {
    if !route.is_owned {
        return Ok(None);
    }
    Ok(Some((object::owner_of(listed, owner_named(call, route))?.to_string(), caller(call)?)))
}

// a page, or the CSV export: every row, as Postgres writes it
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

// the caller's own on /my; `users` never here: startup refuses it
async fn object_group(mut call: Call) -> Done {
    let route = object_route(&call);
    let mut request = group::Request { group: call.take_text("group"), sum: call.take_text("sum"), avg: call.take_text("avg"), min: call.take_text("min"), max: call.take_text("max"), filter: call.take_text("filter"), limit: call.int("limit").map(|limit| limit.to_string()), owner: None };
    let (app, name) = (call.app(), text(&call, "table"));
    let table = app.read.get(call.key()).and_then(|tables| tables.get(name)).ok_or_else(|| Failure::bad_request(format!("table '{name}' cannot be read")))?;
    request.owner = owned(&call, route, &table.owner)?;
    done(ok_raw(group::groups(&app.pool, table, &request).await?))
}

// body checked against the table's fields (`object.rs`); `mode`: `now` (default) or `buffer` (written later in a batch, needs `buffer_rows` in the table's access rule)
async fn object_create(mut call: Call) -> Done {
    let is_buffered = match call.text(OBJECT_MODE_KEY) {
        None | Some(OBJECT_MODE_NOW) => false,
        Some(OBJECT_MODE_BUFFER) => true,
        Some(_) => return Err(Failure::bad_request(format!("'{OBJECT_MODE_KEY}' is {OBJECT_MODE_NOW} or {OBJECT_MODE_BUFFER}"))),
    };
    let given = call.take_rest();
    done(ok_raw(object::create(call.app(), object_route(&call), text(&call, "table"), given, call.user().map(|user| user.id), is_buffered).await?))
}

// `id` in the body; /my: `owner` in the query string as for a read
async fn object_update(mut call: Call) -> Done {
    let route = object_route(&call);
    let given = call.take_rest();
    done(ok_raw(object::update(call.app(), route, text(&call, "table"), given, caller(&call)?, owner_named(&call, route)).await?))
}

// body only `{"id": [..]}`; only an admin switches a row on again
async fn object_switch(call: Call) -> Done {
    let route = object_route(&call);
    let Work::Switch(to) = route.work else { unreachable!("'{}' switches no rows", route.key) };
    let ids = call.value(OBJECT_ID_KEY).and_then(Value::as_array).ok_or_else(|| Failure::bad_request(format!("'{OBJECT_ID_KEY}' must be a list")))?;
    let changed = object::switch(call.app(), route, text(&call, "table"), ids, to, caller(&call)?, owner_named(&call, route)).await?;
    done(counted(if to == Switch::Off { "deactivated" } else { "activated" }, changed))
}

// keys in the query string, comma separated: a proxy may drop a DELETE body
async fn object_delete(call: Call) -> Done {
    let route = object_route(&call);
    let removed = object::delete(call.app(), route, text(&call, "table"), text(&call, OBJECT_ID_KEY), caller(&call)?, owner_named(&call, route)).await?;
    done(counted("deleted", removed))
}

// all or none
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


async fn my_api_usage(call: Call) -> Done {
    done(ok_raw(monitor::usage(call.app(), caller(&call)?, call.int("day")).await?))
}

async fn my_profile(call: Call) -> Done {
    done(ok_raw(users::profile(call.app(), caller(&call)?).await?))
}

// body keys: columns the route's `access` allows (`allowed_column`)
async fn my_profile_update(mut call: Call) -> Done {
    let given = call.take_rest();
    input::check(&call.app().users.my_update, &given)?;
    done(ok_raw(users::update(call.app(), caller(&call)?, Changer::Owner, &given).await?))
}

// own route, apart from the profile: it is the login; table rules hold (lowercase, unique in the role)
async fn my_username_update(mut call: Call) -> Done {
    let given = column(&mut call, "username");
    done(ok_raw(users::update(call.app(), caller(&call)?, Changer::Owner, &given).await?))
}

async fn my_password_update(call: Call) -> Done {
    done(ok(users::password_update(call.app(), caller(&call)?, Changer::Owner, text(&call, "password")).await?))
}

// only an admin switches it on again
async fn my_account_deactivate(call: Call) -> Done {
    users::deactivate(call.app(), caller(&call)?, Changer::Owner, text(&call, "reason")).await?;
    done(ok("deactivated"))
}

// every token made before now stops (`users::logout`)
async fn my_logout(call: Call) -> Done {
    users::logout(call.app(), caller(&call)?, Changer::Owner).await?;
    done(ok("logged out"))
}


// `monitor.rs`; one view, and for the users view its time step
async fn admin_monitor(call: Call) -> Done {
    done(ok_raw(monitor::report(call.app(), text(&call, "view"), call.text("group")).await?))
}

// read-only (`query.rs`): rows or CSV
async fn admin_query_read(call: Call) -> Done {
    done(ok_raw(crate::function::query::read(call.app(), text(&call, "query")).await?))
}

async fn admin_query_export(call: Call) -> Done {
    done(crate::function::query::export(call.app(), text(&call, "query"), counted_as(&call)?).await?)
}

// never the password; columns and `relation` tables: the route's `access`; /public, /private never show a deactivated user
async fn user_read(mut call: Call) -> Done {
    let request = read_request(&mut call, false);
    let app = call.app();
    let tables = app.read.get(call.key()).ok_or_else(|| Failure::new(StatusCode::NOT_FOUND, "the route reads no table"))?;
    let table = tables.get(crate::postgres::schema::TABLE_USERS).ok_or_else(|| Failure::new(StatusCode::NOT_FOUND, "table users is not written under this route's access"))?;
    done(ok_raw(read::rows(&app.shared, tables, table, &request).await?))
}

async fn admin_user_create(call: Call) -> Done {
    done(ok_raw(users::create(call.app(), caller(&call)?, text(&call, "username"), text(&call, "password"), int(&call, "role")).await?))
}

// body keys beside `id`: columns the route's `access` allows
async fn admin_user_update(mut call: Call) -> Done {
    let given = call.take_rest();
    input::check(&call.app().users.admin_update, &given)?;
    done(ok_raw(users::update(call.app(), int(&call, "id"), Changer::Admin(admin(&call)?), &given).await?))
}

// their refresh tokens made before stop working
async fn admin_user_password_update(call: Call) -> Done {
    users::password_update(call.app(), int(&call, "id"), Changer::Admin(admin(&call)?), text(&call, "password")).await?;
    done(ok("password updated"))
}

// username or role; role has its own route so the permission to grant permissions is not the permission to move a user to another role
async fn admin_user_column_update(mut call: Call, name: &'static str) -> Done {
    let given = column(&mut call, name);
    done(ok_raw(users::update(call.app(), int(&call, "id"), Changer::Admin(admin(&call)?), &given).await?))
}

// written whole; a non-root admin grants only permissions it holds (`users::grant_check`)
async fn admin_user_permission_update(mut call: Call) -> Done {
    let given = column(&mut call, "permissions");
    permissions_check(&given["permissions"], &middleware::permission_ids(&call.app().api))?;
    let given_ids: Vec<i32> = given["permissions"].as_array().into_iter().flatten().filter_map(Value::as_i64).filter_map(|id| i32::try_from(id).ok()).collect();
    users::grant_check(admin(&call)?, &given_ids)?;
    done(ok_raw(users::update(call.app(), int(&call, "id"), Changer::Admin(admin(&call)?), &given).await?))
}

// ids of routes that ask for a permission, each once; whole-number check is the input's; an unknown id is refused here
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

async fn admin_user_deactivate(call: Call) -> Done {
    users::deactivate(call.app(), int(&call, "id"), Changer::Admin(admin(&call)?), text(&call, "reason")).await?;
    done(ok("deactivated"))
}

async fn admin_user_activate(call: Call) -> Done {
    users::activate(call.app(), int(&call, "id"), admin(&call)?).await?;
    done(ok("activated"))
}

async fn admin_user_logout(call: Call) -> Done {
    users::logout(call.app(), int(&call, "id"), Changer::Admin(admin(&call)?)).await?;
    done(ok("logged out"))
}

// begun, not finished: the run's row (`GET /admin/job-read`) says how it went
async fn admin_job_run(call: Call) -> Done {
    let id = crate::function::job::run_now(call.app(), text(&call, "job"), admin(&call)?.id).await?;
    done(ok(serde_json::json!({"id": id})))
}

async fn admin_job_read(call: Call) -> Done {
    done(ok(crate::function::job::read(call.app()).await?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::router::input::Place;

    // closed loop: each api.json entry names a registered function or packed statement, each named by exactly one entry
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

    // `{name}` in the key = path input; every other input is query or body
    #[test]
    fn every_path_name_is_declared() {
        for written in crate::load::repo_routes() {
            let route = &written.route;
            // `{*path}` takes the rest
            let named: Vec<&str> = route.key.split('/').filter_map(|part| part.strip_prefix('{')?.strip_suffix('}')).map(|name| name.trim_start_matches('*')).collect();
            let declared: Vec<&str> = route.input.taken.iter().filter(|taken| taken.place == Place::Path).map(|taken| taken.name.as_str()).collect();
            assert_eq!(named, declared, "{}", route.key);
            assert!(route.is_core, "{}", route.key);
        }
    }

    // user updates take the columns their access allows, typed by column: a new `users` column is a field once the entry names it, never before
    #[test]
    fn a_users_update_takes_the_columns_its_entry_allows() {
        use crate::function::access::{parse, users_update_taken, ADMIN_USER_UPDATE, MY_PROFILE_UPDATE};
        use crate::router::input::Kind;
        let text = crate::core::repo_schema().replace(r#"{"name":"parent_id","datatype":"bigint","#, r#"{"name": "city", "datatype": "text", "is_not_null": false, "default": null, "identity": null, "old_name": null}, {"name": "tags", "datatype": "text[]", "is_not_null": false, "default": null, "identity": null, "old_name": null}, {"name": "parent_id", "datatype": "bigint","#);
        let schema = crate::postgres::schema::read(&text).expect("the schema with two more columns is accepted");
        let names = |access: &crate::function::access::Access, route: &str| users_update_taken(access, &schema, route).iter().map(|field| field.name.clone()).collect::<Vec<_>>();
        let shipped = parse(&crate::core::repo_access(), &schema).expect("Electron's access is accepted");
        assert_eq!(names(&shipped, MY_PROFILE_UPDATE), ["name", "email", "mobile"]);
        assert_eq!(names(&shipped, ADMIN_USER_UPDATE), ["name", "email", "mobile", "parent_id"]);
        let mut whole: Value = serde_json::from_str(&crate::core::repo_access()).unwrap();
        whole[ADMIN_USER_UPDATE] = serde_json::json!({"users": {"allowed_column": ["name", "city", "tags", "parent_id"]}});
        let access = parse(&whole.to_string(), &schema).expect("the changed access is accepted");
        let fields = users_update_taken(&access, &schema, ADMIN_USER_UPDATE);
        let kind = |name: &str| fields.iter().find(|field| field.name == name).map(|field| Kind::of(&field.datatype));
        assert!(kind("city") == Some(Kind::Text) && kind("tags") == Some(Kind::List) && fields.iter().all(|field| !field.is_required && field.place == Place::Body));
        assert!(kind("parent_id") == Some(Kind::Int) && kind("name") == Some(Kind::Text) && kind("email").is_none());
        // the row is named by `id`, never one of the columns
        for never in crate::constant::SYSTEM_COLUMN.iter().chain(&crate::constant::USERS_SYSTEM_COLUMN).chain(&crate::constant::USERS_OWN_ROUTE_COLUMN) {
            assert!(kind(never).is_none(), "{never}");
        }
        let admin = crate::load::repo_routes().into_iter().find(|written| written.route.key == ADMIN_USER_UPDATE).expect("the route has its entry");
        assert!(admin.route.input.is_open && admin.route.input.taken.iter().map(|taken| (taken.name.as_str(), taken.is_required)).collect::<Vec<_>>() == [("id", true)]);
        // the owner's fields are their own entry's, not what an admin was given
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
