// Loads `.env` (three secrets, the project's secret `app_` keys), `settings.json` (every other setting: Electron's five,
// the TUNABLE limits, `job_timezone`, one `job_<name>` per job, the project's other `app_` keys) and the project's
// `schema.json`, `meta.json`, `api.json` (with `access`), each laid on Electron's (`core`) before it is checked.

use crate::config::Config;
use crate::constant::{Tunable, Tuned, ACCESS_KEY, APP_KEY_PREFIX, CACHE_TTL_SEC_MAX, API_FILE, API_METHOD, ENV_FILE, ENV_KEY_PREFIX, JOB_KEY_PREFIX, JOB_TIMEZONE_KEY, META_FILE, ROOT_USER_PASSWORD_LENGTH_MIN, ROOT_USER_ROLE, ROUTE_FOLDER, SCHEMA_FILE, SETTINGS_FILE, SIGNUP_ROLE_NONE, STATIC_FOLDER, TOKEN_SECRET_KEY_LENGTH_MIN, TUNABLE};
use crate::function::job::Schedule;
use crate::router::middleware::{Api, Entry, UserCheckMode};
use crate::postgres::schema::{self, Schema};

pub const KEY_POSTGRES_URL: &str = "config_postgres_url";
pub const KEY_TOKEN_SECRET_KEY: &str = "config_token_secret_key";
pub const KEY_ROOT_USER_PASSWORD: &str = "config_root_user_password";
pub const KEYS: [&str; 3] = [KEY_POSTGRES_URL, KEY_TOKEN_SECRET_KEY, KEY_ROOT_USER_PASSWORD];
pub const IS_READ_ONLY: &str = "is_read_only";
pub const SIGNUP_ROLE: &str = "signup_role";
pub const IS_BEHIND_PROXY: &str = "is_behind_proxy";
pub const CORS_ORIGIN: &str = "cors_origin";
pub const ROOT_PAGE: &str = "root_page";
pub const SERVER: [&str; 5] = [IS_BEHIND_PROXY, CORS_ORIGIN, IS_READ_ONLY, SIGNUP_ROLE, ROOT_PAGE];
// `electron new` writes these; also the layout's key order (`format`)
pub const JOB_TIMEZONE_DEFAULT: &str = "UTC";
pub const JOB_LOG_CLEANUP_DEFAULT: &str = "daily 02:00";

// Electron's keys of `settings.json` in its order, each at its default (`root_page` given): `electron new` writes them, `electron format` adds the missing ones
pub fn settings_default(root_page: &str) -> Vec<(String, serde_json::Value)> {
    let mut keys: Vec<(String, serde_json::Value)> = [(IS_BEHIND_PROXY, serde_json::json!(false)), (CORS_ORIGIN, serde_json::json!(crate::constant::CORS_ORIGIN_NONE)), (IS_READ_ONLY, serde_json::json!(false)), (SIGNUP_ROLE, serde_json::json!(SIGNUP_ROLE_NONE)), (ROOT_PAGE, serde_json::json!(root_page))].into_iter().map(|(key, value)| (key.to_string(), value)).collect();
    keys.extend(TUNABLE.iter().map(|tunable| (tunable.name.to_string(), serde_json::json!(tunable.default))));
    keys.push((JOB_TIMEZONE_KEY.to_string(), serde_json::json!(JOB_TIMEZONE_DEFAULT)));
    keys.extend(crate::job::ELECTRON.iter().map(|(name, _)| (format!("{JOB_KEY_PREFIX}{name}"), serde_json::json!(JOB_LOG_CLEANUP_DEFAULT))));
    keys
}

// one source, never both: `.env` in the start folder; only if absent, the process environment (Azure)
pub enum Source {
    File,
    Environment,
}

// the program's own settings, code route names and jobs (Electron's first), and Electron's function names (`router/mod.rs`)
pub struct Declared<'a> {
    pub setting: &'a [String],
    pub code: &'a [String],
    pub electron: &'a [String],
    pub job: &'a [String],
}

pub struct Loaded {
    pub config: Config,
    // project's own settings (`app_...`), each declared by its program, from either file
    pub setting: std::collections::HashMap<String, String>,
    pub tuned: Tuned,
    // non-default ones, as lines for the start to print
    pub tuned_changed: Vec<String>,
    // each job of `Declared::job`, in its order: name, schedule as written, read
    pub job: Vec<(String, String, Schedule)>,
    pub timezone: String,
    pub source: Source,
    pub folder: Folder,
    pub postgres_schema: Schema,
    pub api: Api,
    // by route
    pub access: crate::function::access::Access,
    // labels laid on Electron's (`core::meta`); /info sends it as `meta`
    pub meta: serde_json::Map<String, serde_json::Value>,
    pub route: Vec<crate::function::route::Written>,
    // from `signup_role`; empty: no signup
    pub signup_role: Vec<i16>,
}

pub fn read(declared: &Declared) -> Result<Loaded, Vec<String>> {
    let folder = folder()?;
    let (pairs, source) = match std::fs::read_to_string(ENV_FILE) {
        Ok(text) => (file_pairs(&text)?, Source::File),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (environment_pairs(), Source::Environment),
        Err(error) => return Err(vec![format!("{ENV_FILE} cannot be read: {error}")]),
    };
    let settings = file_text(SETTINGS_FILE)?;
    let Checked { config, setting, signup_role, tuned, tuned_changed, job, timezone } = check(pairs, &settings, declared.setting, declared.job)?;
    // the folder's, or in Electron's repo the empty project's (its own are packed)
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
    Ok(Loaded { config, setting, tuned, tuned_changed, job, timezone, source, folder, postgres_schema, meta, api, access, route, signup_role })
}

// `docs/internal/core.md`. Electron's repo root is laid out as a project but its files, `sql`, `static` are already packed: a start there runs as the empty project (laid on themselves, every table and route would be written twice).
#[derive(Clone, Copy)]
pub enum Folder {
    Project,
    Electron,
}

// repo root = one file byte-identical to a packed one (no project's is); then all must be, with nothing extra in `sql`/`static`: changing them needs a rebuild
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

// blank and `#` lines skipped; value = everything after the first `=`, as written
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
        .filter(|(key, _)| key.starts_with(ENV_KEY_PREFIX) || key.starts_with(APP_KEY_PREFIX))
        .collect()
}

struct Checked {
    config: Config,
    setting: std::collections::HashMap<String, String>,
    signup_role: Vec<i16>,
    tuned: Tuned,
    tuned_changed: Vec<String>,
    job: Vec<(String, String, Schedule)>,
    timezone: String,
}

// every key of both files mandatory, nothing else accepted; a declared `app_` key in exactly one of them. All problems at once.
fn check(pairs: Vec<(String, String)>, settings: &str, declared: &[String], jobs: &[String]) -> Result<Checked, Vec<String>> {
    let mut errors = Vec::new();
    // .env
    for (position, (key, _)) in pairs.iter().enumerate() {
        if KEYS.contains(&key.as_str()) || declared.contains(key) {
            if pairs[..position].iter().any(|(earlier, _)| earlier == key) {
                errors.push(format!("{ENV_FILE}: key '{key}' is set twice"));
            }
        } else if key.starts_with(APP_KEY_PREFIX) {
            errors.push(undeclared(ENV_FILE, key, declared));
        } else {
            errors.push(format!("{ENV_FILE}: unknown key '{key}': it holds only the secrets {} and the project's secret {APP_KEY_PREFIX} keys; every other setting is in {SETTINGS_FILE} (see 'electron guide settings')", KEYS.join(", ")));
        }
    }
    let value = |name: &str| pairs.iter().find(|(key, _)| key == name).map(|(_, value)| value.clone()).unwrap_or_default();
    for key in KEYS {
        if value(key).is_empty() {
            errors.push(format!("{ENV_FILE}: missing key '{key}'"));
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
    // settings.json
    let file = match crate::core::written(settings, "settings file") {
        Ok(file) => file,
        Err(problems) => {
            errors.extend(named(SETTINGS_FILE, problems));
            return Err(errors);
        }
    };
    let mut setting = std::collections::HashMap::new();
    for (key, written) in &file {
        if let Some(name) = key.strip_prefix(JOB_KEY_PREFIX).filter(|_| key != JOB_TIMEZONE_KEY) {
            if !jobs.iter().any(|job| job == name) {
                errors.push(format!("{SETTINGS_FILE}: '{key}' schedules no job of this program: its jobs are {}", jobs.join(", ")));
            }
        } else if key.starts_with(APP_KEY_PREFIX) {
            if !declared.contains(key) {
                errors.push(undeclared(SETTINGS_FILE, key, declared));
            } else if !value(key).is_empty() {
                errors.push(format!("'{key}' is written in both {ENV_FILE} and {SETTINGS_FILE}: a secret goes in {ENV_FILE}, any other setting in {SETTINGS_FILE}, once"));
            } else {
                match written.as_str().filter(|text| !text.is_empty()) {
                    Some(text) => drop(setting.insert(key.clone(), text.to_string())),
                    None => errors.push(format!("{SETTINGS_FILE}: '{key}' must be a text, not empty")),
                }
            }
        } else if !SERVER.contains(&key.as_str()) && !TUNABLE.iter().any(|tunable| tunable.name == key) && key != JOB_TIMEZONE_KEY {
            errors.push(format!("{SETTINGS_FILE}: unknown key '{key}': Electron's are {}, {JOB_TIMEZONE_KEY} and {JOB_KEY_PREFIX}<job>; the project's own start with {APP_KEY_PREFIX} (see 'electron guide settings')", SERVER.iter().copied().chain(TUNABLE.iter().map(|tunable| tunable.name)).collect::<Vec<_>>().join(", ")));
        }
    }
    let job_keys: Vec<String> = jobs.iter().map(|job| format!("{JOB_KEY_PREFIX}{job}")).collect();
    for key in SERVER.iter().copied().chain(TUNABLE.iter().map(|tunable| tunable.name)).chain([JOB_TIMEZONE_KEY]).chain(job_keys.iter().map(String::as_str)) {
        if !file.contains_key(key) {
            errors.push(format!("{SETTINGS_FILE}: missing key '{key}'"));
        }
    }
    for key in declared {
        if value(key).is_empty() && !file.contains_key(key) {
            errors.push(format!("missing key '{key}': the program declares it; write it in {ENV_FILE} if it is a secret, else in {SETTINGS_FILE}"));
        }
    }
    let mut flag = |key: &str| match file.get(key) {
        Some(serde_json::Value::Bool(flag)) => *flag,
        None => false,
        Some(other) => {
            errors.push(format!("{SETTINGS_FILE}: '{key}' must be true or false, got {other}"));
            false
        }
    };
    let is_read_only = flag(IS_READ_ONLY);
    let is_behind_proxy = flag(IS_BEHIND_PROXY);
    let mut text = |key: &str| match file.get(key) {
        Some(serde_json::Value::String(text)) if !text.is_empty() => text.clone(),
        None => String::new(),
        Some(other) => {
            errors.push(format!("{SETTINGS_FILE}: '{key}' must be a text, not empty; got {other}"));
            String::new()
        }
    };
    let signup_role_text = text(SIGNUP_ROLE);
    let cors_origin = text(CORS_ORIGIN);
    // "none" or a page; known pages checked once the project's are read (`start`)
    let root_page = text(ROOT_PAGE);
    let timezone = text(JOB_TIMEZONE_KEY);
    let schedules: Vec<(String, String)> = jobs.iter().zip(&job_keys).map(|(job, key)| (job.clone(), text(key))).collect();
    // never the root user's role
    let mut signup_role: Vec<i16> = Vec::new();
    if !signup_role_text.is_empty() && signup_role_text != SIGNUP_ROLE_NONE {
        for part in signup_role_text.split(',') {
            match part.trim().parse::<i16>() {
                Ok(role) if role > ROOT_USER_ROLE && !signup_role.contains(&role) => signup_role.push(role),
                _ => {
                    errors.push(format!("'{SIGNUP_ROLE}' must be {SIGNUP_ROLE_NONE}, or roles of {} or more separated by commas (2 or 2,3), each once; got '{signup_role_text}'", ROOT_USER_ROLE + 1));
                    break;
                }
            }
        }
    }
    if !cors_origin.is_empty() {
        if let Err(error) = crate::router::middleware::Cors::read(&cors_origin) {
            errors.push(format!("'{CORS_ORIGIN}' {error}; got '{cors_origin}'"));
        }
    }
    let mut job = Vec::new();
    for (name, written) in schedules {
        match Schedule::read(&written) {
            Ok(schedule) => job.push((name, written, schedule)),
            Err(error) if !written.is_empty() => errors.push(format!("'{JOB_KEY_PREFIX}{name}': {error}")),
            Err(_) => {}
        }
    }
    let (mut values, mut tuned_changed) = (Vec::new(), Vec::new());
    for tunable in TUNABLE {
        let Tunable { name, default, min, max, unit } = *tunable;
        let value = match file.get(name) {
            None => default,
            Some(written) => written.as_u64().filter(|value| (min..=max).contains(value)).unwrap_or_else(|| {
                errors.push(format!("'{name}' must be a whole number from {min} to {max} ({unit}), got {written}"));
                default
            }),
        };
        if value != default {
            tuned_changed.push(format!("{name}={value} ({unit}; default {default})"));
        }
        values.push(value);
    }
    let tuned = Tuned::new(&values);
    if tuned.read_limit_default > tuned.read_limit_max {
        errors.push(format!("'read_limit_default' ({}) must not be more than 'read_limit_max' ({})", tuned.read_limit_default, tuned.read_limit_max));
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    for key in declared {
        if !value(key).is_empty() {
            setting.insert(key.clone(), value(key));
        }
    }
    Ok(Checked { config: Config {
        config_postgres_url: postgres_url,
        config_token_secret_key: token_secret_key,
        config_root_user_password: root_user_password,
        is_read_only,
        signup_role: signup_role_text,
        is_behind_proxy,
        cors_origin,
        root_page,
    }, setting, signup_role, tuned, tuned_changed, job, timezone })
}

fn undeclared(file: &str, key: &str, declared: &[String]) -> String {
    let known = if declared.is_empty() { "it declares none: a project with settings of its own is started by its own program (see 'electron guide code')".to_string() } else { format!("it declares {}", declared.join(", ")) };
    format!("{file}: unknown key '{key}': a setting of the project's own is accepted only when its program declares it (.setting(\"{key}\")), and {known}")
}

// a nullable key must still be written: else missing reads as null
pub fn written<'de, D: serde::Deserializer<'de>, T: serde::Deserialize<'de>>(deserializer: D) -> Result<Option<T>, D::Error> {
    <Option<T> as serde::Deserialize>::deserialize(deserializer)
}

fn file_text(path: &str) -> Result<String, Vec<String>> {
    std::fs::read_to_string(path).map_err(|error| vec![format!("'{path}' cannot be read: {error}")])
}

fn named(path: &str, errors: Vec<String>) -> Vec<String> {
    errors.into_iter().map(|error| format!("'{path}': {error}")).collect()
}

// whether one address matches both an Electron route and a project key (fixed parts and `{table}`, `{id}`)
fn answers(route: &str, key: &str) -> bool {
    let (Some((method, pattern)), Some((key_method, path))) = (route.split_once(' '), key.split_once(' ')) else { return false };
    let (pattern, path): (Vec<&str>, Vec<&str>) = (pattern.split('/').collect(), path.split('/').collect());
    method == key_method && pattern.len() == path.len() && pattern.iter().zip(&path).all(|(part, given)| part.starts_with('{') || given.starts_with('{') || part == given)
}

// api.json laid on Electron's; each entry a route: work = statement or registered function (Electron's or the project's `code`), input = what a caller sends. Electron's keys are its routes; others the project's; served in file order, Electron's first.
// `access`: object on exactly the `access::ROUTE` routes, split out by route for `access::parse`; `null` elsewhere.
pub fn api_read(project: &str, electron: &[String], code: &[String]) -> Result<(Api, Vec<crate::function::route::Written>, crate::function::access::Reach), Vec<String>> {
    let whole = crate::core::api(project)?;
    let entries: serde_json::Map<String, serde_json::Value> = serde_json::from_str(&whole).map_err(|error| vec![format!("not a valid api file: {error}")])?;
    let core_keys = crate::core::api_keys();
    let mut api = Api::new();
    let mut route = Vec::new();
    let mut reach = crate::function::access::Reach::new();
    let mut errors = Vec::new();
    // each alone, so an error names its route
    for (key, mut value) in entries {
        let is_own = !core_keys.contains(&key);
        // an address an Electron route answers (`/my/object-read/task` = `/my/object-read/{table}`) would bypass that route's `access`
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

// empty project's api.json on Electron's: for other files' tests
#[cfg(test)]
pub fn repo_routes() -> Vec<crate::function::route::Written> {
    api_read(crate::core::EMPTY_API, &crate::router::electron_names(), &[]).expect("the empty project's api.json is accepted").1
}

// `.env` and `settings.json` read as a start does, no program settings, Electron's jobs only: for tests of `electron new`
#[cfg(test)]
pub fn settings_checked(env: &str, settings: &str) -> Result<Config, Vec<String>> {
    check(file_pairs(env)?, settings, &[], &electron_jobs()).map(|checked| checked.config)
}

#[cfg(test)]
fn electron_jobs() -> Vec<String> {
    crate::job::ELECTRON.iter().map(|(name, _)| name.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    const ENV: &str = "# electron\nconfig_postgres_url=postgres://localhost/electron_agent?sslmode=disable\n\nconfig_token_secret_key=0123456789abcdef0123456789abcdef\nconfig_root_user_password=password-1\n";

    // every Electron key at its default but signup 2,3
    fn settings() -> serde_json::Map<String, serde_json::Value> {
        let mut file: serde_json::Map<String, serde_json::Value> = settings_default("none").into_iter().collect();
        file.insert(SIGNUP_ROLE.to_string(), serde_json::json!("2,3"));
        file
    }

    fn with(changes: &[(&str, serde_json::Value)]) -> String {
        let mut file = settings();
        for (key, value) in changes {
            if value.is_null() { file.remove(*key); } else { file.insert(key.to_string(), value.clone()); }
        }
        serde_json::Value::Object(file).to_string()
    }

    fn checked(env: &str, changes: &[(&str, serde_json::Value)], declared: &[String], jobs: &[String]) -> Result<Checked, Vec<String>> {
        check(file_pairs(env)?, &with(changes), declared, jobs)
    }

    fn errors(env: &str, changes: &[(&str, serde_json::Value)]) -> Vec<String> {
        checked(env, changes, &[], &electron_jobs()).err().expect("the settings are refused")
    }

    // every secret is a config.rs field of the same name, as is every server setting
    #[test]
    fn every_key_is_declared_in_config() {
        let declared = include_str!("config.rs");
        for key in KEYS.iter().chain(SERVER.iter()) {
            assert!(declared.contains(&format!("    pub {key}: ")), "config.rs has no field {key}");
        }
    }

    #[test]
    fn every_key_is_read() {
        let checked = checked(ENV, &[], &[], &electron_jobs()).expect("the settings are accepted");
        let config = checked.config;
        assert_eq!((config.config_postgres_url.as_str(), config.config_token_secret_key.as_str(), config.config_root_user_password.as_str()), ("postgres://localhost/electron_agent?sslmode=disable", "0123456789abcdef0123456789abcdef", "password-1"));
        assert!(!config.is_read_only && !config.is_behind_proxy);
        assert_eq!((config.signup_role.as_str(), config.cors_origin.as_str(), config.root_page.as_str(), checked.timezone.as_str()), ("2,3", "none", "none", "UTC"));
        assert_eq!(checked.job, [("log_cleanup".to_string(), "daily 02:00".to_string(), Schedule::Daily(2, 0))]);
        assert_eq!(checked.signup_role, [2, 3]);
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
        assert_eq!(errors(ENV, &[(CORS_ORIGIN, serde_json::json!("app.example.com"))]), ["'cors_origin' must be none, *, or origins separated by commas, each http:// or https:// with its host and no path, each once (https://app.example.com); got 'app.example.com'"]);
    }

    #[test]
    fn signup_roles_are_read_and_never_the_root_role() {
        let roles = |value: &str| checked(ENV, &[(SIGNUP_ROLE, serde_json::json!(value))], &[], &electron_jobs()).map(|checked| checked.signup_role);
        assert_eq!((roles("2,3"), roles("5"), roles("none")), (Ok(vec![2, 3]), Ok(vec![5]), Ok(vec![])));
        for wrong in ["1", "2,1", "2,2", "two", "2,"] {
            assert!(roles(wrong).unwrap_err()[0].starts_with("'signup_role' must be none, or roles of 2 or more"), "{wrong}");
        }
    }

    #[test]
    fn a_setting_of_the_wrong_kind_stops() {
        assert_eq!(errors(ENV, &[(IS_READ_ONLY, serde_json::json!("yes")), (ROOT_PAGE, serde_json::json!("")), (SIGNUP_ROLE, serde_json::json!(2))]), [
            "settings.json: 'is_read_only' must be true or false, got \"yes\"",
            "settings.json: 'signup_role' must be a text, not empty; got 2",
            "settings.json: 'root_page' must be a text, not empty; got \"\"",
        ]);
    }

    // both files: every key written, nothing else; all problems at once
    #[test]
    fn a_missing_or_unknown_key_stops() {
        assert_eq!(check(Vec::new(), "{}", &[], &electron_jobs()).err().unwrap(), [
            ".env: missing key 'config_postgres_url'", ".env: missing key 'config_token_secret_key'", ".env: missing key 'config_root_user_password'",
            "settings.json: missing key 'is_behind_proxy'", "settings.json: missing key 'cors_origin'", "settings.json: missing key 'is_read_only'", "settings.json: missing key 'signup_role'", "settings.json: missing key 'root_page'",
            "settings.json: missing key 'log_retention_day'", "settings.json: missing key 'access_token_expire_sec'", "settings.json: missing key 'refresh_token_expire_sec'", "settings.json: missing key 'read_limit_default'", "settings.json: missing key 'read_limit_max'", "settings.json: missing key 'export_row_max'", "settings.json: missing key 'object_buffer_flush_sec'", "settings.json: missing key 'static_mb_max'", "settings.json: missing key 'postgres_pool_size_max'", "settings.json: missing key 'route_file_mb_max'",
            "settings.json: missing key 'job_timezone'", "settings.json: missing key 'job_log_cleanup'",
        ]);
        let found = errors(&format!("{ENV}config_cors_origin=none\nconstant_read_limit_max=5\n"), &[("read_limit_mx", serde_json::json!(5)), ("job_nightly", serde_json::json!("off"))]);
        assert_eq!(found.len(), 4);
        assert!(found[0].starts_with(".env: unknown key 'config_cors_origin': it holds only the secrets config_postgres_url, config_token_secret_key, config_root_user_password and the project's secret app_ keys; every other setting is in settings.json"));
        assert!(found[1].starts_with(".env: unknown key 'constant_read_limit_max'"));
        assert!(found[2].starts_with("settings.json: unknown key 'read_limit_mx': Electron's are is_behind_proxy, cors_origin, is_read_only, signup_role, root_page, log_retention_day,"));
        assert_eq!(found[3], "settings.json: 'job_nightly' schedules no job of this program: its jobs are log_cleanup");
        assert_eq!(errors(ENV, &[("job_log_cleanup", serde_json::Value::Null)]), ["settings.json: missing key 'job_log_cleanup'"]);
    }

    #[test]
    fn a_schedule_is_read_and_a_wrong_one_stops() {
        let jobs = vec!["log_cleanup".to_string(), "sales_sync".to_string()];
        let read = checked(ENV, &[("job_sales_sync", serde_json::json!("every 15m"))], &[], &jobs).expect("the settings are accepted");
        assert_eq!(read.job.iter().map(|(name, _, schedule)| (name.as_str(), schedule.clone())).collect::<Vec<_>>(), [("log_cleanup", Schedule::Daily(2, 0)), ("sales_sync", Schedule::EveryMinute(15))]);
        let refused = checked(ENV, &[("job_sales_sync", serde_json::json!("hourly"))], &[], &jobs).err().unwrap();
        assert_eq!(refused, [format!("'job_sales_sync': 'hourly' is no schedule: {}", crate::function::job::SCHEDULE_FORMS)]);
    }

    #[test]
    fn a_limit_written_is_taken_and_one_out_of_range_stops() {
        let read = checked(ENV, &[("log_retention_day", serde_json::json!(90)), ("static_mb_max", serde_json::json!(512))], &[], &electron_jobs()).expect("the settings are accepted");
        assert_eq!((read.tuned.log_retention_day, read.tuned.static_mb_max, read.tuned.read_limit_max), (90, 512, 1000));
        assert_eq!(read.tuned_changed, ["log_retention_day=90 (days; default 30)", "static_mb_max=512 (MB; default 64)"]);
        assert_eq!(errors(ENV, &[("log_retention_day", serde_json::json!(0)), ("export_row_max", serde_json::json!("many")), ("object_buffer_flush_sec", serde_json::json!(1.5)), ("postgres_pool_size_max", serde_json::json!(16))]), [
            "'log_retention_day' must be a whole number from 1 to 3650 (days), got 0",
            "'export_row_max' must be a whole number from 1 to 10000000 (rows), got \"many\"",
            "'object_buffer_flush_sec' must be a whole number from 1 to 60 (seconds), got 1.5",
            "'postgres_pool_size_max' must be a whole number from 32 to 512 (connections), got 16",
        ]);
        assert_eq!(errors(ENV, &[("read_limit_default", serde_json::json!(500)), ("read_limit_max", serde_json::json!(200))]), ["'read_limit_default' (500) must not be more than 'read_limit_max' (200)"]);
    }

    // a declared `app_` key: in .env (a secret) or settings.json (any other), once
    #[test]
    fn a_setting_of_the_projects_own_is_declared_and_written_once() {
        let declared = ["app_storage_key".to_string(), "app_region".to_string()];
        let read = |env: &str, changes: &[(&str, serde_json::Value)], declared: &[String]| checked(&format!("{ENV}{env}"), changes, declared, &electron_jobs()).map(|checked| checked.setting);
        let setting = read("app_storage_key=secret=1\n", &[("app_region", serde_json::json!("south"))], &declared).expect("the settings are accepted");
        assert_eq!((setting["app_storage_key"].as_str(), setting["app_region"].as_str(), setting.len()), ("secret=1", "south", 2));
        assert_eq!(read("app_storage_key=a\n", &[], &declared).unwrap_err(), ["missing key 'app_region': the program declares it; write it in .env if it is a secret, else in settings.json"]);
        assert_eq!(read("app_storage_key=a\napp_storage_key=b\napp_other=c\n", &[("app_region", serde_json::json!(5)), ("app_storage_key", serde_json::json!("b"))], &declared).unwrap_err(), [
            ".env: key 'app_storage_key' is set twice",
            ".env: unknown key 'app_other': a setting of the project's own is accepted only when its program declares it (.setting(\"app_other\")), and it declares app_storage_key, app_region",
            "settings.json: 'app_region' must be a text, not empty",
            "'app_storage_key' is written in both .env and settings.json: a secret goes in .env, any other setting in settings.json, once",
        ]);
        // files-only program declares none, takes none
        assert_eq!(read("", &[("app_region", serde_json::json!("south"))], &[]).unwrap_err(), ["settings.json: unknown key 'app_region': a setting of the project's own is accepted only when its program declares it (.setting(\"app_region\")), and it declares none: a project with settings of its own is started by its own program (see 'electron guide code')"]);
    }

    #[test]
    fn env_lines_are_strict() {
        assert_eq!(errors(&format!("{ENV}hello\n"), &[]), [".env line 6: expected key=value"]);
        assert_eq!(errors(&ENV.replace("=password-1", "=\"password-1\""), &[]), [".env line 5: write the value of 'config_root_user_password' without quotes"]);
        assert_eq!(errors(&format!("{ENV}config_root_user_password=other-1\n"), &[]), [".env: key 'config_root_user_password' is set twice"]);
        let text = ENV.replace("postgres://localhost/electron_agent?sslmode=disable", "mysql://localhost/x").replace("0123456789abcdef0123456789abcdef", "short").replace("password-1", "abc");
        assert_eq!(errors(&text, &[]), [
            "'config_postgres_url' must start with postgres:// or postgresql://",
            "'config_token_secret_key' must be at least 32 characters, got 5",
            "'config_root_user_password' must be at least 8 characters, got 3",
        ]);
        assert_eq!(check(file_pairs(ENV).unwrap(), "[]", &[], &electron_jobs()).err().unwrap(), ["'settings.json': not a valid settings file: expected an object"]);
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

    #[test]
    fn every_my_route_needs_a_token() {
        let entries = api_read(crate::core::EMPTY_API, &crate::router::electron_names(), &[]).unwrap().0;
        for (key, entry) in entries.iter().filter(|(key, _)| key.split_once(' ').is_some_and(|(_, path)| path.starts_with("/my/"))) {
            assert!(entry.is_token, "{key}");
        }
    }

    // both files' routes, Electron's first, in written order; every conflict named
    #[test]
    fn a_projects_routes_are_read_beside_electrons() {
        let electron = crate::router::electron_names();
        let own = |work: &str| format!(r#"{{"id": 1000, "is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": null, "is_log": false, "cache": null, {work}, "access": null}}"#);
        let sql = own(r#""sql": "a", "code": null, "input": {}, "is_one_row": false"#);
        let Ok((api, route, _)) = api_read(&format!(r#"{{"GET /health": {{"is_active": false}}, "GET /task/{{id}}": {}}}"#, own(r#""sql": "task", "code": null, "input": {"id": {"datatype": "bigint", "is_required": true, "in": "path"}}, "is_one_row": true"#)), &electron, &[]) else { panic!("the file is accepted") };
        assert!(api.len() == crate::core::api_keys().len() + 1 && route.len() == api.len() && !api["GET /health"].is_active && api["GET /task/{id}"].id == 1000);
        assert!(route[0].route.key == "GET /" && route[0].route.is_core && route.last().is_some_and(|last| last.route.key == "GET /task/{id}" && !last.route.is_core));
        let refused = |text: &str, code: &[String]| api_read(text, &electron, code).err().expect("the file is refused").join("; ");
        // a path that may be an Electron address, whichever side has the part to fill in
        assert!(refused(&format!(r#"{{"GET /my/object-read/task": {sql}}}"#), &[]).contains("'GET /my/object-read/task': Electron's route 'GET /my/object-read/{table}' answers this path"));
        assert!(refused(&format!(r#"{{"GET /my/{{thing}}": {sql}}}"#), &[]).contains("'GET /my/{thing}': Electron's route 'GET /my/profile' answers this path"));
        assert!(refused(&format!(r#"{{"GET /{{anything}}": {sql}}}"#), &[]).contains("'GET /{anything}': Electron's route 'GET /' answers this path"));
        // an own entry missing a key; an Electron route's work and input
        assert!(refused(r#"{"GET /nothing": {"id": 1000, "is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": null, "is_log": false, "cache": null}}"#, &[]).contains("'GET /nothing': is not a route of Electron's, so it is the project's own, with every key of an entry written: missing field `sql`"));
        assert!(refused(r#"{"GET /health": {"sql": "health"}}"#, &[]).contains("'GET /health': 'sql' is not written on a route of Electron's: its work is Electron's own"));
        assert!(refused(r#"{"POST /login": {"input": {}}}"#, &[]).contains("'POST /login': 'input' is not written on a route of Electron's: its work is Electron's own"));
        // an Electron statement route is not the project's to rewrite; a same-named file in the folder is the project's own
        assert!(refused(r#"{"POST /my/message-send": {"sql": "mine"}}"#, &[]).contains("'POST /my/message-send': 'sql' is not written on a route of Electron's: its work is Electron's own"));
        assert!(api_read(&format!(r#"{{"POST /note/send": {}}}"#, own(r#""sql": "my_message_send", "code": null, "input": {}, "is_one_row": true"#)), &electron, &[]).is_ok());
        // closed loop: each entry names a registered route, each registered is named
        let code = own(r#""sql": null, "code": "report_import", "input": {}, "is_one_row": null"#);
        assert!(refused(&format!(r#"{{"POST /report/import": {code}}}"#), &[]).contains("code 'report_import' is not a route of this program"));
        assert!(api_read(&format!(r#"{{"POST /report/import": {code}}}"#), &electron, &["report_import".to_string()]).is_ok());
        assert_eq!(refused("{}", &["report_import".to_string()]), "code route 'report_import' is registered by the program (.route) and no entry of api.json names it: a route is served only with its entry");
        // an Electron name is not the project's: served only by its own program's function
        assert!(refused(&format!(r#"{{"POST /report/import": {}}}"#, code.replace("report_import", "login")), &[]).contains("code 'login' is not a route of this program"));
        // Electron's loop holds the same way
        let fewer: Vec<String> = electron.iter().filter(|name| *name != "health").cloned().collect();
        assert_eq!(api_read("{}", &fewer, &[]).err().unwrap(), ["'GET /health': code 'health' is not a function of Electron's: router/mod.rs registers each by its name"]);
        let more: Vec<String> = electron.iter().cloned().chain(["nothing".to_string()]).collect();
        assert_eq!(api_read("{}", &more, &[]).err().unwrap(), ["Electron's function 'nothing' is registered (router/mod.rs) and no entry of its api.json names it: a route is served only with its entry"]);
    }

    // `access` exactly on table routes: Electron's entry writes it, a project's replaces it whole, refused elsewhere
    #[test]
    fn access_is_written_on_exactly_the_routes_that_reach_tables() {
        let electron = crate::router::electron_names();
        let (_, _, reach) = api_read("{}", &electron, &[]).unwrap();
        assert_eq!(reach.keys().map(String::as_str).collect::<Vec<_>>().len(), crate::function::access::ROUTE.len());
        assert!(crate::function::access::ROUTE.iter().all(|route| reach.contains_key(route.key)));
        let (_, _, reach) = api_read(r#"{"GET /my/profile": {"access": {"users": {"blocked_column": ["password", "mobile"]}}}}"#, &electron, &[]).unwrap();
        assert_eq!(reach["GET /my/profile"], serde_json::json!({"users": {"blocked_column": ["password", "mobile"]}}));
        // every other route writes it null: Electron's do, a project's must
        let own = |access: &str| format!(r#"{{"id": 1000, "is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": null, "is_log": false, "cache": null, "sql": "a", "code": null, "input": {{}}, "is_one_row": false{access}}}"#);
        assert_eq!(api_read(&format!(r#"{{"GET /health": {{"access": {{}}}}, "GET /my/profile": {{"access": null}}, "GET /mine": {}, "GET /yours": {}}}"#, own(r#", "access": {}"#), own("")), &electron, &[]).err().unwrap()[..4], [
            "'GET /health': 'access' is null here: it is an object only on a route that reaches tables through it (see 'electron guide access')",
            "'GET /my/profile': 'access' is an object on this route, the tables it reaches: {} for none (see 'electron guide access')",
            "'GET /mine': 'access' is null on a route of the project's own: its statement or code decides what it reaches (see 'electron guide access')",
            "'GET /yours': missing field `access`: write \"access\": null (a route of the project's own reaches tables through its statement or code; see 'electron guide access')",
        ]);
    }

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
        // query and body value on one route, open body, file, query string left to the page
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

    #[test]
    fn the_repo_api_file_matches_the_routes() {
        assert!(api_check(&api_read(crate::core::EMPTY_API, &crate::router::electron_names(), &[]).unwrap().0).is_empty());
        assert_eq!(repo_routes().len(), crate::router::electron_names().len() + crate::core::statement_names().len());
    }
}
