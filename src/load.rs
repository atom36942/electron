// Loads the settings declared in `config.rs`: reads and checks them, and the files they point to.

use std::collections::BTreeMap;

use crate::config::Config;
use crate::constant::{API_METHOD, ENV_FILE, ENV_KEY_PREFIX, POSTGRES_COLUMN_BASE, POSTGRES_DATATYPE, POSTGRES_NAME_LENGTH_MAX, ROOT_USER_PASSWORD_LENGTH_MIN, TOKEN_SECRET_KEY_LENGTH_MIN};
use crate::middleware::{Api, Entry};
use crate::postgres::Table;

const KEY_POSTGRES_URL: &str = "config_postgres_url";
const KEY_TOKEN_SECRET_KEY: &str = "config_token_secret_key";
const KEY_ROOT_USER_PASSWORD: &str = "config_root_user_password";
const KEY_IS_READ_ONLY: &str = "config_is_read_only";
const KEY_POSTGRES_SCHEMA_PATH: &str = "config_postgres_schema_path";
const KEY_IS_PGWEB: &str = "config_is_pgweb";
const KEY_API_PATH: &str = "config_api_path";
const KEYS: [&str; 7] = [KEY_POSTGRES_URL, KEY_TOKEN_SECRET_KEY, KEY_ROOT_USER_PASSWORD, KEY_IS_READ_ONLY, KEY_POSTGRES_SCHEMA_PATH, KEY_IS_PGWEB, KEY_API_PATH];

// One source, never both: the `.env` file in the folder Electron is started from; only when that
// file does not exist, the process environment (how a host such as Azure passes settings).
pub enum Source {
    File,
    Environment,
}

// What startup gets: the settings, and what they point to.
pub struct Loaded {
    pub config: Config,
    pub source: Source,
    pub postgres_schema: Vec<Table>,
    pub api: Api,
}

// `route_keys`: the key of every route the server has ("GET /health"), to compare with `api.json`.
pub fn read(route_keys: &[String]) -> Result<Loaded, Vec<String>> {
    let (pairs, source) = match std::fs::read_to_string(ENV_FILE) {
        Ok(text) => (file_pairs(&text)?, Source::File),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (environment_pairs(), Source::Environment),
        Err(error) => return Err(vec![format!("{ENV_FILE} cannot be read: {error}")]),
    };
    let config = check(pairs)?;
    let postgres_schema = schema_read(&config.config_postgres_schema_path)?;
    let api = api_read(&config.config_api_path, route_keys)?;
    Ok(Loaded { config, source, postgres_schema, api })
}

// Blank lines and lines starting with `#` are skipped. The value is everything after the first
// `=`, taken as written.
fn file_pairs(text: &str) -> Result<Vec<(String, String)>, Vec<String>> {
    let mut pairs = Vec::new();
    let mut errors = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let number = index + 1;
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        match line.split_once('=') {
            None => errors.push(format!("{ENV_FILE} line {number}: expected key=value")),
            Some((key, value)) => {
                let (key, value) = (key.trim(), value.trim());
                if value.starts_with('"') || value.starts_with('\'') {
                    errors.push(format!("{ENV_FILE} line {number}: write the value of '{key}' without quotes"));
                } else {
                    pairs.push((key.to_string(), value.to_string()));
                }
            }
        }
    }
    if errors.is_empty() { Ok(pairs) } else { Err(errors) }
}

fn environment_pairs() -> Vec<(String, String)> {
    std::env::vars_os()
        .filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)))
        .filter(|(key, _)| key.starts_with(ENV_KEY_PREFIX))
        .collect()
}

// The keys themselves.
fn check(pairs: Vec<(String, String)>) -> Result<Config, Vec<String>> {
    let mut errors = Vec::new();
    for (position, (key, _)) in pairs.iter().enumerate() {
        if !KEYS.contains(&key.as_str()) {
            errors.push(format!("unknown key '{key}': only {} are accepted", KEYS.join(", ")));
        } else if pairs[..position].iter().any(|(earlier, _)| earlier == key) {
            errors.push(format!("key '{key}' is set twice"));
        }
    }
    let value = |name: &str| pairs.iter().find(|(key, _)| key == name).map(|(_, value)| value.clone()).unwrap_or_default();
    for key in KEYS {
        if value(key).is_empty() {
            errors.push(format!("missing key '{key}'"));
        }
    }
    let postgres_url = value(KEY_POSTGRES_URL);
    if !postgres_url.is_empty() && !postgres_url.starts_with("postgres://") && !postgres_url.starts_with("postgresql://") {
        errors.push(format!("'{KEY_POSTGRES_URL}' must start with postgres:// or postgresql://"));
    }
    let token_secret_key = value(KEY_TOKEN_SECRET_KEY);
    let length = token_secret_key.chars().count();
    if length > 0 && length < TOKEN_SECRET_KEY_LENGTH_MIN {
        errors.push(format!("'{KEY_TOKEN_SECRET_KEY}' must be at least {TOKEN_SECRET_KEY_LENGTH_MIN} characters, got {length}"));
    }
    let root_user_password = value(KEY_ROOT_USER_PASSWORD);
    let length = root_user_password.chars().count();
    if length > 0 && length < ROOT_USER_PASSWORD_LENGTH_MIN {
        errors.push(format!("'{KEY_ROOT_USER_PASSWORD}' must be at least {ROOT_USER_PASSWORD_LENGTH_MIN} characters, got {length}"));
    }
    // true or false, nothing else; an empty value is already reported as missing.
    let mut flag = |key: &str| match value(key).as_str() {
        "true" => true,
        "false" | "" => false,
        other => {
            errors.push(format!("'{key}' must be true or false, got '{other}'"));
            false
        }
    };
    let is_read_only = flag(KEY_IS_READ_ONLY);
    let is_pgweb = flag(KEY_IS_PGWEB);
    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(Config {
        config_postgres_url: postgres_url,
        config_token_secret_key: token_secret_key,
        config_root_user_password: root_user_password,
        config_is_read_only: is_read_only,
        config_postgres_schema_path: value(KEY_POSTGRES_SCHEMA_PATH),
        config_is_pgweb: is_pgweb,
        config_api_path: value(KEY_API_PATH),
    })
}

fn schema_read(path: &str) -> Result<Vec<Table>, Vec<String>> {
    let text = std::fs::read_to_string(path).map_err(|error| vec![format!("'{KEY_POSTGRES_SCHEMA_PATH}': file '{path}' cannot be read: {error}")])?;
    let schema: Vec<Table> = serde_json::from_str(&text).map_err(|error| vec![format!("'{path}' is not a valid schema: {error}")])?;
    let errors = schema_check(&schema);
    if errors.is_empty() { Ok(schema) } else { Err(errors.into_iter().map(|error| format!("'{path}': {error}")).collect()) }
}

fn schema_check(schema: &[Table]) -> Vec<String> {
    let mut errors = Vec::new();
    for (position, table) in schema.iter().enumerate() {
        let table_name = &table.name;
        if !name_is_valid(table_name) {
            errors.push(format!("table name '{table_name}' must be lowercase letters, digits and _, starting with a letter, at most {POSTGRES_NAME_LENGTH_MAX} characters"));
        }
        if schema[..position].iter().any(|earlier| &earlier.name == table_name) {
            errors.push(format!("table '{table_name}' is listed twice"));
        }
        if table.column.is_empty() {
            errors.push(format!("table '{table_name}' has no column"));
        }
        for (position, column) in table.column.iter().enumerate() {
            let column_name = &column.name;
            if !name_is_valid(column_name) {
                errors.push(format!("table '{table_name}' column name '{column_name}' must be lowercase letters, digits and _, starting with a letter, at most {POSTGRES_NAME_LENGTH_MAX} characters"));
            }
            if POSTGRES_COLUMN_BASE.iter().any(|(base, _)| base == column_name) {
                errors.push(format!("table '{table_name}' column '{column_name}' is a base column: Electron adds it to every table"));
            }
            if table.column[..position].iter().any(|earlier| &earlier.name == column_name) {
                errors.push(format!("table '{table_name}' column '{column_name}' is listed twice"));
            }
            if !POSTGRES_DATATYPE.contains(&column.datatype.as_str()) {
                errors.push(format!("table '{table_name}' column '{column_name}' datatype '{}' must be one of {}", column.datatype, POSTGRES_DATATYPE.join(", ")));
            }
        }
    }
    errors
}

fn api_read(path: &str, route_keys: &[String]) -> Result<Api, Vec<String>> {
    let text = std::fs::read_to_string(path).map_err(|error| vec![format!("'{KEY_API_PATH}': file '{path}' cannot be read: {error}")])?;
    let entries: BTreeMap<String, serde_json::Value> = serde_json::from_str(&text).map_err(|error| vec![format!("'{path}' is not a valid api file: {error}")])?;
    let mut api = Api::new();
    let mut errors = Vec::new();
    // Each entry is read alone, so a wrong one is named by its route.
    for (key, value) in entries {
        match serde_json::from_value::<Entry>(value) {
            Ok(entry) => drop(api.insert(key, entry)),
            Err(error) => errors.push(format!("'{key}': {error}")),
        }
    }
    errors.extend(api_check(&api, route_keys));
    if errors.is_empty() { Ok(api) } else { Err(errors.into_iter().map(|error| format!("'{path}': {error}")).collect()) }
}

fn api_check(api: &Api, route_keys: &[String]) -> Vec<String> {
    let mut errors = Vec::new();
    for (key, entry) in api {
        let is_key_valid = key.split_once(' ').is_some_and(|(method, path)| API_METHOD.contains(&method) && path.starts_with('/'));
        if !is_key_valid {
            errors.push(format!("'{key}': a key is a method ({}), a space and a path starting with /", API_METHOD.join(", ")));
        }
        if entry.id == 0 {
            errors.push(format!("'{key}': id must be 1 or more"));
        }
        if let Some((earlier, _)) = api.iter().take_while(|(other, _)| *other != key).find(|(_, other)| other.id == entry.id) {
            errors.push(format!("'{key}': id {} is already used by '{earlier}'", entry.id));
        }
        if entry.rate_limit.is_some_and(|rate_limit| rate_limit.limit == 0 || rate_limit.window_sec == 0) {
            errors.push(format!("'{key}': rate_limit needs limit and window_sec of 1 or more"));
        }
    }
    // The closed loop: every route has an entry, and every entry has a route.
    for route_key in route_keys {
        if !api.contains_key(route_key) {
            errors.push(format!("route '{route_key}' has no entry"));
        }
    }
    for key in api.keys() {
        if !route_keys.contains(key) {
            errors.push(format!("entry '{key}' has no route"));
        }
    }
    errors
}

// A name goes into SQL as written, so only these characters are accepted.
fn name_is_valid(name: &str) -> bool {
    let mut characters = name.chars();
    let first_is_letter = characters.next().is_some_and(|first| first.is_ascii_lowercase());
    first_is_letter && name.len() <= POSTGRES_NAME_LENGTH_MAX && characters.all(|character| character.is_ascii_lowercase() || character.is_ascii_digit() || character == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "# electron\nconfig_postgres_url=postgres://localhost/electron_agent?sslmode=disable\n\nconfig_token_secret_key=0123456789abcdef0123456789abcdef\nconfig_root_user_password=password-1\nconfig_is_read_only=false\nconfig_postgres_schema_path=schema.json\nconfig_is_pgweb=true\nconfig_api_path=api.json\n";

    fn keys(text: &str) -> Result<Config, Vec<String>> {
        check(file_pairs(text)?)
    }

    fn errors(text: &str) -> Vec<String> {
        keys(text).err().expect("the settings are refused")
    }

    fn schema(text: &str) -> Vec<String> {
        schema_check(&serde_json::from_str::<Vec<Table>>(text).unwrap())
    }

    // Every key is declared in config.rs, as a field with exactly the key's name.
    #[test]
    fn every_key_is_declared_in_config() {
        let declared = include_str!("config.rs");
        for key in KEYS {
            assert!(declared.contains(&format!("    pub {key}: ")), "config.rs has no field {key}");
        }
    }

    #[test]
    fn seven_keys_are_read() {
        let config = keys(GOOD).ok().expect("the settings are accepted");
        assert_eq!(config.config_postgres_url, "postgres://localhost/electron_agent?sslmode=disable");
        assert_eq!(config.config_token_secret_key, "0123456789abcdef0123456789abcdef");
        assert_eq!(config.config_root_user_password, "password-1");
        assert!(!config.config_is_read_only);
        assert_eq!(config.config_postgres_schema_path, "schema.json");
        assert!(config.config_is_pgweb);
        assert_eq!(config.config_api_path, "api.json");
    }

    #[test]
    fn read_only_true_is_read() {
        assert!(keys(&GOOD.replace("config_is_read_only=false", "config_is_read_only=true")).ok().expect("the settings are accepted").config_is_read_only);
    }

    #[test]
    fn read_only_other_value_stops() {
        assert_eq!(errors(&GOOD.replace("config_is_read_only=false", "config_is_read_only=yes")), ["'config_is_read_only' must be true or false, got 'yes'"]);
    }

    #[test]
    fn no_key_names_every_missing_key() {
        assert_eq!(errors(""), KEYS.map(|key| format!("missing key '{key}'")));
    }

    #[test]
    fn empty_value_is_missing() {
        assert_eq!(errors(&GOOD.replace("config_is_read_only=false", "config_is_read_only=")), ["missing key 'config_is_read_only'"]);
    }

    #[test]
    fn unknown_key_stops() {
        let found = errors(&format!("{GOOD}config_port=9000\n"));
        assert_eq!(found.len(), 1);
        assert!(found[0].starts_with("unknown key 'config_port'"));
    }

    #[test]
    fn key_set_twice_stops() {
        assert_eq!(errors(&format!("{GOOD}config_is_read_only=true\n")), ["key 'config_is_read_only' is set twice"]);
    }

    #[test]
    fn line_without_equals_stops() {
        assert_eq!(errors(&format!("{GOOD}hello\n")), [".env line 10: expected key=value"]);
    }

    #[test]
    fn quoted_value_stops() {
        assert_eq!(errors(&GOOD.replace("=password-1", "=\"password-1\"")), [".env line 5: write the value of 'config_root_user_password' without quotes"]);
    }

    #[test]
    fn wrong_values_are_all_reported() {
        let text = GOOD.replace("postgres://localhost/electron_agent?sslmode=disable", "mysql://localhost/x").replace("0123456789abcdef0123456789abcdef", "short").replace("password-1", "abc");
        assert_eq!(errors(&text), [
            "'config_postgres_url' must start with postgres:// or postgresql://",
            "'config_token_secret_key' must be at least 32 characters, got 5",
            "'config_root_user_password' must be at least 8 characters, got 3",
        ]);
    }

    fn api(text: &str, route_keys: &[&str]) -> Vec<String> {
        let entries: BTreeMap<String, Entry> = serde_json::from_str(text).unwrap();
        api_check(&entries, &route_keys.iter().map(|key| key.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn api_that_matches_the_routes_passes() {
        let text = r#"{"GET /": {"id": 1, "is_active": true, "rate_limit": null}, "POST /a/{name}": {"id": 2, "is_active": false, "rate_limit": {"limit": 5, "window_sec": 60}}}"#;
        assert!(api(text, &["GET /", "POST /a/{name}"]).is_empty());
    }

    #[test]
    fn api_problems_are_all_reported() {
        let text = r#"{
            "GET /a": {"id": 1, "is_active": true, "rate_limit": null},
            "GET /b": {"id": 1, "is_active": true, "rate_limit": {"limit": 0, "window_sec": 60}},
            "FETCH /c": {"id": 0, "is_active": true, "rate_limit": null}
        }"#;
        assert_eq!(api(text, &["GET /a", "GET /b", "GET /d"]), [
            "'FETCH /c': a key is a method (GET, POST, PUT, PATCH, DELETE), a space and a path starting with /",
            "'FETCH /c': id must be 1 or more",
            "'GET /b': id 1 is already used by 'GET /a'",
            "'GET /b': rate_limit needs limit and window_sec of 1 or more",
            "route 'GET /d' has no entry",
            "entry 'FETCH /c' has no route",
        ]);
    }

    // The api.json of this repo matches the routes of this build.
    #[test]
    fn the_repo_api_file_matches_the_routes() {
        assert!(api(include_str!("../api.json"), &crate::router::keys().iter().map(String::as_str).collect::<Vec<_>>()).is_empty());
    }

    #[test]
    fn good_schema_passes() {
        assert!(schema(r#"[{"name": "jobseeker", "column": [{"name": "name", "datatype": "text", "null": false}]}]"#).is_empty());
    }

    #[test]
    fn schema_key_missing_or_unknown_stops() {
        assert!(serde_json::from_str::<Vec<Table>>(r#"[{"name": "a", "column": [{"name": "b", "datatype": "text"}]}]"#).unwrap_err().to_string().contains("missing field `null`"));
        assert!(serde_json::from_str::<Vec<Table>>(r#"[{"name": "a", "column": [], "index": []}]"#).unwrap_err().to_string().contains("unknown field `index`"));
    }

    #[test]
    fn schema_problems_are_all_reported() {
        let text = r#"[
            {"name": "Job", "column": []},
            {"name": "a", "column": [{"name": "id", "datatype": "bigint", "null": false}, {"name": "x", "datatype": "varchar", "null": true}, {"name": "x", "datatype": "text", "null": true}]},
            {"name": "a", "column": [{"name": "y; drop", "datatype": "text", "null": true}]}
        ]"#;
        let errors = schema(text);
        assert_eq!(errors.len(), 7, "{errors:#?}");
        assert!(errors[0].starts_with("table name 'Job' must be"));
        assert_eq!(errors[1], "table 'Job' has no column");
        assert_eq!(errors[2], "table 'a' column 'id' is a base column: Electron adds it to every table");
        assert!(errors[3].starts_with("table 'a' column 'x' datatype 'varchar' must be one of"));
        assert_eq!(errors[4], "table 'a' column 'x' is listed twice");
        assert_eq!(errors[5], "table 'a' is listed twice");
        assert!(errors[6].starts_with("table 'a' column name 'y; drop' must be"));
    }
}
