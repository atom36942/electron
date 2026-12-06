// Electron's own jobs, each named `<table>_cleanup` after the one table it cleans; scheduled in settings.json's `schedule` like a project's.

mod job_run_cleanup;
mod log_api_cleanup;

use crate::project::Job;

type Run = fn(Job) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send>>;

pub const ELECTRON: [(&str, Run); 2] = [("log_api_cleanup", |job| Box::pin(log_api_cleanup::run(job))), ("job_run_cleanup", |job| Box::pin(job_run_cleanup::run(job)))];
