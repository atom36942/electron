// Loads `.env` (three secrets, `config_redis_url` when a route uses Redis, the project's declared secrets `app_<name>`), `settings.json` (a group per feature: Electron's
// `server`, `user`, `limit`, `label`, `job`, `public`, then the program's own) and the project's `schema.json`, `api.json`
// (with `access`), each laid on Electron's (`core`) before it is checked.

use serde_json::{json, Map, Value};

use crate::config::Config;
use crate::constant::{Tunable, Tuned, APP_KEY_PREFIX, API_FILE, CORS_ORIGIN_ANY, ENV_FILE, ENV_KEY_PREFIX, INFO_BYTES_MAX, PASSWORD_LENGTH_MAX, PASSWORD_LENGTH_MIN, ROOT_USER_ROLE, REDIS_URL_SCHEME, ROUTE_FOLDER, SCHEMA_FILE, SETTINGS_FILE, STATIC_FOLDER, TOKEN_SECRET_KEY_LENGTH_MIN, TUNABLE};
use crate::function::job::Schedule;
use crate::project::{Held, Reader};
use crate::router::middleware::Api;
#[cfg(test)]
use crate::router::middleware::Mode;
use crate::postgres::schema::{self, Schema};

mod api;
mod settings;
pub use api::{api_read, KEPT_KEY, MODE_KEY, MODE_MEMORY};
use settings::{check, environment_pairs, file_pairs, Checked};
#[cfg(test)]
pub use settings::settings_checked;
#[cfg(test)]
pub use api::repo_routes;

pub const KEY_POSTGRES_URL: &str = "config_postgres_url";
pub const KEY_TOKEN_SECRET_KEY: &str = "config_token_secret_key";
pub const KEY_ROOT_USER_PASSWORD: &str = "config_root_user_password";
pub const KEYS: [&str; 3] = [KEY_POSTGRES_URL, KEY_TOKEN_SECRET_KEY, KEY_ROOT_USER_PASSWORD];
// optional: needed only by a route whose `cache` or `rate_limit` says `"mode": "redis"` (`redis_needed`)
pub const KEY_REDIS_URL: &str = "config_redis_url";
// settings.json: a group per feature, Electron's in this order; any other is one the program declares
pub const SERVER: &str = "server";
pub const USER: &str = "user";
pub const LIMIT: &str = "limit";
pub const LABEL: &str = "label";
pub const JOB: &str = "job";
pub const PUBLIC: &str = "public";
pub const GROUP: [&str; 6] = [SERVER, USER, LIMIT, LABEL, JOB, PUBLIC];
// groups a program declares no setting in: `label` and `public` are free, a job's values are its function's type
pub const UNDECLARED: [&str; 3] = [LABEL, JOB, PUBLIC];
// /info sends these whole (`limit`: Electron's and the program's)
pub const SENT: [&str; 3] = [LIMIT, LABEL, PUBLIC];
// every job entry's one key Electron reads; the others are the job's values
pub const SCHEDULE: &str = "schedule";
// a job in SQL: the file of `sql/` it runs (Electron's packed); the entry's other keys are its `:values`
pub const SQL: &str = "sql";
const IS_BEHIND_PROXY: &str = "is_behind_proxy";
const CORS_ORIGIN: &str = "cors_origin";
const IS_READ_ONLY: &str = "is_read_only";
const IS_PGWEB: &str = "is_pgweb";
const ROOT_PAGE: &str = "root_page";
const TIMEZONE: &str = "timezone";
const SIGNUP_ROLE: &str = "signup_role";
const READ_LIMIT_DEFAULT: &str = "read_limit_default";
const READ_LIMIT_MAX: &str = "read_limit_max";
// Electron's settings by group, in file order; those not own (`OWN`) are tunables (a test holds them together)
pub const SETTING_GROUP: [(&str, &[&str]); 3] = [
    (SERVER, &[IS_BEHIND_PROXY, CORS_ORIGIN, IS_READ_ONLY, ROOT_PAGE, IS_PGWEB, TIMEZONE, "postgres_pool_size_max", "object_buffer_flush_sec"]),
    (USER, &[SIGNUP_ROLE, "access_token_expire_sec", "refresh_token_expire_sec"]),
    (LIMIT, &[READ_LIMIT_DEFAULT, READ_LIMIT_MAX, "read_answer_mb", "export_row_max", "static_mb_max", "route_file_mb_max"]),
];
#[cfg(test)]
const OWN: [&str; 7] = [IS_BEHIND_PROXY, CORS_ORIGIN, IS_READ_ONLY, ROOT_PAGE, IS_PGWEB, TIMEZONE, SIGNUP_ROLE];

// `<parent>.<key>`: how a setting is named everywhere (`limit.read_limit_max`, `job.partner_sync.url`)
pub fn path(parent: &str, key: &str) -> String {
    if parent.is_empty() { key.to_string() } else { format!("{parent}.{key}") }
}

// `job.<job>`: a job's entry, the group of an Electron job's tunables
pub fn job_path(name: &str) -> String {
    path(JOB, name)
}

// Electron's keys of a group (none in its own)
pub fn electron_keys(group: &str) -> &'static [&'static str] {
    SETTING_GROUP.iter().find(|(name, _)| *name == group).map_or(&[], |(_, keys)| keys)
}

#[cfg(test)]
fn tunable(group: &str, name: &str) -> Option<&'static Tunable> {
    TUNABLE.iter().find(|tunable| tunable.group == group && tunable.name == name)
}

// an Electron job's keys in file order: `schedule`, `sql` if it is in SQL, then its tunables
fn job_keys(name: &str) -> Vec<&'static str> {
    let sql = crate::job::ELECTRON_SQL.contains(&name).then_some(SQL);
    std::iter::once(SCHEDULE).chain(sql).chain(TUNABLE.iter().filter(|tunable| tunable.group == job_path(name)).map(|tunable| tunable.name)).collect()
}

// Electron's settings at their defaults, in order (`label` and `public` empty): its repo's settings.json, packed. What a missing key holds.
pub fn settings_default() -> Map<String, Value> {
    match serde_json::from_str(crate::core::SETTINGS) {
        Ok(Value::Object(file)) => file,
        _ => Map::new(),
    }
}

// one source, never both: `.env` in the start folder; only if absent, the process environment (Azure)
pub enum Source {
    File,
    Environment,
}

// what the program declares as its own (`Project`): settings and jobs with the type they are read into, secrets
#[derive(Default)]
pub struct Own<'a> {
    pub setting: &'a [(String, Reader)],
    pub secret: &'a [String],
    pub job: &'a [(String, Reader)],
}

// the program's own, its code route names, and Electron's function names (`router/mod.rs`)
pub struct Declared<'a> {
    pub own: Own<'a>,
    pub code: &'a [String],
    pub electron: &'a [String],
}

// a job as settings.json says: name, schedule as written, read, its values (`()` for Electron's and a job in SQL)
pub struct Scheduled {
    pub name: String,
    pub schedule_text: String,
    pub schedule: Schedule,
    pub value: Held,
    // a job in SQL: its statement and values; None: its function's (Electron's or the program's)
    pub sql: Option<SqlJob>,
}

// `is_core`: Electron's packed statement, else the project's `sql/<name>.sql`
pub struct SqlJob {
    pub name: String,
    pub is_core: bool,
    pub values: Map<String, Value>,
}

pub struct Loaded {
    pub config: Config,
    // the program's declared settings, by name (`limit.upload_row_max`, `partner`), each read into its declared type
    pub setting: std::collections::HashMap<String, Held>,
    // `app_<name>` of `.env`, by name
    pub secret: std::collections::HashMap<String, String>,
    pub tuned: Tuned,
    // non-default ones, as lines for the start to print
    pub tuned_changed: Vec<String>,
    // Electron's jobs, then the program's, in order
    pub job: Vec<Scheduled>,
    pub source: Source,
    pub folder: Folder,
    pub postgres_schema: Schema,
    pub api: Api,
    // by route
    pub access: crate::function::access::Access,
    // what /info sends of settings.json: `limit` (Electron's and the program's keys), `label` laid on Electron's, `public`
    pub sent: serde_json::Map<String, serde_json::Value>,
    pub route: Vec<crate::function::route::Written>,
}

pub fn read(declared: &Declared) -> Result<Loaded, Vec<String>> {
    let folder = folder()?;
    let (pairs, source) = match std::fs::read_to_string(ENV_FILE) {
        Ok(text) => (file_pairs(&text)?, Source::File),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => (environment_pairs(), Source::Environment),
        Err(error) => return Err(vec![format!("{ENV_FILE} cannot be read: {error}")]),
    };
    // Electron's repo: its settings.json is Electron's defaults (packed), so the root runs with nothing changed
    let settings = match folder {
        Folder::Project => file_text(SETTINGS_FILE)?,
        Folder::Electron => crate::core::EMPTY_SETTINGS.to_string(),
    };
    let Checked { config, setting, secret, tuned, tuned_changed, job, limit, label, public } = check(pairs, &settings, &declared.own)?;
    // the folder's, or in Electron's repo the empty project's (its own are packed)
    let text = |path: &str, empty: &str| match folder {
        Folder::Project => file_text(path),
        Folder::Electron => Ok(empty.to_string()),
    };
    let postgres_schema = crate::core::schema(&text(SCHEMA_FILE, crate::core::EMPTY_SCHEMA)?).and_then(|whole| schema::read(&whole)).map_err(|errors| named(SCHEMA_FILE, errors))?;
    let sent = sent(limit, label, public, &postgres_schema)?;
    let (api, route, reach) = api_read(&text(API_FILE, crate::core::EMPTY_API)?, declared.electron, declared.code).map_err(|errors| named(API_FILE, errors))?;
    if matches!(folder, Folder::Project) {
        let job_files: Vec<String> = job.iter().filter_map(|job| job.sql.as_ref()).filter(|sql| !sql.is_core).map(|sql| sql.name.clone()).collect();
        let unused = crate::function::statement::unused(std::path::Path::new(ROUTE_FOLDER), &route, &job_files);
        if !unused.is_empty() {
            return Err(unused);
        }
    }
    let needed = redis_needed(&api, &config);
    if !needed.is_empty() {
        return Err(named(API_FILE, needed));
    }
    let checked: Vec<&str> = route.iter().filter(|written| written.entry.check_sql.is_some()).map(|written| written.route.key.as_str()).collect();
    let access = crate::function::access::read(&serde_json::Value::Object(reach).to_string(), &postgres_schema, &checked).map_err(|errors| named(API_FILE, errors))?;
    Ok(Loaded { config, setting, secret, tuned, tuned_changed, job, source, folder, postgres_schema, sent, api, access, route })
}

// `electron pgweb`: the database a start would use, read as a start reads it (`.env`, else the environment); None: not named
pub fn postgres_url() -> Result<Option<String>, Vec<String>> {
    let pairs = match std::fs::read_to_string(ENV_FILE) {
        Ok(text) => file_pairs(&text)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => environment_pairs(),
        Err(error) => return Err(vec![format!("{ENV_FILE} cannot be read: {error}")]),
    };
    Ok(pairs.into_iter().find(|(key, _)| key == KEY_POSTGRES_URL).map(|(_, value)| value))
}

// `limit` (Electron's and the program's keys, as written: checked), `label` laid on Electron's, `public`: at most INFO_BYTES_MAX
fn sent(limit: Map<String, Value>, label: Value, public: Map<String, Value>, postgres_schema: &Schema) -> Result<Map<String, Value>, Vec<String>> {
    let label = crate::core::label(label, postgres_schema).map_err(|errors| named(SETTINGS_FILE, errors))?;
    let mut sent = Map::new();
    sent.insert(LIMIT.to_string(), Value::Object(limit));
    sent.insert(LABEL.to_string(), Value::Object(label));
    sent.insert(PUBLIC.to_string(), Value::Object(public));
    let bytes = Value::Object(sent.clone()).to_string().len();
    if bytes > INFO_BYTES_MAX {
        return Err(vec![format!("{SETTINGS_FILE}: {} hold {bytes} bytes: {INFO_BYTES_MAX} at most (GET /info sends them to every page)", SENT.join(", "))]);
    }
    Ok(sent)
}

// `docs/internal/core.md`. Electron's repo root is laid out as a project but its files, `sql`, `static` are already packed: a start there runs as the empty project (laid on themselves, every table and route would be written twice).
#[derive(Clone, Copy)]
pub enum Folder {
    Project,
    Electron,
}

// Electron's repo root, changed or not (a project's folder holds no packed file): `electron format` keeps its settings.json whole
pub fn is_electron_root() -> bool {
    !matches!(folder(), Ok(Folder::Project))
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

fn file_text(path: &str) -> Result<String, Vec<String>> {
    std::fs::read_to_string(path).map_err(|error| vec![format!("'{path}' cannot be read: {error}")])
}

fn named(path: &str, errors: Vec<String>) -> Vec<String> {
    errors.into_iter().map(|error| format!("'{path}': {error}")).collect()
}

// each route keeping its cache or rate limit in Redis, when `.env` names none: named, with what uses it
fn redis_needed(api: &Api, config: &Config) -> Vec<String> {
    if config.config_redis_url.is_some() {
        return Vec::new();
    }
    api.iter()
        .filter_map(|(key, entry)| {
            let used: Vec<&str> = [("cache", entry.cache.and_then(|cache| cache.mode)), ("rate_limit", entry.rate_limit.and_then(|rate_limit| rate_limit.mode))].into_iter().filter(|(_, mode)| mode.is_some()).map(|(name, _)| name).collect();
            let topic = if used.contains(&"cache") { "cache" } else { "rate-limit" };
            (!used.is_empty()).then(|| format!("'{key}': {} \"{MODE_KEY}\": \"redis\" needs '{KEY_REDIS_URL}' in {ENV_FILE} (see 'electron guide {topic}')", used.join(" and ")))
        })
        .collect()
}
