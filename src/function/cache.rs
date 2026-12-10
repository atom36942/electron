// Answer cache for routes whose `api.json` entry has `cache`; the middleware stores and serves, routes don't know.
// In memory (`Store`): expiry by TTL; over the size limit, least recently used go first; in shards by key, each with its own
// lock, so callers of different answers never wait on one another. In Redis (`"mode": "redis"`, `redis.rs`): the same `Stored`,
// as `bytes` writes it, ended by Redis at its TTL. Kept compressed once; a gzip caller gets the kept bytes as they are.

use std::collections::{BTreeMap, HashMap};
use std::hash::BuildHasher;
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

// As kept, `None` when over `answer_bytes_max` (not kept; answered as made). `answer_bytes_max` limits the pre-gzip body,
// so caching doesn't depend on compressibility.
pub fn kept(content_type: Option<HeaderValue>, body: Bytes, is_json: bool, answer_bytes_max: usize) -> Option<Stored> {
    if body.len() > answer_bytes_max {
        return None;
    }
    Some(match is_json.then(|| crate::router::response::compressed(&body)).flatten() {
        Some(gzip) => Stored { content_type, body: gzip, is_gzip: true },
        None => Stored { content_type, body, is_gzip: false },
    })
}

// One answer's key: route, user (0: shared) and path with query; in memory as is, in Redis after its prefix. The route and user
// are digits and the path starts with `/`, so no two keys meet.
pub fn key(id: i16, user_id: Option<i64>, path_and_query: &str) -> String {
    format!("{id}:{}:{path_and_query}", user_id.unwrap_or(0))
}

// In Redis: one byte (1 gzip, 0 plain), the content type and a line end (a header value holds none), the body.
const GZIP_MARK: u8 = 1;
const PLAIN_MARK: u8 = 0;
const TYPE_END: u8 = b'\n';

impl Stored {
    pub fn bytes(&self) -> Vec<u8> {
        let content_type = self.content_type.as_ref().map_or(&[][..], HeaderValue::as_bytes);
        let mut bytes = Vec::with_capacity(self.body.len() + content_type.len() + 2);
        bytes.push(if self.is_gzip { GZIP_MARK } else { PLAIN_MARK });
        bytes.extend_from_slice(content_type);
        bytes.push(TYPE_END);
        bytes.extend_from_slice(&self.body);
        bytes
    }

    // `None`: not as `bytes` writes it. The body is a view of `bytes`, not a copy
    pub fn from_bytes(bytes: Bytes) -> Option<Stored> {
        let (&mark, rest) = bytes.split_first()?;
        let end = rest.iter().position(|byte| *byte == TYPE_END)?;
        let content_type = match &rest[..end] {
            [] => None,
            written => Some(HeaderValue::from_bytes(written).ok()?),
        };
        let is_gzip = match mark {
            GZIP_MARK => true,
            PLAIN_MARK => false,
            _ => return None,
        };
        Some(Stored { content_type, body: bytes.slice(end + 2..), is_gzip })
    }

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

// its one body, its key twice (the map's and `order`'s), and a little overhead
fn size(key: &str, answer: &Stored) -> usize {
    answer.body.len() + 2 * key.len() + CACHE_ITEM_BYTES
}

// the first request's turn to build an answer (`Store::making`)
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
    // by key (`shard`); each keeps `bytes_max` of its own
    shard: Vec<Mutex<Inner>>,
    // answers being built, each with its turn lock: touched on a miss only
    making: Mutex<HashMap<String, std::sync::Arc<tokio::sync::Mutex<()>>>>,
    hasher: std::collections::hash_map::RandomState,
    bytes_max: usize,
    answer_bytes_max: usize,
}

impl Store {
    // `bytes_max` for all, split evenly over `shards`
    pub fn new(bytes_max: usize, answer_bytes_max: usize, shards: usize) -> Store {
        let shards = shards.max(1);
        Store { shard: (0..shards).map(|_| Mutex::new(Inner::default())).collect(), making: Mutex::default(), hasher: std::collections::hash_map::RandomState::new(), bytes_max: bytes_max / shards, answer_bytes_max }
    }

    fn shard(&self, key: &str) -> std::sync::MutexGuard<'_, Inner> {
        let at = usize::try_from(self.hasher.hash_one(key) % self.shard.len() as u64).unwrap_or(0);
        self.shard[at].lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    // The first request of a key builds it (Some: its turn, released on drop whatever happened); a concurrent one waits until
    // that ends (None) and then finds the answer cached, or runs its own without any turn.
    pub async fn making(&self, key: &str) -> Option<Making<'_>> {
        let (turn, first) = {
            let mut making = self.making.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            match making.get(key) {
                Some(turn) => (turn.clone(), None),
                None => {
                    let turn = std::sync::Arc::new(tokio::sync::Mutex::new(()));
                    // taken before the map is let go, so no waiter takes it first
                    let first = turn.clone().try_lock_owned().ok();
                    making.insert(key.to_string(), turn.clone());
                    (turn, first)
                }
            }
        };
        match first {
            Some(held) => Some(Making { store: self, key: key.to_string(), _turn: held }),
            None => {
                drop(turn.lock_owned().await);
                None
            }
        }
    }

    // only while unexpired
    pub fn get(&self, key: &str, now: Instant) -> Option<Stored> {
        let mut inner = self.shard(key);
        if inner.items.get(key).is_some_and(|item| item.expires <= now) {
            inner.remove(key);
        }
        if !inner.items.contains_key(key) {
            return None;
        }
        inner.clock += 1;
        let clock = inner.clock;
        let item = inner.items.get_mut(key)?;
        let (before, found) = (std::mem::replace(&mut item.used, clock), item.answer.clone());
        inner.order.remove(&before);
        inner.order.insert(clock, key.to_string());
        Some(found)
    }

    // over `answer_bytes_max` (`kept`): returned plain, not cached, still answered
    pub fn put(&self, key: String, content_type: Option<HeaderValue>, body: Bytes, is_json: bool, ttl_sec: u64, now: Instant) -> Stored {
        let Some(answer) = kept(content_type.clone(), body.clone(), is_json, self.answer_bytes_max) else {
            return Stored { content_type, body, is_gzip: false };
        };
        let kept = answer.clone();
        let mut inner = self.shard(&key);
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

    // (count, bytes), every shard
    pub fn held(&self) -> (usize, usize) {
        self.shard.iter().map(|shard| {
            let inner = shard.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            (inner.items.len(), inner.bytes)
        }).fold((0, 0), |(count, bytes), (more, more_bytes)| (count + more, bytes + more_bytes))
    }

    // one shard at a time: never every lock at once
    pub fn cleanup(&self, now: Instant) {
        for shard in &self.shard {
            let mut inner = shard.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let ended: Vec<String> = inner.items.iter().filter(|(_, item)| item.expires <= now).map(|(key, _)| key.clone()).collect();
            for key in ended {
                inner.remove(&key);
            }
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
        let (store, start) = (Store::new(10_000, 1_000, 1), Instant::now());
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
        let (store, start) = (Store::new(CACHE_TEST_BYTES_MAX, CACHE_TEST_BYTES_MAX, 1), Instant::now());
        let json = Bytes::from(serde_json::to_vec(&serde_json::json!({"status": 1, "message": {"rows": (1..=20).map(|id| serde_json::json!({"id": id, "title": format!("row {id}"), "created_at": "2026-12-06T10:00:00Z", "is_done": false})).collect::<Vec<_>>()}})).unwrap());
        let content_type = Some(HeaderValue::from_static("application/json"));
        let made = store.put("a".to_string(), content_type.clone(), json.clone(), true, 60, start);
        let kept = store.get("a", start).unwrap();
        let gzip = kept.gzip().expect("kept as gzip");
        let mut read = Vec::new();
        std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(&gzip[..]), &mut read).unwrap();
        assert!(read == json && kept.plain().unwrap() == json && made.gzip() == Some(gzip.clone()) && kept.content_type == content_type);
        assert_eq!(store.held().1, gzip.len() + 2 * "a".len() + CACHE_ITEM_BYTES);
        assert!(gzip.len() < json.len());
        // not JSON or too small: kept as made
        store.put("b".to_string(), None, json.clone(), false, 60, start);
        store.put("c".to_string(), content_type, Bytes::from_static(b"{}"), true, 60, start);
        assert!(store.get("b", start).unwrap().gzip().is_none() && store.get("c", start).unwrap().plain().unwrap() == Bytes::from_static(b"{}"));
        // per-answer limit is on size as made: over it, returned plain, not cached
        let small = Store::new(CACHE_TEST_BYTES_MAX, json.len() - 1, 1);
        let handed = small.put("a".to_string(), None, json.clone(), true, 60, start);
        assert!(handed.gzip().is_none() && handed.plain().unwrap() == json && small.get("a", start).is_none());
    }

    const CACHE_TEST_BYTES_MAX: usize = 100_000;

    #[test]
    fn past_the_limit_the_answers_used_longest_ago_go_first() {
        let one = size("a", &plain(b"xxxx"));
        let (store, start) = (Store::new(one * 2, 4, 1), Instant::now());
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

    // Redis keeps an answer as `bytes`: read back the same, type and gzip mark too; anything else is no answer
    #[test]
    fn an_answer_is_read_back_from_its_bytes() {
        let json = Bytes::from(format!("{{\"rows\": [{}]}}", vec!["{\"id\": 1, \"title\": \"a row\"}"; 100].join(", ")));
        let made = kept(Some(HeaderValue::from_static("application/json")), json.clone(), true, CACHE_TEST_BYTES_MAX).unwrap();
        let read = Stored::from_bytes(Bytes::from(made.bytes())).unwrap();
        assert!(read.gzip().is_some() && read.plain().unwrap() == json && read.content_type == made.content_type);
        let plain = Stored::from_bytes(Bytes::from(plain(b"text").bytes())).unwrap();
        assert!(plain.gzip().is_none() && plain.plain().unwrap() == Bytes::from_static(b"text") && plain.content_type.is_none());
        assert!(Stored::from_bytes(Bytes::from_static(b"")).is_none() && Stored::from_bytes(Bytes::from_static(b"\x02a\nb")).is_none() && Stored::from_bytes(Bytes::from_static(b"\x00no end")).is_none());
        assert!(kept(None, json.clone(), true, json.len() - 1).is_none());
    }

    #[test]
    fn ended_answers_are_dropped() {
        let (store, start) = (Store::new(10_000, 1_000, 1), Instant::now());
        put(&store, "short", b"x", 1, start);
        put(&store, "long", b"x", 100, start);
        store.cleanup(start + Duration::from_secs(5));
        let inner = store.shard[0].lock().unwrap();
        assert!(inner.items.len() == 1 && inner.items.contains_key("long") && inner.order.len() == 1 && inner.bytes == size("long", &plain(b"x")));
    }

    // keys spread over the shards, each kept in its own; the limit split evenly
    #[test]
    fn answers_are_kept_in_shards_by_key() {
        let (store, start) = (Store::new(16_000, 1_000, 4), Instant::now());
        for number in 0..40 {
            put(&store, &format!("key {number}"), b"x", 60, start);
        }
        assert!(store.shard.iter().all(|shard| !shard.lock().unwrap().items.is_empty()) && store.bytes_max == 4_000);
        assert!((0..40).all(|number| body(&store, &format!("key {number}"), start).is_some()) && store.held().0 == 40);
    }

    // the first caller of a key builds it; one coming meanwhile waits for it to end, then holds no turn
    #[tokio::test]
    async fn the_first_caller_of_a_key_builds_it_and_the_others_wait_without_a_turn() {
        let store = std::sync::Arc::new(Store::new(10_000, 1_000, 1));
        let first = store.making("a").await;
        assert!(first.is_some());
        let waiting = tokio::spawn({
            let store = store.clone();
            async move { store.making("a").await.is_none() }
        });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!waiting.is_finished());
        drop(first);
        assert!(waiting.await.unwrap());
        // ended: the next one builds again
        assert!(store.making("a").await.is_some());
        assert!(store.making.lock().unwrap().is_empty());
    }
}
