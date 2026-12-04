// Answers kept in memory for a while, so a route that is read often does not ask the database
// each time. A route is cached when its `api.json` entry says so (`cache`); the middleware keeps
// and serves the answers, and no route knows. An answer ends only by its time; when the answers
// together pass the limit, the ones used longest ago go first.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::http::HeaderValue;

struct Item {
    content_type: Option<HeaderValue>,
    body: Bytes,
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
            self.bytes -= size(key, &item.body);
        }
    }
}

// What an answer takes of the limit: its body, its key and a little for what holds them.
fn size(key: &str, body: &Bytes) -> usize {
    body.len() + key.len() + 128
}

pub struct Store {
    inner: Mutex<Inner>,
    bytes_max: usize,
    answer_bytes_max: usize,
}

impl Store {
    pub fn new(bytes_max: usize, answer_bytes_max: usize) -> Store {
        Store { inner: Mutex::new(Inner::default()), bytes_max, answer_bytes_max }
    }

    // The answer kept under the key, while its time has not ended.
    pub fn get(&self, key: &str, now: Instant) -> Option<(Option<HeaderValue>, Bytes)> {
        let mut inner = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if inner.items.get(key).is_some_and(|item| item.expires <= now) {
            inner.remove(key);
        }
        inner.clock += 1;
        let clock = inner.clock;
        let item = inner.items.get_mut(key)?;
        let (before, found) = (std::mem::replace(&mut item.used, clock), (item.content_type.clone(), item.body.clone()));
        inner.order.remove(&before);
        inner.order.insert(clock, key.to_string());
        Some(found)
    }

    // An answer too large to keep is not kept; the call is answered all the same.
    pub fn put(&self, key: String, content_type: Option<HeaderValue>, body: Bytes, ttl_sec: u64, now: Instant) {
        if body.len() > self.answer_bytes_max {
            return;
        }
        let mut inner = self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        inner.remove(&key);
        inner.clock += 1;
        let clock = inner.clock;
        inner.bytes += size(&key, &body);
        inner.order.insert(clock, key.clone());
        inner.items.insert(key, Item { content_type, body, expires: now + Duration::from_secs(ttl_sec), used: clock });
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
        store.get(key, now).map(|(_, body)| String::from_utf8_lossy(&body).to_string())
    }

    #[test]
    fn an_answer_is_kept_until_its_time_ends() {
        let (store, start) = (Store::new(10_000, 1_000), Instant::now());
        store.put("a".to_string(), Some(HeaderValue::from_static("application/json")), Bytes::from_static(b"one"), 60, start);
        assert_eq!(store.get("a", start + Duration::from_secs(59)).map(|(kind, body)| (kind.unwrap(), body)), Some((HeaderValue::from_static("application/json"), Bytes::from_static(b"one"))));
        assert_eq!(body(&store, "a", start + Duration::from_secs(60)), None);
        assert_eq!(body(&store, "other", start), None);
        // kept again under the same key, it is the new one
        store.put("a".to_string(), None, Bytes::from_static(b"two"), 60, start);
        store.put("a".to_string(), None, Bytes::from_static(b"three"), 60, start);
        assert_eq!(body(&store, "a", start), Some("three".to_string()));
        assert_eq!(store.inner.lock().unwrap().bytes, size("a", &Bytes::from_static(b"three")));
    }

    #[test]
    fn past_the_limit_the_answers_used_longest_ago_go_first() {
        let one = size("a", &Bytes::from_static(b"xxxx"));
        let (store, start) = (Store::new(one * 2, 4), Instant::now());
        for key in ["a", "b"] {
            store.put(key.to_string(), None, Bytes::from_static(b"xxxx"), 60, start);
        }
        // `a` is used, so `b` is the one used longest ago when a third comes
        assert!(body(&store, "a", start).is_some());
        store.put("c".to_string(), None, Bytes::from_static(b"xxxx"), 60, start);
        assert_eq!((body(&store, "a", start).is_some(), body(&store, "b", start).is_some(), body(&store, "c", start).is_some()), (true, false, true));
        // an answer larger than one may be is not kept
        store.put("d".to_string(), None, Bytes::from_static(b"xxxxx"), 60, start);
        assert_eq!(body(&store, "d", start), None);
    }

    #[test]
    fn ended_answers_are_dropped() {
        let (store, start) = (Store::new(10_000, 1_000), Instant::now());
        store.put("short".to_string(), None, Bytes::from_static(b"x"), 1, start);
        store.put("long".to_string(), None, Bytes::from_static(b"x"), 100, start);
        store.cleanup(start + Duration::from_secs(5));
        let inner = store.inner.lock().unwrap();
        assert!(inner.items.len() == 1 && inner.items.contains_key("long") && inner.order.len() == 1 && inner.bytes == size("long", &Bytes::from_static(b"x")));
    }
}
