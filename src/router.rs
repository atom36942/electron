// Every route of Electron, in one place: its method, path, function and what it takes. A route
// function is thin: it reads the request, calls one function of the subject's file (`postgres.rs`,
// `pgweb.rs`, ...) and returns its answer. The logic is never here. Each route's key
// ("GET /health") must have an entry in `api.json`.

use std::net::SocketAddr;

use axum::extract::{ConnectInfo, Extension, Path, State};
use axum::handler::Handler;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::routing::{on, MethodFilter};
use axum::Router;

use crate::constant::{REQUEST_BODY_BYTES_MAX, USERS_PROFILE_COLUMN};
use crate::input::{Body, Field, Input, Kind, NONE};
use crate::middleware::{bearer, User};
use crate::openapi::Route;
use crate::response::{method_not_allowed, ok, ok_raw, route_not_found, Answer, Failure};
use crate::users::Changer;
use crate::{middleware, pgweb, postgres, users, App};

fn routes() -> Routes {
    Routes::new()
        // index
        .add(Method::GET, "/", index, NONE)
        .add(Method::GET, "/health", health, NONE)
        .add(Method::GET, "/openapi.json", openapi_document, NONE)
        .add(Method::POST, "/signup", signup, SIGNUP)
        .add(Method::POST, "/login", login, LOGIN)
        .add(Method::POST, "/token-refresh", token_refresh, TOKEN_REFRESH)
        // page
        .add(Method::GET, "/page/{name}", page, PAGE)
        // pgweb
        .add(Method::POST, "/pgweb", pgweb_action, PGWEB)
        // my: the logged-in user; every route here needs the access token
        .add(Method::GET, "/my/profile", my_profile, NONE)
        .add(Method::PUT, "/my/profile-update", my_profile_update, MY_PROFILE_UPDATE)
        .add(Method::PUT, "/my/password-update", my_password_update, MY_PASSWORD_UPDATE)
        // admin: another user's row, named by `id` in the body; who may call is in api.json
        .add(Method::PUT, "/admin/user-profile-update", admin_user_profile_update, ADMIN_USER_PROFILE_UPDATE)
        .add(Method::PUT, "/admin/user-password-update", admin_user_password_update, ADMIN_USER_PASSWORD_UPDATE)
}

// What the routes take; a route that takes nothing has `NONE`.
const fn text(name: &'static str, is_required: bool) -> Field {
    Field { name, kind: Kind::Text, is_required }
}
const fn body(field: &'static [Field]) -> Input {
    Input { path: &[], body: Some(Body { field, is_open: false }), is_bearer: false }
}
const USERNAME: Field = text("username", true);
const ROLE: Field = Field { name: "role", kind: Kind::Int, is_required: true };
const SIGNUP: Input = body(&[USERNAME, text("password", true), ROLE]);
const LOGIN: Input = body(&[USERNAME, text("password", true), ROLE]);
const TOKEN_REFRESH: Input = Input { path: &[], body: None, is_bearer: true };
const PAGE: Input = Input { path: &[text("name", true)], body: None, is_bearer: false };
const PGWEB: Input = Input { path: &[], body: Some(Body { field: &[text("action", true)], is_open: true }), is_bearer: false };
// one text field, not required, for each column of `USERS_PROFILE_COLUMN`
const MY_PROFILE_FIELD: [Field; USERS_PROFILE_COLUMN.len()] = {
    let mut fields = [text("", false); USERS_PROFILE_COLUMN.len()];
    let mut position = 0;
    while position < fields.len() {
        fields[position] = text(USERS_PROFILE_COLUMN[position], false);
        position += 1;
    }
    fields
};
const MY_PROFILE_UPDATE: Input = body(&MY_PROFILE_FIELD);
const USER_ID: Field = Field { name: "id", kind: Kind::Int, is_required: true };
// the user's id, then the same profile fields
const ADMIN_USER_PROFILE_FIELD: [Field; USERS_PROFILE_COLUMN.len() + 1] = {
    let mut fields = [USER_ID; USERS_PROFILE_COLUMN.len() + 1];
    let mut position = 0;
    while position < MY_PROFILE_FIELD.len() {
        fields[position + 1] = MY_PROFILE_FIELD[position];
        position += 1;
    }
    fields
};
const ADMIN_USER_PROFILE_UPDATE: Input = body(&ADMIN_USER_PROFILE_FIELD);
const ADMIN_USER_PASSWORD_UPDATE: Input = body(&[USER_ID, text("password", true)]);
const MY_PASSWORD_UPDATE: Input = body(&[text("password", true)]);

// Every route with what it takes, in the order listed.
pub fn list() -> Vec<Route> {
    routes().list
}

// The key of every route, as `api.json` names it.
pub fn keys() -> Vec<String> {
    list().into_iter().map(|route| route.key).collect()
}

// Every route runs behind the one middleware; a path or method no route has never reaches it.
pub fn create(app: App) -> Router {
    routes()
        .router
        .route_layer(axum::middleware::from_fn_with_state(app.clone(), middleware::check))
        .layer(axum::extract::DefaultBodyLimit::max(REQUEST_BODY_BYTES_MAX))
        .fallback(async || route_not_found())
        .method_not_allowed_fallback(async || method_not_allowed())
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
}

// index

// The server is running. Touches nothing else.
async fn index() -> Answer {
    Ok(ok("ok"))
}

// The server can do its work: Postgres answers.
async fn health(State(app): State<App>) -> Answer {
    if let Err(error) = postgres::ping(&app.pool).await {
        eprintln!("electron: {error}");
        return Err(Failure::new(StatusCode::SERVICE_UNAVAILABLE, "postgres cannot be reached"));
    }
    Ok(ok("ok"))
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

// A page packed inside the program.
async fn page(State(app): State<App>, Path(name): Path<String>, headers: HeaderMap) -> Answer {
    match app.page.iter().find(|(page, _)| *page == name) {
        Some((_, page)) => Ok(page.answer(&headers)),
        None => Err(Failure::new(StatusCode::NOT_FOUND, "page not found")),
    }
}

// pgweb

// One PgWeb action, named in the body.
async fn pgweb_action(State(app): State<App>, ConnectInfo(address): ConnectInfo<SocketAddr>, headers: HeaderMap, body: String) -> Answer {
    pgweb::action(&app.pgweb, address, &headers, &body).await
}

// my

// The user's own row.
async fn my_profile(State(app): State<App>, Extension(user): Extension<User>) -> Answer {
    Ok(ok_raw(users::profile(&app, user.id).await?))
}

// The user's own profile columns; answers the row as it is now.
async fn my_profile_update(State(app): State<App>, Extension(user): Extension<User>, body: String) -> Answer {
    let input = MY_PROFILE_UPDATE.read(&body)?;
    Ok(ok_raw(users::profile_update(&app, user.id, Changer::Owner, &profile_given(&input)).await?))
}

// The user's own password; answers a new token pair.
async fn my_password_update(State(app): State<App>, Extension(user): Extension<User>, body: String) -> Answer {
    let input = MY_PASSWORD_UPDATE.read(&body)?;
    Ok(ok(users::password_update(&app, user.id, Changer::Owner, input.text("password")).await?))
}

// The profile columns a body gave, each with its new text or `None` to clear it.
fn profile_given(input: &crate::input::Values) -> Vec<(&'static str, Option<&str>)> {
    USERS_PROFILE_COLUMN.iter().filter_map(|column| input.text_given(column).map(|value| (*column, value))).collect()
}

// admin

// Another user's profile columns; answers their row as it is now.
async fn admin_user_profile_update(State(app): State<App>, Extension(user): Extension<User>, body: String) -> Answer {
    let input = ADMIN_USER_PROFILE_UPDATE.read(&body)?;
    Ok(ok_raw(users::profile_update(&app, input.int("id"), Changer::Admin(user.id), &profile_given(&input)).await?))
}

// Another user's password. They log in again: their refresh tokens made before stop working.
async fn admin_user_password_update(State(app): State<App>, Extension(user): Extension<User>, body: String) -> Answer {
    let input = ADMIN_USER_PASSWORD_UPDATE.read(&body)?;
    users::password_update(&app, input.int("id"), Changer::Admin(user.id), input.text("password")).await?;
    Ok(ok("password updated"))
}

#[cfg(test)]
mod tests {
    use super::*;

    // What a route's path names between { } is what the route says it takes there.
    #[test]
    fn every_path_name_is_declared() {
        for route in list() {
            let named: Vec<&str> = route.key.split('/').filter_map(|part| part.strip_prefix('{')?.strip_suffix('}')).collect();
            let declared: Vec<&str> = route.input.path.iter().map(|field| field.name).collect();
            assert_eq!(named, declared, "{}", route.key);
        }
    }
}
