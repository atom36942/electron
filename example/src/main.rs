// The example project's program: Electron plus its code. `.env`, `schema.json`, `api.json`, `settings.json`, `sql/` are read from the cwd, as for any project.

mod client;
mod job;
mod route;

fn main() {
    electron::Project::new()
        // own setting: `note.source` in `settings.json`, a text; the source written on each note
        .setting::<String>("note.source")
        // where each new note is posted (`src/client.rs`); empty: nowhere
        .setting::<String>("note.webhook_url")
        // own secret: `app_webhook_key` in `.env`, sent with each post so the webhook knows it is this program
        .secret("webhook_key")
        // code routes, each under its `api.json` entry's `code` name
        .route("note_create", route::note::create)
        .route("note_import", route::note::import)
        .route("note_detail", route::note::detail)
        .route("note_download", route::note::download)
        // a job in Rust, run as `settings.json`'s `job.note_backup.schedule` says; its values typed by its function (`Job<NoteBackup>`).
        // `job.note_count` is a job in SQL: its entry's `sql` names `sql/note_count.sql`, nothing registered here
        .job("note_backup", job::note_backup::run)
        .start()
}
