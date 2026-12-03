// The one Postgres database: its connection pool, and the check that it answers.

use std::time::Duration;

use deadpool_postgres::{Manager, ManagerConfig, Pool, RecyclingMethod, Runtime};
use tokio_postgres_rustls::MakeRustlsConnect;

use crate::constant::{POSTGRES_CONNECT_TIMEOUT_SEC, POSTGRES_POOL_WAIT_TIMEOUT_SEC, POSTGRES_READ_ONLY_OPTION};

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
pub fn pool_create(postgres_url: &str, is_read_only: bool, size_max: usize) -> Result<Pool, String> {
    let mut config: tokio_postgres::Config = postgres_url.parse().map_err(|error| format!("not a valid Postgres URL: {error}"))?;
    config.connect_timeout(Duration::from_secs(POSTGRES_CONNECT_TIMEOUT_SEC));
    if is_read_only {
        let options = match config.get_options() {
            Some(options) => format!("{options} {POSTGRES_READ_ONLY_OPTION}"),
            None => POSTGRES_READ_ONLY_OPTION.to_string(),
        };
        config.options(&options);
    }
    let manager = Manager::from_config(config, tls(), ManagerConfig { recycling_method: RecyclingMethod::Fast });
    Pool::builder(manager)
        .max_size(size_max)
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
    client.simple_query("SELECT 1").await.map_err(|error| format!("postgres cannot be reached: {error}"))?;
    Ok(())
}
