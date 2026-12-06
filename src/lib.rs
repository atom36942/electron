// Electron as a library: the server, started by a program. The program `electron` (`main.rs`)
// starts it with no code of a project, for a project that is files only; a project with routes
// in code or jobs is a program of its own that declares them and starts the same server. What
// such a program may use is `project.rs`, public here at the root, and nothing else is.

mod command;
mod config;
mod constant;
mod core;
mod format;
mod function;
mod guide;
mod load;
mod new;
mod postgres;
mod project;
#[cfg(test)]
mod release;
mod router;
mod start;
mod test;

pub use project::{Answer, Call, Failure, Job, Postgres, Project, StatusCode, User};
// what a project's code touches of these two is the version Electron itself is built with
pub use serde_json;
pub use tokio_postgres;

use function::{access, buffer, cache, log, monitor, object, pgweb, read};
use router::{middleware, response};

use std::sync::Arc;

use deadpool_postgres::Pool;

// What every request shares.
pub(crate) struct AppState {
    pub config: config::Config,
    // the project's own settings, by their key (`app_...`): read by its code, never sent or printed
    pub setting: std::collections::HashMap<String, String>,
    // the names of the project's jobs, for the monitor
    pub job: Vec<String>,
    pub pool: Pool,
    // what `GET /health` asks Postgres on, apart from `pool` (POSTGRES_HEALTH_POOL_SIZE)
    pub health: Pool,
    pub buffer: buffer::Buffer,
    pub shared: Arc<postgres::Shared>,
    pub pgweb: pgweb::Pgweb,
    pub api: middleware::Api,
    pub signup_role: Vec<i16>,
    pub openapi: response::Kept,
    // what `GET /info` answers: the same for every caller until the next start
    pub info: response::Kept,
    // every page by its name, and every static file by its path (`function/page.rs`)
    pub page: std::collections::HashMap<String, response::Kept>,
    pub file: std::collections::HashMap<String, response::Kept>,
    pub rate_limit_counters: middleware::RateLimitCounters,
    // when this server last ended each user's tokens (`token::Ended`)
    pub ended: function::token::Ended,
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

pub(crate) type App = Arc<AppState>;
