// How many notes there are, written down for a page to read without counting: one row of
// `example_stat`, set again at every run.

use electron::Job;

pub async fn run(job: Job) -> Result<(), String> {
    let postgres = job.postgres().await?;
    postgres
        .execute("INSERT INTO example_stat (name, value, updated_at) SELECT 'note_count', count(*), now() FROM example_note ON CONFLICT (name) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at", &[])
        .await
        .map_err(|error| error.to_string())?;
    Ok(())
}
