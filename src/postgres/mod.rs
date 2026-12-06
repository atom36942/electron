// The one Postgres database: its connection pool, and the check that it answers.

pub mod migrate;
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
use tokio_postgres::{Error, Row, Socket, Statement};
use tokio_postgres_rustls::MakeRustlsConnect;

use crate::constant::{POSTGRES_SHARED_READ_KNOWN_MAX, POSTGRES_SHARED_READ_MICROS, POSTGRES_SHARED_READ_TIMES, POSTGRES_SHARED_DEPTH, POSTGRES_SHARED_KEYED_MAX, POSTGRES_SHARED_READ_MAX, POSTGRES_SHARED_SILENT_MICROS, POSTGRES_SHARED_WRITE_MAX, POSTGRES_SHARED_SILENT_TIMES, POSTGRES_KEEPALIVE_IDLE_SEC, POSTGRES_KEEPALIVE_INTERVAL_SEC, POSTGRES_KEEPALIVE_RETRIES, POSTGRES_POOL_WARM, POSTGRES_POOL_WARM_ALONE, POSTGRES_UNANSWERED_TIMEOUT_SEC, POSTGRES_CONNECT_TIMEOUT_SEC, POSTGRES_POOL_WAIT_TIMEOUT_SEC, POSTGRES_READ_ONLY_OPTION, POSTGRES_IDLE_TRANSACTION_TIMEOUT_SEC, POSTGRES_LOCK_TIMEOUT_SEC, POSTGRES_STATEMENT_KEPT_MAX, POSTGRES_STATEMENT_TIMEOUT_SEC};

// How a connection is encrypted. The URL decides whether it is: `sslmode=require` (it must be),
// `sslmode=disable` (never), or nothing written (when the server offers it). An encrypted
// connection always checks the server's certificate and name against the public authorities.
pub fn tls() -> Tls {
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .expect("the built-in TLS versions are valid")
        .with_root_certificates(roots)
        .with_no_client_auth();
    Tls(MakeRustlsConnect::new(config))
}

// The encryption of every connection, made per host before a connection asks for it, whatever
// its `sslmode`. A unix socket (`postgres://%2Ftmp/shop`) has no host name to check a certificate
// against, and Postgres offers no TLS there: it gets no connector, so its connection is never
// encrypted (rustls refuses an empty name, which stopped every socket connection).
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
            // reached only when the server offered TLS where no host is named: never over a socket
            Connector::Unnamed => Box::pin(std::future::ready(Err("no host name to check the server's certificate against: name the host, or write sslmode=disable".into()))),
        }
    }
}

// In read-only mode every connection is opened read-only, so Postgres itself refuses any write.
// `is_timed`: the server's own pool. Postgres stops what runs or waits too long on these
// connections, and writes every time in UTC, as `encode` does: an answer never depends on the
// database's time zone. (PgWeb, a person's tool, times its work itself.)
pub fn pool_create(postgres_url: &str, is_read_only: bool, size_max: usize, is_timed: bool) -> Result<Pool, String> {
    let mut config: tokio_postgres::Config = postgres_url.parse().map_err(|error| format!("not a valid Postgres URL: {error}"))?;
    if config.get_ssl_mode() == tokio_postgres::config::SslMode::Require && config.get_hosts().iter().any(|host| !matches!(host, tokio_postgres::config::Host::Tcp(_))) {
        return Err("a unix socket with sslmode=require, which Postgres never encrypts: write sslmode=disable, or leave it out".to_string());
    }
    config.connect_timeout(Duration::from_secs(POSTGRES_CONNECT_TIMEOUT_SEC));
    // a connection the network dropped is found and closed, not handed to request after request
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
        added.push("-c timezone=UTC".to_string());
        added.push(format!("-c statement_timeout={}", POSTGRES_STATEMENT_TIMEOUT_SEC * 1000));
        added.push(format!("-c lock_timeout={}", POSTGRES_LOCK_TIMEOUT_SEC * 1000));
        added.push(format!("-c idle_in_transaction_session_timeout={}", POSTGRES_IDLE_TRANSACTION_TIMEOUT_SEC * 1000));
    }
    if !added.is_empty() {
        let options = config.get_options().map(str::to_string).into_iter().chain(added).collect::<Vec<_>>().join(" ");
        config.options(&options);
    }
    let manager = Manager::from_config(config, tls(), ManagerConfig { recycling_method: RecyclingMethod::Fast });
    Pool::builder(manager)
        .max_size(size_max)
        // the connection used last is used next: the statements it keeps and what Postgres holds
        // for it stay warm, and at a low load the others rest instead of each taking a turn
        .queue_mode(deadpool_postgres::QueueMode::Lifo)
        .wait_timeout(Some(Duration::from_secs(POSTGRES_POOL_WAIT_TIMEOUT_SEC)))
        .create_timeout(Some(Duration::from_secs(POSTGRES_CONNECT_TIMEOUT_SEC)))
        .runtime(Runtime::Tokio1)
        .build()
        .map_err(|error| format!("postgres pool cannot be created: {error}"))
}

// Takes a connection and runs one query: true only when Postgres really answers.
pub async fn ping(pool: &Pool) -> Result<(), String> {
    let client = pool.get().await.map_err(|error| format!("postgres cannot be reached: {error}"))?;
    // sent as plain text: one trip, with nothing to prepare first
    client.simple_query("SELECT 1").await.map_err(|error| format!("postgres cannot be reached: {}", described(&error)))?;
    Ok(())
}

// Everything Postgres said of a refusal, for the server's output and a stopped start: its code,
// its words, and where it has them the detail, the hint, the rule, the table, the column and the
// place. (The error as text is only "db error".) An error that is not Postgres's own refusal (a
// connection lost) is said as it is.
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

// A statement is prepared once on each connection and kept there: Postgres reads and plans it
// once, and every later call only sends its values (a read answers about 40% more calls so).
// `types`: what each value is, said up front where Postgres should not work it out. What a caller
// sends shapes some statements (which columns, which filters), so a connection keeps
// POSTGRES_STATEMENT_KEPT_MAX at most: at that many all are let go, and the ones in use come back.
pub async fn kept(client: &Object, sql: &str, types: &[Type]) -> Result<Statement, Error> {
    if client.statement_cache.size() >= POSTGRES_STATEMENT_KEPT_MAX {
        client.statement_cache.clear();
    }
    client.prepare_typed_cached(sql, types).await
}

// The rows a statement answers, each value sent with its type. The one way a route asks Postgres
// for rows with a statement made from what the caller sent.
//
// A statement new to its connection is asked in the trip that prepares it: sent once to be kept
// and once to be answered, one behind the other, where preparing first and asking after would be
// two trips. Every connection meets every statement once, so with the database 50 ms away the
// calls after a start took 100 ms each until all had; now they take 50.
pub async fn rows(client: &Object, sql: &str, values: &[(&(dyn ToSql + Sync), Type)]) -> Result<Vec<Row>, Error> {
    let types: Vec<Type> = values.iter().map(|(_, kind)| kind.clone()).collect();
    let mut prepared = std::pin::pin!(kept(client, sql, &types));
    // one that is kept is there at once; one that is not has now been sent to be prepared
    match std::future::poll_fn(|context| Poll::Ready(prepared.as_mut().poll(context))).await {
        Poll::Ready(statement) => {
            let values: Vec<&(dyn ToSql + Sync)> = values.iter().map(|(value, _)| *value).collect();
            client.query(&statement?, &values).await
        }
        Poll::Pending => tokio::join!(prepared, client.query_typed(sql, values)).1,
    }
}

// Connections that many requests use at once. A statement that stands alone (a read, one write)
// needs no connection of its own: it is sent on one that others are using too, and Postgres
// answers each in turn (pipelining). So a request does not wait for a free connection, and a
// database far away is not asked one statement per connection per trip: a few connections carry
// what the whole pool carried, many times over (48 ms away, 200 callers: 400 requests a second
// became 3,400, each still one trip long).
//
// What needs a connection alone (a transaction, a copy, a read that may run long and be stopped)
// takes one from the pool as before (`Pool::get`); the shared ones are taken from that same pool,
// and kept.
//
// The price of sharing is that a statement waits for the ones sent before it on its connection.
// Three rules keep that small:
// - each request goes to the connection of its lane with the fewest statements in flight;
// - a statement only shares with its own kind (`Lane`): one found by its key, quick by its
//   making, never waits behind a read of a table, which a caller's filter can make slow;
// - a read of a table shares only once its statement has shown itself quick (`Shared::read`):
//   every statement is timed by its text, and one that is new, or takes much longer than a
//   statement found by its key does, has a connection of the pool to itself, as it always had.
//   So a statement earns its place among the others, and loses it when it turns slow;
// - a connection that has answered nothing for far longer than a statement usually takes is
//   passed over until it answers again, so a slow statement holds up only what was already
//   sent behind it.
pub struct Shared {
    pool: Pool,
    slots: Vec<Slot>,
    // how many statements may be in flight on a lane's connections together; the next wait their turn
    turns: [tokio::sync::Semaphore; 3],
    // where the last request began to look: the next begins one further, so requests that find
    // the connections equally busy do not all take the same one
    next: AtomicUsize,
    // how long a statement found by its key usually takes, in microseconds (each new one moves
    // it an eighth of the way): what a trip to this database costs, and little more
    usual: AtomicU64,
    // how long each read usually takes, by its text (hashed), in microseconds
    reads: std::sync::Mutex<std::collections::HashMap<u64, u64>>,
    started: std::time::Instant,
}

// A connection for one read: a shared one, or one of the pool's to itself. How long the read
// took is kept when it is given back.
pub struct Read<'a> {
    client: ReadClient<'a>,
    shared: &'a Shared,
    statement: u64,
    taken: u64,
}

enum ReadClient<'a> {
    Shared(Lent<'a>),
    Alone(Object),
}

impl std::ops::Deref for Read<'_> {
    type Target = Object;

    fn deref(&self) -> &Object {
        match &self.client {
            ReadClient::Shared(lent) => lent,
            ReadClient::Alone(client) => client,
        }
    }
}

impl Drop for Read<'_> {
    fn drop(&mut self) {
        let took = self.shared.now().saturating_sub(self.taken);
        let mut reads = self.shared.reads.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        // what a caller sends shapes the statements: past the limit all are forgotten, and learned again
        if reads.len() >= POSTGRES_SHARED_READ_KNOWN_MAX && !reads.contains_key(&self.statement) {
            reads.clear();
        }
        reads.entry(self.statement).and_modify(|usual| *usual = *usual - *usual / 4 + took / 4).or_insert(took);
    }
}

// What a statement is, for who it shares a connection with.
#[derive(Clone, Copy)]
pub enum Lane {
    // found by its key and only read (the user check, a login, a profile): quick by its making
    Keyed,
    // one row written, or a few by their keys: quick too, but each waits for its commit to reach
    // the disk, which a lookup sent behind it would wait for as well
    Write,
    // rows of a table as a caller asks for them: as slow as the filter and the order make it
    Read,
}

#[derive(Default)]
struct Slot {
    client: std::sync::RwLock<Option<Arc<Object>>>,
    flying: AtomicUsize,
    is_opening: AtomicBool,
    // when it last answered a statement, or was last taken while resting: microseconds since `started`
    answered: AtomicU64,
}

// One use of a shared connection: counted while held.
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
        let slots = (0..POSTGRES_SHARED_KEYED_MAX + POSTGRES_SHARED_WRITE_MAX + POSTGRES_SHARED_READ_MAX).map(|_| Slot::default()).collect();
        let turns = [POSTGRES_SHARED_KEYED_MAX, POSTGRES_SHARED_WRITE_MAX, POSTGRES_SHARED_READ_MAX].map(|connections| tokio::sync::Semaphore::new(connections * POSTGRES_SHARED_DEPTH));
        Arc::new(Shared { pool, slots, turns, next: AtomicUsize::new(0), usual: AtomicU64::new(0), reads: std::sync::Mutex::default(), started: std::time::Instant::now() })
    }

    fn now(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_micros()).unwrap_or(u64::MAX)
    }

    // The connection for a read of a table, by the statement's text: a shared one when the
    // statement has shown itself quick (no slower than POSTGRES_SHARED_READ_TIMES what one found
    // by its key takes, and POSTGRES_SHARED_READ_MICROS more), else one of the pool's to itself.
    pub async fn read(self: &Arc<Shared>, sql: &str) -> Result<Read<'_>, String> {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        sql.hash(&mut hasher);
        let statement = hasher.finish();
        let usual = self.reads.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(&statement).copied();
        let is_quick = usual.is_some_and(|usual| usual <= self.usual.load(Relaxed) * POSTGRES_SHARED_READ_TIMES + POSTGRES_SHARED_READ_MICROS);
        let client = if is_quick { ReadClient::Shared(self.get(Lane::Read).await?) } else { ReadClient::Alone(self.pool.get().await.map_err(|error| error.to_string())?) };
        Ok(Read { client, shared: self, statement, taken: self.now() })
    }

    // The open connection of the lane with the fewest statements in flight, among those that
    // are answering. While every one is in use and more may be opened, one more is, behind the
    // request: it does not wait for it.
    pub async fn get(self: &Arc<Shared>, lane: Lane) -> Result<Lent<'_>, String> {
        let (lane, slots) = match lane {
            Lane::Keyed => (0, 0..POSTGRES_SHARED_KEYED_MAX),
            Lane::Write => (1, POSTGRES_SHARED_KEYED_MAX..POSTGRES_SHARED_KEYED_MAX + POSTGRES_SHARED_WRITE_MAX),
            Lane::Read => (2, POSTGRES_SHARED_KEYED_MAX + POSTGRES_SHARED_WRITE_MAX..self.slots.len()),
        };
        let turn = tokio::time::timeout(Duration::from_secs(POSTGRES_POOL_WAIT_TIMEOUT_SEC), self.turns[lane].acquire()).await.map_err(|_| "every shared connection is full".to_string())?.map_err(|error| error.to_string())?;
        loop {
            let now = self.now();
            // silent for this long with statements in flight: held up by a slow one
            let silent = self.usual.load(Relaxed) * POSTGRES_SHARED_SILENT_TIMES + POSTGRES_SHARED_SILENT_MICROS;
            let (mut best, mut held_up, mut closed) = (None, None, None);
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
                    None if closed.is_none() => closed = Some(position),
                    None => {}
                }
            }
            // one more is opened behind the request while none rests
            if let (true, Some(position)) = (best.as_ref().is_none_or(|(_, flying, _)| *flying > 0), closed) {
                if (best.is_some() || held_up.is_some()) && self.slots[position].is_opening.compare_exchange(false, true, Acquire, Relaxed).is_ok() {
                    let shared = self.clone();
                    tokio::spawn(async move {
                        let _ = shared.open(position).await;
                        shared.slots[position].is_opening.store(false, Release);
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
                // none is open (the first request, or the database went away): this request opens one
                (None, Some(position)) => {
                    let slot = &self.slots[position];
                    if slot.is_opening.compare_exchange(false, true, Acquire, Relaxed).is_ok() {
                        let opened = self.open(position).await;
                        slot.is_opening.store(false, Release);
                        let client = opened?;
                        let now = self.now();
                        slot.answered.store(now, Relaxed);
                        slot.flying.fetch_add(1, Relaxed);
                        return Ok(Lent { client, shared: self, slot, taken: now, is_keyed: lane == 0, _turn: turn });
                    }
                    // another request is opening it
                    tokio::time::sleep(Duration::from_millis(2)).await;
                }
                (None, None) => return Err("no shared connection can be opened".to_string()),
            }
        }
    }

    // Opens POSTGRES_POOL_WARM of them before the first request, all at once, shared between the
    // lanes: opening one to a database far away takes a dozen trips, which the first callers
    // after a start would wait for. One that cannot be opened is only said: it is opened when it
    // is needed anyway, and the database has already answered (`ping`).
    pub async fn warm(&self) {
        // one for the writes, the rest halved between the lookups and the reads
        let keyed = (POSTGRES_POOL_WARM.saturating_sub(1) / 2).clamp(1, POSTGRES_SHARED_KEYED_MAX);
        let read = POSTGRES_POOL_WARM.saturating_sub(1 + keyed).clamp(1, POSTGRES_SHARED_READ_MAX);
        let reads = POSTGRES_SHARED_KEYED_MAX + POSTGRES_SHARED_WRITE_MAX;
        let positions = (0..keyed).chain(POSTGRES_SHARED_KEYED_MAX..=POSTGRES_SHARED_KEYED_MAX).chain(reads..reads + read);
        // the ones for what needs a connection alone are taken together with the shared ones, so each
        // is one more, and go back to the pool to rest
        let (opened, alone) = tokio::join!(futures_util::future::join_all(positions.map(|position| self.open(position))), futures_util::future::join_all((0..POSTGRES_POOL_WARM_ALONE).map(|_| self.pool.get())));
        drop(alone);
        let failed = opened.iter().filter(|connection| connection.is_err()).count();
        if failed > 0 {
            eprintln!("electron: postgres: {failed} of {} connections could not be opened ahead of the first request", opened.len());
        }
    }

    async fn open(&self, position: usize) -> Result<Arc<Object>, String> {
        let client = Arc::new(self.pool.get().await.map_err(|error| error.to_string())?);
        *self.slots[position].client.write().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(client.clone());
        Ok(client)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A server on a unix socket that only reads how a connection opens: the code of each first
    // message (SSLRequest is answered "no", as Postgres answers on a socket, and the next read).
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

    // A unix socket (`postgres://%2Ftmp/shop`) connects without TLS, with sslmode disable or
    // unset: the connection reaches the server's startup. Before, the TLS connector refused the
    // socket's empty host name first, and every socket URL stopped the start. `require` there
    // could never be met: it stops the pool being made, named.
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
