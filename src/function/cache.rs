// In-memory answer cache for routes whose `api.json` entry has `cache`; the middleware stores and serves, routes don't know.
// Expiry by TTL only; over the size limit, least recently used go first.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::http::HeaderValue;

use crate::constant::CACHE_ITEM_BYTES;

// Stored once: gzip if compressible JSON (compressed once), else as made. Non-gzip callers get it decompressed (rare), so one copy in memory.
#[derive(Clone)]
pub struct Stored {
    pub content_type: Option<HeaderValue>,
    body: Bytes,
    is_gzip: bool,
}

impl Stored {
    pub fn gzip(&self) -> Option<Bytes> {
        self.is_gzip.then(|| self.body.clone())
    }

    pub fn plain(&self) -> std::io::Result<Bytes> {
        if !self.is_gzip {
            return Ok(self.body.clone());
        }
        let mut plain = Vec::new();
        std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(&self.body[..]), &mut plain)?;
        Ok(Bytes::from(plain))
    }
}

struct Item {
    answer: Stored,
    expires: Instant,
    // last use, a position in `order`
    used: u64,
}

#[derive(Default)]
struct Inner {
    items: HashMap<String, Item>,
    // keys by last use, oldest first
    order: BTreeMap<u64, String>,
    bytes: usize,
    clock: u64,
}

impl Inner {
    fn remove(&mut self, key: &str) {
        if let Some(item) = self.items.remove(key) {
            self.order.remove(&item.used);
            self.bytes -= size(key, &item.answer);
        }
    }
}

// its one body, key, and a little overhead
fn size(key: &str, answer: &Stored) -> usize {
    answer.body.len() + key.len() + CACHE_ITEM_BYTES
}

// one request's turn to build an answer (`Store::making`)
pub struct Making<'a> {
    store: &'a Store,
    key: String,
    _turn: tokio::sync::OwnedMutexGuard<()>,
}

impl Drop for Making<'_> {
    fn drop(&mut self) {
        // waiters keep their turn; later requests find the answer cached
        self.store.making.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&self.key);
    }
}

pub struct Store {
    inner: Mutex<Inner>,
    // answers being built, each with its turn lock
    making: Mutex<HashMap<String, std::sync::Arc<tokio::sync::Mutex<()>>>>,
    bytes_max: usize,
    answer_bytes_max: usize,
}

impl Store {
    pub fn new(bytes_max: usize, answer_bytes_max: usize) -> Store {
        Store { inner: Mutex::new(Inner::default()), making: Mutex::default(), bytes_max, answer_bytes_max }
    }

    // One request builds a key at a time, so waiters find it cached. Released on drop, whatever happened.
    pub async fn making(&self, key: &str) -> Making<'_> {
        let turn = self.making.lock().unwrap_or_else(std::sync::PoisonError::into_inner).entry(key.to_string()).or_default().clone();
        Making { store: self, key: key.to_string(), _turn: turn.lock_owned().await }
    }

    // only while unexpired
    pub fn get(&self, key: &str, now: Instant) -> Option<Stored> {
        let mut inner = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if inner.items.get(key).is_some_and(|item| item.expires <= now) {
            inner.remove(key);
        }
        inner.clock += 1;
        let clock = inner.clock;
        let item = inner.items.get_mut(key)?;
        let (before, found) = (std::mem::replace(&mut item.used, clock), item.answer.clone());
        inner.order.remove(&before);
        inner.order.insert(clock, key.to_string());
        Some(found)
    }

    // `answer_bytes_max` limits the pre-gzip body, so caching doesn't depend on compressibility; larger: returned plain, not cached, still answered.
    pub fn put(&self, key: String, content_type: Option<HeaderValue>, body: Bytes, is_json: bool, ttl_sec: u64, now: Instant) -> Stored {
        if body.len() > self.answer_bytes_max {
            return Stored { content_type, body, is_gzip: false };
        }
        let answer = match is_json.then(|| crate::router::response::compressed(&body)).flatten() {
            Some(gzip) => Stored { content_type, body: gzip, is_gzip: true },
            None => Stored { content_type, body, is_gzip: false },
        };
        let kept = answer.clone();
        let mut inner = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        inner.remove(&key);
        inner.clock += 1;
        let clock = inner.clock;
        inner.bytes += size(&key, &answer);
        inner.order.insert(clock, key.clone());
        inner.items.insert(key, Item { answer, expires: now + Duration::from_secs(ttl_sec), used: clock });
        while inner.bytes > self.bytes_max {
            let Some(oldest) = inner.order.values().next().cloned() else { break };
            inner.remove(&oldest);
        }
        kept
    }

    // Drops expired answers first (unrequested ones don't linger). Returns (count, bytes).
    pub fn held(&self) -> (usize, usize) {
        let inner = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        (inner.items.len(), inner.bytes)
    }

    pub fn cleanup(&self, now: Instant) {
        let mut inner = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let ended: Vec<String> = inner.items.iter().filter(|(_, item)| item.expires <= now).map(|(key, _)| key.clone()).collect();
        for key in ended {
            inner.remove(&key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(store: &Store, key: &str, now: Instant) -> Option<String> {
        store.get(key, now).map(|answer| String::from_utf8_lossy(&answer.plain().unwrap()).to_string())
    }

    fn put(store: &Store, key: &str, body: &'static [u8], ttl_sec: u64, now: Instant) -> Stored {
        store.put(key.to_string(), None, Bytes::from_static(body), false, ttl_sec, now)
    }

    fn plain(body: &'static [u8]) -> Stored {
        Stored { content_type: None, body: Bytes::from_static(body), is_gzip: false }
    }

    #[test]
    fn an_answer_is_kept_until_its_time_ends() {
        let (store, start) = (Store::new(10_000, 1_000), Instant::now());
        put(&store, "a", b"one", 60, start);
        assert_eq!(body(&store, "a", start + Duration::from_secs(59)), Some("one".to_string()));
        assert_eq!(body(&store, "a", start + Duration::from_secs(60)), None);
        assert_eq!(body(&store, "other", start), None);
        // re-put under same key replaces
        put(&store, "a", b"two", 60, start);
        put(&store, "a", b"three", 60, start);
        assert_eq!(body(&store, "a", start), Some("three".to_string()));
        assert_eq!(store.held().1, size("a", &plain(b"three")));
    }

    // Compressible JSON kept once as gzip: gzip callers get it as is, others decompressed; only gzip counts toward the limit.
    #[test]
    fn a_json_answer_is_kept_once_as_gzip() {
        let (store, start) = (Store::new(CACHE_TEST_BYTES_MAX, CACHE_TEST_BYTES_MAX), Instant::now());
        let json = Bytes::from(serde_json::to_vec(&serde_json::json!({"status": 1, "message": {"rows": (1..=20).map(|id| serde_json::json!({"id": id, "title": format!("row {id}"), "created_at": "2026-12-06T10:00:00Z", "is_done": false})).collect::<Vec<_>>()}})).unwrap());
        let content_type = Some(HeaderValue::from_static("application/json"));
        let made = store.put("a".to_string(), content_type.clone(), json.clone(), true, 60, start);
        let kept = store.get("a", start).unwrap();
        let gzip = kept.gzip().expect("kept as gzip");
        let mut read = Vec::new();
        std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(&gzip[..]), &mut read).unwrap();
        assert!(read == json && kept.plain().unwrap() == json && made.gzip() == Some(gzip.clone()) && kept.content_type == content_type);
        assert_eq!(store.held().1, gzip.len() + "a".len() + CACHE_ITEM_BYTES);
        assert!(gzip.len() < json.len());
        // not JSON or too small: kept as made
        store.put("b".to_string(), None, json.clone(), false, 60, start);
        store.put("c".to_string(), content_type, Bytes::from_static(b"{}"), true, 60, start);
        assert!(store.get("b", start).unwrap().gzip().is_none() && store.get("c", start).unwrap().plain().unwrap() == Bytes::from_static(b"{}"));
        // per-answer limit is on size as made: over it, returned plain, not cached
        let small = Store::new(CACHE_TEST_BYTES_MAX, json.len() - 1);
        let handed = small.put("a".to_string(), None, json.clone(), true, 60, start);
        assert!(handed.gzip().is_none() && handed.plain().unwrap() == json && small.get("a", start).is_none());
    }

    const CACHE_TEST_BYTES_MAX: usize = 100_000;

    #[test]
    fn past_the_limit_the_answers_used_longest_ago_go_first() {
        let one = size("a", &plain(b"xxxx"));
        let (store, start) = (Store::new(one * 2, 4), Instant::now());
        for key in ["a", "b"] {
            put(&store, key, b"xxxx", 60, start);
        }
        // `a` used, so `b` is LRU when a third comes
        assert!(body(&store, "a", start).is_some());
        put(&store, "c", b"xxxx", 60, start);
        assert_eq!((body(&store, "a", start).is_some(), body(&store, "b", start).is_some(), body(&store, "c", start).is_some()), (true, false, true));
        // over per-answer size: not cached
        put(&store, "d", b"xxxxx", 60, start);
        assert_eq!(body(&store, "d", start), None);
    }

    #[test]
    fn ended_answers_are_dropped() {
        let (store, start) = (Store::new(10_000, 1_000), Instant::now());
        put(&store, "short", b"x", 1, start);
        put(&store, "long", b"x", 100, start);
        store.cleanup(start + Duration::from_secs(5));
        let inner = store.inner.lock().unwrap();
        assert!(inner.items.len() == 1 && inner.items.contains_key("long") && inner.order.len() == 1 && inner.bytes == size("long", &plain(b"x")));
    }
}
