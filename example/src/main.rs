// The example project's program: Electron, started with what this project adds in code. Its
// files (`schema.json`, `api.json`, `access.json`, `meta.json`, `sql/`) are read from the folder
// it is started in, as for any project.

mod job;
mod route;

fn main() {
    electron::Project::new()
        // a setting of its own, required in `.env`: here the name written on every note it stores
        .setting("app_note_source")
        // the routes in code, each under the name its entry in `api.json` gives as `code`
        .route("note_create", route::note::create)
        .route("note_import", route::note::import)
        .route("note_detail", route::note::detail)
        .route("note_download", route::note::download)
        // a job, every this many seconds
        .job("note_count", NOTE_COUNT_EVERY_SEC, job::note_count::run)
        .start()
}

const NOTE_COUNT_EVERY_SEC: u64 = 60;
