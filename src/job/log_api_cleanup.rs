// Deletes `log_api` rows older than `job.log_api_cleanup.retention_day`.

use crate::constant::{tuned, LOG_RETENTION_BATCH_ROWS};
use crate::project::Job;

pub async fn run(job: Job) -> Result<String, String> {
    let postgres = job.postgres().await?;
    // oldest first, LOG_RETENTION_BATCH_ROWS a statement, each its own short transaction
    let statement = postgres.prepare("DELETE FROM log_api WHERE id IN (SELECT id FROM log_api WHERE created_at < now() - make_interval(days => $1) ORDER BY created_at LIMIT $2)").await.map_err(|error| crate::postgres::described(&error))?;
    let mut deleted = 0;
    loop {
        let batch = postgres.execute(&statement, &[&tuned().log_api_retention_day, &LOG_RETENTION_BATCH_ROWS]).await.map_err(|error| crate::postgres::described(&error))?;
        deleted += batch;
        if batch < u64::try_from(LOG_RETENTION_BATCH_ROWS).unwrap_or(u64::MAX) {
            break;
        }
    }
    Ok(format!("{deleted} rows older than {} days deleted", tuned().log_api_retention_day))
}
