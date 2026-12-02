// Every route of Electron, in one place. A route function is thin: it reads the request, calls
// one function of the subject's file (`postgres.rs`, `pgweb.rs`, ...) and returns its answer.
// The logic is never here.

use std::net::SocketAddr;

use axum::extract::{ConnectInfo, Path, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse};
use axum::routing::{get, post};
use axum::Router;

use crate::response::{ok, Answer, Failure};
use crate::{pgweb, postgres, App};

pub fn create(app: App) -> Router {
    Router::new()
        // index
        .route("/", get(index))
        .route("/health", get(health))
        // page
        .route("/page/{name}", get(page))
        // pgweb
        .route("/pgweb", post(pgweb_action))
        .fallback(route_not_found)
        .method_not_allowed_fallback(method_not_allowed)
        .with_state(app)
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

// no route

// A path no route has.
async fn route_not_found() -> Failure {
    Failure::new(StatusCode::NOT_FOUND, "route not found")
}

// A path a route has, called with another method.
async fn method_not_allowed() -> Failure {
    Failure::new(StatusCode::METHOD_NOT_ALLOWED, "method not allowed")
}
