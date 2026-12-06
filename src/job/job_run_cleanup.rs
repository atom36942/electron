// Deletes `job_run` rows older than `retention_day.job_run`; never a run still going.

use crate::constant::{tuned, JOB_STATUS_RUNNING};
use crate::project::Job;

pub async fn run(job: Job) -> Result<String, String> {
    let postgres = job.postgres().await?;
    let deleted = postgres.execute("DELETE FROM job_run WHERE created_at < now() - make_interval(days => $1) AND status <> $2", &[&tuned().job_run_retention_day, &JOB_STATUS_RUNNING]).await.map_err(|error| crate::postgres::described(&error))?;
    Ok(format!("{deleted} rows older than {} days deleted", tuned().job_run_retention_day))
}
