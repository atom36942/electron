// The rate limit kept in memory: calls per caller per route in a window (`rate_limit` of an entry without `"mode": "redis"`).

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::http::StatusCode;

use crate::constant::{RATE_LIMIT_COUNTERS_MAX, RATE_LIMIT_SHARD_COUNT};
use crate::router::response::Failure;
use super::RateLimit;

// Calls per caller per route in the current window, in memory; a window starts at the first call and lasts `window_sec`.
// In RATE_LIMIT_SHARD_COUNT parts by key, each with its own lock and RATE_LIMIT_COUNTERS_MAX / RATE_LIMIT_SHARD_COUNT callers at
// most: a part full of current windows (callers from many addresses) refuses a new caller with 503 until windows end, never grows.
pub struct RateLimitCounters([Mutex<HashMap<(i16, Counted), Window>>; RATE_LIMIT_SHARD_COUNT]);

// Token user (one count wherever they are), else the address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Counted {
    User(i64),
    Address(IpAddr),
}

struct Window {
    count: u32,
    end: Instant,
}

const RATE_LIMIT_SHARD_COUNTERS_MAX: usize = RATE_LIMIT_COUNTERS_MAX / RATE_LIMIT_SHARD_COUNT;

impl RateLimitCounters {
    pub fn new() -> RateLimitCounters {
        RateLimitCounters(std::array::from_fn(|_| Mutex::default()))
    }

    fn shard(&self, key: &(i16, Counted)) -> &Mutex<HashMap<(i16, Counted), Window>> {
        use std::hash::BuildHasher;
        let hashed = std::hash::BuildHasherDefault::<std::collections::hash_map::DefaultHasher>::default().hash_one(key);
        &self.0[usize::try_from(hashed % RATE_LIMIT_SHARD_COUNT as u64).unwrap_or_default()]
    }

    // Over the limit: Ok(Err(seconds until the window ends, `retry_after_sec`)); no room for a new caller: Err(503).
    pub(super) fn hit(&self, id: i16, caller: Counted, rate_limit: RateLimit, now: Instant) -> Result<Result<(), u64>, Failure> {
        let key = (id, caller);
        let mut windows = self.shard(&key).lock().expect("no code panics while holding this lock");
        if windows.len() >= RATE_LIMIT_SHARD_COUNTERS_MAX && !windows.contains_key(&key) {
            windows.retain(|_, window| window.end > now);
            if windows.len() >= RATE_LIMIT_SHARD_COUNTERS_MAX {
                return Err(Failure::new(StatusCode::SERVICE_UNAVAILABLE, format!("{RATE_LIMIT_COUNTERS_MAX} callers are counted, the most at once: try again shortly")));
            }
        }
        let window = windows.entry(key).or_insert(Window { count: 0, end: now });
        if now >= window.end {
            *window = Window { count: 0, end: now + Duration::from_secs(rate_limit.window_sec) };
        }
        if window.count >= rate_limit.limit {
            return Ok(Err(retry_after_sec(u64::try_from((window.end - now).as_millis()).unwrap_or(u64::MAX), rate_limit.window_sec)));
        }
        window.count += 1;
        Ok(Ok(()))
    }

    pub fn len(&self) -> usize {
        self.0.iter().map(|shard| shard.lock().expect("no code panics while holding this lock").len()).sum()
    }

    // one part at a time: requests on the others go on
    pub(super) fn cleanup(&self, now: Instant) {
        for shard in &self.0 {
            shard.lock().expect("no code panics while holding this lock").retain(|_, window| window.end > now);
        }
    }
}

// `Retry-After` from what is left of a window: whole seconds rounded up, 1 to the window (memory and Redis alike)
pub fn retry_after_sec(left_ms: u64, window_sec: u64) -> u64 {
    left_ms.div_ceil(MS_PER_SEC).clamp(1, window_sec.max(1))
}

const MS_PER_SEC: u64 = 1000;

#[cfg(test)]
mod tests {
    use super::*;

    const TWO_PER_MINUTE: RateLimit = RateLimit { limit: 2, window_sec: 60, mode: None };

    fn hit(counters: &RateLimitCounters, id: i16, caller: Counted, rate_limit: RateLimit, now: Instant) -> Result<(), u64> {
        counters.hit(id, caller, rate_limit, now).ok().expect("room for the caller")
    }

    // At most RATE_LIMIT_COUNTERS_MAX callers in memory (before: one per address for up to a month, unbounded): a full part
    // refuses a new caller (503) while every window there runs; one counted already goes on; ended windows make room.
    #[test]
    fn the_callers_counted_in_memory_are_capped() {
        let counters = RateLimitCounters::new();
        let now = Instant::now();
        let address = |number: u32| Counted::Address(IpAddr::from(std::net::Ipv4Addr::from(number)));
        let shard = |counted: Counted| std::ptr::from_ref(counters.shard(&(1, counted)));
        let full: Vec<Counted> = (0..).map(address).filter(|counted| shard(*counted) == shard(address(0))).take(RATE_LIMIT_SHARD_COUNTERS_MAX).collect();
        for counted in &full {
            assert_eq!(hit(&counters, 1, *counted, TWO_PER_MINUTE, now), Ok(()));
        }
        let new = (u32::MAX / 2..).map(address).find(|counted| shard(*counted) == shard(address(0))).unwrap();
        let Err(refused) = counters.hit(1, new, TWO_PER_MINUTE, now) else { panic!("a new caller past the cap is refused") };
        assert_eq!((refused.0, refused.1), (StatusCode::SERVICE_UNAVAILABLE, format!("{RATE_LIMIT_COUNTERS_MAX} callers are counted, the most at once: try again shortly")));
        assert_eq!(hit(&counters, 1, full[0], TWO_PER_MINUTE, now), Ok(()));
        assert_eq!(hit(&counters, 1, new, TWO_PER_MINUTE, now + Duration::from_secs(60)), Ok(()));
        assert_eq!(counters.len(), 1);
    }

    fn caller(last: u8) -> IpAddr {
        IpAddr::from([10, 0, 0, last])
    }

    #[test]
    fn calls_over_the_limit_are_refused_until_the_window_ends() {
        let counters = RateLimitCounters::new();
        let start = Instant::now();
        assert_eq!(hit(&counters, 1, Counted::Address(caller(1)), TWO_PER_MINUTE, start), Ok(()));
        assert_eq!(hit(&counters, 1, Counted::Address(caller(1)), TWO_PER_MINUTE, start + Duration::from_secs(10)), Ok(()));
        assert_eq!(hit(&counters, 1, Counted::Address(caller(1)), TWO_PER_MINUTE, start + Duration::from_secs(20)), Err(40));
        assert_eq!(hit(&counters, 1, Counted::Address(caller(1)), TWO_PER_MINUTE, start + Duration::from_millis(59_999)), Err(1));
        assert_eq!(hit(&counters, 1, Counted::Address(caller(1)), TWO_PER_MINUTE, start + Duration::from_secs(60)), Ok(()));
    }

    // rounded up, never 0, never past the window: the Redis count's time left too, which reads a whole window at its start
    #[test]
    fn retry_after_is_the_seconds_left_rounded_up() {
        for (left_ms, retry) in [(60_000, 60), (59_001, 60), (59_000, 59), (1, 1), (0, 1), (61_000, 60)] {
            assert_eq!(retry_after_sec(left_ms, 60), retry, "{left_ms}");
        }
    }

    #[test]
    fn each_caller_and_each_route_has_its_own_count() {
        let counters = RateLimitCounters::new();
        let now = Instant::now();
        let one_per_minute = RateLimit { limit: 1, window_sec: 60, mode: None };
        assert_eq!(hit(&counters, 1, Counted::Address(caller(1)), one_per_minute, now), Ok(()));
        assert_eq!(hit(&counters, 1, Counted::Address(caller(2)), one_per_minute, now), Ok(()));
        assert_eq!(hit(&counters, 2, Counted::Address(caller(1)), one_per_minute, now), Ok(()));
        assert!(hit(&counters, 1, Counted::Address(caller(1)), one_per_minute, now).is_err());
    }

    #[test]
    fn a_user_and_an_address_are_counted_apart() {
        let counters = RateLimitCounters::new();
        let now = Instant::now();
        let one_per_minute = RateLimit { limit: 1, window_sec: 60, mode: None };
        // two users on one address: separate counts, and the address its own
        assert_eq!(hit(&counters, 1, Counted::User(7), one_per_minute, now), Ok(()));
        assert_eq!(hit(&counters, 1, Counted::User(8), one_per_minute, now), Ok(()));
        assert_eq!(hit(&counters, 1, Counted::Address(caller(1)), one_per_minute, now), Ok(()));
        assert!(hit(&counters, 1, Counted::User(7), one_per_minute, now).is_err());
    }

    #[test]
    fn ended_windows_are_removed() {
        let counters = RateLimitCounters::new();
        let start = Instant::now();
        hit(&counters, 1, Counted::Address(caller(1)), TWO_PER_MINUTE, start).unwrap();
        hit(&counters, 1, Counted::Address(caller(2)), TWO_PER_MINUTE, start + Duration::from_secs(30)).unwrap();
        counters.cleanup(start + Duration::from_secs(70));
        assert_eq!(counters.len(), 1);
    }
}
