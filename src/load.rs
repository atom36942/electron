// Loads the settings declared in `config.rs` and the tunable constants a deployer set (`constant.rs`,
// TUNABLE), and the project's three files beside them: `schema.json`, `meta.json` and `api.json`
// (with each route's `access`), each laid on Electron's own (`core`) before it is read and checked.

use crate::config::Config;
use crate::constant::{Tunable, Tuned, ACCESS_FILE, ACCESS_KEY, CACHE_TTL_SEC_MAX, API_FILE, API_METHOD, ENV_APP_KEY_PREFIX, ENV_CONSTANT_KEY_PREFIX, ENV_FILE, ENV_KEY_PREFIX, META_FILE, ROOT_USER_PASSWORD_LENGTH_MIN, ROOT_USER_ROLE, ROUTE_FOLDER, SCHEMA_FILE, SIGNUP_ROLE_NONE, STATIC_FOLDER, TOKEN_SECRET_KEY_LENGTH_MIN, TUNABLE};
use crate::router::middleware::{Api, Entry, UserCheckMode};
use crate::postgres::schema::{self, Schema};

pub const KEY_POSTGRES_URL: &str = "config_postgres_url";
pub const KEY_TOKEN_SECRET_KEY: &str = "config_token_secret_key";
pub const KEY_ROOT_USER_PASSWORD: &str = "config_root_user_password";
pub const KEY_IS_READ_ONLY: &str = "config_is_read_only";
pub const KEY_SIGNUP_ROLE: &str = "config_signup_role";
pub const KEY_IS_BEHIND_PROXY: &str = "config_is_behind_proxy";
pub const KEY_CORS_ORIGIN: &str = "config_cors_origin";
pub const KEY_ROOT_PAGE: &str = "config_root_page";
pub const KEYS: [&str; 8] = [KEY_POSTGRES_URL, KEY_TOKEN_SECRET_KEY, KEY_ROOT_USER_PASSWORD, KEY_IS_READ_ONLY, KEY_SIGNUP_ROLE, KEY_IS_BEHIND_PROXY, KEY_CORS_ORIGIN, KEY_ROOT_PAGE];

// One source, never both: the `.env` file in the folder Electron is started from; only when that
// file does not exist, the process environment (how a host such as Azure passes settings).
pub enum Source {
    File,
    Environment,
}

// What the program declared (`project.rs`): the settings of its own, and the names of its routes
// in code. The files-only program declares none. And the names of Electron's own functions
// (`router/mod.rs`), which its own entries name the same way.
pub struct Declared<'a> {
    pub setting: &'a [String],
    pub code: &'a [String],
    pub electron: &'a [String],
}

// What startup gets: the settings, and the three files beside them.
pub struct Loaded {
    pub config: Config,
    // the project's own settings (`app_...`), each declared by its program and written
    pub setting: std::collections::HashMap<String, String>,
    // every tunable constant: as set, or its default
    pub tuned: Tuned,
    // the ones set to another value than their default, each as a line for the start to print
    pub tuned_changed: Vec<String>,
    pub source: Source,
    pub folder: Folder,
    pub postgres_schema: Schema,
    pub api: Api,
    // the `access` of the routes that take one, by route
    pub access: crate::function::access::Access,
    // `meta.json` whole, its labels laid on Electron's (`core::meta`): what /info sends as `meta`
    pub meta: serde_json::Map<String, serde_json::Value>,
    // every route, Electron's and the project's own, as its entry writes it
    pub route: Vec<crate::function::route::Written>,
    // the roles of `config_signup_role`; empty: no signup
    pub signup_role: Vec<i16>,
}

pub fn read(declared: &Declared) -> Result<Loaded, Vec<String>> {
    let folder = folder()?;
    // the file of earlier versions: its rules are now the entries' `access`, and a folder holding
    // it would have them read nowhere
    if matches!(folder, Folder::Project) && std::path::Path::new(ACCESS_FILE).exists() {
        return Err(vec![format!("this folder holds {ACCESS_FILE}, which is no longer read: access moved into {API_FILE}, as the key \"{ACCESS_KEY}\" of each route's entry; run 'electron {}' to move it (see 'electron guide access')", crate::constant::COMMAND_MIGRATE)]);
    }
    let (pairs, source) = match std::fs::read_to_string(ENV_FILE) {
        Ok(text) => (file_pairs(&text)?, Source::File),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (environment_pairs(), Source::Environment),
        Err(error) => return Err(vec![format!("{ENV_FILE} cannot be read: {error}")]),
    };
    let Checked { config, setting, signup_role, tuned, tuned_changed } = check(pairs, declared.setting)?;
    // the three files: the folder's, or in Electron's repo the empty project's (its own are packed)
    let text = |path: &str, empty: &str| match folder {
        Folder::Project => file_text(path),
        Folder::Electron => Ok(empty.to_string()),
    };
    let postgres_schema = crate::core::schema(&text(SCHEMA_FILE, crate::core::EMPTY_SCHEMA)?).and_then(|whole| schema::read(&whole)).map_err(|errors| named(SCHEMA_FILE, errors))?;
    let meta = crate::core::meta(&text(META_FILE, crate::core::EMPTY_META)?, &postgres_schema).map_err(|errors| named(META_FILE, errors))?;
    let (api, route, reach) = api_read(&text(API_FILE, crate::core::EMPTY_API)?, declared.electron, declared.code).map_err(|errors| named(API_FILE, errors))?;
    if matches!(folder, Folder::Project) {
        let unused = crate::function::statement::unused(std::path::Path::new(ROUTE_FOLDER), &route);
        if !unused.is_empty() {
            return Err(unused);
        }
    }
    let access = crate::function::access::parse(&serde_json::Value::Object(reach).to_string(), &postgres_schema).map_err(|errors| named(API_FILE, errors))?;
    Ok(Loaded { config, setting, tuned, tuned_changed, source, folder, postgres_schema, meta, api, access, route, signup_role })
}

// What the folder a start is in holds (AGENTS.md, Layout). The root of Electron's own repo is laid
// out as a project's folder, but its three files, `sql` and `static` are Electron's, already packed in
// the program: a start there runs as the empty project, laying nothing of the folder on Electron's
// (laid on themselves, every table and route would be refused as written twice).
#[derive(Clone, Copy)]
pub enum Folder {
    Project,
    Electron,
}

// The root of Electron's repo is known by its files: one of them byte for byte a packed one (no
// project's file is). Then every one must be, and nothing else be in `sql` and `static`: a file
// changed there is a change of Electron, packed only by building the program again; a project is a
// folder of its own.
fn folder() -> Result<Folder, Vec<String>> {
    let packed = crate::core::packed();
    let is_packed = |path: &str, text: &str| std::fs::read(path).is_ok_and(|bytes| bytes == text.as_bytes());
    if !packed.iter().any(|(path, text)| is_packed(path, text)) {
        return Ok(Folder::Project);
    }
    let mut differ: Vec<String> = packed.iter().filter(|(path, text)| !is_packed(path, text)).map(|(path, _)| path.clone()).collect();
    for inside in [ROUTE_FOLDER, STATIC_FOLDER] {
        let Ok(entries) = std::fs::read_dir(inside) else { continue };
        let mut more: Vec<String> = entries.filter_map(Result::ok).filter_map(|entry| entry.file_name().into_string().ok()).filter(|name| !name.starts_with('.')).map(|name| format!("{inside}/{name}")).filter(|path| !packed.iter().any(|(known, _)| known == path)).collect();
        more.sort();
        differ.extend(more);
    }
    if differ.is_empty() {
        return Ok(Folder::Electron);
    }
    Err(vec![format!("this folder holds Electron's own files (the root of its repo), but not all as this program packed them (changed, or not packed: {}). Electron's own files are changed only to change Electron, and building the program packs them (cargo run --release); a project is a folder of its own, holding only what is its own (see 'electron guide start')", differ.join(", "))])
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
        .filter(|(key, _)| key.starts_with(ENV_KEY_PREFIX) || key.starts_with(ENV_CONSTANT_KEY_PREFIX) || key.starts_with(ENV_APP_KEY_PREFIX))
        .collect()
}

// What the keys hold, once every one is checked.
struct Checked {
    config: Config,
    setting: std::collections::HashMap<String, String>,
    signup_role: Vec<i16>,
    tuned: Tuned,
    tuned_changed: Vec<String>,
}

// The keys themselves: the eight settings, all mandatory, the tunable constants, all optional,
// and the project's own settings (`declared`), each mandatory and no other accepted.
fn check(pairs: Vec<(String, String)>, declared: &[String]) -> Result<Checked, Vec<String>> {
    let mut errors = Vec::new();
    let tunable: Vec<String> = TUNABLE.iter().map(Tunable::key).collect();
    for (position, (key, _)) in pairs.iter().enumerate() {
        if tunable.contains(key) || KEYS.contains(&key.as_str()) || declared.contains(key) {
            if pairs[..position].iter().any(|(earlier, _)| earlier == key) {
                errors.push(format!("key '{key}' is set twice"));
            }
        } else if key.starts_with(ENV_CONSTANT_KEY_PREFIX) {
            errors.push(format!("unknown key '{key}': the constants that may be set are {}", tunable.join(", ")));
        } else if key.starts_with(ENV_APP_KEY_PREFIX) {
            let known = if declared.is_empty() { "it declares none: a project with settings of its own is started by its own program (see 'electron guide code')".to_string() } else { format!("it declares {}", declared.join(", ")) };
            errors.push(format!("unknown key '{key}': a setting of the project's own is accepted only when its program declares it (.setting(\"{key}\")), and {known}"));
        } else {
            errors.push(format!("unknown key '{key}': only {} are accepted, and the optional {ENV_CONSTANT_KEY_PREFIX} keys", KEYS.join(", ")));
        }
    }
    let value = |name: &str| pairs.iter().find(|(key, _)| key == name).map(|(_, value)| value.clone()).unwrap_or_default();
    for key in KEYS.iter().copied().chain(declared.iter().map(String::as_str)) {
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
    let is_behind_proxy = flag(KEY_IS_BEHIND_PROXY);
    // the roles anyone may sign up as; never the root user's role
    let signup_role_text = value(KEY_SIGNUP_ROLE);
    let mut signup_role: Vec<i16> = Vec::new();
    if !signup_role_text.is_empty() && signup_role_text != SIGNUP_ROLE_NONE {
        for part in signup_role_text.split(',') {
            match part.trim().parse::<i16>() {
                Ok(role) if role > ROOT_USER_ROLE && !signup_role.contains(&role) => signup_role.push(role),
                _ => {
                    errors.push(format!("'{KEY_SIGNUP_ROLE}' must be {SIGNUP_ROLE_NONE}, or roles of {} or more separated by commas (2 or 2,3), each once; got '{signup_role_text}'", ROOT_USER_ROLE + 1));
                    break;
                }
            }
        }
    }
    // which pages on another address may call from a browser
    let cors_origin = value(KEY_CORS_ORIGIN);
    if !cors_origin.is_empty() {
        if let Err(error) = crate::router::middleware::Cors::read(&cors_origin) {
            errors.push(format!("'{KEY_CORS_ORIGIN}' {error}; got '{cors_origin}'"));
        }
    }
    // what `/` answers: "ok", or a page; which pages there are is known once the project's are read (`main`)
    let root_page = value(KEY_ROOT_PAGE);
    // a tunable not written keeps its default; one written is a whole number within its range
    let (mut values, mut tuned_changed) = (Vec::new(), Vec::new());
    for (constant, key) in TUNABLE.iter().zip(&tunable) {
        let Tunable { default, min, max, unit, .. } = *constant;
        let value = match pairs.iter().find(|(written, _)| written == key) {
            None => default,
            Some((_, text)) => text.parse::<u64>().ok().filter(|value| (min..=max).contains(value)).unwrap_or_else(|| {
                errors.push(format!("'{key}' must be a whole number from {min} to {max} ({unit}), got '{text}'"));
                default
            }),
        };
        if value != default {
            tuned_changed.push(format!("{key}={value} ({unit}; default {default})"));
        }
        values.push(value);
    }
    let tuned = Tuned::new(&values);
    if tuned.read_limit_default > tuned.read_limit_max {
        errors.push(format!("'{ENV_CONSTANT_KEY_PREFIX}read_limit_default' ({}) must not be more than '{ENV_CONSTANT_KEY_PREFIX}read_limit_max' ({})", tuned.read_limit_default, tuned.read_limit_max));
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    Ok(Checked { config: Config {
        config_postgres_url: postgres_url,
        config_token_secret_key: token_secret_key,
        config_root_user_password: root_user_password,
        config_is_read_only: is_read_only,
        config_signup_role: signup_role_text,
        config_is_behind_proxy: is_behind_proxy,
        config_cors_origin: cors_origin,
        config_root_page: root_page,
    }, setting: declared.iter().map(|key| (key.clone(), value(key))).collect(), signup_role, tuned, tuned_changed })
}

// A JSON key that may be null must still be written: without this, a missing key would read as null.
pub fn written<'de, D: serde::Deserializer<'de>, T: serde::Deserialize<'de>>(deserializer: D) -> Result<Option<T>, D::Error> {
    <Option<T> as serde::Deserialize>::deserialize(deserializer)
}

// One of the project's three files, as text.
fn file_text(path: &str) -> Result<String, Vec<String>> {
    std::fs::read_to_string(path).map_err(|error| vec![format!("'{path}' cannot be read: {error}")])
}

// Every problem of a file says which file.
fn named(path: &str, errors: Vec<String>) -> Vec<String> {
    errors.into_iter().map(|error| format!("'{path}': {error}")).collect()
}

// Whether one address could be answered by both: a route of Electron's and a key of the project's,
// each with fixed parts and parts to fill in (`{table}`, `{id}`).
fn answers(route: &str, key: &str) -> bool {
    let (Some((method, pattern)), Some((key_method, path))) = (route.split_once(' '), key.split_once(' ')) else { return false };
    let (pattern, path): (Vec<&str>, Vec<&str>) = (pattern.split('/').collect(), path.split('/').collect());
    method == key_method && pattern.len() == path.len() && pattern.iter().zip(&path).all(|(part, given)| part.starts_with('{') || given.starts_with('{') || part == given)
}

// `api.json`, laid on Electron's own. Every entry is a route, read and checked the same way: its
// work a statement or a function registered by name, Electron's own (`electron`) or the
// project's (`code`: the names its program registered), and its input what a caller may send. A
// key of Electron's file is its route; any other is a route of the project's own. The routes are
// answered in the order of the file, Electron's first. Every entry writes `access`: an object on
// exactly the routes that reach tables through it (`access::ROUTE`), taken out of the entry and
// answered apart by route, for `access::parse`; `null` on every other route.
pub fn api_read(project: &str, electron: &[String], code: &[String]) -> Result<(Api, Vec<crate::function::route::Written>, crate::function::access::Reach), Vec<String>> {
    let whole = crate::core::api(project)?;
    let entries: serde_json::Map<String, serde_json::Value> = serde_json::from_str(&whole).map_err(|error| vec![format!("not a valid api file: {error}")])?;
    let core_keys = crate::core::api_keys();
    let mut api = Api::new();
    let mut route = Vec::new();
    let mut reach = crate::function::access::Reach::new();
    let mut errors = Vec::new();
    // Each entry is read alone, so a wrong one is named by its route.
    for (key, mut value) in entries {
        let is_own = !core_keys.contains(&key);
        // an address that one of Electron's routes already answers (`/my/object-read/task`
        // is `/my/object-read/{table}`) would take that route's place for it, past its `access`
        if let Some(taken) = core_keys.iter().filter(|_| is_own).find(|route| answers(route, &key)) {
            errors.push(format!("'{key}': Electron's route '{taken}' answers this path: a route of the project's own needs a path of its own"));
            continue;
        }
        match (value.as_object_mut().and_then(|entry| entry.remove(ACCESS_KEY)), crate::function::access::route(&key).is_some()) {
            (Some(serde_json::Value::Null), true) => errors.push(format!("'{key}': '{ACCESS_KEY}' is an object on this route, the tables it reaches: {{}} for none (see 'electron guide access')")),
            (Some(rule), true) => drop(reach.insert(key.clone(), rule)),
            (None, true) => errors.push(format!("'{key}': missing field `{ACCESS_KEY}`, the tables the route reaches (see 'electron guide access')")),
            (None, false) => errors.push(format!("'{key}': missing field `{ACCESS_KEY}`: write \"{ACCESS_KEY}\": null (a route of the project's own reaches tables through its statement or code; see 'electron guide access')")),
            (Some(serde_json::Value::Null), false) => {}
            (Some(_), false) if is_own => errors.push(format!("'{key}': '{ACCESS_KEY}' is null on a route of the project's own: its statement or code decides what it reaches (see 'electron guide access')")),
            (Some(_), false) => errors.push(format!("'{key}': '{ACCESS_KEY}' is null here: it is an object only on a route that reaches tables through it (see 'electron guide access')")),
        }
        match serde_json::from_value::<Entry>(value).map(|entry| crate::function::route::written(&key, entry, !is_own)) {
            Ok(Ok(written)) => {
                api.insert(key, written.entry.clone());
                route.push(written);
            }
            Ok(Err(problems)) => errors.extend(problems),
            Err(error) if is_own => errors.push(format!("'{key}': is not a route of Electron's, so it is the project's own, with every key of an entry written: {error}")),
            Err(error) => errors.push(format!("'{key}': {error}")),
        }
    }
    errors.extend(crate::function::route::together(&route, electron, code, &crate::core::statement_names()));
    errors.extend(api_check(&api));
    if errors.is_empty() { Ok((api, route, reach)) } else { Err(errors) }
}

// What holds for an entry whatever its route does: its key, its id, and that the keys the
// middleware reads agree with each other.
fn api_check(api: &Api) -> Vec<String> {
    let mut errors = Vec::new();
    for (key, entry) in api {
        let is_key_valid = key.split_once(' ').is_some_and(|(method, path)| API_METHOD.contains(&method) && path.starts_with('/'));
        if !is_key_valid {
            errors.push(format!("'{key}': a key is a method ({}), a space and a path starting with /", API_METHOD.join(", ")));
        }
        if entry.id == 0 || i16::try_from(entry.id).is_err() {
            errors.push(format!("'{key}': id must be 1 to {}", i16::MAX));
        }
        if let Some((earlier, _)) = api.iter().take_while(|(other, _)| *other != key).find(|(_, other)| other.id == entry.id) {
            errors.push(format!("'{key}': id {} is already used by '{earlier}'", entry.id));
        }
        // the token keys must agree with each other
        if entry.role.as_ref().is_some_and(Vec::is_empty) {
            errors.push(format!("'{key}': role must be null or a list of at least one role"));
        }
        if !entry.is_token && (entry.role.is_some() || entry.is_permission || entry.user_check_mode.is_some()) {
            errors.push(format!("'{key}': is_token is false, so role and user_check_mode must be null and is_permission false"));
        }
        if entry.is_token && entry.user_check_mode.is_none() {
            errors.push(format!("'{key}': is_token is true, so user_check_mode must be token or postgres"));
        }
        if let Some(cache) = entry.cache {
            let (method, path) = key.split_once(' ').unwrap_or_default();
            if method != "GET" {
                errors.push(format!("'{key}': cache is only for a GET route"));
            }
            if cache.ttl_sec == 0 || cache.ttl_sec > CACHE_TTL_SEC_MAX {
                errors.push(format!("'{key}': cache ttl_sec must be 1 to {CACHE_TTL_SEC_MAX}"));
            }
            if cache.is_per_user && !entry.is_token {
                errors.push(format!("'{key}': cache is_per_user is true, so is_token must be true (without a token there is no user)"));
            }
            if !cache.is_per_user && path.starts_with("/my/") {
                errors.push(format!("'{key}': a /my route answers the caller's own data, so cache is_per_user must be true"));
            }
        }
        if entry.is_permission && entry.user_check_mode == Some(UserCheckMode::Token) {
            errors.push(format!("'{key}': is_permission is true, so user_check_mode must be postgres (a permission taken away must stop at once)"));
        }
        if entry.rate_limit.is_some_and(|rate_limit| rate_limit.limit == 0 || rate_limit.window_sec == 0) {
            errors.push(format!("'{key}': rate_limit needs limit and window_sec of 1 or more"));
        }
    }
    errors
}

// The routes of the empty project's api.json laid on Electron's: what the tests of the other files read.
#[cfg(test)]
pub fn repo_routes() -> Vec<crate::function::route::Written> {
    api_read(crate::core::EMPTY_API, &crate::router::electron_names(), &[]).expect("the empty project's api.json is accepted").1
}

// A `.env` text read and checked as a start reads it, with no setting of a program's own: for the
// tests of what `electron new` writes.
#[cfg(test)]
pub fn settings_checked(text: &str) -> Result<Config, Vec<String>> {
    check(file_pairs(text)?, &[]).map(|checked| checked.config)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    const GOOD: &str = "# electron\nconfig_postgres_url=postgres://localhost/electron_agent?sslmode=disable\n\nconfig_token_secret_key=0123456789abcdef0123456789abcdef\nconfig_root_user_password=password-1\nconfig_is_read_only=false\nconfig_signup_role=2,3\nconfig_is_behind_proxy=false\nconfig_cors_origin=none\nconfig_root_page=none\n";

    fn keys(text: &str) -> Result<Config, Vec<String>> {
        check(file_pairs(text)?, &[]).map(|checked| checked.config)
    }

    fn signup_role(value: &str) -> Result<Vec<i16>, Vec<String>> {
        check(file_pairs(&GOOD.replace("config_signup_role=2,3", &format!("config_signup_role={value}")))?, &[]).map(|checked| checked.signup_role)
    }

    fn errors(text: &str) -> Vec<String> {
        keys(text).err().expect("the settings are refused")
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
    fn every_key_is_read() {
        let config = keys(GOOD).expect("the settings are accepted");
        assert_eq!(config.config_postgres_url, "postgres://localhost/electron_agent?sslmode=disable");
        assert_eq!(config.config_token_secret_key, "0123456789abcdef0123456789abcdef");
        assert_eq!(config.config_root_user_password, "password-1");
        assert!(!config.config_is_read_only);
        assert_eq!(config.config_signup_role, "2,3");
        assert!(!config.config_is_behind_proxy);
        assert_eq!(config.config_cors_origin, "none");
        assert_eq!(config.config_root_page, "none");
    }

    #[test]
    fn cors_origins_are_none_any_or_a_list_of_origins() {
        use crate::router::middleware::Cors;
        assert_eq!(Cors::read("none"), Ok(Cors::None));
        assert_eq!(Cors::read("*"), Ok(Cors::Any));
        assert_eq!(Cors::read("https://app.example.com, http://localhost:5173"), Ok(Cors::Only(vec!["https://app.example.com".to_string(), "http://localhost:5173".to_string()])));
        for wrong in ["app.example.com", "https://app.example.com/", "https://app.example.com/page", "https://a.example.com,https://a.example.com", "https://a.example.com,*", "https://", "ftp://a.example.com", "https://a b.example.com", ""] {
            assert!(Cors::read(wrong).is_err(), "{wrong}");
        }
        let text = GOOD.replace("config_cors_origin=none", "config_cors_origin=app.example.com");
        assert_eq!(keys(&text).err().unwrap(), ["'config_cors_origin' must be none, *, or origins separated by commas, each http:// or https:// with its host and no path, each once (https://app.example.com); got 'app.example.com'"]);
    }

    #[test]
    fn signup_roles_are_read_and_never_the_root_role() {
        assert_eq!(signup_role("2,3"), Ok(vec![2, 3]));
        assert_eq!(signup_role("5"), Ok(vec![5]));
        assert_eq!(signup_role("none"), Ok(vec![]));
        for wrong in ["1", "2,1", "2,2", "two", "2,"] {
            assert!(signup_role(wrong).unwrap_err()[0].starts_with("'config_signup_role' must be none, or roles of 2 or more"), "{wrong}");
        }
    }

    #[test]
    fn read_only_true_is_read() {
        assert!(keys(&GOOD.replace("config_is_read_only=false", "config_is_read_only=true")).expect("the settings are accepted").config_is_read_only);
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

    fn tuned(lines: &str) -> Result<(Tuned, Vec<String>), Vec<String>> {
        check(file_pairs(&format!("{GOOD}{lines}"))?, &[]).map(|checked| (checked.tuned, checked.tuned_changed))
    }

    // A tunable constant not written is its default; one written is taken, and said at the start.
    #[test]
    fn a_constant_written_is_taken_and_the_others_keep_their_default() {
        let (unset, changed) = tuned("").expect("the settings are accepted");
        assert_eq!((unset.log_retention_day, unset.read_limit_default, unset.static_mb_max, changed.len()), (30, 100, 64, 0));
        let (set, changed) = tuned("constant_log_retention_day=90\nconstant_read_limit_max=1000\nconstant_static_mb_max=512\n").expect("the settings are accepted");
        assert_eq!((set.log_retention_day, set.read_limit_default, set.read_limit_max, set.static_mb_max, set.access_token_expire_sec), (90, 100, 1000, 512, 3600));
        // one written with its default is not a change
        assert_eq!(changed, ["constant_log_retention_day=90 (days; default 30)", "constant_static_mb_max=512 (MB; default 64)"]);
    }

    #[test]
    fn a_constant_out_of_its_range_or_unknown_stops() {
        let refused = |lines: &str| tuned(lines).err().expect("the settings are refused");
        assert_eq!(refused("constant_log_retention_day=0\n"), ["'constant_log_retention_day' must be a whole number from 1 to 3650 (days), got '0'"]);
        assert_eq!(refused("constant_access_token_expire_sec=86401\n"), ["'constant_access_token_expire_sec' must be a whole number from 300 to 86400 (seconds), got '86401'"]);
        assert_eq!(refused("constant_export_row_max=many\n"), ["'constant_export_row_max' must be a whole number from 1 to 10000000 (rows), got 'many'"]);
        assert_eq!(refused("constant_object_buffer_flush_sec=1.5\n"), ["'constant_object_buffer_flush_sec' must be a whole number from 1 to 60 (seconds), got '1.5'"]);
        assert_eq!(refused("constant_postgres_pool_size_max=16\n"), ["'constant_postgres_pool_size_max' must be a whole number from 32 to 512 (connections), got '16'"]);
        assert_eq!(refused("constant_static_mb_max=\n"), ["'constant_static_mb_max' must be a whole number from 1 to 512 (MB), got ''"]);
        assert_eq!(refused("constant_request_timeout_sec=10\n"), ["unknown key 'constant_request_timeout_sec': the constants that may be set are constant_log_retention_day, constant_access_token_expire_sec, constant_refresh_token_expire_sec, constant_read_limit_default, constant_read_limit_max, constant_export_row_max, constant_object_buffer_flush_sec, constant_static_mb_max, constant_postgres_pool_size_max, constant_route_file_mb_max"]);
        assert_eq!(refused("constant_read_limit_max=50\nconstant_read_limit_max=60\n"), ["key 'constant_read_limit_max' is set twice", "'constant_read_limit_default' (100) must not be more than 'constant_read_limit_max' (50)"]);
        assert_eq!(refused("constant_read_limit_default=500\nconstant_read_limit_max=200\n"), ["'constant_read_limit_default' (500) must not be more than 'constant_read_limit_max' (200)"]);
        // with the settings' own problems, all at once
        assert_eq!(errors(&format!("{}constant_read_limit_max=0\n", GOOD.replace("config_is_read_only=false", "config_is_read_only=yes"))), ["'config_is_read_only' must be true or false, got 'yes'", "'constant_read_limit_max' must be a whole number from 1 to 10000 (rows), got '0'"]);
    }

    // A setting of the project's own is accepted only when its program declared it, and a
    // declared one must be written; its value is kept for the project's code.
    #[test]
    fn a_setting_of_the_projects_own_is_declared_and_written() {
        let declared = ["app_storage_key".to_string(), "app_region".to_string()];
        let read = |lines: &str, declared: &[String]| check(file_pairs(&format!("{GOOD}{lines}")).unwrap(), declared).map(|checked| checked.setting);
        let setting = read("app_storage_key=secret=1\napp_region=south\n", &declared).expect("the settings are accepted");
        assert_eq!((setting["app_storage_key"].as_str(), setting["app_region"].as_str(), setting.len()), ("secret=1", "south", 2));
        assert_eq!(read("app_storage_key=a\napp_region=\n", &declared).unwrap_err(), ["missing key 'app_region'"]);
        assert_eq!(read("app_storage_key=a\napp_storage_key=b\napp_other=c\n", &declared).unwrap_err(), [
            "key 'app_storage_key' is set twice",
            "unknown key 'app_other': a setting of the project's own is accepted only when its program declares it (.setting(\"app_other\")), and it declares app_storage_key, app_region",
            "missing key 'app_region'",
        ]);
        // the files-only program declares none, so it takes none
        assert_eq!(read("app_storage_key=a\n", &[]).unwrap_err(), ["unknown key 'app_storage_key': a setting of the project's own is accepted only when its program declares it (.setting(\"app_storage_key\")), and it declares none: a project with settings of its own is started by its own program (see 'electron guide code')"]);
    }

    #[test]
    fn key_set_twice_stops() {
        assert_eq!(errors(&format!("{GOOD}config_is_read_only=true\n")), ["key 'config_is_read_only' is set twice"]);
    }

    #[test]
    fn line_without_equals_stops() {
        assert_eq!(errors(&format!("{GOOD}hello\n")), [".env line 11: expected key=value"]);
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

    fn api(text: &str) -> Vec<String> {
        let entries: BTreeMap<String, Entry> = serde_json::from_str(text).unwrap();
        api_check(&entries)
    }

    #[test]
    fn api_whose_keys_agree_passes() {
        let text = r#"{"GET /": {"id": 1, "is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": null, "is_log": false, "cache": null, "sql": null, "code": null, "input": null, "is_one_row": null}, "POST /a/{name}": {"id": 2, "is_active": false, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": {"limit": 5, "window_sec": 60}, "is_log": false, "cache": null, "sql": null, "code": null, "input": null, "is_one_row": null}}"#;
        assert!(api(text).is_empty());
    }

    #[test]
    fn api_problems_are_all_reported() {
        let text = r#"{
            "GET /a": {"id": 1, "is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": null, "is_log": false, "cache": null, "sql": null, "code": null, "input": null, "is_one_row": null},
            "GET /b": {"id": 1, "is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": {"limit": 0, "window_sec": 60}, "is_log": false, "cache": null, "sql": null, "code": null, "input": null, "is_one_row": null},
            "FETCH /c": {"id": 0, "is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": null, "is_log": false, "cache": null, "sql": null, "code": null, "input": null, "is_one_row": null}
        }"#;
        assert_eq!(api(text), [
            "'FETCH /c': a key is a method (GET, POST, PUT, PATCH, DELETE), a space and a path starting with /",
            "'FETCH /c': id must be 1 to 32767",
            "'GET /b': id 1 is already used by 'GET /a'",
            "'GET /b': rate_limit needs limit and window_sec of 1 or more",
        ]);
    }

    #[test]
    fn api_token_keys_must_agree() {
        let entry = |id: u32, keys: &str| format!(r#""GET /{id}": {{"id": {id}, "is_active": true, {keys}, "rate_limit": null, "is_log": false, "cache": null, "sql": null, "code": null, "input": null, "is_one_row": null}}"#);
        let text = format!("{{{}}}", [
            entry(1, r#""is_token": true, "role": [2], "is_permission": true, "user_check_mode": "postgres""#),
            entry(2, r#""is_token": true, "role": null, "is_permission": false, "user_check_mode": "token""#),
            entry(3, r#""is_token": false, "role": [2], "is_permission": false, "user_check_mode": null"#),
            entry(4, r#""is_token": true, "role": [], "is_permission": false, "user_check_mode": null"#),
            entry(5, r#""is_token": true, "role": null, "is_permission": true, "user_check_mode": "token""#),
        ].join(", "));
        assert_eq!(api(&text), [
            "'GET /3': is_token is false, so role and user_check_mode must be null and is_permission false",
            "'GET /4': role must be null or a list of at least one role",
            "'GET /4': is_token is true, so user_check_mode must be token or postgres",
            "'GET /5': is_permission is true, so user_check_mode must be postgres (a permission taken away must stop at once)",
        ]);
    }

    // /my is the logged-in user: every route under it needs the access token.
    #[test]
    fn every_my_route_needs_a_token() {
        let entries = api_read(crate::core::EMPTY_API, &crate::router::electron_names(), &[]).unwrap().0;
        for (key, entry) in entries.iter().filter(|(key, _)| key.split_once(' ').is_some_and(|(_, path)| path.starts_with("/my/"))) {
            assert!(entry.is_token, "{key}");
        }
    }

    // Laid on Electron's own, a project's file gives the routes of both, each with its work and
    // its input, Electron's first and in the order written; what is wrong between them is all named.
    #[test]
    fn a_projects_routes_are_read_beside_electrons() {
        let electron = crate::router::electron_names();
        let own = |work: &str| format!(r#"{{"id": 1000, "is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": null, "is_log": false, "cache": null, {work}, "access": null}}"#);
        let sql = own(r#""sql": "a", "code": null, "input": {}, "is_one_row": false"#);
        let Ok((api, route, _)) = api_read(&format!(r#"{{"GET /health": {{"is_active": false}}, "GET /task/{{id}}": {}}}"#, own(r#""sql": "task", "code": null, "input": {"id": {"datatype": "bigint", "is_required": true, "in": "path"}}, "is_one_row": true"#)), &electron, &[]) else { panic!("the file is accepted") };
        assert!(api.len() == crate::core::api_keys().len() + 1 && route.len() == api.len() && !api["GET /health"].is_active && api["GET /task/{id}"].id == 1000);
        assert!(route[0].route.key == "GET /" && route[0].route.is_core && route.last().is_some_and(|last| last.route.key == "GET /task/{id}" && !last.route.is_core));
        let refused = |text: &str, code: &[String]| api_read(text, &electron, code).err().expect("the file is refused").join("; ");
        // a path that an address of Electron's could also be, whichever of the two has the part to fill in
        assert!(refused(&format!(r#"{{"GET /my/object-read/task": {sql}}}"#), &[]).contains("'GET /my/object-read/task': Electron's route 'GET /my/object-read/{table}' answers this path"));
        assert!(refused(&format!(r#"{{"GET /my/{{thing}}": {sql}}}"#), &[]).contains("'GET /my/{thing}': Electron's route 'GET /my/profile' answers this path"));
        assert!(refused(&format!(r#"{{"GET /{{anything}}": {sql}}}"#), &[]).contains("'GET /{anything}': Electron's route 'GET /' answers this path"));
        // an entry of its own with a key missing; the work and the input of a route of Electron's
        assert!(refused(r#"{"GET /nothing": {"id": 1000, "is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": null, "is_log": false, "cache": null}}"#, &[]).contains("'GET /nothing': is not a route of Electron's, so it is the project's own, with every key of an entry written: missing field `sql`"));
        assert!(refused(r#"{"GET /health": {"sql": "health"}}"#, &[]).contains("'GET /health': 'sql' is not written on a route of Electron's: its work is Electron's own"));
        assert!(refused(r#"{"POST /login": {"input": {}}}"#, &[]).contains("'POST /login': 'input' is not written on a route of Electron's: its work is Electron's own"));
        // a route of Electron's that is a statement is no more a project's to rewrite, and its
        // statement is not a file of the project's folder: one of that name there is the project's own
        assert!(refused(r#"{"POST /my/message-send": {"sql": "mine"}}"#, &[]).contains("'POST /my/message-send': 'sql' is not written on a route of Electron's: its work is Electron's own"));
        assert!(api_read(&format!(r#"{{"POST /note/send": {}}}"#, own(r#""sql": "my_message_send", "code": null, "input": {}, "is_one_row": true"#)), &electron, &[]).is_ok());
        // the closed loop of the code: an entry names a route the program registered, and each registered is named
        let code = own(r#""sql": null, "code": "report_import", "input": {}, "is_one_row": null"#);
        assert!(refused(&format!(r#"{{"POST /report/import": {code}}}"#), &[]).contains("code 'report_import' is not a route of this program"));
        assert!(api_read(&format!(r#"{{"POST /report/import": {code}}}"#), &electron, &["report_import".to_string()]).is_ok());
        assert_eq!(refused("{}", &["report_import".to_string()]), "code route 'report_import' is registered by the program (.route) and no entry of api.json names it: a route is served only with its entry");
        // a name of Electron's is no name of the project's: its entry is served only by its own program's function
        assert!(refused(&format!(r#"{{"POST /report/import": {}}}"#, code.replace("report_import", "login")), &[]).contains("code 'login' is not a route of this program"));
        // and Electron's own loop holds the same way: a function its file does not name, an entry no function serves
        let fewer: Vec<String> = electron.iter().filter(|name| *name != "health").cloned().collect();
        assert_eq!(api_read("{}", &fewer, &[]).err().unwrap(), ["'GET /health': code 'health' is not a function of Electron's: router/mod.rs registers each by its name"]);
        let more: Vec<String> = electron.iter().cloned().chain(["nothing".to_string()]).collect();
        assert_eq!(api_read("{}", &more, &[]).err().unwrap(), ["Electron's function 'nothing' is registered (router/mod.rs) and no entry of its api.json names it: a route is served only with its entry"]);
    }

    // `access` is a key of exactly the routes that reach tables through it: Electron's entry of each
    // writes it, a project's written replaces it whole, and on any other route it is refused.
    #[test]
    fn access_is_written_on_exactly_the_routes_that_reach_tables() {
        let electron = crate::router::electron_names();
        let (_, _, reach) = api_read("{}", &electron, &[]).unwrap();
        assert_eq!(reach.keys().map(String::as_str).collect::<Vec<_>>().len(), crate::function::access::ROUTE.len());
        assert!(crate::function::access::ROUTE.iter().all(|route| reach.contains_key(route.key)));
        let (_, _, reach) = api_read(r#"{"GET /my/profile": {"access": {"users": {"blocked_column": ["password", "mobile"]}}}}"#, &electron, &[]).unwrap();
        assert_eq!(reach["GET /my/profile"], serde_json::json!({"users": {"blocked_column": ["password", "mobile"]}}));
        // every other route writes it null: Electron's ship so, a project's own must
        let own = |access: &str| format!(r#"{{"id": 1000, "is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": null, "is_log": false, "cache": null, "sql": "a", "code": null, "input": {{}}, "is_one_row": false{access}}}"#);
        assert_eq!(api_read(&format!(r#"{{"GET /health": {{"access": {{}}}}, "GET /my/profile": {{"access": null}}, "GET /mine": {}, "GET /yours": {}}}"#, own(r#", "access": {}"#), own("")), &electron, &[]).err().unwrap()[..4], [
            "'GET /health': 'access' is null here: it is an object only on a route that reaches tables through it (see 'electron guide access')",
            "'GET /my/profile': 'access' is an object on this route, the tables it reaches: {} for none (see 'electron guide access')",
            "'GET /mine': 'access' is null on a route of the project's own: its statement or code decides what it reaches (see 'electron guide access')",
            "'GET /yours': missing field `access`: write \"access\": null (a route of the project's own reaches tables through its statement or code; see 'electron guide access')",
        ]);
    }

    // A route of Electron's is declared as a project's is: its entry names its work, a function
    // (`code`) or a statement (`sql`, with `is_one_row`), and what it takes, each value with its
    // datatype, whether it must be sent and where.
    #[test]
    fn every_route_of_electrons_names_its_work_and_its_input() {
        let entries: serde_json::Map<String, serde_json::Value> = serde_json::from_str(crate::core::API).unwrap();
        for (key, entry) in &entries {
            assert_eq!(entry.get(ACCESS_KEY).is_some_and(serde_json::Value::is_object), crate::function::access::route(key).is_some(), "{key}: access");
            let is_work_named = if entry["sql"].is_string() { entry["code"].is_null() && entry["is_one_row"].is_boolean() } else { entry["sql"].is_null() && entry["code"].is_string() && entry["is_one_row"].is_null() };
            assert!(is_work_named && entry["input"].is_object(), "{key}");
            for (name, taken) in entry["input"].as_object().unwrap() {
                assert!(taken.as_object().is_some_and(|taken| taken.len() == 3) && taken["datatype"].is_string() && taken["is_required"].is_boolean() && ["path", "query", "body"].contains(&taken["in"].as_str().unwrap_or_default()), "{key}: {name}");
            }
        }
        // each as its entry declares it: a value in the query string and one in the body of the
        // same route, an open body, a file, a query string left to the page
        let routes = repo_routes();
        let input = |key: &str| &routes.iter().find(|written| written.route.key == key).expect("the route has its entry").route.input;
        let places = |key: &str| input(key).taken.iter().map(|taken| (taken.name.as_str(), taken.datatype.as_str(), taken.is_required, taken.place)).collect::<Vec<_>>();
        use crate::router::input::{Body, Place};
        assert_eq!(places("PUT /my/object-update/{table}"), [("table", "text", true, Place::Path), ("owner", "text", false, Place::Query)]);
        assert!(input("PUT /my/object-update/{table}").is_open && input("POST /pgweb").is_open && input("PUT /my/profile-update").is_open && !input("POST /login").is_open);
        assert_eq!(places("POST /login"), [("username", "text", true, Place::Body), ("password", "text", true, Place::Body), ("role", "smallint", true, Place::Body)]);
        assert_eq!(places("PUT /admin/user-permission-update"), [("id", "bigint", true, Place::Body), ("permissions", "integer[]", true, Place::Body)]);
        assert_eq!((places("POST /admin/object-import-create/{table}"), input("POST /admin/object-import-create/{table}").body), (vec![("table", "text", true, Place::Path), ("file", "file", true, Place::File)], Body::File));
        assert_eq!((input("POST /my/logout").body, input("GET /health").body, input("POST /my/logout").taken.len()), (Body::Json, Body::None, 0));
        for (key, is_query_open) in [("GET /", true), ("GET /page/{name}", true), ("GET /static/{*path}", true), ("GET /health", true), ("GET /info", false), ("GET /admin/user-read", false)] {
            assert_eq!(input(key).is_query_open, is_query_open, "{key}");
        }
    }

    // The api.json of this repo is accepted whole, with the functions of this build.
    #[test]
    fn the_repo_api_file_matches_the_routes() {
        assert!(api_check(&api_read(crate::core::EMPTY_API, &crate::router::electron_names(), &[]).unwrap().0).is_empty());
        assert_eq!(repo_routes().len(), crate::router::electron_names().len() + crate::core::statement_names().len());
    }
}
