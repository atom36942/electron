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

use crate::constant::{OBJECT_CONFLICT_KEY, OBJECT_CONFLICT_REFUSE, OBJECT_CONFLICT_SKIP, OBJECT_ID_KEY, OBJECT_MODE_BUFFER, OBJECT_MODE_KEY, OBJECT_MODE_NOW, OWNER_ANY, REQUEST_BODY_BYTES_MAX};
use crate::function::object::{Import, Switch};
use crate::function::route::{Asked, Ready};
use crate::function::users::Changer;
use crate::function::access::{Route, Work};
use crate::function::{buffer, group, message, monitor, object, read, users};
use crate::project::{Answer, Call, Handler};
use crate::router::input::Body;
use crate::router::middleware::{bearer, User};
use crate::router::response::{method_not_allowed, ok, ok_raw, route_not_found, Failure};
use crate::App;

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
        named("my_object_activate", object_switch),
        named("my_object_delete", object_delete),
        named("my_object_import_create", object_import),
        // reads only; send, mark read, delete are packed statements (`sql`)
        named("my_message_inbox", my_message_inbox),
        named("my_message_thread", my_message_thread),
        named("my_message_thread_delete", my_message_thread_delete),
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
    let router = routes.into_iter().fold(Router::new(), add);
    // PgWeb for this machine only (`pgweb::mounted`); never behind a proxy
    let router = if app.config.is_pgweb && !app.config.is_behind_proxy { router.nest_service(&format!("/page/{}", crate::pgweb::PAGE_NAME), crate::pgweb::mounted()) } else { router };
    router
        .layer(axum::extract::DefaultBodyLimit::max(REQUEST_BODY_BYTES_MAX))
        .fallback(async || route_not_found())
        .method_not_allowed_fallback(async || method_not_allowed())
        // last = outermost: wraps the no-route and no-method answers too
        .layer(axum::middleware::from_fn_with_state(app.clone(), middleware::outer))
        .with_state(app)
}

// a file body, or a project's JSON body with `body_mb`, may be up to `Route::body_bytes_max`
fn add(router: Router<App>, ready: Ready) -> Router<App> {
    let filter = MethodFilter::try_from(ready.route.method.clone()).expect("a standard HTTP method");
    let path = ready.route.path.clone();
    let raised_bytes_max = (ready.route.input.body == Body::File || ready.route.body_mb.is_some()).then(|| ready.route.body_bytes_max());
    let ready = Arc::new(ready);
    // the check, then the route: called directly, not a layer of its own
    let served = on(filter, move |State(app): State<App>, request: Request| {
        let ready = ready.clone();
        async move { middleware::check(&app, &ready, request).await }
    });
    let served = match raised_bytes_max {
        Some(bytes_max) => served.layer(axum::extract::DefaultBodyLimit::max(bytes_max)),
        None => served,
    };
    router.route(&path, served)
}

// After the check (`middleware::check`). Reads only what the route reads, no copies; an unreadable query string or over-limit
// body is refused before the route's work
pub(crate) async fn serve(app: &App, ready: &Ready, request: Request) -> Response {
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
    let request_id = parts.extensions.get::<crate::function::log::RequestId>().copied();
    let head = std::mem::take(&mut parts.headers);
    let body = if input.body == Body::None {
        Bytes::new()
    } else {
        match Bytes::from_request(Request::from_parts(parts, body), app).await {
            Ok(body) => body,
            Err(refused) => return refused.into_response(),
        }
    };
    match crate::function::route::answer(app, ready, Asked { user, path, pairs, body, head, address, request_id }).await {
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

// none if an entry is changed to `is_public: true`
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


// touches nothing else; `server.root_page` names the page for `/` (default `api`); null: only says it is up
async fn index(call: Call) -> Done {
    let app = call.app();
    call.allowed().ask().await?;
    match app.config.root_page.as_ref().and_then(|page| app.page.get(page)) {
        Some(page) => done(page.answer(call.headers())),
        None => done(ok("ok")),
    }
}

// the last background check's word (`function/health.rs`): never waits on a database
async fn health(call: Call) -> Done {
    call.allowed().ask().await?;
    call.app().health.answer(std::time::Instant::now()).map_err(|message| Failure::new(StatusCode::SERVICE_UNAVAILABLE, message))?;
    done(ok("ok"))
}

async fn info(call: Call) -> Done {
    call.allowed().ask().await?;
    done(call.app().info.answer(call.headers()))
}

async fn openapi_document(call: Call) -> Done {
    call.allowed().ask().await?;
    done(call.app().openapi.answer(call.headers()))
}

// body keys beside the login fields: profile columns the route's `access` allows (none unless written)
async fn signup(mut call: Call) -> Done {
    let given = call.take_rest();
    input::check(&call.app().users.signup, &given)?;
    done(ok(users::signup(call.app(), text(&call, "username"), text(&call, "password"), int(&call, "role"), &given, call.allowed()).await?))
}

async fn login(call: Call) -> Done {
    done(ok(users::login(call.app(), text(&call, "username"), text(&call, "password"), int(&call, "role"), call.allowed()).await?))
}

// not under /my: like login it takes a credential, and the access token may have expired
async fn token_refresh(call: Call) -> Done {
    done(ok(users::token_refresh(call.app(), bearer(call.headers())?, call.allowed()).await?))
}


// packed or the project's own (`function/page.rs`)
async fn page(call: Call) -> Done {
    let page = call.app().page.get(text(&call, "name")).ok_or_else(|| Failure::new(StatusCode::NOT_FOUND, "page not found"))?;
    call.allowed().ask().await?;
    done(page.answer(call.headers()))
}

// project's `static` folder or Electron's own pages
async fn static_file(call: Call) -> Done {
    let file = call.app().file.get(text(&call, "path")).ok_or_else(|| Failure::new(StatusCode::NOT_FOUND, "file not found"))?;
    call.allowed().ask().await?;
    done(file.answer(call.headers()))
}



fn object_route(call: &Call) -> &'static Route {
    call.object().expect("every object route of Electron's is in access::ROUTE, a copy found by its key")
}

// an export: no pages or relations (its entry takes neither)
fn read_request(call: &mut Call, is_export: bool) -> read::Request {
    let (after, relation) = if is_export { (None, None) } else { (call.take_text("after"), call.take_text("relation")) };
    read::Request { column: call.take_text("column"), filter: call.take_text("filter"), order: call.take_text("order"), limit: call.int("limit").map(|limit| limit.to_string()), after, relation, owner: None, is_export, label: None }
}

fn owner_named<'a>(call: &'a Call, route: &Route) -> Option<&'a str> {
    if route.is_owned { call.text("owner") } else { None }
}

// /my read, group, export: only rows whose owner column (`owner`, the table's first, or with `owner=any` any of them) is the caller
fn owned(call: &Call, route: &Route, listed: &[crate::function::owner::Owner]) -> Result<Option<(String, i64)>, Failure> {
    if !route.is_owned {
        return Ok(None);
    }
    let named = match owner_named(call, route) {
        Some(OWNER_ANY) => OWNER_ANY.to_string(),
        named => object::owner_of(listed, named).map_err(|_| Failure::bad_request(format!("owner is one of {}, {OWNER_ANY}", listed.iter().map(|owner| owner.name.as_str()).collect::<Vec<_>>().join(", "))))?.name.clone(),
    };
    Ok(Some((named, caller(call)?)))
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
        if call.flag("label") == Some(true) {
            request.label = Some(app.label.get(name).and_then(Value::as_object).cloned().unwrap_or_default());
        }
        let (copy_sql, values) = read::export_sql(table, tables, &request).map_err(Failure::bad_request)?;
        call.allowed().ask().await?;
        return done(crate::function::export::csv(&app.pool, copy_sql, values, name, false, counted_as(&call)?, route.tier == crate::function::access::Tier::Admin).await?);
    }
    done(ok_raw(read::rows(&app.shared, tables, table, &request, call.allowed()).await?))
}

// the caller's own on /my; `users` never here: startup refuses it
async fn object_group(mut call: Call) -> Done {
    let route = object_route(&call);
    let mut request = group::Request { group: call.take_text("group"), sum: call.take_text("sum"), avg: call.take_text("avg"), min: call.take_text("min"), max: call.take_text("max"), filter: call.take_text("filter"), limit: call.int("limit").map(|limit| limit.to_string()), owner: None };
    let (app, name) = (call.app(), text(&call, "table"));
    let table = app.read.get(call.key()).and_then(|tables| tables.get(name)).ok_or_else(|| Failure::bad_request(format!("table '{name}' cannot be read")))?;
    request.owner = owned(&call, route, &table.owner)?;
    done(ok_raw(group::groups(&app.pool, table, &request, call.allowed()).await?))
}

// body checked against the table's fields (`object.rs`); `mode`: `now` (default) or `buffer` (written later in a batch, needs `buffer_rows` in the table's access rule)
async fn object_create(mut call: Call) -> Done {
    let is_buffered = match call.text(OBJECT_MODE_KEY) {
        None | Some(OBJECT_MODE_NOW) => false,
        Some(OBJECT_MODE_BUFFER) => true,
        Some(_) => return Err(Failure::bad_request(format!("'{OBJECT_MODE_KEY}' is {OBJECT_MODE_NOW} or {OBJECT_MODE_BUFFER}"))),
    };
    let given = call.take_rest();
    let caller = call.user().map(|user| user.id);
    let entry = &call.app().api[call.key()];
    let buffered = is_buffered.then(|| buffer::Sender { created_by_id: caller, api_id: entry.id, request_id: call.request_id(), is_logged: !entry.is_unlogged });
    done(ok_raw(object::create(call.app(), object_route(&call), text(&call, "table"), given, caller, buffered, call.checked()).await?))
}

// `id` in the body; /my: `owner` in the query string as for a read
async fn object_update(mut call: Call) -> Done {
    let route = object_route(&call);
    let given = call.take_rest();
    done(ok_raw(object::update(call.app(), route, text(&call, "table"), given, caller(&call)?, owner_named(&call, route), call.checked()).await?))
}

// body only `{"id": [..]}`; on /my only rows the caller switched off are switched on again
async fn object_switch(call: Call) -> Done {
    let route = object_route(&call);
    let Work::Switch(to) = route.work else { unreachable!("'{}' switches no rows", route.key) };
    let ids = call.value(OBJECT_ID_KEY).and_then(Value::as_array).ok_or_else(|| Failure::bad_request(format!("'{OBJECT_ID_KEY}' must be a list")))?;
    let changed = object::switch(call.app(), route, text(&call, "table"), ids, caller(&call)?, owner_named(&call, route), call.allowed()).await?;
    done(counted(if to == Switch::Off { "deactivated" } else { "activated" }, changed))
}

// keys in the query string, comma separated: a proxy may drop a DELETE body
async fn object_delete(call: Call) -> Done {
    let route = object_route(&call);
    let removed = object::delete(call.app(), route, text(&call, "table"), text(&call, OBJECT_ID_KEY), caller(&call)?, owner_named(&call, route), call.allowed()).await?;
    done(counted("deleted", removed))
}

// all or none
async fn object_import(mut call: Call) -> Done {
    let route = object_route(&call);
    let Work::Import(mode) = route.work else { unreachable!("'{}' imports no file", route.key) };
    // `on_conflict` (create only, its entry's input): `refuse` (the default) or `skip`, a row a unique or exclusion rule refuses left out
    let conflict = if mode == Import::Create { call.text(OBJECT_CONFLICT_KEY) } else { None };
    let is_skipped = match conflict {
        None | Some(OBJECT_CONFLICT_REFUSE) => false,
        Some(OBJECT_CONFLICT_SKIP) => true,
        Some(_) => return Err(Failure::bad_request(format!("'{OBJECT_CONFLICT_KEY}' is {OBJECT_CONFLICT_REFUSE} or {OBJECT_CONFLICT_SKIP}"))),
    };
    let file = call.take_file();
    let (rows, skipped) = object::import(call.app(), route, text(&call, "table"), object::Asked { mode, is_skipped }, file, caller(&call)?, call.checked()).await?;
    let word = match mode {
        Import::Create => "created",
        Import::Update => "updated",
        Import::Delete => "deleted",
    };
    let mut answer = Map::from_iter([(word.to_string(), Value::from(rows))]);
    if is_skipped {
        answer.insert("skipped".to_string(), Value::from(skipped));
    }
    done(ok(answer))
}

// message: between the caller and another user (`message.rs`)

async fn my_message_inbox(call: Call) -> Done {
    let (caller, limit) = (caller(&call)?, message::limit(call.int("limit"))?);
    call.allowed().ask().await?;
    done(ok_raw(message::inbox(call.app(), caller, limit, call.int("after")).await?))
}

async fn my_message_thread(call: Call) -> Done {
    let caller = caller(&call)?;
    let (user, limit) = (message::other(int(&call, "user_id"), caller)?, message::limit(call.int("limit"))?);
    call.allowed().ask().await?;
    done(ok_raw(message::thread(call.app(), caller, user, limit, call.int("after")).await?))
}

async fn my_message_thread_delete(call: Call) -> Done {
    let caller = caller(&call)?;
    let user = message::other(int(&call, "user_id"), caller)?;
    call.allowed().ask().await?;
    done(counted("deleted", message::thread_delete(call.app(), caller, user).await?))
}

async fn my_api_usage(call: Call) -> Done {
    done(ok_raw(monitor::usage(call.app(), caller(&call)?, call.int("day"), call.allowed()).await?))
}

async fn my_profile(call: Call) -> Done {
    let id = caller(&call)?;
    call.allowed().ask().await?;
    done(ok_raw(users::profile(call.app(), id).await?))
}

// body keys: columns the route's `access` allows (`allowed_column`)
async fn my_profile_update(mut call: Call) -> Done {
    let given = call.take_rest();
    input::check(&call.app().users.my_update, &given)?;
    done(ok_raw(users::update(call.app(), caller(&call)?, Changer::Owner, &given, call.allowed()).await?))
}

// own route, apart from the profile: it is the login; table rules hold (lowercase, unique in the role). The current password too
async fn my_username_update(mut call: Call) -> Done {
    let id = caller(&call)?;
    users::password_current_check(call.app(), id, text(&call, crate::constant::PASSWORD_CURRENT_INPUT)).await?;
    let given = column(&mut call, "username");
    done(ok_raw(users::update(call.app(), id, Changer::Owner, &given, call.allowed()).await?))
}

async fn my_password_update(call: Call) -> Done {
    let id = caller(&call)?;
    users::password_current_check(call.app(), id, text(&call, crate::constant::PASSWORD_CURRENT_INPUT)).await?;
    done(ok(users::password_update(call.app(), id, Changer::Owner, text(&call, "password"), call.allowed()).await?))
}

// only an admin switches it on again
async fn my_account_deactivate(call: Call) -> Done {
    let id = caller(&call)?;
    users::password_current_check(call.app(), id, text(&call, crate::constant::PASSWORD_CURRENT_INPUT)).await?;
    users::deactivate(call.app(), id, Changer::Owner, text(&call, "reason"), call.allowed()).await?;
    done(ok("deactivated"))
}

// every token made before now stops (`users::logout`)
async fn my_logout(call: Call) -> Done {
    users::logout(call.app(), caller(&call)?, Changer::Owner, call.allowed()).await?;
    done(ok("logged out"))
}


// `monitor.rs`; one view, and for the users view its time step
async fn admin_monitor(call: Call) -> Done {
    done(ok_raw(monitor::report(call.app(), text(&call, "view"), call.text("group"), call.allowed()).await?))
}

// read-only (`query.rs`): rows or CSV
async fn admin_query_read(call: Call) -> Done {
    done(ok_raw(crate::function::query::read(call.app(), text(&call, "query"), call.allowed()).await?))
}

async fn admin_query_export(call: Call) -> Done {
    done(crate::function::query::export(call.app(), text(&call, "query"), counted_as(&call)?, call.allowed()).await?)
}

// never the password; columns and `relation` tables: the route's `access`; /public, /private never show a deactivated user
async fn user_read(mut call: Call) -> Done {
    let request = read_request(&mut call, false);
    let app = call.app();
    let tables = app.read.get(call.key()).ok_or_else(|| Failure::new(StatusCode::NOT_FOUND, "the route reads no table"))?;
    let table = tables.get(crate::postgres::schema::TABLE_USERS).ok_or_else(|| Failure::new(StatusCode::NOT_FOUND, "table users is not written under this route's access"))?;
    done(ok_raw(read::rows(&app.shared, tables, table, &request, call.allowed()).await?))
}

async fn admin_user_create(call: Call) -> Done {
    done(ok_raw(users::create(call.app(), caller(&call)?, text(&call, "username"), text(&call, "password"), int(&call, "role"), call.allowed()).await?))
}

// body keys beside `id`: columns the route's `access` allows
async fn admin_user_update(mut call: Call) -> Done {
    let given = call.take_rest();
    input::check(&call.app().users.admin_update, &given)?;
    done(ok_raw(users::update(call.app(), int(&call, "id"), Changer::Admin(admin(&call)?), &given, call.allowed()).await?))
}

// their refresh tokens made before stop working
async fn admin_user_password_update(call: Call) -> Done {
    users::password_update(call.app(), int(&call, "id"), Changer::Admin(admin(&call)?), text(&call, "password"), call.allowed()).await?;
    done(ok("password updated"))
}

// username or role; role has its own route so the permission to grant permissions is not the permission to move a user to another role
async fn admin_user_column_update(mut call: Call, name: &'static str) -> Done {
    let given = column(&mut call, name);
    done(ok_raw(users::update(call.app(), int(&call, "id"), Changer::Admin(admin(&call)?), &given, call.allowed()).await?))
}

// written whole; a non-root admin grants only permissions it holds (`users::grant_check`)
async fn admin_user_permission_update(mut call: Call) -> Done {
    let given = column(&mut call, "permissions");
    permissions_check(&given["permissions"], &middleware::permission_ids(&call.app().api))?;
    let given_ids: Vec<i32> = given["permissions"].as_array().into_iter().flatten().filter_map(Value::as_i64).filter_map(|id| i32::try_from(id).ok()).collect();
    users::grant_check(admin(&call)?, &given_ids)?;
    done(ok_raw(users::update(call.app(), int(&call, "id"), Changer::Admin(admin(&call)?), &given, call.allowed()).await?))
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
    users::deactivate(call.app(), int(&call, "id"), Changer::Admin(admin(&call)?), text(&call, "reason"), call.allowed()).await?;
    done(ok("deactivated"))
}

async fn admin_user_activate(call: Call) -> Done {
    users::activate(call.app(), int(&call, "id"), admin(&call)?, call.allowed()).await?;
    done(ok("activated"))
}

async fn admin_user_logout(call: Call) -> Done {
    users::logout(call.app(), int(&call, "id"), Changer::Admin(admin(&call)?), call.allowed()).await?;
    done(ok("logged out"))
}

// begun, not finished: the run's row (`GET /admin/job-read`) says how it went
async fn admin_job_run(call: Call) -> Done {
    let id = crate::function::job::run_now(call.app(), text(&call, "job"), admin(&call)?.id, call.allowed()).await?;
    done(ok(serde_json::json!({"id": id})))
}

async fn admin_job_read(call: Call) -> Done {
    call.allowed().ask().await?;
    done(ok(crate::function::job::read(call.app()).await?))
}

#[cfg(test)]
mod tests;
