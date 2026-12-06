// `electron migrate`: a project's folder of an earlier version moved to this one's files. Its
// `access.json` (the tables each route reaches) becomes the key `access` of each route's entry in
// `api.json`: beside the keys of an entry the project wrote, or in an entry of its own
// (`{"access": ...}`) for a route it did not write. Then `access.json` is deleted and `api.json`
// laid out (`format.rs`). The rules are moved as written, unchecked: the next start checks them
// where they now are. Nothing is written when anything is refused.

use std::path::Path;

use serde_json::{json, Value};

use crate::constant::{ACCESS_FILE, ACCESS_KEY, API_FILE};
use crate::format::{layout, Layout};

// A route whose rule moved: its key, and whether its entry was made for it.
#[derive(Debug)]
pub struct Moved {
    pub route: String,
    pub is_new_entry: bool,
}

// Moves the folder's `access.json` into its `api.json`; answers each route moved, in the order of
// `access.json`, or every problem.
pub fn run(folder: &Path) -> Result<Vec<Moved>, Vec<String>> {
    let (access_path, api_path) = (folder.join(ACCESS_FILE), folder.join(API_FILE));
    if !access_path.exists() {
        return Err(vec![format!("this folder holds no {ACCESS_FILE}: nothing to move (each route's access is already the key \"{ACCESS_KEY}\" of its entry in {API_FILE})")]);
    }
    let read = |path: &Path, name: &str, kind: &str| match std::fs::read_to_string(path) {
        Ok(text) => crate::core::written(&text, kind).map_err(|errors| errors.into_iter().map(|error| format!("'{name}': {error}")).collect::<Vec<_>>()),
        Err(error) => Err(vec![format!("'{name}' cannot be read: {error}")]),
    };
    let access = read(&access_path, ACCESS_FILE, "access file")?;
    let mut api = read(&api_path, API_FILE, "api file")?;
    let mut moved = Vec::new();
    let mut errors = Vec::new();
    for (route, rule) in access {
        match api.get_mut(&route) {
            None => {
                api.insert(route.clone(), json!({ACCESS_KEY: rule}));
                moved.push(Moved { route, is_new_entry: true });
            }
            Some(Value::Object(entry)) if entry.contains_key(ACCESS_KEY) => errors.push(format!("'{API_FILE}': '{route}': '{ACCESS_KEY}' is already written, and {ACCESS_FILE} names the route too: keep one of the two, then run 'electron {}' again", crate::constant::COMMAND_MIGRATE)),
            Some(Value::Object(entry)) => {
                entry.insert(ACCESS_KEY.to_string(), rule);
                moved.push(Moved { route, is_new_entry: false });
            }
            Some(_) => errors.push(format!("'{API_FILE}': '{route}': expected an object of the keys it changes")),
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let laid = layout(&Value::Object(api).to_string(), Layout::Routes).map_err(|error| vec![format!("'{API_FILE}': {error}")])?;
    std::fs::write(&api_path, laid).map_err(|error| vec![format!("'{API_FILE}' cannot be written: {error}")])?;
    std::fs::remove_file(&access_path).map_err(|error| vec![format!("'{ACCESS_FILE}' cannot be deleted ({error}): {API_FILE} already holds its rules, so delete it by hand")])?;
    Ok(moved)
}

#[cfg(test)]
mod tests {
    use super::*;

    // a folder of its own under the build's temporary folder, holding these files
    fn folder(name: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
        let folder = std::env::temp_dir().join(format!("electron_migrate_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        for (file, text) in files {
            std::fs::write(folder.join(file), text).unwrap();
        }
        folder
    }

    // each rule goes beside the keys of its route's entry, or into an entry of its own; access.json
    // is gone and api.json is laid out, its other entries as they were
    #[test]
    fn access_moves_into_api_entries() {
        let api = r#"{"GET /private/user-read": {"is_active": false}, "GET /task": {"id": 1000}}"#;
        let access = r#"{"GET /private/user-read": {"users": {"allowed_column": ["id"]}}, "GET /my/profile": {"users": {"blocked_column": ["password"]}}}"#;
        let folder = folder("moved", &[(API_FILE, api), (ACCESS_FILE, access)]);
        let moved = run(&folder).unwrap();
        assert_eq!(moved.iter().map(|moved| (moved.route.as_str(), moved.is_new_entry)).collect::<Vec<_>>(), [("GET /private/user-read", false), ("GET /my/profile", true)]);
        assert!(!folder.join(ACCESS_FILE).exists());
        assert_eq!(std::fs::read_to_string(folder.join(API_FILE)).unwrap(), "{\n  \"GET /private/user-read\": {\"is_active\": false, \"access\": {\"users\": {\"allowed_column\": [\"id\"]}}},\n  \"GET /task\":              {\"id\": 1000},\n  \"GET /my/profile\":        {\"access\": {\"users\": {\"blocked_column\": [\"password\"]}}}\n}\n");
        // moved once: nothing is left to move
        assert!(run(&folder).unwrap_err()[0].starts_with("this folder holds no access.json: nothing to move"));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    // a route whose access is written in both files is refused, and nothing is written
    #[test]
    fn access_written_twice_is_refused_and_nothing_changes() {
        let api = r#"{"GET /my/profile": {"access": {}}}"#;
        let folder = folder("twice", &[(API_FILE, api), (ACCESS_FILE, r#"{"GET /my/profile": {}, "GET /admin/user-read": {}}"#)]);
        assert_eq!(run(&folder).unwrap_err(), ["'api.json': 'GET /my/profile': 'access' is already written, and access.json names the route too: keep one of the two, then run 'electron migrate' again"]);
        assert!(folder.join(ACCESS_FILE).exists() && std::fs::read_to_string(folder.join(API_FILE)).unwrap() == api);
        std::fs::write(folder.join(ACCESS_FILE), r#"{"GET /my/profile": {}, "GET /my/profile": {}}"#).unwrap();
        assert_eq!(run(&folder).unwrap_err(), ["'access.json': not a valid access file: key 'GET /my/profile' is written twice at line 1 column 41"]);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
