// Everything a project's program may use of Electron, public at crate root (`electron::Project`); nothing else is.
// Stable API: names added in minor versions, changed only in major.
//     fn main() {
//         electron::Project::new()
//             .setting::<u32>("limit.upload_row_max")
//             .setting::<Partner>("partner")
//             .secret("storage_key")
//             .route("report_import", route::report::import)
//             .job("cleanup", job::cleanup::run)
//             .start();
//     }
// A code route is served only via its `api.json` entry (`"code": "report_import"`), so the middleware checks it;
// a registered function no entry names stops the start. Electron's own routes use the same shape (`router/mod.rs`);
// their `pub(crate)` extras and the middleware are unreachable from a project.

use std::future::Future;

const LABEL_PUBLIC: &str = "label and public are free";
use std::pin::Pin;
use std::sync::Arc;

use axum::body::Bytes;
use axum::http::{header, HeaderMap, HeaderValue};
use axum::response::IntoResponse;
use serde_json::{Map, Value};

pub use axum::http::StatusCode;

pub use crate::router::middleware::User;
pub use crate::router::response::Failure;

use crate::constant::APP_KEY_PREFIX;
use crate::function::route::Route;
use crate::router::input::{Kind, Place};
use crate::{App, AppState};

// Code route or job handler; Electron's own routes share this type.
pub(crate) type Handler = Arc<dyn Fn(Call) -> Pin<Box<dyn Future<Output = Result<Answer, Failure>> + Send>> + Send + Sync>;
pub(crate) type JobHandler = Arc<dyn Fn(Run) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send>> + Send + Sync>;
// A value read from settings.json into the type the program declared it with; read back by that type (`Call::setting`, `Job::value`).
pub(crate) type Held = Arc<dyn std::any::Any + Send + Sync>;
// Reads a written value (named by its path) into its declared type, or says every way it differs.
pub(crate) type Reader = Arc<dyn Fn(&Value, &str) -> Result<Held, Vec<String>> + Send + Sync>;

// One run of a job before its values get their type (`Job`).
pub(crate) struct Run {
    pub app: App,
    pub name: String,
    pub value: Held,
    // past it the run is dropped (`JOB_RUN_SEC_MAX`)
    pub ends: tokio::time::Instant,
}

/// A project's program: declare, then `start`. The files-only `electron` binary is `Project::new().start()`.
pub struct Project {
    pub(crate) setting: Vec<(String, Reader)>,
    pub(crate) secret: Vec<String>,
    pub(crate) route: Vec<(String, Handler)>,
    pub(crate) job: Vec<(String, Reader, JobHandler)>,
}

// Reads exactly: the value is taken as `Type` (serde), then written back; what the file says must be what the type holds
// (no unknown key, none missing, no value read as another), so nothing written is ignored or guessed.
pub(crate) fn reader<Type: serde::de::DeserializeOwned + serde::Serialize + Send + Sync + 'static>() -> Reader {
    Arc::new(|written: &serde_json::Value, at: &str| {
        let typed: Type = serde_json::from_value(written.clone()).map_err(|error| vec![format!("'{at}': {error}")])?;
        let back = serde_json::to_value(&typed).map_err(|error| vec![format!("'{at}': {error}")])?;
        let mut problems = Vec::new();
        exact(written, &back, at, &mut problems);
        if problems.is_empty() { Ok(Arc::new(typed) as Held) } else { Err(problems) }
    })
}

fn exact(written: &Value, back: &Value, at: &str, problems: &mut Vec<String>) {
    match (written, back) {
        (Value::Object(written), Value::Object(back)) => {
            problems.extend(written.keys().filter(|key| !back.contains_key(*key)).map(|key| format!("unknown key '{at}.{key}': the program's type has no such field")));
            problems.extend(back.keys().filter(|key| !written.contains_key(*key)).map(|key| format!("missing key '{at}.{key}'")));
            written.iter().filter_map(|(key, value)| back.get(key).map(|other| (key, value, other))).for_each(|(key, value, other)| exact(value, other, &format!("{at}.{key}"), problems));
        }
        (Value::Array(written), Value::Array(back)) if written.len() == back.len() => written.iter().zip(back).enumerate().for_each(|(place, (value, other))| exact(value, other, &format!("{at}.{place}"), problems)),
        (Value::Number(written), Value::Number(back)) if written.as_f64() == back.as_f64() => {}
        (written, back) if written == back => {}
        (written, back) => problems.push(format!("'{at}' is written {written} and read as {back}: write it as the program's type holds it")),
    }
}

impl Project {
    // the one way to make it: no `Default` beside it
    #[allow(clippy::new_without_default)]
    pub fn new() -> Project {
        Project { setting: Vec::new(), secret: Vec::new(), route: Vec::new(), job: Vec::new() }
    }

    /// Declares a setting of the project's own in `settings.json`, by its path: `"<group>.<key>"`, a key in any setting group
    /// (`"limit.upload_row_max"`), or `"<group>"`, a group of its own whole (`"partner"`). Read into `Type` exactly (`#[derive(Deserialize, Serialize)]`
    /// for a struct: every field written, nothing else); read via `Call::setting`, `Job::setting` by the same path.
    pub fn setting<Type: serde::de::DeserializeOwned + serde::Serialize + Send + Sync + 'static>(mut self, name: &str) -> Project {
        self.setting.push((name.to_string(), reader::<Type>()));
        self
    }

    /// Declares a secret of the project's own: `app_<name>` in `.env` (never in `settings.json`), a text; read via `Call::secret`, `Job::secret`.
    pub fn secret(mut self, name: &str) -> Project {
        self.secret.push(name.to_string());
        self
    }

    /// Registers a code route under the `code` name an `api.json` entry gives. `handler`: `async fn(Call) -> Result<Answer, Failure>`.
    pub fn route<Function, Running>(mut self, name: &str, handler: Function) -> Project
    where
        Function: Fn(Call) -> Running + Send + Sync + 'static,
        Running: Future<Output = Result<Answer, Failure>> + Send + 'static,
    {
        self.route.push((name.to_string(), Arc::new(move |call| Box::pin(handler(call)))));
        self
    }

    /// Registers a job, `async fn(Job<Type>) -> Result<String, String>` (`Ok`: what it did, recorded): runs as `job.<name>.schedule` says,
    /// never two at once. Its other keys there are its values, read into `Type` exactly (`Job` alone: `()`, none); `Job::value`.
    pub fn job<Type, Function, Running>(mut self, name: &str, handler: Function) -> Project
    where
        Type: serde::de::DeserializeOwned + serde::Serialize + Send + Sync + 'static,
        Function: Fn(Job<Type>) -> Running + Send + Sync + 'static,
        Running: Future<Output = Result<String, String>> + Send + 'static,
    {
        let handler = Arc::new(handler);
        self.job.push((name.to_string(), reader::<Type>(), Arc::new(move |run: Run| {
            let handler = handler.clone();
            Box::pin(async move {
                // read by this job's reader at start: never another type
                let value = run.value.downcast::<Type>().map_err(|_| format!("job '{}': its values are not of its type", run.name))?;
                handler(Job { app: run.app, name: run.name, value, ends: run.ends }).await
            })
        })));
        self
    }

    /// Serves until asked to stop, then exits. Any error in declarations or files exits at once, named.
    pub fn start(self) -> ! {
        let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
            Ok(runtime) => runtime,
            Err(error) => crate::command::stop(&[format!("the runtime cannot be started: {error}")]),
        };
        runtime.block_on(crate::start::run(self));
        std::process::exit(0)
    }

    // every declaration problem, named
    pub(crate) fn problems(&self) -> Vec<String> {
        let is_name = |name: &str| name.starts_with(|letter: char| letter.is_ascii_lowercase()) && name.chars().all(|letter| letter.is_ascii_lowercase() || letter.is_ascii_digit() || letter == '_');
        let mut errors = Vec::new();
        use crate::load::{electron_keys, GROUP, UNDECLARED};
        for (position, (name, _)) in self.setting.iter().enumerate() {
            let (group, key) = name.split_once('.').map_or((name.as_str(), None), |(group, key)| (group, Some(key)));
            let electron = electron_keys(group);
            if !is_name(group) || !key.is_none_or(is_name) {
                errors.push(format!("setting '{name}': a setting is named by its path, \"<group>.<key>\" (limit.upload_row_max) or \"<group>\" (partner), each in lowercase letters, digits and _"));
            } else if UNDECLARED.contains(&group) {
                errors.push(format!("setting '{name}': {} take no declared setting ({LABEL_PUBLIC}; a job's values are its function's type)", UNDECLARED.join(", ")));
            } else if key.is_none() && GROUP.contains(&group) {
                errors.push(format!("setting '{name}': {group} is Electron's group: declare a key of it (\"{group}.<key>\")"));
            } else if key.is_some_and(|key| electron.contains(&key)) {
                errors.push(format!("setting '{name}' is Electron's own: a key of the project's own needs a name of its own"));
            }
            if self.setting[..position].iter().any(|(earlier, _)| earlier == name) {
                errors.push(format!("setting '{name}' is declared twice"));
            } else if !GROUP.contains(&group) && self.setting[..position].iter().any(|(earlier, _)| earlier.split('.').next() == Some(group) && (key.is_none() || !earlier.contains('.'))) {
                errors.push(format!("setting '{name}': group '{group}' is declared both whole and by key: one way"));
            }
        }
        for (position, name) in self.secret.iter().enumerate() {
            if !is_name(name) {
                errors.push(format!("secret '{name}': a secret is named in lowercase letters, digits and _ (partner_api_key; its .env key adds {APP_KEY_PREFIX})"));
            }
            if self.secret[..position].contains(name) {
                errors.push(format!("secret '{name}' is declared twice"));
            }
        }
        for (position, (name, _)) in self.route.iter().enumerate() {
            if !is_name(name) {
                errors.push(format!("route '{name}': a route in code is named in lowercase letters, digits and _ (report_import)"));
            }
            if self.route[..position].iter().any(|(earlier, _)| earlier == name) {
                errors.push(format!("route '{name}' is registered twice"));
            }
        }
        for (position, (name, _, _)) in self.job.iter().enumerate() {
            if !is_name(name) {
                errors.push(format!("job '{name}': a job is named in lowercase letters, digits and _ (cleanup)"));
            }
            if self.job[..position].iter().any(|(earlier, _, _)| earlier == name) {
                errors.push(format!("job '{name}' is registered twice"));
            }
            if crate::job::names().contains(&name.as_str()) {
                errors.push(format!("job '{name}' is Electron's own: a project's job needs a name of its own"));
            }
        }
        errors
    }
}

/// A pool connection for `tokio_postgres` (`electron::tokio_postgres`); returns to the pool on drop.
/// Electron's time limits apply; never `SET` outside a transaction.
pub struct Postgres {
    // taken only by the drop
    client: Option<deadpool_postgres::Object>,
    // a job run's end: dropped at or past it (the run stopped midway), its statement is cancelled and the connection closed,
    // never handed to the next user while Postgres still runs it
    ends: Option<tokio::time::Instant>,
}

impl std::ops::Deref for Postgres {
    type Target = tokio_postgres::Client;

    fn deref(&self) -> &tokio_postgres::Client {
        self.client.as_ref().expect("held until dropped")
    }
}

impl std::ops::DerefMut for Postgres {
    fn deref_mut(&mut self) -> &mut tokio_postgres::Client {
        self.client.as_mut().expect("held until dropped")
    }
}

impl Drop for Postgres {
    fn drop(&mut self) {
        let (Some(ends), Ok(runtime)) = (self.ends, tokio::runtime::Handle::try_current()) else { return };
        if tokio::time::Instant::now() < ends {
            return;
        }
        if let Some(client) = self.client.take() {
            let cancel = client.cancel_token();
            runtime.spawn(async move {
                let _ = cancel.cancel_query(crate::postgres::tls()).await;
            });
            drop(deadpool_postgres::Object::take(client));
        }
    }
}

async fn postgres(app: &AppState, ends: Option<tokio::time::Instant>) -> Result<Postgres, String> {
    let client = app.pool.get().await.map_err(|error| format!("postgres cannot be reached: {error}"))?;
    Ok(Postgres { client: Some(client), ends })
}

// Undeclared name or another type = program bug, panics at the call site; declared ones always exist (checked at start).
fn setting<'a, Type: 'static>(app: &'a AppState, name: &str, asking: &str) -> &'a Type {
    let Some(held) = app.setting.get(name) else { panic!("{asking} asked for the setting '{name}', which the program did not declare (.setting::<Type>(\"{name}\"))") };
    match held.downcast_ref::<Type>() {
        Some(value) => value,
        None => panic!("{asking} asked for the setting '{name}' as {}, another type than the program declared it with", std::any::type_name::<Type>()),
    }
}

fn secret<'a>(app: &'a AppState, name: &str, asking: &str) -> &'a str {
    match app.secret.get(name) {
        Some(value) => value,
        None => panic!("{asking} asked for the secret '{name}', which the program did not declare (.secret(\"{name}\"))"),
    }
}

/// One request to a code route, past the middleware, inputs checked against the route's `input`.
pub struct Call {
    app: App,
    route: Arc<Route>,
    user: Option<User>,
    // in the route's input order
    input: Vec<Option<Value>>,
    rest: Map<String, Value>,
    file: Option<Bytes>,
    head: HeaderMap,
    address: Option<std::net::SocketAddr>,
    request_id: Option<crate::function::log::RequestId>,
    // an Electron write's check_sql, asked of each row it sends (`statement::RowCheck`)
    checked: Option<crate::function::statement::Checked>,
    // an Electron route's check_sql, asked once by its function after Electron's own refusals
    allowed: crate::function::statement::Allowed,
}

impl Call {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(app: App, route: Arc<Route>, user: Option<User>, input: Vec<Option<Value>>, rest: Map<String, Value>, file: Option<Bytes>, head: HeaderMap, address: Option<std::net::SocketAddr>, request_id: Option<crate::function::log::RequestId>, checked: Option<crate::function::statement::Checked>, allowed: crate::function::statement::Allowed) -> Call {
        Call { app, route, user, input, rest, file, head, address, request_id, checked, allowed }
    }

    pub(crate) fn object(&self) -> Option<&'static crate::function::access::Route> {
        self.route.object
    }

    pub(crate) fn allowed(&self) -> &crate::function::statement::Allowed {
        &self.allowed
    }

    pub(crate) fn checked(&self) -> Option<&crate::function::statement::Checked> {
        self.checked.as_ref()
    }

    // Undeclared name or wrong kind = program bug: panics (500) with file and line, so the route's first test catches it.
    fn position(&self, name: &str, kind: &[Kind], asked: &str) -> usize {
        let key = &self.route.key;
        let Some(position) = self.route.input.taken.iter().position(|taken| taken.name == name) else { panic!("route '{key}' asked for '{name}', which is not in its input") };
        let taken = &self.route.input.taken[position];
        if taken.place == Place::File {
            panic!("route '{key}' asked for '{name}', which is its file: read it with file()");
        }
        if !kind.is_empty() && !kind.contains(&Kind::of(&taken.datatype)) {
            panic!("route '{key}' asked for '{name}' as {asked}, and its input says {}", taken.datatype);
        }
        position
    }

    fn sent(&self, name: &str, kind: &[Kind], asked: &str) -> Option<&Value> {
        self.input[self.position(name, kind, asked)].as_ref()
    }

    /// Text input (`text`, `date`, `timestamptz`, `uuid`); `None` if not sent.
    pub fn text(&self, name: &str) -> Option<&str> {
        self.sent(name, &[Kind::Text], "text").and_then(Value::as_str)
    }

    /// Integer input (`smallint`, `integer`, `bigint`), within the datatype's range.
    pub fn int(&self, name: &str) -> Option<i64> {
        self.sent(name, &[Kind::Int], "a whole number").and_then(Value::as_i64)
    }

    /// Number input (`numeric`, `double precision`, or integer).
    pub fn number(&self, name: &str) -> Option<f64> {
        self.sent(name, &[Kind::Number, Kind::Int], "a number").and_then(Value::as_f64)
    }

    /// `boolean` input.
    pub fn flag(&self, name: &str) -> Option<bool> {
        self.sent(name, &[Kind::Bool], "true or false").and_then(Value::as_bool)
    }

    /// Any input as JSON: how to read lists (`text[]`, `integer[]`, `bigint[]`) and `jsonb`.
    pub fn value(&self, name: &str) -> Option<&Value> {
        self.sent(name, &[], "")
    }

    /// Other body keys on a route whose input has `*`, as sent (nulls too); the route checks them. Empty elsewhere.
    pub fn rest(&self) -> &Map<String, Value> {
        &self.rest
    }

    /// Raw body on a route with a `file` input; `None` if empty.
    pub fn file(&self) -> Option<&[u8]> {
        if !self.route.input.taken.iter().any(|taken| taken.place == Place::File) {
            panic!("route '{}' asked for its file, and its input has none", self.route.key);
        }
        self.file.as_deref()
    }

    /// The caller: `Some` exactly when the entry is not `is_public`.
    pub fn user(&self) -> Option<&User> {
        self.user.as_ref()
    }

    /// A declared setting (`Project::setting`), as the type it was declared with: `call.setting::<u32>("invoice_due_day")`.
    pub fn setting<Type: 'static>(&self, name: &str) -> &Type {
        setting(&self.app, name, &format!("route '{}'", self.route.key))
    }

    /// A declared secret (`Project::secret`).
    pub fn secret(&self, name: &str) -> &str {
        secret(&self.app, name, &format!("route '{}'", self.route.key))
    }

    /// A pool connection; 503 when Postgres is unreachable.
    pub async fn postgres(&self) -> Result<Postgres, Failure> {
        postgres(&self.app, None).await.map_err(|error| Failure::unreachable(&format!("route '{}'", self.route.key), error))
    }

    // Electron's own routes only: shared state, route key (reads its `access`), headers (cached answer, refresh token),
    // peer (a limit a route keeps itself), and a moved-out value (open body keys or whole file) to avoid copies.
    pub(crate) fn app(&self) -> &App {
        &self.app
    }

    pub(crate) fn key(&self) -> &str {
        &self.route.key
    }

    pub(crate) fn headers(&self) -> &HeaderMap {
        &self.head
    }

    pub(crate) fn address(&self) -> Option<std::net::SocketAddr> {
        self.address
    }

    pub(crate) fn request_id(&self) -> Option<crate::function::log::RequestId> {
        self.request_id
    }

    pub(crate) fn take(&mut self, name: &str) -> Option<Value> {
        let position = self.position(name, &[], "");
        self.input[position].take()
    }

    pub(crate) fn take_text(&mut self, name: &str) -> Option<String> {
        match self.take(name) {
            Some(Value::String(text)) => Some(text),
            _ => None,
        }
    }

    pub(crate) fn take_rest(&mut self) -> Map<String, Value> {
        std::mem::take(&mut self.rest)
    }

    pub(crate) fn take_file(&mut self) -> Bytes {
        self.file.take().unwrap_or_default()
    }
}

impl Failure {
    /// Postgres error as Electron answers SQL routes: unreadable value, table rule or `RAISE` -> 400 with its words;
    /// `electron_refuse(404, 'task not found')` -> that status and words; else logged, 500 without words. For `.map_err(Failure::postgres)?`.
    pub fn postgres(error: tokio_postgres::Error) -> Failure {
        crate::router::response::refused("a route in code", &error)
    }
}

/// A code route's answer.
pub struct Answer(Result<axum::response::Response, String>);

impl Answer {
    /// Electron's shape `{"status": 1, "message": <message>}` from anything serializable (`serde_json::json!`, a Serialize struct, text, number).
    pub fn json<Message: serde::Serialize>(message: Message) -> Answer {
        Answer(serde_json::to_vec(&message).map(crate::router::response::ok_raw).map_err(|error| format!("its answer cannot be written as JSON: {error}")))
    }

    /// Raw bytes with content type (`text/csv; charset=utf-8`). `name` makes it a download of that file name, never cached.
    pub fn file(bytes: impl Into<Vec<u8>>, content_type: &str, name: Option<&str>) -> Answer {
        let Ok(kind) = HeaderValue::from_str(content_type) else { return Answer(Err(format!("'{content_type}' is not a content type"))) };
        let mut response = ([(header::CONTENT_TYPE, kind)], bytes.into()).into_response();
        if let Some(name) = name {
            let named = HeaderValue::from_str(&format!("attachment; filename=\"{name}\"")).ok().filter(|_| !name.is_empty() && !name.contains(['"', '\\', '/']));
            let Some(named) = named else { return Answer(Err(format!("'{name}' is not a file name (plain letters, digits and signs, no quote or slash)"))) };
            response.headers_mut().insert(header::CONTENT_DISPOSITION, named);
            response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        }
        Answer(Ok(response))
    }

    // built by an Electron route: sent as is
    pub(crate) fn ready(response: axum::response::Response) -> Answer {
        Answer(Ok(response))
    }

    // unbuildable answer = program bug: logged, 500
    pub(crate) fn response(self, route: &str) -> Result<axum::response::Response, Failure> {
        self.0.map_err(|error| {
            eprintln!("electron: route '{route}': {error}");
            Failure::internal()
        })
    }
}

/// One run of a job; `Type`: its values (`job.<name>` but `schedule`), `()` when it has none.
pub struct Job<Type = ()> {
    pub(crate) app: App,
    pub(crate) name: String,
    pub(crate) value: Arc<Type>,
    pub(crate) ends: tokio::time::Instant,
}

impl<Type> Job<Type> {
    /// The job's values, as read at start.
    pub fn value(&self) -> &Type {
        &self.value
    }

    /// A declared setting (`Project::setting`), as the type it was declared with.
    pub fn setting<Setting: 'static>(&self, name: &str) -> &Setting {
        setting(&self.app, name, &format!("job '{}'", self.name))
    }

    /// A declared secret (`Project::secret`).
    pub fn secret(&self, name: &str) -> &str {
        secret(&self.app, name, &format!("job '{}'", self.name))
    }

    /// A pool connection. Still held when the run passes its limit, it is closed (its statement cancelled), not returned.
    pub async fn postgres(&self) -> Result<Postgres, String> {
        postgres(&self.app, Some(self.ends)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A job's connection still held when its run is stopped past its limit is closed and its statement cancelled: back in the
    // pool, the next user (an export, a log write) would wait behind a statement Postgres still runs. On the root `.env`'s database.
    #[tokio::test]
    async fn a_job_connection_held_past_its_run_end_is_closed_not_returned() {
        let env = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/.env")).expect("the root .env");
        let url = env.lines().find_map(|line| line.strip_prefix("config_postgres_url=")).expect("config_postgres_url in .env").trim();
        let pool = crate::postgres::pool_create(url, false, 2, true).unwrap();
        let held = Postgres { client: Some(pool.get().await.unwrap()), ends: Some(tokio::time::Instant::now()) };
        let pid: i32 = held.query_one("SELECT pg_backend_pid()", &[]).await.unwrap().get(0);
        // the run's future dropped while its statement runs
        assert!(tokio::time::timeout(std::time::Duration::from_millis(200), held.simple_query("SELECT pg_sleep(20)")).await.is_err());
        drop(held);
        assert_eq!(pool.status().size, 0, "the connection went back to the pool");
        let other = pool.get().await.unwrap();
        let ended = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        while other.query_one("SELECT count(*) FROM pg_stat_activity WHERE pid = $1 AND state = 'active'", &[&pid]).await.unwrap().get::<_, i64>(0) > 0 {
            assert!(tokio::time::Instant::now() < ended, "its statement still runs");
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    }

    async fn route(_call: Call) -> Result<Answer, Failure> {
        Ok(Answer::json("ok"))
    }

    async fn job(_job: Job) -> Result<String, String> {
        Ok(String::new())
    }

    #[derive(serde::Deserialize, serde::Serialize)]
    struct Sync {
        url: String,
    }

    async fn sync(job: Job<Sync>) -> Result<String, String> {
        Ok(job.value().url.clone())
    }

    // plain `async fn` works as route and job, the job's values typed by its parameter; all declaration errors named
    #[test]
    fn what_a_program_declares_is_checked() {
        assert!(Project::new().setting::<u32>("limit.upload_row_max").setting::<String>("partner").setting::<u32>("sla.day_max").setting::<u32>("sla.warn_day").secret("storage_key").route("report_import", route).job("cleanup", job).job("partner_sync", sync).problems().is_empty());
        let wrong = Project::new().setting::<u32>("Due").setting::<u32>("a.b.c").setting::<u32>("label.x").setting::<u32>("public").setting::<u32>("limit").setting::<u32>("limit.read_limit_max").setting::<u32>("partner").setting::<u32>("partner.url").setting::<u32>("sla.x").setting::<u32>("sla.x").secret("app_a").secret("app_a").secret("A").route("Report", route).route("a", route).route("a", route).job("clean up", job).job("b", job).job("b", sync).job("log_api_cleanup", job);
        assert_eq!(wrong.problems(), [
            "setting 'Due': a setting is named by its path, \"<group>.<key>\" (limit.upload_row_max) or \"<group>\" (partner), each in lowercase letters, digits and _",
            "setting 'a.b.c': a setting is named by its path, \"<group>.<key>\" (limit.upload_row_max) or \"<group>\" (partner), each in lowercase letters, digits and _",
            "setting 'label.x': label, job, public take no declared setting (label and public are free; a job's values are its function's type)",
            "setting 'public': label, job, public take no declared setting (label and public are free; a job's values are its function's type)",
            "setting 'limit': limit is Electron's group: declare a key of it (\"limit.<key>\")",
            "setting 'limit.read_limit_max' is Electron's own: a key of the project's own needs a name of its own",
            "setting 'partner.url': group 'partner' is declared both whole and by key: one way",
            "setting 'sla.x' is declared twice",
            "secret 'app_a' is declared twice",
            "secret 'A': a secret is named in lowercase letters, digits and _ (partner_api_key; its .env key adds app_)",
            "route 'Report': a route in code is named in lowercase letters, digits and _ (report_import)",
            "route 'a' is registered twice",
            "job 'clean up': a job is named in lowercase letters, digits and _ (cleanup)",
            "job 'b' is registered twice",
            "job 'log_api_cleanup' is Electron's own: a project's job needs a name of its own",
        ]);
    }

    // exact: a value read and written back must be what the file says
    #[test]
    fn a_value_is_read_exactly() {
        let read = |value: serde_json::Value| reader::<Sync>()(&value, "job.s").map(|_| ()).map_err(|problems| problems.join(" | "));
        assert_eq!(read(serde_json::json!({"url": "x"})), Ok(()));
        assert_eq!(read(serde_json::json!({"url": "x", "retry": 1})), Err("unknown key 'job.s.retry': the program's type has no such field".to_string()));
        assert_eq!(read(serde_json::json!({})), Err("'job.s': missing field `url`".to_string()));
        assert_eq!(reader::<f64>()(&serde_json::json!(30), "n").map(|_| ()), Ok(()));
        assert_eq!(reader::<Option<u32>>()(&serde_json::json!(null), "n").map(|_| ()), Ok(()));
        assert!(reader::<()>()(&serde_json::Value::Null, "n").is_ok());
    }

    #[test]
    fn an_answer_is_electrons_shape_or_a_file() {
        let body = |answer: Answer| {
            let response = answer.response("GET /a").ok().expect("the answer is made");
            let head = response.headers().clone();
            let bytes = tokio::runtime::Builder::new_current_thread().build().unwrap().block_on(axum::body::to_bytes(response.into_body(), usize::MAX)).unwrap();
            (head, String::from_utf8(bytes.to_vec()).unwrap())
        };
        let (head, text) = body(Answer::json(serde_json::json!({"created": 2})));
        assert_eq!((head[header::CONTENT_TYPE].to_str().unwrap(), text.as_str()), ("application/json", r#"{"status":1,"message":{"created":2}}"#));
        let (head, text) = body(Answer::file("a,b\n", "text/csv; charset=utf-8", Some("note.csv")));
        assert_eq!((head[header::CONTENT_TYPE].to_str().unwrap(), head[header::CONTENT_DISPOSITION].to_str().unwrap(), text.as_str()), ("text/csv; charset=utf-8", "attachment; filename=\"note.csv\"", "a,b\n"));
        assert!(!body(Answer::file(vec![1u8], "image/png", None)).0.contains_key(header::CONTENT_DISPOSITION));
        // unbuildable answer: 500, never a broken response
        for wrong in [Answer::file("a", "text/\ncsv", None), Answer::file("a", "text/csv", Some("a\"b.csv")), Answer::file("a", "text/csv", Some(""))] {
            assert_eq!(wrong.response("GET /a").err().map(|failure| failure.0), Some(StatusCode::INTERNAL_SERVER_ERROR));
        }
    }
}
