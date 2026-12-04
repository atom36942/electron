// The one Postgres database: its connection pool, and the check that it answers.

use std::time::Duration;

use deadpool_postgres::{Manager, ManagerConfig, Object, Pool, RecyclingMethod, Runtime};
use tokio_postgres::types::{ToSql, Type};
use tokio_postgres::{Error, Row, Statement};
use tokio_postgres_rustls::MakeRustlsConnect;

use crate::constant::{POSTGRES_KEEPALIVE_IDLE_SEC, POSTGRES_KEEPALIVE_INTERVAL_SEC, POSTGRES_KEEPALIVE_RETRIES, POSTGRES_POOL_WARM, POSTGRES_UNANSWERED_TIMEOUT_SEC, POSTGRES_CONNECT_TIMEOUT_SEC, POSTGRES_POOL_WAIT_TIMEOUT_SEC, POSTGRES_READ_ONLY_OPTION, POSTGRES_IDLE_TRANSACTION_TIMEOUT_SEC, POSTGRES_LOCK_TIMEOUT_SEC, POSTGRES_STATEMENT_KEPT_MAX, POSTGRES_STATEMENT_TIMEOUT_SEC};

// How a connection is encrypted. The URL decides whether it is: `sslmode=require` (it must be),
// `sslmode=disable` (never), or nothing written (when the server offers it). An encrypted
// connection always checks the server's certificate and name against the public authorities.
pub fn tls() -> MakeRustlsConnect {
    let roots = rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = rustls::ClientConfig::builder_with_provider(std::sync::Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .expect("the built-in TLS versions are valid")
        .with_root_certificates(roots)
        .with_no_client_auth();
    MakeRustlsConnect::new(config)
}

// In read-only mode every connection is opened read-only, so Postgres itself refuses any write.
// `is_timed`: the server's own pool. Postgres stops what runs or waits too long on these
// connections, and writes every time in UTC, as `encode` does: an answer never depends on the
// database's time zone. (PgWeb, a person's tool, times its work itself.)
pub fn pool_create(postgres_url: &str, is_read_only: bool, size_max: usize, is_timed: bool) -> Result<Pool, String> {
    let mut config: tokio_postgres::Config = postgres_url.parse().map_err(|error| format!("not a valid Postgres URL: {error}"))?;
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

// Opens POSTGRES_POOL_WARM connections (fewer when the pool is smaller) before the first request,
// all at once. One that cannot be opened is only said: the pool opens connections as they are
// needed anyway, and the database has already answered (`ping`).
pub async fn warm(pool: &Pool) {
    let wanted = POSTGRES_POOL_WARM.min(pool.status().max_size);
    let opened = futures_util::future::join_all((0..wanted).map(|_| pool.get())).await;
    let failed = opened.iter().filter(|connection| connection.is_err()).count();
    if failed > 0 {
        eprintln!("electron: postgres: {failed} of {wanted} connections could not be opened ahead of the first request");
    }
}

// Takes a connection and runs one query: true only when Postgres really answers.
pub async fn ping(pool: &Pool) -> Result<(), String> {
    let client = pool.get().await.map_err(|error| format!("postgres cannot be reached: {error}"))?;
    // sent as plain text: one trip, with nothing to prepare first
    client.simple_query("SELECT 1").await.map_err(|error| format!("postgres cannot be reached: {error}"))?;
    Ok(())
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
pub async fn rows(client: &Object, sql: &str, values: &[(&(dyn ToSql + Sync), Type)]) -> Result<Vec<Row>, Error> {
    let types: Vec<Type> = values.iter().map(|(_, kind)| kind.clone()).collect();
    let statement = kept(client, sql, &types).await?;
    let values: Vec<&(dyn ToSql + Sync)> = values.iter().map(|(value, _)| *value).collect();
    client.query(&statement, &values).await
}
