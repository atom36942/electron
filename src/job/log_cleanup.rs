// Deletes `log_api` rows older than `log_retention_day` and finished `job_run` rows older than JOB_RUN_RETENTION_DAY.

use crate::constant::{tuned, JOB_RUN_RETENTION_DAY, JOB_STATUS_RUNNING, LOG_RETENTION_BATCH_ROWS};
use crate::project::Job;

pub async fn run(job: Job) -> Result<String, String> {
    let postgres = job.postgres().await?;
    // oldest first, LOG_RETENTION_BATCH_ROWS a statement, each its own short transaction
    let log = postgres.prepare("DELETE FROM log_api WHERE id IN (SELECT id FROM log_api WHERE created_at < now() - make_interval(days => $1) ORDER BY created_at LIMIT $2)").await.map_err(|error| crate::postgres::described(&error))?;
    let mut deleted = 0;
    loop {
        let batch = postgres.execute(&log, &[&tuned().log_retention_day, &LOG_RETENTION_BATCH_ROWS]).await.map_err(|error| crate::postgres::described(&error))?;
        deleted += batch;
        if batch < u64::try_from(LOG_RETENTION_BATCH_ROWS).unwrap_or(u64::MAX) {
            break;
        }
    }
    let runs = postgres.execute("DELETE FROM job_run WHERE created_at < now() - make_interval(days => $1) AND status <> $2", &[&JOB_RUN_RETENTION_DAY, &JOB_STATUS_RUNNING]).await.map_err(|error| crate::postgres::described(&error))?;
    Ok(format!("log_api: {deleted} rows older than {} days deleted; job_run: {runs} rows older than {JOB_RUN_RETENTION_DAY} days deleted", tuned().log_retention_day))
}
