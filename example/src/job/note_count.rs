// Job: stores the note count in one `example_stat` row each run, so a page reads it without counting.

use electron::Job;

// Ok: what it did, kept on its job_run row
pub async fn run(job: Job) -> Result<String, String> {
    let postgres = job.postgres().await?;
    let row = postgres
        .query_one("INSERT INTO example_stat (name, value, updated_at) SELECT 'note_count', count(*), now() FROM example_note ON CONFLICT (name) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at RETURNING value", &[])
        .await
        .map_err(|error| error.to_string())?;
    Ok(format!("{} notes counted", row.get::<_, i64>(0)))
}
