// What a project's own program may use of Electron, and all of it: every name here is public at
// the crate's root (`electron::Project`), and nothing else of Electron is. It is kept stable: a
// name is added with a minor version and changed only with a major one.
//
// A project with code is a program of its own that names its settings, its routes in code and
// its jobs, and starts Electron:
//
//     fn main() {
//         electron::Project::new()
//             .setting("app_storage_key")
//             .route("report_import", route::report::import)
//             .job("cleanup", 3600, job::cleanup)
//             .start();
//     }
//
// Nothing here adds a route by itself. A route in code is served only through its entry in
// `api.json`, which names it (`"code": "report_import"`), so it is checked by the one middleware
// like every route before it runs; a function registered that no entry names stops the start.
// Electron's own routes are added the same way (`router/mod.rs`): each is a function of the same
// shape, named by its entry. What only they need of a request (`pub(crate)` below) and the
// middleware are not reachable from a project.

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

use crate::constant::{ENV_APP_KEY_PREFIX, JOB_EVERY_SEC_MIN};
use crate::function::route::Route;
use crate::router::input::{Kind, Place};
use crate::{App, AppState};

// A route in code and a job, as the program gave them: any `async fn` of the right shape.
// Electron's own routes are of the same type.
pub(crate) type Handler = Arc<dyn Fn(Call) -> Pin<Box<dyn Future<Output = Result<Answer, Failure>> + Send>> + Send + Sync>;
pub(crate) type JobHandler = Arc<dyn Fn(Job) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send>> + Send + Sync>;

/// A project's program: what it declares, then `start`. The files-only program `electron` is
/// `Project::new().start()`.
#[derive(Default)]
pub struct Project {
    pub(crate) setting: Vec<String>,
    pub(crate) route: Vec<(String, Handler)>,
    pub(crate) job: Vec<(String, u64, JobHandler)>,
}

impl Project {
    /// A project that declares nothing yet.
    pub fn new() -> Project {
        Project::default()
    }

    /// Declares a setting of the project's own: a key of `.env` that starts with `app_`. It is
    /// then required there, and read with `Call::setting` and `Job::setting`.
    pub fn setting(mut self, name: &str) -> Project {
        self.setting.push(name.to_string());
        self
    }

    /// Registers a route in code under the name one entry of `api.json` gives as its `code`.
    /// `handler` is an `async fn(Call) -> Result<Answer, Failure>`.
    pub fn route<Function, Running>(mut self, name: &str, handler: Function) -> Project
    where
        Function: Fn(Call) -> Running + Send + Sync + 'static,
        Running: Future<Output = Result<Answer, Failure>> + Send + 'static,
    {
        self.route.push((name.to_string(), Arc::new(move |call| Box::pin(handler(call)))));
        self
    }

    /// Registers a job: `handler`, an `async fn(Job) -> Result<(), String>`, runs when the
    /// server listens and then every `every_sec` seconds, never twice at once.
    pub fn job<Function, Running>(mut self, name: &str, every_sec: u64, handler: Function) -> Project
    where
        Function: Fn(Job) -> Running + Send + Sync + 'static,
        Running: Future<Output = Result<(), String>> + Send + 'static,
    {
        self.job.push((name.to_string(), every_sec, Arc::new(move |job| Box::pin(handler(job)))));
        self
    }

    /// Starts the server and serves until it is asked to stop; the process then ends. Anything
    /// wrong in what was declared or in the project's files ends it at once, named.
    pub fn start(self) -> ! {
        let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
            Ok(runtime) => runtime,
            Err(error) => crate::start::stop(&[format!("the runtime cannot be started: {error}")]),
        };
        runtime.block_on(crate::start::run(self));
        std::process::exit(0)
    }

    // What is wrong in what the program declared, every problem named.
    pub(crate) fn problems(&self) -> Vec<String> {
        let is_name = |name: &str| name.starts_with(|letter: char| letter.is_ascii_lowercase()) && name.chars().all(|letter| letter.is_ascii_lowercase() || letter.is_ascii_digit() || letter == '_');
        let mut errors = Vec::new();
        for (position, name) in self.setting.iter().enumerate() {
            if !name.strip_prefix(ENV_APP_KEY_PREFIX).is_some_and(is_name) {
                errors.push(format!("setting '{name}': a project's own setting is {ENV_APP_KEY_PREFIX} and a name in lowercase letters, digits and _ ({ENV_APP_KEY_PREFIX}storage_key)"));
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
        for (position, (name, every_sec, _)) in self.job.iter().enumerate() {
            if !is_name(name) {
                errors.push(format!("job '{name}': a job is named in lowercase letters, digits and _ (cleanup)"));
            }
            if self.job[..position].iter().any(|(earlier, _, _)| earlier == name) {
                errors.push(format!("job '{name}' is registered twice"));
            }
            if *every_sec < JOB_EVERY_SEC_MIN {
                errors.push(format!("job '{name}': it runs every {JOB_EVERY_SEC_MIN} second or more, not every {every_sec}"));
            }
        }
        errors
    }
}

/// A connection of Electron's pool, for the queries and transactions of `tokio_postgres`
/// (`electron::tokio_postgres`). It goes back to the pool when dropped. Its statements are
/// stopped past Electron's time limits; never `SET` anything on it outside a transaction.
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

// A setting of the project's own. One the program did not declare is a mistake in the program,
// said where it is made: a declared one is always there, since the start checked it.
fn setting<'a>(app: &'a AppState, name: &str, asking: &str) -> &'a str {
    match app.setting.get(name) {
        Some(value) => value,
        None => panic!("{asking} asked for the setting '{name}', which the program did not declare (.setting(\"{name}\"))"),
    }
}

/// One request to a route in code, after the middleware let it through and its inputs were
/// checked against the route's `input`.
pub struct Call {
    app: App,
    route: Arc<Route>,
    user: Option<User>,
    // the declared values, in the order of the route's input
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

    // Where a name of the route's input is held. A name that is not there, or asked for as
    // another kind than its datatype, is a mistake in the program: it crashes the call (500),
    // printed with its file and line, so the first test of the route finds it.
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

    // The value sent under a name of the route's input.
    fn sent(&self, name: &str, kind: &[Kind], asked: &str) -> Option<&Value> {
        self.input[self.position(name, kind, asked)].as_ref()
    }

    /// A text input (`text`, `date`, `timestamptz`, `uuid`); `None` when it was not sent.
    pub fn text(&self, name: &str) -> Option<&str> {
        self.sent(name, &[Kind::Text], "text").and_then(Value::as_str)
    }

    /// A whole number input (`smallint`, `integer`, `bigint`), within its datatype's range.
    pub fn int(&self, name: &str) -> Option<i64> {
        self.sent(name, &[Kind::Int], "a whole number").and_then(Value::as_i64)
    }

    /// A number input (`numeric`, `double precision`, or a whole number).
    pub fn number(&self, name: &str) -> Option<f64> {
        self.sent(name, &[Kind::Number, Kind::Int], "a number").and_then(Value::as_f64)
    }

    /// A `boolean` input.
    pub fn flag(&self, name: &str) -> Option<bool> {
        self.sent(name, &[Kind::Bool], "true or false").and_then(Value::as_bool)
    }

    /// Any input as its JSON value: the way to read a list (`text[]`, `integer[]`, `bigint[]`)
    /// and a `jsonb` input.
    pub fn value(&self, name: &str) -> Option<&Value> {
        self.sent(name, &[], "")
    }

    /// The other keys of the JSON body, on a route whose input has `*`: each as it was sent, a
    /// null too. The route checks them itself. Empty on any other route.
    pub fn rest(&self) -> &Map<String, Value> {
        &self.rest
    }

    /// The request's body as sent, on a route with a `file` input; `None` when it was empty.
    pub fn file(&self) -> Option<&[u8]> {
        if !self.route.input.taken.iter().any(|taken| taken.place == Place::File) {
            panic!("route '{}' asked for its file, and its input has none", self.route.key);
        }
        self.file.as_deref()
    }

    /// The caller: `Some` exactly when the route's entry has `is_token: true`.
    pub fn user(&self) -> Option<&User> {
        self.user.as_ref()
    }

    /// A setting the program declared (`Project::setting`).
    pub fn setting(&self, name: &str) -> &str {
        setting(&self.app, name, &format!("route '{}'", self.route.key))
    }

    /// A connection of Electron's pool; 503 when Postgres cannot be reached.
    pub async fn postgres(&self) -> Result<Postgres, Failure> {
        postgres(&self.app).await.map_err(|error| {
            eprintln!("electron: route '{}': {error}", self.route.key);
            Failure::new(StatusCode::SERVICE_UNAVAILABLE, "postgres cannot be reached")
        })
    }

    // What only Electron's own routes use of a request: what every request shares, the route's
    // key (the name of its rules in `access.json`), the request's headers (a kept answer, the
    // refresh token), who connected (PgWeb), and a value, the open body's keys or the file taken
    // out whole, so none is copied on its way to the function that uses it.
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
    /// What Postgres refused, as Electron answers it for a route in SQL: a value it cannot read,
    /// a rule of a table or a `RAISE` is 400 with its words; what the statement refused itself
    /// (`electron_refuse(404, 'task not found')`) is that status with its words; anything else
    /// is printed and answered 500 without them. For `.map_err(Failure::postgres)?`.
    pub fn postgres(error: tokio_postgres::Error) -> Failure {
        crate::router::response::refused("a route in code", &error)
    }
}

/// What a route in code answers.
pub struct Answer(Result<axum::response::Response, String>);

impl Answer {
    /// Electron's one shape, `{"status": 1, "message": <message>}`, from anything that is
    /// written as JSON (`serde_json::json!`, a `serde::Serialize` struct, a text, a number).
    pub fn json<Message: serde::Serialize>(message: Message) -> Answer {
        Answer(serde_json::to_vec(&message).map(crate::router::response::ok_raw).map_err(|error| format!("its answer cannot be written as JSON: {error}")))
    }

    /// Bytes sent as they are, with their content type (`text/csv; charset=utf-8`). With a
    /// `name` the answer is a download of that file name, and is never kept by the cache.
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

    // An answer one of Electron's own routes made itself: sent as it is.
    pub(crate) fn ready(response: axum::response::Response) -> Answer {
        Answer(Ok(response))
    }

    // An answer that could not be made is a mistake in the program: printed, and answered 500.
    pub(crate) fn response(self, route: &str) -> crate::router::response::Answer {
        self.0.map_err(|error| {
            eprintln!("electron: route '{route}': {error}");
            Failure::new(StatusCode::INTERNAL_SERVER_ERROR, "something went wrong")
        })
    }
}

/// One run of a job.
pub struct Job {
    pub(crate) app: App,
    pub(crate) name: String,
}

impl Job {
    /// A setting the program declared (`Project::setting`).
    pub fn setting(&self, name: &str) -> &str {
        setting(&self.app, name, &format!("job '{}'", self.name))
    }

    /// A connection of Electron's pool.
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

    async fn job(_job: Job) -> Result<(), String> {
        Ok(())
    }

    // A plain `async fn` is a route and a job, and what is declared wrongly is all named.
    #[test]
    fn what_a_program_declares_is_checked() {
        assert!(Project::new().setting("app_storage_key").route("report_import", route).job("cleanup", 3600, job).problems().is_empty());
        let wrong = Project::new().setting("storage_key").setting("app_a").setting("app_a").route("Report", route).route("a", route).route("a", route).job("clean up", 0, job).job("b", 5, job).job("b", 5, job);
        assert_eq!(wrong.problems(), [
            "setting 'storage_key': a project's own setting is app_ and a name in lowercase letters, digits and _ (app_storage_key)",
            "setting 'app_a' is declared twice",
            "route 'Report': a route in code is named in lowercase letters, digits and _ (report_import)",
            "route 'a' is registered twice",
            "job 'clean up': a job is named in lowercase letters, digits and _ (cleanup)",
            "job 'clean up': it runs every 1 second or more, not every 0",
            "job 'b' is registered twice",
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
        // what cannot be an answer is the program's mistake: 500, never a broken answer
        for wrong in [Answer::file("a", "text/\ncsv", None), Answer::file("a", "text/csv", Some("a\"b.csv")), Answer::file("a", "text/csv", Some(""))] {
            assert_eq!(wrong.response("GET /a").err().map(|failure| failure.0), Some(StatusCode::INTERNAL_SERVER_ERROR));
        }
    }
}
