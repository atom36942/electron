// Everything a project's program may use of Electron, public at crate root (`electron::Project`); nothing else is.
// Stable API: names added in minor versions, changed only in major.
//     fn main() {
//         electron::Project::new()
//             .setting("app_storage_key")
//             .route("report_import", route::report::import)
//             .job("cleanup", job::cleanup::run)
//             .start();
//     }
// A code route is served only via its `api.json` entry (`"code": "report_import"`), so the middleware checks it;
// a registered function no entry names stops the start. Electron's own routes use the same shape (`router/mod.rs`);
// their `pub(crate)` extras and the middleware are unreachable from a project.

use std::future::Future;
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
pub(crate) type JobHandler = Arc<dyn Fn(Job) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send>> + Send + Sync>;

/// A project's program: declare, then `start`. The files-only `electron` binary is `Project::new().start()`.
#[derive(Default)]
pub struct Project {
    pub(crate) setting: Vec<String>,
    pub(crate) route: Vec<(String, Handler)>,
    pub(crate) job: Vec<(String, JobHandler)>,
}

impl Project {
    pub fn new() -> Project {
        Project::default()
    }

    /// Declares a project setting: a key starting `app_`, required in `.env` (a secret) or `settings.json` (any other), once; read via `Call::setting`, `Job::setting`.
    pub fn setting(mut self, name: &str) -> Project {
        self.setting.push(name.to_string());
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

    /// Registers a job, `async fn(Job) -> Result<String, String>` (`Ok`: what it did, recorded): runs as `settings.json`'s `job_<name>` says, never two at once.
    pub fn job<Function, Running>(mut self, name: &str, handler: Function) -> Project
    where
        Function: Fn(Job) -> Running + Send + Sync + 'static,
        Running: Future<Output = Result<String, String>> + Send + 'static,
    {
        self.job.push((name.to_string(), Arc::new(move |job| Box::pin(handler(job)))));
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
        for (position, name) in self.setting.iter().enumerate() {
            if !name.strip_prefix(APP_KEY_PREFIX).is_some_and(is_name) {
                errors.push(format!("setting '{name}': a project's own setting is {APP_KEY_PREFIX} and a name in lowercase letters, digits and _ ({APP_KEY_PREFIX}storage_key)"));
            }
            if self.setting[..position].contains(name) {
                errors.push(format!("setting '{name}' is declared twice"));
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
        for (position, (name, _)) in self.job.iter().enumerate() {
            if !is_name(name) {
                errors.push(format!("job '{name}': a job is named in lowercase letters, digits and _ (cleanup)"));
            }
            if self.job[..position].iter().any(|(earlier, _)| earlier == name) {
                errors.push(format!("job '{name}' is registered twice"));
            }
            if crate::job::ELECTRON.iter().any(|(electron, _)| *electron == name) {
                errors.push(format!("job '{name}' is Electron's own: a project's job needs a name of its own"));
            }
        }
        errors
    }
}

/// A pool connection for `tokio_postgres` (`electron::tokio_postgres`); returns to the pool on drop.
/// Electron's time limits apply; never `SET` outside a transaction.
pub struct Postgres(deadpool_postgres::Object);

impl std::ops::Deref for Postgres {
    type Target = tokio_postgres::Client;

    fn deref(&self) -> &tokio_postgres::Client {
        &self.0
    }
}

impl std::ops::DerefMut for Postgres {
    fn deref_mut(&mut self) -> &mut tokio_postgres::Client {
        &mut self.0
    }
}

async fn postgres(app: &AppState) -> Result<Postgres, String> {
    app.pool.get().await.map(Postgres).map_err(|error| format!("postgres cannot be reached: {error}"))
}

// Undeclared name = program bug, panics at the call site; declared ones always exist (checked at start).
fn setting<'a>(app: &'a AppState, name: &str, asking: &str) -> &'a str {
    match app.setting.get(name) {
        Some(value) => value,
        None => panic!("{asking} asked for the setting '{name}', which the program did not declare (.setting(\"{name}\"))"),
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
}

impl Call {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(app: App, route: Arc<Route>, user: Option<User>, input: Vec<Option<Value>>, rest: Map<String, Value>, file: Option<Bytes>, head: HeaderMap, address: Option<std::net::SocketAddr>) -> Call {
        Call { app, route, user, input, rest, file, head, address }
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

    /// The caller: `Some` exactly when the entry has `is_token: true`.
    pub fn user(&self) -> Option<&User> {
        self.user.as_ref()
    }

    /// A declared setting (`Project::setting`).
    pub fn setting(&self, name: &str) -> &str {
        setting(&self.app, name, &format!("route '{}'", self.route.key))
    }

    /// A pool connection; 503 when Postgres is unreachable.
    pub async fn postgres(&self) -> Result<Postgres, Failure> {
        postgres(&self.app).await.map_err(|error| Failure::unreachable(&format!("route '{}'", self.route.key), error))
    }

    // Electron's own routes only: shared state, route key (reads its `access`), headers (cached answer, refresh token),
    // peer (PgWeb), and a moved-out value (open body keys or whole file) to avoid copies.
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

/// One run of a job.
pub struct Job {
    pub(crate) app: App,
    pub(crate) name: String,
}

impl Job {
    /// A declared setting (`Project::setting`).
    pub fn setting(&self, name: &str) -> &str {
        setting(&self.app, name, &format!("job '{}'", self.name))
    }

    /// A pool connection.
    pub async fn postgres(&self) -> Result<Postgres, String> {
        postgres(&self.app).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn route(_call: Call) -> Result<Answer, Failure> {
        Ok(Answer::json("ok"))
    }

    async fn job(_job: Job) -> Result<String, String> {
        Ok(String::new())
    }

    // plain `async fn` works as route and job; all declaration errors named
    #[test]
    fn what_a_program_declares_is_checked() {
        assert!(Project::new().setting("app_storage_key").route("report_import", route).job("cleanup", job).problems().is_empty());
        let wrong = Project::new().setting("storage_key").setting("app_a").setting("app_a").route("Report", route).route("a", route).route("a", route).job("clean up", job).job("b", job).job("b", job).job("log_api_cleanup", job);
        assert_eq!(wrong.problems(), [
            "setting 'storage_key': a project's own setting is app_ and a name in lowercase letters, digits and _ (app_storage_key)",
            "setting 'app_a' is declared twice",
            "route 'Report': a route in code is named in lowercase letters, digits and _ (report_import)",
            "route 'a' is registered twice",
            "job 'clean up': a job is named in lowercase letters, digits and _ (cleanup)",
            "job 'b' is registered twice",
            "job 'log_api_cleanup' is Electron's own: a project's job needs a name of its own",
        ]);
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
