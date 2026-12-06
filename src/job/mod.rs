// Electron's own jobs, shaped as a project's (`src/job/<name>.rs`, `electron guide code`); scheduled by `settings.json` like any job.

mod log_cleanup;

use crate::project::Job;

type Run = fn(Job) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send>>;

// a project may not register these names
pub const ELECTRON: [(&str, Run); 1] = [("log_cleanup", |job| Box::pin(log_cleanup::run(job)))];
