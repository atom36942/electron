// The program `electron`: the server for a project that is files only. It declares no setting, no
// route in code and no job; a project that has any is started by its own program (`electron guide code`).

fn main() {
    electron::Project::new().start()
}
