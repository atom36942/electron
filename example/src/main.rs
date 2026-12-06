// The example project's program: Electron plus its code. `schema.json`, `api.json`, `meta.json`, `sql/` are read from the cwd, as for any project.

mod job;
mod route;

fn main() {
    electron::Project::new()
        // own setting: `app.note_source` in `settings.json` (`app_note_source` in `.env` if it were a secret), the source written on each note
        .setting("app_note_source")
        // code routes, each under its `api.json` entry's `code` name
        .route("note_create", route::note::create)
        .route("note_import", route::note::import)
        .route("note_detail", route::note::detail)
        .route("note_download", route::note::download)
        // a job, run as `settings.json`'s `schedule.note_count` says
        .job("note_count", job::note_count::run)
        .start()
}
