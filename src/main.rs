// `electron`: the server for a files-only project (no settings, code routes or jobs); a project with any runs its own program (`electron guide code`).

fn main() {
    electron::Project::new().start()
}
