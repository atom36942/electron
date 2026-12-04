mod access;
mod cache;
mod config;
mod export;
mod constant;
mod input;
mod load;
mod log;
mod message;
mod middleware;
mod monitor;
mod migrate;
mod object;
mod openapi;
mod pgweb;
mod postgres;
mod query;
mod read;
mod response;
mod router;
mod schema;
mod token;
mod users;

use std::net::SocketAddr;
use std::sync::Arc;

use deadpool_postgres::Pool;

// What every request shares.
pub struct AppState {
    pub config: config::Config,
    pub pool: Pool,
    pub pgweb: pgweb::Pgweb,
    pub api: middleware::Api,
    pub signup_role: Vec<i16>,
    pub openapi: response::Kept,
    pub page: [(&'static str, response::Kept); 3],
    pub rate_limit_counters: middleware::RateLimitCounters,
    pub log: log::Buffer,
    // the tables each read route may reach, by the route's key
    pub read: std::collections::HashMap<&'static str, read::Tables>,
    pub users: access::Users,
    // the tables each object write route takes, by the route's key
    pub write: object::Writables,
    pub cache: cache::Store,
    pub cors: middleware::Cors,
    // when the server started, for the monitor
    pub started: std::time::Instant,
    // the memory held over time, where the system says it
    pub memory: monitor::MemoryHistory,
}

pub type App = Arc<AppState>;

#[tokio::main]
async fn main() {
    // `electron` serves; `electron schema-plan` shows what a start would change in the database and ends
    let is_schema_plan = match std::env::args().nth(1).as_deref() {
        None => false,
        Some(constant::COMMAND_SCHEMA_PLAN) => true,
        Some(other) => stop(&[format!("'{other}' is not a command: start with no word to serve, or with '{}' to see what a start would change in the database", constant::COMMAND_SCHEMA_PLAN)]),
    };
    // 1. the settings
    let load::Loaded { config, source, postgres_schema, api, access, signup_role } = match load::read(&router::keys()) {
        Ok(loaded) => loaded,
        Err(errors) => stop(&errors),
    };
    router::users_columns_set(&postgres_schema, &access);
    match source {
        load::Source::File => println!("electron: settings read from {}", constant::ENV_FILE),
        load::Source::Environment => println!("electron: settings read from the environment (no {} file)", constant::ENV_FILE),
    }
    println!("electron: config_is_read_only={}", config.config_is_read_only);
    println!("electron: {} read (tables: {})", constant::SCHEMA_FILE, postgres_schema.table.len());
    println!("electron: {} read (routes: {})", constant::API_FILE, api.len());
    println!("electron: {} read (routes: {})", constant::ACCESS_FILE, access.len());
    println!("electron: config_signup_role={}", config.config_signup_role);
    println!("electron: config_is_behind_proxy={}", config.config_is_behind_proxy);
    println!("electron: config_cors_origin={}", config.config_cors_origin);
    // checked when the settings were read
    let cors = middleware::Cors::read(&config.config_cors_origin).unwrap_or(middleware::Cors::None);

    // 2. postgres
    let pool = match postgres::pool_create(&config.config_postgres_url, config.config_is_read_only, constant::POSTGRES_POOL_SIZE_MAX, true) {
        Ok(pool) => pool,
        Err(error) => stop(&[format!("'config_postgres_url' is {error}")]),
    };
    if let Err(error) = postgres::ping(&pool).await {
        stop(&[error]);
    }
    println!("electron: postgres connected");
    if is_schema_plan {
        match migrate::preview(&pool, &postgres_schema).await {
            Ok((changed, _)) if changed.is_empty() => println!("electron: schema plan: nothing to change"),
            Ok((changed, statements)) => {
                println!("electron: schema plan: a start would change {} (nothing is applied now):", changed.len());
                changed.iter().for_each(|change| println!("  {change}"));
                println!("electron: schema plan: the SQL it would run:");
                statements.iter().for_each(|statement| println!("  {statement};"));
            }
            Err(errors) => stop(&errors),
        }
        return;
    }

    // 3. the schema: applied, or on a read replica only checked
    if config.config_is_read_only {
        if let Err(errors) = migrate::verify(&pool, &postgres_schema).await {
            stop(&errors);
        }
        println!("electron: postgres schema checked, nothing applied (config_is_read_only=true)");
    } else {
        match migrate::apply(&pool, &postgres_schema).await {
            Ok(changed) if changed.is_empty() => println!("electron: postgres schema applied, nothing to change"),
            Ok(changed) => println!("electron: postgres schema applied, changed: {}", changed.join(", ")),
            Err(errors) => stop(&errors),
        }
        // 4. the root user
        if postgres_schema.control.is_root_user_set {
            match users::root_set(&pool, &config.config_root_user_password, &middleware::permission_ids(&api)).await {
                Ok(done) => println!("electron: root user {done}"),
                Err(error) => stop(&[error]),
            }
        }
    }

    // 5. serve
    users::prepare();
    let port = port_read();
    const HTML: &str = "text/html; charset=utf-8";
    let read: std::collections::HashMap<&'static str, read::Tables> = access::READ_ROUTE.iter().map(|(route, users_only)| (*route, access::read_tables(&access, &postgres_schema, route, *users_only))).collect();
    let write = object::writables(&access, &postgres_schema, &access::WRITE_ROUTE);
    let openapi = response::Kept::new(openapi::document(&router::list(), &api, &openapi::tables(&read, &write)), "application/json");
    let page = [(pgweb::PAGE_NAME, response::Kept::new(pgweb::PAGE, HTML)), (openapi::PAGE_NAME, response::Kept::new(openapi::PAGE, HTML)), (monitor::PAGE_NAME, response::Kept::new(monitor::PAGE, HTML))];
    let app: App = Arc::new(AppState { config, pool, pgweb: pgweb::Pgweb::new(), api, signup_role, openapi, page, rate_limit_counters: middleware::RateLimitCounters::new(), log: log::Buffer::new(), read, users: access::Users::new(&access, &postgres_schema), write, cache: cache::Store::new(constant::CACHE_BYTES_MAX, constant::CACHE_ANSWER_BYTES_MAX), cors, started: std::time::Instant::now(), memory: monitor::MemoryHistory::default() });
    monitor::memory_sample_start(app.clone());
    middleware::rate_limit_cleanup_start(app.clone());
    // the log is written and cleaned only where the database can be written
    if !app.config.config_is_read_only && app.api.values().any(|entry| entry.is_log) {
        log::flush_start(app.clone());
        log::retention_start(app.clone());
    }
    let router = router::create(app.clone());
    let listener = match tokio::net::TcpListener::bind((constant::BIND_ADDRESS, port)).await {
        Ok(listener) => listener,
        Err(error) => stop(&[format!("port {port} cannot be opened: {error}")]),
    };
    println!("electron: listening on port {port}");
    // asked to stop (Ctrl+C, or the host's signal): requests in progress finish, then the waiting log lines are written
    if let Err(error) = axum::serve(listener, router.into_make_service_with_connect_info::<SocketAddr>()).with_graceful_shutdown(stop_asked()).await {
        stop(&[format!("server stopped: {error}")]);
    }
    if !app.config.config_is_read_only {
        log::flush(&app.pool, &app.log).await;
    }
    println!("electron: stopped");
}

async fn stop_asked() {
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("the terminate signal can be listened for");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = terminate.recv() => {}
    }
}

// The host sets PORT (Azure and others do); without it the built-in port is used.
fn port_read() -> u16 {
    match std::env::var(constant::PORT_ENV) {
        Err(_) => constant::PORT,
        Ok(value) => match value.parse() {
            Ok(port) => port,
            Err(_) => stop(&[format!("{} must be a number from 1 to 65535, got '{value}'", constant::PORT_ENV)]),
        },
    }
}

// Prints every problem, one per line, and ends the process.
fn stop(messages: &[String]) -> ! {
    for message in messages {
        eprintln!("electron: {message}");
    }
    std::process::exit(1)
}
