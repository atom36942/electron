# code
A Rust program: Electron as a library at a version, the project's declarations, then the server.

| Can | What for |
|---|---|
| Own routes in Rust (`.route`) and in SQL (`sql/`) | Each with its `api.json` entry, checked like every route |
| Jobs (`.job`) | Work on a timer, outside requests |
| Own settings (`.setting`), secrets (`.secret`), job values | Values of its own, typed, checked at start; never printed |
| Any crate: clients of S3, Azure Blob, email, webhooks, any service | It is the project's own program (`## Clients` below) |
| Switch off or tune Electron's routes in `api.json` | Every key but the work |

| Cannot (by design) | Why |
|---|---|
| A route without an `api.json` entry | The entry is what the one check before every route reads: token, role, permission, rate limit, inputs |
| Change the work of Electron's routes (`sql`, `code`, `input`, `is_one_row`) | They stay Electron's, so a new version brings them whole; a route of its own does the other work |
| Own middleware around requests, a WebSocket, a streamed answer | One check for every route, the same for all; what a route needs more it checks in its own work |

| Path | Holds |
|---|---|
| `Cargo.toml` | The program; Electron at a version |
| `src/main.rs` | Declarations, then `start()` |
| `src/route/<subject>.rs` | Routes in code |
| `src/job/<name>.rs` | Jobs |
| The usual files | Read from the folder the program starts in |

```toml
# Cargo.toml
[package]
name = "myproject"
version = "0.1.0"
edition = "2021"

[dependencies]
electron = { git = "https://github.com/atom36942/electron", tag = "v1.0.0" }
serde = { version = "1", features = ["derive"] }

[profile.release]
lto = true
codegen-units = 1
strip = true
```

```rust
// src/main.rs
mod job;
mod route;

fn main() {
    electron::Project::new()
        .setting::<u32>("limit.upload_row_max")
        .setting::<job::partner_sync::Partner>("partner")
        .secret("partner_api_key")
        .route("report_import", route::report::import)
        .job("partner_sync", job::partner_sync::run)
        .job("cleanup", job::cleanup::run)
        .start()
}
```

- Run in the project's folder: `cargo run --release`; a command of `electron` is `cargo run --release -- <command>` (`format`, `test`, `schema-plan`, `core`, `guide`, `pgweb`).
- Use `electron::serde_json` and `electron::tokio_postgres`; add neither to `Cargo.toml`. `serde` (for a setting's or a job's own type) and other crates are the project's dependencies.
- `example/` in Electron's repo is a small complete project with code: a route in SQL (refusing in its own words), four in code (one with an open body, one posting to a webhook through a shared client with a secret of its own, `app_webhook_key` in its `.env`), a job in SQL and one in Rust, settings of its own.

## A route in code
An entry naming the function, and the function.

```json
{
  "POST /report/import": {"id": 1002, "role": [3], "rate_limit": {"limit": 10, "window_sec": 60}, "code": "report_import", "input": {"month": {"datatype": "date", "is_required": true, "in": "query"}, "file": {"datatype": "file", "is_required": true}}}
}
```

```rust
// src/route/report.rs
use electron::serde_json::json;
use electron::{Answer, Call, Failure, StatusCode};

pub async fn import(call: Call) -> Result<Answer, Failure> {
    let month = call.text("month").unwrap_or_default();
    let lines = std::str::from_utf8(call.file().unwrap_or_default()).map_err(|_| Failure::new(StatusCode::BAD_REQUEST, "the file must be text"))?;
    let mut postgres = call.postgres().await?;
    let transaction = postgres.transaction().await.map_err(Failure::postgres)?;
    for line in lines.lines() {
        transaction.execute("INSERT INTO report (month, line, created_by_id) VALUES ($1::text::date, $2, $3)", &[&month, &line, &call.user().map(|user| user.id)]).await.map_err(Failure::postgres)?;
    }
    transaction.commit().await.map_err(Failure::postgres)?;
    Ok(Answer::json(json!({"created": lines.lines().count()})))
}
```

- Runs only after the entry's checks and input checks; never checks token or role itself. No `access`: its statements are the rule, as a route in SQL's (`electron guide sql`).
- You decide: the caller's rows in each statement (`WHERE created_by_id = $1` with `call.user()`), named columns and a `LIMIT`; never print or answer a secret (`call.secret(...)`, a token, a password).
- `code` is the registered name (`.route("report_import", route::report::import)`). Every `code` must be registered and every registered function (unique name) named by exactly one entry, else the start stops. Under the program `electron` (no code) any `code` entry stops the start.
- A wrong kind is refused before the function runs (400 `'month' must be text`). Asking for a name not in `input`, or as another kind than its datatype, is a bug: 500, printed with file and line.
- Take `call.postgres()` only when needed and drop it before a slow outside call: the pool is shared. Statements stop after 30 seconds. Never `SET` outside a transaction.
- A request past 330 seconds, or whose caller leaves, is dropped where it waits: keep what belongs together in one transaction.
- Routes and jobs may read any file of the project: `std::fs::read("data/rates.csv")` at run time (from the start folder), or packed into the program with `include_bytes!`/`include_str!`. A route sends one with `Answer::file(bytes, content_type, Some(name))`, behind its entry's usual checks.

## Settings of its own
Three kinds, each declared once by the program and checked at start: missing, unknown or of the wrong type, the start stops, named by its path. The program `electron` declares none. `settings.json` holds them in its groups by feature (`electron guide settings`).

| Kind | Declared | Written | Read |
|---|---|---|---|
| Setting: read by routes, or by several jobs | By path: a key in a group, `.setting::<u32>("limit.upload_row_max")`, or a group of its own, whole `.setting::<Partner>("partner")` or by key `.setting::<String>("partner.url")` | `settings.json` at that path; not in `label`, `job`, `public`; not a whole group of Electron's (`limit` alone) nor one of its keys | `call.setting::<Type>("<path>")`, `job.setting::<Type>(...)`: `&Type` |
| Secret | `.secret("partner_api_key")` | `.env` `app_partner_api_key`, never `settings.json` | `call.secret("partner_api_key")`, `job.secret(...)`: `&str` |
| A job's values: read by that job alone | By its function's type, `async fn run(job: Job<PartnerSync>)` | `settings.json` `job.partner_sync`, beside `schedule` | `job.value()`: `&PartnerSync` |

- `Type`: anything `serde` reads and writes back: `String`, `u32`, `f64`, `bool`, `Vec<String>`, `Option<u32>`, a struct with `#[derive(Deserialize, Serialize)]`. Read exactly: what the file says must be what the type holds, so a struct's every field is written and no other, and `"30"` is no number. `Job` alone is `Job<()>`: its entry holds only `schedule`.
- Asking a name not declared, or as another type than declared, is a bug: that call stops, printed (500 for a route).
- Never printed, logged or sent (the start prints names only), but a declared key of `limit`, which `/info` sends for pages. What only a page reads goes in `public`, without code.

## Jobs in code
Jobs in SQL, schedules, `job_run` and the job routes: `electron guide settings`. A job in code runs as `settings.json`'s `job.<name>.schedule` says (`electron guide settings`), or now by `POST /admin/job-run`. One pass that ends, within 1 hour (`electron guide settings`). A job is any work on a timer: sending data to another system, deleting old rows of a table of the project's own, a nightly report.

```rust
// src/job/cleanup.rs: no values; settings.json "job": {"cleanup": {"schedule": "daily 03:00"}}
use electron::Job;

pub async fn run(job: Job) -> Result<String, String> {
    let postgres = job.postgres().await?;
    let deleted = postgres.execute("DELETE FROM report WHERE created_at < now() - interval '2 years'", &[]).await.map_err(|error| error.to_string())?;
    Ok(format!("{deleted} reports deleted"))
}
```

```rust
// src/job/partner_sync.rs: its values, settings.json "job": {"partner_sync": {"schedule": "daily 01:00", "timeout_sec": 30}};
// a group it shares with routes, "partner": {"url": "https://...", "region": "west"}
use electron::Job;
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
pub struct Partner {
    pub url: String,
    pub region: String,
}

#[derive(Deserialize, Serialize)]
pub struct PartnerSync {
    timeout_sec: u32,
}

pub async fn run(job: Job<PartnerSync>) -> Result<String, String> {
    let PartnerSync { timeout_sec } = job.value();
    let url = &job.setting::<Partner>("partner").url;
    let key = job.secret("partner_api_key");
    // ... send to `url` with `key`, within `timeout_sec`
    Ok(format!("sent to {url} within {timeout_sec} sec"))
}
```

- `.job("cleanup", job::cleanup::run)`: unique name (lowercase, digits, `_`; not `log_api_cleanup` or `job_run_cleanup`, Electron's), function. `settings.json` then needs `job.cleanup`: `{"schedule": ...}` (a schedule or `"off"`), plus the fields of the function's `Job<Type>`.
- Work in the database alone (a retention, a count kept, overdue rows closed) is a job in SQL, no code (`electron guide settings`). A job in code is for what SQL cannot: a file, a call out, a retry within the run (`example/`: `note_count` in SQL, `note_backup` in Rust).
- Every run is a `job_run` row: `Ok(text)` is kept as its `message` (status ok), `Err(text)` too (status error).
- Never runs twice at once, on any server: a run takes the job's Postgres lock or does not begin; a minute of a schedule is run by one server of several. The lock lives on its own connection: if Postgres loses that connection mid-run (network, failover), another server may start the job while this run goes on. A due minute while the last run still runs is skipped: make runs short or bounded.
- You decide: a job runs with no caller, so no token, role, permission, rate limit or `access` bounds it: bound each run's work (`LIMIT`, steps).
- A failed (`Err`) or crashed run is printed (`electron: job cleanup: ...`) and recorded; the next still runs.
- Jobs do not run when `server.is_read_only` is `true`. On stop, no new run starts (`POST /admin/job-run` answers 503) and a running one gets what is left of the 30 seconds requests also use.
- A run past its hour is stopped where it waits: a `job.postgres()` connection it still holds is closed and its statement cancelled, never handed to the next user.
- Statements stop after 30 seconds: work in steps, or `SET LOCAL statement_timeout` in a transaction.

## Clients: S3, Azure Blob, email, webhooks, any service
A files-only project becomes one with code by adding `Cargo.toml` and `src/main.rs` (above); its JSON files, `sql/`, `static/` and `.env` stay as they are. Its server image then builds the program instead of installing `electron` (`electron guide deploy`, "With code").

- The service's crate in `Cargo.toml`: `reqwest` (HTTP, webhooks), `aws-sdk-s3`, `azure_storage_blobs`, `lettre` (email). Prefer its rustls feature over native TLS (no OpenSSL in the image).
- Keys are secrets: `.secret("s3_key")`, `.env` `app_s3_key`, read `call.secret("s3_key")`. Bucket, region, URL, sender are settings: `.setting::<String>("storage.bucket")`, `settings.json` `"storage": {"bucket": "..."}`.
- One client, made once at its first use and shared by every route and job (its connection pool lives as long as the program): a `static` `electron::tokio::sync::OnceCell` (async making) or `std::sync::OnceLock`. Never one per call.
- A call out is slow: take `call.postgres()` after it, or drop it before (`drop(postgres)`): the pool is shared (`## A route in code`). Bound it (a client timeout); a request past 330 seconds is dropped.

```rust
// src/client.rs: Cargo.toml `reqwest = { version = "0.12", default-features = false, features = ["rustls-tls"] }`
use std::time::Duration;

use electron::tokio::sync::OnceCell;

const WEBHOOK_TIMEOUT_SEC: u64 = 5;

static WEBHOOK: OnceCell<reqwest::Client> = OnceCell::const_new();

pub async fn webhook_post(url: &str, body: String) -> Result<(), String> {
    let client = WEBHOOK.get_or_try_init(|| async { reqwest::Client::builder().timeout(Duration::from_secs(WEBHOOK_TIMEOUT_SEC)).build() }).await.map_err(|error| error.to_string())?;
    let answer = client.post(url).header("content-type", "application/json").body(body).send().await.map_err(|error| error.to_string())?;
    answer.error_for_status().map(drop).map_err(|error| error.to_string())
}
```

```rust
// S3, the same shape (a sketch): `aws-sdk-s3`, keys from secrets, bucket from a setting
static S3: OnceCell<aws_sdk_s3::Client> = OnceCell::const_new();

async fn s3(call: &Call) -> &'static aws_sdk_s3::Client {
    S3.get_or_init(|| async {
        let key = aws_sdk_s3::config::Credentials::new(call.secret("s3_key_id"), call.secret("s3_key"), None, None, "settings");
        let region = aws_sdk_s3::config::Region::new(call.setting::<String>("storage.region").clone());
        aws_sdk_s3::Client::from_conf(aws_sdk_s3::Config::builder().credentials_provider(key).region(region).behavior_version_latest().build())
    }).await
}
// in a route: s3(&call).await.put_object().bucket(call.setting::<String>("storage.bucket")).key(name).body(bytes.into()).send().await
```

| Need | Write |
|---|---|
| Upload a file | A `file` input (the body is the file, up to `limit.route_file_mb_max`, 10 MB unless set, 100 at most) handed to the client in the route; a JSON body is 2 MB, `"body_mb"` up to 50 on the project's own route. Larger: the browser sends straight to the store (`### Uploads by presigned URL`) |
| Download a file | `Answer::file(bytes, content_type, Some(name))` from the store's bytes, or a route answering a presigned download URL (no bytes through the server) |
| Email or a notification now | A route calling the client after its write (`example/`: `POST /note` posts each new note to `note.webhook_url`); a failure there is the route's to answer or print |
| Delivery that must not be lost | An outbox: a trigger adds a row with each write (`electron guide schema`, `### Outbox`), a job sends unsent rows (`### Outbox` below) |

### Outbox: a job sending what the trigger queued
The `outbox` table and its trigger: `electron guide schema`. The job posts each unsent row through the webhook client above, then marks it sent, or counts the try and keeps the error.

```rust
// src/job/outbox_send.rs: settings.json "job": {"outbox_send": {"schedule": "every 1m", "batch": 100}}, "outbox": {"url": "https://..."}
// (main.rs: .setting::<String>("outbox.url"), .job("outbox_send", job::outbox_send::run))
use electron::Job;
use serde::{Deserialize, Serialize};

// a row failing this often is left, with its last error, for a person to look at
const OUTBOX_TRIES_MAX: i16 = 10;

#[derive(Deserialize, Serialize)]
pub struct OutboxSend {
    batch: i64,
}

pub async fn run(job: Job<OutboxSend>) -> Result<String, String> {
    let postgres = job.postgres().await?;
    let rows = postgres
        .query("SELECT id, jsonb_build_object('id', id, 'topic', topic, 'payload', payload)::text FROM outbox WHERE sent_at IS NULL AND tries < $1 ORDER BY id LIMIT $2", &[&OUTBOX_TRIES_MAX, &job.value().batch])
        .await
        .map_err(|error| error.to_string())?;
    // no connection held while calling out
    drop(postgres);
    let (mut sent, mut failed) = (Vec::new(), Vec::new());
    for row in &rows {
        match crate::client::webhook_post(job.setting::<String>("outbox.url"), row.get(1)).await {
            Ok(()) => sent.push(row.get::<_, i64>(0)),
            Err(error) => failed.push((row.get::<_, i64>(0), error)),
        }
    }
    let postgres = job.postgres().await?;
    postgres.execute("UPDATE outbox SET sent_at = now() WHERE id = ANY($1)", &[&sent]).await.map_err(|error| error.to_string())?;
    for (id, error) in &failed {
        postgres.execute("UPDATE outbox SET tries = tries + 1, error = $2 WHERE id = $1", &[id, error]).await.map_err(|error| error.to_string())?;
    }
    Ok(format!("{} sent, {} failed", sent.len(), failed.len()))
}
```

- At least once: a row sent but not marked (the run stopped between) is sent again; the receiver drops an `id` it has seen. A job never runs twice at once, so no row is sent by two runs.
- Email or push: the same job with that client (`lettre`, the push service's crate); one topic per kind of message.

### Uploads by presigned URL
The bytes go from the browser to the store; the server only signs. `upload` (`id`, `created_at`, `created_by_id`, `name` `text`, `content_type` `text`) names each file; the store's key is `upload/<id>`. The `s3` client above.

```json
{
  "POST /upload":     {"id": 1020, "role": [2], "rate_limit": {"limit": 30, "window_sec": 60}, "code": "upload_start", "input": {"name": {"datatype": "text", "is_required": true}, "content_type": {"datatype": "text", "is_required": true}}},
  "GET /upload/{id}": {"id": 1021, "role": [2], "rate_limit": {"limit": 120, "window_sec": 60}, "code": "upload_link", "input": {"id": {"datatype": "bigint"}}}
}
```

```rust
// src/route/upload.rs: main.rs .route("upload_start", route::upload::start), .route("upload_link", route::upload::link)
use std::time::Duration;

use aws_sdk_s3::presigning::PresigningConfig;
use electron::serde_json::json;
use electron::{Answer, Call, Failure, StatusCode};

// how long a signed URL works
const UPLOAD_URL_SEC: u64 = 600;

fn signed() -> Result<PresigningConfig, Failure> {
    PresigningConfig::expires_in(Duration::from_secs(UPLOAD_URL_SEC)).map_err(|error| Failure::new(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))
}

fn unreachable(error: impl std::fmt::Display) -> Failure {
    eprintln!("upload: the store: {error}");
    Failure::new(StatusCode::BAD_GATEWAY, "the file store cannot be reached")
}

// POST /upload: a row for the file and a URL the browser PUTs its bytes to, with the same Content-Type
pub async fn start(call: Call) -> Result<Answer, Failure> {
    let (name, content_type) = (call.text("name").unwrap_or_default(), call.text("content_type").unwrap_or_default());
    let statement = "INSERT INTO upload (created_by_id, name, content_type) VALUES ($1, $2, $3) RETURNING id";
    // the connection goes back to the pool at the end of this line, before the store is called
    let id: i64 = call.postgres().await?.query_one(statement, &[&call.user().map(|user| user.id), &name, &content_type]).await.map_err(Failure::postgres)?.get(0);
    let put = s3(&call).await.put_object().bucket(call.setting::<String>("storage.bucket")).key(format!("upload/{id}")).content_type(content_type).presigned(signed()?).await.map_err(unreachable)?;
    Ok(Answer::json(json!({"id": id, "url": put.uri()})))
}

// GET /upload/{id}: a URL to download one of the caller's own files
pub async fn link(call: Call) -> Result<Answer, Failure> {
    let found = call.postgres().await?.query("SELECT id FROM upload WHERE id = $1 AND created_by_id = $2", &[&call.int("id"), &call.user().map(|user| user.id)]).await.map_err(Failure::postgres)?;
    let Some(row) = found.first() else { return Err(Failure::new(StatusCode::NOT_FOUND, "upload not found")) };
    let get = s3(&call).await.get_object().bucket(call.setting::<String>("storage.bucket")).key(format!("upload/{}", row.get::<_, i64>(0))).presigned(signed()?).await.map_err(unreachable)?;
    Ok(Answer::json(json!({"url": get.uri()})))
}
```

- The row is written before the bytes: a file never sent leaves a row. Mark it sent (an `uploaded_at` set by a call after the PUT) and let a job in SQL delete older unmarked rows.
- A presigned PUT caps no size: cap it with a presigned POST policy (`content-length-range`), or read the stored size (`head_object`) in the call that marks it sent. The store's CORS allows the page's origin to PUT.
- Azure Blob: the same with a SAS URL (`azure_storage_blobs`).

## What the program may use
The whole public API, at the crate root; stable within a major version.

| Name | What |
|---|---|
| `Project::new()` | Declares nothing yet; `electron` is `Project::new().start()` |
| `.setting::<Type>(path)` | Declares `settings.json`'s `<group>.<key>` or a whole `<group>` of its own, read into `Type` |
| `.secret(name)` | Declares `app_<name>` of `.env` |
| `.route(name, function)` | Registers `async fn(Call) -> Result<Answer, Failure>` |
| `.job(name, function)` | Registers `async fn(Job<Type>) -> Result<String, String>`; `job.<name>` but `schedule` read into `Type` (`Job` alone: none) |
| `.start()` | Serves until stopped; never returns |
| `electron::tokio` | The runtime Electron runs on (`tokio::time::sleep` between a job's tries); no dependency of the program's own needed |
| `Call::text(name)` | `text`, `date`, `timestamptz`, `uuid` as `Option<&str>` |
| `Call::int(name)` | `smallint`, `integer`, `bigint` as `Option<i64>`, in range |
| `Call::number(name)` | `numeric`, `double precision` (or whole) as `Option<f64>` |
| `Call::flag(name)` | `boolean` as `Option<bool>` |
| `Call::value(name)` | Any input as `Option<&serde_json::Value>` (lists, `jsonb`) |
| `Call::rest()` | Other JSON body keys when `input` has `*`, as `&serde_json::Map<String, serde_json::Value>`; else empty |
| `Call::file()` | A `file` body as `Option<&[u8]>`; `None` when empty |
| `Call::user()` | `Option<&User>`: `Some` exactly when the entry is not `is_public` |
| `Call::setting::<Type>(name)` | A declared setting as `&Type`, the type it was declared with |
| `Call::secret(name)` | A declared secret as `&str` |
| `Call::postgres()` | A pool connection, `Result<Postgres, Failure>` (503 when Postgres is out of reach) |
| `User` | `id` (`i64`), `role` (`i16`), `permissions` (`Vec<i32>`) |
| `Postgres` | A `tokio_postgres::Client` (`query`, `execute`, `transaction`); returns to the pool when dropped |
| `Answer::json(message)` | `{"status": 1, "message": message}` from anything `serde` serializes |
| `Answer::file(bytes, content_type, name)` | Bytes as they are; `Some(name)` makes a download, never cached |
| `Failure::new(code, message)` | `{"status": 0, "message": message}` with the HTTP code |
| `Failure::postgres(error)` | A Postgres refusal as every route answers it (`electron guide errors`); else 500, printed whole |
| `StatusCode` | HTTP codes (`StatusCode::BAD_REQUEST`) |
| `Job::value()` | The job's values as `&Type` |
| `Job::setting::<Type>(name)`, `Job::secret(name)`, `Job::postgres()` | Same for a job; `postgres()` fails with a `String` |
| `serde_json`, `tokio_postgres` | The crates as Electron is built with them |
