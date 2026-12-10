// Redis, for a route whose `cache` or `rate_limit` says `"mode": "redis"`: shared by every server on `config_redis_url`.
// Connected at the start only when a route uses it. Keys start with a short hash of the Postgres server and database
// (`prefix`), so apps and environments sharing one Redis never meet: `<prefix>:cache:<cache::key>`, `<prefix>:rate:<route id>:<user id or address>`.
// One round trip per call on one multiplexed connection (concurrent calls are pipelined on it; `TCP_NODELAY`, so a call
// written while another waits is sent at once, not after the other's acknowledgement); every key has a time to live, set in the
// same command. A call that finds the connection dropped is sent once more on the new one (the first call after a drop would
// fail otherwise). Any error or a call past `REDIS_COMMAND_TIMEOUT_SEC` (both tries): the route answers 503, never served from
// memory, never let through.

use std::time::Duration;

use axum::body::Bytes;
use axum::http::StatusCode;
use redis::aio::{ConnectionManager, ConnectionManagerConfig};
use redis::IntoConnectionInfo;
use sha2::Digest;

use crate::constant::{REDIS_COMMAND_TIMEOUT_SEC, REDIS_CONNECT_TIMEOUT_SEC, REDIS_HEALTH_TTL_SEC, REDIS_KEY_PREFIX_BYTES, REDIS_RECONNECT_TRY_MAX};
use crate::function::cache::Stored;
use crate::router::middleware::{Counted, RateLimit};
use crate::router::response::Failure;

// The fixed window in one atomic step: count the call; a key without a time to live (just made, or left so by anything) gets the
// window's. Answers the count and the milliseconds left.
const RATE_SCRIPT: &str = "local count = redis.call('INCR', KEYS[1]) local left = redis.call('PTTL', KEYS[1]) if left < 0 then redis.call('PEXPIRE', KEYS[1], ARGV[1]) left = tonumber(ARGV[1]) end return {count, left}";

pub struct Redis {
    // one multiplexed connection, made again when lost; a clone per command
    connection: ConnectionManager,
    prefix: String,
    // `RATE_SCRIPT` as Redis keeps it (SCRIPT LOAD at connect): a call sends its hash, not its text
    rate_script: String,
}

// The keys' first part: the Postgres server (hosts, ports) and database, hashed short. Two apps on one database share keys, as
// they share the data.
pub fn prefix(postgres_url: &str, database: &str) -> String {
    let config: Option<tokio_postgres::Config> = postgres_url.parse().ok();
    let hosts = config.as_ref().map(|config| config.get_hosts().iter().map(|host| format!("{host:?}")).collect::<Vec<_>>().join(",")).unwrap_or_default();
    let ports = config.as_ref().map(|config| config.get_ports().iter().map(u16::to_string).collect::<Vec<_>>().join(",")).unwrap_or_default();
    let hashed = sha2::Sha256::digest(format!("{hosts}|{ports}|{database}").as_bytes());
    hashed[..REDIS_KEY_PREFIX_BYTES].iter().map(|byte| format!("{byte:02x}")).collect()
}

pub async fn connect(url: &str, prefix: String) -> Result<Redis, String> {
    let unreachable = |error: redis::RedisError| format!("redis cannot be reached at '{}': {error}", crate::load::KEY_REDIS_URL);
    let info = url.into_connection_info().map_err(unreachable)?;
    let tcp = info.tcp_settings().clone().set_nodelay(true);
    let client = redis::Client::open(info.set_tcp_settings(tcp)).map_err(unreachable)?;
    let config = ConnectionManagerConfig::new()
        .set_connection_timeout(Some(Duration::from_secs(REDIS_CONNECT_TIMEOUT_SEC)))
        .set_response_timeout(Some(Duration::from_secs(REDIS_COMMAND_TIMEOUT_SEC)))
        .set_number_of_retries(REDIS_RECONNECT_TRY_MAX);
    let connect = ConnectionManager::new_with_config(client, config);
    let connection = tokio::time::timeout(Duration::from_secs(REDIS_CONNECT_TIMEOUT_SEC), connect).await.map_err(|_| format!("redis cannot be reached at '{}': no answer within {REDIS_CONNECT_TIMEOUT_SEC} seconds", crate::load::KEY_REDIS_URL))?.map_err(unreachable)?;
    let mut redis = Redis { connection, prefix, rate_script: String::new() };
    let mut load = redis::cmd("SCRIPT");
    load.arg("LOAD").arg(RATE_SCRIPT);
    redis.rate_script = redis.answer(&load).await.map_err(unreachable)?;
    Ok(redis)
}

// what a caller is told: a full Redis (`maxmemory` reached, no eviction) refuses every write while it answers reads
fn refusal(error: &redis::RedisError) -> &'static str {
    if error.code() == Some("OOM") { "redis is full" } else { "redis cannot be reached" }
}

// printed with what asked; the caller gets only 503
fn failed(context: &str, error: &redis::RedisError) -> Failure {
    eprintln!("electron: redis: {context}: {error}");
    Failure::new(StatusCode::SERVICE_UNAVAILABLE, refusal(error))
}

impl Redis {
    // Bounded: a lost connection being made again, and the second try, count against the same time. Sent twice only after a
    // dropped connection, and each call is safe so: a read, a write of a whole value with its time to live, and the rate count,
    // which may then count one call twice (refusing early, never letting more through)
    async fn answer<T: redis::FromRedisValue>(&self, command: &redis::Cmd) -> redis::RedisResult<T> {
        let mut connection = self.connection.clone();
        let tries = async {
            match command.query_async::<T>(&mut connection).await {
                Err(error) if error.is_connection_dropped() => command.query_async::<T>(&mut connection).await,
                answered => answered,
            }
        };
        match tokio::time::timeout(Duration::from_secs(REDIS_COMMAND_TIMEOUT_SEC), tries).await {
            Ok(answered) => answered,
            Err(_) => Err(redis::RedisError::from(std::io::Error::new(std::io::ErrorKind::TimedOut, format!("no answer within {REDIS_COMMAND_TIMEOUT_SEC} seconds")))),
        }
    }

    async fn run<T: redis::FromRedisValue>(&self, context: &str, command: &redis::Cmd) -> Result<T, Failure> {
        self.answer(command).await.map_err(|error| failed(context, &error))
    }

    // `GET /health`'s check (`function/health.rs`): a write with its time to live, so a Redis that refuses writes (full) shows
    // as one that cannot be reached does; one trip, as a PING. Every server of the app writes the same key
    pub async fn check(&self) -> Result<(), (&'static str, String)> {
        let mut set = redis::cmd("SET");
        set.arg(format!("{}:health", self.prefix)).arg(1).arg("EX").arg(REDIS_HEALTH_TTL_SEC);
        self.answer::<()>(&set).await.map_err(|error| (refusal(&error), format!("redis: {error}")))
    }

    // As memory's fixed window (`RATE_SCRIPT`). Over the limit: Err(seconds until the window ends), as memory rounds them.
    pub async fn hit(&self, id: i16, caller: Counted, rate_limit: RateLimit) -> Result<Result<(), u64>, Failure> {
        let key = format!("{}:rate:{id}:{}", self.prefix, counted(caller));
        let window_ms = rate_limit.window_sec.saturating_mul(1000);
        let mut by_hash = redis::cmd("EVALSHA");
        by_hash.arg(&self.rate_script).arg(1).arg(&key).arg(window_ms);
        let answered = match self.answer::<(u64, i64)>(&by_hash).await {
            // Redis lost its scripts (a restart, SCRIPT FLUSH): sent whole once, which keeps it again
            Err(error) if error.kind() == redis::ErrorKind::Server(redis::ServerErrorKind::NoScript) => {
                let mut whole = redis::cmd("EVAL");
                whole.arg(RATE_SCRIPT).arg(1).arg(&key).arg(window_ms);
                self.answer(&whole).await
            }
            answered => answered,
        };
        let (count, left_ms) = answered.map_err(|error| failed("rate limit", &error))?;
        if count <= u64::from(rate_limit.limit) {
            return Ok(Ok(()));
        }
        Ok(Err(crate::router::middleware::retry_after_sec(u64::try_from(left_ms).unwrap_or(window_ms), rate_limit.window_sec)))
    }

    fn cache_key(&self, key: &str) -> String {
        format!("{}:cache:{key}", self.prefix)
    }

    // `key`: `cache::key`
    pub async fn get(&self, key: &str) -> Result<Option<Stored>, Failure> {
        let mut get = redis::cmd("GET");
        get.arg(self.cache_key(key));
        let found: Option<Vec<u8>> = self.run("cache read", &get).await?;
        // a value not as `Stored::bytes` writes it is no answer: made again
        Ok(found.and_then(|bytes| Stored::from_bytes(Bytes::from(bytes))))
    }

    pub async fn put(&self, key: &str, answer: &Stored, ttl_sec: u64) -> Result<(), Failure> {
        let mut set = redis::cmd("SET");
        set.arg(self.cache_key(key)).arg(answer.bytes()).arg("EX").arg(ttl_sec);
        self.run::<()>("cache write", &set).await
    }
}

// as the memory counts: the token user's id, else the address (IPv6 by its network)
fn counted(caller: Counted) -> String {
    match caller {
        Counted::User(id) => id.to_string(),
        Counted::Address(address) => address.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // a user's id and an address never meet: an address holds `.` or `:`
    #[test]
    fn a_caller_is_keyed_by_user_or_address() {
        assert_eq!(counted(Counted::User(7)), "7");
        assert_eq!(counted(Counted::Address(std::net::IpAddr::from([10, 0, 0, 1]))), "10.0.0.1");
        assert_eq!(counted(Counted::Address("2001:db8:1:2::".parse().unwrap())), "2001:db8:1:2::");
    }

    // a full Redis is told apart from one out of reach
    #[test]
    fn a_full_redis_says_so() {
        let refused = |reply: &[u8]| refusal(&redis::parse_redis_value(reply).unwrap().extract_error().unwrap_err());
        assert_eq!(refused(b"-OOM command not allowed when used memory > 'maxmemory'.\r\n"), "redis is full");
        assert_eq!(refused(b"-NOPERM this user has no permissions to run the 'set' command\r\n"), "redis cannot be reached");
        assert_eq!(refusal(&redis::RedisError::from(std::io::Error::from(std::io::ErrorKind::ConnectionReset))), "redis cannot be reached");
    }

    // one database's keys apart from another's of the same name on another server, port or socket; the same wherever written
    #[test]
    fn keys_are_prefixed_by_server_and_database() {
        let of = |url: &str, database: &str| prefix(url, database);
        let production = of("postgres://u:secret@db.example.com:5432/shop?sslmode=require", "shop");
        assert_eq!(production.len(), REDIS_KEY_PREFIX_BYTES * 2);
        assert!(production.chars().all(|letter| letter.is_ascii_hexdigit()));
        assert_eq!(production, of("postgresql://other:password@db.example.com:5432/shop", "shop"));
        for other in [of("postgres://u@staging.example.com:5432/shop", "shop"), of("postgres://u@db.example.com:5433/shop", "shop"), of("postgres://u@db.example.com:5432/postgres", "postgres"), of("postgres://%2Ftmp/shop", "shop")] {
            assert_ne!(production, other);
        }
    }
}
