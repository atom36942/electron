mod config;
mod constant;
mod load;
mod postgres;

use axum::{extract::State, http::StatusCode, routing::get, Json, Router};
use deadpool_postgres::Pool;
use serde_json::{json, Value};

#[tokio::main]
async fn main() {
    // 1. the settings
    let load::Loaded { config, source, postgres_schema } = match load::read() {
        Ok(loaded) => loaded,
        Err(errors) => stop(&errors),
    };
    match source {
        load::Source::File => println!("electron: settings read from {}", constant::ENV_FILE),
        load::Source::Environment => println!("electron: settings read from the environment (no {} file)", constant::ENV_FILE),
    }
    println!("electron: config_is_read_only={}", config.config_is_read_only);
    println!("electron: config_postgres_schema_path={} (tables: {})", config.config_postgres_schema_path, postgres_schema.len());

    // 2. postgres
    let pool = match postgres::pool_create(&config.config_postgres_url, config.config_is_read_only) {
        Ok(pool) => pool,
        Err(error) => stop(&[error]),
    };
    if let Err(error) = postgres::ping(&pool).await {
        stop(&[error]);
    }
    println!("electron: postgres connected");

    // 3. the schema
    if config.config_is_read_only {
        println!("electron: postgres schema skipped (config_is_read_only=true)");
    } else {
        match postgres::schema_apply(&pool, &postgres_schema).await {
            Ok(added) if added.is_empty() => println!("electron: postgres schema applied, nothing to add"),
            Ok(added) => println!("electron: postgres schema applied, added: {}", added.join(", ")),
            Err(errors) => stop(&errors),
        }
    }

    // 4. serve
    let port = port_read();
    let app = Router::new().route("/", get(index)).route("/health", get(health)).with_state(pool);
    let listener = match tokio::net::TcpListener::bind(("0.0.0.0", port)).await {
        Ok(listener) => listener,
        Err(error) => stop(&[format!("port {port} cannot be opened: {error}")]),
    };
    println!("electron: listening on port {port}");
    if let Err(error) = axum::serve(listener, app).await {
        stop(&[format!("server stopped: {error}")]);
    }
}

// The host sets PORT (Azure and others do); without it the built-in port is used.
fn port_read() -> u16 {
    match std::env::var("PORT") {
        Err(_) => constant::PORT,
        Ok(value) => match value.parse() {
            Ok(port) => port,
            Err(_) => stop(&[format!("PORT must be a number from 1 to 65535, got '{value}'")]),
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

// The server is running. Touches nothing else.
async fn index() -> Json<Value> {
    Json(json!({"status": 1, "message": "ok"}))
}

// The server can do its work: Postgres answers.
async fn health(State(pool): State<Pool>) -> (StatusCode, Json<Value>) {
    match postgres::ping(&pool).await {
        Ok(()) => (StatusCode::OK, Json(json!({"status": 1, "message": "ok"}))),
        Err(error) => {
            eprintln!("electron: {error}");
            (StatusCode::SERVICE_UNAVAILABLE, Json(json!({"status": 0, "message": "postgres cannot be reached"})))
        }
    }
}
