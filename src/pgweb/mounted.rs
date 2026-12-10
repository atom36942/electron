// PgWeb inside a running server (`router::create`): `pgweb.rs`'s page and actions, for callers on this machine only.
use std::sync::Arc;

use argon2::password_hash::rand_core::{OsRng, RngCore};
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use tokio::sync::RwLock;

use super::{answer, refused, Pgweb, PAGE, PAGE_NAME};
use crate::constant::{HTML_KIND, PGWEB_TOKEN_BYTES, PGWEB_VERSION_MARK};
use crate::router::response::Kept;

// PgWeb inside a server, at `/page/pgweb` (`server.is_pgweb`, never behind a proxy): the same page and actions, any database typed,
// but only for a caller on this machine (loopback, no proxy header, a local Host); anyone else is told no such page exists.
// `/page/pgweb` sends the browser on to this run's token.
pub fn mounted() -> axum::Router {
    let mut random = [0u8; PGWEB_TOKEN_BYTES];
    OsRng.fill_bytes(&mut random);
    let token: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let page = Kept::new(PAGE.replace(PGWEB_VERSION_MARK, env!("CARGO_PKG_VERSION")), HTML_KIND);
    let pgweb = Arc::new(Pgweb { token, page, connection: RwLock::new(None), stored: tokio::sync::Mutex::new(()) });
    axum::Router::new().fallback(answer_mounted).with_state(pgweb)
}

async fn answer_mounted(State(pgweb): State<Arc<Pgweb>>, request: axum::extract::Request) -> Response {
    use axum::extract::FromRequest;
    let peer = request.extensions().get::<axum::extract::ConnectInfo<std::net::SocketAddr>>().map(|connected| connected.0.ip());
    let (method, uri, headers) = (request.method().clone(), request.uri().clone(), request.headers().clone());
    if !peer.is_some_and(|peer| is_local(peer, &headers)) {
        return refused(StatusCode::NOT_FOUND, "page not found".to_string());
    }
    if matches!(uri.path(), "" | "/") {
        return (StatusCode::FOUND, [(header::LOCATION, format!("/page/{PAGE_NAME}/{}/", pgweb.token)), (header::CACHE_CONTROL, "no-store".to_string())]).into_response();
    }
    match Bytes::from_request(request, &()).await {
        Ok(body) => answer(State(pgweb), method, uri, headers, body).await,
        Err(rejection) => rejection.into_response(),
    }
}

// this machine: a loopback peer, no proxy in between, and a Host naming this machine (no other site's name pointed here)
fn is_local(peer: std::net::IpAddr, headers: &HeaderMap) -> bool {
    let is_proxied = ["x-forwarded-for", "forwarded", "x-forwarded-host", "x-real-ip"].iter().any(|name| headers.contains_key(*name));
    let host = headers.get(header::HOST).and_then(|host| host.to_str().ok()).unwrap_or("");
    let name = if host.starts_with('[') { host.split(']').next().map(|name| format!("{name}]")).unwrap_or_default() } else { host.rsplit_once(':').map_or(host, |(name, _)| name).to_string() };
    peer.is_loopback() && !is_proxied && matches!(name.to_ascii_lowercase().as_str(), "localhost" | "127.0.0.1" | "[::1]")
}
