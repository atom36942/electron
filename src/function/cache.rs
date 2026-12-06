// Answers kept in memory for a while, so a route that is read often does not ask the database
// each time. A route is cached when its `api.json` entry says so (`cache`); the middleware keeps
// and serves the answers, and no route knows. An answer ends only by its time; when the answers
// together pass the limit, the ones used longest ago go first.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::http::HeaderValue;

// An answer as it is kept: its body, and the same body compressed where the middleware made one,
// so an answer read many times is compressed once.
#[derive(Clone)]
pub struct Stored {
    pub content_type: Option<HeaderValue>,
    pub body: Bytes,
    pub compressed: Option<Bytes>,
}

struct Item {
    answer: Stored,
    expires: Instant,
    // when it was last used, as a place in the order below
    used: u64,
}

#[derive(Default)]
struct Inner {
    items: HashMap<String, Item>,
    // every key by when it was last used, the longest ago first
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

// What an answer takes of the limit: its body, plain and compressed, its key and a little for what holds them.
fn size(key: &str, answer: &Stored) -> usize {
    answer.body.len() + answer.compressed.as_ref().map_or(0, Bytes::len) + key.len() + 128
}

// One request's turn to make an answer (`Store::making`).
pub struct Making<'a> {
    store: &'a Store,
    key: String,
    _turn: tokio::sync::OwnedMutexGuard<()>,
}

impl Drop for Making<'_> {
    fn drop(&mut self) {
        // the requests already waiting keep the turn they hold; one that comes later finds the answer kept
        self.store.making.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&self.key);
    }
}

pub struct Store {
    inner: Mutex<Inner>,
    // the answers being made now, each with the turn the requests for it take
    making: Mutex<HashMap<String, std::sync::Arc<tokio::sync::Mutex<()>>>>,
    bytes_max: usize,
    answer_bytes_max: usize,
}

impl Store {
    pub fn new(bytes_max: usize, answer_bytes_max: usize) -> Store {
        Store { inner: Mutex::new(Inner::default()), making: Mutex::default(), bytes_max, answer_bytes_max }
    }

    // The turn to make the answer of a key: held by one request at a time, so the ones that wait
    // find the answer kept when their turn comes. Given back when dropped, whatever happened.
    pub async fn making(&self, key: &str) -> Making<'_> {
        let turn = self.making.lock().unwrap_or_else(std::sync::PoisonError::into_inner).entry(key.to_string()).or_default().clone();
        Making { store: self, key: key.to_string(), _turn: turn.lock_owned().await }
    }

    // The answer kept under the key, while its time has not ended.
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

    // An answer too large to keep is not kept; the call is answered all the same.
    pub fn put(&self, key: String, answer: Stored, ttl_sec: u64, now: Instant) {
        if answer.body.len() > self.answer_bytes_max {
            return;
        }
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
    }

    // The answers whose time has ended are dropped, so one never asked for again does not stay.
    // How many answers are kept, and what they take of the limit.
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
        store.get(key, now).map(|answer| String::from_utf8_lossy(&answer.body).to_string())
    }

    fn plain(body: &'static [u8]) -> Stored {
        Stored { content_type: None, body: Bytes::from_static(body), compressed: None }
    }

    #[test]
    fn an_answer_is_kept_until_its_time_ends() {
        let (store, start) = (Store::new(10_000, 1_000), Instant::now());
        store.put("a".to_string(), Stored { content_type: Some(HeaderValue::from_static("application/json")), body: Bytes::from_static(b"one"), compressed: Some(Bytes::from_static(b"1")) }, 60, start);
        assert_eq!(store.get("a", start + Duration::from_secs(59)).map(|answer| (answer.content_type.unwrap(), answer.body, answer.compressed)), Some((HeaderValue::from_static("application/json"), Bytes::from_static(b"one"), Some(Bytes::from_static(b"1")))));
        // the compressed body counts too
        assert_eq!(store.held().1, size("a", &plain(b"one")) + 1);
        assert_eq!(body(&store, "a", start + Duration::from_secs(60)), None);
        assert_eq!(body(&store, "other", start), None);
        // kept again under the same key, it is the new one
        store.put("a".to_string(), plain(b"two"), 60, start);
        store.put("a".to_string(), plain(b"three"), 60, start);
        assert_eq!(body(&store, "a", start), Some("three".to_string()));
        assert_eq!(store.inner.lock().unwrap().bytes, size("a", &plain(b"three")));
    }

    #[test]
    fn past_the_limit_the_answers_used_longest_ago_go_first() {
        let one = size("a", &plain(b"xxxx"));
        let (store, start) = (Store::new(one * 2, 4), Instant::now());
        for key in ["a", "b"] {
            store.put(key.to_string(), plain(b"xxxx"), 60, start);
        }
        // `a` is used, so `b` is the one used longest ago when a third comes
        assert!(body(&store, "a", start).is_some());
        store.put("c".to_string(), plain(b"xxxx"), 60, start);
        assert_eq!((body(&store, "a", start).is_some(), body(&store, "b", start).is_some(), body(&store, "c", start).is_some()), (true, false, true));
        // an answer larger than one may be is not kept
        store.put("d".to_string(), plain(b"xxxxx"), 60, start);
        assert_eq!(body(&store, "d", start), None);
    }

    #[test]
    fn ended_answers_are_dropped() {
        let (store, start) = (Store::new(10_000, 1_000), Instant::now());
        store.put("short".to_string(), plain(b"x"), 1, start);
        store.put("long".to_string(), plain(b"x"), 100, start);
        store.cleanup(start + Duration::from_secs(5));
        let inner = store.inner.lock().unwrap();
        assert!(inner.items.len() == 1 && inner.items.contains_key("long") && inner.order.len() == 1 && inner.bytes == size("long", &plain(b"x")));
    }
}
