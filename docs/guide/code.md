# code
A Rust program: Electron as a library at a version, the project's declarations, then the server.

| Can | What for |
|---|---|
| Own routes in Rust (`.route`) and in SQL (`sql/`) | Each with its `api.json` entry, checked like every route |
| Jobs (`.job`) | Work on a timer, outside requests |
| Own settings (`app_` keys, `.setting`) | Secrets and choices of its own, never printed |
| Any crate | It is the project's own program |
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
electron = { git = "https://github.com/atom36942/electron", tag = "v8.1.0" }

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
        .setting("app_storage_key")
        .route("report_import", route::report::import)
        .job("cleanup", job::cleanup::run)
        .start()
}
```

- Run in the project's folder: `cargo run --release`, and `cargo run --release -- schema-plan` (`-- guide`, `-- core`).
- Use `electron::serde_json` and `electron::tokio_postgres`; add neither to `Cargo.toml`. Other crates are the project's dependencies.
- `example/` in Electron's repo is a small complete project with code: a route in SQL (refusing in its own words), four in code (one with an open body), a job, a setting.

## A route in code
An entry naming the function, and the function.

```json
{
  "POST /report/import": {"id": 1002, "is_active": true, "is_token": true, "role": [3], "is_permission": false, "user_check_mode": "token", "rate_limit": {"limit": 10, "window_sec": 60}, "is_log": true, "cache": null, "sql": null, "code": "report_import", "is_one_row": null, "input": {"month": {"datatype": "date", "is_required": true, "in": "query"}, "file": {"datatype": "file", "is_required": true, "in": "body"}}, "access": null}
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
- You decide: the caller's rows in each statement (`WHERE created_by_id = $1` with `call.user()`), named columns and a `LIMIT`; never print or answer a secret (an `app_` setting, a token, a password).
- `code` is the registered name (`.route("report_import", route::report::import)`). Every `code` must be registered and every registered function (unique name) named by exactly one entry, else the start stops. Under the program `electron` (no code) any `code` entry stops the start.
- A wrong kind is refused before the function runs (400 `'month' must be text`). Asking for a name not in `input`, or as another kind than its datatype, is a bug: 500, printed with file and line.
- Take `call.postgres()` only when needed and drop it before a slow outside call: the pool is shared. Statements stop after 30 seconds. Never `SET` outside a transaction.
- A request past 330 seconds, or whose caller leaves, is dropped where it waits: keep what belongs together in one transaction.
- Routes and jobs may read any file of the project: `std::fs::read("data/rates.csv")` at run time (from the start folder), or packed into the program with `include_bytes!`/`include_str!`. A route sends one with `Answer::file(bytes, content_type, Some(name))`, behind its entry's usual checks.

## Settings of its own
- An `app_` key, declared once by the program (`.setting("app_storage_key")`), written in `.env` (as `app_<name>`) if it is a secret, else in `settings.json` as `app.<name>`, never both (`electron guide settings`). Declared but missing or empty, or present but undeclared: the start stops. The program `electron` declares none.
- Read with `call.setting(...)` / `job.setting(...)`; an undeclared name is a bug, printed.
- Secrets for other systems go in `.env`, never in code, `settings.json` or `meta.json`. Values are never printed, logged or sent (the start prints names only; not in `/info`). What a page may read goes in `meta.json`, which is public.

## Jobs
Rust only: SQL runs inside one (`job.postgres()`). Runs as `settings.json`'s `schedule.<name>` says (`electron guide settings`), or now by `POST /admin/job-run`. One pass that ends, within 1 hour (`electron guide settings`).

```rust
// src/job/cleanup.rs
use electron::Job;

pub async fn run(job: Job) -> Result<String, String> {
    let postgres = job.postgres().await?;
    let deleted = postgres.execute("DELETE FROM report WHERE created_at < now() - interval '2 years'", &[]).await.map_err(|error| error.to_string())?;
    Ok(format!("{deleted} reports deleted"))
}
```

- `.job("cleanup", job::cleanup::run)`: unique name (lowercase, digits, `_`; not `log_api_cleanup` or `job_run_cleanup`, Electron's), function. `settings.json` then needs `"schedule": {"cleanup": ...}`: a schedule or `"off"`.
- Every run is a `job_run` row: `Ok(text)` is kept as its `message` (status ok), `Err(text)` too (status error).
- Never runs twice at once, on any server: a run takes the job's Postgres lock or does not begin; a minute of a schedule is run by one server of several. A due minute while the last run still runs is skipped: make runs short or bounded.
- You decide: a job runs with no caller, so no token, role, permission, rate limit or `access` bounds it: bound each run's work (`LIMIT`, steps).
- A failed (`Err`) or crashed run is printed (`electron: job cleanup: ...`) and recorded; the next still runs.
- Jobs do not run when `server.is_read_only` is `true`. On stop, no new run starts and a running one gets 30 seconds.
- Statements stop after 30 seconds: work in steps, or `SET LOCAL statement_timeout` in a transaction.

## What the program may use
The whole public API, at the crate root; stable within a major version.

| Name | What |
|---|---|
| `Project::new()` | Declares nothing yet; `electron` is `Project::new().start()` |
| `.setting(name)` | Declares an `app_...` setting |
| `.route(name, function)` | Registers `async fn(Call) -> Result<Answer, Failure>` |
| `.job(name, function)` | Registers `async fn(Job) -> Result<String, String>` |
| `.start()` | Serves until stopped; never returns |
| `Call::text(name)` | `text`, `date`, `timestamptz`, `uuid` as `Option<&str>` |
| `Call::int(name)` | `smallint`, `integer`, `bigint` as `Option<i64>`, in range |
| `Call::number(name)` | `numeric`, `double precision` (or whole) as `Option<f64>` |
| `Call::flag(name)` | `boolean` as `Option<bool>` |
| `Call::value(name)` | Any input as `Option<&serde_json::Value>` (lists, `jsonb`) |
| `Call::rest()` | Other JSON body keys when `input` has `*`, as `&serde_json::Map<String, serde_json::Value>`; else empty |
| `Call::file()` | A `file` body as `Option<&[u8]>`; `None` when empty |
| `Call::user()` | `Option<&User>`: `Some` exactly when `is_token: true` |
| `Call::setting(name)` | A declared setting as `&str` |
| `Call::postgres()` | A pool connection, `Result<Postgres, Failure>` (503 when Postgres is out of reach) |
| `User` | `id` (`i64`), `role` (`i16`), `permissions` (`Vec<i32>`) |
| `Postgres` | A `tokio_postgres::Client` (`query`, `execute`, `transaction`); returns to the pool when dropped |
| `Answer::json(message)` | `{"status": 1, "message": message}` from anything `serde` serializes |
| `Answer::file(bytes, content_type, name)` | Bytes as they are; `Some(name)` makes a download, never cached |
| `Failure::new(code, message)` | `{"status": 0, "message": message}` with the HTTP code |
| `Failure::postgres(error)` | A Postgres refusal as every route answers it (`electron guide errors`); else 500, printed whole |
| `StatusCode` | HTTP codes (`StatusCode::BAD_REQUEST`) |
| `Job::setting(name)`, `Job::postgres()` | Same for a job; `postgres()` fails with a `String` |
| `serde_json`, `tokio_postgres` | The crates as Electron is built with them |
