// The one middleware: every request to a route is checked against the route's entry in
// `api.json` before the route runs. Nothing else decides whether a request may proceed.

use std::collections::{BTreeMap, HashMap};
use std::net::{IpAddr, SocketAddr};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::extract::{ConnectInfo, MatchedPath, Request, State};
use axum::http::{header, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use crate::constant::RATE_LIMIT_CLEANUP_SEC;
use crate::response::{method_not_allowed, route_not_found, Failure};
use crate::App;

// `api.json`: one entry per route, keyed "METHOD /path". Every key is mandatory on every entry.
pub type Api = BTreeMap<String, Entry>;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub id: u32,
    pub is_active: bool,
    #[serde(deserialize_with = "written")]
    pub rate_limit: Option<RateLimit>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RateLimit {
    pub limit: u32,
    pub window_sec: u64,
}

// A key that may be null must still be written: without this, a missing key would read as null.
fn written<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(deserializer: D) -> Result<Option<T>, D::Error> {
    Option::<T>::deserialize(deserializer)
}

pub async fn check(State(app): State<App>, ConnectInfo(address): ConnectInfo<SocketAddr>, request: Request, next: Next) -> Response {
    // 1. the entry: a HEAD request is answered by its GET route
    let Some(path) = request.extensions().get::<MatchedPath>() else { return route_not_found().into_response() };
    let method = if request.method() == Method::HEAD { &Method::GET } else { request.method() };
    let Some(entry) = app.api.get(&format!("{method} {}", path.as_str())) else { return method_not_allowed().into_response() };
    if !entry.is_active {
        return route_not_found().into_response();
    }

    // 2. the rate limit
    if let Some(rate_limit) = entry.rate_limit {
        if let Err(retry_sec) = app.rate_limit_counters.hit(entry.id, address.ip().to_canonical(), rate_limit, Instant::now()) {
            let failure = Failure::new(StatusCode::TOO_MANY_REQUESTS, format!("rate limit reached: try again in {retry_sec} seconds"));
            return ([(header::RETRY_AFTER, retry_sec.to_string())], failure).into_response();
        }
    }

    // 3. the route
    next.run(request).await
}

// How many calls each caller has made to each route in its current window, in memory.
// A window starts at a caller's first call and lasts `window_sec`.
pub struct RateLimitCounters(Mutex<HashMap<(u32, IpAddr), Window>>);

struct Window {
    count: u32,
    end: Instant,
}

impl RateLimitCounters {
    pub fn new() -> RateLimitCounters {
        RateLimitCounters(Mutex::new(HashMap::new()))
    }

    // Counts one call. Over the limit: the seconds until the window ends.
    fn hit(&self, id: u32, caller: IpAddr, rate_limit: RateLimit, now: Instant) -> Result<(), u64> {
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
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const TWO_PER_MINUTE: RateLimit = RateLimit { limit: 2, window_sec: 60 };

    fn caller(last: u8) -> IpAddr {
        IpAddr::from([10, 0, 0, last])
    }

    #[test]
    fn calls_over_the_limit_are_refused_until_the_window_ends() {
        let counters = RateLimitCounters::new();
        let start = Instant::now();
        assert_eq!(counters.hit(1, caller(1), TWO_PER_MINUTE, start), Ok(()));
        assert_eq!(counters.hit(1, caller(1), TWO_PER_MINUTE, start + Duration::from_secs(10)), Ok(()));
        assert_eq!(counters.hit(1, caller(1), TWO_PER_MINUTE, start + Duration::from_secs(20)), Err(41));
        assert_eq!(counters.hit(1, caller(1), TWO_PER_MINUTE, start + Duration::from_secs(60)), Ok(()));
    }

    #[test]
    fn each_caller_and_each_route_has_its_own_count() {
        let counters = RateLimitCounters::new();
        let now = Instant::now();
        let one_per_minute = RateLimit { limit: 1, window_sec: 60 };
        assert_eq!(counters.hit(1, caller(1), one_per_minute, now), Ok(()));
        assert_eq!(counters.hit(1, caller(2), one_per_minute, now), Ok(()));
        assert_eq!(counters.hit(2, caller(1), one_per_minute, now), Ok(()));
        assert!(counters.hit(1, caller(1), one_per_minute, now).is_err());
    }

    #[test]
    fn ended_windows_are_removed() {
        let counters = RateLimitCounters::new();
        let start = Instant::now();
        counters.hit(1, caller(1), TWO_PER_MINUTE, start).unwrap();
        counters.hit(1, caller(2), TWO_PER_MINUTE, start + Duration::from_secs(30)).unwrap();
        counters.cleanup(start + Duration::from_secs(70));
        assert_eq!(counters.0.lock().unwrap().len(), 1);
    }

    #[test]
    fn every_key_of_an_entry_must_be_written() {
        assert!(serde_json::from_str::<Entry>(r#"{"id": 1, "is_active": true, "rate_limit": null}"#).is_ok());
        assert!(serde_json::from_str::<Entry>(r#"{"id": 1, "is_active": true}"#).unwrap_err().to_string().contains("missing field `rate_limit`"));
        assert!(serde_json::from_str::<Entry>(r#"{"id": 1, "is_active": true, "rate_limit": null, "cache": null}"#).unwrap_err().to_string().contains("unknown field `cache`"));
        assert!(serde_json::from_str::<Entry>(r#"{"id": 1, "is_active": true, "rate_limit": {"limit": 5}}"#).unwrap_err().to_string().contains("missing field `window_sec`"));
    }
}
