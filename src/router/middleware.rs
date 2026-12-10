// The one middleware: each request checked against its `api.json` entry before the route runs; nothing else decides.
// A token route finds the caller in the request extensions (`User`).

mod rate_limit;

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant, SystemTime};

use axum::extract::{ConnectInfo, Request, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use futures_util::FutureExt;
use serde::{Deserialize, Serialize};

use crate::constant::{API_METHOD, CACHE_ANSWER_BYTES_MAX, CACHE_HEADER, COMPRESS_INLINE_BYTES_MAX, CACHE_HEADER_HIT, JSON_KIND, CORS_ALLOW_HEADER, CORS_EXPOSE_HEADER, CORS_MAX_AGE_SEC, CORS_ORIGIN_ANY, PROXY_ADDRESS_HEADER, ENDED_CLEANUP_SEC, PAGE_CONTENT_POLICY, REQUEST_ID_HEADER, SECURITY_HEADER, REFUSAL_BYTES_MAX, REQUEST_TIMEOUT_SEC};
use crate::function::log;
use crate::router::response::{compressed_parts, route_off, Failure, FailureMessage, Parts};
use crate::function::route::Ready;
use crate::function::token;
use crate::App;
pub use rate_limit::{retry_after_sec, Counted, RateLimitCounters};

// Keyed "METHOD /path". A key left out means nothing (false, none): every flag reads false when absent, except
// `user_check_mode`, which load fills `Token` on a token route left without it (`load::api_read`): an `Entry` built elsewhere
// says it itself, or its ended tokens go unchecked.
pub type Api = BTreeMap<String, Entry>;

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Entry {
    // 1 to i16::MAX (`log_api.api_id`); a permission is it widened to integer
    pub id: i16,
    // anyone may call; else a token is needed
    pub is_public: bool,
    // answers 404 `route is switched off`
    pub is_off: bool,
    pub role: Option<Vec<i16>>,
    pub is_permission: bool,
    pub user_check_mode: Option<UserCheckMode>,
    pub rate_limit: Option<RateLimit>,
    // no `log_api` row
    pub is_unlogged: bool,
    pub cache: Option<Cache>,
    // a project's own JSON-body route: its body cap in MB, over `REQUEST_BODY_MB` (`route::written` checks it)
    pub body_mb: Option<usize>,
    // one statement (`sql`) or a registered function (`code`: Electron's in `router/mod.rs`, a project's by its program); `function/route.rs` reads them
    pub sql: Option<String>,
    pub code: Option<String>,
    pub input: serde_json::Map<String, serde_json::Value>,
    pub is_one_row: bool,
    // one of Electron's routes: a statement of the project's `sql/` run before the work, answering whether the call may go on
    pub check_sql: Option<String>,
    // a project's copy of one of Electron's object routes, by its key: that route's work and input with this entry's access and checks (`load::api_read`)
    pub core: Option<String>,
}

// every key an entry may hold, `access` too (a test holds it to `Entry` and the guide)
#[cfg(test)]
pub const ENTRY_KEY: [&str; 17] = ["id", "is_public", "is_off", "role", "is_permission", "user_check_mode", "rate_limit", "is_unlogged", "cache", "body_mb", "sql", "code", "input", "is_one_row", "check_sql", "core", "access"];

// A GET route's 200 answer, kept until its time ends: in this server's memory, or in Redis (`mode`).
#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Cache {
    pub ttl_sec: u64,
    pub is_per_user: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<Mode>,
}

// Where a cache or rate limit is kept: left out, this server's memory; `redis`, the Redis of `config_redis_url`, shared by
// every server on it. `"memory"` written says nothing (`api_read` refuses it).
#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Redis,
}

// Where a token route takes role and permissions from, and whether a deactivated user is stopped at once.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UserCheckMode {
    // no read; a change applies at the next token (login or refresh)
    Token,
    // `users` row read per request: a change applies at once
    Postgres,
}

#[derive(Debug, Clone, PartialEq)]
pub struct User {
    pub id: i64,
    pub role: i16,
    pub permissions: Vec<i32>,
}

// Electron's routes that only read (GET, no file, nothing written, no export): their `postgres` user check may run beside them
const USER_CHECK_ALONGSIDE_CODE: [&str; 13] = ["private_user_read", "private_object_read", "private_object_group", "my_object_read", "my_object_group", "my_api_usage", "my_message_inbox", "my_message_thread", "admin_monitor", "admin_user_read", "admin_job_read", "admin_object_read", "admin_object_group"];

// Every route id asking for a permission: given to the root user at each start.
pub fn permission_ids(api: &Api) -> Vec<i32> {
    let mut ids: Vec<i32> = api.values().filter(|entry| entry.is_permission).map(|entry| i32::from(entry.id)).collect();
    ids.sort_unstable();
    ids
}

// For `/info`: permission id -> route, so a page granting permissions shows what each number allows.
pub fn permission_names(api: &Api) -> serde_json::Value {
    let mut named: Vec<(i16, &String)> = api.iter().filter(|(_, entry)| entry.is_permission).map(|(route, entry)| (entry.id, route)).collect();
    named.sort_unstable();
    named.into_iter().map(|(id, route)| (id.to_string(), serde_json::Value::String(route.clone()))).collect::<serde_json::Map<_, _>>().into()
}

// "Authorization: Bearer <token>".
pub fn bearer(headers: &HeaderMap) -> Result<&str, Failure> {
    headers.get(header::AUTHORIZATION).and_then(|value| value.to_str().ok()).and_then(|value| value.strip_prefix("Bearer ")).filter(|token| !token.is_empty()).ok_or_else(|| Failure::new(StatusCode::UNAUTHORIZED, "token missing"))
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RateLimit {
    pub limit: u32,
    pub window_sec: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<Mode>,
}

// `cors_origin`. Browsers only; non-browser callers unaffected.
#[derive(Debug, Clone, PartialEq)]
pub enum Cors {
    None,
    Any,
    Only(Vec<String>),
}

impl Cors {
    // [] none, ["*"] any, else origins
    pub fn read(written: &[String]) -> Result<Cors, String> {
        let wrong = || format!("must be [] (none), [\"{CORS_ORIGIN_ANY}\"] (any), or origins, each http:// or https:// with its host and no path, each once ([\"https://app.example.com\"])");
        match written {
            [] => return Ok(Cors::None),
            [any] if any == CORS_ORIGIN_ANY => return Ok(Cors::Any),
            _ => {}
        }
        let mut origins: Vec<String> = Vec::new();
        for origin in written {
            let host = origin.strip_prefix("https://").or_else(|| origin.strip_prefix("http://")).ok_or_else(wrong)?;
            if host.is_empty() || host.contains(|character: char| character == '/' || character.is_whitespace()) || origins.iter().any(|known| known == origin) {
                return Err(wrong());
            }
            origins.push(origin.to_string());
        }
        Ok(Cors::Only(origins))
    }

    // None: not allowed.
    fn allow(&self, origin: Option<&str>) -> Option<header::HeaderValue> {
        match (self, origin?) {
            (Cors::None, _) => None,
            (Cors::Any, _) => Some(header::HeaderValue::from_static(CORS_ORIGIN_ANY)),
            (Cors::Only(origins), origin) => origins.iter().any(|known| known == origin).then(|| header::HeaderValue::from_str(origin).ok()).flatten(),
        }
    }
}

// Before route lookup: preflight (OPTIONS, no route's method) answered here; every answer to an allowed origin names it.
async fn cors(app: &App, request: Request, next: Next) -> Response {
    if app.cors == Cors::None {
        return next.run(request).await;
    }
    let allowed = app.cors.allow(request.headers().get(header::ORIGIN).and_then(|origin| origin.to_str().ok()));
    let is_question = request.method() == Method::OPTIONS && request.headers().contains_key(header::ACCESS_CONTROL_REQUEST_METHOD);
    let mut response = match (is_question, &allowed) {
        (true, Some(_)) => (StatusCode::NO_CONTENT, [(header::ACCESS_CONTROL_ALLOW_METHODS, API_METHOD.join(", ")), (header::ACCESS_CONTROL_ALLOW_HEADERS, CORS_ALLOW_HEADER.to_string()), (header::ACCESS_CONTROL_MAX_AGE, CORS_MAX_AGE_SEC.to_string())]).into_response(),
        (true, None) => Failure::new(StatusCode::FORBIDDEN, "origin not allowed (server.cors_origin)").into_response(),
        (false, _) => next.run(request).await,
    };
    if let Some(allowed) = allowed {
        response.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, allowed);
        response.headers_mut().insert(header::ACCESS_CONTROL_EXPOSE_HEADERS, header::HeaderValue::from_static(CORS_EXPOSE_HEADER));
    }
    // answer varies by origin: Vary so no cache serves one origin's to another
    if app.cors != Cors::Any {
        response.headers_mut().append(header::VARY, header::HeaderValue::from_static("origin"));
    }
    response
}

// Around everything, incl. no-route/no-method answers (the one layer of the router, so a request is wrapped once): CORS;
// nosniff, no framing, no referrer; pages get `PAGE_CONTENT_POLICY`.
// JSON >= COMPRESS_BYTES_MIN gzipped for gzip callers; files (exports) and already-compressed answers passed through.
pub async fn outer(State(app): State<App>, request: Request, next: Next) -> Response {
    let is_gzip_read = crate::router::response::accepts_gzip(request.headers());
    let mut response = cors(&app, request, next).await;
    let headers = response.headers_mut();
    // the headers added here and the route's, in one growth
    headers.reserve(SECURITY_HEADER.len() + ADDED_HEADER_ROOM);
    for (name, value) in SECURITY_HEADER {
        headers.insert(header::HeaderName::from_static(name), header::HeaderValue::from_static(value));
    }
    let content_type = headers.get(header::CONTENT_TYPE).map(header::HeaderValue::as_bytes).unwrap_or_default();
    let (is_page, is_json) = (content_type.starts_with(b"text/html"), content_type.starts_with(JSON_KIND.as_bytes()));
    if is_page {
        headers.insert(header::CONTENT_SECURITY_POLICY, header::HeaderValue::from_static(PAGE_CONTENT_POLICY));
    }
    if !is_json {
        return response;
    }
    if !headers.get_all(header::VARY).iter().any(|value| value == ACCEPT_ENCODING) {
        headers.append(header::VARY, header::HeaderValue::from_static(ACCEPT_ENCODING));
    }
    if !is_gzip_read || headers.contains_key(header::CONTENT_ENCODING) {
        return response;
    }
    let (head, body) = response.into_parts();
    let Ok(mut parts) = Parts::read(body).await else {
        return Failure::internal().into_response();
    };
    // a large answer (up to `limit.read_answer_mb`) on a blocking thread: a runtime thread never stalls on its gzip
    let (parts, compressed) = if parts.iter().map(axum::body::Bytes::len).sum::<usize>() <= COMPRESS_INLINE_BYTES_MAX {
        let compressed = compressed_parts(parts.make_contiguous());
        (parts, compressed)
    } else {
        let compressing = tokio::task::spawn_blocking(move || {
            let compressed = compressed_parts(parts.make_contiguous());
            (parts, compressed)
        });
        match compressing.await {
            Ok(done) => done,
            Err(_) => return Failure::internal().into_response(),
        }
    };
    match compressed {
        Some(compressed) => encoded(head, compressed),
        None => Response::from_parts(head, axum::body::Body::new(Parts::new(parts))),
    }
}

const ACCEPT_ENCODING: &str = "accept-encoding";
// besides the security headers: content policy, vary, encoding, request id
const ADDED_HEADER_ROOM: usize = 4;

fn encoded(mut parts: axum::http::response::Parts, compressed: axum::body::Bytes) -> Response {
    parts.headers.remove(header::CONTENT_LENGTH);
    parts.headers.insert(header::CONTENT_ENCODING, header::HeaderValue::from_static(crate::router::response::COMPRESSION));
    Response::from_parts(parts, axum::body::Body::from(compressed))
}

// two hex numbers of 64 bits and a dash
const REQUEST_ID_BYTES_MAX: usize = 33;

// Unique per request: server start (second, pid) + request number. In `REQUEST_ID_HEADER` and the log line, to find a reported call.
fn request_id() -> log::RequestId {
    static START: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    static NUMBER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let start = *START.get_or_init(|| (SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |since| since.as_secs()) << 24) ^ u64::from(std::process::id()));
    log::RequestId { start, number: NUMBER.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1 }
}

// Body over the limit: refused before the route reads it, in Electron's shape with the route's max. A 413 the route raised
// itself (a `Failure`: its own words) is kept.
fn too_large(response: Response, bytes_max: usize) -> Response {
    if response.status() == StatusCode::PAYLOAD_TOO_LARGE && response.extensions().get::<FailureMessage>().is_none() {
        Failure::new(StatusCode::PAYLOAD_TOO_LARGE, format!("the body is larger than {bytes_max} bytes")).into_response()
    } else {
        response
    }
}

// Around each route, called by its handler, the route's work after it (HEAD is answered by its GET route).
pub async fn check(app: &App, ready: &Ready, mut request: Request) -> Response {
    let route = &ready.route;
    // set for every connection by `start::serve`
    let Some(&ConnectInfo(address)) = request.extensions().get::<ConnectInfo<SocketAddr>>() else {
        eprintln!("electron: route '{}' was called without the address that connected", route.key);
        return Failure::internal().into_response();
    };
    let (created_at, started) = (SystemTime::now(), Instant::now());
    let request_id = request_id();
    // handed to the route: a buffered row's refusal, logged later, names its call
    request.extensions_mut().insert(request_id);
    // 1. entry
    let entry = &app.api[&route.key];
    let address = caller(app.config.is_behind_proxy, address.ip(), request.headers());

    // 2-6. checks, cache, route
    let mut user_id = None;
    let response = match tokio::time::timeout(Duration::from_secs(REQUEST_TIMEOUT_SEC), answer(app, ready, entry, address, request, &mut user_id)).await {
        Ok(response) => response,
        Err(_) => Failure::new(StatusCode::GATEWAY_TIMEOUT, format!("the request took longer than {REQUEST_TIMEOUT_SEC} seconds")).into_response(),
    };
    let mut response = too_large(response, route.body_bytes_max());
    // refused before the route ran (unreadable query or body): Electron's shape too
    if response.status().is_client_error() && response.extensions().get::<FailureMessage>().is_none() && response.headers().get(header::CONTENT_TYPE).is_some_and(|kind| kind.as_bytes().starts_with(b"text/plain")) {
        let status = response.status();
        let words = axum::body::to_bytes(response.into_body(), REFUSAL_BYTES_MAX).await.ok().and_then(|bytes| String::from_utf8(bytes.to_vec()).ok()).filter(|words| !words.is_empty()).unwrap_or_else(|| "the request cannot be read".to_string());
        response = Failure::new(status, words).into_response();
    }
    // written in place, one copy into the header
    let mut written = [0_u8; REQUEST_ID_BYTES_MAX];
    let length = {
        let mut cursor = std::io::Cursor::new(&mut written[..]);
        let _ = std::io::Write::write_fmt(&mut cursor, format_args!("{request_id}"));
        usize::try_from(cursor.position()).unwrap_or_default()
    };
    if let Ok(value) = header::HeaderValue::from_bytes(&written[..length]) {
        response.headers_mut().insert(header::HeaderName::from_static(REQUEST_ID_HEADER), value);
    }

    // 7. log: never on a read replica
    if !entry.is_unlogged && !app.config.is_read_only {
        app.log.add(log::Line {
            created_at,
            created_by_id: user_id,
            api_id: entry.id,
            method: log::method_code(route.method.as_str()),
            status_code: i16::try_from(response.status().as_u16()).unwrap_or(i16::MAX),
            response_time_ms: i32::try_from(started.elapsed().as_millis()).unwrap_or(i32::MAX),
            ip_address: Some(address),
            error: response.extensions().get::<FailureMessage>().map(|message| message.0.as_str()),
            request_id: Some(request_id),
        });
    }
    response
}

async fn answer(app: &App, ready: &Ready, entry: &Entry, address: IpAddr, mut request: Request, user_id: &mut Option<i64>) -> Response {
    if entry.is_off {
        return route_off().into_response();
    }

    // 2. token: who calls
    let mut counted = Counted::Address(network(address));
    let claims = if entry.is_public {
        None
    } else {
        let decoded = bearer(request.headers()).and_then(|sent| token::decode(&app.config.config_token_secret_key, sent, token::Kind::Access, token::now_sec()).map_err(|message| Failure::new(StatusCode::UNAUTHORIZED, message)));
        match decoded {
            Ok(claims) => {
                (counted, *user_id) = (Counted::User(claims.id), Some(claims.id));
                Some(claims)
            }
            Err(failure) => return failure.into_response(),
        }
    };

    // 3. rate limit, before the checks that may refuse (a refused call counts too): per user with a token, per address without;
    // in memory, or in Redis (an error there: 503)
    if let Some(rate_limit) = entry.rate_limit {
        let hit = match (rate_limit.mode, &app.redis) {
            (None, _) => match app.rate_limit_counters.hit(entry.id, counted, rate_limit, Instant::now()) {
                Ok(hit) => hit,
                Err(failure) => return failure.into_response(),
            },
            (Some(Mode::Redis), Some(redis)) => match redis.hit(entry.id, counted, rate_limit).await {
                Ok(hit) => hit,
                Err(failure) => return failure.into_response(),
            },
            // `load::redis_needed` stops such a start
            (Some(Mode::Redis), None) => return Failure::internal().into_response(),
        };
        if let Err(retry_sec) = hit {
            let failure = Failure::new(StatusCode::TOO_MANY_REQUESTS, format!("rate limit reached: try again in {retry_sec} seconds"));
            return ([(header::RETRY_AFTER, retry_sec.to_string())], failure).into_response();
        }
    }

    // 4. caller: ended tokens, the row on `postgres` routes, role, permission
    if let Some(claims) = claims {
        // an uncached read of Electron's on a `postgres` route, the token allowing it: the row's check and the read run at once
        // (one trip, not two); the read is answered only if the row says what the token does,
        // else dropped and run again as the row says, or the row's refusal answered
        let is_alongside = entry.user_check_mode == Some(UserCheckMode::Postgres) && (ready.route.is_core || ready.route.core.is_some()) && entry.cache.is_none() && entry.check_sql.is_none() && entry.code.as_deref().is_some_and(|code| USER_CHECK_ALONGSIDE_CODE.contains(&code));
        let assumed = is_alongside.then(|| User { id: claims.id, role: claims.role, permissions: claims.permissions.clone() }).filter(|assumed| allowed(entry, assumed).is_ok());
        if let Some(assumed) = assumed {
            let (parts, body) = request.into_parts();
            let again = parts.clone();
            let mut assumed_request = Request::from_parts(parts, body);
            assumed_request.extensions_mut().insert(assumed.clone());
            let (checked, response) = tokio::join!(user_check(app, entry, claims), caught(crate::router::serve(app, ready, assumed_request)));
            return match checked {
                Ok(user) if user == assumed => response,
                Ok(user) => {
                    let mut request = Request::from_parts(again, axum::body::Body::empty());
                    request.extensions_mut().insert(user);
                    caught(crate::router::serve(app, ready, request)).await
                }
                Err(failure) => failure.into_response(),
            };
        }
        match user_check(app, entry, claims).await {
            Ok(user) => drop(request.extensions_mut().insert(user)),
            Err(failure) => return failure.into_response(),
        }
    }

    // 5. cache hit: route does not run
    let Some(cache) = entry.cache else { return caught(crate::router::serve(app, ready, request)).await };
    let path_and_query = request.uri().path_and_query().map_or("", |uri| uri.as_str()).to_string();
    let who = user_id.filter(|_| cache.is_per_user);
    let redis = match (cache.mode, &app.redis) {
        (None, _) => None,
        (Some(Mode::Redis), Some(redis)) => Some(redis),
        // `load::redis_needed` stops such a start
        (Some(Mode::Redis), None) => return Failure::internal().into_response(),
    };
    let key = crate::function::cache::key(entry.id, who, &path_and_query);
    let is_gzip_read = crate::router::response::accepts_gzip(request.headers());
    let kept_answer = |kept: crate::function::cache::Stored| {
        let (mut parts, ()) = Response::new(()).into_parts();
        if let Some(content_type) = kept.content_type.clone() {
            parts.headers.insert(header::CONTENT_TYPE, content_type);
        }
        parts.headers.insert(header::HeaderName::from_static(CACHE_HEADER), header::HeaderValue::from_static(CACHE_HEADER_HIT));
        if let Some(gzip) = kept.gzip().filter(|_| is_gzip_read) {
            return encoded(parts, gzip);
        }
        match kept.plain() {
            Ok(plain) => Response::from_parts(parts, axum::body::Body::from(plain)),
            Err(_) => Failure::internal().into_response(),
        }
    };
    // memory, or Redis (an error there: 503, the route not run)
    let found = || async {
        match redis {
            None => Ok(app.cache.get(&key, Instant::now())),
            Some(redis) => redis.get(&key).await,
        }
    };
    match found().await {
        Ok(Some(kept)) => return kept_answer(kept),
        Ok(None) => {}
        Err(failure) => return failure.into_response(),
    }
    // miss: the first request of this server makes the answer, concurrent ones wait for it, else an expiring costly answer is made
    // by every caller at once (in Redis, each server makes its own once). A waiter looks again (the first just found none: no
    // second Redis trip); one that still finds none (not kept: a refusal, too large, Redis failing) runs the route itself,
    // holding nothing, so such callers never run one after another
    let making = app.cache.making(&key).await;
    if making.is_none() {
        match found().await {
            Ok(Some(kept)) => return kept_answer(kept),
            Ok(None) => {}
            Err(failure) => return failure.into_response(),
        }
    }

    // 6. route; kept only if a plain 200: not self-compressed (fits only gzip callers), not a download/export/named file (only body and type are kept, the file name would be lost; exports stream).
    // JSON compressed here once and kept so (`cache::Stored`)
    let response = caught(crate::router::serve(app, ready, request)).await;
    if !is_kept(&response) {
        return response;
    }
    let (parts, body) = response.into_parts();
    match axum::body::to_bytes(body, usize::MAX).await {
        Ok(bytes) => {
            let content_type = parts.headers.get(header::CONTENT_TYPE).cloned();
            let is_json = content_type.as_ref().is_some_and(|value| value.as_bytes().starts_with(JSON_KIND.as_bytes()));
            let kept = match redis {
                None => app.cache.put(key, content_type, bytes.clone(), is_json, cache.ttl_sec, Instant::now()),
                Some(redis) => match crate::function::cache::kept(content_type, bytes.clone(), is_json, CACHE_ANSWER_BYTES_MAX) {
                    Some(kept) => {
                        // the route ran: its answer is sent even when Redis fails to keep it (printed by `redis.rs`)
                        let _ = redis.put(&key, &kept, cache.ttl_sec).await;
                        kept
                    }
                    None => return Response::from_parts(parts, axum::body::Body::from(bytes)),
                },
            };
            match kept.gzip().filter(|_| is_gzip_read) {
                Some(gzip) => encoded(parts, gzip),
                None => Response::from_parts(parts, axum::body::Body::from(bytes)),
            }
        }
        Err(_) => Failure::internal().into_response(),
    }
}

fn is_kept(response: &Response) -> bool {
    response.status() == StatusCode::OK && !response.headers().contains_key(header::CONTENT_ENCODING) && !response.headers().contains_key(header::CONTENT_DISPOSITION)
}

// Direct: the connecting address; the proxy header is ignored (forgeable). Behind a proxy: the last header entry (Azure adds a port); earlier entries are caller claims, untrusted.
fn caller(is_behind_proxy: bool, connecting: IpAddr, headers: &HeaderMap) -> IpAddr {
    let forwarded = || {
        // the last line too: a proxy may add its own line instead of appending to the caller's
        let last = headers.get_all(PROXY_ADDRESS_HEADER).iter().next_back()?.to_str().ok()?.rsplit(',').next()?.trim();
        last.parse::<IpAddr>().ok().or_else(|| last.parse::<SocketAddr>().ok().map(|address| address.ip()))
    };
    is_behind_proxy.then(forwarded).flatten().unwrap_or(connecting).to_canonical()
}

// For a limit a route keeps itself (`export::csv`): the token user, else the address as the rate limit sees it.
pub fn counted(is_behind_proxy: bool, user: Option<&User>, connecting: SocketAddr, headers: &HeaderMap) -> Counted {
    match user {
        Some(user) => Counted::User(user.id),
        None => Counted::Address(network(caller(is_behind_proxy, connecting.ip(), headers))),
    }
}

// IPv6: the /64 network, since one caller holds a whole network and could take a new address per call.
fn network(address: IpAddr) -> IpAddr {
    match address {
        IpAddr::V4(_) => address,
        IpAddr::V6(v6) => IpAddr::V6(std::net::Ipv6Addr::from(u128::from(v6) & !u128::from(u64::MAX))),
    }
}

// A crashing route answers 500 in the usual shape, not a closed connection; Rust prints the panic.
async fn caught(route: impl std::future::Future<Output = Response>) -> Response {
    match std::panic::AssertUnwindSafe(route).catch_unwind().await {
        Ok(response) => response,
        Err(_) => Failure::internal().into_response(),
    }
}

async fn user_check(app: &App, entry: &Entry, claims: token::Claims) -> Result<User, Failure> {
    // token mode: a token made before the server ended the user's tokens is refused
    if entry.user_check_mode == Some(UserCheckMode::Token) && app.ended.is_ended(claims.id, claims.iat) {
        return Err(Failure::new(StatusCode::UNAUTHORIZED, "token ended: renew it"));
    }
    let mut user = User { id: claims.id, role: claims.role, permissions: claims.permissions.clone() };
    if entry.user_check_mode == Some(UserCheckMode::Postgres) {
        let failed = |error: String| Failure::unreachable("user check", error);
        let client = app.shared.get(crate::postgres::Lane::Keyed).await.map_err(failed)?;
        let found = crate::postgres::rows(&client, "SELECT role, permissions, deactivated_at IS NOT NULL, session FROM users WHERE id = $1", &[(&user.id, tokio_postgres::types::Type::INT8)]).await.map_err(|error| failed(crate::postgres::described(&error)))?;
        let row = found.first().ok_or_else(|| Failure::new(StatusCode::UNAUTHORIZED, "token invalid"))?;
        if row.get::<_, bool>(2) {
            return Err(Failure::new(StatusCode::FORBIDDEN, "account deactivated"));
        }
        // row read anyway: a token of an ended session (logout, password change, deactivation) stops here at once
        if let Some(message) = token::ended(&claims, row.get(3)) {
            return Err(Failure::new(StatusCode::UNAUTHORIZED, message));
        }
        (user.role, user.permissions) = (row.get(0), row.get(1));
    }
    allowed(entry, &user)?;
    Ok(user)
}

fn allowed(entry: &Entry, user: &User) -> Result<(), Failure> {
    if entry.role.as_ref().is_some_and(|roles| !roles.contains(&user.role)) {
        return Err(Failure::new(StatusCode::FORBIDDEN, "role not allowed"));
    }
    if entry.is_permission && !user.permissions.contains(&i32::from(entry.id)) {
        return Err(Failure::new(StatusCode::FORBIDDEN, "permission missing"));
    }
    Ok(())
}

// Timer removing ended things: rate-limit windows (so callers that never return take no memory), expired cache (`cache::Store::cleanup`), ended users past token life (`token::Ended::cleanup`).
pub fn ended_cleanup_start(app: App) {
    tokio::spawn(async move {
        let mut timer = tokio::time::interval(Duration::from_secs(ENDED_CLEANUP_SEC));
        loop {
            timer.tick().await;
            app.rate_limit_counters.cleanup(Instant::now());
            app.cache.cleanup(Instant::now());
            app.ended.cleanup(token::now_sec());
        }
    });
}

#[cfg(test)]
mod tests;
