// Every route of Electron, in one place. A route function is thin: it reads the request, calls
// one function of the subject's file (`postgres.rs`, `pgweb.rs`, ...) and returns its answer.
// The logic is never here. Each route's key ("GET /health") must have an entry in `api.json`.

use std::net::SocketAddr;

use axum::extract::{ConnectInfo, Path, State};
use axum::handler::Handler;
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{Html, IntoResponse};
use axum::routing::{on, MethodFilter};
use axum::Router;

use crate::response::{method_not_allowed, ok, route_not_found, Answer, Failure};
use crate::{middleware, pgweb, postgres, App};

fn routes() -> Routes {
    Routes::new()
        // index
        .add(Method::GET, "/", index)
        .add(Method::GET, "/health", health)
        // page
        .add(Method::GET, "/page/{name}", page)
        // pgweb
        .add(Method::POST, "/pgweb", pgweb_action)
}

// The key of every route, as `api.json` names it.
pub fn keys() -> Vec<String> {
    routes().keys
}

// Every route runs behind the one middleware; a path or method no route has never reaches it.
pub fn create(app: App) -> Router {
    routes()
        .router
        .route_layer(axum::middleware::from_fn_with_state(app.clone(), middleware::check))
        .fallback(async || route_not_found())
        .method_not_allowed_fallback(async || method_not_allowed())
        .with_state(app)
}

// One list gives both the routes the server answers and the keys `api.json` must have.
struct Routes {
    router: Router<App>,
    keys: Vec<String>,
}

impl Routes {
    fn new() -> Routes {
        Routes { router: Router::new(), keys: Vec::new() }
    }

    fn add<H: Handler<T, App>, T: 'static>(mut self, method: Method, path: &'static str, handler: H) -> Routes {
        self.keys.push(format!("{method} {path}"));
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

// page

// A page packed inside the program, read again by the browser on every load.
async fn page(Path(name): Path<String>) -> Answer {
    let html = match name.as_str() {
        pgweb::PAGE_NAME => pgweb::PAGE,
        _ => return Err(Failure::new(StatusCode::NOT_FOUND, "page not found")),
    };
    Ok(([(header::CACHE_CONTROL, "no-cache")], Html(html)).into_response())
}

// pgweb

// One PgWeb action, named in the body.
async fn pgweb_action(State(app): State<App>, ConnectInfo(address): ConnectInfo<SocketAddr>, headers: HeaderMap, body: String) -> Answer {
    pgweb::action(&app.pgweb, app.config.config_is_pgweb, address, &headers, &body).await
}
