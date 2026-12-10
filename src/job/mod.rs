// Electron's own jobs, each named `<table>_cleanup` after the one table it cleans; in settings.json's `job`, each `schedule` and
// `retention_day`. Written the two ways a job is: `log_api_cleanup` in Rust (batches in a loop, which one statement cannot),
// `job_run_cleanup` in SQL (one DELETE, packed `sql/job_run_cleanup.sql`, its entry's `sql`).

mod log_api_cleanup;

use crate::project::Job;

type Run = fn(Job) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send>>;

// in Rust: run by its function
pub const ELECTRON: [(&str, Run); 1] = [("log_api_cleanup", |job| Box::pin(log_api_cleanup::run(job)))];

// in SQL: its packed statement (`core::JOB_STATEMENT`), the entry's values put in by name
pub const ELECTRON_SQL: [&str; 1] = ["job_run_cleanup"];

// every job of Electron's, in settings.json's order
pub fn names() -> Vec<&'static str> {
    ELECTRON.iter().map(|(name, _)| *name).chain(ELECTRON_SQL).collect()
}
