// What the page keeps between runs (saved connections, SQL history): one JSON file of this machine's user, mode 0600, read and written only through
// the token's API. Never in the browser: its storage belongs to the address (127.0.0.1:<port>), which any later server on that port reads.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

use crate::constant::{PGWEB_STORED_BYTES_MAX, PGWEB_STORED_FILE, PGWEB_STORED_KEYS};

// $XDG_CONFIG_HOME, else ~/.config
pub fn path() -> Result<PathBuf, String> {
    let folder = match (std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty()), std::env::var_os("HOME").filter(|value| !value.is_empty())) {
        (Some(config), _) => PathBuf::from(config),
        (None, Some(home)) => PathBuf::from(home).join(".config"),
        (None, None) => return Err("neither XDG_CONFIG_HOME nor HOME is set: nothing is saved".to_string()),
    };
    Ok(folder.join(PGWEB_STORED_FILE))
}

// every key; a missing file is empty
pub fn read(path: &Path) -> Result<Map<String, Value>, String> {
    match std::fs::read(path) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(Value::Object(map)) => Ok(map),
            _ => Err(format!("{} is not a JSON object: fix or remove it", path.display())),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Map::new()),
        Err(error) => Err(format!("{} cannot be read: {error}", path.display())),
    }
}

// one key replaced; the file is written whole beside it, then renamed over it, so a stop midway never leaves half a file
pub fn write(path: &Path, key: &str, value: Value) -> Result<(), String> {
    if !PGWEB_STORED_KEYS.contains(&key) {
        return Err(format!("'key' is one of: {}", PGWEB_STORED_KEYS.join(", ")));
    }
    let mut map = read(path)?;
    match value {
        Value::Null => map.remove(key),
        value => map.insert(key.to_string(), value),
    };
    let bytes = serde_json::to_vec(&map).map_err(|error| error.to_string())?;
    if bytes.len() > PGWEB_STORED_BYTES_MAX {
        return Err(format!("what is saved is over {PGWEB_STORED_BYTES_MAX} bytes: remove some"));
    }
    let folder = path.parent().ok_or_else(|| format!("{} has no folder", path.display()))?;
    folder_make(folder)?;
    let temporary = path.with_extension("tmp");
    file_write(&temporary, &bytes).and_then(|()| std::fs::rename(&temporary, path)).map_err(|error| format!("{} cannot be written: {error}", path.display()))
}

#[cfg(unix)]
fn folder_make(folder: &Path) -> Result<(), String> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(folder).map_err(|error| format!("{} cannot be made: {error}", folder.display()))
}

#[cfg(not(unix))]
fn folder_make(folder: &Path) -> Result<(), String> {
    std::fs::create_dir_all(folder).map_err(|error| format!("{} cannot be made: {error}", folder.display()))
}

// made 0600, and set so when it was there before
#[cfg(unix)]
fn file_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    file.write_all(bytes)?;
    file.sync_all()
}

#[cfg(not(unix))]
fn file_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn what_is_saved_is_a_file_only_its_user_reads() {
        let folder = std::env::temp_dir().join(format!("electron_pgweb_stored_{}", std::process::id()));
        let path = folder.join(PGWEB_STORED_FILE);
        assert!(read(&path).unwrap().is_empty());
        write(&path, "connections", json!([{"dsn": "postgresql://u:p@h/db"}])).unwrap();
        write(&path, "sql_history", json!({"h:5432/db": [{"sql": "select 1"}]})).unwrap();
        let map = read(&path).unwrap();
        assert_eq!(map["connections"][0]["dsn"], "postgresql://u:p@h/db");
        assert_eq!(map["sql_history"]["h:5432/db"][0]["sql"], "select 1");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
            assert_eq!(std::fs::metadata(path.parent().unwrap()).unwrap().permissions().mode() & 0o777, 0o700);
        }
        write(&path, "connections", Value::Null).unwrap();
        assert!(!read(&path).unwrap().contains_key("connections"));
        assert!(write(&path, "theme", json!("dark")).unwrap_err().contains("'key' is one of"));
        assert!(write(&path, "sql_history", json!("x".repeat(PGWEB_STORED_BYTES_MAX))).unwrap_err().contains("bytes"));
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
