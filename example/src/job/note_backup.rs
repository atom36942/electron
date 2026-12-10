// Job: every note written to `<folder>/<source>-notes-<date>.csv`. A job in Rust: its work leaves the database (a file), and it tries
// again on its own (`retry`), which a job in SQL cannot.

use std::io::Write;

use electron::{Job, Postgres};
use serde::{Deserialize, Serialize};

// rows read at once: the file is written page by page, never the whole table in memory
const PAGE_ROWS: i64 = 1000;
// between two tries
const RETRY_WAIT_SEC: u64 = 5;

// its values: `settings.json`'s `job.note_backup` beside `schedule`, read exactly at start
#[derive(Deserialize, Serialize)]
pub struct NoteBackup {
    // the folder written into, from the start folder
    folder: String,
    // tries in all before the run ends in error
    retry: u32,
}

// Ok: what it did, kept on its job_run row
pub async fn run(job: Job<NoteBackup>) -> Result<String, String> {
    let NoteBackup { folder, retry } = job.value();
    let postgres = job.postgres().await?;
    let day: String = postgres.query_one("SELECT to_char(now(), 'YYYY-MM-DD')", &[]).await.map_err(|error| error.to_string())?.get(0);
    // the program's own setting names the file, as it names each note's source
    let path = format!("{folder}/{}-notes-{day}.csv", job.setting::<String>("note.source"));
    let mut attempt = 0;
    loop {
        attempt += 1;
        match written(&postgres, folder, &path).await {
            Ok(notes) => return Ok(format!("{notes} notes written to {path}")),
            Err(_) if attempt < *retry => electron::tokio::time::sleep(std::time::Duration::from_secs(RETRY_WAIT_SEC)).await,
            Err(error) => return Err(format!("{path} cannot be written after {attempt} tries: {error}")),
        }
    }
}

// the notes in key order, a page at a time (each after the last key written); how many. The file is written off the async workers
// (`spawn_blocking`): a slow disk never holds up the server's requests.
async fn written(postgres: &Postgres, folder: &str, path: &str) -> Result<usize, String> {
    let (folder, path) = (folder.to_string(), path.to_string());
    let mut file = blocking(move || {
        std::fs::create_dir_all(&folder)?;
        let mut file = std::io::BufWriter::new(std::fs::File::create(&path)?);
        file.write_all(b"id,title,source\n")?;
        Ok(file)
    })
    .await?;
    let (mut after, mut notes) = (0_i64, 0);
    loop {
        let rows = postgres.query("SELECT id, title, source FROM example_note WHERE id > $1 ORDER BY id LIMIT $2", &[&after, &PAGE_ROWS]).await.map_err(|error| error.to_string())?;
        let page: String = rows.iter().map(|row| format!("{},{},{}\n", row.get::<_, i64>(0), field(row.get(1)), field(row.get(2)))).collect();
        file = blocking(move || file.write_all(page.as_bytes()).map(|()| file)).await?;
        notes += rows.len();
        match rows.last() {
            Some(last) if rows.len() as i64 == PAGE_ROWS => after = last.get(0),
            _ => break,
        }
    }
    blocking(move || file.flush()).await?;
    Ok(notes)
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> std::io::Result<T> + Send + 'static) -> Result<T, String> {
    electron::tokio::task::spawn_blocking(work).await.map_err(|error| error.to_string())?.map_err(|error| error.to_string())
}

// a field quoted as CSV
fn field(text: &str) -> String {
    format!("\"{}\"", text.replace('"', "\"\""))
}
