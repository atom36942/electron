// The one middleware: every request to a route is checked against the route's entry in
// `api.json` before the route runs. Nothing else decides whether a request may proceed.
// A route that passed a token check finds the caller in the request (`Extension<User>`).

use std::collections::{BTreeMap, HashMap};
use std::net::{IpAddr, SocketAddr};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use axum::extract::{ConnectInfo, MatchedPath, Request, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use futures_util::FutureExt;
use serde::{Deserialize, Serialize};

use crate::constant::{tuned, IMPORT_BODY_BYTES_MAX, MB_BYTES, ROUTE_FILE, API_METHOD, CACHE_HEADER, CACHE_HEADER_HIT, CORS_ALLOW_HEADER, CORS_EXPOSE_HEADER, CORS_MAX_AGE_SEC, CORS_ORIGIN_ANY, CORS_ORIGIN_NONE, PROXY_ADDRESS_HEADER, RATE_LIMIT_CLEANUP_SEC, REQUEST_BODY_BYTES_MAX, PAGE_CONTENT_POLICY, REQUEST_ID_HEADER, SECURITY_HEADER, REFUSAL_BYTES_MAX, REQUEST_TIMEOUT_SEC};
use crate::load::written;
use crate::function::log;
use crate::router::response::{method_not_allowed, route_not_found, route_off, Failure, FailureMessage};
use crate::function::token;
use crate::App;

// `api.json`: one entry per route, keyed "METHOD /path". Every key is mandatory on every entry.
pub type Api = BTreeMap<String, Entry>;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub id: u32,
    pub is_active: bool,
    pub is_token: bool,
    #[serde(deserialize_with = "written")]
    pub role: Option<Vec<i16>>,
    pub is_permission: bool,
    #[serde(deserialize_with = "written")]
    pub user_check_mode: Option<UserCheckMode>,
    #[serde(deserialize_with = "written")]
    pub rate_limit: Option<RateLimit>,
    pub is_log: bool,
    #[serde(deserialize_with = "written")]
    pub cache: Option<Cache>,
    // the route's work, where it is a project's own: one statement (`sql`) or a function of its
    // program (`code`), with what a caller may send. All four are null on a route of Electron's,
    // whose work is its own code (`function/route.rs` reads them)
    #[serde(deserialize_with = "written")]
    pub sql: Option<String>,
    #[serde(deserialize_with = "written")]
    pub code: Option<String>,
    #[serde(deserialize_with = "written")]
    pub input: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(deserialize_with = "written")]
    pub is_one_row: Option<bool>,
}

impl Entry {
    // The route's body is a file: one of its inputs is of the datatype ROUTE_FILE.
    pub fn takes_file(&self) -> bool {
        self.input.iter().flat_map(|input| input.values()).any(|taken| taken.get("datatype").and_then(serde_json::Value::as_str) == Some(ROUTE_FILE))
    }
}

// A GET route's 200 answer, kept in memory and served again until its time ends.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Cache {
    pub ttl_sec: u64,
    // true: each user has their own answer; false: one answer for every caller
    pub is_per_user: bool,
}

// Where a token route takes the caller's role and permissions from, and whether a deactivated
// user is stopped at once.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UserCheckMode {
    // from the token: no read; a change reaches the user at their next token (login or refresh)
    Token,
    // from the `users` row, read on every request: a change applies at once
    Postgres,
}

// The caller of a token route.
#[derive(Debug, Clone)]
pub struct User {
    pub id: i64,
    pub role: i16,
    pub permissions: Vec<i32>,
}

// The id of every route that asks for a permission: what the root user is given at each start.
pub fn permission_ids(api: &Api) -> Vec<i32> {
    let mut ids: Vec<i32> = api.values().filter(|entry| entry.is_permission).filter_map(|entry| i32::try_from(entry.id).ok()).collect();
    ids.sort_unstable();
    ids
}

// The permissions there are, for `/info`: the id of every route that asks for one, with the
// route, by id. A page that hands permissions out shows what each number lets a user do.
pub fn permission_names(api: &Api) -> serde_json::Value {
    let mut named: Vec<(u32, &String)> = api.iter().filter(|(_, entry)| entry.is_permission).map(|(route, entry)| (entry.id, route)).collect();
    named.sort_unstable();
    named.into_iter().map(|(id, route)| (id.to_string(), serde_json::Value::String(route.clone()))).collect::<serde_json::Map<_, _>>().into()
}

// The token of a request: "Authorization: Bearer <token>".
pub fn bearer(headers: &HeaderMap) -> Result<&str, Failure> {
    headers.get(header::AUTHORIZATION).and_then(|value| value.to_str().ok()).and_then(|value| value.strip_prefix("Bearer ")).filter(|token| !token.is_empty()).ok_or_else(|| Failure::new(StatusCode::UNAUTHORIZED, "token missing"))
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RateLimit {
    pub limit: u32,
    pub window_sec: u64,
}

// Which pages on another address may call from a browser (`config_cors_origin`). A browser asks
// before it sends a request from such a page, and refuses to hand the answer to the page unless
// the answer names the page's origin; a caller that is not a browser is not concerned.
#[derive(Debug, Clone, PartialEq)]
pub enum Cors {
    None,
    Any,
    Only(Vec<String>),
}

impl Cors {
    pub fn read(text: &str) -> Result<Cors, String> {
        let wrong = || format!("must be {CORS_ORIGIN_NONE}, {CORS_ORIGIN_ANY}, or origins separated by commas, each http:// or https:// with its host and no path, each once (https://app.example.com)");
        match text.trim() {
            CORS_ORIGIN_NONE => return Ok(Cors::None),
            CORS_ORIGIN_ANY => return Ok(Cors::Any),
            _ => {}
        }
        let mut origins: Vec<String> = Vec::new();
        for origin in text.split(',').map(str::trim) {
            let host = origin.strip_prefix("https://").or_else(|| origin.strip_prefix("http://")).ok_or_else(wrong)?;
            if host.is_empty() || host.contains(|character: char| character == '/' || character.is_whitespace()) || origins.iter().any(|known| known == origin) {
                return Err(wrong());
            }
            origins.push(origin.to_string());
        }
        Ok(Cors::Only(origins))
    }

    // What the answer says to the browser for a request from this origin; nothing: not allowed.
    fn allow(&self, origin: Option<&str>) -> Option<header::HeaderValue> {
        match (self, origin?) {
            (Cors::None, _) => None,
            (Cors::Any, _) => Some(header::HeaderValue::from_static(CORS_ORIGIN_ANY)),
            (Cors::Only(origins), origin) => origins.iter().any(|known| known == origin).then(|| header::HeaderValue::from_str(origin).ok()).flatten(),
        }
    }
}

// Around every request, before a route is looked for: the browser's question is answered here
// (it comes as OPTIONS, which is no route's method), and every answer to an allowed origin names it.
pub async fn cors(State(app): State<App>, request: Request, next: Next) -> Response {
    if app.cors == Cors::None {
        return next.run(request).await;
    }
    let allowed = app.cors.allow(request.headers().get(header::ORIGIN).and_then(|origin| origin.to_str().ok()));
    // the question a browser asks before a request from another origin: answered here, no route runs
    let is_question = request.method() == Method::OPTIONS && request.headers().contains_key(header::ACCESS_CONTROL_REQUEST_METHOD);
    let mut response = match (is_question, &allowed) {
        (true, Some(_)) => (StatusCode::NO_CONTENT, [(header::ACCESS_CONTROL_ALLOW_METHODS, API_METHOD.join(", ")), (header::ACCESS_CONTROL_ALLOW_HEADERS, CORS_ALLOW_HEADER.to_string()), (header::ACCESS_CONTROL_MAX_AGE, CORS_MAX_AGE_SEC.to_string())]).into_response(),
        (true, None) => Failure::new(StatusCode::FORBIDDEN, "origin not allowed (config_cors_origin)").into_response(),
        (false, _) => next.run(request).await,
    };
    if let Some(allowed) = allowed {
        response.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, allowed);
        response.headers_mut().insert(header::ACCESS_CONTROL_EXPOSE_HEADERS, header::HeaderValue::from_static(CORS_EXPOSE_HEADER));
    }
    // the answer differs by who asks, so nothing between keeps one origin's for another
    if app.cors != Cors::Any {
        response.headers_mut().append(header::VARY, header::HeaderValue::from_static("origin"));
    }
    response
}

// Around everything, the answers for no route and no method too. Every answer tells a browser
// not to guess its type, not to show it inside another site's page and not to pass its address
// on; a page also says what it may load (`PAGE_CONTENT_POLICY`). A JSON answer of
// COMPRESS_BYTES_MIN or more is sent compressed to a caller that reads gzip; a file (an export)
// and an answer already compressed are passed on as they are.
pub async fn outer(request: Request, next: Next) -> Response {
    let is_gzip_read = crate::router::response::accepts_gzip(request.headers());
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    for (name, value) in SECURITY_HEADER {
        headers.insert(header::HeaderName::from_static(name), header::HeaderValue::from_static(value));
    }
    let content_type = headers.get(header::CONTENT_TYPE).and_then(|value| value.to_str().ok()).unwrap_or_default().to_string();
    if content_type.starts_with("text/html") {
        headers.insert(header::CONTENT_SECURITY_POLICY, header::HeaderValue::from_static(PAGE_CONTENT_POLICY));
    }
    if !content_type.starts_with(JSON) {
        return response;
    }
    // what is sent depends on what the caller reads, which anything keeping the answer must know
    if !headers.get_all(header::VARY).iter().any(|value| value == ACCEPT_ENCODING) {
        headers.append(header::VARY, header::HeaderValue::from_static(ACCEPT_ENCODING));
    }
    if !is_gzip_read || headers.contains_key(header::CONTENT_ENCODING) {
        return response;
    }
    let (parts, body) = response.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, usize::MAX).await else {
        return Failure::new(StatusCode::INTERNAL_SERVER_ERROR, "something went wrong").into_response();
    };
    match crate::router::response::compressed(&bytes) {
        Some(compressed) => encoded(parts, compressed),
        None => Response::from_parts(parts, axum::body::Body::from(bytes)),
    }
}

const JSON: &str = "application/json";
const ACCEPT_ENCODING: &str = "accept-encoding";

// An answer whose body is sent compressed.
fn encoded(mut parts: axum::http::response::Parts, compressed: axum::body::Bytes) -> Response {
    parts.headers.remove(header::CONTENT_LENGTH);
    parts.headers.insert(header::CONTENT_ENCODING, header::HeaderValue::from_static(crate::router::response::COMPRESSION));
    Response::from_parts(parts, axum::body::Body::from(compressed))
}

// A name for one request, unlike any other's: when this server started (to the second, with its
// process) and the request's number since. It is on the answer (`REQUEST_ID_HEADER`) and in the
// request's log line, so a call someone reports is found in the log.
fn request_id() -> log::RequestId {
    static START: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    static NUMBER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let start = *START.get_or_init(|| (SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |since| since.as_secs()) << 24) ^ u64::from(std::process::id()));
    log::RequestId { start, number: NUMBER.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1 }
}

pub async fn check(State(app): State<App>, ConnectInfo(address): ConnectInfo<SocketAddr>, request: Request, next: Next) -> Response {
    let (created_at, started) = (SystemTime::now(), Instant::now());
    let request_id = request_id();
    // 1. the entry: a HEAD request is answered by its GET route
    let Some(path) = request.extensions().get::<MatchedPath>() else { return route_not_found().into_response() };
    let method = if request.method() == Method::HEAD { Method::GET } else { request.method().clone() };
    let Some(entry) = app.api.get(&format!("{method} {}", path.as_str())) else { return method_not_allowed().into_response() };
    let address = caller(app.config.config_is_behind_proxy, address.ip(), request.headers());
    let is_import = path.as_str().contains("/object-import-");

    // 2 to 5. the checks, the cache and the route
    let mut user_id = None;
    let response = match tokio::time::timeout(Duration::from_secs(REQUEST_TIMEOUT_SEC), answer(&app, entry, address, request, next, &mut user_id)).await {
        Ok(response) => response,
        Err(_) => Failure::new(StatusCode::REQUEST_TIMEOUT, format!("the request took longer than {REQUEST_TIMEOUT_SEC} seconds")).into_response(),
    };
    // a body over the limit is refused before the route reads it: answered in Electron's shape,
    // with the largest body the route takes (a file's for an import and for a project's route
    // that takes one, the usual one for any other)
    let mut response = if response.status() == StatusCode::PAYLOAD_TOO_LARGE {
        let body_bytes_max = if is_import {
            IMPORT_BODY_BYTES_MAX
        } else if entry.takes_file() {
            tuned().route_file_mb_max * MB_BYTES
        } else {
            REQUEST_BODY_BYTES_MAX
        };
        Failure::new(StatusCode::PAYLOAD_TOO_LARGE, format!("the body is larger than {body_bytes_max} bytes")).into_response()
    } else {
        response
    };
    // a request refused before its route ran (a query string or a body that cannot be read) is answered in Electron's shape too
    if response.status().is_client_error() && response.extensions().get::<FailureMessage>().is_none() && response.headers().get(header::CONTENT_TYPE).is_some_and(|kind| kind.as_bytes().starts_with(b"text/plain")) {
        let status = response.status();
        let words = axum::body::to_bytes(response.into_body(), REFUSAL_BYTES_MAX).await.ok().and_then(|bytes| String::from_utf8(bytes.to_vec()).ok()).filter(|words| !words.is_empty()).unwrap_or_else(|| "the request cannot be read".to_string());
        response = Failure::new(status, words).into_response();
    }
    if let Ok(value) = header::HeaderValue::from_str(&request_id.to_string()) {
        response.headers_mut().insert(REQUEST_ID_HEADER, value);
    }

    // 6. the log: never on a read replica, where nothing can be written
    if entry.is_log && !app.config.config_is_read_only {
        app.log.add(log::Line {
            created_at,
            created_by_id: user_id,
            api_id: i16::try_from(entry.id).unwrap_or(i16::MAX),
            method: log::method_code(method.as_str()),
            status_code: i16::try_from(response.status().as_u16()).unwrap_or(i16::MAX),
            response_time_ms: i32::try_from(started.elapsed().as_millis()).unwrap_or(i32::MAX),
            ip_address: address,
            error: response.extensions().get::<FailureMessage>().map(|message| message.0.clone()),
            request_id,
        });
    }
    response
}

async fn answer(app: &App, entry: &Entry, address: IpAddr, mut request: Request, next: Next, user_id: &mut Option<i64>) -> Response {
    if !entry.is_active {
        return route_off().into_response();
    }

    // 2. the token, then who the caller is, their role and their permission
    let mut counted = Counted::Address(network(address));
    if entry.is_token {
        match user_check(app, entry, request.headers()).await {
            Ok(user) => {
                (counted, *user_id) = (Counted::User(user.id), Some(user.id));
                request.extensions_mut().insert(user);
            }
            Err(failure) => return failure.into_response(),
        }
    }

    // 3. the rate limit: per user on a route with a token, per address on one without
    if let Some(rate_limit) = entry.rate_limit {
        if let Err(retry_sec) = app.rate_limit_counters.hit(entry.id, counted, rate_limit, Instant::now()) {
            let failure = Failure::new(StatusCode::TOO_MANY_REQUESTS, format!("rate limit reached: try again in {retry_sec} seconds"));
            return ([(header::RETRY_AFTER, retry_sec.to_string())], failure).into_response();
        }
    }

    // 4. the cache: an answer kept for this request is sent, and the route does not run
    let Some(cache) = entry.cache else { return caught(next.run(request)).await };
    let who = user_id.filter(|_| cache.is_per_user).map(|id| id.to_string()).unwrap_or_default();
    let key = format!("{}|{who}|{}", entry.id, request.uri().path_and_query().map_or("", |uri| uri.as_str()));
    let is_gzip_read = crate::router::response::accepts_gzip(request.headers());
    let kept_answer = |kept: crate::function::cache::Answer| {
        let (mut parts, ()) = Response::new(()).into_parts();
        if let Some(content_type) = kept.content_type {
            parts.headers.insert(header::CONTENT_TYPE, content_type);
        }
        parts.headers.insert(CACHE_HEADER, header::HeaderValue::from_static(CACHE_HEADER_HIT));
        match kept.compressed.filter(|_| is_gzip_read) {
            Some(compressed) => encoded(parts, compressed),
            None => Response::from_parts(parts, axum::body::Body::from(kept.body)),
        }
    };
    if let Some(kept) = app.cache.get(&key, Instant::now()) {
        return kept_answer(kept);
    }
    // not kept (never asked, or its time ended): one request makes the answer, and the others
    // that ask for the same meanwhile wait for it and are sent it. Without this, the moment a
    // costly answer ends, every caller of it would run the route at once
    let _making = app.cache.making(&key).await;
    if let Some(kept) = app.cache.get(&key, Instant::now()) {
        return kept_answer(kept);
    }

    // 5. the route; its answer is kept when it is a plain 200 (one the route compressed itself
    // fits only the callers that asked for it, so it is not kept; nor is a download, an export or
    // a file a project's code names: only a body and its type are kept, so it would be served
    // again without its file name, and an export is passed on as it arrives, never held). A JSON
    // answer is compressed here, once, and every caller that reads gzip is sent that
    let response = caught(next.run(request)).await;
    if !is_kept(&response) {
        return response;
    }
    let (parts, body) = response.into_parts();
    match axum::body::to_bytes(body, usize::MAX).await {
        Ok(bytes) => {
            let content_type = parts.headers.get(header::CONTENT_TYPE).cloned();
            let compressed = content_type.as_ref().filter(|value| value.as_bytes().starts_with(JSON.as_bytes())).and_then(|_| crate::router::response::compressed(&bytes));
            app.cache.put(key, crate::function::cache::Answer { content_type, body: bytes.clone(), compressed: compressed.clone() }, cache.ttl_sec, Instant::now());
            match compressed.filter(|_| is_gzip_read) {
                Some(compressed) => encoded(parts, compressed),
                None => Response::from_parts(parts, axum::body::Body::from(bytes)),
            }
        }
        Err(_) => Failure::new(StatusCode::INTERNAL_SERVER_ERROR, "something went wrong").into_response(),
    }
}

// Whether a route's answer may be kept by the cache: a plain 200 that is not a download.
fn is_kept(response: &Response) -> bool {
    response.status() == StatusCode::OK && !response.headers().contains_key(header::CONTENT_ENCODING) && !response.headers().contains_key(header::CONTENT_DISPOSITION)
}

// The address of whoever made the request. Directly reached, it is the connecting address, and
// the proxy header is ignored: anyone could write one. Behind a proxy every request connects from
// the proxy, which adds the address it received the request from as the last entry of its header
// (Azure writes it with its port); earlier entries are what the caller claimed, so are not trusted.
fn caller(is_behind_proxy: bool, connecting: IpAddr, headers: &HeaderMap) -> IpAddr {
    let forwarded = || {
        let last = headers.get(PROXY_ADDRESS_HEADER)?.to_str().ok()?.rsplit(',').next()?.trim();
        last.parse::<IpAddr>().ok().or_else(|| last.parse::<SocketAddr>().ok().map(|address| address.ip()))
    };
    is_behind_proxy.then(forwarded).flatten().unwrap_or(connecting).to_canonical()
}

// Who an address is counted as: itself, or for IPv6 its network (the first 64 bits), since one
// caller there holds a whole network of addresses and could take a new one for every call.
fn network(address: IpAddr) -> IpAddr {
    match address {
        IpAddr::V4(_) => address,
        IpAddr::V6(v6) => IpAddr::V6(std::net::Ipv6Addr::from(u128::from(v6) & !u128::from(u64::MAX))),
    }
}

// A route that crashes answers 500 in the usual shape instead of closing the connection. The
// crash itself is printed by Rust, with its file and line.
async fn caught(route: impl std::future::Future<Output = Response>) -> Response {
    match std::panic::AssertUnwindSafe(route).catch_unwind().await {
        Ok(response) => response,
        Err(_) => Failure::new(StatusCode::INTERNAL_SERVER_ERROR, "something went wrong").into_response(),
    }
}

// Every user is checked the same way; nobody skips a check.
async fn user_check(app: &App, entry: &Entry, headers: &HeaderMap) -> Result<User, Failure> {
    let claims = token::decode(&app.config.config_token_secret_key, bearer(headers)?, token::Kind::Access, token::now_sec()).map_err(|message| Failure::new(StatusCode::UNAUTHORIZED, message))?;
    let made_at = claims.iat;
    let mut user = User { id: claims.id, role: claims.role, permissions: claims.permissions };
    if entry.user_check_mode == Some(UserCheckMode::Postgres) {
        let failed = |error: String| {
            eprintln!("electron: user check: {error}");
            Failure::new(StatusCode::SERVICE_UNAVAILABLE, "postgres cannot be reached")
        };
        let client = app.shared.get(crate::postgres::Lane::Keyed).await.map_err(failed)?;
        // (the statement is the same for every request: its text is made once)
        static USER_SQL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| format!("SELECT role, permissions, deactivated_at IS NOT NULL, {} FROM users WHERE id = $1", token::ENDED_SQL));
        let found = crate::postgres::rows(&client, &USER_SQL, &[(&user.id, tokio_postgres::types::Type::INT8)]).await.map_err(|error| failed(crate::postgres::described(&error)))?;
        let row = found.first().ok_or_else(|| Failure::new(StatusCode::UNAUTHORIZED, "token invalid"))?;
        if row.get::<_, bool>(2) {
            return Err(Failure::new(StatusCode::FORBIDDEN, "account deactivated"));
        }
        // the row is read anyway, so a token ended by a password change or a logout stops here at once
        if let Some(message) = token::ended(made_at, row.get(3), row.get(4)) {
            return Err(Failure::new(StatusCode::UNAUTHORIZED, message));
        }
        (user.role, user.permissions) = (row.get(0), row.get(1));
    }
    if entry.role.as_ref().is_some_and(|roles| !roles.contains(&user.role)) {
        return Err(Failure::new(StatusCode::FORBIDDEN, "role not allowed"));
    }
    if entry.is_permission && !i32::try_from(entry.id).is_ok_and(|id| user.permissions.contains(&id)) {
        return Err(Failure::new(StatusCode::FORBIDDEN, "permission missing"));
    }
    Ok(user)
}

// How many calls each caller has made to each route in its current window, in memory.
// A window starts at a caller's first call and lasts `window_sec`.
pub struct RateLimitCounters(Mutex<HashMap<(u32, Counted), Window>>);

// Who a call is counted for: the user of the token, so each person has their own count wherever
// they are; without a token, the address the call came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Counted {
    User(i64),
    Address(IpAddr),
}

struct Window {
    count: u32,
    end: Instant,
}

impl RateLimitCounters {
    pub fn new() -> RateLimitCounters {
        RateLimitCounters(Mutex::new(HashMap::new()))
    }

    // Counts one call. Over the limit: the seconds until the window ends.
    fn hit(&self, id: u32, caller: Counted, rate_limit: RateLimit, now: Instant) -> Result<(), u64> {
        let mut windows = self.0.lock().expect("no code panics while holding this lock");
        let window = windows.entry((id, caller)).or_insert(Window { count: 0, end: now });
        if now >= window.end {
            *window = Window { count: 0, end: now + Duration::from_secs(rate_limit.window_sec) };
        }
        if window.count >= rate_limit.limit {
            return Err((window.end - now).as_secs() + 1);
        }
        window.count += 1;
        Ok(())
    }

    // How many callers are being counted.
    pub fn len(&self) -> usize {
        self.0.lock().expect("no code panics while holding this lock").len()
    }

    fn cleanup(&self, now: Instant) {
        self.0.lock().expect("no code panics while holding this lock").retain(|_, window| window.end > now);
    }
}

// Ended windows are removed on a timer, so callers that never return take no memory.
pub fn rate_limit_cleanup_start(app: App) {
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(Duration::from_secs(RATE_LIMIT_CLEANUP_SEC));
        loop {
            timer.tick().await;
            app.rate_limit_counters.cleanup(Instant::now());
            app.cache.cleanup(Instant::now());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    // An IPv6 caller is counted by its network, so a new address of the same network is the same caller.
    #[test]
    fn an_ipv6_caller_is_counted_by_its_network() {
        let of = |text: &str| network(text.parse().unwrap()).to_string();
        assert_eq!((of("2001:db8:1:2:aaaa:bbbb:cccc:dddd"), of("2001:db8:1:2::1"), of("2001:db8:1:3::1"), of("203.0.113.9")), ("2001:db8:1:2::".to_string(), "2001:db8:1:2::".to_string(), "2001:db8:1:3::".to_string(), "203.0.113.9".to_string()));
    }

    const TWO_PER_MINUTE: RateLimit = RateLimit { limit: 2, window_sec: 60 };

    fn caller(last: u8) -> IpAddr {
        IpAddr::from([10, 0, 0, last])
    }

    #[test]
    fn calls_over_the_limit_are_refused_until_the_window_ends() {
        let counters = RateLimitCounters::new();
        let start = Instant::now();
        assert_eq!(counters.hit(1, Counted::Address(caller(1)), TWO_PER_MINUTE, start), Ok(()));
        assert_eq!(counters.hit(1, Counted::Address(caller(1)), TWO_PER_MINUTE, start + Duration::from_secs(10)), Ok(()));
        assert_eq!(counters.hit(1, Counted::Address(caller(1)), TWO_PER_MINUTE, start + Duration::from_secs(20)), Err(41));
        assert_eq!(counters.hit(1, Counted::Address(caller(1)), TWO_PER_MINUTE, start + Duration::from_secs(60)), Ok(()));
    }

    #[test]
    fn each_caller_and_each_route_has_its_own_count() {
        let counters = RateLimitCounters::new();
        let now = Instant::now();
        let one_per_minute = RateLimit { limit: 1, window_sec: 60 };
        assert_eq!(counters.hit(1, Counted::Address(caller(1)), one_per_minute, now), Ok(()));
        assert_eq!(counters.hit(1, Counted::Address(caller(2)), one_per_minute, now), Ok(()));
        assert_eq!(counters.hit(2, Counted::Address(caller(1)), one_per_minute, now), Ok(()));
        assert!(counters.hit(1, Counted::Address(caller(1)), one_per_minute, now).is_err());
    }

    #[test]
    fn a_user_and_an_address_are_counted_apart() {
        let counters = RateLimitCounters::new();
        let now = Instant::now();
        let one_per_minute = RateLimit { limit: 1, window_sec: 60 };
        // two users from one address each have their own count; the address has its own too
        assert_eq!(counters.hit(1, Counted::User(7), one_per_minute, now), Ok(()));
        assert_eq!(counters.hit(1, Counted::User(8), one_per_minute, now), Ok(()));
        assert_eq!(counters.hit(1, Counted::Address(caller(1)), one_per_minute, now), Ok(()));
        assert!(counters.hit(1, Counted::User(7), one_per_minute, now).is_err());
    }

    #[test]
    fn ended_windows_are_removed() {
        let counters = RateLimitCounters::new();
        let start = Instant::now();
        counters.hit(1, Counted::Address(caller(1)), TWO_PER_MINUTE, start).unwrap();
        counters.hit(1, Counted::Address(caller(2)), TWO_PER_MINUTE, start + Duration::from_secs(30)).unwrap();
        counters.cleanup(start + Duration::from_secs(70));
        assert_eq!(counters.0.lock().unwrap().len(), 1);
    }

    #[test]
    fn every_key_of_an_entry_must_be_written() {
        assert!(serde_json::from_str::<Entry>(r#"{"id": 1, "is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": null, "is_log": false, "cache": null, "sql": null, "code": null, "input": null, "is_one_row": null}"#).is_ok());
        assert!(serde_json::from_str::<Entry>(r#"{"id": 1, "is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null}"#).unwrap_err().to_string().contains("missing field `rate_limit`"));
        assert!(serde_json::from_str::<Entry>(r#"{"id": 1, "is_active": true, "is_token": false, "is_permission": false, "user_check_mode": null, "rate_limit": null, "is_log": false, "cache": null, "sql": null, "code": null, "input": null, "is_one_row": null}"#).unwrap_err().to_string().contains("missing field `role`"));
        assert!(serde_json::from_str::<Entry>(r#"{"id": 1, "is_active": true, "is_token": true, "role": null, "is_permission": false, "user_check_mode": "memory", "rate_limit": null, "is_log": false, "cache": null, "sql": null, "code": null, "input": null, "is_one_row": null}"#).unwrap_err().to_string().contains("unknown variant `memory`"));
        assert!(serde_json::from_str::<Entry>(r#"{"id": 1, "is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": null, "is_log": false, "cache": null, "timeout": 5}"#).unwrap_err().to_string().contains("unknown field `timeout`"));
        assert!(serde_json::from_str::<Entry>(r#"{"id": 1, "is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": null, "is_log": false}"#).unwrap_err().to_string().contains("missing field `cache`"));
        assert!(serde_json::from_str::<Entry>(r#"{"id": 1, "is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": null, "is_log": false, "cache": {"ttl_sec": 60}}"#).unwrap_err().to_string().contains("missing field `is_per_user`"));
        assert_eq!(serde_json::from_str::<Entry>(r#"{"id": 1, "is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": null, "is_log": false, "cache": {"ttl_sec": 60, "is_per_user": false}, "sql": null, "code": null, "input": null, "is_one_row": null}"#).unwrap().cache, Some(Cache { ttl_sec: 60, is_per_user: false }));
        assert!(serde_json::from_str::<Entry>(r#"{"id": 1, "is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": {"limit": 5}, "is_log": false, "cache": null, "sql": null, "code": null, "input": null, "is_one_row": null}"#).unwrap_err().to_string().contains("missing field `window_sec`"));
    }

    #[test]
    fn the_caller_is_the_proxy_header_only_behind_a_proxy() {
        let connecting = caller(9);
        let with = |value: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(PROXY_ADDRESS_HEADER, value.parse().unwrap());
            headers
        };
        let from = |is_behind_proxy, headers: &HeaderMap| super::caller(is_behind_proxy, connecting, headers);
        // reached directly: the header is ignored, whatever it says
        assert_eq!(from(false, &with("1.2.3.4")), connecting);
        // behind a proxy: the last entry, with or without a port; what the caller claimed before it is not trusted
        assert_eq!(from(true, &with("1.2.3.4")), IpAddr::from([1, 2, 3, 4]));
        assert_eq!(from(true, &with("9.9.9.9, 1.2.3.4:5678")), IpAddr::from([1, 2, 3, 4]));
        assert_eq!(from(true, &with("2001:db8::1")), "2001:db8::1".parse::<IpAddr>().unwrap());
        // no header, or one that is not an address: the connecting address
        assert_eq!(from(true, &HeaderMap::new()), connecting);
        assert_eq!(from(true, &with("unknown")), connecting);
    }

    #[tokio::test]
    async fn a_route_that_crashes_answers_500() {
        let answered = caught(async { StatusCode::OK.into_response() }).await;
        assert_eq!(answered.status(), StatusCode::OK);
        let crashed = caught(async { panic!("a crash inside a route") }).await;
        assert_eq!(crashed.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }

    // The cache keeps a body and its type only, so an answer that is more than that is not kept:
    // a download (its file name is a header), one already compressed, one that failed.
    #[test]
    fn a_download_is_never_kept_by_the_cache() {
        let plain = ([(header::CONTENT_TYPE, "text/csv; charset=utf-8")], "id\n1\n").into_response();
        assert!(is_kept(&plain));
        let download = ([(header::CONTENT_TYPE, "text/csv; charset=utf-8"), (header::CONTENT_DISPOSITION, "attachment; filename=\"test.csv\"")], "id\n1\n").into_response();
        assert!(!is_kept(&download));
        assert!(!is_kept(&([(header::CONTENT_ENCODING, "gzip")], "x").into_response()));
        assert!(!is_kept(&StatusCode::NOT_FOUND.into_response()));
    }

    #[test]
    fn the_routes_that_ask_for_a_permission_are_listed_by_id() {
        let entry = |id: u32, is_permission: bool| format!(r#""GET /{id}": {{"id": {id}, "is_active": true, "is_token": true, "role": null, "is_permission": {is_permission}, "user_check_mode": "postgres", "rate_limit": null, "is_log": false, "cache": null, "sql": null, "code": null, "input": null, "is_one_row": null}}"#);
        let api: Api = serde_json::from_str(&format!("{{{}}}", [entry(30, true), entry(4, false), entry(12, true)].join(", "))).unwrap();
        assert_eq!(permission_ids(&api), [12, 30]);
    }
}
