// The one Postgres database: pool, shared connections, ping.

pub mod apply;
pub mod schema;

use std::sync::atomic::Ordering::{Acquire, Relaxed, Release};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize};
use std::future::Future;
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use deadpool_postgres::{Manager, ManagerConfig, Object, Pool, RecyclingMethod, Runtime};
use tokio_postgres::types::{ToSql, Type};
use tokio_postgres::tls::{MakeTlsConnect, TlsConnect};
use tokio_postgres::{Error, Row, RowStream, Socket, Statement};
use tokio_postgres_rustls::MakeRustlsConnect;

use crate::constant::{POSTGRES_TIMEZONE, POSTGRES_SHARED_READ_ALONE_MAX, POSTGRES_SHARED_READ_KNOWN_MAX, POSTGRES_SHARED_READ_MICROS, POSTGRES_SHARED_READ_TIMES, POSTGRES_SHARED_DEPTH, POSTGRES_SHARED_LANES, POSTGRES_POOL_ALONE, POSTGRES_SHARED_SILENT_MICROS, POSTGRES_SHARED_SILENT_TIMES, POSTGRES_KEEPALIVE_IDLE_SEC, POSTGRES_KEEPALIVE_INTERVAL_SEC, POSTGRES_KEEPALIVE_RETRIES, POSTGRES_POOL_WARM, POSTGRES_POOL_WARM_ALONE, POSTGRES_UNANSWERED_TIMEOUT_SEC, POSTGRES_CONNECT_TIMEOUT_SEC, POSTGRES_POOL_WAIT_TIMEOUT_SEC, POSTGRES_READ_ONLY_OPTION, POSTGRES_IDLE_TRANSACTION_TIMEOUT_SEC, POSTGRES_LOCK_TIMEOUT_SEC, POSTGRES_STATEMENT_KEPT_MAX, POSTGRES_STATEMENT_TIMEOUT_SEC};

// URL `sslmode`: require (must), disable (never), unset (if offered). Encrypted always verifies cert and name against public CAs.
pub fn tls() -> Tls {
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .expect("the built-in TLS versions are valid")
        .with_root_certificates(roots)
        .with_no_client_auth();
    Tls(MakeRustlsConnect::new(config))
}

// Per-host TLS, built before connecting. Unix socket (`postgres://%2Ftmp/shop`): no connector, never TLS
// (rustls refuses an empty name, which once broke every socket connection).
#[derive(Clone)]
pub struct Tls(MakeRustlsConnect);

pub enum Connector<C> {
    Named(C),
    Unnamed,
}

impl MakeTlsConnect<Socket> for Tls {
    type Stream = <MakeRustlsConnect as MakeTlsConnect<Socket>>::Stream;
    type TlsConnect = Connector<<MakeRustlsConnect as MakeTlsConnect<Socket>>::TlsConnect>;
    type Error = <MakeRustlsConnect as MakeTlsConnect<Socket>>::Error;

    fn make_tls_connect(&mut self, host: &str) -> Result<Self::TlsConnect, Self::Error> {
        if host.is_empty() {
            return Ok(Connector::Unnamed);
        }
        MakeTlsConnect::<Socket>::make_tls_connect(&mut self.0, host).map(Connector::Named)
    }
}

impl<C> TlsConnect<Socket> for Connector<C>
where
    C: TlsConnect<Socket>,
    C::Stream: Send + 'static,
    C::Future: Send + 'static,
{
    type Stream = C::Stream;
    type Error = Box<dyn std::error::Error + Send + Sync>;
    type Future = std::pin::Pin<Box<dyn Future<Output = Result<C::Stream, Self::Error>> + Send>>;

    fn connect(self, stream: Socket) -> Self::Future {
        match self {
            Connector::Named(connector) => {
                let connecting = connector.connect(stream);
                Box::pin(async move { connecting.await.map_err(Into::into) })
            }
            // only if server offers TLS with no host: never over a socket
            Connector::Unnamed => Box::pin(std::future::ready(Err("no host name to check the server's certificate against: name the host, or write sslmode=disable".into()))),
        }
    }
}

// Read-only mode: every connection read-only, so Postgres refuses writes.
// `is_timed` (server's own pool): Postgres timeouts on, time zone UTC like `encode`.
pub fn pool_create(postgres_url: &str, is_read_only: bool, size_max: usize, is_timed: bool) -> Result<Pool, String> {
    let manager = Manager::from_config(config(postgres_url, is_read_only, is_timed)?, tls(), ManagerConfig { recycling_method: RecyclingMethod::Fast });
    Pool::builder(manager)
        .max_size(size_max)
        // LIFO: last-used stays warm (kept statements, server cache); idle ones rest at low load
        .queue_mode(deadpool_postgres::QueueMode::Lifo)
        .wait_timeout(Some(Duration::from_secs(POSTGRES_POOL_WAIT_TIMEOUT_SEC)))
        .create_timeout(Some(Duration::from_secs(POSTGRES_CONNECT_TIMEOUT_SEC)))
        .runtime(Runtime::Tokio1)
        .build()
        .map_err(|error| format!("postgres pool cannot be created: {error}"))
}

// a pool's connections, or one of its own (`electron pgweb`'s console): `config(...)?.connect(tls())`
pub fn config(postgres_url: &str, is_read_only: bool, is_timed: bool) -> Result<tokio_postgres::Config, String> {
    let mut config: tokio_postgres::Config = postgres_url.parse().map_err(|error| format!("not a valid Postgres URL: {error}"))?;
    if config.get_ssl_mode() == tokio_postgres::config::SslMode::Require && config.get_hosts().iter().any(|host| !matches!(host, tokio_postgres::config::Host::Tcp(_))) {
        return Err("a unix socket with sslmode=require, which Postgres never encrypts: write sslmode=disable, or leave it out".to_string());
    }
    config.connect_timeout(Duration::from_secs(POSTGRES_CONNECT_TIMEOUT_SEC));
    // detect connections the network dropped
    config.keepalives(true);
    config.keepalives_idle(Duration::from_secs(POSTGRES_KEEPALIVE_IDLE_SEC));
    config.keepalives_interval(Duration::from_secs(POSTGRES_KEEPALIVE_INTERVAL_SEC));
    config.keepalives_retries(POSTGRES_KEEPALIVE_RETRIES);
    config.tcp_user_timeout(Duration::from_secs(POSTGRES_UNANSWERED_TIMEOUT_SEC));
    let mut added = Vec::new();
    if is_read_only {
        added.push(POSTGRES_READ_ONLY_OPTION.to_string());
    }
    if is_timed {
        added.push(format!("-c timezone={POSTGRES_TIMEZONE}"));
        added.push(format!("-c statement_timeout={POSTGRES_STATEMENT_TIMEOUT_SEC}s"));
        added.push(format!("-c lock_timeout={POSTGRES_LOCK_TIMEOUT_SEC}s"));
        added.push(format!("-c idle_in_transaction_session_timeout={POSTGRES_IDLE_TRANSACTION_TIMEOUT_SEC}s"));
    }
    if !added.is_empty() {
        let options = config.get_options().map(str::to_string).into_iter().chain(added).collect::<Vec<_>>().join(" ");
        config.options(&options);
    }
    Ok(config)
}

pub async fn ping(pool: &Pool) -> Result<(), String> {
    let client = pool.get().await.map_err(|error| format!("postgres cannot be reached: {error}"))?;
    // simple query: one trip, no prepare
    client.simple_query("SELECT 1").await.map_err(|error| format!("postgres cannot be reached: {}", described(&error)))?;
    Ok(())
}

// Full Postgres refusal (code, message, detail, hint, constraint, table, column, position) for output and stopped start;
// error text alone is only "db error". Non-Postgres errors (lost connection) as-is.
pub fn described(error: &Error) -> String {
    let Some(database) = error.as_db_error() else { return error.to_string() };
    let mut text = format!("{} {}: {}", database.severity(), database.code().code(), database.message());
    for (name, value) in [("detail", database.detail()), ("hint", database.hint()), ("constraint", database.constraint()), ("table", database.table()), ("column", database.column()), ("where", database.where_())] {
        if let Some(value) = value {
            text.push_str(&format!("; {name}: {value}"));
        }
    }
    text
}

// Prepared once per connection and kept (~40% more read throughput). `types`: given where Postgres shouldn't infer.
// Caller input shapes statements, so at POSTGRES_STATEMENT_KEPT_MAX all are dropped; ones in use return.
pub async fn kept(client: &Object, sql: &str, types: &[Type]) -> Result<Statement, Error> {
    if client.statement_cache.size() >= POSTGRES_STATEMENT_KEPT_MAX {
        client.statement_cache.clear();
    }
    client.prepare_typed_cached(sql, types).await
}

// Rows of a statement, values typed: the one way a route queries with caller-made SQL.
pub async fn rows(client: &Object, sql: &str, values: &[(&(dyn ToSql + Sync), Type)]) -> Result<Vec<Row>, Error> {
    use futures_util::TryStreamExt;
    stream(client, sql, values).await?.try_collect().await
}

// The same, rows taken one at a time: a reader that stops early (`read::rows` at its byte cap) never holds the rest.
// New statement: prepare and execute pipelined in one trip, not two (at 50 ms away, post-start calls went 100 ms -> 50).
// Everything is sent when first polled, before any await: `group` queues its ROLLBACK right behind it.
pub async fn stream(client: &Object, sql: &str, values: &[(&(dyn ToSql + Sync), Type)]) -> Result<RowStream, Error> {
    let types: Vec<Type> = values.iter().map(|(_, kind)| kind.clone()).collect();
    let mut prepared = std::pin::pin!(kept(client, sql, &types));
    // kept: ready now; else the prepare is already sent
    match std::future::poll_fn(|context| Poll::Ready(prepared.as_mut().poll(context))).await {
        Poll::Ready(statement) => client.query_raw(&statement?, values.iter().map(|(value, _)| *value)).await,
        Poll::Pending => tokio::join!(prepared, client.query_typed_raw(sql, values.iter().map(|(value, kind)| (*value, kind.clone())))).1,
    }
}

// Made before a transaction's BEGIN is sent, held across its work: dropped (work done, failed, or the request cancelled at
// any await), it queues ROLLBACK on the connection at once, ahead of every later statement there, so a connection never goes
// back to the pool inside a transaction. The ROLLBACK's answer is not awaited: no trip of its own.
// (tokio-postgres sends a statement when first polled, before awaiting its answer.)
pub struct RollbackOnDrop<'a>(pub &'a tokio_postgres::Client);

impl Drop for RollbackOnDrop<'_> {
    fn drop(&mut self) {
        use futures_util::FutureExt;
        let _ = self.0.batch_execute("ROLLBACK").now_or_never();
    }
}

// The row's content refused (22 a value, 23 a table rule, P0 a guard's RAISE, a trigger's `electron_refuse`): writing it again
// fails the same, so a row is dropped (`buffer.rs`, `log.rs`) or named (`object` imports, lists) only for these; every other error
// is the database's state (read-only, shut down, too many connections, timeout, lock, serialization) and the rows wait or are retried.
const CONTENT_REFUSAL_CLASS: [&str; 4] = ["22", "23", "P0", crate::router::response::REFUSE_CLASS];

pub fn is_content_refusal(error: &Error) -> bool {
    error.code().is_some_and(|code| CONTENT_REFUSAL_CLASS.iter().any(|class| code.code().starts_with(class)))
}

// Connections shared by many requests (pipelining): standalone statements (a read, one write) don't wait for a free connection;
// few connections carry the pool's load (48 ms away, 200 callers: 400 -> 3,400 req/s).
// Needs a connection alone (transaction, copy, cancellable long read): `Pool::get`. Shared ones come from that pool and are kept.
// Cost: a statement waits behind earlier ones on its connection. Kept small by:
// - pick the lane's connection with fewest in flight;
// - share only within a `Lane`: keyed lookups never wait behind caller-filtered table reads;
// - a table read shares only once timed quick by its text (`Shared::read`); new or slow ones run alone while one of
//   POSTGRES_SHARED_READ_ALONE_MAX turns is free, else share;
// - a connection silent far longer than usual is skipped until it answers, so a slow statement holds up only what's behind it.
pub struct Shared {
    pool: Pool,
    // connections per lane: lane n's slots are `n * lane..(n + 1) * lane`
    lane: usize,
    slots: Vec<Slot>,
    // in flight per lane; more wait
    turns: [tokio::sync::Semaphore; POSTGRES_SHARED_LANES],
    // round-robin start, so equally busy connections aren't all picked first
    next: AtomicUsize,
    // keyed statement usual time, µs (EMA 1/8): the trip cost
    usual: AtomicU64,
    // usual time per read, by hashed text, µs
    reads: std::sync::Mutex<std::collections::HashMap<u64, u64>>,
    // a connection's open ended: requests waiting for one look again
    opened: tokio::sync::Notify,
    // reads not timed quick that run alone now (`POSTGRES_SHARED_READ_ALONE_MAX`)
    alone: Arc<tokio::sync::Semaphore>,
    started: std::time::Instant,
}

// time taken is recorded on return
pub struct Read<'a> {
    client: ReadClient<'a>,
    shared: &'a Shared,
    statement: u64,
    taken: u64,
}

enum ReadClient<'a> {
    Shared(Lent<'a>),
    // with its turn (`Shared::alone`), given back on drop
    Alone { client: Object, _turn: tokio::sync::OwnedSemaphorePermit },
}

impl std::ops::Deref for Read<'_> {
    type Target = Object;

    fn deref(&self) -> &Object {
        match &self.client {
            ReadClient::Shared(lent) => lent,
            ReadClient::Alone { client, .. } => client,
        }
    }
}

impl Drop for Read<'_> {
    fn drop(&mut self) {
        self.shared.timed(self.statement, self.shared.now().saturating_sub(self.taken));
    }
}

#[derive(Clone, Copy)]
#[repr(usize)]
pub enum Lane {
    // read by key (user check, login, profile): quick by construction
    Keyed,
    // few rows by key: quick, but waits for commit flush, which a lookup behind it would wait for too
    Write,
    // caller-shaped table reads: as slow as filter/order make them
    Read,
}

#[derive(Default)]
struct Slot {
    client: std::sync::RwLock<Option<Arc<Object>>>,
    flying: AtomicUsize,
    is_opening: AtomicBool,
    // last answered, or last taken while resting: µs since `started`
    answered: AtomicU64,
}

// counted in flight while held
pub struct Lent<'a> {
    client: Arc<Object>,
    shared: &'a Shared,
    slot: &'a Slot,
    taken: u64,
    is_keyed: bool,
    _turn: tokio::sync::SemaphorePermit<'a>,
}

impl std::ops::Deref for Lent<'_> {
    type Target = Object;

    fn deref(&self) -> &Object {
        &self.client
    }
}

impl Drop for Lent<'_> {
    fn drop(&mut self) {
        let now = self.shared.now();
        self.slot.answered.store(now, Relaxed);
        self.slot.flying.fetch_sub(1, Relaxed);
        if self.is_keyed {
            let (took, usual) = (now.saturating_sub(self.taken), self.shared.usual.load(Relaxed));
            self.shared.usual.store(if usual == 0 { took } else { usual - usual / 8 + took / 8 }, Relaxed);
        }
    }
}

impl Shared {
    pub fn new(pool: Pool) -> Arc<Shared> {
        let lane = (pool.status().max_size.saturating_sub(POSTGRES_POOL_ALONE) / POSTGRES_SHARED_LANES).max(1);
        let slots = (0..lane * POSTGRES_SHARED_LANES).map(|_| Slot::default()).collect();
        let turns = std::array::from_fn(|_| tokio::sync::Semaphore::new(lane * POSTGRES_SHARED_DEPTH));
        Arc::new(Shared { pool, lane, slots, turns, next: AtomicUsize::new(0), usual: AtomicU64::new(0), reads: std::sync::Mutex::default(), opened: tokio::sync::Notify::new(), alone: Arc::new(tokio::sync::Semaphore::new(POSTGRES_SHARED_READ_ALONE_MAX)), started: std::time::Instant::now() })
    }

    fn now(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_micros()).unwrap_or(u64::MAX)
    }

    // caller input shapes statements: past the limit one (any) is forgotten, the rest kept
    fn timed(&self, statement: u64, took: u64) {
        let mut reads = self.reads.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if reads.len() >= POSTGRES_SHARED_READ_KNOWN_MAX && !reads.contains_key(&statement) {
            if let Some(forgotten) = reads.keys().next().copied() {
                reads.remove(&forgotten);
            }
        }
        reads.entry(statement).and_modify(|usual| *usual = *usual - *usual / 4 + took / 4).or_insert(took);
    }

    // Shared if quick: no slower than POSTGRES_SHARED_READ_TIMES x keyed time + POSTGRES_SHARED_READ_MICROS; else alone (a free turn) or shared.
    pub async fn read(self: &Arc<Shared>, sql: &str) -> Result<Read<'_>, String> {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        sql.hash(&mut hasher);
        let statement = hasher.finish();
        let usual = self.reads.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(&statement).copied();
        let is_quick = usual.is_some_and(|usual| usual <= self.usual.load(Relaxed) * POSTGRES_SHARED_READ_TIMES + POSTGRES_SHARED_READ_MICROS);
        // alone only while a turn is free: a burst of new or slow shapes (a deploy, caller-made filters, a load that slows every
        // read) shares the lane rather than queueing for the pool (503 at its wait limit)
        let alone = if is_quick { None } else { self.alone.clone().try_acquire_owned().ok() };
        let client = match alone {
            Some(turn) => ReadClient::Alone { client: self.pool.get().await.map_err(|error| error.to_string())?, _turn: turn },
            None => ReadClient::Shared(self.get(Lane::Read).await?),
        };
        Ok(Read { client, shared: self, statement, taken: self.now() })
    }

    // Fewest-in-flight answering connection of the lane. All busy and room left: open one more in background, don't wait for it.
    pub async fn get(self: &Arc<Shared>, lane: Lane) -> Result<Lent<'_>, String> {
        let lane = lane as usize;
        let slots = lane * self.lane..(lane + 1) * self.lane;
        // one limit for the whole wait: a turn, then a connection another request opens
        let until = tokio::time::Instant::now() + Duration::from_secs(POSTGRES_POOL_WAIT_TIMEOUT_SEC);
        let full = || "every shared connection is full".to_string();
        let turn = tokio::time::timeout_at(until, self.turns[lane].acquire()).await.map_err(|_| full())?.map_err(|error| error.to_string())?;
        loop {
            // armed before looking, so an open ending meanwhile still wakes this request
            let mut opened = std::pin::pin!(self.opened.notified());
            opened.as_mut().enable();
            let now = self.now();
            // silent this long with statements in flight: stuck behind a slow one
            let silent = self.usual.load(Relaxed) * POSTGRES_SHARED_SILENT_TIMES + POSTGRES_SHARED_SILENT_MICROS;
            // `closed`: one no one opens yet, so a burst opens several at once (a far database: ~0.5 s each)
            let (mut best, mut held_up, mut closed, mut is_opening) = (None, None, None, false);
            let first = self.next.fetch_add(1, Relaxed);
            for position in (0..slots.len()).map(|step| slots.start + (first + step) % slots.len()) {
                let slot = &self.slots[position];
                let held = slot.client.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
                match held.filter(|client| !client.is_closed()) {
                    Some(client) => {
                        let flying = slot.flying.load(Relaxed);
                        let place = if flying > 0 && now.saturating_sub(slot.answered.load(Relaxed)) > silent { &mut held_up } else { &mut best };
                        if place.as_ref().is_none_or(|(_, fewest, _)| flying < *fewest) {
                            *place = Some((slot, flying, client));
                        }
                    }
                    None if slot.is_opening.load(Relaxed) => is_opening = true,
                    None if closed.is_none() => closed = Some(position),
                    None => {}
                }
            }
            // open one more in background while none idles
            if let (true, Some(position)) = (best.as_ref().is_none_or(|(_, flying, _)| *flying > 0), closed) {
                if (best.is_some() || held_up.is_some()) && self.slots[position].is_opening.compare_exchange(false, true, Acquire, Relaxed).is_ok() {
                    let shared = self.clone();
                    tokio::spawn(async move {
                        let _ = shared.open(position).await;
                    });
                }
            }
            match (best.or(held_up), closed) {
                (Some((slot, flying, client)), _) => {
                    if flying == 0 {
                        slot.answered.store(now, Relaxed);
                    }
                    slot.flying.fetch_add(1, Relaxed);
                    return Ok(Lent { client, shared: self, slot, taken: now, is_keyed: lane == 0, _turn: turn });
                }
                // none open (first request, or database gone): this request opens one
                (None, Some(position)) => {
                    let slot = &self.slots[position];
                    if slot.is_opening.compare_exchange(false, true, Acquire, Relaxed).is_ok() {
                        let client = self.open(position).await?;
                        let now = self.now();
                        slot.answered.store(now, Relaxed);
                        slot.flying.fetch_add(1, Relaxed);
                        return Ok(Lent { client, shared: self, slot, taken: now, is_keyed: lane == 0, _turn: turn });
                    }
                    // another request is opening it
                    tokio::time::timeout_at(until, opened).await.map_err(|_| full())?;
                }
                (None, None) if is_opening => tokio::time::timeout_at(until, opened).await.map_err(|_| full())?,
                (None, None) => return Err("no shared connection can be opened".to_string()),
            }
        }
    }

    // Opens POSTGRES_POOL_WARM concurrently before first request (far DB: a dozen trips each). Failure only logged: opened on demand later; `ping` already passed.
    pub async fn warm(&self) {
        // one for writes, rest split between keyed and reads
        let keyed = (POSTGRES_POOL_WARM.saturating_sub(1) / 2).clamp(1, self.lane);
        let read = POSTGRES_POOL_WARM.saturating_sub(1 + keyed).clamp(1, self.lane);
        let (write, reads) = (Lane::Write as usize * self.lane, Lane::Read as usize * self.lane);
        let positions = (0..keyed).chain(write..=write).chain(reads..reads + read);
        // alone-connections taken along (each one more), then returned to rest in the pool
        let (opened, alone) = tokio::join!(futures_util::future::join_all(positions.map(|position| self.open(position))), futures_util::future::join_all((0..POSTGRES_POOL_WARM_ALONE).map(|_| self.pool.get())));
        drop(alone);
        let failed = opened.iter().filter(|connection| connection.is_err()).count();
        if failed > 0 {
            eprintln!("electron: postgres: {failed} of {} connections could not be opened ahead of the first request", opened.len());
        }
    }

    // opened or not, the slot is free to open again and requests waiting for it look again
    async fn open(&self, position: usize) -> Result<Arc<Object>, String> {
        let opened = self.pool.get().await.map_err(|error| error.to_string()).map(Arc::new);
        let slot = &self.slots[position];
        if let Ok(client) = &opened {
            *slot.client.write().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(client.clone());
        }
        slot.is_opening.store(false, Release);
        self.opened.notify_waiters();
        opened
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Fake socket server recording each first message code (SSLRequest answered "no" like Postgres on a socket).
    fn socket_server(path: &std::path::Path, connections: usize) -> std::thread::JoinHandle<Vec<u32>> {
        const SSL_REQUEST: u32 = 80_877_103;
        let listener = std::os::unix::net::UnixListener::bind(path).expect("the socket is made");
        std::thread::spawn(move || {
            let mut codes = Vec::new();
            for _ in 0..connections {
                let (mut stream, _) = listener.accept().expect("a connection");
                let read = |stream: &mut std::os::unix::net::UnixStream| {
                    let mut head = [0u8; 8];
                    std::io::Read::read_exact(stream, &mut head).expect("a first message");
                    u32::from_be_bytes([head[4], head[5], head[6], head[7]])
                };
                let mut code = read(&mut stream);
                if code == SSL_REQUEST {
                    std::io::Write::write_all(&mut stream, b"N").expect("the answer is sent");
                    code = read(&mut stream);
                }
                codes.push(code);
            }
            codes
        })
    }

    // At most POSTGRES_SHARED_READ_ALONE_MAX reads not timed quick run alone; the next shares (never waits for the pool).
    // Past POSTGRES_SHARED_READ_KNOWN_MAX shapes one is forgotten, not all (all forgotten sent every read alone again).
    #[test]
    fn reads_not_timed_quick_run_alone_only_while_a_turn_is_free() {
        let shared = Shared::new(pool_create("postgres://localhost/shop", false, 32, false).unwrap());
        let turns: Vec<_> = (0..POSTGRES_SHARED_READ_ALONE_MAX).map(|_| shared.alone.clone().try_acquire_owned().expect("a turn is free")).collect();
        assert!(shared.alone.clone().try_acquire_owned().is_err());
        drop(turns);
        for statement in 0..=u64::try_from(POSTGRES_SHARED_READ_KNOWN_MAX).unwrap() {
            shared.timed(statement, 1);
        }
        let reads = shared.reads.lock().unwrap();
        assert_eq!(reads.len(), POSTGRES_SHARED_READ_KNOWN_MAX);
        assert!(reads.contains_key(&u64::try_from(POSTGRES_SHARED_READ_KNOWN_MAX).unwrap()));
    }

    // Each lane takes a third of the pool less what works alone: 8 connections at the smallest pool, wider with a larger one
    #[test]
    fn the_lanes_widen_with_the_pool() {
        for (size, lane) in [(32, 8), (96, 29)] {
            let shared = Shared::new(pool_create("postgres://localhost/shop", false, size, false).unwrap());
            assert_eq!((shared.lane, shared.slots.len(), shared.turns[2].available_permits()), (lane, lane * POSTGRES_SHARED_LANES, lane * POSTGRES_SHARED_DEPTH));
        }
    }

    // Unix socket connects without TLS when sslmode disable/unset (reaches startup): an empty host name must not break a socket URL.
    // `require` can't be met there: pool creation fails, named.
    #[test]
    fn a_unix_socket_connects_unencrypted() {
        const STARTUP_PROTOCOL: u32 = 196_608;
        let folder = std::path::PathBuf::from(format!("/tmp/electron-socket-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let server = socket_server(&folder.join(".s.PGSQL.5432"), 2);
        let host = folder.to_str().unwrap().replace('/', "%2F");
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        for options in ["?sslmode=disable", ""] {
            let error = runtime.block_on(tokio_postgres::connect(&format!("postgres://{host}/shop{options}"), tls())).err().expect("the server closes after the startup");
            assert!(!error.to_string().contains("TLS"), "{options}: {error}");
        }
        assert_eq!(server.join().unwrap(), [STARTUP_PROTOCOL, STARTUP_PROTOCOL]);
        assert_eq!(pool_create(&format!("postgres://{host}/shop?sslmode=require"), false, 1, false).err().unwrap(), "a unix socket with sslmode=require, which Postgres never encrypts: write sslmode=disable, or leave it out");
        assert!(pool_create("postgres://localhost/shop?sslmode=require", false, 1, false).is_ok());
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
