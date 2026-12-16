// Electron as a library. `electron` (`main.rs`) starts it for files-only projects; a project with code is its own program
// starting the same server. Its only public surface is `project.rs`, re-exported here.

mod command;
mod config;
mod constant;
mod core;
mod format;
mod function;
mod guide;
mod job;
mod load;
mod new;
mod pgweb;
mod postgres;
mod project;
mod redis;
#[cfg(test)]
mod release;
mod router;
mod start;
mod test;

pub use project::{Answer, Call, Failure, Job, Postgres, Project, StatusCode, User};
// re-exported so project code uses Electron's exact versions
pub use serde_json;
pub use tokio_postgres;
// a job waiting between tries (`tokio::time::sleep`), on the runtime Electron runs
pub use tokio;

use function::{access, buffer, cache, log, monitor, object, read};
use router::{middleware, response};

use std::sync::Arc;

use deadpool_postgres::Pool;

// shared by every request
pub(crate) struct AppState {
    pub config: config::Config,
    // the program's declared settings, each read into its declared type; `app_<name>` secrets of `.env`. Read by project code, never sent or printed
    pub setting: std::collections::HashMap<String, project::Held>,
    pub secret: std::collections::HashMap<String, String>,
    // jobs, their schedules and the runs going (`function/job.rs`)
    pub job: function::job::Registry,
    pub pool: Pool,
    // `GET /health`'s last check and its own pool, separate from `pool` (POSTGRES_HEALTH_POOL_SIZE)
    pub health: function::health::Health,
    pub buffer: buffer::Buffer,
    pub shared: Arc<postgres::Shared>,
    pub api: middleware::Api,
    pub signup_role: Vec<i16>,
    pub openapi: response::Kept,
    // `GET /info` answer: fixed until next start
    pub info: response::Kept,
    // settings.json `label` laid on Electron's, by table then column: words an export writes for codes (`label=true`)
    pub label: serde_json::Map<String, serde_json::Value>,
    // pages by name, static files by path (`function/page.rs`)
    pub page: std::collections::HashMap<String, response::Kept>,
    pub file: std::collections::HashMap<String, response::Kept>,
    pub rate_limit_counters: middleware::RateLimitCounters,
    // per-user token cutoff (`token::Ended`)
    pub ended: function::token::Ended,
    pub log: log::Buffer,
    // tables each read route may reach, by route key
    pub read: std::collections::HashMap<&'static str, read::Tables>,
    pub users: access::Users,
    // tables each object write route takes, by route key
    pub write: object::Writables,
    pub cache: cache::Store,
    // only when a route keeps its cache or rate limit in Redis
    pub redis: Option<crate::redis::Redis>,
    pub cors: middleware::Cors,
    // for the monitor
    pub started: std::time::Instant,
    // memory over time, where the OS reports it
    pub memory: monitor::MemoryHistory,
}

pub(crate) type App = Arc<AppState>;
