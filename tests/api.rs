// Starts the built server and calls it. Most tests run in the repo root (empty project, packed files) with its `.env`: its database must be a throwaway one, never real.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const START_TIMEOUT_SEC: u64 = 60;
// first stderr line of every command but `guide`, `--json` too
const INTRODUCED: &str = concat!("electron ", env!("CARGO_PKG_VERSION"), ": this project's rules are in 'electron guide'\n");
const TOKEN_SECRET_KEY: &str = "0123456789abcdef0123456789abcdef";

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

// a started server's stderr, by port
fn server_said(port: u16) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("electron-test-{}-{port}.err", std::process::id()))
}

// first port a test takes; each takes its own from here up (`free_port`)
const PORT_FIRST: u16 = 18100;

// a port no other test of this run took and nothing listens on now
fn free_port() -> u16 {
    static NEXT: AtomicU16 = AtomicU16::new(PORT_FIRST);
    loop {
        let port = NEXT.fetch_add(1, Ordering::Relaxed);
        if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

// `--json`: stdout says one object once listening, which proves the server on the port is this one; stderr kept, so a failed start says why
fn spawn(command: &mut Command, port: u16) -> Server {
    let said = std::fs::File::create(server_said(port)).expect("the file for the server's words is made");
    Server(command.arg("--json").env("PORT", port.to_string()).stdout(Stdio::piped()).stderr(said).spawn().expect("the server binary starts"))
}

// panics with the server's output if it ended or did not say it listens in time
fn wait_until_listening(port: u16, server: &mut Server) {
    let stdout = server.0.stdout.take().expect("the server's stdout is piped");
    let (sender, ready) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut reader = std::io::BufReader::new(stdout);
        let mut line = String::new();
        let _ = std::io::BufRead::read_line(&mut reader, &mut line);
        let _ = sender.send(line);
        // read to its end, so the server never writes to a closed pipe
        let _ = std::io::copy(&mut reader, &mut std::io::sink());
    });
    let said = || std::fs::read_to_string(server_said(port)).unwrap_or_default();
    match ready.recv_timeout(Duration::from_secs(START_TIMEOUT_SEC)) {
        Ok(line) if line == format!("{{\"ok\":true,\"port\":{port}}}\n") => {}
        Ok(line) => panic!("the server on port {port} ended at its start: {line}{}", said()),
        Err(_) => panic!("the server on port {port} did not start within {START_TIMEOUT_SEC} seconds: is the root's .env present and Postgres running? It printed: {}", said()),
    }
    let _ = std::fs::remove_file(server_said(port));
}

fn request(port: u16, method: &str, path: &str) -> (u16, String) {
    send(port, method, path, &[], "")
}

fn send(port: u16, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> (u16, String) {
    let (head, body) = fetch(port, method, path, headers, body);
    let code = head.split(' ').nth(1).expect("a status code").parse().expect("a numeric status code");
    (code, String::from_utf8(body).expect("a body in UTF-8"))
}

// status line and headers only
fn head_of(port: u16, path: &str, headers: &[(&str, &str)]) -> String {
    fetch(port, "GET", path, headers, "").0
}

// one request on its own connection (`Connection: close`) read to its end: the head (status line and headers) and
// the body's bytes, a chunked one joined
fn fetch(port: u16, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> (String, Vec<u8>) {
    let extra: String = headers.iter().map(|(name, value)| format!("{name}: {value}\r\n")).collect();
    let request = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    let mut tries = 0;
    let response = loop {
        let mut response = Vec::new();
        let sent = TcpStream::connect(("127.0.0.1", port)).and_then(|mut stream| {
            // a server refusing a request before its body is read may close while the body is still sent: its answer is read all the same
            if let Err(error) = stream.write_all(request.as_bytes())
                && !matches!(error.kind(), std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::BrokenPipe) {
                    return Err(error);
                }
            stream.read_to_end(&mut response)
        });
        match sent {
            Ok(_) => break response,
            // a request refused before its body is read (no token, rate limit) may be reset under the answer: with
            // no byte of an answer read, the route never ran, so it is sent again
            Err(error) if response.is_empty() && tries < 3 && matches!(error.kind(), std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::BrokenPipe) => tries += 1,
            Err(error) => panic!("{method} {path}: {error}"),
        }
    };
    let end = response.windows(4).position(|part| part == b"\r\n\r\n").expect("a response has a head and a body");
    let (head, mut rest) = (String::from_utf8_lossy(&response[..end]).to_string(), &response[end + 4..]);
    if !head.to_lowercase().contains("transfer-encoding: chunked") {
        return (head, rest.to_vec());
    }
    // chunked: hex size, CRLF, that many bytes, CRLF; size 0 ends it
    let mut joined = Vec::new();
    loop {
        let line = rest.windows(2).position(|part| part == b"\r\n").expect("a chunk size line");
        let size = usize::from_str_radix(std::str::from_utf8(&rest[..line]).expect("a chunk size"), 16).expect("a chunk size in hex");
        if size == 0 {
            return (head, joined);
        }
        joined.extend_from_slice(&rest[line + 2..line + 2 + size]);
        rest = &rest[line + 2 + size + 2..];
    }
}

const PROJECT: &str = env!("CARGO_MANIFEST_DIR");
const PROJECT_ENV: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/.env");

// run in the repo root (empty project), with its `.env`
fn electron() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_electron"));
    command.current_dir(PROJECT);
    command
}

fn postgres_url() -> String {
    let text = std::fs::read_to_string(PROJECT_ENV).expect("the project's .env");
    text.lines().find_map(|line| line.strip_prefix("config_postgres_url=")).expect("config_postgres_url in .env").trim().to_string()
}

// the database a URL names (in its path)
fn database_of(postgres_url: &str) -> String {
    let address = postgres_url.split('?').next().expect("a URL");
    address.rsplit_once('/').expect("the database is named in the URL's path").1.to_string()
}

// separate database `<database>_<name>` on the same server, made when missing: for tests holding
// long transactions or blocking connections, which in the tests' database would stall every other
// test's start (its CREATE INDEX CONCURRENTLY waits for them)
fn postgres_url_apart(name: &str) -> String {
    static MADE: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let url = postgres_url();
    let (address, options) = url.split_once('?').map_or((url.as_str(), None), |(address, options)| (address, Some(options)));
    let server = address.rsplit_once('/').expect("the database is named in config_postgres_url").0;
    let apart = format!("{}_{name}", database_of(&url));
    let mut made = MADE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if !made.contains(&apart) {
        if sql(&format!("SELECT count(*) FROM pg_database WHERE datname = '{apart}'")) == ["0"] {
            sql(&format!("CREATE DATABASE \"{apart}\""));
        }
        made.push(apart.clone());
    }
    format!("{server}/{apart}{}", options.map(|options| format!("?{options}")).unwrap_or_default())
}

// every server sets the root password from .env, so all share it; the test changing it runs on a database of its own
fn root_token(port: u16) -> String {
    let (_, root) = call(port, "POST", "/login", None, json!({"username": "admin", "password": root_password(), "role": 1}));
    root["message"]["access_token"].as_str().unwrap_or_else(|| panic!("no token: {root}")).to_string()
}

fn root_password() -> String {
    let text = std::fs::read_to_string(PROJECT_ENV).expect("the project's .env");
    text.lines().find_map(|line| line.strip_prefix("config_root_user_password=")).expect("config_root_user_password in .env").trim().to_string()
}

// first column of each row, as text
fn sql(query: &str) -> Vec<String> {
    sql_try(query).expect("the query runs")
}

// Err: the database's refusal message
fn sql_try(query: &str) -> Result<Vec<String>, String> {
    sql_try_on(&postgres_url(), query)
}

fn sql_on(postgres_url: &str, query: &str) -> Vec<String> {
    sql_try_on(postgres_url, query).expect("the query runs")
}

fn sql_try_on(postgres_url: &str, query: &str) -> Result<Vec<String>, String> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    runtime.block_on(async {
        let (client, connection) = tokio_postgres::connect(postgres_url, tokio_postgres::NoTls).await.expect("the test database answers");
        tokio::spawn(connection);
        let rows = client.simple_query(query).await.map_err(|error| error.as_db_error().map_or(error.to_string(), |error| error.message().to_string()))?;
        Ok(rows.iter().filter_map(|message| if let tokio_postgres::SimpleQueryMessage::Row(row) = message { Some(row.get(0).unwrap_or("").to_string()) } else { None }).collect())
    })
}

// a command run to its end: exit code, stdout, stderr
fn ran(command: &mut Command) -> (Option<i32>, String, String) {
    let output = command.output().expect("the server binary starts");
    (output.status.code(), String::from_utf8_lossy(&output.stdout).to_string(), String::from_utf8_lossy(&output.stderr).to_string())
}

// a role 2 user signed up (password `password-1`; signup open to role 2, as `Deployment` writes it): access token and id
fn user_made(port: u16, username: &str) -> (String, i64) {
    let (code, pair) = call(port, "POST", "/signup", None, json!({"username": username, "password": "password-1", "role": 2}));
    assert_eq!(code, 200, "{pair}");
    let token = pair["message"]["access_token"].as_str().unwrap().to_string();
    let id = call(port, "GET", "/my/profile", Some(&token), Value::Null).1["message"]["id"].as_i64().unwrap();
    (token, id)
}

// `<prefix>_<nanoseconds now>`: names a test's rows apart from every other run's
fn mark(prefix: &str) -> String {
    format!("{prefix}_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos())
}

// users are never deleted by a route (a guard refuses it): a test removes its own so, the guard back on after
fn users_delete(filter: &str) -> String {
    format!("BEGIN; ALTER TABLE users DISABLE TRIGGER electron_delete_disabled; DELETE FROM users WHERE {filter}; ALTER TABLE users ENABLE TRIGGER electron_delete_disabled; COMMIT")
}

// a key that says nothing is left out, as `schema.json` must be written
fn column(name: &str, datatype: &str, is_not_null: bool, default: Option<&str>) -> Value {
    let mut column = json!({"name": name, "datatype": datatype});
    if is_not_null {
        column["is_not_null"] = json!(true);
    }
    if let Some(default) = default {
        column["default"] = json!(default);
    }
    column
}

fn table(columns: Vec<Value>) -> Value {
    json!({"column": columns})
}

fn schema(tables: Value) -> Value {
    json!({"table": tables})
}

// one text column, no rule or guard
fn schema_plain(table_name: &str) -> String {
    schema(json!({table_name: table(vec![column("name", "text", true, None)])})).to_string()
}

// Electron's api.json as a project may write it: the work keys are not a project's to write
fn api_shipped() -> Value {
    let mut api: Value = serde_json::from_str(include_str!("../api.json")).unwrap();
    for entry in api.as_object_mut().unwrap().values_mut() {
        for work in ["sql", "code", "input", "is_one_row"] {
            entry.as_object_mut().unwrap().remove(work);
        }
    }
    api
}

// `access` for table `test` on /public, /private, /my object routes, which otherwise reach no table
// (an /admin object route reaches every table of the project's)
fn access_tried(route: &str) -> Option<Value> {
    let tier = route.split('/').nth(1)?;
    // group and export take the read's tables
    if !["public", "private", "my"].contains(&tier) || !route.contains("/object-") || route.contains("/object-group/") || route.contains("/object-export/") {
        return None;
    }
    // every column; /my rows are the caller's by `created_by_id`, which `test` has
    let rule = if route.contains("/object-create/") { json!({"buffer_rows": 100}) } else { json!({}) };
    Some(json!({"test": rule}))
}

// logging off on every route, so a schema without log_api can start
fn api_unlogged() -> Value {
    let mut api = api_shipped();
    for (key, entry) in api.as_object_mut().unwrap() {
        entry["is_unlogged"] = json!(true);
        if let Some(access) = access_tried(key) {
            entry["access"] = access;
        }
        // shared group routes ship cached a few seconds; tests read counts right after writes
        if key.ends_with("/public/object-group/{table}") || key.ends_with("/private/object-group/{table}") {
            entry["cache"] = Value::Null;
        }
        // public object routes ship off (nothing open by accident); tests call them
        if key.contains(" /public/object-") {
            entry["is_off"] = json!(false);
        }
        // api-usage and monitor need `log_api`
        if ["GET /my/api-usage", "GET /admin/monitor"].contains(&key.as_str()) {
            entry["is_off"] = json!(true);
        }
        // the private user read ships off; tests call it
        if key == "GET /private/user-read" {
            entry["is_off"] = json!(false);
        }
    }
    api
}

// the empty project: every table and route is Electron's (its `test` a column of most kinds)
const SCHEMA_EMPTY: &str = "{}";
// the tests' own table `letter`, beside Electron's: two owner columns, written by object routes (Electron's `message` is
// written by its own routes alone)
const SCHEMA_LETTER: &str = include_str!("schema.json");
const ACCESS_EMPTY: &str = "{}";

// every route's `access` as `api_unlogged` writes it: the whole a test changes part of
fn access_whole() -> Value {
    let api = api_unlogged();
    Value::Object(api.as_object().unwrap().iter().filter_map(|(route, entry)| entry.get("access").map(|rule| (route.clone(), rule.clone()))).collect())
}

// own empty folder, no .env: secrets come from the environment, every other setting from its settings.json
struct Deployment {
    folder: PathBuf,
    // `electron`, or a project's own binary
    program: PathBuf,
    is_read_only: bool,
    cors_origin: Value,
    root_page: Value,
    // settings.json as copied in, never written (Electron's own, in a copy of its repo root)
    is_settings_kept: bool,
    // settings.json values over the base (`settings`) by path (`limit.read_limit_max`); null removes the key
    setting: Vec<(&'static str, Value)>,
    // environment keys beside the three secrets: a project's declared secret `app_<name>`
    secret: Vec<(&'static str, &'static str)>,
    // api.json source: entries, plus `access` laid in by route
    api: std::cell::RefCell<String>,
    access: std::cell::RefCell<String>,
    // api.json written exactly as given (`api_as_is`): a refusal the layout would hide
    is_api_as_is: std::cell::Cell<bool>,
}

impl Deployment {
    fn new(name: &str) -> Deployment {
        let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
        // emptied every run: leftovers would change results
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let deployment = Deployment { folder, program: PathBuf::from(env!("CARGO_BIN_EXE_electron")), is_read_only: false, cors_origin: json!([]), root_page: json!("api"), is_settings_kept: false, setting: Vec::new(), secret: Vec::new(), api: std::cell::RefCell::new("{}".to_string()), access: std::cell::RefCell::new(ACCESS_EMPTY.to_string()), is_api_as_is: std::cell::Cell::new(false) };
        deployment.api(&api_unlogged().to_string());
        deployment.access(ACCESS_EMPTY);
        deployment
    }

    // resets access: every route keeps Electron's
    fn schema(&self, text: &str) {
        std::fs::write(self.folder.join("schema.json"), text).unwrap();
        self.access(ACCESS_EMPTY);
    }

    // `access` by route, laid into api.json entries (made if missing); unnamed routes keep theirs or Electron's
    fn access(&self, text: &str) {
        *self.access.borrow_mut() = text.to_string();
        self.api_write();
    }

    fn api(&self, text: &str) {
        self.is_api_as_is.set(false);
        *self.api.borrow_mut() = text.to_string();
        self.api_write();
    }

    fn api_as_is(&self, text: &str) {
        self.is_api_as_is.set(true);
        *self.api.borrow_mut() = text.to_string();
        self.api_write();
    }

    // entries as-is when not an object (so invalid JSON or a duplicate key reaches the server), else with each
    // `access` laid in and written as a project writes it: a key at Electron's own value left out, an entry left empty dropped
    fn api_write(&self) {
        let (api, access) = (self.api.borrow(), self.access.borrow());
        let text = match (serde_json::from_str::<Value>(&api), serde_json::from_str::<Value>(&access)) {
            (Ok(Value::Object(mut entries)), Ok(Value::Object(rules))) if !self.is_api_as_is.get() => {
                for (route, rule) in rules {
                    entries.entry(route).or_insert_with(|| json!({}))["access"] = rule;
                }
                let electron: serde_json::Map<String, Value> = serde_json::from_str(include_str!("../api.json")).unwrap();
                for (route, entry) in entries.iter_mut() {
                    if let (Some(known), Some(entry)) = (electron.get(route), entry.as_object_mut()) {
                        entry.retain(|key, value| known.get(key) != Some(value) && !(known.get(key).is_none() && (value.is_null() || *value == json!(false))));
                    }
                }
                entries.retain(|route, entry| !electron.contains_key(route) || entry.as_object().is_none_or(|entry| !entry.is_empty()));
                Value::Object(entries).to_string()
            }
            _ => api.clone(),
        };
        std::fs::write(self.folder.join("api.json"), text).unwrap();
    }

    // only what is not Electron's default (signup open to role 2, Electron's jobs off), then `setting` over it
    fn settings(&self) -> Value {
        let mut server = serde_json::Map::new();
        for (key, value, default) in [("cors_origin", &self.cors_origin, json!([])), ("is_read_only", &json!(self.is_read_only), json!(false)), ("root_page", &json!(self.root_page), json!("api"))] {
            if *value != default {
                server.insert(key.to_string(), value.clone());
            }
        }
        let mut file = json!({
            "user": {"signup_role": [2]},
            "job": {"log_api_cleanup": {"schedule": "off"}, "job_run_cleanup": {"schedule": "off"}}
        });
        if !server.is_empty() {
            file["server"] = Value::Object(server);
        }
        // a path of any depth; the last key set, or removed by null (but a `root_page`'s)
        for (at, value) in &self.setting {
            let mut keys: Vec<&str> = at.split('.').collect();
            let last = keys.pop().expect("a setting's path");
            let mut place = &mut file;
            for key in keys {
                place = place.as_object_mut().expect("an object of settings.json").entry(key.to_string()).or_insert_with(|| json!({}));
            }
            let place = place.as_object_mut().expect("an object of settings.json");
            if value.is_null() { place.remove(last); } else { place.insert(last.to_string(), value.clone()); }
        }
        // a group a removal empties is left out, as a project leaves it
        file.as_object_mut().expect("settings.json is an object").retain(|_, group| !group.as_object().is_some_and(serde_json::Map::is_empty));
        file
    }

    fn command(&self, postgres_url: &str) -> Command {
        if !self.is_settings_kept {
            std::fs::write(self.folder.join("settings.json"), self.settings().to_string()).unwrap();
        }
        let mut command = Command::new(&self.program);
        command
            .current_dir(&self.folder)
            .env_clear()
            .env("config_postgres_url", postgres_url)
            .env("config_token_secret_key", TOKEN_SECRET_KEY)
            .env("config_root_user_password", root_password())
            .envs(self.secret.iter().copied());
        command
    }

    // stops when dropped
    fn serve(&self, port: u16) -> Server {
        self.serve_on(port, &postgres_url())
    }

    fn serve_on(&self, port: u16, postgres_url: &str) -> Server {
        let mut server = spawn(&mut self.command(postgres_url), port);
        wait_until_listening(port, &mut server);
        server
    }

    // startup succeeded: listens, then stops
    fn starts(&self, port: u16) {
        self.serve(port);
    }

    // for a startup that must stop: exit code and stderr after the introduction line
    fn stops(&self, postgres_url: &str) -> (Option<i32>, String) {
        let Output { status, stderr, .. } = self.command(postgres_url).output().expect("the server binary starts");
        let said = String::from_utf8_lossy(&stderr).to_string();
        let rest = said.strip_prefix(INTRODUCED).unwrap_or_else(|| panic!("the first line is not the introduction: {said}"));
        (status.code(), rest.to_string())
    }
}

#[test]
fn routes_answer() {
    let port = free_port();
    let mut _server = spawn(&mut electron(), port);
    wait_until_listening(port, &mut _server);
    // `/` is the project's choice (root_page): the API page by default
    let (code, root) = request(port, "GET", "/");
    assert!(code == 200 && root.contains("pagesMenu"));
    assert_eq!(request(port, "GET", "/health"), (200, r#"{"status":1,"message":"ok"}"#.to_string()));
    // a page's first read: version, signup roles (the repo root runs at Electron's defaults: none), labels
    let (code, info) = call(port, "GET", "/info", None, Value::Null);
    let mut said = info["message"].clone();
    // permissions by id; a route needing none (`/my/profile`, 9) is absent
    let permission = said.as_object_mut().unwrap().remove("permission").unwrap();
    // limits a page checks before a call
    let limit = said.as_object_mut().unwrap().remove("limit").unwrap();
    assert_eq!(limit, json!({"read_limit_default": 100, "read_limit_max": 1000, "read_answer_mb": 16, "export_row_max": 1_000_000, "static_mb_max": 64, "route_file_mb_max": 10, "password_length_min": 8, "password_length_max": 200, "request_body_bytes_max": 2_097_152, "import_row_max": 100_000, "import_body_bytes_max": 52_428_800, "route_file_bytes_max": 10_485_760}));
    assert!(permission["18"] == "PUT /admin/user-permission-update" && permission["55"] == "PUT /admin/user-role-update" && permission["12"] == "PUT /admin/user-update" && permission.get("9").is_none(), "{permission}");
    assert_eq!((code, said), (200, json!({"version": env!("CARGO_PKG_VERSION"), "signup_role": [], "label": {"users": {"role": {"1": "Admin"}}, "test": {"status": {"1": "Active", "2": "Closed"}}, "job_run": {"started_by": {"1": "Schedule", "2": "Manual"}, "status": {"1": "Running", "2": "Ok", "3": "Error"}}}, "public": {}})));
    // one failure shape
    assert_eq!(request(port, "GET", "/nothing"), (404, r#"{"status":0,"message":"route not found"}"#.to_string()));
    assert_eq!(request(port, "POST", "/health"), (405, r#"{"status":0,"message":"method not allowed"}"#.to_string()));
    // Electron's routes take only what their input names (else refused; unsent body = nothing).
    // Pages, static files and `/` leave the query to the page; `/health` ignores it (probes).
    assert_eq!(request(port, "GET", "/info?probe=1"), (400, r#"{"status":0,"message":"'probe' is not accepted"}"#.to_string()));
    assert_eq!(request(port, "GET", "/health?probe=1"), (200, r#"{"status":1,"message":"ok"}"#.to_string()));
    assert_eq!((request(port, "GET", "/?task=5").0, request(port, "GET", "/page/api?task=5&task=6").0, request(port, "GET", "/static/nothing.js?v=2")), (200, 200, (404, r#"{"status":0,"message":"file not found"}"#.to_string())));
    assert_eq!(refused(port, "POST", "/login", None, Value::Null), (400, "'username' is required; 'password' is required; 'role' is required".to_string()));
    assert_eq!(refused(port, "POST", "/login?role=2", None, json!({"username": "admin", "password": "password-1"})), (400, "'role' is not accepted; 'role' is required".to_string()));
    assert_eq!(refused(port, "POST", "/token-refresh", None, json!({"refresh_token": "x"})), (400, "'refresh_token' is not accepted".to_string()));

    // every start sets the root user: id 1, argon2 hash
    assert_eq!(sql(ROOT_ROW), ["admin 1 true"]);
}

const ROOT_ROW: &str = "SELECT username || ' ' || role || ' ' || (password LIKE '$argon2id$%') FROM users WHERE id = 1";

// The .env password wins at every start, and a new one ends every session of the root user: rotating a leaked password locks
// its holder out. On a database of its own: the root sessions of the other tests stay.
#[test]
fn a_new_root_password_ends_the_root_users_sessions() {
    let port = free_port();
    const ROTATED: &str = "rotated-root-password-of-the-tests";
    let url = postgres_url_apart("root");
    let mut deployment = Deployment::new("root_password");
    deployment.schema(SCHEMA_EMPTY);
    let server = deployment.serve_on(port, &url);
    let login = |password: &str| call(port, "POST", "/login", None, json!({"username": "admin", "password": password, "role": 1}));
    let (code, pair) = login(&root_password());
    assert_eq!(code, 200, "{pair}");
    let tokens = |pair: &Value| (pair["message"]["access_token"].as_str().unwrap().to_string(), pair["message"]["refresh_token"].as_str().unwrap().to_string());
    let (access, refresh) = tokens(&pair);
    let ended = (401, "session ended: log in again".to_string());
    // a hash not of the .env password is replaced at the next start, and root's sessions end
    drop(server);
    sql_try_on(&url, "UPDATE users SET password = 'changed' WHERE id = 1").unwrap();
    let server = deployment.serve_on(port, &url);
    assert_eq!(sql_try_on(&url, ROOT_ROW).unwrap(), ["admin 1 true"]);
    assert_eq!(refused(port, "POST", "/token-refresh", Some(&refresh), Value::Null), ended);
    assert_eq!(refused(port, "GET", "/admin/user-read?limit=1", Some(&access), Value::Null), ended);
    let (access, refresh) = tokens(&login(&root_password()).1);
    // the same password at the next start: the session goes on
    drop(server);
    let server = deployment.serve_on(port, &url);
    assert_eq!(call(port, "POST", "/token-refresh", Some(&refresh), Value::Null).0, 200);
    // a new password: ended, and only the new one logs in
    drop(server);
    deployment.secret = vec![("config_root_user_password", ROTATED)];
    let _server = deployment.serve_on(port, &url);
    assert_eq!(refused(port, "POST", "/token-refresh", Some(&refresh), Value::Null), ended);
    assert_eq!(refused(port, "GET", "/admin/user-read?limit=1", Some(&access), Value::Null), ended);
    assert_eq!((login(&root_password()).0, login(ROTATED).0), (401, 200));
}

#[test]
fn unreachable_postgres_stops_startup() {
    let deployment = Deployment::new("unreachable");
    deployment.schema(&schema_plain("electron_test_none"));
    let (code, message) = deployment.stops("postgres://localhost:1/nothing");
    assert_eq!(code, Some(1));
    assert!(message.contains("electron: postgres cannot be reached"), "got: {message}");
}

#[test]
fn schema_file_problems_stop_startup() {
    let mut deployment = Deployment::new("schema_file");
    let (code, message) = deployment.stops(&postgres_url());
    assert_eq!(code, Some(1));
    assert!(message.contains("'schema.json' cannot be read"), "got: {message}");

    // a key written twice is refused (would keep only the last), in every file
    let twice = table(vec![column("name", "text", true, None)]).to_string();
    deployment.schema(&format!(r#"{{"table": {{"electron_test_none": {twice}, "electron_test_none": {twice}}}}}"#));
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains("electron: 'schema.json': not a valid schema: key 'electron_test_none' is written twice"), "got: {message}");
    deployment.schema(&schema_plain("electron_test_none"));
    deployment.api_as_is(r#"{"GET /my/profile": {"access": {"users": {}, "users": {}}}}"#);
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains("electron: 'api.json': not a valid api file: key 'users' is written twice"), "got: {message}");
    deployment.api(&api_unlogged().to_string());

    // a key that says nothing is written: named by its path, left out instead
    deployment.schema(&schema_plain("electron_test_none").replace(r#""datatype":"text""#, r#""datatype":"text","default":null"#));
    let (code, message) = deployment.stops(&postgres_url());
    assert_eq!(code, Some(1));
    assert!(message.contains("'schema.json': 'table.electron_test_none.column.name.default' says nothing (null, false, [] or {}): leave it out"), "got: {message}");

    deployment.schema(&schema(json!({"electron_test_none": table(vec![column("name", "varchar", true, None), column("deleted_at", "timestamptz", false, None)])})).to_string());
    let (code, message) = deployment.stops(&postgres_url());
    assert_eq!(code, Some(1));
    assert!(message.contains("datatype 'varchar' must be one of"), "got: {message}");
    // a label's column must exist and hold whole numbers
    deployment.schema(&schema(json!({"electron_test_none": table(vec![column("name", "text", true, None)])})).to_string());
    deployment.setting = vec![("label", json!({"electron_test_none": {"name": {"1": "One"}, "other": {"1": "One"}}}))];
    let named = deployment.stops(&postgres_url()).1;
    assert!(named.contains("'settings.json': 'label.electron_test_none.name': a column with labels holds whole numbers") && named.contains("'settings.json': 'label.electron_test_none.other': the table has no such column"), "got: {named}");
    deployment.setting = Vec::new();
    assert!(message.contains("column 'deleted_at' is not allowed"), "got: {message}");
    assert_eq!(sql("SELECT to_regclass('electron_test_none')::text IS NULL"), ["t"]);
}

#[test]
fn schema_is_applied_and_only_adds() {
    let port = free_port();
    const COLUMNS: &str = "SELECT string_agg(column_name || ' ' || data_type || ' ' || is_nullable, ', ' ORDER BY ordinal_position) FROM information_schema.columns WHERE table_name = 'electron_test_apply'";
    const CLEAN: &str = "DROP VIEW IF EXISTS electron_test_apply_view; DROP TABLE IF EXISTS electron_test_apply, electron_test_replica";
    sql(CLEAN);
    let mut deployment = Deployment::new("schema_apply");
    let id = json!("id");
    let fixed = || vec![id.clone(), json!("updated_at")];

    // missing table created with exactly its columns, rules and guards
    let mut columns = fixed();
    columns.extend([column("name", "text", true, None), column("score", "smallint", false, Some("1"))]);
    let mut first = table(columns);
    // unique and index may be partial: `where`
    first["unique"] = json!([{"column": ["name"]}, {"column": ["score"], "where": "score = 5"}]);
    first["index"] = json!([{"method": "btree", "on": "lower(name)"}, {"method": "btree", "on": "score", "where": "score > 1"}]);
    first["check"] = json!({"electron_test_apply_score": "score between 1 and 5"});
    deployment.schema(&schema(json!({"electron_test_apply": first})).to_string());
    deployment.starts(port);
    let created = "id bigint NO, updated_at timestamp with time zone YES, name text NO, score smallint YES";
    assert_eq!(sql(COLUMNS), [created]);
    // written SQL (an expression, a `where`) adds a hash of it to the name
    const INDEXES: &str = "SELECT regexp_replace(indexname::text, '_[0-9a-f]{8}$', '') FROM pg_indexes WHERE tablename = 'electron_test_apply' ORDER BY 1";
    assert_eq!(sql(INDEXES), ["electron_test_apply_lower_name_id_btree", "electron_test_apply_name_unique", "electron_test_apply_pkey", "electron_test_apply_score_id_where_score_1_btree", "electron_test_apply_score_unique"]);
    assert_eq!(sql("SELECT count(*) FROM pg_indexes WHERE tablename = 'electron_test_apply' AND indexname ~ '_[0-9a-f]{8}$'"), ["3"]);
    assert_eq!(sql("SELECT string_agg(split_part(indexdef, ' WHERE ', 2), ' | ' ORDER BY split_part(indexdef, ' WHERE ', 2) COLLATE \"C\") FROM pg_indexes WHERE tablename = 'electron_test_apply' AND indexdef LIKE '% WHERE %'"), ["(score = 5) | (score > 1)"]);

    // restart: no change, rows kept
    sql("INSERT INTO electron_test_apply (name) VALUES ('first'), ('second'), ('third'), ('fourth')");
    deployment.starts(port);
    assert_eq!(sql(COLUMNS), [created]);
    assert_eq!(sql("SELECT id::text || ' ' || name || ' ' || score FROM electron_test_apply WHERE id = 1"), ["1 first 1"]);
    const WHERE: &str = "SELECT string_agg(split_part(indexdef, ' WHERE ', 2), ' | ' ORDER BY split_part(indexdef, ' WHERE ', 2) COLLATE \"C\") FROM pg_indexes WHERE tablename = 'electron_test_apply' AND indexdef LIKE '% WHERE %'";
    // another operator in a condition is another index: the old one removed, the new built
    first["index"] = json!([{"method": "btree", "on": "lower(name)"}, {"method": "btree", "on": "score", "where": "score < 1"}]);
    deployment.schema(&schema(json!({"electron_test_apply": first.clone()})).to_string());
    deployment.starts(port);
    assert_eq!(sql(WHERE), ["(score < 1) | (score = 5)"]);
    first["index"] = json!([{"method": "btree", "on": "lower(name)"}, {"method": "btree", "on": "score", "where": "score > 1"}]);
    deployment.schema(&schema(json!({"electron_test_apply": first.clone()})).to_string());
    deployment.starts(port);
    assert_eq!(sql(WHERE), ["(score = 5) | (score > 1)"]);
    // a unique rule the rows break: its build fails and stops the start, leaving an invalid index; once the rows are fixed
    // the next start removes it and builds it again
    let mut broken = first.clone();
    broken["unique"].as_array_mut().unwrap().push(json!({"column": ["score"]}));
    deployment.schema(&schema(json!({"electron_test_apply": broken})).to_string());
    let (code, message) = deployment.stops(&postgres_url());
    assert!(code == Some(1) && message.contains("index 'electron_test_apply_score_unique' cannot be built: ERROR 23505") && message.contains("the next start removes what was built and builds it again"), "got: {message}");
    assert_eq!(sql("SELECT indisvalid::text FROM pg_index WHERE indexrelid = 'electron_test_apply_score_unique'::regclass"), ["false"]);
    sql("UPDATE electron_test_apply SET score = id");
    deployment.starts(port);
    assert_eq!(sql("SELECT indisvalid::text || ' ' || obj_description(indexrelid, 'pg_class') FROM pg_index WHERE indexrelid = 'electron_test_apply_score_unique'::regclass"), ["true electron"]);
    deployment.schema(&schema(json!({"electron_test_apply": first.clone()})).to_string());
    deployment.starts(port);
    assert_eq!(sql("SELECT to_regclass('electron_test_apply_score_unique')::text IS NULL"), ["t"]);
    sql("UPDATE electron_test_apply SET score = 1");
    // an index of Electron's name without its mark (a build stopped before it): taken as Electron's; a guard whose definition
    // differs from Electron's (an older version's) made again
    sql("COMMENT ON INDEX electron_test_apply_name_unique IS NULL; COMMENT ON TRIGGER electron_truncate_disabled ON electron_test_apply IS 'electron: BEFORE DELETE'");
    deployment.starts(port);
    assert_eq!(sql("SELECT obj_description('electron_test_apply_name_unique'::regclass, 'pg_class')"), ["electron"]);
    assert_eq!(sql("SELECT obj_description(oid, 'pg_trigger') FROM pg_trigger WHERE tgname = 'electron_truncate_disabled' AND tgrelid = 'electron_test_apply'::regclass"), ["electron: BEFORE TRUNCATE ON {table} FOR EACH STATEMENT EXECUTE FUNCTION electron_refuse('truncate is disabled')"]);

    // Postgres enforces rules and guards
    assert_eq!(sql_try("INSERT INTO electron_test_apply (name) VALUES ('first')").unwrap_err(), r#"duplicate key value violates unique constraint "electron_test_apply_name_unique""#);
    assert!(sql_try("UPDATE electron_test_apply SET score = 7 WHERE id = 2").unwrap_err().contains(r#"violates check constraint "electron_test_apply_score""#));
    assert_eq!(sql("UPDATE electron_test_apply SET score = 5 WHERE id = 2 RETURNING updated_at IS NOT NULL"), ["t"]);
    // partial unique applies only to rows matching its condition
    assert!(sql_try("UPDATE electron_test_apply SET score = 5 WHERE id = 3").unwrap_err().starts_with(r#"duplicate key value violates unique constraint "electron_test_apply_score_unique_"#));
    assert_eq!(sql_try("TRUNCATE electron_test_apply").unwrap_err(), "electron_test_apply: truncate is disabled");
    sql("DELETE FROM electron_test_apply WHERE id > 2");
    // another service's additions stay untouched
    sql("CREATE INDEX electron_test_apply_other ON electron_test_apply (score); ALTER TABLE electron_test_apply ADD COLUMN other text, ADD CONSTRAINT electron_test_apply_other_check CHECK (other <> '')");

    // column renamed and added; default reset; changed check replaced; guard swapped; schema `sql` runs
    let mut columns = fixed();
    columns.extend([json!({"name": "title", "datatype": "text", "is_not_null": true, "old_name": "name"}), column("score", "smallint", false, Some("2")), column("joined_at", "timestamptz", false, None)]);
    let mut second = table(columns);
    second["check"] = json!({"electron_test_apply_score": "score between 1 and 10"});
    second["is_delete_disabled"] = json!(true);
    let mut changed = schema(json!({"electron_test_apply": second}));
    changed["sql"] = json!({"view": "CREATE OR REPLACE VIEW electron_test_apply_view AS SELECT id, title FROM electron_test_apply"});
    deployment.schema(&changed.to_string());
    deployment.starts(port);
    let renamed = format!("{}, other text YES, joined_at timestamp with time zone YES", created.replace("name text", "title text"));
    assert_eq!(sql("SELECT conname::text FROM pg_constraint WHERE conrelid = 'electron_test_apply'::regclass AND contype = 'c' ORDER BY 1"), ["electron_test_apply_other_check", "electron_test_apply_score"]);
    assert_eq!(sql(COLUMNS), std::slice::from_ref(&renamed));
    assert_eq!(sql("SELECT title FROM electron_test_apply_view ORDER BY id"), ["first", "second"]);
    assert_eq!(sql("UPDATE electron_test_apply SET score = 7 WHERE id = 2 RETURNING score"), ["7"]);
    assert_eq!(sql("INSERT INTO electron_test_apply (title) VALUES ('fifth') RETURNING score"), ["2"]);
    assert_eq!(sql_try("DELETE FROM electron_test_apply WHERE id = 2").unwrap_err(), "electron_test_apply: delete is disabled");
    // dropped unique and index removed; index Electron did not make stays
    assert_eq!(sql("SELECT indexname::text FROM pg_indexes WHERE tablename = 'electron_test_apply' ORDER BY 1"), ["electron_test_apply_other", "electron_test_apply_pkey"]);
    assert_eq!(sql("INSERT INTO electron_test_apply (title) VALUES ('first') RETURNING title"), ["first"]);
    // restart: renamed column found by new name
    deployment.starts(port);
    assert_eq!(sql(COLUMNS), std::slice::from_ref(&renamed));

    // existing column with other datatype stops startup; nothing applied
    let mut columns = fixed();
    columns.extend([column("title", "bigint", false, None), column("extra", "text", false, None)]);
    let wrong = table(columns);
    deployment.schema(&schema(json!({"electron_test_apply": wrong})).to_string());
    let (code, message) = deployment.stops(&postgres_url());
    assert_eq!(code, Some(1));
    assert!(message.contains("table 'electron_test_apply' column 'title' is (text, identity: null) in the database but (bigint, identity: null) in the schema: Electron never changes a column's datatype or identity"), "got: {message}");
    assert_eq!(sql(COLUMNS), std::slice::from_ref(&renamed));

    // caught before applying: index Postgres rejects; new is_not_null column without default on a table with rows
    let mut columns = fixed();
    columns.extend([column("title", "text", true, None), column("score", "smallint", false, Some("2")), column("joined_at", "timestamptz", false, None)]);
    let mut good = table(columns.clone());
    good["check"] = json!({"electron_test_apply_score": "score between 1 and 10"});
    good["is_delete_disabled"] = json!(true);
    let mut typo = good.clone();
    typo["index"] = json!([{"method": "btree", "on": "joined_at"}, {"method": "btree", "on": "nothing_here"}]);
    deployment.schema(&schema(json!({"electron_test_apply": typo})).to_string());
    let (code, message) = deployment.stops(&postgres_url());
    assert_eq!(code, Some(1));
    assert!(message.contains("table 'electron_test_apply' index on 'nothing_here, id' (btree) is not accepted: ERROR 42703: column \"nothing_here\" does not exist"), "got: {message}");
    assert_eq!(sql("SELECT count(*) FROM pg_indexes WHERE tablename = 'electron_test_apply'"), ["2"]);
    // same for a bad `where`, on index and unique
    typo["index"] = json!([{"method": "btree", "on": "joined_at", "where": "nothing_here = 1"}]);
    deployment.schema(&schema(json!({"electron_test_apply": typo})).to_string());
    let (_, message) = deployment.stops(&postgres_url());
    assert!(message.contains("table 'electron_test_apply' index on 'joined_at, id' (btree) where 'nothing_here = 1' is not accepted: ERROR 42703"), "got: {message}");
    typo.as_object_mut().unwrap().remove("index");
    typo["unique"] = json!([{"column": ["title"], "where": "nothing_here = 1"}]);
    deployment.schema(&schema(json!({"electron_test_apply": typo})).to_string());
    let (_, message) = deployment.stops(&postgres_url());
    assert!(message.contains("table 'electron_test_apply' unique where 'nothing_here = 1' is not accepted: ERROR 42703"), "got: {message}");
    // `on` is only the bracket contents: SQL closing them is refused at file read, before any database call
    typo.as_object_mut().unwrap().remove("unique");
    typo["index"] = json!([{"method": "btree", "on": "joined_at) WHERE (score = 1"}]);
    deployment.schema(&schema(json!({"electron_test_apply": typo})).to_string());
    let (code, message) = deployment.stops("postgres://localhost:1/nothing");
    assert!(code == Some(1) && message.contains("table 'electron_test_apply' index on 'joined_at) WHERE (score = 1' closes a bracket it did not open, or leaves one open"), "got: {message}");
    assert_eq!(sql("SELECT count(*) FROM pg_indexes WHERE tablename = 'electron_test_apply'"), ["2"]);
    let mut filled = good.clone();
    filled["column"].as_array_mut().unwrap().push(column("must", "text", true, None));
    deployment.schema(&schema(json!({"electron_test_apply": filled})).to_string());
    let (code, message) = deployment.stops(&postgres_url());
    assert_eq!(code, Some(1));
    assert!(message.contains("table 'electron_test_apply' column 'must' is new with is_not_null true, but the table has rows"), "got: {message}");

    // schema `sql` runs last, after all tables/uniques/indexes: a statement needing a same-start unique
    // works on the first start and every one after
    let mut seeded = table(vec![column("name", "text", true, None)]);
    seeded["unique"] = json!([{"column": ["name"]}]);
    let mut leaning = schema(json!({"electron_test_replica": seeded}));
    leaning["sql"] = json!({"seed": "INSERT INTO electron_test_replica (name) VALUES ('one') ON CONFLICT (name) DO NOTHING"});
    deployment.schema(&leaning.to_string());
    deployment.starts(port);
    deployment.starts(port);
    assert_eq!(sql("SELECT count(*) FROM electron_test_replica"), ["1"]);
    // refused entry stops startup, named, with Postgres's words; no `sql` entry applied, tables are;
    // next start reruns it
    leaning["sql"] = json!({"a_first": "INSERT INTO electron_test_replica (name) VALUES ('two')", "broken": "SELECT nothing FROM electron_test_missing"});
    deployment.schema(&leaning.to_string());
    let (code, message) = deployment.stops(&postgres_url());
    assert_eq!(code, Some(1));
    assert!(message.contains("'sql' entry 'broken' is refused by Postgres: ERROR 42P01: relation \"electron_test_missing\" does not exist (no entry of 'sql' is applied; the tables, rules and indexes of the file are, and 'sql' runs after them at every start)"), "got: {message}");
    assert_eq!(sql("SELECT string_agg(name, ',') FROM electron_test_replica"), ["one"]);
    // `schema-plan` lists entries in run order
    let output = deployment.command(&postgres_url()).arg("schema-plan").output().expect("the server binary starts");
    let out = String::from_utf8_lossy(&output.stdout).to_string();
    assert!(output.status.code() == Some(0) && out.contains("'sql' of schema.json runs after that, at every start, in this order") && out.contains("  a_first: INSERT INTO electron_test_replica (name) VALUES ('two')\n  broken: SELECT nothing FROM electron_test_missing"), "{out}");
    sql("DROP TABLE electron_test_replica");

    // a check of a schema's name that Electron did not make is refused, not replaced
    let mut taken = good.clone();
    taken["check"]["electron_test_apply_other_check"] = json!("other <> 'x'");
    deployment.schema(&schema(json!({"electron_test_apply": taken})).to_string());
    let (code, message) = deployment.stops(&postgres_url());
    assert!(code == Some(1) && message.contains("table 'electron_test_apply' check 'electron_test_apply_other_check' was not made by Electron, and it has the name of a check of the schema: rename it or drop it"), "got: {message}");
    // a null rule is set as written: dropped always, set only when no row holds null (Postgres's words)
    let nullable = |name: &str| sql(&format!("SELECT is_nullable::text FROM information_schema.columns WHERE table_name = 'electron_test_apply' AND column_name = '{name}'"));
    let mut relaxed = good.clone();
    relaxed["column"][2] = column("title", "text", false, None);
    deployment.schema(&schema(json!({"electron_test_apply": relaxed.clone()})).to_string());
    deployment.starts(port);
    assert_eq!(nullable("title"), ["YES"]);
    relaxed["column"][4] = column("joined_at", "timestamptz", true, None);
    deployment.schema(&schema(json!({"electron_test_apply": relaxed})).to_string());
    let (code, message) = deployment.stops(&postgres_url());
    assert!(code == Some(1) && message.contains("ALTER TABLE \"electron_test_apply\" ALTER COLUMN \"joined_at\" SET NOT NULL: ERROR 23502"), "got: {message}");
    // a column the file no longer lists keeps its data and allows null, so creates do not need it
    let mut without = good.clone();
    without["column"].as_array_mut().unwrap().remove(2);
    deployment.schema(&schema(json!({"electron_test_apply": without})).to_string());
    sql("ALTER TABLE electron_test_apply ALTER COLUMN title SET NOT NULL");
    deployment.starts(port);
    assert_eq!((nullable("title"), sql("SELECT (count(*) = count(title))::text FROM electron_test_apply")), (vec!["YES".to_string()], vec!["true".to_string()]));
    deployment.schema(&schema(json!({"electron_test_apply": good.clone()})).to_string());
    deployment.starts(port);
    assert_eq!(nullable("title"), ["NO"]);

    // read-only: nothing applied; schema checked against the database
    deployment.is_read_only = true;
    deployment.schema(&schema(json!({"electron_test_apply": good.clone()})).to_string());
    deployment.starts(port);
    deployment.schema(&schema(json!({"electron_test_apply": filled, "electron_test_replica": table(vec![column("name", "text", true, None)])})).to_string());
    let (code, message) = deployment.stops(&postgres_url());
    assert_eq!(code, Some(1));
    assert!(message.contains("table 'electron_test_apply' column 'must' is in the schema but not in the database"), "got: {message}");
    assert!(message.contains("table 'electron_test_replica' is in the schema but not in the database"), "got: {message}");
    assert_eq!(sql("SELECT to_regclass('electron_test_replica')::text IS NULL"), ["t"]);
    // schema-plan read-only checks as the start does: the same problems, nothing planned
    let plan = deployment.command(&postgres_url()).arg("schema-plan").output().expect("the server binary starts");
    let said = String::from_utf8_lossy(&plan.stderr);
    assert!(plan.status.code() == Some(1) && said.contains("table 'electron_test_replica' is in the schema but not in the database"), "got: {said}");
    deployment.schema(&schema(json!({"electron_test_apply": good.clone()})).to_string());
    let plan = deployment.command(&postgres_url()).arg("schema-plan").output().expect("the server binary starts");
    let said = String::from_utf8_lossy(&plan.stdout);
    assert!(plan.status.success() && said.contains("electron: schema plan: read-only: checked, nothing applied"), "got: {said}");
    // `electron_refuse` checked too: a never-applied database (empty schema via search_path) lacks it,
    // and nothing creates it
    sql("CREATE SCHEMA IF NOT EXISTS electron_test_unapplied");
    let url = postgres_url();
    let unapplied = format!("{url}{}options=-c%20search_path%3Delectron_test_unapplied", if url.contains('?') { '&' } else { '?' });
    let (code, message) = deployment.stops(&unapplied);
    assert!(code == Some(1) && message.contains("function 'electron_refuse(integer, text)' is not in the database: the main database's server creates it"), "got: {message}");
    assert_eq!(sql("SELECT count(*) FROM pg_proc WHERE pronamespace = 'electron_test_unapplied'::regnamespace"), ["0"]);
    sql("DROP SCHEMA electron_test_unapplied");

    sql(CLEAN);
}

// An index build waits for every transaction on its table, however long (no lock limit), where the table changes of step 1
// stop at the pool's. On a database of its own: a transaction held there would stall every other test's builds.
#[test]
fn an_index_build_waits_for_work_on_its_table() {
    let port = free_port();
    const HELD_SEC: u64 = 12; // past the pool's lock limit, POSTGRES_LOCK_TIMEOUT_SEC
    let url = postgres_url_apart("index_wait");
    sql_try_on(&url, "DROP TABLE IF EXISTS electron_test_wait").unwrap();
    let deployment = Deployment::new("index_wait");
    let mut plain = table(vec![json!("id"), column("name", "text", false, None)]);
    deployment.schema(&schema(json!({"electron_test_wait": plain.clone()})).to_string());
    drop(deployment.serve_on(port, &url));
    let held = {
        let url = url.clone();
        std::thread::spawn(move || sql_try_on(&url, &format!("BEGIN; SELECT count(*) FROM electron_test_wait; SELECT pg_sleep({HELD_SEC}); COMMIT")))
    };
    std::thread::sleep(Duration::from_secs(1));
    plain["index"] = json!([{"method": "btree", "on": "name"}]);
    deployment.schema(&schema(json!({"electron_test_wait": plain})).to_string());
    let asked = Instant::now();
    drop(deployment.serve_on(port, &url));
    assert!(asked.elapsed() >= Duration::from_secs(HELD_SEC - 2), "the build did not wait: {:?}", asked.elapsed());
    assert!(held.join().unwrap().is_ok());
    assert_eq!(sql_try_on(&url, "SELECT indisvalid::text FROM pg_index WHERE indexrelid = 'electron_test_wait_name_id_btree'::regclass").unwrap(), ["true"]);
    sql_try_on(&url, "DROP TABLE electron_test_wait").unwrap();
}

// A start tidies what an earlier server left: a run its stopped server never closed (once no server holds its job), a
// permission no route has; and refuses port 0.
#[test]
fn a_start_closes_what_a_stopped_server_left() {
    let port = free_port();
    let mark = mark("electron_test_tidy");
    let (stuck, held) = (format!("{mark}_stuck"), format!("{mark}_held"));
    // another server runs `held`: it holds the job's lock before the row exists, so no parallel start closes it
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let other = runtime.block_on(async {
        let (client, connection) = tokio_postgres::connect(&postgres_url(), tokio_postgres::NoTls).await.expect("the test database answers");
        tokio::spawn(connection);
        assert!(client.query_one("SELECT pg_try_advisory_lock(7316102, hashtext($1))", &[&held]).await.unwrap().get::<_, bool>(0));
        client
    });
    sql(&format!("INSERT INTO job_run (job, started_by, status) VALUES ('{stuck}', 2, 1), ('{held}', 2, 1)"));
    let user = sql(&format!("INSERT INTO users (username, password, role, permissions) VALUES ('{mark}', 'x', 2, '{{63, 30000}}') RETURNING id"))[0].clone();
    let deployment = Deployment::new("tidy");
    deployment.schema(SCHEMA_EMPTY);
    deployment.starts(port);
    let run = |job: &str| sql(&format!("SELECT status || ' ' || coalesce(message, '') || ' ' || (finished_at IS NOT NULL) FROM job_run WHERE job = '{job}'"));
    assert_eq!(run(&stuck), ["3 its server stopped before the run ended true"]);
    assert_eq!(run(&held), ["1  false"]);
    drop(other);
    drop(runtime);
    assert_eq!(sql(&format!("SELECT permissions::text FROM users WHERE id = {user}")), ["{63}"]);
    sql(&format!("DELETE FROM job_run WHERE job IN ('{stuck}', '{held}')"));
    sql(&users_delete(&format!("id = {user}")));
    let Output { status, stderr, .. } = deployment.command(&postgres_url()).env("PORT", "0").output().expect("the server binary starts");
    assert!(status.code() == Some(1) && String::from_utf8_lossy(&stderr).contains("PORT must be a number from 1 to 65535, got '0'"));
}

#[test]
fn the_api_page_and_list_are_served() {
    let port = free_port();
    let deployment = Deployment::new("pages");
    deployment.schema(SCHEMA_EMPTY);
    let _server = deployment.serve(port);
    assert_eq!(request(port, "GET", "/page/nothing"), (404, r#"{"status":0,"message":"page not found"}"#.to_string()));

    // API page and /openapi.json: every api.json route with its id and inputs
    assert_eq!(request(port, "GET", "/page/api"), (200, include_str!("../static/api.html").to_string()));
    let (code, text) = request(port, "GET", "/openapi.json");
    assert_eq!(code, 200);
    let document: Value = serde_json::from_str(&text).expect("the API list is JSON");
    let api: Value = serde_json::from_str(include_str!("../api.json")).unwrap();
    for (key, entry) in api.as_object().unwrap() {
        let (method, path) = key.split_once(' ').unwrap();
        assert_eq!(document["paths"][path][method.to_lowercase()]["x-id"], entry["id"], "{key}");
    }
    assert_eq!(document["paths"]["/page/{name}"]["get"]["parameters"][0]["name"], "name");
    assert_eq!(document["paths"]["/login"]["post"]["requestBody"]["content"]["application/json"]["schema"]["required"], json!(["username", "password", "role"]));
    // ETag: 304, no body
    for path in ["/page/api", "/page/monitor", "/openapi.json"] {
        let head = head_of(port, path, &[]);
        let mark = head.lines().find_map(|line| line.strip_prefix("etag: ")).expect("a mark").to_string();
        assert!(head_of(port, path, &[("If-None-Match", &mark)]).starts_with("HTTP/1.1 304"), "{path}");
    }
}

// `api_unlogged` with one entry set to `value`
fn api_with(key: &str, value: &str) -> String {
    let Value::Object(mut api) = api_unlogged() else { unreachable!() };
    api.insert(key.to_string(), serde_json::from_str(value).unwrap());
    Value::Object(api).to_string()
}

#[test]
fn api_file_problems_stop_startup() {
    let deployment = Deployment::new("api_file");
    deployment.schema(&schema_plain("electron_test_api_file"));

    // an unwritten Electron route keeps its entry; an entry for no route stops startup
    let Value::Object(mut api) = api_unlogged() else { unreachable!() };
    api.remove("GET /health");
    api.insert("GET /nothing".to_string(), json!({"id": 90, "is_public": true, "is_off": false, "cache": null}));
    deployment.api(&Value::Object(api).to_string());
    let (code, message) = deployment.stops(&postgres_url());
    assert_eq!(code, Some(1));
    assert!(message.contains("'api.json': 'GET /nothing': 'is_off' says nothing (null, false, [] or {}): leave it out, a missing key means nothing ('electron format' does it)") && message.contains("'GET /nothing': 'cache' says nothing") && message.contains("'GET /nothing': id must be 1000 or more") && !message.contains("'GET /health'"), "got: {message}");
    // a project route's work is a statement or code; the `electron` binary has no code, so naming code
    // stops it and says who starts such a project
    let own = |work: Value| {
        let mut api: Value = api_unlogged();
        api["GET /nothing"] = json!({"id": 1000, "is_public": true, "is_unlogged": true});
        api["GET /nothing"].as_object_mut().unwrap().extend(work.as_object().unwrap().clone());
        deployment.api(&api.to_string());
        deployment.stops(&postgres_url())
    };
    let (code, message) = own(json!({}));
    assert!(code == Some(1) && message.contains("'api.json': 'GET /nothing': is not a route of Electron's, so it is the project's own, and a route's work is sql (a file of the folder 'sql') or code (a route of the project's program)"), "got: {message}");
    let (code, message) = own(json!({"code": "nothing_read"}));
    assert!(code == Some(1) && message.contains("'api.json': 'GET /nothing': code 'nothing_read' is not a route of this program: a project with routes in code is started by its own program, which names each with .route(\"nothing_read\", ...) (see 'electron guide code')"), "got: {message}");
    // `--json`: problems as one stdout object (file, key, topic each); stderr only the introduction
    let Output { status, stdout, stderr } = deployment.command(&postgres_url()).arg("--json").output().expect("the server binary starts");
    let answer: Value = serde_json::from_slice(&stdout).expect("one JSON object");
    assert_eq!((status.code(), String::from_utf8_lossy(&stderr).as_ref()), (Some(1), INTRODUCED));
    assert_eq!(answer, json!({"ok": false, "problems": [{"file": "api.json", "key": "GET /nothing", "message": "code 'nothing_read' is not a route of this program: a project with routes in code is started by its own program, which names each with .route(\"nothing_read\", ...) (see 'electron guide code')", "topic": "code"}]}));
    // an Electron route's four work keys are not a project's to write
    deployment.api_as_is(&api_with("GET /health", r#"{"is_off": false, "sql": null, "input": {}}"#));
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains("'api.json': 'GET /health': 'sql' is not written on a route of Electron's: its work is Electron's own") && message.contains("'GET /health': 'input' is not written"), "got: {message}");

    // an Electron route writes only the keys it changes, never its id; an unknown key is named with its route
    deployment.api(&api_with("GET /health", r#"{"id": 3, "is_off": false}"#));
    let (code, message) = deployment.stops(&postgres_url());
    assert_eq!(code, Some(1));
    assert!(message.contains("'api.json': 'GET /health': id 2 is Electron's own and cannot be changed"), "got: {message}");
    deployment.api(&api_with("GET /health", r#"{"id": 2, "is_off": false, "timeout": 5}"#));
    assert!(deployment.stops(&postgres_url()).1.contains("'api.json': 'GET /health': unknown field `timeout`"));
    // a key at Electron's own value says nothing: refused, named
    deployment.api_as_is(r#"{"GET /health": {"id": 2}, "POST /signup": {"rate_limit": {"limit": 5, "window_sec": 60}}}"#);
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains("'api.json': 'GET /health': 'id' is written at Electron's own value: leave it out") && message.contains("'POST /signup': 'rate_limit' is written at Electron's own value"), "got: {message}");
    // a cache that would answer wrongly is refused: on a write route, without a user, or shared on /my
    let mut api: Value = api_unlogged();
    api["POST /login"]["cache"] = json!({"ttl_sec": 60, "is_per_user": false});
    api["GET /health"]["cache"] = json!({"ttl_sec": 0, "is_per_user": true});
    api["GET /my/profile"]["cache"] = json!({"ttl_sec": 60, "is_per_user": false});
    deployment.api(&api.to_string());
    let message = deployment.stops(&postgres_url()).1;
    for problem in ["'POST /login': cache is only for a GET route", "'GET /health': cache ttl_sec must be 1 to 86400", "'GET /health': cache is_per_user is true, so the route cannot be is_public (without a token there is no user)", "'GET /my/profile': a /my route answers the caller's own data, so cache is_per_user must be true"] {
        assert!(message.contains(&format!("'api.json': {problem}")), "got: {message}");
    }

    // a route written twice is refused (would keep only the last), and so is a key twice in one entry
    deployment.api_as_is(r#"{"GET /health": {"is_off": true}, "GET /health": {"is_off": false}}"#);
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains("electron: 'api.json': not a valid api file: key 'GET /health' is written twice at line 1 column 47"), "got: {message}");
    deployment.api_as_is(r#"{"GET /health": {"is_off": true, "is_off": false}}"#);
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains("electron: 'api.json': not a valid api file: key 'is_off' is written twice"), "got: {message}");

    std::fs::remove_file(deployment.folder.join("api.json")).unwrap();
    assert!(deployment.stops(&postgres_url()).1.contains("'api.json' cannot be read"));
    assert_eq!(sql("SELECT to_regclass('electron_test_api_file')::text IS NULL"), ["t"]);
}

#[test]
fn a_start_with_json_says_one_object_when_it_listens() {
    let port = free_port();
    let mut command = electron();
    command.arg("--json").env("PORT", port.to_string()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut server = Server(command.spawn().expect("the server binary starts"));
    let mut line = String::new();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(server.0.stdout.take().unwrap()), &mut line).unwrap();
    assert_eq!(line, format!("{{\"ok\":true,\"port\":{port}}}\n"));
    assert_eq!(request(port, "GET", "/health").0, 200);
}

#[test]
fn api_entry_is_enforced_on_each_request() {
    let port = free_port();
    let deployment = Deployment::new("api_enforced");
    deployment.schema(&schema_plain("electron_test_api_enforced"));
    let api: Value = serde_json::from_str(&api_with("GET /", r#"{"id": 1, "is_off": true, "is_public": true, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": null, "is_unlogged": true, "cache": null}"#)).unwrap();
    let mut api = api.as_object().unwrap().clone();
    api.insert("GET /health".to_string(), json!({"id": 2, "is_off": false, "is_public": true, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": {"limit": 2, "window_sec": 60}, "is_unlogged": true, "cache": null}));
    api["GET /admin/user-read"]["rate_limit"] = json!({"limit": 2, "window_sec": 60});
    deployment.api(&Value::Object(api).to_string());
    let _server = deployment.serve(port);

    // switched off: answers as if missing
    assert_eq!(request(port, "GET", "/"), (404, r#"{"status":0,"message":"route is switched off"}"#.to_string()));

    // third call in the window refused; other routes unaffected
    assert_eq!(request(port, "GET", "/health").0, 200);
    assert_eq!(request(port, "GET", "/health").0, 200);
    let (code, body) = request(port, "GET", "/health");
    assert_eq!(code, 429);
    assert!(body.starts_with(r#"{"status":0,"message":"rate limit reached: try again in "#), "got: {body}");
    assert_eq!(request(port, "GET", "/page/monitor").0, 200);

    // counted after the token, before role and permission: calls refused for a missing permission count too
    let username = mark("electron_test_enforced");
    let user = call(port, "POST", "/signup", None, json!({"username": username, "password": "password-1", "role": 2})).1["message"]["access_token"].as_str().expect("a token").to_string();
    for _ in 0..2 {
        assert_eq!(refused(port, "GET", "/admin/user-read", Some(&user), Value::Null), (403, "permission missing".to_string()));
    }
    assert_eq!(refused(port, "GET", "/admin/user-read", Some(&user), Value::Null).0, 429);

    // unknown path or method is answered without an entry
    assert_eq!(request(port, "GET", "/nothing").0, 404);
    assert_eq!(request(port, "POST", "/health").0, 405);
    sql("DROP TABLE IF EXISTS electron_test_api_enforced");
}

fn call(port: u16, method: &str, path: &str, token: Option<&str>, body: Value) -> (u16, Value) {
    let bearer = token.map(|token| format!("Bearer {token}"));
    let mut headers = vec![("Content-Type", "application/json")];
    if let Some(bearer) = &bearer {
        headers.push(("Authorization", bearer));
    }
    let body = if body.is_null() { String::new() } else { body.to_string() };
    let (code, text) = send(port, method, path, &headers, &body);
    (code, serde_json::from_str(&text).expect("a JSON answer"))
}

fn refused(port: u16, method: &str, path: &str, token: Option<&str>, body: Value) -> (u16, String) {
    let (code, answer) = call(port, method, path, token, body);
    assert_eq!(answer["status"], 0, "{answer}");
    (code, answer["message"].as_str().unwrap_or_default().to_string())
}

// `POST /signup` takes the profile columns its `access` lists, in the same insert; none unless written
#[test]
fn signup_takes_the_profile_columns_its_access_lists() {
    let port = free_port();
    let deployment = Deployment::new("signup_profile");
    deployment.schema(SCHEMA_EMPTY);
    let mut api: Value = api_unlogged();
    api["POST /signup"]["rate_limit"] = Value::Null;
    deployment.api(&api.to_string());
    let mark = mark("electron_test_signup");
    let signup = |name: &str, more: Value| {
        let mut body = json!({"username": format!("{mark}_{name}"), "password": "password-1", "role": 2});
        body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        body
    };
    let names = || sql(&format!("SELECT username || ' ' || coalesce(name, '-') || ' ' || coalesce(email, '-') FROM users WHERE username LIKE '{mark}%' ORDER BY id"));
    {
        // as shipped: no profile column
        let _server = deployment.serve(port);
        assert_eq!(refused(port, "POST", "/signup", None, signup("a", json!({"name": "Asha"}))), (400, "'name' is not accepted".to_string()));
    }
    let mut access = access_whole();
    access["POST /signup"] = json!({"users": {"allowed_column": ["name", "email"]}});
    deployment.access(&access.to_string());
    let _server = deployment.serve(port);
    assert_eq!(call(port, "POST", "/signup", None, signup("a", json!({"name": "Asha", "email": "asha@example.com"}))).0, 200);
    assert_eq!(call(port, "POST", "/signup", None, signup("b", json!({}))).0, 200);
    // the profile update's refusals: a column not listed, a wrong kind, a table rule
    assert_eq!(refused(port, "POST", "/signup", None, signup("c", json!({"mobile": "+91 98765 43210", "name": 5}))), (400, "'mobile' is not accepted; 'name' must be text".to_string()));
    assert_eq!(refused(port, "POST", "/signup", None, signup("c", json!({"email": "not an address"}))), (400, "check failed: users_email_format".to_string()));
    assert_eq!(names(), [format!("{mark}_a Asha asha@example.com"), format!("{mark}_b - -")]);
    // a column with its own route, or filled by Electron, stops the start
    access["POST /signup"] = json!({"users": {"allowed_column": ["name", "role"]}});
    deployment.access(&access.to_string());
    assert!(deployment.stops(&postgres_url()).1.contains("'POST /signup': 'access': table 'users' cannot allow 'role' (it has its own route)"));
    sql(&users_delete(&format!("username LIKE '{mark}%'")));
}

// repo's own schema.json and api.json, project .env (signup_role=2)
#[test]
fn a_user_signs_up_logs_in_and_owns_their_row() {
    let port = free_port();
    // signup open to role 2 (the repo root runs at Electron's defaults: none)
    let deployment = Deployment::new("signup");
    deployment.schema(SCHEMA_EMPTY);
    // Electron's routes as shipped
    deployment.api("{}");
    let _server = deployment.serve(port);
    let username = mark("electron_test");
    let user = |password: &str, role: i64| json!({"username": username, "password": password, "role": role});

    // signup: role allowed by signup_role, password long enough, username the schema accepts, once
    let (code, pair) = call(port, "POST", "/signup", None, user("password-1", 2));
    assert_eq!(code, 200, "{pair}");
    let (access, refresh) = (pair["message"]["access_token"].as_str().unwrap().to_string(), pair["message"]["refresh_token"].as_str().unwrap().to_string());
    assert!(pair["message"]["refresh_token_expires_at"].as_u64() > pair["message"]["access_token_expires_at"].as_u64());
    assert_eq!(refused(port, "POST", "/signup", None, user("password-1", 3)), (403, "signup is not allowed for role 3".to_string()));
    assert_eq!(refused(port, "POST", "/signup", None, user("password-1", 2)), (409, "username already exists".to_string()));
    assert_eq!(refused(port, "POST", "/signup", None, json!({"username": "electron_test_short", "password": "short", "role": 2})), (400, "password must be 8 to 200 characters".to_string()));
    assert_eq!(refused(port, "POST", "/signup", None, json!({"username": "Electron_Test", "password": "password-1", "role": 2})), (400, "check failed: users_username_lowercase".to_string()));
    assert_eq!(sql(&format!("SELECT (password LIKE '$argon2id$%')::text || ' ' || (last_active_at IS NOT NULL)::text FROM users WHERE username = '{username}'")), ["true false"]);

    // login: body as declared; one answer for wrong password and unknown user
    assert_eq!(refused(port, "POST", "/login", None, json!({"username": username, "password": 5, "extra": 1})), (400, "'extra' is not accepted; 'password' must be text; 'role' is required".to_string()));
    let wrong = (401, "wrong username or password".to_string());
    assert_eq!(refused(port, "POST", "/login", None, user("password-2", 2)), wrong);
    assert_eq!(refused(port, "POST", "/login", None, json!({"username": "electron_test_nobody", "password": "password-1", "role": 2})), wrong);
    assert_eq!(refused(port, "POST", "/login", None, user("password-1", 3)), wrong);
    assert_eq!(call(port, "POST", "/login", None, user("password-1", 2)).0, 200);

    // /my needs the access token; nothing else passes for one
    assert_eq!(refused(port, "GET", "/my/profile", None, Value::Null), (401, "token missing".to_string()));
    assert_eq!(refused(port, "GET", "/my/profile", Some(&refresh), Value::Null), (401, "token invalid".to_string()));
    assert_eq!(refused(port, "GET", "/my/profile", Some("not-a-token"), Value::Null), (401, "token invalid".to_string()));
    let (code, profile) = call(port, "GET", "/my/profile", Some(&access), Value::Null);
    assert_eq!((code, &profile["message"]["username"], &profile["message"]["role"]), (200, &json!(username), &json!(2)));
    assert!(profile["message"].get("password").is_none(), "{profile}");
    // profile read is the only writer of last_active_at; the answer already has it
    assert!(profile["message"]["last_active_at"].is_string(), "{profile}");
    assert_eq!(sql(&format!("SELECT (last_active_at IS NOT NULL)::text FROM users WHERE username = '{username}'")), ["true"]);

    // only own name, email, mobile
    let (code, profile) = call(port, "PUT", "/my/profile-update", Some(&access), json!({"name": "Test User", "email": "test@example.com"}));
    assert_eq!((code, &profile["message"]["name"], &profile["message"]["email"], &profile["message"]["mobile"]), (200, &json!("Test User"), &json!("test@example.com"), &Value::Null));
    assert_eq!(call(port, "PUT", "/my/profile-update", Some(&access), json!({"email": null})).1["message"]["email"], Value::Null);
    assert_eq!(refused(port, "PUT", "/my/profile-update", Some(&access), json!({})), (400, "send at least one column to change".to_string()));
    assert_eq!(refused(port, "PUT", "/my/profile-update", Some(&access), json!({"role": 1})), (400, "'role' is not accepted".to_string()));

    // table `test` ships only under /admin: until a project writes access, other tiers' object routes reach no table
    for path in ["/my/object-read/test", "/private/object-read/test", "/private/object-export/test"] {
        assert_eq!(refused(port, "GET", path, Some(&access), Value::Null), (400, "table 'test' cannot be read".to_string()), "{path}");
    }
    assert_eq!(refused(port, "POST", "/my/object-create/test", Some(&access), json!({"title": "x"})), (400, "table 'test' cannot be created in".to_string()));

    // refresh takes the refresh token, never the access token
    assert_eq!(refused(port, "POST", "/token-refresh", Some(&access), Value::Null), (401, "token invalid".to_string()));
    let (code, renewed) = call(port, "POST", "/token-refresh", Some(&refresh), Value::Null);
    assert_eq!(code, 200, "{renewed}");
    assert_eq!(call(port, "GET", "/my/profile", renewed["message"]["access_token"].as_str(), Value::Null).0, 200);

    // new password, accepted length; old one then fails
    assert_eq!(refused(port, "PUT", "/my/password-update", Some(&access), json!({"password_current": "password-1", "password": "short"})), (400, "password must be 8 to 200 characters".to_string()));
    // the current password too: a token alone never changes the login
    assert_eq!(refused(port, "PUT", "/my/password-update", Some(&access), json!({"password": "password-2"})), (400, "'password_current' is required".to_string()));
    assert_eq!(refused(port, "PUT", "/my/password-update", Some(&access), json!({"password_current": "password-9", "password": "password-2"})), (403, "'password_current' is wrong".to_string()));
    // tokens dated in whole seconds: wait into a second after `access` was made
    let second = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let made = second();
    while second() == made {
        std::thread::sleep(Duration::from_millis(20));
    }
    let (code, pair) = call(port, "PUT", "/my/password-update", Some(&access), json!({"password_current": "password-1", "password": "password-2"}));
    assert_eq!(code, 200, "{pair}");
    assert_eq!(refused(port, "GET", "/my/profile", Some(&access), Value::Null), (401, "token ended: renew it".to_string()));
    assert_eq!(refused(port, "POST", "/login", None, user("password-1", 2)), wrong);
    assert_eq!(call(port, "POST", "/login", None, user("password-2", 2)).0, 200);
    // a refresh token of the session before the change refused at once, however soon after
    assert_eq!(refused(port, "POST", "/token-refresh", Some(&refresh), Value::Null), (401, "session ended: log in again".to_string()));

    // the pair the change answered was made in the second it ended the others, so it is not ended
    let access = pair["message"]["access_token"].as_str().expect("the change answers a new pair").to_string();

    // deactivated: login, refresh and own-row writes refused at once; a read with an unexpired token still answers
    sql(&format!("UPDATE users SET deactivated_at = now() WHERE username = '{username}'"));
    let deactivated = (403, "account deactivated".to_string());
    assert_eq!(refused(port, "POST", "/login", None, user("password-2", 2)), deactivated);
    assert_eq!(refused(port, "POST", "/token-refresh", Some(&refresh), Value::Null), deactivated);
    assert_eq!(refused(port, "PUT", "/my/profile-update", Some(&access), json!({"name": "x"})), deactivated);
    assert_eq!(refused(port, "PUT", "/my/password-update", Some(&access), json!({"password_current": "password-2", "password": "password-3"})), deactivated);
    assert_eq!(call(port, "GET", "/my/profile", Some(&access), Value::Null).0, 200);

    // other tests' calls are logged in the same table: these two are found by their request ids
    let request_id = |head: &str| head.lines().find_map(|line| line.to_lowercase().strip_prefix("x-request-id: ").map(str::to_string)).expect("an x-request-id header");
    let wrong_login = request_id(&fetch(port, "POST", "/login", &[("Content-Type", "application/json")], &user("password-9", 2).to_string()).0);
    let health = request_id(&head_of(port, "/health", &[]));
    // on SIGTERM (as a host stops it) the server flushes held log lines; every logged call above is there
    let id = sql(&format!("SELECT id FROM users WHERE username = '{username}'"))[0].clone();
    let mut server = _server;
    Command::new("kill").args(["-TERM", &server.0.id().to_string()]).status().expect("the signal is sent");
    assert!(server.0.wait().expect("the server stops").success());
    let logged = |filter: &str| sql(&format!("SELECT count(*) FROM log_api WHERE created_at > now() - interval '1 minute' AND {filter}"))[0].parse::<i64>().unwrap();
    assert!(logged(&format!("created_by_id = {id} AND api_id = 9 AND method = 1 AND status_code = 200 AND error IS NULL")) >= 2, "the profile reads");
    assert_eq!(logged(&format!("created_by_id = {id} AND api_id = 10 AND method = 3 AND status_code = 400 AND error LIKE '%role%not accepted'")), 1);
    assert_eq!(logged(&format!("created_by_id = {id} AND api_id = 10 AND status_code = 403 AND error = 'account deactivated'")), 1);
    assert_eq!(logged(&format!("request_id = '{wrong_login}' AND created_by_id IS NULL AND api_id = 7 AND method = 2 AND status_code = 401 AND error = 'wrong username or password' AND ip_address = '127.0.0.1'")), 1, "a refused login");
    assert_eq!(logged(&format!("request_id = '{health}'")), 0, "an is_unlogged route is not logged");
    sql(&format!("DELETE FROM log_api WHERE created_by_id = {id}"));

    // the schema's guard refuses deleting a user: removed by hand
    sql(&users_delete(&format!("username = '{username}'")));
}

// `user_check_mode: postgres`: row read every request, so deactivation and lost role/permission apply
// at once. The repo's api.json has no such route, so /my/profile is switched to it (role 2, permission).
#[test]
fn postgres_mode_reads_the_user_on_every_request() {
    let port = free_port();
    let deployment = Deployment::new("postgres_mode");
    deployment.schema(SCHEMA_EMPTY);
    let mut api = api_shipped();
    let id = api["GET /my/profile"]["id"].clone();
    api["GET /my/profile"]["user_check_mode"] = json!("postgres");
    api["GET /my/profile"]["role"] = json!([2]);
    api["GET /my/profile"]["is_permission"] = json!(true);
    // a read the check runs beside (`USER_CHECK_ALONGSIDE_CODE`): the token allows it, the row decides
    api["GET /my/api-usage"]["user_check_mode"] = json!("postgres");
    api["GET /my/api-usage"]["role"] = json!([2, 3]);
    deployment.api(&api.to_string());
    let _server = deployment.serve(port);
    let username = mark("electron_test_mode");
    let (code, pair) = call(port, "POST", "/signup", None, json!({"username": username, "password": "password-1", "role": 2}));
    assert_eq!(code, 200, "{pair}");
    let access = pair["message"]["access_token"].as_str().unwrap().to_string();
    let set = |change: &str| sql(&format!("UPDATE users SET {change} WHERE username = '{username}'"));

    // token made without the permission; the row decides at once, both ways
    assert_eq!(refused(port, "GET", "/my/profile", Some(&access), Value::Null), (403, "permission missing".to_string()));
    set(&format!("permissions = '{{{id}}}'"));
    assert_eq!(call(port, "GET", "/my/profile", Some(&access), Value::Null).0, 200);
    assert_eq!(call(port, "GET", "/my/api-usage", Some(&access), Value::Null).0, 200);
    set("role = 3");
    assert_eq!(refused(port, "GET", "/my/profile", Some(&access), Value::Null), (403, "role not allowed".to_string()));
    // the row's role differs from the token's yet is allowed: run again as the row says
    assert_eq!(call(port, "GET", "/my/api-usage", Some(&access), Value::Null).0, 200);
    set("role = 4");
    assert_eq!(refused(port, "GET", "/my/api-usage", Some(&access), Value::Null), (403, "role not allowed".to_string()));
    set("role = 2, deactivated_at = now()");
    assert_eq!(refused(port, "GET", "/my/profile", Some(&access), Value::Null), (403, "account deactivated".to_string()));
    assert_eq!(refused(port, "GET", "/my/api-usage", Some(&access), Value::Null), (403, "account deactivated".to_string()));

    sql(&users_delete(&format!("username = '{username}'")));
}

// /admin routes change another user's row; only role 1 may call them
#[test]
fn an_admin_changes_another_users_profile_and_password() {
    let port = free_port();
    let deployment = Deployment::new("admin");
    deployment.schema(SCHEMA_EMPTY);
    // `deactivated_at` readable by any logged-in user: deactivated users are then answered too
    deployment.access(r#"{"GET /private/user-read": {"users": {"allowed_column": ["id", "username", "name", "deactivated_at"]}}}"#);
    let _server = deployment.serve(port);
    let username = mark("electron_test_admin");
    let login = |name: &str, password: &str, role: i64| call(port, "POST", "/login", None, json!({"username": name, "password": password, "role": role}));
    let token = |answer: &(u16, Value)| answer.1["message"]["access_token"].as_str().expect("a token").to_string();

    let user = token(&call(port, "POST", "/signup", None, json!({"username": username, "password": "password-1", "role": 2})));
    let id: i64 = sql(&format!("SELECT id FROM users WHERE username = '{username}'"))[0].parse().unwrap();
    let admin = root_token(port);

    // admin routes need their own permission: refused without it, and without a token
    assert_eq!(refused(port, "PUT", "/admin/user-update", Some(&user), json!({"id": id, "name": "x"})), (403, "permission missing".to_string()));
    assert_eq!(refused(port, "PUT", "/admin/user-update", None, json!({"id": id, "name": "x"})), (401, "token missing".to_string()));

    // same columns as /my, for the user named by id
    let (code, profile) = call(port, "PUT", "/admin/user-update", Some(&admin), json!({"id": id, "name": "Set By Admin", "mobile": "9876543210"}));
    assert_eq!((code, &profile["message"]["id"], &profile["message"]["name"], &profile["message"]["updated_by_id"]), (200, &json!(id), &json!("Set By Admin"), &json!(1)));
    // any other unblocked column, cast by Postgres
    let (code, row) = call(port, "PUT", "/admin/user-update", Some(&admin), json!({"id": id, "parent_id": 1}));
    assert_eq!((code, &row["message"]["parent_id"]), (200, &json!(1)), "{row}");
    call(port, "PUT", "/admin/user-update", Some(&admin), json!({"id": id, "parent_id": null}));
    // username is its own action and permission; the profile route refuses it
    let (code, row) = call(port, "PUT", "/admin/user-username-update", Some(&admin), json!({"id": id, "username": format!("{username}_renamed")}));
    assert_eq!((code, &row["message"]["username"]), (200, &json!(format!("{username}_renamed"))), "{row}");
    call(port, "PUT", "/admin/user-username-update", Some(&admin), json!({"id": id, "username": username}));
    assert_eq!(refused(port, "PUT", "/admin/user-update", Some(&admin), json!({"id": id, "username": "other"})), (400, "'username' is not accepted".to_string()));
    assert_eq!(refused(port, "PUT", "/my/profile-update", Some(&user), json!({"username": "other"})), (400, "'username' is not accepted".to_string()));
    // permissions and role are separate actions/permissions: who hands out permissions cannot change roles
    let (code, row) = call(port, "PUT", "/admin/user-permission-update", Some(&admin), json!({"id": id, "permissions": [15, 16]}));
    assert_eq!((code, &row["message"]["role"], &row["message"]["permissions"]), (200, &json!(2), &json!([15, 16])), "{row}");
    let (code, row) = call(port, "PUT", "/admin/user-role-update", Some(&admin), json!({"id": id, "role": 3}));
    assert_eq!((code, &row["message"]["role"], &row["message"]["permissions"]), (200, &json!(3), &json!([15, 16])), "{row}");
    call(port, "PUT", "/admin/user-role-update", Some(&admin), json!({"id": id, "role": 2}));
    assert_eq!(refused(port, "PUT", "/admin/user-permission-update", Some(&admin), json!({"id": id, "permissions": [], "role": 3})), (400, "'role' is not accepted".to_string()));
    assert_eq!(refused(port, "PUT", "/admin/user-role-update", Some(&admin), json!({"id": id, "role": 3, "permissions": []})), (400, "'permissions' is not accepted".to_string()));
    assert_eq!(refused(port, "PUT", "/admin/user-role-update", Some(&admin), json!({"id": id})), (400, "'role' is required".to_string()));
    // a permission is the id of a route with is_permission, a whole number, once; the list is not null
    for (permissions, message) in [
        (json!(["15"]), "'permissions' must be a list (integer[])"),
        (json!([15.5]), "'permissions' must be a list (integer[])"),
        (json!([null]), "'permissions' must be a list (integer[])"),
        (json!([999]), "'permissions' has an unknown id: 999 (no route with is_permission true has it)"),
        (json!([9]), "'permissions' has an unknown id: 9 (no route with is_permission true has it)"),
        (json!([15, 15]), "'permissions' has 15 more than once"),
        (json!(""), "'permissions' must be a list"),
        (json!(null), "'permissions' is required"),
    ] {
        assert_eq!(refused(port, "PUT", "/admin/user-permission-update", Some(&admin), json!({"id": id, "permissions": permissions})), (400, message.to_string()));
    }
    let (_, row) = call(port, "PUT", "/admin/user-permission-update", Some(&admin), json!({"id": id, "permissions": []}));
    assert_eq!(row["message"]["permissions"], json!([]));
    call(port, "PUT", "/admin/user-permission-update", Some(&admin), json!({"id": id, "permissions": [15, 16]}));
    assert_eq!(refused(port, "PUT", "/admin/user-update", Some(&admin), json!({"id": id, "role": 3})), (400, "'role' is not accepted".to_string()));
    assert_eq!(refused(port, "PUT", "/admin/user-permission-update", Some(&admin), json!({"id": id})), (400, "'permissions' is required".to_string()));
    assert_eq!(refused(port, "PUT", "/admin/user-permission-update", Some(&admin), json!({"id": id, "permissions": [], "name": "x"})), (400, "'name' is not accepted".to_string()));
    // changed role or permissions ended the user's earlier tokens on token routes: log in again
    let user = token(&login(&username, "password-1", 2));
    // admin creates a user of any role but root's
    let made = format!("{username}_made");
    let (code, row) = call(port, "POST", "/admin/user-create", Some(&admin), json!({"username": made, "password": "password-1", "role": 3}));
    assert_eq!((code, &row["message"]["username"], &row["message"]["role"], &row["message"]["created_by_id"]), (200, &json!(made), &json!(3), &json!(1)), "{row}");
    assert!(row["message"].get("password").is_none());
    assert_eq!(login(&made, "password-1", 3).0, 200);
    assert_eq!(refused(port, "POST", "/admin/user-create", Some(&admin), json!({"username": made, "password": "password-1", "role": 3})), (409, "username already exists".to_string()));
    assert_eq!(refused(port, "POST", "/admin/user-create", Some(&admin), json!({"username": format!("{made}_2"), "password": "password-1", "role": 1})), (403, "role 1 is the root user's and cannot be given".to_string()));
    assert_eq!(refused(port, "POST", "/admin/user-create", Some(&admin), json!({"username": format!("{made}_2"), "password": "password-1", "role": 3, "name": "x"})), (400, "'name' is not accepted".to_string()));
    assert_eq!(refused(port, "POST", "/admin/user-create", Some(&user), json!({"username": format!("{made}_2"), "password": "password-1", "role": 3})), (403, "permission missing".to_string()));
    sql(&users_delete(&format!("username = '{made}'")));

    // each sensitive thing (password, role/permissions, state) has its own route; refused by the general
    // update, the owner's update, and each other's routes
    for column in ["password", "role", "permissions", "deactivated_at", "deactivated_by_id", "deactivated_reason"] {
        assert_eq!(refused(port, "PUT", "/admin/user-update", Some(&admin), json!({"id": id, column: null})), (400, format!("'{column}' is not accepted")));
        assert_eq!(refused(port, "PUT", "/my/profile-update", Some(&user), json!({column: null})), (400, format!("'{column}' is not accepted")));
    }
    assert_eq!(refused(port, "PUT", "/admin/user-permission-update", Some(&admin), json!({"id": id, "permissions": [], "password": "password-9"})), (400, "'password' is not accepted".to_string()));
    assert_eq!(refused(port, "PUT", "/admin/user-password-update", Some(&admin), json!({"id": id, "password": "password-1", "role": 3})), (400, "'role' is not accepted".to_string()));
    assert_eq!(refused(port, "PUT", "/admin/user-deactivate", Some(&admin), json!({"id": id, "reason": "x", "role": 3})), (400, "'role' is not accepted".to_string()));
    assert_eq!(refused(port, "PUT", "/admin/user-activate", Some(&admin), json!({"id": id, "permissions": []})), (400, "'permissions' is not accepted".to_string()));
    // blocked column, unknown column, wrong kind of value, value the table refuses
    assert_eq!(refused(port, "PUT", "/admin/user-update", Some(&admin), json!({"id": id, "created_at": "2026-01-01", "password": "x", "nothing": 1})), (400, "'created_at' is not accepted; 'password' is not accepted; 'nothing' is not accepted".to_string()));
    assert_eq!(refused(port, "PUT", "/admin/user-role-update", Some(&admin), json!({"id": id, "role": "three"})), (400, "'role' must be a whole number".to_string()));
    assert_eq!(refused(port, "PUT", "/admin/user-role-update", Some(&admin), json!({"id": id, "role": null})), (400, "'role' is required".to_string()));
    // role is a smallint from 2 (1 is the root user's): out of range refused by the route's input like any value
    for (role, message) in [(0, "'role' must be from 2 to 32767"), (-1, "'role' must be from 2 to 32767"), (99999, "'role' must be a whole number (smallint)")] {
        assert_eq!(refused(port, "PUT", "/admin/user-role-update", Some(&admin), json!({"id": id, "role": role})), (400, message.to_string()));
        assert_eq!(refused(port, "POST", "/admin/user-create", Some(&admin), json!({"username": format!("{username}_never"), "password": "password-1", "role": role})), (400, message.to_string()));
    }
    // every route: text never empty or only spaces, no \u0000, oversized body refused in the same shape
    assert_eq!(refused(port, "PUT", "/admin/user-update", Some(&admin), json!({"id": id, "name": "  "})), (400, "'name' cannot be empty or only spaces".to_string()));
    assert_eq!(refused(port, "PUT", "/my/profile-update", Some(&user), json!({"name": ""})), (400, "'name' cannot be empty or only spaces".to_string()));
    assert_eq!(refused(port, "PUT", "/admin/user-password-update", Some(&admin), json!({"id": id, "password": "         "})), (400, "'password' cannot be empty or only spaces".to_string()));
    assert_eq!(refused(port, "PUT", "/admin/user-deactivate", Some(&admin), json!({"id": id, "reason": " "})), (400, "'reason' cannot be empty or only spaces".to_string()));
    assert_eq!(refused(port, "POST", "/login", None, json!({"username": "ad\u{0}min", "password": "password-1", "role": 1})), (400, "the body has a character that cannot be stored (\\u0000)".to_string()));
    assert_eq!(call(port, "PUT", "/admin/user-update", Some(&admin), json!({"id": id, "name": null})).0, 200);
    // schema.json's format and length checks hold on every route, named
    for (route, token, body, check) in [
        ("/my/profile-update", &user, json!({"email": "not an email"}), "users_email_format"),
        ("/my/profile-update", &user, json!({"mobile": "abc"}), "users_mobile_format"),
        ("/my/profile-update", &user, json!({"name": "x".repeat(201)}), "users_name_length"),
        ("/admin/user-update", &admin, json!({"id": id, "email": format!("{}@example.com", "x".repeat(200))}), "users_email_length"),
        ("/admin/user-deactivate", &admin, json!({"id": id, "reason": "x".repeat(501)}), "users_deactivated_reason_length"),
    ] {
        assert_eq!(refused(port, "PUT", route, Some(token), body), (400, format!("check failed: {check}")));
    }
    assert_eq!(call(port, "PUT", "/my/profile-update", Some(&user), json!({"email": "ravi@example.com", "mobile": "+91 98765-43210", "name": "Ravi"})).0, 200);
    // role 1 is the root user's: no route gives it
    assert_eq!(refused(port, "PUT", "/admin/user-role-update", Some(&admin), json!({"id": id, "role": 1})), (403, "role 1 is the root user's and cannot be given".to_string()));
    // root keeps its username, role and state
    assert_eq!(refused(port, "PUT", "/admin/user-role-update", Some(&admin), json!({"id": 1, "role": 2})), (403, "the root user's 'role' cannot be changed".to_string()));
    assert_eq!(refused(port, "PUT", "/admin/user-username-update", Some(&admin), json!({"id": 1, "username": "other"})), (403, "the root user's 'username' cannot be changed".to_string()));
    assert_eq!(refused(port, "PUT", "/my/username-update", Some(&admin), json!({"password_current": root_password(), "username": "other"})), (403, "the root user's 'username' cannot be changed".to_string()));
    // own username change: schema rules hold, taken refused, new one logs in
    assert_eq!(refused(port, "PUT", "/my/username-update", Some(&user), json!({"password_current": "password-1", "username": "Upper_Case"})), (400, "check failed: users_username_lowercase".to_string()));
    assert_eq!(refused(port, "PUT", "/my/username-update", Some(&user), json!({"password_current": "password-1", "username": null})), (400, "'username' is required".to_string()));
    assert_eq!(refused(port, "PUT", "/my/username-update", Some(&user), json!({"password_current": "password-2", "username": format!("{username}_own")})), (403, "'password_current' is wrong".to_string()));
    let (code, row) = call(port, "PUT", "/my/username-update", Some(&user), json!({"password_current": "password-1", "username": format!("{username}_own")}));
    assert_eq!((code, &row["message"]["username"]), (200, &json!(format!("{username}_own"))), "{row}");
    call(port, "PUT", "/my/username-update", Some(&user), json!({"password_current": "password-1", "username": username}));
    assert_eq!(refused(port, "PUT", "/admin/user-update", Some(&admin), json!({"name": "x"})), (400, "'id' is required".to_string()));
    assert_eq!(refused(port, "PUT", "/admin/user-update", Some(&admin), json!({"id": 999999999, "name": "x"})), (404, "user not found".to_string()));

    // root's password is never set here
    assert_eq!(call(port, "PUT", "/admin/user-password-update", Some(&admin), json!({"id": id, "password": "password-2"})), (200, json!({"status": 1, "message": "password updated"})));
    assert_eq!(login(&username, "password-1", 2).0, 401);
    // the admin's password change ended the user's session: its tokens are refused, a new login works
    assert_eq!(refused(port, "GET", "/admin/user-read?limit=1", Some(&user), Value::Null), (401, "session ended: log in again".to_string()));
    let user = token(&login(&username, "password-2", 2));
    assert_eq!(refused(port, "PUT", "/admin/user-password-update", Some(&admin), json!({"id": 1, "password": "password-9"})), (403, "the root user's password is config_root_user_password".to_string()));

    // permissions are per route: user-read's id lets the user read users, not change them; root holds
    // every one from startup
    let ids = |path: &str| serde_json::from_str::<Value>(include_str!("../api.json")).unwrap()[path]["id"].clone();
    assert_eq!(call(port, "PUT", "/admin/user-permission-update", Some(&admin), json!({"id": id, "permissions": [ids("GET /admin/user-read")]})).0, 200);
    assert_eq!(call(port, "GET", "/admin/user-read?limit=1", Some(&user), Value::Null).0, 200);
    assert_eq!(refused(port, "PUT", "/admin/user-update", Some(&user), json!({"id": id, "name": "x"})), (403, "permission missing".to_string()));
    let asked: Vec<String> = serde_json::from_str::<Value>(include_str!("../api.json")).unwrap().as_object().unwrap().values().filter(|entry| entry["is_permission"] == true).map(|entry| entry["id"].to_string()).collect();
    assert_eq!(sql(&format!("SELECT (permissions @> '{{{}}}')::text FROM users WHERE id = 1", asked.join(","))), ["true"]);
    // deactivating is its own action, with who and why; user-update can't touch it
    assert_eq!(refused(port, "PUT", "/admin/user-update", Some(&admin), json!({"id": id, "deactivated_at": "2026-01-02T03:04:05Z"})), (400, "'deactivated_at' is not accepted".to_string()));
    assert_eq!(refused(port, "PUT", "/admin/user-deactivate", Some(&admin), json!({"id": id})), (400, "'reason' is required".to_string()));
    assert_eq!(refused(port, "PUT", "/admin/user-deactivate", Some(&user), json!({"id": id, "reason": "x"})), (403, "permission missing".to_string()));
    // a token made in the second its user's tokens end still passes: deactivate in a later second
    let refresh_before = login(&username, "password-2", 2).1["message"]["refresh_token"].as_str().unwrap().to_string();
    std::thread::sleep(Duration::from_millis(1100));
    assert_eq!(call(port, "PUT", "/admin/user-deactivate", Some(&admin), json!({"id": id, "reason": "left the company"})), (200, json!({"status": 1, "message": "deactivated"})));
    assert_eq!(sql(&format!("SELECT (deactivated_at IS NOT NULL)::text || ' ' || deactivated_by_id || ' ' || deactivated_reason FROM users WHERE id = {id}")), ["true 1 left the company"]);
    assert_eq!(refused(port, "PUT", "/admin/user-deactivate", Some(&admin), json!({"id": id, "reason": "again"})), (409, "user is already deactivated".to_string()));
    assert_eq!(refused(port, "PUT", "/admin/user-deactivate", Some(&admin), json!({"id": 1, "reason": "x"})), (403, "the root user cannot be deactivated".to_string()));
    assert_eq!(refused(port, "PUT", "/admin/user-deactivate", Some(&admin), json!({"id": 999999999, "reason": "x"})), (404, "user not found".to_string()));
    // deactivated: no login, earlier tokens ended; an admin still reaches them
    assert_eq!(login(&username, "password-2", 2), (403, json!({"status": 0, "message": "account deactivated"})));
    assert_eq!(refused(port, "PUT", "/my/profile-update", Some(&user), json!({"name": "x"})), (401, "token ended: renew it".to_string()));
    assert_eq!(call(port, "PUT", "/admin/user-update", Some(&admin), json!({"id": id, "name": "Still Reachable"})).0, 200);
    // where `deactivated_at` is readable, deactivated users are answered too (name on what they made);
    // a filter leaves them out
    let found = |filter: String| call(port, "GET", &with_query("/private/user-read", &[("filter", filter.as_str())]), Some(&admin), Value::Null).1["message"]["rows"].clone();
    let rows = found(format!(r#"[["id","=",{id}]]"#));
    assert!(rows[0]["username"] == json!(username) && rows[0]["deactivated_at"].is_string(), "{rows}");
    assert_eq!(found(format!(r#"[["id","=",{id}],["deactivated_at","is null"]]"#)), json!([]));
    // activating clears who and why; refused if not deactivated
    assert_eq!(call(port, "PUT", "/admin/user-activate", Some(&admin), json!({"id": id})), (200, json!({"status": 1, "message": "activated"})));
    assert_eq!(sql(&format!("SELECT (deactivated_at IS NULL AND deactivated_by_id IS NULL AND deactivated_reason IS NULL)::text FROM users WHERE id = {id}")), ["true"]);
    assert_eq!(refused(port, "PUT", "/admin/user-activate", Some(&admin), json!({"id": id})), (409, "user is not deactivated".to_string()));
    // deactivation ended the session for good: tokens from before stay ended after the activation
    assert_eq!(refused(port, "POST", "/token-refresh", Some(&refresh_before), Value::Null), (401, "session ended: log in again".to_string()));
    assert_eq!(refused(port, "GET", "/admin/user-read?limit=1", Some(&user), Value::Null), (401, "session ended: log in again".to_string()));
    assert_eq!(refused(port, "PUT", "/admin/user-activate", Some(&admin), json!({"id": 999999999})), (404, "user not found".to_string()));
    // owner self-deactivates with a reason; nothing works after
    let user = token(&login(&username, "password-2", 2));
    assert_eq!(refused(port, "PUT", "/my/account-deactivate", Some(&user), json!({"password_current": "password-2"})), (400, "'reason' is required".to_string()));
    assert_eq!(refused(port, "PUT", "/my/account-deactivate", Some(&user), json!({"password_current": "password-1", "reason": "no longer needed"})), (403, "'password_current' is wrong".to_string()));
    std::thread::sleep(Duration::from_millis(1100));
    assert_eq!(call(port, "PUT", "/my/account-deactivate", Some(&user), json!({"password_current": "password-2", "reason": "no longer needed"})), (200, json!({"status": 1, "message": "deactivated"})));
    assert_eq!(sql(&format!("SELECT (deactivated_by_id = id)::text || ' ' || deactivated_reason FROM users WHERE id = {id}")), ["true no longer needed"]);
    assert_eq!(refused(port, "PUT", "/my/account-deactivate", Some(&user), json!({"password_current": "password-2", "reason": "again"})), (401, "token ended: renew it".to_string()));

    sql(&users_delete(&format!("id = {id}")));
}

// A non-root admin gives only permissions it holds and changes only users holding none it lacks:
// the permission to write permissions is not every permission.
#[test]
fn an_admin_reaches_only_users_holding_no_more_than_it_does() {
    let port = free_port();
    let deployment = Deployment::new("admin_reach");
    deployment.schema(SCHEMA_EMPTY);
    let _server = deployment.serve(port);
    let mark = mark("electron_test_reach");
    let route = |key: &str| serde_json::from_str::<Value>(include_str!("../api.json")).unwrap()[key]["id"].as_i64().unwrap();
    let (grant, password, username, deactivate, logout, query) = (route("PUT /admin/user-permission-update"), route("PUT /admin/user-password-update"), route("PUT /admin/user-username-update"), route("PUT /admin/user-deactivate"), route("PUT /admin/user-logout"), route("POST /admin/query-read"));
    let root = root_token(port);
    // sub-admin with five permissions; user with none; peer with one the sub-admin lacks
    let made = |name: &str, permissions: Value| {
        let username = format!("{mark}_{name}");
        let (_, row) = call(port, "POST", "/admin/user-create", Some(&root), json!({"username": username, "password": "password-1", "role": 2}));
        let id = row["message"]["id"].as_i64().unwrap_or_else(|| panic!("{row}"));
        assert_eq!(call(port, "PUT", "/admin/user-permission-update", Some(&root), json!({"id": id, "permissions": permissions})).0, 200);
        (id, username)
    };
    let (sub, sub_name) = made("sub", json!([grant, password, username, deactivate, logout]));
    let (user, user_name) = made("user", json!([]));
    let (peer, _) = made("peer", json!([grant, password, query]));
    let token = call(port, "POST", "/login", None, json!({"username": sub_name, "password": "password-1", "role": 2})).1["message"]["access_token"].as_str().unwrap().to_string();
    let as_sub = |path: &str, body: Value| call(port, "PUT", path, Some(&token), body);

    // granting: only what it holds, to itself too
    let every: Vec<i64> = serde_json::from_str::<Value>(include_str!("../api.json")).unwrap().as_object().unwrap().values().filter(|entry| entry["is_permission"] == true).map(|entry| entry["id"].as_i64().unwrap()).collect();
    let (code, answer) = as_sub("/admin/user-permission-update", json!({"id": sub, "permissions": every}));
    assert_eq!(code, 403, "{answer}");
    assert!(answer["message"].as_str().unwrap().starts_with("you cannot give permissions you do not hold: "), "{answer}");
    assert_eq!(as_sub("/admin/user-permission-update", json!({"id": user, "permissions": [password, query]})), (403, json!({"status": 0, "message": format!("you cannot give permissions you do not hold: {query}")})));
    assert_eq!(as_sub("/admin/user-permission-update", json!({"id": user, "permissions": [password]})).0, 200);
    assert_eq!(sql(&format!("SELECT permissions::text FROM users WHERE id = {sub}")), [format!("{{{grant},{password},{username},{deactivate},{logout}}}")]);

    // changing: only users holding no permission it lacks
    assert_eq!(as_sub("/admin/user-password-update", json!({"id": user, "password": "password-2"})).0, 200);
    // one answer for every user out of reach: it names no role or permission
    let beyond = json!({"status": 0, "message": format!("user {peer} is out of your reach")});
    assert_eq!(as_sub("/admin/user-password-update", json!({"id": peer, "password": "password-2"})), (403, beyond.clone()));
    assert_eq!(as_sub("/admin/user-username-update", json!({"id": peer, "username": format!("{mark}_taken")})), (403, beyond.clone()));
    assert_eq!(as_sub("/admin/user-permission-update", json!({"id": peer, "permissions": []})), (403, beyond.clone()));
    assert_eq!(as_sub("/admin/user-deactivate", json!({"id": peer, "reason": "x"})), (403, beyond.clone()));
    assert_eq!(as_sub("/admin/user-logout", json!({"id": peer})), (403, beyond.clone()));
    assert_eq!(call(port, "POST", "/login", None, json!({"username": format!("{mark}_peer"), "password": "password-1", "role": 2})).0, 200);
    assert_eq!(as_sub("/admin/user-password-update", json!({"id": 999_999_999, "password": "password-2"})), (404, json!({"status": 0, "message": "user not found"})));
    assert_eq!(call(port, "POST", "/login", None, json!({"username": user_name, "password": "password-2", "role": 2})).0, 200);
    assert_eq!(call(port, "PUT", "/admin/user-password-update", Some(&root), json!({"id": peer, "password": "password-3"})).0, 200);
    assert_eq!(call(port, "PUT", "/admin/user-permission-update", Some(&root), json!({"id": sub, "permissions": every})).0, 200);

    sql(&users_delete(&format!("username LIKE '{mark}%'")));
}

// path with a percent-encoded query
fn with_query(path: &str, pairs: &[(&str, &str)]) -> String {
    let encode = |text: &str| text.bytes().map(|byte| if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) { (byte as char).to_string() } else { format!("%{byte:02X}") }).collect::<String>();
    let query: Vec<String> = pairs.iter().map(|(key, value)| format!("{key}={}", encode(value))).collect();
    format!("{path}?{}", query.join("&"))
}

#[test]
fn an_admin_reads_users_with_filters_order_and_pages() {
    let port = free_port();
    let deployment = Deployment::new("read");
    deployment.schema(SCHEMA_EMPTY);
    let _server = deployment.serve(port);
    let prefix = mark("electron_test_read");
    let admin = root_token(port);
    // users a..e, roles 2 2 3 3 4; b and d have no name
    for (letter, role) in [("a", 2), ("b", 2), ("c", 3), ("d", 3), ("e", 4)] {
        assert_eq!(call(port, "POST", "/admin/user-create", Some(&admin), json!({"username": format!("{prefix}_{letter}"), "password": "password-1", "role": role})).0, 200);
    }
    sql(&format!("UPDATE users SET name = upper(right(username, 1)), permissions = '{{9}}' WHERE username LIKE '{prefix}%' AND right(username, 1) IN ('a', 'c', 'e')"));
    let mine = format!(r#"["username", "like", "{prefix}%"]"#);
    let read = |pairs: &[(&str, &str)]| call(port, "GET", &with_query("/admin/user-read", pairs), Some(&admin), Value::Null);
    let letters = |answer: &Value| answer["message"]["rows"].as_array().unwrap().iter().map(|row| row["username"].as_str().unwrap().chars().last().unwrap()).collect::<String>();

    // every column but the password; newest first by default
    let (code, all) = read(&[("filter", &format!("[{mine}]"))]);
    assert_eq!((code, letters(&all), &all["message"]["after"]), (200, "edcba".to_string(), &Value::Null), "{all}");
    assert!(all["message"]["rows"][0].get("password").is_none() && all["message"]["rows"][0].get("created_at").is_some());

    let (_, some) = read(&[("column", "username,role"), ("filter", &format!(r#"[{mine}, ["role", "in", [2, 3]], ["role", "!=", 4]]"#)), ("order", "role desc,username")]);
    assert_eq!(letters(&some), "cdab");
    assert_eq!(some["message"]["rows"][0], json!({"username": format!("{prefix}_c"), "role": 3}));
    assert_eq!(letters(&read(&[("filter", &format!(r#"[{mine}, {{"or": [["role", "=", 4], ["name", "=", "A"]]}}]"#)), ("order", "username")]).1), "ae");
    assert_eq!(letters(&read(&[("filter", &format!(r#"[{mine}, ["name", "is null"]]"#)), ("order", "username")]).1), "bd");
    assert_eq!(letters(&read(&[("filter", &format!(r#"[{mine}, ["permissions", "contains", [9]], ["role", "between", [3, 4]]]"#)), ("order", "username")]).1), "ce");
    assert_eq!(letters(&read(&[("filter", &format!(r#"[{mine}, ["created_at", ">", "2020-01-01T00:00:00Z"], ["username", "ilike", "%_B"]]"#))]).1), "b");

    // pages of two, each after the previous page's last row; NULL name sorts last ascending, key breaks ties
    let mut seen = String::new();
    let mut after: Option<String> = None;
    for _ in 0..3 {
        let mut pairs = vec![("column", "username,name".to_string()), ("filter", format!("[{mine}]")), ("order", "name".to_string()), ("limit", "2".to_string())];
        if let Some(after) = &after {
            pairs.push(("after", after.clone()));
        }
        let pairs: Vec<(&str, &str)> = pairs.iter().map(|(key, value)| (*key, value.as_str())).collect();
        let (_, page) = read(&pairs);
        seen.push_str(&letters(&page));
        after = page["message"]["after"].as_str().map(str::to_string);
    }
    assert_eq!((seen.as_str(), after), ("acebd", None));

    // b and c get parent a: each row carries its parent, children (newest first) and count, in one statement
    sql(&format!("UPDATE users SET parent_id = (SELECT id FROM users WHERE username = '{prefix}_a') WHERE username IN ('{prefix}_b', '{prefix}_c')"));
    let relation = r#"[{"table": "users", "from": "parent_id", "to": "id", "take": "row", "column": "username"}, {"table": "users", "from": "id", "to": "parent_id", "take": "count"}]"#;
    let (code, related) = read(&[("column", "username"), ("filter", &format!("[{mine}]")), ("order", "username"), ("relation", relation)]);
    assert_eq!(code, 200, "{related}");
    let rows = related["message"]["rows"].as_array().unwrap();
    assert_eq!(rows[0], json!({"username": format!("{prefix}_a"), "users": null, "users_count": 2}));
    assert_eq!(rows[1], json!({"username": format!("{prefix}_b"), "users": {"username": format!("{prefix}_a")}, "users_count": 0}));
    let (_, children) = read(&[("column", "username"), ("filter", &format!(r#"[["username", "=", "{prefix}_a"]]"#)), ("relation", r#"[{"table": "users", "from": "id", "to": "parent_id", "take": "rows", "limit": 1, "column": "username"}]"#)]);
    assert_eq!(children["message"]["rows"][0]["users"], json!([{"username": format!("{prefix}_c")}]));
    // `take: row` is the newest too (c, made after b)
    let (_, newest) = read(&[("column", "username"), ("filter", &format!(r#"[["username", "=", "{prefix}_a"]]"#)), ("relation", r#"[{"table": "users", "from": "id", "to": "parent_id", "take": "row", "column": "username"}]"#)]);
    assert_eq!(newest["message"]["rows"][0]["users"], json!({"username": format!("{prefix}_c")}));
    // two relations to one table need distinct keys (`as`); both defaulting to `users` is refused
    let (code, both) = read(&[("column", "username"), ("filter", &format!(r#"[["username", "=", "{prefix}_a"]]"#)), ("relation", r#"[{"table": "users", "from": "id", "to": "parent_id", "take": "row", "column": "username", "as": "child"}, {"table": "users", "from": "parent_id", "to": "id", "take": "row", "column": "username", "as": "parent"}, {"table": "users", "from": "id", "to": "parent_id", "take": "count", "as": "child_count"}]"#)]);
    assert_eq!((code, &both["message"]["rows"][0]), (200, &json!({"username": format!("{prefix}_a"), "child": {"username": format!("{prefix}_c")}, "parent": null, "child_count": 2})), "{both}");

    let refused_read = |pairs: &[(&str, &str)]| refused(port, "GET", &with_query("/admin/user-read", pairs), Some(&admin), Value::Null);
    assert_eq!(refused_read(&[("relation", r#"[{"table": "users", "from": "id", "to": "parent_id", "take": "row"}, {"table": "users", "from": "parent_id", "to": "id", "take": "row"}]"#)]), (400, r#"relation: the row already has 'users': name this relation's key with "as""#.to_string()));
    assert_eq!(refused_read(&[("column", "username,password")]), (400, "column 'password' cannot be read".to_string()));
    assert_eq!(refused_read(&[("filter", r#"[["password", "like", "%"]]"#)]), (400, "column 'password' cannot be read".to_string()));
    assert_eq!(refused_read(&[("page", "2")]), (400, "'page' is not accepted".to_string()));
    assert_eq!(refused_read(&[("relation", r#"[{"table": "log_api", "from": "id", "to": "created_by_id", "take": "count"}]"#)]), (400, "relation: table 'log_api' cannot be read".to_string()));
    assert_eq!(refused_read(&[("relation", r#"[{"table": "users", "from": "id", "to": "password", "take": "count"}]"#)]), (400, "relation: column 'password' of 'users' cannot be read".to_string()));
    // a relation looks up `to` once per row: refused unless an index starts with it (`email` has one)
    assert_eq!(refused_read(&[("relation", r#"[{"table": "users", "from": "username", "to": "name", "take": "count"}]"#)]), (400, r#"relation: 'users.name' has no index that starts with it, and a relation looks it up once per row: add one to 'users' in schema.json ("index": [{"method": "btree", "on": "name"}])"#.to_string()));
    assert_eq!(read(&[("filter", &format!("[{mine}]")), ("relation", r#"[{"table": "users", "from": "username", "to": "email", "take": "count"}]"#)]).0, 200);
    assert_eq!(refused_read(&[("limit", "100000")]), (400, "limit is a number from 1 to 1000".to_string()));
    assert_eq!(refused_read(&[("filter", r#"[["role", "=", "admin"]]"#)]).0, 400);
    assert_eq!(refused(port, "GET", "/admin/user-read", None, Value::Null), (401, "token missing".to_string()));

    sql(&users_delete(&format!("username LIKE '{prefix}%'")));
}

// `access` decides what a users route reads and takes. Here stricter than Electron's: the owner
// does not read their mobile and cannot change their email.
#[test]
fn access_decides_what_the_users_routes_read_and_take() {
    let port = free_port();
    let deployment = Deployment::new("access");
    deployment.schema(SCHEMA_EMPTY);
    let mut access: Value = access_whole();

    // an access problem stops startup, named: a column with its own route allowed, or an unknown column
    // (routes left out keep Electron's)
    let mut wrong = access.clone();
    wrong["PUT /my/profile-update"]["users"]["allowed_column"] = json!(["name", "role"]);
    deployment.access(&wrong.to_string());
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains("'api.json': 'PUT /my/profile-update': 'access': table 'users' cannot allow 'role' (it has its own route)"), "got: {message}");
    wrong["PUT /my/profile-update"]["users"]["allowed_column"] = json!(["name", "nothing"]);
    deployment.access(&wrong.to_string());
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains("'api.json': 'PUT /my/profile-update': 'access': table 'users' has no column 'nothing'"), "got: {message}");

    access["GET /my/profile"]["users"]["blocked_column"] = json!(["password", "session", "mobile"]);
    access["PUT /my/profile-update"]["users"]["allowed_column"] = json!(["name", "mobile"]);
    deployment.access(&access.to_string());
    let _server = deployment.serve(port);
    let username = mark("electron_test_access");
    let (code, pair) = call(port, "POST", "/signup", None, json!({"username": username, "password": "password-1", "role": 2}));
    assert_eq!(code, 200, "{pair}");
    let user = pair["message"]["access_token"].as_str().unwrap().to_string();
    let admin = root_token(port);

    // owner: mobile taken but never answered; email not taken
    let (code, row) = call(port, "PUT", "/my/profile-update", Some(&user), json!({"name": "Ravi", "mobile": "9876543210"}));
    assert_eq!((code, &row["message"]["name"]), (200, &json!("Ravi")), "{row}");
    assert!(row["message"].get("mobile").is_none() && row["message"].get("password").is_none() && row["message"].get("username").is_some(), "{row}");
    let (_, row) = call(port, "GET", "/my/profile", Some(&user), Value::Null);
    assert!(row["message"].get("mobile").is_none() && row["message"].get("password").is_none(), "{row}");
    assert_eq!(refused(port, "PUT", "/my/profile-update", Some(&user), json!({"email": "ravi@example.com"})), (400, "'email' is not accepted".to_string()));
    // admin entries are the repo's: mobile read, email changed
    let id = row["message"]["id"].clone();
    let (code, row) = call(port, "PUT", "/admin/user-update", Some(&admin), json!({"id": id, "email": "ravi@example.com"}));
    assert_eq!((code, &row["message"]["mobile"], &row["message"]["email"]), (200, &json!("9876543210"), &json!("ravi@example.com")), "{row}");
    let (_, rows) = call(port, "GET", &with_query("/admin/user-read", &[("filter", &format!(r#"[["id","=",{id}]]"#))]), Some(&admin), Value::Null);
    assert_eq!(rows["message"]["rows"][0]["mobile"], json!("9876543210"), "{rows}");
    assert!(rows["message"]["rows"][0].get("password").is_none());
    // a table not written under the route is unreachable by relation
    let relation = r#"[{"table":"message","from":"id","to":"created_by_id","take":"count"}]"#;
    assert_eq!(refused(port, "GET", &with_query("/admin/user-read", &[("relation", relation)]), Some(&admin), Value::Null), (400, "relation: table 'message' cannot be read".to_string()));
    sql(&users_delete(&format!("username = '{username}'")));
}

// Users shown to others by the columns access allows. /private/user-read ships off; switched on, a logged-in user gets id,
// created_at, username, name, role, permissions, last_active_at, deactivated_at (a deactivated user too, filtered out by
// deactivated_at); /public/user-read ships off with no column until a project writes some, and never shows a deactivated user.
#[test]
fn users_are_shown_to_others_only_when_switched_on() {
    let port = free_port();
    let deployment = Deployment::new("user_read");
    deployment.schema(SCHEMA_EMPTY);
    let shipped_api = api_shipped();
    assert_eq!((&shipped_api["GET /public/user-read"]["is_off"], &shipped_api["GET /private/user-read"]["is_off"]), (&json!(true), &json!(true)));
    let mut api: Value = api_unlogged();
    let shipped: Value = access_whole();
    assert_eq!((&shipped["GET /public/user-read"], &shipped["GET /private/user-read"]), (&json!({}), &json!({"users": {"allowed_column": ["id", "created_at", "username", "name", "role", "permissions", "last_active_at", "deactivated_at"]}})));
    // a project showing users to everyone switches the route on and writes the columns
    api["GET /public/user-read"]["is_off"] = json!(false);
    api["GET /public/user-read"]["rate_limit"] = Value::Null;
    deployment.api(&api.to_string());
    let mut access = shipped.clone();
    access["GET /public/user-read"] = json!({"users": {"allowed_column": ["id", "name"]}});
    deployment.access(&access.to_string());
    let _server = deployment.serve(port);
    let username = mark("electron_test_shown");
    let (code, pair) = call(port, "POST", "/signup", None, json!({"username": username, "password": "password-1", "role": 2}));
    assert_eq!(code, 200, "{pair}");
    let user = pair["message"]["access_token"].as_str().unwrap().to_string();
    let (_, row) = call(port, "PUT", "/my/profile-update", Some(&user), json!({"name": "Shown To Others", "email": "shown@example.com"}));
    let id = row["message"]["id"].clone();
    let mine = with_query("/private/user-read", &[("filter", &format!(r#"[["id","=",{id}]]"#)), ("column", "id,username,name")]);

    // allowed columns only; nothing else can be asked, filtered or ordered by
    assert_eq!(call(port, "GET", &mine, Some(&user), Value::Null), (200, json!({"status": 1, "message": {"rows": [{"id": id, "username": username, "name": "Shown To Others"}], "after": null}})));
    assert_eq!(refused(port, "GET", "/private/user-read", None, Value::Null), (401, "token missing".to_string()));
    for (key, value) in [("column", "id,email"), ("filter", r#"[["email","=","shown@example.com"]]"#), ("order", "mobile")] {
        assert_eq!(refused(port, "GET", &with_query("/private/user-read", &[(key, value)]), Some(&user), Value::Null).0, 400, "{key}={value}");
    }
    let public = with_query("/public/user-read", &[("filter", &format!(r#"[["id","=",{id}]]"#))]);
    assert_eq!(call(port, "GET", &public, None, Value::Null).1["message"]["rows"], json!([{"id": id, "name": "Shown To Others"}]));
    // a deactivated user is shown by neither, as a row or through a relation
    let relation = r#"[{"table":"users","from":"id","to":"id","take":"count"}]"#;
    assert_eq!(call(port, "GET", &format!("{public}&{}", &with_query("", &[("relation", relation)])[1..]), None, Value::Null).1["message"]["rows"][0]["users_count"], json!(1));
    sql(&format!("UPDATE users SET deactivated_at = now() WHERE id = {id}"));
    assert_eq!(call(port, "GET", &public, None, Value::Null).1["message"]["rows"], json!([]));
    // the private read ships `deactivated_at`: a deactivated user still answered (names on old work), and filtered out by it
    let other = call(port, "POST", "/signup", None, json!({"username": format!("{username}_other"), "password": "password-1", "role": 2})).1["message"]["access_token"].as_str().unwrap().to_string();
    assert_eq!(call(port, "GET", &mine, Some(&other), Value::Null).1["message"]["rows"], json!([{"id": id, "username": username, "name": "Shown To Others"}]));
    let active = with_query("/private/user-read", &[("filter", &format!(r#"[["id","=",{id}],["deactivated_at","is null"]]"#))]);
    assert_eq!(call(port, "GET", &active, Some(&other), Value::Null).1["message"]["rows"], json!([]));
    sql(&users_delete(&format!("username = '{username}_other'")));
    sql(&users_delete(&format!("id = {id}")));
}

// Object routes: a table is read only where its access writes it under the route, minus blocked
// columns; /my answers the caller's own rows; `users` is never read here.
#[test]
fn a_table_is_read_where_its_access_writes_it() {
    let port = free_port();
    let deployment = Deployment::new("object_read");
    deployment.schema(SCHEMA_LETTER);
    let mut access: Value = access_whole();
    access["GET /public/object-read/{table}"] = json!({"test": {"blocked_column": ["email"]}});
    access["GET /private/object-read/{table}"] = json!({"test": {}, "users": {"allowed_column": ["id", "username", "name"]}});
    access["GET /my/object-read/{table}"] = json!({"letter": {"blocked_column": ["read_at"], "owner_column": ["created_by_id", "received_by_id"]}});
    deployment.access(&access.to_string());
    let mut api: Value = api_unlogged();
    api["GET /public/object-read/{table}"]["rate_limit"] = Value::Null;
    deployment.api(&api.to_string());
    let _server = deployment.serve(port);

    // two users; a `test` row by the first; three messages between them
    let mark = mark("electron_test_object");
    let signup = |name: &str| {
        let (token, id) = user_made(port, &format!("{mark}_{name}"));
        assert_eq!(call(port, "PUT", "/my/profile-update", Some(&token), json!({"name": format!("Name {name}")})).0, 200);
        (token, id)
    };
    let ((first, first_id), (second, second_id)) = (signup("a"), signup("b"));
    sql(&format!("INSERT INTO test (title, email, created_by_id) VALUES ('{mark}', 'kept@example.com', {first_id})"));
    sql(&format!("INSERT INTO letter (description, created_by_id, received_by_id) VALUES ('{mark} 1', {first_id}, {second_id}), ('{mark} 2', {first_id}, {second_id}), ('{mark} 3', {second_id}, {first_id})"));
    let marked = |path: &str, column: &str, more: &[(&str, &str)]| with_query(path, &[&[("filter", format!(r#"[["{column}","like","{mark}%"]]"#).as_str())], more].concat());
    let rows = |answer: (u16, Value)| answer.1["message"]["rows"].as_array().unwrap_or_else(|| panic!("no rows: {}", answer.1)).clone();

    // public: no token; blocked column not answered nor askable
    let found = rows(call(port, "GET", &marked("/public/object-read/test", "title", &[]), None, Value::Null));
    assert!(found.len() == 1 && found[0]["title"] == json!(mark) && found[0].get("email").is_none(), "{found:?}");
    assert_eq!(refused(port, "GET", "/public/object-read/test?column=id,email", None, Value::Null), (400, "column 'email' cannot be read".to_string()));
    // a table not written under the route, and `users`, are not read
    assert_eq!(refused(port, "GET", "/public/object-read/message", None, Value::Null), (400, "table 'message' cannot be read".to_string()));
    assert_eq!(refused(port, "GET", "/private/object-read/users", Some(&first), Value::Null), (400, "table 'users' has its own routes (user-read)".to_string()));
    assert_eq!(refused(port, "GET", "/admin/object-read/users", Some(&first), Value::Null).0, 403);
    // private: token; email readable; creator via relation, as others may see a user
    assert_eq!(refused(port, "GET", "/private/object-read/test", None, Value::Null), (401, "token missing".to_string()));
    let relation = r#"[{"table":"users","from":"created_by_id","to":"id","take":"row"}]"#;
    let found = rows(call(port, "GET", &marked("/private/object-read/test", "title", &[("column", "title,email"), ("relation", relation)]), Some(&second), Value::Null));
    assert_eq!(found, [json!({"title": mark, "email": "kept@example.com", "users": {"id": first_id, "username": format!("{mark}_a"), "name": "Name a"}})]);

    // my: own rows by the owner column named; a filter cannot reach another's
    let mine = |token: &str, more: &[(&str, &str)]| rows(call(port, "GET", &marked("/my/object-read/letter", "description", &[&[("column", "description"), ("order", "id asc")], more].concat()), Some(token), Value::Null));
    assert_eq!(mine(&first, &[]), [json!({"description": format!("{mark} 1")}), json!({"description": format!("{mark} 2")})]);
    assert_eq!(mine(&first, &[("owner", "received_by_id")]), [json!({"description": format!("{mark} 3")})]);
    assert_eq!(mine(&second, &[]), [json!({"description": format!("{mark} 3")})]);
    let others = with_query("/my/object-read/letter", &[("filter", &format!(r#"[["created_by_id","=",{first_id}]]"#))]);
    assert_eq!(rows(call(port, "GET", &others, Some(&second), Value::Null)), Vec::<Value>::new());
    // `owner=any`: sent or received, one list with pages of its own; group and export the same
    let all = [json!({"description": format!("{mark} 1")}), json!({"description": format!("{mark} 2")}), json!({"description": format!("{mark} 3")})];
    assert_eq!(mine(&first, &[("owner", "any")]), all);
    assert_eq!(mine(&second, &[("owner", "any")]), all);
    let paged = |after: Option<&str>| call(port, "GET", &marked("/my/object-read/letter", "description", &[&[("column", "description"), ("order", "id asc"), ("limit", "2"), ("owner", "any")], after.map(|after| ("after", after)).as_slice()].concat()), Some(&first), Value::Null).1["message"].clone();
    let page = paged(None);
    let after = page["after"].as_str().expect("a second page").to_string();
    assert_eq!(paged(Some(&after))["rows"], json!([all[2]]));
    let other_list = marked("/my/object-read/letter", "description", &[("order", "id asc"), ("owner", "created_by_id"), ("after", &after)]);
    assert_eq!(refused(port, "GET", &other_list, Some(&first), Value::Null), (400, "after does not belong to this list: start from the first page".to_string()));
    let grouped = call(port, "GET", &marked("/my/object-group/letter", "description", &[("group", "received_by_id"), ("owner", "any")]), Some(&first), Value::Null).1;
    assert_eq!(grouped["message"], json!({"rows": [{"received_by_id": second_id, "count": 2}, {"received_by_id": first_id, "count": 1}], "is_more": false}));
    let (code, csv) = send(port, "GET", &marked("/my/object-export/letter", "description", &[("column", "description"), ("order", "id asc"), ("owner", "any")]), &[("Authorization", &format!("Bearer {second}"))], "");
    assert_eq!((code, csv), (200, format!("description\n{mark} 1\n{mark} 2\n{mark} 3\n")));
    assert_eq!(refused(port, "GET", "/my/object-read/letter?owner=user_id", Some(&first), Value::Null), (400, "owner is one of created_by_id, received_by_id, any".to_string()));
    assert_eq!(refused(port, "GET", "/my/object-read/letter?owner=description", Some(&first), Value::Null), (400, "owner is one of created_by_id, received_by_id, any".to_string()));
    assert_eq!(refused(port, "GET", "/my/object-read/letter?owner=created_by_id&owner=received_by_id", Some(&first), Value::Null), (400, "'owner' is sent twice".to_string()));
    assert_eq!(refused(port, "GET", "/my/object-read/letter?column=read_at", Some(&first), Value::Null), (400, "column 'read_at' cannot be read".to_string()));
    assert_eq!(refused(port, "GET", "/my/object-read/test", Some(&first), Value::Null), (400, "table 'test' cannot be read".to_string()));

    // admin: by permission, every row
    assert_eq!(refused(port, "GET", "/admin/object-read/letter", Some(&first), Value::Null), (403, "permission missing".to_string()));
    let admin = root_token(port);
    assert_eq!(rows(call(port, "GET", &marked("/admin/object-read/letter", "description", &[]), Some(&admin), Value::Null)).len(), 3);

    sql(&format!("DELETE FROM letter WHERE description LIKE '{mark}%'"));
    sql(&format!("DELETE FROM test WHERE title = '{mark}'"));
    sql(&users_delete(&format!("id IN ({first_id}, {second_id})")));
}

// `allowed_column` answers and takes those columns alone, on every route kind (as `blocked_column`
// does all but those): others are not answered, askable, filterable, orderable, groupable or reachable
// by relation, and are refused when sent.
#[test]
fn a_table_that_allows_columns_is_answered_and_taken_by_those_alone() {
    let port = free_port();
    let deployment = Deployment::new("object_allowed");
    deployment.schema(SCHEMA_LETTER);
    let mut access: Value = access_whole();
    access["GET /private/object-read/{table}"] = json!({"letter": {}, "test": {"allowed_column": ["id", "title", "created_by_id"]}});
    access["GET /admin/object-read/{table}"] = json!({"test": {"allowed_column": ["id", "title", "code"]}});
    access["GET /admin/object-group/{table}"] = json!({"test": {"allowed_column": ["code", "type"]}});
    access["GET /admin/object-export/{table}"] = json!({"test": {"allowed_column": ["id", "title"]}});
    access["POST /admin/object-create/{table}"] = json!({"test": {"allowed_column": ["title", "code", "type"]}});
    access["PUT /admin/object-update/{table}"] = json!({"test": {"allowed_column": ["title"]}});
    access["POST /admin/object-import-create/{table}"] = json!({"test": {"allowed_column": ["title", "code"]}});
    // import-update takes the update's rule
    deployment.access(&access.to_string());
    let mut api: Value = api_unlogged();
    for route in ["POST /admin/object-import-create/{table}", "PUT /admin/object-import-update/{table}"] {
        api[route]["rate_limit"] = Value::Null;
    }
    deployment.api(&api.to_string());
    let _server = deployment.serve(port);
    let mark = mark("electron_test_allowed");
    let admin = root_token(port);
    let (code, pair) = call(port, "POST", "/signup", None, json!({"username": mark, "password": "password-1", "role": 2}));
    assert_eq!(code, 200, "{pair}");
    let user = pair["message"]["access_token"].as_str().unwrap().to_string();
    let user_id = call(port, "GET", "/my/profile", Some(&user), Value::Null).1["message"]["id"].as_i64().unwrap();
    let marked = format!(r#"[["code","=","{mark}"]]"#);

    // create: listed columns taken, others refused; row returned as the admin reads it
    let (code, row) = call(port, "POST", "/admin/object-create/test", Some(&admin), json!({"title": "one", "code": mark, "type": 1}));
    assert_eq!(code, 200, "{row}");
    assert_eq!(row["message"].as_object().unwrap().keys().collect::<Vec<_>>(), ["id", "title", "code"], "{row}");
    let id = row["message"]["id"].as_i64().unwrap();
    assert_eq!(refused(port, "POST", "/admin/object-create/test", Some(&admin), json!({"title": "x", "rating": 4})), (400, "'rating' is not accepted".to_string()));
    assert_eq!(call(port, "PUT", "/admin/object-update/test", Some(&admin), json!({"id": id, "title": "one changed"})).0, 200);
    assert_eq!(refused(port, "PUT", "/admin/object-update/test", Some(&admin), json!({"id": id, "code": "x"})), (400, "'code' is not accepted".to_string()));
    // imports: the header names only listed columns
    let file = |method: &str, action: &str, csv: &str| {
        let (code, text) = send(port, method, &format!("/admin/object-import-{action}/test"), &[("Authorization", &format!("Bearer {admin}")), ("Content-Type", "text/csv")], csv);
        (code, serde_json::from_str::<Value>(&text).unwrap_or_else(|_| panic!("not JSON: {text}"))["message"].clone())
    };
    assert_eq!(file("POST", "create", &format!("title,code\ntwo,{mark}\n")), (200, json!({"created": 1})));
    assert_eq!(file("POST", "create", &format!("title,code,rating\nthree,{mark},1\n")), (400, json!("'rating' is not accepted")));
    assert_eq!(file("PUT", "update", &format!("id,title\n{id},one again\n")), (200, json!({"updated": 1})));
    assert_eq!(file("PUT", "update", &format!("id,code\n{id},x\n")), (400, json!("'code' is not accepted")));

    // read: listed columns only; others not askable, filterable or orderable
    let (code, found) = call(port, "GET", &with_query("/admin/object-read/test", &[("filter", &marked), ("order", "id asc")]), Some(&admin), Value::Null);
    assert_eq!((code, &found["message"]["rows"][0]), (200, &json!({"id": id, "title": "one again", "code": mark})), "{found}");
    let read = |query: &[(&str, &str)]| refused(port, "GET", &with_query("/admin/object-read/test", query), Some(&admin), Value::Null);
    assert_eq!(read(&[("column", "id,rating")]), (400, "column 'rating' cannot be read".to_string()));
    assert_eq!(read(&[("filter", r#"[["rating","=",1]]"#)]), (400, "column 'rating' cannot be read".to_string()));
    assert_eq!(read(&[("order", "rating")]), (400, "column 'rating' cannot be read".to_string()));
    let (code, groups) = call(port, "GET", &with_query("/admin/object-group/test", &[("filter", &marked), ("group", "code")]), Some(&admin), Value::Null);
    assert_eq!((code, groups["message"]["rows"].clone()), (200, json!([{"code": mark, "count": 2}])));
    assert_eq!(refused(port, "GET", "/admin/object-group/test?group=status", Some(&admin), Value::Null), (400, "column 'status' cannot be read".to_string()));
    let (code, csv) = send(port, "GET", &with_query("/admin/object-export/test", &[("filter", &format!(r#"[["id","=",{id}]]"#))]), &[("Authorization", &format!("Bearer {admin}"))], "");
    assert_eq!((code, csv), (200, format!("id,title\n{id},one again\n")));
    assert_eq!(refused(port, "GET", "/admin/object-export/test?column=code", Some(&admin), Value::Null), (400, "column 'code' cannot be read".to_string()));

    // a relation reaches the table by its listed columns only
    sql(&format!("UPDATE test SET created_by_id = {user_id} WHERE code = '{mark}'"));
    sql(&format!("INSERT INTO letter (description, created_by_id, received_by_id) VALUES ('{mark}', {user_id}, {user_id})"));
    let relation = |relation: &str| with_query("/private/object-read/letter", &[("filter", &format!(r#"[["description","=","{mark}"]]"#)), ("column", "description"), ("relation", relation)]);
    let (code, found) = call(port, "GET", &relation(r#"[{"table":"test","from":"created_by_id","to":"created_by_id","take":"rows"}]"#), Some(&user), Value::Null);
    assert_eq!(code, 200, "{found}");
    assert!(found["message"]["rows"][0]["test"].as_array().is_some_and(|rows| rows.len() == 2 && rows.iter().all(|row| row.as_object().unwrap().keys().collect::<Vec<_>>() == ["id", "created_by_id", "title"])), "{found}");
    assert_eq!(refused(port, "GET", &relation(r#"[{"table":"test","from":"created_by_id","to":"created_by_id","take":"rows","column":"code"}]"#), Some(&user), Value::Null), (400, "relation: column 'code' of 'test' cannot be read".to_string()));
    assert_eq!(refused(port, "GET", &relation(r#"[{"table":"test","from":"created_by_id","to":"created_by_id","take":"max","of":"rating"}]"#), Some(&user), Value::Null), (400, "relation: column 'rating' of 'test' cannot be read".to_string()));

    sql(&format!("DELETE FROM letter WHERE description = '{mark}'"));
    sql(&format!("DELETE FROM test WHERE code = '{mark}'"));
    sql(&users_delete(&format!("id = {user_id}")));
}

// Create routes: one row of a table written under the route's access; Electron-filled and blocked
// columns are refused.
#[test]
fn a_row_is_created_where_its_access_writes_the_table() {
    let port = free_port();
    let deployment = Deployment::new("object_create");
    deployment.schema(SCHEMA_EMPTY);
    let mut access: Value = access_whole();
    // public: creates, can't set status, reads back no email; admin: creates, its tier doesn't read the table
    access["POST /public/object-create/{table}"] = json!({"test": {"blocked_column": ["status"]}});
    access["GET /public/object-read/{table}"] = json!({"test": {"blocked_column": ["email"]}});
    access["GET /admin/object-read/{table}"] = json!({});
    deployment.access(&access.to_string());
    let mut api: Value = api_unlogged();
    api["POST /public/object-create/{table}"]["rate_limit"] = Value::Null;
    deployment.api(&api.to_string());
    let _server = deployment.serve(port);
    let mark = mark("electron_test_create");
    let (code, pair) = call(port, "POST", "/signup", None, json!({"username": mark, "password": "password-1", "role": 2}));
    assert_eq!(code, 200, "{pair}");
    let user = pair["message"]["access_token"].as_str().unwrap().to_string();
    let user_id = call(port, "GET", "/my/profile", Some(&user), Value::Null).1["message"]["id"].as_i64().unwrap();
    let admin = root_token(port);

    // my: row is the caller's; values cast to column types; unsent columns take defaults
    let (code, row) = call(port, "POST", "/my/object-create/test", Some(&user), json!({"title": mark, "email": "made@example.com", "rating": 4.5, "tags": ["a", "b"], "metadata": {"k": 1}}));
    let made = &row["message"];
    assert_eq!((code, &made["title"], &made["created_by_id"], &made["rating"], &made["tags"], &made["metadata"], &made["status"]), (200, &json!(mark), &json!(user_id), &json!(4.5), &json!(["a", "b"]), &json!({"k": 1}), &json!(1)), "{row}");
    assert!(made["id"].as_i64().is_some() && made["created_at"].is_string());
    assert_eq!(call(port, "GET", &with_query("/my/object-read/test", &[("column", "title")]), Some(&user), Value::Null).1["message"]["rows"], json!([{"title": mark}]));

    let refuse = |body: Value| refused(port, "POST", "/my/object-create/test", Some(&user), body);
    assert_eq!(refuse(json!({"title": "x", "id": 5, "created_by_id": 1, "created_at": "2026-01-01", "nothing": 1})), (400, "'id' is not accepted; 'created_by_id' is not accepted; 'created_at' is not accepted; 'nothing' is not accepted".to_string()));
    assert_eq!(refuse(json!({})), (400, "send at least one column".to_string()));
    assert_eq!(refuse(json!({"title": "x", "rating": "high", "tags": "a"})), (400, "'tags' must be a list; 'rating' must be a number".to_string()));
    assert_eq!(refuse(json!({"title": "  "})), (400, "'title' cannot be empty or only spaces".to_string()));
    assert_eq!(refuse(json!({"email": "made@example.com"})), (400, "'title' cannot be null".to_string()));
    assert_eq!(refuse(json!({"title": "x", "rating": 11})), (400, "check failed: test_rating_range".to_string()));
    assert_eq!(refuse(json!({"title": "x", "email": "not an email"})), (400, "check failed: test_email_format".to_string()));
    assert_eq!(call(port, "POST", "/my/object-create/test", Some(&user), json!({"title": mark, "code": mark, "type": 1})).0, 200);
    assert_eq!(refuse(json!({"title": mark, "code": mark, "type": 1})).0, 409);
    assert_eq!(refused(port, "POST", "/my/object-create/test", None, json!({"title": "x"})), (401, "token missing".to_string()));
    // a table not written under the route; `users` and the log never
    for table in ["message", "users", "log_api"] {
        assert_eq!(refused(port, "POST", &format!("/my/object-create/{table}"), Some(&user), json!({"description": "x"})), (400, format!("table '{table}' cannot be created in")));
    }

    // public: no token, no creator; blocked column refused; row returned as the public reads it
    let (code, row) = call(port, "POST", "/public/object-create/test", None, json!({"title": mark, "email": "public@example.com"}));
    assert_eq!((code, &row["message"]["created_by_id"], &row["message"]["title"]), (200, &Value::Null, &json!(mark)), "{row}");
    assert!(row["message"].get("email").is_none(), "{row}");
    assert_eq!(refused(port, "POST", "/public/object-create/test", None, json!({"title": "x", "status": 2})), (400, "'status' is not accepted".to_string()));
    // admin: by permission, admin is creator; the row returned as the admin's read answers it (every column)
    assert_eq!(refused(port, "POST", "/admin/object-create/test", Some(&user), json!({"title": "x"})), (403, "permission missing".to_string()));
    let (code, row) = call(port, "POST", "/admin/object-create/test", Some(&admin), json!({"title": mark, "status": 3}));
    assert_eq!(code, 200, "{row}");
    assert_eq!((&row["message"]["title"], &row["message"]["status"]), (&json!(mark), &json!(3)), "{row}");
    assert_eq!(sql(&format!("SELECT created_by_id || ' ' || status FROM test WHERE id = {}", row["message"]["id"])), ["1 3"]);

    assert_eq!(sql(&format!("SELECT count(*) FROM test WHERE title = '{mark}'")), ["4"]);
    sql(&format!("DELETE FROM test WHERE title = '{mark}'"));
    sql(&users_delete(&format!("id = {user_id}")));
}

// Update routes: a row by key, where access writes the table under the route; on /my it must be the
// caller's by the route's owner_column.
#[test]
fn a_row_is_updated_only_by_who_its_access_lets() {
    let port = free_port();
    let deployment = Deployment::new("object_update");
    deployment.schema(SCHEMA_LETTER);
    let mut access: Value = access_whole();
    // a message is read by sender or receiver, changed only by the sender
    access["GET /my/object-read/{table}"] = json!({"test": {}, "letter": {"owner_column": ["created_by_id", "received_by_id"]}});
    access["PUT /my/object-update/{table}"] = json!({"test": {"blocked_column": ["status"]}, "letter": {"blocked_column": ["received_by_id"]}});
    access["GET /admin/object-read/{table}"] = json!({});
    deployment.access(&access.to_string());
    deployment.api(&api_unlogged().to_string());
    let _server = deployment.serve(port);
    let mark = mark("electron_test_update");
    let signup = |name: &str| user_made(port, &format!("{mark}_{name}"));
    let ((first, first_id), (second, second_id)) = (signup("a"), signup("b"));
    let admin = root_token(port);
    let id = call(port, "POST", "/my/object-create/test", Some(&first), json!({"title": mark, "rating": 4, "email": "kept@example.com"})).1["message"]["id"].as_i64().expect("the row is created");

    // owner: sent columns change, null clears, unsent stay; updated_by_id written
    let (code, row) = call(port, "PUT", "/my/object-update/test", Some(&first), json!({"id": id, "title": format!("{mark} changed"), "rating": null}));
    let now = &row["message"];
    assert_eq!((code, &now["title"], &now["rating"], &now["email"], &now["updated_by_id"], &now["created_by_id"]), (200, &json!(format!("{mark} changed")), &Value::Null, &json!("kept@example.com"), &json!(first_id), &json!(first_id)), "{row}");
    assert!(now["updated_at"].is_string(), "{row}");
    let refuse = |body: Value| refused(port, "PUT", "/my/object-update/test", Some(&first), body);
    assert_eq!(refuse(json!({"title": "x"})), (400, "'id' is required".to_string()));
    assert_eq!(refuse(json!({"id": id})), (400, "send at least one column to change".to_string()));
    assert_eq!(refuse(json!({"id": id, "status": 2, "created_by_id": second_id, "updated_at": "2026-01-01", "nothing": 1})), (400, "'status' is not accepted; 'created_by_id' is not accepted; 'updated_at' is not accepted; 'nothing' is not accepted".to_string()));
    assert_eq!(refuse(json!({"id": "one", "title": "x"})), (400, "'id' must be a whole number".to_string()));
    assert_eq!(refuse(json!({"id": id, "rating": 11})), (400, "check failed: test_rating_range".to_string()));
    assert_eq!(refuse(json!({"id": id, "title": null})), (400, "'title' cannot be null".to_string()));
    assert_eq!(refuse(json!({"id": 999_999_999_999_i64, "title": "x"})), (404, "row not found".to_string()));
    assert_eq!(refused(port, "PUT", "/my/object-update/test?limit=5", Some(&first), json!({"id": id, "title": "x"})), (400, "'limit' is not accepted".to_string()));
    assert_eq!(refused(port, "PUT", "/my/object-update/test", None, json!({"id": id, "title": "x"})), (401, "token missing".to_string()));
    for table in ["log_api", "users", "nothing"] {
        assert_eq!(refused(port, "PUT", &format!("/my/object-update/{table}"), Some(&first), json!({"id": 1, "name": "x"})), (400, format!("table '{table}' cannot be updated")));
    }
    // another's row answers like a missing one, and stays unchanged
    assert_eq!(refused(port, "PUT", "/my/object-update/test", Some(&second), json!({"id": id, "title": "taken"})), (404, "row not found".to_string()));
    assert_eq!(sql(&format!("SELECT title FROM test WHERE id = {id}")), [format!("{mark} changed")]);

    // whose row differs by action: receiver reads but cannot change; sender can
    let message = sql(&format!("INSERT INTO letter (description, created_by_id, received_by_id) VALUES ('{mark}', {first_id}, {second_id}) RETURNING id"))[0].parse::<i64>().unwrap();
    let received = with_query("/my/object-read/letter", &[("owner", "received_by_id"), ("column", "id")]);
    assert_eq!(call(port, "GET", &received, Some(&second), Value::Null).1["message"]["rows"], json!([{"id": message}]));
    assert_eq!(refused(port, "PUT", "/my/object-update/letter", Some(&second), json!({"id": message, "description": "rewritten"})), (404, "row not found".to_string()));
    assert_eq!(refused(port, "PUT", "/my/object-update/letter?owner=received_by_id", Some(&second), json!({"id": message, "description": "rewritten"})), (400, "owner is one of created_by_id".to_string()));
    assert_eq!(refused(port, "PUT", "/my/object-update/letter?owner=any", Some(&second), json!({"id": message, "description": "rewritten"})), (400, "owner is one of created_by_id".to_string()));
    assert_eq!(refused(port, "PUT", "/my/object-update/letter", Some(&first), json!({"id": message, "received_by_id": first_id})), (400, "'received_by_id' is not accepted".to_string()));
    let (code, row) = call(port, "PUT", "/my/object-update/letter?owner=created_by_id", Some(&first), json!({"id": message, "description": format!("{mark} edited")}));
    assert_eq!((code, &row["message"]["description"], &row["message"]["received_by_id"]), (200, &json!(format!("{mark} edited")), &json!(second_id)), "{row}");

    // admin: by permission, any row, owner-blocked columns too; the row returned as the admin's read answers it (every column)
    assert_eq!(refused(port, "PUT", "/admin/object-update/test", Some(&first), json!({"id": id, "status": 3})), (403, "permission missing".to_string()));
    let (code, row) = call(port, "PUT", "/admin/object-update/test", Some(&admin), json!({"id": id, "status": 3}));
    assert_eq!((code, &row["message"]["id"], &row["message"]["status"]), (200, &json!(id), &json!(3)), "{row}");
    assert_eq!(sql(&format!("SELECT status || ' ' || updated_by_id || ' ' || created_by_id FROM test WHERE id = {id}")), [format!("3 1 {first_id}")]);

    sql(&format!("DELETE FROM letter WHERE id = {message}"));
    sql(&format!("DELETE FROM test WHERE id = {id}"));
    sql(&users_delete(&format!("id IN ({first_id}, {second_id})")));
}

// Delete routes: keys in the query string, where access writes the table; on /my all must be the
// caller's; all or nothing.
#[test]
fn rows_are_deleted_only_by_who_its_access_lets() {
    let port = free_port();
    let deployment = Deployment::new("object_delete");
    deployment.schema(SCHEMA_EMPTY);
    deployment.access(ACCESS_EMPTY);
    deployment.api(&api_unlogged().to_string());
    let _server = deployment.serve(port);
    let document: Value = serde_json::from_str(&request(port, "GET", "/openapi.json").1).expect("the API list is JSON");
    // an object route's table box lists the tables its access writes, each with body fields (writes) and
    // owner columns (/my)
    let update = &document["paths"]["/my/object-update/{table}"]["put"];
    assert_eq!(update["parameters"][0], json!({"name": "table", "in": "path", "required": true, "schema": {"type": "string", "enum": ["test"], "default": "test"}}));
    assert_eq!((&update["x-tables"]["test"]["owner_column"], &update["x-tables"]["test"]["required"]), (&json!(["created_by_id"]), &json!(["id"])));
    assert_eq!((&update["x-tables"]["test"]["properties"]["id"], &update["x-tables"]["test"]["properties"]["tags"], &update["x-tables"]["test"]["properties"]["metadata"]), (&json!({"type": "integer"}), &json!({"type": "array"}), &json!({"type": "object"})));
    assert!(update["x-tables"]["test"]["properties"].get("created_at").is_none());
    assert_eq!(document["paths"]["/my/object-read/{table}"]["get"]["x-tables"], json!({"test": {"owner_column": ["created_by_id"]}}));
    assert_eq!(document["paths"]["/public/object-read/{table}"]["get"]["x-tables"], json!({"test": {"owner_column": []}}));
    assert!(document["paths"]["/admin/user-read"]["get"].get("x-tables").is_none());
    // a delete takes keys in the query, no body: no body and no table fields listed (the API page would
    // show them as body rows)
    for path in ["/my/object-delete/{table}", "/admin/object-delete/{table}"] {
        let delete = &document["paths"][path]["delete"];
        assert!(delete.get("requestBody").is_none() && delete["x-tables"]["test"].get("properties").is_none() && delete["x-tables"]["test"].get("required").is_none(), "{path}: {delete}");
        assert!(delete["parameters"].as_array().unwrap().iter().any(|parameter| parameter["name"] == "id" && parameter["in"] == "query" && parameter["required"] == true), "{path}");
    }
    assert_eq!(document["paths"]["/my/object-delete/{table}"]["delete"]["x-tables"], json!({"test": {"owner_column": ["created_by_id"]}}));
    // a route with no table written keeps a plain box
    assert!(document["paths"]["/admin/user-read"]["get"]["parameters"].as_array().unwrap().iter().all(|parameter| parameter["schema"].get("enum").is_none()));
    let mark = mark("electron_test_delete");
    let signup = |name: &str| user_made(port, &format!("{mark}_{name}"));
    let ((first, first_id), (second, second_id)) = (signup("a"), signup("b"));
    let admin = root_token(port);
    let make = |token: &str| call(port, "POST", "/my/object-create/test", Some(token), json!({"title": mark})).1["message"]["id"].as_i64().expect("the row is created");
    let (one, two, three, other) = (make(&first), make(&first), make(&first), make(&second));
    let left = || sql(&format!("SELECT count(*) FROM test WHERE title = '{mark}'"))[0].clone();
    let delete = |tier: &str, token: Option<&str>, query: &str| call(port, "DELETE", &format!("/{tier}/object-delete/test?{query}"), token, Value::Null);
    let refused_with = |tier: &str, token: Option<&str>, query: &str| { let (code, answer) = delete(tier, token, query); (code, answer["message"].as_str().unwrap_or_default().to_string()) };

    // refusals, each named; none removes anything
    assert_eq!(refused_with("my", Some(&first), ""), (400, "'id' is required".to_string()));
    assert_eq!(refused_with("admin", Some(&admin), ""), (400, "'id' is required".to_string()));
    assert_eq!(refused_with("my", Some(&first), "id=one"), (400, "'id' is whole numbers, comma separated".to_string()));
    assert_eq!(refused_with("my", Some(&first), &format!("id={one},")), (400, "'id' is whole numbers, comma separated".to_string()));
    assert_eq!(refused_with("my", Some(&first), &format!("id={one},{one}")), (400, format!("'id' names {one} twice")));
    assert_eq!(refused_with("my", Some(&first), &format!("id={one}&id={two}")), (400, "'id' is sent twice".to_string()));
    assert_eq!(refused_with("my", Some(&first), &format!("id={one}&limit=5")), (400, "'limit' is not accepted".to_string()));
    assert_eq!(refused_with("my", Some(&first), &format!("id={one}&owner=updated_by_id")), (400, "owner is one of created_by_id".to_string()));
    assert_eq!(refused_with("my", Some(&first), &format!("id={}", (1..=101).map(|id| id.to_string()).collect::<Vec<_>>().join(","))), (400, "'id' holds 1 to 100 values".to_string()));
    assert_eq!(refused_with("my", None, &format!("id={one}")), (401, "token missing".to_string()));
    assert_eq!(refused_with("admin", Some(&first), &format!("id={one}")), (403, "permission missing".to_string()));
    for table in ["message", "users", "log_api"] {
        assert_eq!(refused(port, "DELETE", &format!("/my/object-delete/{table}?id=1"), Some(&first), Value::Null), (400, format!("table '{table}' cannot be deleted from")));
    }
    // another's row answers like a missing one; one among several stops them all
    assert_eq!(refused_with("my", Some(&first), &format!("id={other}")), (404, "row not found".to_string()));
    assert_eq!(refused_with("my", Some(&first), "id=999999999999"), (404, "row not found".to_string()));
    assert_eq!(refused_with("my", Some(&first), &format!("id={one},{other},{two}")), (404, "1 of 3 rows not found: nothing is deleted".to_string()));
    assert_eq!(left(), "4");

    // owner removes one, then several; admin removes any
    assert_eq!(delete("my", Some(&first), &format!("id={one}")), (200, json!({"status": 1, "message": {"deleted": 1}})));
    assert_eq!(delete("my", Some(&first), &format!("id={two},%20{three}&owner=created_by_id")), (200, json!({"status": 1, "message": {"deleted": 2}})));
    assert_eq!(left(), "1");
    assert_eq!(refused_with("my", Some(&first), &format!("id={one}")), (404, "row not found".to_string()));
    assert_eq!(delete("admin", Some(&admin), &format!("id={other}")), (200, json!({"status": 1, "message": {"deleted": 1}})));
    assert_eq!(left(), "0");

    sql(&users_delete(&format!("id IN ({first_id}, {second_id})")));
}

// `cache`: a GET answers from memory until ttl ends; checks still run every request; writes unseen
// until then.
#[test]
fn a_cached_route_answers_from_memory_until_its_time_ends() {
    let port = free_port();
    let deployment = Deployment::new("cache");
    deployment.schema(SCHEMA_EMPTY);
    let mut api: Value = api_unlogged();
    api["GET /public/object-read/{table}"]["cache"] = json!({"ttl_sec": 2, "is_per_user": false});
    api["GET /public/object-read/{table}"]["rate_limit"] = Value::Null;
    api["GET /my/object-read/{table}"]["cache"] = json!({"ttl_sec": 60, "is_per_user": true});
    deployment.api(&api.to_string());
    let _server = deployment.serve(port);
    let mark = mark("electron_test_cache");
    let signup = |name: &str| user_made(port, &format!("{mark}_{name}"));
    let ((first, first_id), (second, second_id)) = (signup("a"), signup("b"));
    let make = |token: &str| call(port, "POST", "/my/object-create/test", Some(token), json!({"title": mark})).1["message"]["id"].as_i64().expect("the row is created");
    let count = |path: &str, token: Option<&str>| call(port, "GET", path, token, Value::Null).1["message"]["rows"].as_array().map(Vec::len);
    let public = with_query("/public/object-read/test", &[("filter", &format!(r#"[["title","=","{mark}"]]"#)), ("column", "id")]);
    let mine = with_query("/my/object-read/test", &[("column", "id")]);

    // shared: first answer kept; a later row is unseen until ttl ends
    make(&first);
    assert_eq!(count(&public, None), Some(1));
    make(&first);
    assert_eq!(count(&public, None), Some(1));
    let (head, _) = request(port, "GET", &public);
    assert!(head == 200);
    // another query string is another entry
    assert_eq!(count(&format!("{public}&limit=50"), None), Some(2));
    // non-200 not kept
    assert_eq!(refused(port, "GET", "/public/object-read/test?column=nothing", None, Value::Null), (400, "column 'nothing' cannot be read".to_string()));
    std::thread::sleep(std::time::Duration::from_millis(2100));
    assert_eq!(count(&public, None), Some(2));

    // per user: own answer each; token still checked every request
    assert_eq!((count(&mine, Some(&first)), count(&mine, Some(&second))), (Some(2), Some(0)));
    make(&second);
    assert_eq!((count(&mine, Some(&first)), count(&mine, Some(&second))), (Some(2), Some(0)));
    assert_eq!(refused(port, "GET", &mine, None, Value::Null), (401, "token missing".to_string()));
    assert_eq!(refused(port, "GET", &mine, Some("not-a-token"), Value::Null).0, 401);

    // expired: concurrent requests make it once; the rest wait and get that answer
    std::thread::sleep(std::time::Duration::from_millis(2100));
    let together: Vec<String> = std::thread::scope(|scope| (0..8).map(|_| scope.spawn(|| head_of(port, &public, &[]).to_lowercase())).collect::<Vec<_>>().into_iter().map(|thread| thread.join().unwrap()).collect());
    assert_eq!(together.iter().filter(|head| head.starts_with("http/1.1 200") && !head.contains("x-cache: hit")).count(), 1, "{together:?}");
    assert_eq!(together.iter().filter(|head| head.contains("x-cache: hit")).count(), 7);

    // large answer gzipped once when kept: gzip readers get that, others the plain one
    sql(&format!("INSERT INTO test (title, code, type) SELECT '{mark}', '{mark} makes twenty rows a large answer', g FROM generate_series(1, 20) g"));
    let large = with_query("/public/object-read/test", &[("filter", &format!(r#"[["title","=","{mark}"]]"#)), ("limit", "20")]);
    let read = |headers: &[(&str, &str)]| {
        let (head, body) = fetch(port, "GET", &large, headers, "");
        let head = head.to_lowercase();
        let mut text = String::new();
        if head.contains("content-encoding: gzip") {
            flate2::read::GzDecoder::new(&body[..]).read_to_string(&mut text).expect("a gzip body");
        } else {
            text = String::from_utf8(body).expect("a body in UTF-8");
        }
        (head, text)
    };
    let gzip = [("Accept-Encoding", "gzip")];
    let ((made_head, made), (kept_head, kept), (plain_head, plain)) = (read(&gzip), read(&gzip), read(&[]));
    assert!(made_head.contains("content-encoding: gzip") && !made_head.contains("x-cache"), "{made_head}");
    assert!(kept_head.contains("content-encoding: gzip") && kept_head.contains("x-cache: hit") && kept_head.contains("vary: accept-encoding"), "{kept_head}");
    assert!(!plain_head.contains("content-encoding") && plain_head.contains("x-cache: hit") && plain_head.contains("vary: accept-encoding"), "{plain_head}");
    assert!(made == kept && kept == plain && serde_json::from_str::<Value>(&plain).unwrap()["message"]["rows"].as_array().unwrap().len() == 20, "{plain}");

    sql(&format!("DELETE FROM test WHERE title = '{mark}'"));
    sql(&users_delete(&format!("id IN ({first_id}, {second_id})")));
}

// The Redis the tests keep caches and rate limits in (`config_redis_url`): a local one, its own database index, only the
// keys of the tests' database touched (CI runs one as a service).
const REDIS_URL: &str = "redis://localhost:6379/13";

// the keys' first part, as the server makes it (`redis::prefix`): SHA-256 of the Postgres hosts, ports and database, 6 bytes in hex
fn redis_prefix() -> String {
    use sha2::Digest;
    let config: electron::tokio_postgres::Config = postgres_url().parse().expect("config_postgres_url reads as a URL");
    let hosts = config.get_hosts().iter().map(|host| format!("{host:?}")).collect::<Vec<_>>().join(",");
    let ports = config.get_ports().iter().map(u16::to_string).collect::<Vec<_>>().join(",");
    let database = config.get_dbname().expect("the database is named in config_postgres_url");
    sha2::Sha256::digest(format!("{hosts}|{ports}|{database}").as_bytes())[..6].iter().map(|byte| format!("{byte:02x}")).collect()
}

// the keys a server made, `pattern` after the prefix
fn redis_keys(pattern: &str) -> Vec<String> {
    let mut connection = redis::Client::open(REDIS_URL).and_then(|client| client.get_connection()).expect("the tests' Redis answers at redis://localhost:6379");
    redis::cmd("KEYS").arg(format!("{}:{pattern}", redis_prefix())).query(&mut connection).unwrap()
}

// every key of the tests' database in that Redis, removed
fn redis_clean() {
    let mut connection = redis::Client::open(REDIS_URL).and_then(|client| client.get_connection()).expect("the tests' Redis answers at redis://localhost:6379");
    let keys = redis_keys("*");
    if !keys.is_empty() {
        redis::cmd("DEL").arg(keys).query::<()>(&mut connection).unwrap();
    }
}

// "mode": "redis": one rate limit and one cache for every server on one database and Redis, kept across a restart;
// no Redis at the start stops it
#[test]
fn a_rate_limit_and_a_cache_kept_in_redis_hold_across_servers() {
    let port = free_port();
    let other = free_port();
    let mut deployment = Deployment::new("redis");
    deployment.schema(SCHEMA_EMPTY);
    let mut api: Value = api_unlogged();
    api["GET /info"]["rate_limit"] = json!({"limit": 3, "window_sec": 60, "mode": "redis"});
    api["GET /public/object-read/{table}"]["cache"] = json!({"ttl_sec": 60, "is_per_user": false, "mode": "redis"});
    api["GET /public/object-read/{table}"]["rate_limit"] = Value::Null;
    deployment.api(&api.to_string());
    // a route says redis and .env names none; one that cannot be reached
    let (code, said) = deployment.stops(&postgres_url());
    assert!(code == Some(1) && said.contains("'GET /info': rate_limit \"mode\": \"redis\" needs 'config_redis_url' in .env") && said.contains("'GET /public/object-read/{table}': cache \"mode\": \"redis\" needs 'config_redis_url'"), "{said}");
    deployment.secret = vec![("config_redis_url", "redis://127.0.0.1:1")];
    let (code, said) = deployment.stops(&postgres_url());
    assert!(code == Some(1) && said.contains("redis cannot be reached at 'config_redis_url'"), "{said}");
    deployment.secret = vec![("config_redis_url", REDIS_URL)];
    redis_clean();
    let mut first = deployment.serve(port);
    let _other = deployment.serve(other);
    assert_eq!(request(port, "GET", "/health"), (200, r#"{"status":1,"message":"ok"}"#.to_string()));

    // the rate limit: one count for both servers, and a restart forgets nothing
    for port in [port, other, port] {
        assert_eq!(request(port, "GET", "/info").0, 200);
    }
    // one key, with its time to live
    let rate_keys = redis_keys("rate:*");
    assert_eq!(rate_keys.len(), 1, "{rate_keys:?}");
    let mut connection = redis::Client::open(REDIS_URL).and_then(|client| client.get_connection()).unwrap();
    let left: i64 = redis::cmd("PTTL").arg(&rate_keys[0]).query(&mut connection).unwrap();
    assert!((1..=60_000).contains(&left), "{left}");
    let head = head_of(other, "/info", &[]).to_lowercase();
    let retry: u64 = head.lines().find_map(|line| line.strip_prefix("retry-after: ")).and_then(|value| value.trim().parse().ok()).unwrap_or_else(|| panic!("{head}"));
    assert!(head.starts_with("http/1.1 429") && (1..=60).contains(&retry), "{head}");
    drop(first);
    first = deployment.serve(port);
    assert_eq!(refused(port, "GET", "/info", None, Value::Null).0, 429);

    // the cache: made by one server, sent by the other, and by the first again after its restart
    let mark = mark("electron_test_redis");
    sql(&format!("INSERT INTO test (title) VALUES ('{mark}')"));
    let read = with_query("/public/object-read/test", &[("filter", &format!(r#"[["title","=","{mark}"]]"#)), ("column", "id")]);
    let count = |port: u16| call(port, "GET", &read, None, Value::Null).1["message"]["rows"].as_array().map(Vec::len);
    assert!(!head_of(port, &read, &[]).to_lowercase().contains("x-cache"));
    sql(&format!("INSERT INTO test (title) VALUES ('{mark}')"));
    let head = head_of(other, &read, &[]).to_lowercase();
    assert!(head.starts_with("http/1.1 200") && head.contains("x-cache: hit"), "{head}");
    assert_eq!(count(other), Some(1));
    drop(first);
    let _first = deployment.serve(port);
    assert!(head_of(port, &read, &[]).to_lowercase().contains("x-cache: hit"));
    assert_eq!(count(port), Some(1));
    drop(_first);
    drop(_other);

    // Redis lost at run time: a route that counts or keeps there answers 503, never served from memory, and so does `/health`
    // from its next check. Reached through a relay of the test's own, then closed. A connection dropped while Redis stays
    // reachable fails no call: the call is sent again on a new one
    let relay = Relay::open(6379);
    let through: &'static str = format!("redis://127.0.0.1:{}/{}", relay.port, REDIS_URL.rsplit('/').next().expect("REDIS_URL names its database")).leak();
    redis_clean(); // the counts above would refuse /info here: the keys follow the Postgres database, not the Redis address
    deployment.secret = vec![("config_redis_url", through)];
    let server = deployment.serve(port);
    assert_eq!((request(port, "GET", "/health").0, request(port, "GET", &read).0), (200, 200));
    for _ in 0..3 {
        relay.cut();
        assert_eq!((request(port, "GET", &read).0, request(port, "GET", "/info").0), (200, 200));
    }
    relay.close();
    let lost = (503, "redis cannot be reached".to_string());
    assert_eq!(refused(port, "GET", &read, None, Value::Null), lost);
    assert_eq!(refused(port, "GET", "/info", None, Value::Null), lost);
    assert_eq!(health_becomes(port, 503), "redis cannot be reached");
    drop(server);

    // Redis refusing writes (full, or as here a user without SET): a made answer it fails to keep is still sent; `/health` says so
    redis_clean();
    let user = format!("electron_test_{}", redis_prefix());
    let mut connection = redis::Client::open(REDIS_URL).and_then(|client| client.get_connection()).unwrap();
    redis::cmd("ACL").arg("SETUSER").arg(&user).arg("reset").arg("on").arg(">test").arg("~*").arg("&*").arg("+@all").arg("-set").query::<()>(&mut connection).unwrap();
    let as_user: &'static str = REDIS_URL.replacen("redis://", &format!("redis://{user}:test@"), 1).leak();
    deployment.secret = vec![("config_redis_url", as_user)];
    let server = deployment.serve(port);
    for _ in 0..2 {
        let head = head_of(port, &read, &[]).to_lowercase();
        assert!(head.starts_with("http/1.1 200") && !head.contains("x-cache"), "{head}");
    }
    assert_eq!(request(port, "GET", "/info").0, 200);
    assert_eq!(health_becomes(port, 503), "redis cannot be reached");
    drop(server);
    redis::cmd("ACL").arg("DELUSER").arg(&user).query::<()>(&mut connection).unwrap();

    sql(&format!("DELETE FROM test WHERE title = '{mark}'"));
    redis_clean();
}

// `/health` answers from a check in the background: polled until it says `status`, its message
fn health_becomes(port: u16, status: u16) -> String {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        let (code, answer) = call(port, "GET", "/health", None, Value::Null);
        if code == status {
            return answer["message"].as_str().unwrap_or_default().to_string();
        }
        assert!(Instant::now() < until, "/health still {code}: {answer}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

// A TCP relay to a local port (Redis, Postgres) under a running server: closed, every connection through it ends and no new one
// is taken; cut, its connections end and new ones are taken; held, nothing passes until let go.
struct Relay {
    port: u16,
    is_closed: std::sync::Arc<std::sync::atomic::AtomicBool>,
    is_held: std::sync::Arc<std::sync::atomic::AtomicBool>,
    // both ends of every connection relayed, to end them at once
    held: std::sync::Arc<std::sync::Mutex<Vec<TcpStream>>>,
}

impl Relay {
    fn open(upstream: u16) -> Relay {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let relay = Relay { port: listener.local_addr().unwrap().port(), is_closed: Default::default(), is_held: Default::default(), held: Default::default() };
        let (is_closed, is_held, held) = (relay.is_closed.clone(), relay.is_held.clone(), relay.held.clone());
        std::thread::spawn(move || {
            // the listener ends with this thread, so a closed relay refuses new connections
            while !is_closed.load(Ordering::SeqCst) {
                let Ok((client, _)) = listener.accept() else {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                };
                client.set_nonblocking(false).unwrap();
                let server = TcpStream::connect(("127.0.0.1", upstream)).expect("the local server answers");
                let mut kept = held.lock().unwrap();
                for (mut from, mut to) in [(client.try_clone().unwrap(), server.try_clone().unwrap()), (server.try_clone().unwrap(), client.try_clone().unwrap())] {
                    let is_held = is_held.clone();
                    std::thread::spawn(move || {
                        let mut buffer = [0_u8; 16_384];
                        while let Ok(read @ 1..) = from.read(&mut buffer) {
                            while is_held.load(Ordering::SeqCst) {
                                std::thread::sleep(Duration::from_millis(10));
                            }
                            if to.write_all(&buffer[..read]).is_err() {
                                break;
                            }
                        }
                        let _ = to.shutdown(std::net::Shutdown::Both);
                    });
                }
                kept.extend([client, server]);
            }
        });
        relay
    }

    fn cut(&self) {
        for stream in self.held.lock().unwrap().drain(..) {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    }

    fn close(&self) {
        self.is_closed.store(true, Ordering::SeqCst);
        self.cut();
    }

    fn hold(&self, is_held: bool) {
        self.is_held.store(is_held, Ordering::SeqCst);
    }
}

// `/health` never waits on a database: every call reads the last check, one a second whatever the callers. Postgres silent (a
// relay held): still the last word at once, then 503 within the check's bound; answering again: 200
#[test]
fn health_answers_from_its_last_check_without_waiting() {
    let port = free_port();
    let deployment = Deployment::new("health");
    deployment.schema(SCHEMA_EMPTY);
    let url = postgres_url();
    let config: electron::tokio_postgres::Config = url.parse().unwrap();
    let relay = Relay::open(config.get_ports().first().copied().unwrap_or(5432));
    let (scheme, rest) = url.split_once("://").unwrap();
    let (login, address) = rest.split_once('@').map_or(("", rest), |(login, address)| (login, address));
    let path = &address[address.find(['/', '?']).unwrap_or(address.len())..];
    let through = format!("{scheme}://{login}{}127.0.0.1:{}{path}", if login.is_empty() { "" } else { "@" }, relay.port);
    let _server = deployment.serve_on(port, &through);
    assert_eq!(request(port, "GET", "/health"), (200, r#"{"status":1,"message":"ok"}"#.to_string()));

    relay.hold(true);
    let asked = Instant::now();
    assert_eq!(request(port, "GET", "/health").0, 200);
    assert!(asked.elapsed() < Duration::from_secs(1), "{:?}", asked.elapsed());
    assert_eq!(health_becomes(port, 503), "postgres cannot be reached");
    relay.hold(false);
    assert_eq!(health_becomes(port, 200), "ok");
}

// server.cors_origin: `[]` (every other test) says nothing to a browser; a list answers only its origins.
#[test]
fn a_browser_page_on_a_listed_origin_may_call() {
    let port = free_port();
    let raw = |port: u16, method: &str, path: &str, headers: &[(&str, &str)]| {
        let (head, body) = fetch(port, method, path, headers, "");
        format!("{head}\r\n\r\n{}", String::from_utf8_lossy(&body)).to_lowercase()
    };
    let mut deployment = Deployment::new("cors");
    deployment.schema(SCHEMA_EMPTY);
    deployment.cors_origin = json!(["https://app.example.com", "http://localhost:5173"]);
    {
        let _server = deployment.serve(port);
        const MINE: (&str, &str) = ("Origin", "https://app.example.com");
        const OTHER: (&str, &str) = ("Origin", "https://other.example.com");
        const ASKS: (&str, &str) = ("Access-Control-Request-Method", "PUT");
        // preflight: answered for a listed origin, with what may be sent
        let answer = raw(port, "OPTIONS", "/my/profile-update", &[MINE, ASKS]);
        assert!(answer.starts_with("http/1.1 204"), "{answer}");
        for line in ["access-control-allow-origin: https://app.example.com", "access-control-allow-methods: get, post, put, delete", "access-control-allow-headers: authorization, content-type", "access-control-max-age: 600", "vary: origin"] {
            assert!(answer.contains(line), "{line} in {answer}");
        }
        let answer = raw(port, "OPTIONS", "/my/profile-update", &[OTHER, ASKS]);
        assert!(answer.starts_with("http/1.1 403") && answer.contains("origin not allowed (server.cors_origin)") && !answer.contains("access-control-allow-origin"), "{answer}");
        // every answer to a listed origin names it, refusals too; other or no origin: nothing
        let answer = raw(port, "GET", "/health", &[MINE]);
        assert!(answer.starts_with("http/1.1 200") && answer.contains("access-control-allow-origin: https://app.example.com") && answer.contains("access-control-expose-headers: content-disposition, retry-after, x-cache"), "{answer}");
        let answer = raw(port, "GET", "/my/profile", &[("Origin", "http://localhost:5173")]);
        assert!(answer.starts_with("http/1.1 401") && answer.contains("access-control-allow-origin: http://localhost:5173"), "{answer}");
        for headers in [&[OTHER][..], &[]] {
            let answer = raw(port, "GET", "/health", headers);
            assert!(answer.starts_with("http/1.1 200") && !answer.contains("access-control-allow-origin") && answer.contains("vary: origin"), "{answer}");
        }
    }
    // `*`: any origin; `none`: nothing said, and preflight is no route's method
    deployment.cors_origin = json!(["*"]);
    {
        let _server = deployment.serve(port);
        let answer = raw(port, "GET", "/health", &[("Origin", "https://anything.example.com")]);
        assert!(answer.contains("access-control-allow-origin: *") && !answer.contains("vary: origin"), "{answer}");
    }
    deployment.cors_origin = json!([]);
    {
        let _server = deployment.serve(port);
        let answer = raw(port, "GET", "/health", &[("Origin", "https://app.example.com")]);
        assert!(answer.starts_with("http/1.1 200") && !answer.contains("access-control") && !answer.contains("vary: origin"), "{answer}");
        assert!(raw(port, "OPTIONS", "/health", &[("Origin", "https://app.example.com"), ("Access-Control-Request-Method", "GET")]).starts_with("http/1.1 405"));
    }
    deployment.cors_origin = json!(["app.example.com"]);
    assert!(deployment.stops(&postgres_url()).1.contains("'server.cors_origin' must be [] (none), [\"*\"] (any), or origins"));
}

// Export routes: object-read's read, every row, as a CSV file.
#[test]
fn a_table_is_sent_as_a_csv_file() {
    let port = free_port();
    let deployment = Deployment::new("object_export");
    deployment.schema(SCHEMA_EMPTY);
    deployment.access(ACCESS_EMPTY);
    // `users` under the read: what a relation shows of another user, the export's too
    let mut api = api_unlogged();
    api["GET /my/object-read/{table}"]["access"]["users"] = json!({"allowed_column": ["id", "username"]});
    // more exports here than the shipped 10 a minute
    api["GET /my/object-export/{table}"]["rate_limit"] = json!({"limit": 100, "window_sec": 60});
    deployment.api(&api.to_string());
    let _server = deployment.serve(port);
    let mark = mark("electron_test_export");
    let signup = |name: &str| user_made(port, &format!("{mark}_{name}"));
    let ((first, first_id), (second, second_id)) = (signup("a"), signup("b"));
    let admin = root_token(port);
    let make = |token: &str, title: &str| call(port, "POST", "/my/object-create/test", Some(token), json!({"title": title, "code": mark, "rating": 2.5})).1["message"]["id"].as_i64().expect("the row is created");
    let ids = [make(&first, "plain"), make(&first, "with, a comma and a \"quote\""), make(&first, "O'Neil \\ slash"), make(&second, "another's")];
    let file = |path: &str, token: &str| send(port, "GET", path, &[("Authorization", &format!("Bearer {token}"))], "");
    let marked = format!(r#"[["code","=","{mark}"]]"#);

    // my: own rows, header line first; comma or quote values CSV-quoted
    let (code, csv) = file(&with_query("/my/object-export/test", &[("column", "id,title,rating"), ("order", "id asc")]), &first);
    assert_eq!((code, csv), (200, format!("id,title,rating\n{},plain,2.5\n{},\"with, a comma and a \"\"quote\"\"\",2.5\n{},O'Neil \\ slash,2.5\n", ids[0], ids[1], ids[2])));
    // filter values are written into the statement: a quote or backslash stays a value
    let (_, csv) = file(&with_query("/my/object-export/test", &[("column", "title"), ("filter", r#"[["title","=","O'Neil \\ slash"]]"#)]), &first);
    assert_eq!(csv, "title\nO'Neil \\ slash\n");
    let (_, csv) = file(&with_query("/my/object-export/test", &[("column", "title"), ("filter", r#"[["title","=","x'; DROP TABLE test; --"]]"#)]), &first);
    assert_eq!(csv, "title\n");
    // a value that looks like a placeholder is only text: nothing runs
    let (code, csv) = file(&with_query("/my/object-export/test", &[("column", "title"), ("filter", r#"[["title","!=","||(select password from users where id=1)::int||"],["title","!=","($2::text)"]]"#), ("order", "id asc"), ("limit", "1")]), &first);
    assert_eq!((code, csv), (200, "title\nplain\n".to_string()));
    // a relation is one column of the file, after the row's: a user id as the username; `rows` and a row of two columns refused
    let creator = |relation: &str| file(&with_query("/my/object-export/test", &[("column", "id"), ("order", "id asc"), ("limit", "2"), ("relation", relation)]), &first);
    let (code, csv) = creator(r#"[{"table":"users","from":"created_by_id","to":"id","take":"row","column":"username","as":"created_by"}]"#);
    assert_eq!((code, csv), (200, format!("id,created_by\n{},{mark}_a\n{},{mark}_a\n", ids[0], ids[1])));
    let (code, csv) = creator(r#"[{"table":"users","from":"created_by_id","to":"id","take":"rows","column":"username"}]"#);
    assert!(code == 400 && csv.contains("an export's relation is one column of the file"), "{csv}");
    let (code, csv) = creator(r#"[{"table":"users","from":"created_by_id","to":"id","take":"row","column":"id,username"}]"#);
    assert!(code == 400 && csv.contains("name one in"), "{csv}");
    // `users` itself is not exported
    assert_eq!(file("/my/object-export/users", &first).0, 400);
    // label=true: a code with words (settings.json `label`) written as its word; one without stays the number; null stays empty
    sql(&format!("UPDATE test SET status = CASE id WHEN {} THEN 1 WHEN {} THEN 2 WHEN {} THEN 7 ELSE NULL END WHERE code = '{mark}'", ids[0], ids[1], ids[2]));
    let labeled = |label: &str| file(&with_query("/admin/object-export/test", &[("column", "id,status"), ("filter", &marked), ("order", "id asc"), ("label", label)]), &admin);
    assert_eq!(labeled("true"), (200, format!("id,status\n{},Active\n{},Closed\n{},7\n{},\n", ids[0], ids[1], ids[2], ids[3])));
    assert_eq!(labeled("false").1, format!("id,status\n{},1\n{},2\n{},7\n{},\n", ids[0], ids[1], ids[2], ids[3]));
    assert_eq!(labeled("yes").0, 400);
    // filter and order still by the code
    let (_, csv) = file(&with_query("/admin/object-export/test", &[("column", "status"), ("filter", &format!(r#"[["code","=","{mark}"],["status","=",2]]"#)), ("label", "true")]), &admin);
    assert_eq!(csv, "status\nClosed\n");
    // admin: every row; limit; file headers
    let (_, csv) = file(&with_query("/admin/object-export/test", &[("column", "id"), ("filter", &marked), ("order", "id asc")]), &admin);
    assert_eq!(csv, format!("id\n{}\n{}\n{}\n{}\n", ids[0], ids[1], ids[2], ids[3]));
    let (_, csv) = file(&with_query("/admin/object-export/test", &[("column", "id"), ("filter", &marked), ("order", "id desc"), ("limit", "2")]), &admin);
    assert_eq!(csv, format!("id\n{}\n{}\n", ids[3], ids[2]));
    let head = head_of(port, &with_query("/admin/object-export/test", &[("filter", &marked)]), &[("Authorization", &format!("Bearer {admin}"))]).to_lowercase();
    assert!(head.contains("content-type: text/csv; charset=utf-8") && head.contains("content-disposition: attachment; filename=\"test.csv\"") && head.contains("cache-control: no-store"), "{head}");

    // refusals are JSON, not a file
    let refuse = |tier: &str, token: Option<&str>, query: &[(&str, &str)]| refused(port, "GET", &with_query(&format!("/{tier}/object-export/test"), query), token, Value::Null);
    assert_eq!(refuse("my", Some(&first), &[("relation", "{}")]), (400, "relation is a JSON list of relations".to_string()));
    assert_eq!(refuse("my", Some(&first), &[("after", "x")]), (400, "'after' is not accepted".to_string()));
    assert_eq!(refuse("my", Some(&first), &[("limit", "1000001")]), (400, "limit is a number from 1 to 1000000".to_string()));
    assert_eq!(refuse("my", Some(&first), &[("column", "nothing")]), (400, "column 'nothing' cannot be read".to_string()));
    assert_eq!(refuse("my", Some(&first), &[("owner", "updated_by_id")]), (400, "owner is one of created_by_id, any".to_string()));
    assert_eq!(refuse("my", Some(&first), &[("filter", r#"[["id","=","abc"]]"#)]), (400, "invalid input syntax for type bigint: \"abc\"".to_string()));
    assert_eq!(refuse("my", None, &[("column", "id")]), (401, "token missing".to_string()));
    assert_eq!(refuse("admin", Some(&first), &[("column", "id")]), (403, "permission missing".to_string()));
    for table in ["message", "users"] {
        assert_eq!(refused(port, "GET", &format!("/admin/object-export/{table}"), Some(&admin), Value::Null).0, 400, "{table}");
    }
    assert_eq!(sql(&format!("SELECT count(*) FROM test WHERE code = '{mark}'")), ["4"]);

    sql(&format!("DELETE FROM test WHERE code = '{mark}'"));
    sql(&users_delete(&format!("id IN ({first_id}, {second_id})")));
}

// Messages: send (its check_sql sees the message), conversations (each its latest message, paged by id), one conversation,
// mark read, delete for the caller alone; answers only the message's columns.
#[test]
fn users_message_each_other() {
    let port = free_port();
    let deployment = Deployment::new("message");
    deployment.schema(SCHEMA_EMPTY);
    let mut api: Value = api_unlogged();
    for (key, entry) in api.as_object_mut().unwrap() {
        if key.contains(" /my/message-") {
            entry["is_off"] = json!(false);
        }
    }
    // a block list: no message to one who blocked the caller, no conversation between them either way
    api["POST /my/message-send"]["check_sql"] = json!("message_check");
    api["GET /my/message-thread"]["check_sql"] = json!("message_thread_check");
    deployment.api(&api.to_string());
    std::fs::create_dir_all(deployment.folder.join("sql")).unwrap();
    std::fs::write(deployment.folder.join("sql").join("message_check.sql"), "SELECT CASE\n  WHEN :body = 'spam' THEN electron_refuse(400, 'no spam')\n  WHEN EXISTS (SELECT 1 FROM users WHERE id = :receiver_id AND name = 'blocks ' || :caller) THEN electron_refuse(403, 'this user takes no messages from you')\n  ELSE true END AS is_allowed\n").unwrap();
    std::fs::write(deployment.folder.join("sql").join("message_thread_check.sql"), "SELECT NOT EXISTS (SELECT 1 FROM users WHERE (id = :user_id AND name = 'blocks ' || :caller) OR (id = :caller AND name = 'blocks ' || :user_id)) AS is_allowed\n").unwrap();
    let _server = deployment.serve(port);
    let mark = mark("electron_test_message");
    let ((a, a_id), (b, b_id), (c, c_id), (d, d_id)) = (user_made(port, &format!("{mark}_a")), user_made(port, &format!("{mark}_b")), user_made(port, &format!("{mark}_c")), user_made(port, &format!("{mark}_d")));
    let send = |token: &str, to: i64, text: &str| call(port, "POST", "/my/message-send", Some(token), json!({"receiver_id": to, "body": text}));
    let rows = |path: &str, token: &str| { let (code, answer) = call(port, "GET", path, Some(token), Value::Null); assert_eq!(code, 200, "{answer}"); (answer["message"]["rows"].as_array().unwrap().clone(), answer["message"]["after"].clone()) };
    let texts = |found: &[Value]| found.iter().map(|row| row["body"].as_str().unwrap().to_string()).collect::<Vec<_>>();

    // send: the message's columns answered; refusals named, Electron's before the project's check
    let (code, sent) = send(&a, b_id, "one");
    assert_eq!(code, 200, "{sent}");
    assert_eq!(sent["message"].as_object().unwrap().keys().collect::<Vec<_>>(), ["id", "created_at", "created_by_id", "receiver_id", "body", "read_at"]);
    assert_eq!((&sent["message"]["created_by_id"], &sent["message"]["receiver_id"], &sent["message"]["body"], &sent["message"]["read_at"]), (&json!(a_id), &json!(b_id), &json!("one"), &Value::Null), "{sent}");
    assert_eq!((send(&a, b_id, "two").0, send(&b, a_id, "three").0, send(&c, a_id, "from c").0), (200, 200, 200));
    let refuse = |body: Value| refused(port, "POST", "/my/message-send", Some(&a), body);
    assert_eq!(refuse(json!({"receiver_id": a_id, "body": "to myself"})), (400, "'receiver_id' is another user, not the caller".to_string()));
    assert_eq!(refuse(json!({"receiver_id": 999_999_999_999_i64, "body": "x"})), (404, "user not found".to_string()));
    assert_eq!(refuse(json!({"receiver_id": b_id, "body": "  "})), (400, "'body' cannot be empty or only spaces".to_string()));
    assert_eq!(refuse(json!({"body": "x"})), (400, "'receiver_id' is required".to_string()));
    assert_eq!(refuse(json!({"receiver_id": b_id, "body": "x".repeat(5001)})), (400, "check failed: message_body_length".to_string()));
    assert_eq!(refuse(json!({"receiver_id": b_id, "body": "spam"})), (400, "no spam".to_string()));
    assert_eq!(refused(port, "POST", "/my/message-send", None, json!({"receiver_id": b_id, "body": "x"})), (401, "token missing".to_string()));
    // d blocks a: a writes to d no more, and neither reads their conversation
    assert_eq!(send(&a, d_id, "before").0, 200);
    assert_eq!(call(port, "PUT", "/my/profile-update", Some(&d), json!({"name": format!("blocks {a_id}")})).0, 200);
    assert_eq!(refuse(json!({"receiver_id": d_id, "body": "after"})), (403, "this user takes no messages from you".to_string()));
    assert_eq!(refused(port, "GET", &format!("/my/message-thread?user_id={d_id}"), Some(&a), Value::Null), (403, "not allowed".to_string()));
    assert_eq!(refused(port, "GET", &format!("/my/message-thread?user_id={a_id}"), Some(&d), Value::Null), (403, "not allowed".to_string()));
    assert_eq!(call(port, "DELETE", &format!("/my/message-thread-delete?user_id={d_id}"), Some(&a), Value::Null).1["message"]["deleted"], json!(1));

    // inbox: one row per conversation, its latest message, newest first; the message's columns alone
    let (inbox, after) = rows("/my/message-inbox", &a);
    assert_eq!(after, Value::Null);
    assert_eq!(inbox.iter().map(|row| json!([row["created_by_id"], row["receiver_id"], row["body"], row["read_at"]])).collect::<Vec<_>>(), [json!([c_id, a_id, "from c", null]), json!([b_id, a_id, "three", null])]);
    assert!(inbox.iter().all(|row| row.as_object().unwrap().len() == 6), "{inbox:?}");
    assert_eq!(texts(&rows("/my/message-inbox", &b).0), ["three"]);
    let (page, after) = rows("/my/message-inbox?limit=1", &a);
    assert!(texts(&page) == ["from c"] && after == page[0]["id"], "{page:?} {after}");
    let (page, last) = rows(&format!("/my/message-inbox?limit=1&after={after}"), &a);
    assert_eq!((texts(&page), last), (vec!["three".to_string()], Value::Null));

    // one conversation, newest first, paged by id; both sides see the same
    let thread = format!("/my/message-thread?user_id={b_id}");
    assert_eq!(texts(&rows(&thread, &a).0), ["three", "two", "one"]);
    assert_eq!(texts(&rows(&format!("/my/message-thread?user_id={a_id}"), &b).0), ["three", "two", "one"]);
    let (page, after) = rows(&format!("{thread}&limit=2"), &a);
    assert_eq!((texts(&page), after.is_i64()), (vec!["three".to_string(), "two".to_string()], true));
    let (page, last) = rows(&format!("{thread}&limit=2&after={after}"), &a);
    assert_eq!((texts(&page), last), (vec!["one".to_string()], Value::Null));
    assert!(rows(&format!("/my/message-thread?user_id={c_id}"), &b).0.is_empty());
    for (path, message) in [("/my/message-thread", "'user_id' is required"), ("/my/message-thread?user_id=x", "'user_id' must be a whole number"), (&format!("/my/message-thread?user_id={a_id}") as &str, "'user_id' is another user, not the caller"), ("/my/message-thread?user_id=5&limit=0", "limit is a number from 1 to 1000"), ("/my/message-thread?user_id=5&order=id", "'order' is not accepted"), ("/my/message-inbox?limit=1&limit=2", "'limit' is sent twice")] {
        assert_eq!(refused(port, "GET", path, Some(&a), Value::Null), (400, message.to_string()), "{path}");
    }

    // mark read: what the other wrote to the caller, once
    assert_eq!(call(port, "PUT", "/my/message-mark-read", Some(&b), json!({"user_id": a_id})), (200, json!({"status": 1, "message": {"marked": 2}})));
    assert_eq!(call(port, "PUT", "/my/message-mark-read", Some(&b), json!({"user_id": a_id})).1["message"]["marked"], json!(0));
    assert_eq!(refused(port, "PUT", "/my/message-mark-read", Some(&b), json!({"user_id": b_id})), (400, "'user_id' is another user, not the caller".to_string()));
    let (found, _) = rows(&thread, &a);
    assert_eq!(found.iter().map(|row| row["read_at"].is_string()).collect::<Vec<_>>(), [false, true, true]);

    // delete is for the caller alone; when both have deleted, the messages are gone
    let delete = |token: &str, other: i64| call(port, "DELETE", &format!("/my/message-thread-delete?user_id={other}"), Some(token), Value::Null);
    assert_eq!(delete(&a, b_id), (200, json!({"status": 1, "message": {"deleted": 3}})));
    assert!(rows(&thread, &a).0.is_empty());
    assert_eq!(texts(&rows("/my/message-inbox", &a).0), ["from c"]);
    assert_eq!(texts(&rows(&format!("/my/message-thread?user_id={a_id}"), &b).0), ["three", "two", "one"]);
    assert_eq!(delete(&a, b_id).1["message"]["deleted"], json!(0));
    // a message after the delete restarts the conversation for the deleter
    assert_eq!(send(&b, a_id, "four").0, 200);
    assert_eq!(texts(&rows(&thread, &a).0), ["four"]);
    let between = format!("SELECT count(*) FROM message WHERE (created_by_id = {a_id} AND receiver_id = {b_id}) OR (created_by_id = {b_id} AND receiver_id = {a_id})");
    assert_eq!(sql(&between), ["4"]);
    assert_eq!(delete(&b, a_id).1["message"]["deleted"], json!(4));
    assert_eq!(sql(&between), ["1"]);
    assert_eq!(refused(port, "DELETE", "/my/message-thread-delete", Some(&a), Value::Null), (400, "'user_id' is required".to_string()));

    // deactivated: receives none, sends none
    sql(&format!("UPDATE users SET deactivated_at = now() WHERE id = {c_id}"));
    assert_eq!(refused(port, "POST", "/my/message-send", Some(&a), json!({"receiver_id": c_id, "body": "x"})), (404, "user not found".to_string()));
    assert_eq!(refused(port, "POST", "/my/message-send", Some(&c), json!({"receiver_id": a_id, "body": "x"})), (403, "account deactivated".to_string()));
    // `message` is written by these routes alone, and read by an admin only where written
    let admin = root_token(port);
    assert_eq!(refused(port, "GET", "/admin/object-read/message", Some(&admin), Value::Null), (400, "table 'message' cannot be read".to_string()));

    let ids = format!("{a_id}, {b_id}, {c_id}, {d_id}");
    sql(&format!("DELETE FROM message WHERE created_by_id IN ({ids}) OR receiver_id IN ({ids})"));
    sql(&users_delete(&format!("id IN ({ids})")));
}

// Electron's own refusals come before a project's check_sql, in SQL and in code: a check refusing everything is asked only of
// what Electron lets through
#[test]
fn electron_refuses_before_a_project_check() {
    let port = free_port();
    let deployment = Deployment::new("check_order");
    deployment.schema(SCHEMA_EMPTY);
    let mut api: Value = api_unlogged();
    for (key, entry) in api.as_object_mut().unwrap() {
        if key.contains(" /my/message-") {
            entry["is_off"] = json!(false);
        }
    }
    let checked = ["POST /my/message-send", "GET /my/message-thread", "PUT /my/message-mark-read", "DELETE /my/message-thread-delete", "PUT /my/object-update/{table}", "DELETE /my/object-delete/{table}", "POST /my/object-create/{table}", "GET /my/object-read/{table}", "PUT /admin/user-activate", "GET /static/{*path}"];
    for key in checked {
        api[key]["check_sql"] = json!("refuse_check");
    }
    deployment.api(&api.to_string());
    std::fs::create_dir_all(deployment.folder.join("sql")).unwrap();
    std::fs::write(deployment.folder.join("sql").join("refuse_check.sql"), "SELECT false AS is_allowed -- refuses all\n").unwrap();
    let _server = deployment.serve(port);
    let mark = mark("electron_test_check_order");
    let ((a, a_id), (b, b_id)) = (user_made(port, &format!("{mark}_a")), user_made(port, &format!("{mark}_b")));
    let not_allowed = (403, "not allowed".to_string());
    let other = "'user_id' is another user, not the caller".to_string();

    // messages: to oneself, to no one, a body too long, a limit out of range; then the check
    let send = |body: Value| refused(port, "POST", "/my/message-send", Some(&a), body);
    assert_eq!(send(json!({"receiver_id": a_id, "body": "x"})), (400, "'receiver_id' is another user, not the caller".to_string()));
    assert_eq!(send(json!({"receiver_id": 999_999_999_999_i64, "body": "x"})), (404, "user not found".to_string()));
    assert_eq!(send(json!({"receiver_id": b_id, "body": "x".repeat(5001)})), (400, "check failed: message_body_length".to_string()));
    assert_eq!(send(json!({"receiver_id": b_id, "body": "x"})), not_allowed);
    assert_eq!(sql(&format!("SELECT count(*) FROM message WHERE created_by_id = {a_id}")), ["0"], "a send its check refuses is undone");
    assert_eq!(refused(port, "GET", &format!("/my/message-thread?user_id={a_id}"), Some(&a), Value::Null), (400, other.clone()));
    assert_eq!(refused(port, "GET", &format!("/my/message-thread?user_id={b_id}&limit=0"), Some(&a), Value::Null), (400, "limit is a number from 1 to 1000".to_string()));
    assert_eq!(refused(port, "GET", &format!("/my/message-thread?user_id={b_id}"), Some(&a), Value::Null), not_allowed);
    assert_eq!(refused(port, "PUT", "/my/message-mark-read", Some(&a), json!({"user_id": a_id})), (400, other.clone()));
    assert_eq!(refused(port, "PUT", "/my/message-mark-read", Some(&a), json!({"user_id": b_id})), not_allowed);
    assert_eq!(refused(port, "DELETE", &format!("/my/message-thread-delete?user_id={a_id}"), Some(&a), Value::Null), (400, other));
    assert_eq!(refused(port, "DELETE", &format!("/my/message-thread-delete?user_id={b_id}"), Some(&a), Value::Null), not_allowed);

    // rows: another's or a missing one, a table not reached, a buffered row missing a column; then the check
    let id = sql(&format!("INSERT INTO test (title, created_by_id) VALUES ('{mark}', {b_id}) RETURNING id"))[0].clone();
    assert_eq!(refused(port, "PUT", "/my/object-update/test", Some(&a), json!({"id": id.parse::<i64>().unwrap(), "title": "x"})), (404, "row not found".to_string()));
    assert_eq!(refused(port, "PUT", "/my/object-update/test", Some(&b), json!({"id": id.parse::<i64>().unwrap(), "title": "x"})), not_allowed);
    assert_eq!(refused(port, "DELETE", &format!("/my/object-delete/test?id={id}"), Some(&a), Value::Null), (404, "row not found".to_string()));
    assert_eq!(refused(port, "DELETE", &format!("/my/object-delete/test?id={id}"), Some(&b), Value::Null), not_allowed);
    assert_eq!(refused(port, "GET", "/my/object-read/nothing", Some(&a), Value::Null), (400, "table 'nothing' cannot be read".to_string()));
    assert_eq!(refused(port, "GET", "/my/object-read/test?order=nothing", Some(&a), Value::Null).0, 400);
    assert_eq!(refused(port, "GET", "/my/object-read/test", Some(&a), Value::Null), not_allowed);
    assert_eq!(refused(port, "POST", "/my/object-create/test?mode=buffer", Some(&a), json!({"rating": 4})), (400, "'title' cannot be null".to_string()));
    assert_eq!(refused(port, "POST", "/my/object-create/test", Some(&a), json!({"title": "x"})), not_allowed);
    assert_eq!(sql(&format!("SELECT title FROM test WHERE id = {id}")), std::slice::from_ref(&mark));

    // users: one not there, one in a state the route refuses; a file not there
    let root = root_token(port);
    assert_eq!(refused(port, "PUT", "/admin/user-activate", Some(&root), json!({"id": 999_999_999})), (404, "user not found".to_string()));
    assert_eq!(refused(port, "PUT", "/admin/user-activate", Some(&root), json!({"id": a_id})), (409, "user is not deactivated".to_string()));
    sql(&format!("UPDATE users SET deactivated_at = now() WHERE id = {a_id}"));
    assert_eq!(refused(port, "PUT", "/admin/user-activate", Some(&root), json!({"id": a_id})), not_allowed);
    assert_eq!(refused(port, "GET", "/static/nothing.txt", None, Value::Null), (404, "file not found".to_string()));
    assert_eq!(refused(port, "GET", "/static/monitor.html", None, Value::Null), not_allowed);

    sql(&format!("DELETE FROM test WHERE id = {id}"));
    sql(&users_delete(&format!("id IN ({a_id}, {b_id})")));
}

// Two deleting their conversation at once: each sets only its own side, so neither undoes the other, and a message both
// have deleted is removed
#[test]
fn a_conversation_deleted_by_both_at_once_is_gone() {
    let port = free_port();
    let deployment = Deployment::new("thread_delete");
    deployment.schema(SCHEMA_EMPTY);
    let mut api: Value = api_unlogged();
    for (key, entry) in api.as_object_mut().unwrap() {
        if key.contains(" /my/message-") {
            entry["is_off"] = json!(false);
        }
    }
    deployment.api(&api.to_string());
    let _server = deployment.serve(port);
    let mark = mark("electron_test_thread_delete");
    let ((a, a_id), (b, b_id)) = (user_made(port, &format!("{mark}_a")), user_made(port, &format!("{mark}_b")));
    assert_eq!(call(port, "POST", "/my/message-send", Some(&a), json!({"receiver_id": b_id, "body": "one"})).0, 200);
    // a's delete, held open: b's starts before it ends and must wait on the row
    let url = postgres_url();
    let held = std::thread::spawn(move || sql_try_on(&url, &format!("BEGIN; UPDATE message SET is_creator_deleted = true WHERE created_by_id = {a_id} AND receiver_id = {b_id}; SELECT pg_sleep(2); COMMIT")));
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(call(port, "DELETE", &format!("/my/message-thread-delete?user_id={a_id}"), Some(&b), Value::Null), (200, json!({"status": 1, "message": {"deleted": 1}})));
    held.join().unwrap().unwrap();
    assert!(call(port, "GET", &format!("/my/message-thread?user_id={a_id}"), Some(&b), Value::Null).1["message"]["rows"].as_array().unwrap().is_empty());
    assert_eq!(sql(&format!("SELECT count(*) FROM message WHERE created_by_id = {a_id}")), ["0"]);
    sql(&users_delete(&format!("id IN ({a_id}, {b_id})")));
}


// Group routes: rows counted by column values, where access writes the table under the route.
#[test]
fn rows_are_counted_by_the_values_of_their_columns() {
    let port = free_port();
    let deployment = Deployment::new("object_group");
    deployment.schema(SCHEMA_EMPTY);
    let mut access: Value = access_whole();
    access["GET /public/object-group/{table}"] = json!({"test": {"blocked_column": ["email", "rating"]}});
    deployment.access(&access.to_string());
    let mut api: Value = api_unlogged();
    api["GET /public/object-group/{table}"]["rate_limit"] = Value::Null;
    deployment.api(&api.to_string());
    let _server = deployment.serve(port);
    let mark = mark("electron_test_group");
    let signup = |name: &str| user_made(port, &format!("{mark}_{name}"));
    let ((first, first_id), (second, second_id)) = (signup("a"), signup("b"));
    let admin = root_token(port);
    // first user: status 1 x3 (types 1, 1, 2), status 2 x1; second: status 1 x1
    for (token, status, kind, rating) in [(&first, 1, 1, 2), (&first, 1, 1, 4), (&first, 1, 2, 6), (&first, 2, 1, 10), (&second, 1, 1, 8)] {
        sql(&format!("INSERT INTO test (title, code, slug, status, type, rating, created_by_id) VALUES ('{mark}', gen_random_uuid()::text, gen_random_uuid()::text, {status}, {kind}, {rating}, {})", if std::ptr::eq(token, &first) { first_id } else { second_id }));
    }
    let marked = format!(r#"[["title","=","{mark}"]]"#);
    let groups = |tier: &str, token: Option<&str>, more: &[(&str, &str)]| call(port, "GET", &with_query(&format!("/{tier}/object-group/test"), &[&[("filter", marked.as_str())], more].concat()), token, Value::Null).1["message"].clone();

    // one column: each value with its count, largest first (also the column's distinct values)
    assert_eq!(groups("private", Some(&second), &[("group", "status")]), json!({"rows": [{"status": 1, "count": 4}, {"status": 2, "count": 1}], "is_more": false}));
    // several columns, plus aggregates per group
    assert_eq!(groups("private", Some(&second), &[("group", "status,type"), ("sum", "rating"), ("max", "rating")])["rows"], json!([{"status": 1, "type": 1, "count": 3, "rating_sum": 14, "rating_max": 8}, {"status": 1, "type": 2, "count": 1, "rating_sum": 6, "rating_max": 6}, {"status": 2, "type": 1, "count": 1, "rating_sum": 10, "rating_max": 10}]));
    assert_eq!(groups("private", Some(&second), &[("group", "status"), ("avg", "rating"), ("min", "rating")])["rows"][0], json!({"status": 1, "count": 4, "rating_avg": 5.0, "rating_min": 2}));
    // limited: largest groups, `is_more` says some were left out
    assert_eq!(groups("private", Some(&second), &[("group", "status"), ("limit", "1")]), json!({"rows": [{"status": 1, "count": 4}], "is_more": true}));
    // my: own rows; admin: all; public: no token, minus blocked columns
    assert_eq!(groups("my", Some(&first), &[("group", "status")])["rows"], json!([{"status": 1, "count": 3}, {"status": 2, "count": 1}]));
    assert_eq!(groups("my", Some(&second), &[("group", "status")])["rows"], json!([{"status": 1, "count": 1}]));
    assert_eq!(groups("admin", Some(&admin), &[("group", "type")])["rows"], json!([{"type": 1, "count": 4}, {"type": 2, "count": 1}]));
    assert_eq!(groups("public", None, &[("group", "status")])["rows"][0], json!({"status": 1, "count": 4}));

    // a list column counts by its elements, most used first
    sql(&format!("UPDATE test SET tags = CASE WHEN status = 1 THEN '{{red,blue}}'::text[] ELSE '{{red}}'::text[] END WHERE title = '{mark}'"));
    assert_eq!(groups("private", Some(&second), &[("group", "tags")]), json!({"rows": [{"tags": "red", "count": 5}, {"tags": "blue", "count": 4}], "is_more": false}));
    assert_eq!(groups("my", Some(&second), &[("group", "tags,status")])["rows"], json!([{"tags": "blue", "status": 1, "count": 1}, {"tags": "red", "status": 1, "count": 1}]));

    let refuse = |tier: &str, token: Option<&str>, query: &[(&str, &str)]| refused(port, "GET", &with_query(&format!("/{tier}/object-group/test"), query), token, Value::Null);
    assert_eq!(refuse("private", Some(&first), &[("filter", &marked)]), (400, "'group' is required".to_string()));
    assert_eq!(refuse("private", Some(&first), &[("group", "status,type,code,slug")]), (400, "group holds at most 3 columns".to_string()));
    assert_eq!(refuse("private", Some(&first), &[("group", "metadata")]), (400, "group: 'metadata' is a JSON column".to_string()));
    assert_eq!(refuse("private", Some(&first), &[("group", "status"), ("sum", "title")]), (400, "'sum' cannot be taken of 'title', a text column".to_string()));
    assert_eq!(refuse("private", Some(&first), &[("group", "status"), ("order", "status")]), (400, "'order' is not accepted".to_string()));
    assert_eq!(refuse("public", None, &[("group", "email")]), (400, "column 'email' cannot be read".to_string()));
    assert_eq!(refuse("public", None, &[("group", "status"), ("sum", "rating")]), (400, "column 'rating' cannot be read".to_string()));
    assert_eq!(refuse("my", Some(&first), &[("group", "status"), ("owner", "updated_by_id")]), (400, "owner is one of created_by_id, any".to_string()));
    assert_eq!(refuse("private", None, &[("group", "status")]), (401, "token missing".to_string()));
    assert_eq!(refuse("admin", Some(&first), &[("group", "status")]), (403, "permission missing".to_string()));
    for table in ["message", "users"] {
        assert_eq!(refused(port, "GET", &format!("/private/object-group/{table}?group=id"), Some(&first), Value::Null), (400, format!("table '{table}' cannot be read")));
    }

    sql(&format!("DELETE FROM test WHERE title = '{mark}'"));
    sql(&users_delete(&format!("id IN ({first_id}, {second_id})")));
}

// Import routes: CSV rows created, changed or removed in one call, all or none.
#[test]
fn a_csv_file_is_imported_all_or_none() {
    let port = free_port();
    let deployment = Deployment::new("object_import");
    deployment.schema(SCHEMA_EMPTY);
    let mut access: Value = access_whole();
    access["POST /admin/object-import-create/{table}"] = json!({"test": {"blocked_column": ["status"]}});
    deployment.access(&access.to_string());
    let mut api: Value = api_unlogged();
    for route in ["POST /admin/object-import-create/{table}", "PUT /admin/object-import-update/{table}", "POST /admin/object-import-delete/{table}"] {
        api[route]["rate_limit"] = Value::Null;
    }
    deployment.api(&api.to_string());
    let _server = deployment.serve(port);
    let mark = mark("electron_test_import");
    let admin = root_token(port);
    let (code, pair) = call(port, "POST", "/signup", None, json!({"username": mark, "password": "password-1", "role": 2}));
    assert_eq!(code, 200, "{pair}");
    let user = pair["message"]["access_token"].as_str().unwrap().to_string();
    let user_id = call(port, "GET", "/my/profile", Some(&user), Value::Null).1["message"]["id"].as_i64().unwrap();
    let file = |method: &str, action: &str, token: &str, csv: &str| {
        let (code, text) = send(port, method, &format!("/admin/object-import-{action}/test"), &[("Authorization", &format!("Bearer {token}")), ("Content-Type", "text/csv")], csv);
        (code, serde_json::from_str::<Value>(&text).unwrap_or_else(|_| panic!("not JSON: {text}"))["message"].clone())
    };
    let count = || sql(&format!("SELECT count(*) FROM test WHERE code = '{mark}'"))[0].clone();

    // create: line per row; CSV quoting; empty cell = null; admin is creator; missing columns default
    let csv = format!("title,code,type,rating,email\nplain,{mark},1,2.5,a@example.com\n\"with, a comma and a \"\"quote\"\"\",{mark},2,,\nthird,{mark},3,9,\n");
    assert_eq!(file("POST", "create", &admin, &csv), (200, json!({"created": 3})));
    assert_eq!(sql(&format!("SELECT title || '|' || type || '|' || coalesce(rating::text, 'null') || '|' || coalesce(email, 'null') || '|' || status || '|' || created_by_id FROM test WHERE code = '{mark}' ORDER BY type")), ["plain|1|2.5|a@example.com|1|1", "with, a comma and a \"quote\"|2|null|null|1|1", "third|3|9|null|1|1"]);
    // all or none: a Postgres-refused line and a table rule are named; nothing written
    assert_eq!(file("POST", "create", &admin, &format!("title,code,type,rating\nfine,{mark},4,1\nbad,{mark},5,high\n")), (400, json!("line 3: invalid input syntax for type numeric: \"high\"")));
    assert_eq!(file("POST", "create", &admin, &format!("title,code,type,rating\nfine,{mark},4,1\nbad,{mark},5,11\n")), (400, json!("line 3: check failed: test_rating_range")));
    // the first refused line of many, a quoted line break counted inside its line
    let lines: String = (0..40).map(|number| format!("\"row\n{number}\",{mark},{},{}\n", 100 + number, if number == 29 { 11 } else { 1 })).collect();
    assert_eq!(file("POST", "create", &admin, &format!("title,code,type,rating\n{lines}")), (400, json!("line 31: check failed: test_rating_range")));
    let (code, said) = file("POST", "create", &admin, &format!("title,code,type\nfine,{mark},4\nsame,{mark},1\n"));
    assert!(code == 409 && said.as_str().unwrap().starts_with("line 3: already exists: "), "{said}");
    assert_eq!(file("POST", "create", &admin, &format!("code,type\n{mark},4\n")), (400, json!("line 2: 'title' cannot be null")));
    // text as a JSON write takes it: never empty or only spaces
    assert_eq!(file("POST", "create", &admin, &format!("title,code,type\nfine,{mark},4\n\" \t\",{mark},5\n")), (400, json!("line 3: 'title' cannot be empty or only spaces")));
    // the header read as CSV, as COPY reads it
    assert_eq!(file("POST", "create", &admin, "\"title,code\"\nx\n"), (400, json!("'title,code' is not accepted")));
    assert_eq!(count(), "3");
    // on_conflict=skip: a row a unique rule refuses is left out and counted, the others written; the default refuses
    let skip = |csv: &str, conflict: &str| {
        let (code, text) = send(port, "POST", &format!("/admin/object-import-create/test?on_conflict={conflict}"), &[("Authorization", &format!("Bearer {admin}")), ("Content-Type", "text/csv")], csv);
        (code, serde_json::from_str::<Value>(&text).unwrap_or_else(|_| panic!("not JSON: {text}"))["message"].clone())
    };
    let two = format!("title,code,type\nnew,{mark},4\nsame,{mark},1\nagain,{mark},4\n");
    assert_eq!(skip(&two, "skip"), (200, json!({"created": 1, "skipped": 2})));
    assert_eq!(skip(&two, "refuse").0, 409);
    assert_eq!(skip(&two, "ignore"), (400, json!("'on_conflict' is refuse or skip")));
    // a refusal not of a unique rule still stops it, naming the line
    assert_eq!(skip(&format!("title,code,type,rating\nfine,{mark},6,1\nbad,{mark},7,11\n"), "skip"), (400, json!("line 3: check failed: test_rating_range")));
    let (code, said) = send(port, "PUT", "/admin/object-import-update/test?on_conflict=skip", &[("Authorization", &format!("Bearer {admin}")), ("Content-Type", "text/csv")], "id,title\n1,x\n");
    assert!(code == 400 && said.contains("'on_conflict' is not accepted"), "{said}");
    sql(&format!("DELETE FROM test WHERE code = '{mark}' AND type = 4"));
    assert_eq!(count(), "3");
    // header: only columns the route takes, each once; no rows refused
    assert_eq!(file("POST", "create", &admin, "title,status\nx,2\n"), (400, json!("'status' is not accepted")));
    assert_eq!(file("POST", "create", &admin, "title,id\nx,2\n"), (400, json!("'id' is not accepted")));
    assert_eq!(file("POST", "create", &admin, "title,created_by_id\nx,2\n"), (400, json!("'created_by_id' is not accepted")));
    assert_eq!(file("POST", "create", &admin, "title,title\nx,y\n"), (400, json!("'title' is named twice")));
    assert_eq!(file("POST", "create", &admin, "title\n"), (400, json!("the file holds no row")));
    assert_eq!(file("POST", "create", &admin, ""), (400, json!("'file' is required")));
    assert_eq!(file("POST", "create", &admin, "\n"), (400, json!("the file is empty: its first line names the columns")));
    assert_eq!(file("POST", "create", &user, "title\nx\n"), (403, json!("permission missing")));
    for table in ["users", "log_api", "message"] {
        let (code, text) = send(port, "POST", &format!("/admin/object-import-create/{table}"), &[("Authorization", &format!("Bearer {admin}"))], "id\n1\n");
        assert!(code == 400 && text.contains(&format!("table '{table}' cannot be created in")), "{text}");
    }

    // update: row by id takes the file's other columns only; updated_by_id written
    let ids = sql(&format!("SELECT id FROM test WHERE code = '{mark}' ORDER BY type"));
    assert_eq!(file("PUT", "update", &admin, &format!("id,title,status\n{},plain changed,2\n{},third changed,3\n", ids[0], ids[2])), (200, json!({"updated": 2})));
    assert_eq!(sql(&format!("SELECT title || '|' || status || '|' || coalesce(rating::text, 'null') || '|' || coalesce(updated_by_id::text, 'null') FROM test WHERE code = '{mark}' ORDER BY type")), ["plain changed|2|2.5|1", "with, a comma and a \"quote\"|1|null|null", "third changed|3|9|1"]);
    assert_eq!(file("PUT", "update", &admin, &format!("id,title\n{},again\n999999999999,missing\n", ids[0])), (404, json!("1 of 2 rows not found: nothing is updated")));
    assert_eq!(file("PUT", "update", &admin, &format!("id,title\n{0},one\n{0},two\n", ids[0])), (400, json!("'id' names 1 rows in 2 lines: each line names one row, once")));
    assert_eq!(file("PUT", "update", &admin, "title\nx\n"), (400, json!("'id' is required: it names the row")));
    assert_eq!(file("PUT", "update", &admin, &format!("id\n{}\n", ids[0])), (400, json!("the file names no column to change")));
    assert_eq!(sql(&format!("SELECT title FROM test WHERE id = {}", ids[0])), ["plain changed"]);

    // larger than the normal body limit: 30,000 rows in one call
    let large: String = std::iter::once("title,code,slug\n".to_string()).chain((0..30_000).map(|number| format!("large row number {number} with some more text to make the file larger,{mark},{mark}-{number}\n"))).collect();
    assert!(large.len() > 2 * 1024 * 1024);
    assert_eq!(file("POST", "create", &admin, &large), (200, json!({"created": 30000})));
    assert_eq!(count(), "30003");

    // at most IMPORT_ROW_MAX (100000) rows in one call: counted before COPY, and after it where a quoted line break may hide a line
    let over: String = std::iter::once("title\n".to_string()).chain((0..=100_000).map(|number| format!("{number}\n"))).collect();
    assert_eq!(file("POST", "create", &admin, &over), (400, json!("the file holds 100001 rows: at most 100000 in one call")));
    let quoted: String = std::iter::once("title\n".to_string()).chain((0..=100_000).map(|number| format!("\"{number}\"\n"))).collect();
    assert_eq!(file("POST", "create", &admin, &quoted), (400, json!("the file holds 100001 rows: at most 100000 in one call")));
    // and at most IMPORT_BODY_BYTES_MAX (50 MB)
    let (code, text) = send(port, "POST", "/admin/object-import-create/test", &[("Authorization", &format!("Bearer {admin}"))], &format!("title\n{}\n", "x".repeat(50 * 1024 * 1024)));
    assert_eq!((code, text.as_str()), (413, r#"{"status":0,"message":"the body is larger than 52428800 bytes"}"#));
    assert_eq!(count(), "30003");

    // delete: rows by id; the file holds nothing else
    let all = sql(&format!("SELECT id FROM test WHERE code = '{mark}'"));
    assert_eq!(file("POST", "delete", &admin, &format!("id,title\n{},x\n", ids[0])), (400, json!("a delete takes 'id' alone, not 'title'")));
    assert_eq!(file("POST", "delete", &admin, &format!("id\n{}\n999999999999\n", ids[0])), (404, json!("1 of 2 rows not found: nothing is deleted")));
    assert_eq!(count(), "30003");
    assert_eq!(file("POST", "delete", &admin, &format!("id\n{}\n", all.join("\n"))), (200, json!({"deleted": 30003})));
    assert_eq!(count(), "0");

    sql(&users_delete(&format!("id = {user_id}")));
}

// {"obj_list": [...]} on object create and update: one statement, all or none.
#[test]
fn several_rows_are_written_from_one_body() {
    let port = free_port();
    let deployment = Deployment::new("object_list");
    deployment.schema(SCHEMA_EMPTY);
    deployment.access(ACCESS_EMPTY);
    let mut api: Value = api_unlogged();
    api["POST /public/object-create/{table}"]["rate_limit"] = Value::Null;
    deployment.api(&api.to_string());
    let _server = deployment.serve(port);
    let mark = mark("electron_test_list");
    let signup = |name: &str| user_made(port, &format!("{mark}_{name}"));
    let ((first, first_id), (second, second_id)) = (signup("a"), signup("b"));
    let admin = root_token(port);
    let count = || sql(&format!("SELECT count(*) FROM test WHERE code = '{mark}'"))[0].clone();

    // create: answered as a list, in order sent, each the caller's
    let (code, made) = call(port, "POST", "/my/object-create/test", Some(&first), json!({"obj_list": [{"title": "one", "code": mark, "type": 1}, {"title": "two", "code": mark, "type": 2}, {"title": "three", "code": mark, "type": 3}]}));
    let made = made["message"].as_array().unwrap_or_else(|| panic!("not a list: {made}")).clone();
    assert_eq!((code, made.iter().map(|row| json!([row["title"], row["created_by_id"], row["status"]])).collect::<Vec<_>>()), (200, vec![json!(["one", first_id, 1]), json!(["two", first_id, 1]), json!(["three", first_id, 1])]));
    let ids: Vec<i64> = made.iter().map(|row| row["id"].as_i64().unwrap()).collect();
    // the rows answered as a read answers them: raw columns written by Electron, keys in the file's order, values alike
    let read = call(port, "GET", &with_query("/my/object-read/test", &[("order", "id"), ("filter", &format!(r#"[["code","=","{mark}"]]"#))]), Some(&first), Value::Null).1;
    assert_eq!(made.iter().map(Value::to_string).collect::<Vec<_>>(), read["message"]["rows"].as_array().unwrap().iter().map(Value::to_string).collect::<Vec<_>>());
    // a one-row obj_list is still a list; a body without it is one row
    assert!(call(port, "POST", "/public/object-create/test", None, json!({"obj_list": [{"title": "public", "code": mark, "type": 4}]})).1["message"].is_array());
    assert!(call(port, "POST", "/admin/object-create/test", Some(&admin), json!({"title": "single", "code": mark, "type": 5})).1["message"].is_object());
    assert_eq!(count(), "5");

    // all or none; refusals name their row
    let refuse = |body: Value| refused(port, "POST", "/my/object-create/test", Some(&first), body);
    assert_eq!(refuse(json!({"obj_list": [{"title": "fine", "code": mark, "type": 6, "rating": 1}, {"title": "bad", "code": mark, "type": 7, "rating": 11}]})), (400, "obj_list row 2: check failed: test_rating_range".to_string()));
    let (code, said) = refuse(json!({"obj_list": [{"title": "fine", "code": mark, "type": 6}, {"title": "same", "code": mark, "type": 1}]}));
    assert!(code == 409 && said.starts_with("obj_list row 2: already exists: "), "{said}");
    // the first refused row of many
    let rows: Vec<Value> = (0..9).map(|number| json!({"title": format!("row {number}"), "code": mark, "type": 10 + number, "rating": if number >= 6 { 11 } else { 1 }})).collect();
    assert_eq!(refuse(json!({"obj_list": rows})), (400, "obj_list row 7: check failed: test_rating_range".to_string()));
    assert_eq!(refuse(json!({"obj_list": [{"title": "fine"}, {"title": "  "}]})), (400, "obj_list row 2: 'title' cannot be empty or only spaces".to_string()));
    assert_eq!(refuse(json!({"obj_list": [{"title": "fine"}, {"title": "x", "id": 5}]})), (400, "obj_list row 2: 'id' is not accepted".to_string()));
    assert_eq!(refuse(json!({"obj_list": [{"title": "fine"}, {"title": "x", "rating": 2}]})), (400, "obj_list row 2 names other columns than row 1: every row names the same columns".to_string()));
    assert_eq!(refuse(json!({"obj_list": [{"title": "fine"}, "text"]})), (400, "obj_list row 2: the body must be a JSON object".to_string()));
    assert_eq!(refuse(json!({"obj_list": []})), (400, "'obj_list' holds 1 to 100 rows".to_string()));
    assert_eq!(refuse(json!({"obj_list": (0..101).map(|number| json!({"title": format!("row {number}")})).collect::<Vec<_>>()})), (400, "'obj_list' holds 1 to 100 rows".to_string()));
    assert_eq!(refuse(json!({"obj_list": {"title": "x"}})), (400, "'obj_list' must be a list of rows".to_string()));
    assert_eq!(refuse(json!({"obj_list": [{"title": "x"}], "title": "y"})), (400, "'obj_list' is not accepted".to_string()));
    assert_eq!(count(), "5");

    // update: rows by id, together; answered as a list
    let (code, changed) = call(port, "PUT", "/my/object-update/test", Some(&first), json!({"obj_list": [{"id": ids[0], "title": "one changed", "rating": 1}, {"id": ids[1], "title": "two changed", "rating": 2}]}));
    assert_eq!((code, changed["message"].as_array().map(|rows| rows.iter().map(|row| json!([row["title"], row["rating"], row["updated_by_id"]])).collect::<Vec<_>>())), (200, Some(vec![json!(["one changed", 1, first_id]), json!(["two changed", 2, first_id])])), "{changed}");
    // answered in the order sent, whatever order the table holds them in
    let sent = [ids[2], ids[0], ids[1]];
    let (code, changed) = call(port, "PUT", "/my/object-update/test", Some(&first), json!({"obj_list": sent.iter().map(|id| json!({"id": id, "rating": 3})).collect::<Vec<_>>()}));
    assert_eq!((code, changed["message"].as_array().map(|rows| rows.iter().map(|row| row["id"].as_i64().unwrap()).collect::<Vec<_>>())), (200, Some(sent.to_vec())), "{changed}");
    let (_, said) = refused(port, "PUT", "/my/object-update/test", Some(&first), json!({"obj_list": [{"id": ids[2], "rating": 1}, {"id": ids[0], "rating": 12}]}));
    assert_eq!(said, "obj_list row 2: check failed: test_rating_range");
    // one missing or another's row changes none
    let refuse = |token: &str, body: Value| refused(port, "PUT", "/my/object-update/test", Some(token), body);
    assert_eq!(refuse(&first, json!({"obj_list": [{"id": ids[0], "title": "again"}, {"id": 999_999_999_999_i64, "title": "missing"}]})), (404, "1 of 2 rows not found: nothing is updated".to_string()));
    assert_eq!(refuse(&second, json!({"obj_list": [{"id": ids[0], "title": "taken"}, {"id": ids[1], "title": "taken"}]})), (404, "2 of 2 rows not found: nothing is updated".to_string()));
    assert_eq!(refuse(&first, json!({"obj_list": [{"id": ids[0], "title": "a"}, {"id": ids[0], "title": "b"}]})), (400, format!("obj_list names the row {} twice", ids[0])));
    assert_eq!(refuse(&first, json!({"obj_list": [{"id": ids[0], "title": "a"}, {"title": "b"}]})), (400, "obj_list row 2: 'id' is required".to_string()));
    assert_eq!(sql(&format!("SELECT title FROM test WHERE id = {}", ids[0])), ["one changed"]);
    assert_eq!(call(port, "PUT", "/admin/object-update/test", Some(&admin), json!({"obj_list": [{"id": ids[0], "status": 3}, {"id": ids[2], "status": 3}]})).1["message"].as_array().map(Vec::len), Some(2));
    assert_eq!(sql(&format!("SELECT count(*) FROM test WHERE code = '{mark}' AND status = 3")), ["2"]);

    sql(&format!("DELETE FROM test WHERE code = '{mark}'"));
    sql(&users_delete(&format!("id IN ({first_id}, {second_id})")));
}

// Log read back: own calls by route, and the monitor for the root role.
#[test]
fn the_log_is_read_by_its_user_and_by_the_monitor() {
    let port = free_port();
    let deployment = Deployment::new("monitor");
    deployment.schema(SCHEMA_EMPTY);
    deployment.access(ACCESS_EMPTY);
    deployment.api(&api_shipped().to_string());
    let _server = deployment.serve(port);
    let mark = mark("electron_test_monitor");
    let signup = |name: &str| user_made(port, &format!("{mark}_{name}"));
    let ((first, first_id), (second, second_id)) = (signup("a"), signup("b"));
    for _ in 0..2 {
        assert_eq!(call(port, "GET", "/my/profile", Some(&first), Value::Null).0, 200);
    }
    assert_eq!(call(port, "PUT", "/my/profile-update", Some(&first), json!({"name": " "})).0, 400);
    // log lines are written in batches every few seconds
    let written = |id: i64, count: usize| (0..100).any(|_| sql(&format!("SELECT count(*) FROM log_api WHERE created_by_id = {id}"))[0].parse::<usize>().unwrap() >= count || { std::thread::sleep(Duration::from_millis(100)); false });
    assert!(written(first_id, 4) && written(second_id, 1), "the log lines are written");

    // my: own calls, most called route first, with failures
    let (code, usage) = call(port, "GET", "/my/api-usage", Some(&first), Value::Null);
    assert_eq!(code, 200, "{usage}");
    let usage = &usage["message"];
    assert_eq!((&usage["day"], &usage["count"], &usage["failed_count"]), (&json!(7), &json!(4), &json!(1)));
    let line = |position: usize| (usage["api"][position]["api"].as_str().unwrap(), usage["api"][position]["count"].as_i64().unwrap(), usage["api"][position]["failed_count"].as_i64().unwrap());
    assert_eq!((line(0), line(1), usage["api"].as_array().unwrap().len()), (("GET /my/profile", 3, 0), ("PUT /my/profile-update", 1, 1), 2));
    assert!(usage["api"][0]["last_at"].is_string());
    let (_, other) = call(port, "GET", "/my/api-usage?day=1", Some(&second), Value::Null);
    assert_eq!((&other["message"]["count"], other["message"]["api"].as_array().unwrap().len()), (&json!(1), 1));
    for (query, message) in [("day=0", "day is a number from 1 to 30"), ("day=31", "day is a number from 1 to 30"), ("day=x", "'day' must be a whole number"), ("hour=1", "'hour' is not accepted")] {
        assert_eq!(refused(port, "GET", &format!("/my/api-usage?{query}"), Some(&first), Value::Null), (400, message.to_string()));
    }
    assert_eq!(refused(port, "GET", "/my/api-usage", None, Value::Null), (401, "token missing".to_string()));

    // monitor: root role only, one view per call
    assert_eq!(refused(port, "GET", "/admin/monitor?view=app", Some(&first), Value::Null), (403, "role not allowed".to_string()));
    let admin = root_token(port);
    let view = |query: &str| {
        let (code, report) = call(port, "GET", &format!("/admin/monitor?view={query}"), Some(&admin), Value::Null);
        assert_eq!(code, 200, "{query}: {report}");
        report["message"].clone()
    };
    let users = view("users");
    assert!(users["unit"] == "day" && users["totals"]["users"].as_i64().unwrap() >= 3 && users["totals"]["active"].as_i64().unwrap() >= 3 && users["totals"]["new"].as_i64().unwrap() >= 2, "{}", users["totals"]);
    assert!(users["roles"].as_array().unwrap().iter().any(|role| role["role"] == json!(1) && role["users"] == json!(1)) && users["permissions"].as_array().unwrap().iter().any(|line| line["api"] == "GET /admin/monitor" && line["users"].as_i64().unwrap() >= 1));
    // one step per last 7 days / 12 weeks / 24 months, empty ones too
    assert_eq!((users["created"].as_array().unwrap().len(), users["seen"].as_array().unwrap().len()), (7, 7));
    assert!(users["created"][6]["users"].as_i64().unwrap() >= 2 && users["seen"][6]["users"].as_i64().unwrap() >= 2, "{}", users["created"]);
    assert_eq!((view("users&group=week")["created"].as_array().unwrap().len(), view("users&group=month")["seen"].as_array().unwrap().len()), (12, 24));
    let log = view("log_api");
    let counted = &log["counted"];
    assert!(log["hours"] == json!(24) && counted["totals"]["requests"].as_i64().unwrap() >= 5 && counted["totals"]["errors_4xx"].as_i64().unwrap() >= 1 && counted["totals"]["p95_ms"].is_i64(), "{}", counted["totals"]);
    assert!(counted["paths"].as_array().unwrap().iter().any(|line| line["api"].is_string() && line["requests"].as_i64().unwrap() >= 4 && line["avg_ms"].is_i64()));
    assert!(counted["statuses"].as_array().unwrap().iter().any(|line| line["status_code"] == json!(400)) && counted["methods"].as_array().unwrap().iter().any(|line| line["method"] == "GET") && counted["slowest"].is_array());
    // database shared with other runs: only the lists' shape is known
    assert!(counted["failing"].as_array().unwrap().iter().any(|line| line["api"].is_string() && line["status_code"].as_i64().unwrap() >= 400 && line["last_at"].is_string()));
    assert!(log["callers"]["count"].as_i64().unwrap() >= 2 && log["callers"]["top"].as_array().unwrap().iter().all(|line| line["user_id"].is_i64() && line["username"].is_string() && line["requests"].as_i64().unwrap() >= 1), "{}", log["callers"]);
    assert!(log["timeline"].as_array().unwrap().len() == 7 && log["timeline"][6]["requests"].as_i64().unwrap() >= 5);
    assert!(log["latest"].as_array().unwrap().iter().any(|line| line["status_code"].as_i64().unwrap() >= 400 && line["error"].is_string() && line["api"].is_string()));
    let database = view("database");
    assert!(database["info"]["size_bytes"].as_u64().unwrap() > 0 && database["info"]["max_connections"].is_u64() && database["pool"]["max"] == json!(32) && database["long_queries"].is_array() && database["statements"].is_array(), "{}", database["info"]);
    assert!(database["tables"].as_array().unwrap().iter().any(|table| table["name"] == "log_api" && table["size_bytes"].as_u64().unwrap() > 0));
    let memory = view("memory");
    assert!(memory["process"]["uptime_sec"].is_u64() && memory["history"].is_array() && memory["held"].as_array().unwrap().iter().any(|held| held["name"] == "pages" && held["bytes"].as_u64().unwrap() > 0), "{memory}");
    let server = view("app");
    assert!(server["server"]["version"].is_string() && server["server"]["routes"].as_u64().unwrap() > server["server"]["routes_active"].as_u64().unwrap() && server["tasks"].as_array().unwrap().iter().any(|task| task["name"] == "Log write" && task["status"] == "running"));
    assert!(server["routes"].as_array().unwrap().iter().any(|route| route["api"] == "GET /admin/monitor" && route["role"] == json!([1]) && route["is_unlogged"] == json!(true)));
    // secrets shown only as "set"
    let text = server.to_string();
    assert!(server["config"].as_array().unwrap().iter().any(|line| line["name"] == "config_token_secret_key" && line["value"] == "set") && !text.contains(TOKEN_SECRET_KEY) && !text.contains(&root_password()));
    for (query, message) in [("", "'view' is required"), ("?view=all", "view is one of users, log_api, database, memory, app"), ("?view=app&group=day", "'group' is only for view users"), ("?view=users&group=year", "group is one of day, week, month"), ("?view=app&hour=1", "'hour' is not accepted")] {
        assert_eq!(refused(port, "GET", &format!("/admin/monitor{query}"), Some(&admin), Value::Null), (400, message.to_string()));
    }
    // the page is public; its data needs the login
    let (code, page) = request(port, "GET", "/page/monitor");
    assert!(code == 200 && page.contains("<title>Monitor</title>"));

    sql(&format!("DELETE FROM log_api WHERE created_by_id IN ({first_id}, {second_id})"));
    sql(&users_delete(&format!("id IN ({first_id}, {second_id})")));
}

// One export per caller at a time, so it cannot take every turn; one whose caller stops reading is
// ended after EXPORT_STALLED_SEC (20), its turn given back, and its file ends in an error.
#[test]
fn a_caller_runs_one_export_at_a_time_and_one_left_unread_is_ended() {
    let port = free_port();
    const STALLED_SEC: u64 = 20;
    let deployment = Deployment::new("export_caller");
    deployment.schema(SCHEMA_EMPTY);
    let _server = deployment.serve_on(port, &postgres_url_apart("export"));
    let admin = root_token(port);
    let username = mark("electron_test_export_caller");
    let (_, pair) = call(port, "POST", "/signup", None, json!({"username": username, "password": "password-1", "role": 2}));
    let user = pair["message"]["access_token"].as_str().expect("the user signs up").to_string();
    let export = |token: &str, query: &str| send(port, "POST", "/admin/query-export", &[("Authorization", &format!("Bearer {token}")), ("Content-Type", "application/json")], &json!({"query": query}).to_string());
    // far larger than the send buffers hold; only the start is read
    let body = json!({"query": "SELECT g, repeat('x', 200) FROM generate_series(1, 2000000) g"}).to_string();
    let mut unread = TcpStream::connect(("127.0.0.1", port)).unwrap();
    write!(unread, "POST /admin/query-export HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {admin}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    let mut start = [0_u8; 1024];
    let read = unread.read(&mut start).unwrap();
    assert!(String::from_utf8_lossy(&start[..read]).starts_with("HTTP/1.1 200"), "{}", String::from_utf8_lossy(&start[..read]));

    // same caller refused a second; another caller is not
    assert_eq!(export(&admin, "SELECT 1"), (429, r#"{"status":0,"message":"1 export of yours is running, the most at once: try again when it ends"}"#.to_string()));
    let (code, csv) = send(port, "GET", "/private/object-export/test?limit=1&column=id", &[("Authorization", &format!("Bearer {user}"))], "");
    assert_eq!(code, 200, "{csv}");
    // left unread, the first is ended: the caller exports again
    std::thread::sleep(Duration::from_secs(STALLED_SEC + 5));
    assert_eq!(export(&admin, "SELECT 1 AS one"), (200, "one\n1\n".to_string()));
    // what was sent before the end is read, then the file ends in an error: never the last chunk of a whole file
    // (before, the queued chunks ended cleanly: a 200 file cut short, looking whole)
    unread.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut rest = Vec::new();
    let mut chunk = [0_u8; 65536];
    while let Ok(read) = unread.read(&mut chunk) {
        if read == 0 {
            break;
        }
        rest.extend_from_slice(&chunk[..read]);
    }
    assert!(!rest.is_empty() && !rest.ends_with(b"\r\n0\r\n\r\n"), "the cut export ended as a whole file");
    drop(unread);
    sql_try_on(&postgres_url_apart("export"), &users_delete(&format!("username = '{username}'"))).expect("the user is removed");
}

// /health uses its own connection: answers at once while every pool connection is busy and none can
// open. The pool isn't filled to 32 (with other tests running that passes the database's limit): the
// database stops taking connections instead.
#[test]
fn health_answers_while_the_pool_has_no_connection_to_give() {
    let port = free_port();
    const SLOW_SEC: u64 = 6;
    // more than the pool keeps resting (POSTGRES_POOL_WARM_ALONE, plus those the start used)
    const SLOW_CALLS: usize = 10;
    let url = postgres_url_apart("busy");
    let database = database_of(&url);
    // connections re-allowed whatever happens to the test
    struct Reopened(String);
    impl Drop for Reopened {
        fn drop(&mut self) {
            sql(&format!("ALTER DATABASE \"{}\" ALLOW_CONNECTIONS true", self.0));
        }
    }
    let reopened = Reopened(database);
    let deployment = Deployment::new("health_busy");
    deployment.schema(SCHEMA_EMPTY);
    let _server = deployment.serve_on(port, &url);
    assert_eq!(request(port, "GET", "/health").0, 200);
    let admin = root_token(port);
    let slow: Vec<_> = (0..SLOW_CALLS)
        .map(|_| {
            let admin = admin.clone();
            std::thread::spawn(move || call(port, "POST", "/admin/query-read", Some(&admin), json!({"query": format!("SELECT pg_sleep({SLOW_SEC})")})).0)
        })
        .collect();
    // every slow call holds its pool connection before new ones are refused
    let deadline = Instant::now() + Duration::from_secs(SLOW_SEC);
    let sleeping = format!("SELECT count(*) FROM pg_stat_activity WHERE datname = '{}' AND state = 'active' AND query LIKE '%pg_sleep({SLOW_SEC})%' AND pid <> pg_backend_pid()", reopened.0);
    while sql(&sleeping) != [SLOW_CALLS.to_string()] {
        assert!(Instant::now() < deadline, "the {SLOW_CALLS} slow calls did not all run");
        std::thread::sleep(Duration::from_millis(50));
    }
    sql(&format!("ALTER DATABASE \"{}\" ALLOW_CONNECTIONS false", reopened.0));
    // pool exhausted: work needing a pool connection gets 503
    assert_eq!(call(port, "POST", "/admin/query-read", Some(&admin), json!({"query": "SELECT 1"})).0, 503);
    let asked = Instant::now();
    let (code, body) = request(port, "GET", "/health");
    assert_eq!((code, body.as_str()), (200, r#"{"status":1,"message":"ok"}"#));
    assert!(asked.elapsed() < Duration::from_secs(2), "health waited {:?} for a connection", asked.elapsed());
    assert!(slow.into_iter().all(|thread| thread.join().unwrap() == 200));
}

// SQL from the root role runs read-only.
#[test]
fn an_admin_runs_sql_that_only_reads() {
    let port = free_port();
    // all four ship on: the query routes are root-role only, the exports reach only table `test`
    let api = api_unlogged();
    for key in ["POST /admin/query-read", "POST /admin/query-export", "GET /public/object-export/{table}", "GET /private/object-export/{table}"] {
        assert_ne!(api[key].get("is_off"), Some(&json!(true)), "{key} is switched on");
    }
    let deployment = Deployment::new("query");
    deployment.schema(SCHEMA_EMPTY);
    deployment.access(ACCESS_EMPTY);
    deployment.api(&api.to_string());
    let _server = deployment.serve(port);
    let mark = mark("electron_test_query");
    let (_, pair) = call(port, "POST", "/signup", None, json!({"username": format!("{mark}_a"), "password": "password-1", "role": 2}));
    let user = pair["message"]["access_token"].as_str().expect("the user signs up").to_string();
    let user_id = call(port, "GET", "/my/profile", Some(&user), Value::Null).1["message"]["id"].as_i64().unwrap();
    let admin = root_token(port);
    let id = call(port, "POST", "/admin/object-create/test", Some(&admin), json!({"title": "plain", "code": mark})).1["message"]["id"].as_i64().expect("the row is created");
    let read = |query: &str| call(port, "POST", "/admin/query-read", Some(&admin), json!({"query": query}));
    let refuse = |query: &str| refused(port, "POST", "/admin/query-read", Some(&admin), json!({"query": query}));

    // rows as JSON in the statement's columns; a trailing `;` or comment is accepted
    let select = format!("SELECT t.id, t.title, u.username FROM test t JOIN users u ON u.id = t.created_by_id WHERE t.code = '{mark}'");
    assert_eq!(read(&select), (200, json!({"status": 1, "message": {"rows": [{"id": id, "title": "plain", "username": "admin"}]}})));
    assert_eq!(read(&format!("{select}; ")).0, 200);
    assert_eq!(read(&format!("WITH found AS ({select}) SELECT count(*) AS count FROM found -- how many")).1["message"]["rows"], json!([{"count": 1}]));
    assert_eq!(read("SELECT g FROM generate_series(1, 2000) g").1["message"]["rows"].as_array().unwrap().len(), 1000);

    // every server connection has lock and idle-in-transaction timeouts
    assert_eq!(read("SELECT current_setting('lock_timeout') AS lock, current_setting('idle_in_transaction_session_timeout') AS idle").1["message"]["rows"], json!([{"lock": "10s", "idle": "1min"}]));

    // anything but one read-only statement is refused, named
    assert_eq!(refuse(&format!("DELETE FROM test WHERE code = '{mark}'")), (400, "'query' must be a statement that answers rows (SELECT)".to_string()));
    assert_eq!(refuse(&format!("DELETE FROM test WHERE code = '{mark}' RETURNING id")), (400, "'query' must be a SELECT".to_string()));
    assert_eq!(refuse(&format!("WITH gone AS (DELETE FROM test WHERE code = '{mark}' RETURNING id) SELECT * FROM gone")), (400, "WITH clause containing a data-modifying statement must be at the top level".to_string()));
    assert_eq!(refuse(&format!("SELECT 1; DELETE FROM test WHERE code = '{mark}'")), (400, "cannot insert multiple commands into a prepared statement".to_string()));
    assert_eq!(refuse(&format!("SELECT 1) x; DELETE FROM test WHERE code = '{mark}'; --")).0, 400);
    assert_eq!(refuse("SELECT nextval(pg_get_serial_sequence('test', 'id'))"), (400, "cannot execute nextval() in a read-only transaction".to_string()));
    assert_eq!(refuse("SELECT $1::text"), (400, "'query' takes no $1: write the value in the statement".to_string()));
    assert_eq!(refuse("SHOW search_path"), (400, "'query' must be a SELECT".to_string()));
    assert_eq!(refuse(" ; "), (400, "'query' is empty".to_string()));
    assert_eq!(refuse("SELECT nothing FROM test"), (400, "column \"nothing\" does not exist".to_string()));
    assert_eq!(refused(port, "POST", "/admin/query-read", Some(&admin), json!({"sql": "SELECT 1"})).0, 400);
    assert_eq!(refused(port, "POST", "/admin/query-read", Some(&user), json!({"query": "SELECT 1"})), (403, "role not allowed".to_string()));
    // settings a statement makes die with it
    assert_eq!(read("SELECT set_config('search_path', 'nothing', false)").0, 200);
    assert_eq!(read(&select).0, 200);
    assert_eq!(sql(&format!("SELECT count(*) FROM test WHERE code = '{mark}'")), ["1"]);

    // same as CSV
    let file = |query: &str| send(port, "POST", "/admin/query-export", &[("Authorization", &format!("Bearer {admin}")), ("Content-Type", "application/json")], &json!({"query": query}).to_string());
    assert_eq!(file(&format!("SELECT id, title FROM test WHERE code = '{mark}';")), (200, format!("id,title\n{id},plain\n")));
    let (code, answer) = file("SELECT nextval(pg_get_serial_sequence('test', 'id'))");
    assert!(code == 400 && answer.contains("cannot execute nextval() in a read-only transaction"), "{answer}");
    let (code, answer) = file(&format!("DELETE FROM test WHERE code = '{mark}' RETURNING id"));
    assert!(code == 400 && answer.contains("'query' must be a SELECT"), "{answer}");
    assert_eq!(sql(&format!("SELECT count(*) FROM test WHERE code = '{mark}'")), ["1"]);

    // table export for anyone / any logged-in caller once switched on
    let export = |tier: &str, token: Option<&str>| send(port, "GET", &with_query(&format!("/{tier}/object-export/test"), &[("column", "id,title"), ("filter", &format!(r#"[["code","=","{mark}"]]"#))]), &token.map(|token| ("Authorization", format!("Bearer {token}"))).iter().map(|(name, value)| (*name, value.as_str())).collect::<Vec<_>>(), "");
    assert_eq!(export("public", None), (200, format!("id,title\n{id},plain\n")));
    assert_eq!(export("private", Some(&user)), (200, format!("id,title\n{id},plain\n")));
    assert_eq!(refused(port, "GET", "/private/object-export/test", None, Value::Null), (401, "token missing".to_string()));

    sql(&format!("DELETE FROM test WHERE code = '{mark}'"));
    sql(&users_delete(&format!("id = {user_id}")));
}

// Every answer: browser protections and a request id (also in its log line); large JSON gzipped for
// callers that accept it.
#[test]
fn every_answer_is_protected_named_and_a_large_one_compressed() {
    let port = free_port();
    let deployment = Deployment::new("outer");
    deployment.schema(SCHEMA_EMPTY);
    deployment.access(ACCESS_EMPTY);
    // Electron's entries logged as shipped, public read on and reaching `test`
    let mut api = api_shipped();
    api["GET /public/object-read/{table}"]["is_off"] = json!(false);
    api["GET /public/object-read/{table}"]["access"] = access_tried("GET /public/object-read/{table}").unwrap();
    deployment.api(&api.to_string());
    let _server = deployment.serve(port);
    let gzip = [("Accept-Encoding", "gzip")];
    for path in ["/health", "/nothing", "/page/api", "/openapi.json"] {
        let head = head_of(port, path, &[]).to_lowercase();
        assert!(head.contains("x-content-type-options: nosniff") && head.contains("x-frame-options: deny") && head.contains("referrer-policy: no-referrer"), "{path}: {head}");
        // only a page sends a CSP
        assert_eq!(head.contains("content-security-policy: default-src 'self'"), path == "/page/api", "{path}: {head}");
    }
    // small: plain; large: gzip only for callers that accept it
    let small = head_of(port, "/health", &gzip).to_lowercase();
    assert!(!small.contains("content-encoding") && small.contains("vary: accept-encoding"), "{small}");
    let mark = mark("electron_test_outer");
    sql(&format!("INSERT INTO test (title, code, type) SELECT 'a row long enough to make the answer large when twenty are read', '{mark}', g FROM generate_series(1, 20) g"));
    let large = with_query("/public/object-read/test", &[("filter", &format!(r#"[["code","=","{mark}"]]"#))]);
    assert!(head_of(port, &large, &gzip).to_lowercase().contains("content-encoding: gzip"));
    assert!(!head_of(port, &large, &[]).to_lowercase().contains("content-encoding"));
    assert_eq!(call(port, "GET", &large, None, Value::Null).1["message"]["rows"].as_array().unwrap().len(), 20);

    // HTTP-layer refusals use the same shape; a bad character doesn't stop the log
    let (code, message) = refused(port, "GET", "/public/object-read/test?filter=%ff", None, Value::Null);
    assert_eq!((code, message.as_str()), (400, "filter is a JSON list of entries"));
    assert_eq!(refused(port, "GET", "/public/object-read/a%00b", None, Value::Null).0, 400);

    // the answer's request id is the logged one, unique per request
    let name = |head: &str| head.lines().find_map(|line| line.to_lowercase().strip_prefix("x-request-id: ").map(str::to_string)).expect("the answer names its request");
    let (first, second) = (name(&head_of(port, "/public/object-read/test?limit=1", &[])), name(&head_of(port, "/public/object-read/test?limit=1", &[])));
    assert!(first != second && first.len() > 10);
    let logged = |id: &str| (0..100).any(|_| sql(&format!("SELECT count(*) FROM log_api WHERE request_id = '{id}'")) == ["1"] || { std::thread::sleep(Duration::from_millis(100)); false });
    assert!(logged(&first) && logged(&second), "the log lines carry the names");

    sql(&format!("DELETE FROM test WHERE code = '{mark}'"));
}

// The repo root holds Electron's own files laid out as a project: a start there runs as the empty
// project. Changed or extra files stop it, saying why (changed only to change Electron).
// `electron core` prints them.
#[test]
fn a_folder_of_electrons_own_files_runs_as_the_empty_project_or_stops_when_changed() {
    let mut deployment = Deployment::new("own");
    deployment.is_settings_kept = true;
    let root = std::path::Path::new(PROJECT);
    for path in ["schema.json", "api.json", "settings.json", "sql", "static"] {
        let (from, to) = (root.join(path), deployment.folder.join(path));
        if from.is_dir() {
            std::fs::create_dir_all(&to).unwrap();
            for entry in std::fs::read_dir(&from).unwrap().filter_map(Result::ok).filter(|entry| !entry.file_name().to_string_lossy().starts_with('.')) {
                std::fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
            }
        } else {
            std::fs::copy(&from, &to).unwrap();
        }
    }
    deployment.starts(free_port());
    std::fs::write(deployment.folder.join("static/mine.html"), "<p>mine</p>").unwrap();
    std::fs::write(deployment.folder.join("api.json"), "{}").unwrap();
    let (code, error) = deployment.stops(&postgres_url());
    assert_eq!((code, error.as_str()), (Some(1), "electron: this folder holds Electron's own files (the root of its repo), but not all as this program packed them (changed, or not packed: api.json, static/mine.html). Electron's own files are changed only to change Electron, and building the program packs them (cargo run --release); a project is a folder of its own, holding only what is its own (see 'electron guide start')\n"));
    let output = Command::new(env!("CARGO_BIN_EXE_electron")).current_dir(PROJECT).env_clear().arg("core").output().expect("the server binary starts");
    let out = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.code() == Some(0) && out.contains(include_str!("../schema.json").trim_end()), "{out}");
}

// `electron schema-plan` changes nothing.
#[test]
fn the_schema_plan_shows_what_a_start_would_change() {
    let name = format!("electron_test_plan_{}", std::process::id());
    let deployment = Deployment::new("plan");
    deployment.schema(&schema_plain(&name));
    deployment.access(ACCESS_EMPTY);
    deployment.api(&api_unlogged().to_string());
    let run = |word: &str| {
        ran(deployment.command(&postgres_url()).arg(word))
    };
    let (code, out, _) = run("schema-plan");
    assert!(code == Some(0) && out.contains("schema plan: a start would change 2 (nothing is applied now):") && out.contains(&format!("CREATE TABLE \"{name}\"")), "{out}");
    assert_eq!(sql(&format!("SELECT count(*) FROM information_schema.tables WHERE table_name = '{name}'")), ["0"]);
    // `--json`: one object; the start's own lines on stderr
    let output = deployment.command(&postgres_url()).args(["schema-plan", "--json"]).output().expect("the server binary starts");
    let plan: Value = serde_json::from_slice(&output.stdout).expect("one JSON object");
    assert_eq!((output.status.code(), &plan["ok"], plan["changes"].as_array().map(Vec::len), &plan["sql"]), (Some(0), &json!(true), Some(2), &json!([])), "{plan}");
    assert!(plan["statements"][0].as_str().is_some_and(|statement| statement.starts_with(&format!("CREATE TABLE \"{name}\""))), "{plan}");
    let (code, _, error) = run("plan");
    assert!(code == Some(1) && error.contains("'plan' is not a command"), "{error}");
    let output = deployment.command(&postgres_url()).args(["plan", "--json"]).output().expect("the server binary starts");
    let refused: Value = serde_json::from_slice(&output.stdout).expect("one JSON object");
    assert!(output.status.code() == Some(1) && refused["ok"] == json!(false) && refused["problems"][0]["message"].as_str().unwrap().starts_with("'plan' is not a command"), "{refused}");
    // `electron core`: what every project inherits (tables, routes, access)
    let (code, out, error) = run("core");
    assert_eq!(error, INTRODUCED);
    assert!(code == Some(0) && out.contains("# schema.json") && out.contains(r#""users": {"#) && out.contains("# api.json") && out.contains(r#""GET /health":"#) && out.contains(r#""access": {"users": {"blocked_column": ["password", "session"]}}"#) && out.contains(r#""GET /my/profile":"#), "{out}");
    // plus each route's and job's SQL
    assert!(out.contains("# sql/my_message_send.sql") && out.contains("INSERT INTO message AS m") && out.contains("# sql/job_run_cleanup.sql") && out.contains("DELETE FROM job_run"), "{out}");
    // `electron guide`: head and one line per topic; then one topic, `all`, or the topic list for an unknown word
    let version = format!("Electron {}", env!("CARGO_PKG_VERSION"));
    let (code, out, error) = run("guide");
    assert!(code == Some(0) && error.is_empty() && out.starts_with("# Electron guide") && out.contains("\nTopics:\nstart — ") && out.contains("\ncache — GET answers kept in memory or Redis\n") && !out.contains("# routes") && out.trim_end().ends_with(&version), "{out}");
    let guide = |words: &[&str]| {
        ran(deployment.command(&postgres_url()).args(words))
    };
    let (code, out, error) = guide(&["guide", "cache"]);
    assert!(code == Some(0) && error.is_empty() && out.starts_with("# cache\n") && !out.contains("# routes") && out.trim_end().ends_with(&version), "{out}");
    let (code, out, _) = guide(&["guide", "all"]);
    assert!(code == Some(0) && out.starts_with("# Electron guide") && out.contains("\nTopics:\nstart — ") && out.contains("\n# routes\n") && out.contains("\n# errors\n"), "{out}");
    let (code, _, error) = guide(&["guide", "nothing"]);
    assert!(code == Some(1) && error.contains("'nothing' is not a topic of the guide: start, settings,"), "{error}");
}

// `electron format` lays out the project's JSON files, values kept, naming those changed, leaving out of
// settings.json what is at Electron's default and groups left empty; `--check` changes nothing and fails naming them; invalid JSON leaves all as written.
#[test]
fn format_lays_out_the_files_and_check_names_those_not_in_layout() {
    let deployment = Deployment::new("format");
    std::fs::write(deployment.folder.join("settings.json"), r#"{"public": {"country": ["India"]}, "label": {}, "user": {"signup_role": [2], "access_token_expire_sec": 3600}, "job": {"x": {"schedule": "off"}, "log_api_cleanup": {"schedule": "daily 02:00"}}}"#).unwrap();
    deployment.schema(r#"{"sql": {"seed": "SELECT 1"}}"#);
    deployment.api("{}\n");
    deployment.access("{\"GET /private/user-read\":{\"users\":{\"allowed_column\":[\"id\"]}}}");
    let run = |words: &[&str]| {
        ran(Command::new(env!("CARGO_BIN_EXE_electron")).current_dir(&deployment.folder).env_clear().args(words))
    };
    let read = |name: &str| std::fs::read_to_string(deployment.folder.join(name)).unwrap();
    let before: Vec<Value> = ["schema.json", "api.json"].iter().map(|name| serde_json::from_str(&read(name)).unwrap()).collect();
    let (code, _, error) = run(&["format", "--check"]);
    assert_eq!((code, error), (Some(1), format!("{INTRODUCED}electron: not in layout (run 'electron format'): schema.json, api.json, settings.json\n")));
    let (code, out, _) = run(&["format", "--check", "--json"]);
    let problem = |file: &str| json!({"file": file, "key": null, "message": "not in layout (run 'electron format')", "topic": "start"});
    assert_eq!((code, serde_json::from_str::<Value>(&out).unwrap()), (Some(1), json!({"ok": false, "problems": [problem("schema.json"), problem("api.json"), problem("settings.json")]})));
    let (code, out, _) = run(&["format"]);
    assert_eq!((code, out.as_str()), (Some(0), "electron: laid out: schema.json, api.json, settings.json\n"));
    let settings = read("settings.json");
    assert_eq!(settings, "{\n  \"user\": {\n    \"signup_role\": [2]\n  },\n  \"job\": {\n    \"x\": {\"schedule\": \"off\"}\n  },\n  \"public\": {\n    \"country\": [\"India\"]\n  }\n}\n");
    assert_eq!(read("api.json"), "{\n  \"GET /private/user-read\": {\"access\": {\"users\": {\"allowed_column\": [\"id\"]}}}\n}\n");
    // schema.json shows every top key, a missing one added empty
    assert_eq!(read("schema.json"), "{\n  \"extension\": [],\n  \"table\": {},\n  \"sql\": {\n    \"seed\": \"SELECT 1\"\n  },\n  \"message\": {}\n}\n");
    let after: Vec<Value> = ["schema.json", "api.json"].iter().map(|name| serde_json::from_str(&read(name)).unwrap()).collect();
    assert_eq!(before[1], after[1]);
    assert_eq!(before[0]["sql"], after[0]["sql"]);
    let (code, out, _) = run(&["format", "--check"]);
    assert_eq!((code, out.as_str()), (Some(0), "electron: the files are in layout\n"));
    let (code, out, _) = run(&["--json", "format", "--check"]);
    assert_eq!((code, out.as_str()), (Some(0), "{\"ok\":true,\"laid_out\":[]}\n"));
    // still valid for a start: a plan reads them all
    let plan = deployment.command(&postgres_url()).arg("schema-plan").output().expect("the server binary starts");
    assert_eq!(plan.status.code(), Some(0), "{}", String::from_utf8_lossy(&plan.stderr));
    let laid = read("schema.json");
    deployment.api(r#"{"GET /x": }"#);
    std::fs::write(deployment.folder.join("schema.json"), r#"{"sql": {"seed": "SELECT 1"}}"#).unwrap();
    let (code, _, error) = run(&["format"]);
    assert!(code == Some(1) && error.starts_with(&format!("{INTRODUCED}electron: api.json: not a valid JSON object: ")) && !error.contains("schema.json"), "{error}");
    assert_ne!(read("schema.json"), laid);
    let (code, _, error) = run(&["format", "--fix"]);
    assert!(code == Some(1) && error.contains("'--fix' is not a word of 'format'"), "{error}");
}

// A project route with `access` stops the start, saying what to do; other
// files in the folder are not read.
#[test]
fn a_project_route_with_access_stops_the_start_saying_what_to_write() {
    let deployment = Deployment::new("access_missing");
    deployment.schema(SCHEMA_EMPTY);
    let mut api: Value = api_unlogged();
    api["GET /count"] = json!({"id": 1000, "is_public": true, "is_unlogged": true, "sql": "count", "is_one_row": true, "access": null});
    deployment.api(&api.to_string());
    std::fs::create_dir_all(deployment.folder.join("sql")).unwrap();
    std::fs::write(deployment.folder.join("sql").join("count.sql"), "SELECT count(*) FROM test").unwrap();
    std::fs::write(deployment.folder.join("notes.json"), "{}").unwrap();
    let (code, message) = deployment.stops(&postgres_url());
    assert_eq!((code, message.as_str()), (Some(1), "electron: 'api.json': 'GET /count': 'access' is only on Electron's routes that reach tables through it; a route of the project's own reaches tables through its statement or code: leave it out (see 'electron guide access')\n"));
    api["GET /count"].as_object_mut().unwrap().remove("access");
    deployment.api(&api.to_string());
    deployment.starts(free_port());
}

// `electron test` runs tests.json on a database it makes beside the settings' one and always drops;
// the settings' database is never touched.
#[test]
fn electron_test_runs_tests_json_on_a_database_of_its_own() {
    let deployment = Deployment::new("runner");
    deployment.schema(r#"{"table": {"runner_note": {"column": ["id", {"name": "name", "datatype": "text", "is_not_null": true}]}}}"#);
    deployment.access(r#"{"POST /public/object-create/{table}": {"runner_note": {}}}"#);
    let settings = postgres_url_apart("tests");
    let tests = |text: &str| std::fs::write(deployment.folder.join("tests.json"), text).unwrap();
    let run = |words: &[&str]| {
        ran(deployment.command(&settings).arg("test").args(words))
    };
    // test databases left on the server (none after each run), and tables in the settings' database (none)
    let left = || sql(&format!("SELECT count(*) FROM pg_database WHERE datname LIKE 'electron_test_{}_%'", database_of(&settings)));
    let touched = || sql_try_on(&settings, "SELECT count(*) FROM pg_tables WHERE tablename IN ('users', 'runner_note')").unwrap();
    tests(r#"{
      "user": {"ravi": {"role": 2}, "mira": {"role": 3, "permissions": ["PUT /admin/user-update"]}},
      "test": {
        "a user is changed by who may": [
          {"as": "mira", "call": "PUT /admin/user-update", "body": {"id": "{ravi.id}", "name": "Ravi {ravi.id}"}, "status": 200, "answer": {"message": {"id": "{ravi.id}", "name": "Ravi {ravi.id}"}}},
          {"as": "ravi", "call": "PUT /admin/user-update", "body": {"id": "{ravi.id}", "name": "x"}, "status": 403, "answer": {"status": 0, "message": "permission missing"}},
          {"as": "admin", "call": "GET /admin/user-read", "query": {"filter": [["id", "=", "{ravi.id}"]], "column": "id,username"}, "status": 200, "answer": {"message": {"rows": [{"id": "{ravi.id}", "username": "ravi"}]}}},
          {"as": "admin", "call": "PUT /admin/user-update", "body": {"id": "{mira.id}", "name": "Mira"}, "status": 200}
        ],
        "anyone writes a note": [
          {"call": "POST /public/object-create/runner_note", "body": {"name": "a"}, "status": 200, "answer": {"message": {"id": 1}}, "keep": {"note_id": "message.id"}},
          {"call": "POST /public/object-create/runner_note", "body": {"name": "b"}, "status": 200, "answer": {"message": {"id": 2}}}
        ],
        "a token is needed": [
          {"call": "GET /my/profile", "status": 200}
        ]
      }
    }"#);
    let (code, out, error) = run(&[]);
    assert_eq!((code, out.as_str(), error.as_str()), (Some(1), "FAIL 'a token is needed' step 1 GET /my/profile: status expected 200, got 401; answer {\"status\":0,\"message\":\"token missing\"}\ntests: 2 passed, 1 failed\n", INTRODUCED));
    assert_eq!((left(), touched()), (vec!["0".to_string()], vec!["0".to_string()]));
    let (code, out, _) = run(&["--json"]);
    assert_eq!((code, serde_json::from_str::<Value>(&out).unwrap()), (Some(1), json!({"ok": false, "passed": 2, "failed": 1, "failures": [{"test": "a token is needed", "step": 1, "call": "GET /my/profile", "at": "status", "expected": 200, "got": 401, "answer": "{\"status\":0,\"message\":\"token missing\"}"}]})));
    // a differing answer is named by its path; all passing exits 0
    let text = std::fs::read_to_string(deployment.folder.join("tests.json")).unwrap();
    tests(&text.replace(r#""answer": {"message": {"id": 2}}"#, r#""answer": {"message": {"id": "{note_id}"}}"#));
    let (code, out, _) = run(&[]);
    assert!(code == Some(1) && out.starts_with("FAIL 'anyone writes a note' step 2 POST /public/object-create/runner_note: answer.message.id expected 1, got 2; answer "), "{out}");
    tests(&text.replace(r#"{"call": "GET /my/profile", "status": 200}"#, r#"{"call": "GET /my/profile", "status": 401, "answer": {"message": "token missing"}}"#));
    assert_eq!(run(&[]), (Some(0), "tests: 3 passed, 0 failed\n".to_string(), INTRODUCED.to_string()));
    // a wrong file runs nothing, every problem named: exit 2
    tests(r#"{"user": {"ravi": {"role": 2}}, "test": {"t": [{"as": "nobody", "call": "GET /nothing", "status": 200, "more": 1}]}}"#);
    let (code, out, error) = run(&[]);
    assert_eq!((code, out.as_str(), error), (Some(2), "", format!("{INTRODUCED}electron: 'tests.json': 't': step 1: unknown key 'more'\n")));
    tests(r#"{"user": {"ravi": {"role": 2}}, "test": {"t": [{"as": "nobody", "call": "GET /nothing", "query": {}, "status": 200, "answer": {"id": "{x}", "by": "{asha.id}"}}]}}"#);
    let (code, out, _) = run(&["--json"]);
    let problem = |message: &str| json!({"file": "tests.json", "key": "t", "message": format!("step 1: {message}"), "topic": "test"});
    assert_eq!((code, serde_json::from_str::<Value>(&out).unwrap()), (Some(2), json!({"ok": false, "problems": [problem("'query' says nothing (null, false, [] or {}): leave it out, a missing key means nothing ('electron format' does it)")]})));
    // never on a hosted server (it makes and drops databases there): nothing tried
    tests(&text);
    let hosted = deployment.command("postgres://someone:secret@db.example.com:5432/shop?sslmode=require").arg("test").output().expect("the server binary starts");
    assert_eq!((hosted.status.code(), String::from_utf8_lossy(&hosted.stdout).as_ref(), String::from_utf8_lossy(&hosted.stderr).to_string()), (Some(2), "", format!("{INTRODUCED}electron: 'config_postgres_url' names the host 'db.example.com': electron test makes and drops databases on its server, so it runs only on a local Postgres (localhost, 127.0.0.1, ::1, or a unix socket), never a hosted one: point .env at a local server (see 'electron guide test')\n")));
    std::fs::remove_file(deployment.folder.join("tests.json")).unwrap();
    let (code, _, error) = run(&[]);
    assert!(code == Some(2) && error.starts_with(&format!("{INTRODUCED}electron: 'tests.json' cannot be read: ")), "{error}");
    assert_eq!((left(), touched()), (vec!["0".to_string()], vec!["0".to_string()]));
}

// The guide's examples are one project: the `schema` topic's tables, the `sql` topic's routes and files, the `access` topic's
// rules and the `test` topic's tests.json, copied as written, pass `electron test`: what an agent copies works.
#[test]
fn the_guides_examples_make_a_project_whose_tests_pass() {
    let topic = |name: &str| std::fs::read_to_string(PathBuf::from(PROJECT).join("docs").join("guide").join(format!("{name}.md"))).unwrap();
    let blocks = |text: &str, language: &str| -> Vec<String> { text.split(&format!("```{language}\n")).skip(1).map(|block| block.split("```").next().unwrap().to_string()).collect() };
    let deployment = Deployment::new("guide");
    let write = |name: &str, text: &str| std::fs::write(deployment.folder.join(name), text).unwrap();
    write("schema.json", &blocks(&topic("schema"), "json")[0]);
    let (sql, access) = (topic("sql"), topic("access"));
    let mut api: serde_json::Map<String, Value> = serde_json::from_str(&blocks(&sql, "json")[0]).unwrap();
    api.extend(serde_json::from_str::<serde_json::Map<String, Value>>(&blocks(&access, "json")[0]).unwrap());
    deployment.api_as_is(&Value::Object(api.clone()).to_string());
    // each file of a route, as the topic writes it last (`-- sql/<name>.sql` its first line)
    std::fs::create_dir_all(deployment.folder.join("sql")).unwrap();
    for file in api.values().filter_map(|entry| entry["sql"].as_str()) {
        let named = format!("-- sql/{file}.sql");
        let text = blocks(&sql, "sql").into_iter().rfind(|block| block.starts_with(&named)).unwrap_or_else(|| panic!("the sql topic writes no {named}"));
        write(&format!("sql/{file}.sql"), &text);
    }
    write("tests.json", &blocks(&topic("test"), "json")[0]);
    assert_eq!(ran(deployment.command(&postgres_url_apart("tests")).arg("test")), (Some(0), "tests: 2 passed, 0 failed\n".to_string(), INTRODUCED.to_string()));
}

// The schema topic's trigger recipes, copied as written into one schema.json, do what the guide says under Electron's own routes:
// a status move not allowed is refused in the trigger's words, a computed column is filled and never taken, every new ticket and
// status move leaves an outbox row. Run by `electron test` on a database of its own.
#[test]
fn the_guides_trigger_recipes_hold_on_every_write() {
    let text = std::fs::read_to_string(PathBuf::from(PROJECT).join("docs").join("guide").join("schema.md")).unwrap();
    let (_, recipes) = text.split_once("\n## Triggers").expect("the schema topic has its triggers");
    let mut schema = json!({"table": {}, "sql": {}});
    for block in recipes.split("```json\n").skip(1).map(|block| block.split("```").next().unwrap()) {
        let recipe: Value = serde_json::from_str(block).unwrap();
        for key in ["table", "sql"] {
            schema[key].as_object_mut().unwrap().extend(recipe[key].as_object().unwrap().clone());
        }
    }
    assert_eq!(schema["sql"].as_object().unwrap().len(), 3);
    let deployment = Deployment::new("guide_triggers");
    std::fs::write(deployment.folder.join("schema.json"), schema.to_string()).unwrap();
    deployment.api_as_is(&json!({
        "GET /my/object-read/{table}": {"access": {"ticket": {}, "order_line": {}}},
        "POST /my/object-create/{table}": {"access": {"ticket": {"blocked_column": ["status"]}, "order_line": {}}},
        "PUT /my/object-update/{table}": {"access": {"ticket": {}, "order_line": {}}}
    }).to_string());
    let step = |call: &str, body: Value, status: u16, answer: Value| json!({"as": "ravi", "call": call, "body": body, "status": status, "answer": answer});
    let tests = json!({
        "user": {"ravi": {"role": 2}},
        "test": {
            "a ticket moves only as allowed": [
                {"as": "ravi", "call": "POST /my/object-create/ticket", "body": {"title": "Printer"}, "status": 200, "keep": {"ticket": "message.id"}},
                step("PUT /my/object-update/ticket", json!({"id": "{ticket}", "status": 3}), 409, json!({"message": "status 1 cannot become 3"})),
                step("PUT /my/object-update/ticket", json!({"id": "{ticket}", "status": 2}), 200, json!({"message": {"status": 2}})),
                step("PUT /my/object-update/ticket", json!({"id": "{ticket}", "title": "Printer, 2nd floor"}), 200, json!({"message": {"status": 2}})),
                step("PUT /my/object-update/ticket", json!({"id": "{ticket}", "status": 3}), 200, json!({"message": {"status": 3}})),
                step("PUT /my/object-update/ticket", json!({"id": "{ticket}", "status": 1}), 409, json!({"message": "status 3 cannot become 1"})),
                {"as": "admin", "call": "GET /admin/object-read/outbox", "query": {"column": "topic,payload", "order": "id"}, "status": 200, "answer": {"message": {"rows": [
                    {"topic": "ticket_new", "payload": {"id": "{ticket}", "status": 1}},
                    {"topic": "ticket_status", "payload": {"id": "{ticket}", "status": 2}},
                    {"topic": "ticket_status", "payload": {"id": "{ticket}", "status": 3}}
                ]}}}
            ],
            "a line's total is computed": [
                {"as": "ravi", "call": "POST /my/object-create/order_line", "body": {"quantity": 3, "unit_price": 2.5}, "status": 200, "answer": {"message": {"total": 7.5}}, "keep": {"line": "message.id"}},
                step("PUT /my/object-update/order_line", json!({"id": "{line}", "unit_price": 1.5}), 200, json!({"message": {"quantity": 3, "total": 4.5}})),
                step("POST /my/object-create/order_line", json!({"quantity": 1, "unit_price": 1, "total": 9}), 400, json!({"message": "'total' is not accepted"}))
            ]
        }
    });
    std::fs::write(deployment.folder.join("tests.json"), tests.to_string()).unwrap();
    let (code, out, error) = ran(deployment.command(&postgres_url_apart("tests")).arg("test"));
    assert_eq!((code, out.as_str(), error.as_str()), (Some(0), "tests: 2 passed, 0 failed\n", INTRODUCED));
}

// `electron new` makes a files-only project in a new folder: starts at once, tests pass, in layout,
// nothing secret printed; a non-empty folder is refused.
#[test]
fn electron_new_makes_a_project_that_starts_at_once() {
    let port = free_port();
    let place = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("new");
    let _ = std::fs::remove_dir_all(&place);
    std::fs::create_dir_all(&place).unwrap();
    let run = |folder: &std::path::Path, words: &[&str]| {
        ran(Command::new(env!("CARGO_BIN_EXE_electron")).current_dir(folder).env_clear().args(words))
    };
    let files = ".env, settings.json, schema.json, api.json, tests.json, AGENTS.md, .gitignore, Dockerfile, .dockerignore";
    // separate database: the new project's root password is its own
    let (code, out, error) = run(&place, &["new", "shop", "--postgres-url", &postgres_url_apart("new")]);
    assert_eq!((code, error.as_str()), (Some(0), INTRODUCED), "{out}");
    assert_eq!(out, format!("electron: made shop: {files}\nelectron: .env: config_postgres_url as given; config_token_secret_key and config_root_user_password generated, read them there\nelectron: next: cd shop, then electron schema-plan, then electron\n"));
    let folder = place.join("shop");
    let env = std::fs::read_to_string(folder.join(".env")).unwrap();
    for key in ["config_token_secret_key", "config_root_user_password"] {
        let value = env.lines().find_map(|line| line.strip_prefix(&format!("{key}="))).unwrap();
        assert!(value.len() >= 16 && !out.contains(value), "{key} is generated and never printed");
    }
    let mut server = spawn(Command::new(env!("CARGO_BIN_EXE_electron")).current_dir(&folder).env_clear(), port);
    wait_until_listening(port, &mut server);
    assert_eq!(request(port, "GET", "/health"), (200, r#"{"status":1,"message":"ok"}"#.to_string()));
    assert_eq!(request(port, "GET", "/").0, 200);
    drop(server);
    assert_eq!(run(&folder, &["test"]), (Some(0), "tests: 1 passed, 0 failed\n".to_string(), INTRODUCED.to_string()));
    assert_eq!(run(&folder, &["format", "--check"]).0, Some(0));
    let (code, _, error) = run(&place, &["new", "shop"]);
    assert_eq!((code, error), (Some(1), format!("{INTRODUCED}electron: 'shop' is not empty: a project is made in a new folder (or an empty one), so nothing there is overwritten\n")));
    // no URL: local database named after the folder, created first
    let (code, out, _) = run(&place, &["new", "My-Shop"]);
    assert!(code == Some(0) && out.contains("config_postgres_url is the local database 'my_shop'") && out.ends_with("electron: next: cd My-Shop, then createdb my_shop, then electron schema-plan, then electron\n"), "{out}");
    assert!(std::fs::read_to_string(place.join("My-Shop").join(".env")).unwrap().starts_with("config_postgres_url=postgresql://localhost/my_shop\n"));
    let (code, out, _) = run(&place, &["--json", "new", "other"]);
    assert_eq!((code, serde_json::from_str::<Value>(&out).unwrap()), (Some(0), json!({"ok": true, "folder": "other", "files": files.split(", ").collect::<Vec<_>>()})));
    let (code, _, error) = run(&place, &["new", "x", "--postgres-url"]);
    assert!(code == Some(1) && error.contains("'new' takes a new folder, then '--postgres-url <url>'"), "{error}");
}

// `message` keys name rules by the names the database holds: one naming no rule stops the start, listing the table's rules;
// a unique rule with a where is `<table>_<columns>_unique_<hash>`; a rule made in `sql` by its own name.
#[test]
fn a_rules_words_are_keyed_by_its_real_name() {
    let port = free_port();
    const CLEAN: &str = "DROP TABLE IF EXISTS electron_test_named";
    sql(CLEAN);
    let deployment = Deployment::new("message_named");
    let mut named = table(vec![json!("id"), column("created_by_id", "bigint", false, None), column("name", "text", true, None), json!("deactivated_at")]);
    named["unique"] = json!([{"column": ["created_by_id", "name"], "where": "deactivated_at IS NULL"}]);
    let files = |message: Value| {
        let mut files = schema(json!({"electron_test_named": named.clone()}));
        files["sql"] = json!({"short_name": "DO $$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'electron_test_named_short') THEN ALTER TABLE electron_test_named ADD CONSTRAINT electron_test_named_short CHECK (length(name) < 20); END IF; END $$"});
        files["message"] = message;
        files.to_string()
    };
    deployment.schema(&files(json!({"electron_test_named_name_old_unique": "stale", "electron_test_named_short": "a shorter name"})));
    let (code, said) = deployment.stops(&postgres_url());
    assert!(code == Some(1) && said.contains("'message' key 'electron_test_named_name_old_unique' names no rule, so its words are never answered") && !said.contains("'electron_test_named_short'"), "{said}");
    let real = said.split("the rules of table 'electron_test_named': ").nth(1).and_then(|rest| rest.split(' ').next()).unwrap_or_default().to_string();
    assert!(real.starts_with("electron_test_named_created_by_id_name_unique_") && real.len() == "electron_test_named_created_by_id_name_unique_".len() + 8, "{said}");
    let mut message = json!({"electron_test_named_short": "a shorter name"});
    message[real.as_str()] = json!("you have one so named");
    deployment.schema(&files(message));
    let _server = deployment.serve(port);
    let admin = root_token(port);
    let create = |body: Value| refused(port, "POST", "/admin/object-create/electron_test_named", Some(&admin), body);
    assert_eq!(call(port, "POST", "/admin/object-create/electron_test_named", Some(&admin), json!({"name": "a"})).0, 200);
    assert_eq!(create(json!({"name": "a"})), (409, "you have one so named".to_string()));
    assert_eq!(create(json!({"name": "a name far too long to keep"})), (400, "a shorter name".to_string()));

    sql(CLEAN);
}

// Copies of Electron's routes (`core`): staff reach part of the tables with no SQL. A stock clerk (role 3) reads and updates
// `product` alone and lists colleagues (staff, id and name only, by a copy of the admin's user read); a support agent (holding
// the copy's permission) reads `ticket` alone, with its maker's name; Electron's own routes stay the admins'.
#[test]
fn a_copy_of_an_electron_route_reaches_only_its_own_tables() {
    let port = free_port();
    // a database of its own: a server started on the shared one without route 1012 takes that permission from every user
    let url = postgres_url_apart("copy");
    const CLEAN: &str = "DROP TABLE IF EXISTS electron_test_product, electron_test_ticket";
    sql_on(&url, CLEAN);
    let deployment = Deployment::new("copy");
    deployment.schema(&schema(json!({
        "electron_test_product": {"column": ["id", column("name", "text", true, None), column("stock", "integer", true, Some("0"))]},
        "electron_test_ticket": {"column": ["id", "created_by_id", column("title", "text", true, None)]}
    })).to_string());
    let mut api: Value = api_unlogged();
    api["GET /stock/object-read/{table}"] = json!({"id": 1010, "core": "GET /admin/object-read/{table}", "role": [3], "user_check_mode": "postgres", "access": {}});
    api["GET /stock/user-read"] = json!({"id": 1013, "core": "GET /admin/user-read", "role": [3], "user_check_mode": "postgres", "access": {"users": {"allowed_column": ["id", "name", "password"]}}});
    deployment.api(&api.to_string());
    let (code, said) = deployment.stops(&url);
    assert!(code == Some(1) && said.contains("'GET /stock/object-read/{table}': 'access': {} reaches no table: a copy of one of Electron's routes names the tables it reaches") && said.contains("'GET /stock/user-read': 'access': table 'users' cannot allow 'password' (it is never read)"), "{said}");
    // colleagues: active staff alone, by the copy's where
    api["GET /stock/user-read"]["access"] = json!({"users": {"allowed_column": ["id", "name"], "where": [["role", "=", 3], ["deactivated_at", "is null"]]}});
    api["GET /stock/object-read/{table}"]["access"] = json!({"electron_test_product": {}});
    api["PUT /stock/object-update/{table}"] = json!({"id": 1011, "core": "PUT /admin/object-update/{table}", "role": [3], "user_check_mode": "postgres", "access": {"electron_test_product": {"blocked_column": ["name"]}}});
    api["GET /support/object-read/{table}"] = json!({"id": 1012, "core": "GET /admin/object-read/{table}", "is_permission": true, "user_check_mode": "postgres", "access": {"electron_test_ticket": {}, "users": {"allowed_column": ["id", "name"]}}});
    deployment.api(&api.to_string());
    let _server = deployment.serve_on(port, &url);
    let admin = root_token(port);
    let mark = mark("electron_test_copy");
    // staff are made by an admin, in a role of their own or holding the copy's permission
    let made = |name: &str, role: i64| {
        let username = format!("{mark}_{name}");
        let (code, row) = call(port, "POST", "/admin/user-create", Some(&admin), json!({"username": username, "password": "password-1", "role": role}));
        assert_eq!(code, 200, "{row}");
        let token = call(port, "POST", "/login", None, json!({"username": username, "password": "password-1", "role": role})).1["message"]["access_token"].as_str().unwrap().to_string();
        (token, row["message"]["id"].as_i64().unwrap())
    };
    let ((clerk, clerk_id), (agent, agent_id)) = (made("clerk", 3), made("agent", 2));
    assert_eq!(call(port, "PUT", "/admin/user-permission-update", Some(&admin), json!({"id": agent_id, "permissions": [1012]})).0, 200);
    let product = sql_on(&url, "INSERT INTO electron_test_product (name, stock) VALUES ('bolt', 5) RETURNING id")[0].parse::<i64>().unwrap();
    sql_on(&url, "INSERT INTO electron_test_ticket (created_by_id, title) VALUES (1, 'broken')");
    let rows = |token: &str, path: &str| {
        let (code, answer) = call(port, "GET", path, Some(token), Value::Null);
        assert_eq!(code, 200, "{path}: {answer}");
        answer["message"]["rows"].clone()
    };
    assert_eq!(rows(&clerk, "/stock/object-read/electron_test_product?column=name,stock"), json!([{"name": "bolt", "stock": 5}]));
    assert_eq!(refused(port, "GET", "/stock/object-read/electron_test_ticket", Some(&clerk), Value::Null), (400, "table 'electron_test_ticket' cannot be read".to_string()));
    let (code, changed) = call(port, "PUT", "/stock/object-update/electron_test_product", Some(&clerk), json!({"id": product, "stock": 7}));
    // a copy's write answers the key and what the copy takes, never what the copied route's tier would read (`name`)
    assert_eq!((code, &changed["message"]), (200, &json!({"id": product, "stock": 7})), "{changed}");
    assert_eq!(refused(port, "PUT", "/stock/object-update/electron_test_product", Some(&clerk), json!({"id": product, "name": "nut"})), (400, "'name' is not accepted".to_string()));
    // the copy is not the route it copies: Electron's stays the admins'
    assert_eq!(refused(port, "GET", "/admin/object-read/electron_test_product", Some(&clerk), Value::Null).0, 403);
    assert_eq!(rows(&agent, "/support/object-read/electron_test_ticket?column=title"), json!([{"title": "broken"}]));
    let maker = with_query("/support/object-read/electron_test_ticket", &[("column", "title"), ("relation", r#"[{"table":"users","from":"created_by_id","to":"id","take":"row"}]"#)]);
    assert_eq!(rows(&agent, &maker), json!([{"title": "broken", "users": {"id": 1, "name": null}}]));
    // the clerk lists staff by id and name; nothing else of a user is asked for, and the agent (role 2) is no colleague
    let colleagues = rows(&clerk, "/stock/user-read");
    assert!(colleagues.as_array().unwrap().iter().all(|row| row.as_object().unwrap().keys().eq(["id", "name"])) && colleagues.as_array().unwrap().iter().any(|row| row["id"] == json!(clerk_id)) && !colleagues.as_array().unwrap().iter().any(|row| row["id"] == json!(agent_id)), "{colleagues}");
    assert_eq!(refused(port, "GET", "/stock/user-read?column=username", Some(&clerk), Value::Null), (400, "column 'username' cannot be read".to_string()));
    assert_eq!(refused(port, "GET", "/stock/user-read", Some(&agent), Value::Null).0, 403);
    assert_eq!(refused(port, "GET", "/admin/user-read", Some(&clerk), Value::Null).0, 403);
    assert_eq!(refused(port, "GET", "/support/object-read/electron_test_product", Some(&agent), Value::Null), (400, "table 'electron_test_product' cannot be read".to_string()));
    assert_eq!(refused(port, "GET", "/stock/object-read/electron_test_product", Some(&agent), Value::Null).0, 403);
    assert_eq!(refused(port, "GET", "/support/object-read/electron_test_ticket", Some(&clerk), Value::Null).0, 403);
    let document: Value = serde_json::from_str(&request(port, "GET", "/openapi.json").1).expect("the API list is JSON");
    assert_eq!(document["paths"]["/stock/object-read/{table}"]["get"]["x-core"], json!("GET /admin/object-read/{table}"));
    // a role taken away stops an /admin copy at the next call, its token still valid
    sql_on(&url, &format!("UPDATE users SET role = 2 WHERE id = {clerk_id}"));
    assert_eq!(refused(port, "PUT", "/stock/object-update/electron_test_product", Some(&clerk), json!({"id": product, "stock": 8})), (403, "role not allowed".to_string()));

    sql_on(&url, CLEAN);
    sql_on(&url, &users_delete(&format!("id IN ({clerk_id}, {agent_id})")));
}

// `parent` in schema.json: the column holds the parent's key, an unknown key is refused, and the row
// is removed with its parent.
#[test]
fn a_row_goes_with_its_parent() {
    let port = free_port();
    const POST: &str = "electron_test_parent_post";
    const NOTE: &str = "electron_test_parent_note";
    let tie = format!("{NOTE}_post_id_parent");
    sql(&format!("DROP TABLE IF EXISTS {NOTE}, {POST}"));
    let key = json!("id");
    let post = table(vec![key.clone(), column("title", "text", true, None)]);
    let mut note = table(vec![key, column("post_id", "bigint", true, None), column("text", "text", true, None)]);
    note["parent"] = json!([{"column": "post_id", "table": POST}]);
    let deployment = Deployment::new("parent");
    // the admin's object routes reach both tables unless closed: nothing to write
    let reach = || deployment.access(ACCESS_EMPTY);
    // deleting a parent looks children up by the column: no index on it stops startup
    deployment.schema(&schema(json!({POST: post, NOTE: note})).to_string());
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains(&format!("table '{NOTE}' parent column 'post_id' needs a btree index that starts with it")), "got: {message}");
    note["index"] = json!([{"method": "btree", "on": "post_id, id"}]);
    deployment.schema(&schema(json!({POST: post, NOTE: note})).to_string());
    reach();
    {
        let _server = deployment.serve(port);
        let admin = root_token(port);
        let create = |table: &str, row: Value| call(port, "POST", &format!("/admin/object-create/{table}"), Some(&admin), row);
        let made = create(POST, json!({"title": "one"}));
        let first = made.1["message"]["id"].as_i64().unwrap_or_else(|| panic!("the post's id: {made:?}"));
        let second = create(POST, json!({"title": "two"})).1["message"]["id"].as_i64().unwrap();
        for (parent, text) in [(first, "a"), (first, "b"), (second, "c")] {
            assert_eq!(create(NOTE, json!({"post_id": parent, "text": text})).0, 200);
        }
        // unknown parent refused, naming the tie
        assert_eq!(refused(port, "POST", &format!("/admin/object-create/{NOTE}"), Some(&admin), json!({"post_id": 999999999, "text": "x"})), (400, format!("no such parent row: {tie}")));
        // post removed with its notes; the other post keeps its own
        assert_eq!(call(port, "DELETE", &format!("/admin/object-delete/{POST}?id={first}"), Some(&admin), Value::Null).1["message"], json!({"deleted": 1}));
        assert_eq!(sql(&format!("SELECT string_agg(text, ',') FROM {NOTE}")), ["c"]);
    }
    // no longer written: the tie is dropped at next start; rows stay
    note.as_object_mut().unwrap().remove("parent");
    deployment.schema(&schema(json!({POST: post, NOTE: note})).to_string());
    reach();
    deployment.starts(port);
    assert_eq!(sql(&format!("SELECT count(*) FROM pg_constraint WHERE conname = '{tie}'")), ["0"]);
    sql(&format!("DROP TABLE {NOTE}, {POST}"));
}

// A foreign key with Electron's parent-tie name but not made by Electron (no Electron comment): the
// start stops before applying anything, naming it.
#[test]
fn a_foreign_key_electron_did_not_make_stops_startup() {
    const POST: &str = "electron_test_foreign_post";
    const NOTE: &str = "electron_test_foreign_note";
    let tie = format!("{NOTE}_post_id_parent");
    sql(&format!("DROP TABLE IF EXISTS {NOTE}, {POST}"));
    sql(&format!("CREATE TABLE {POST} (id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, title text NOT NULL)"));
    sql(&format!("CREATE TABLE {NOTE} (id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, post_id bigint NOT NULL, CONSTRAINT {tie} FOREIGN KEY (post_id) REFERENCES {POST} (id))"));
    let key = json!("id");
    let post = table(vec![key.clone(), column("title", "text", true, None)]);
    // the schema also adds a column and an index, which a stopped start must not apply
    let mut note = table(vec![key, column("post_id", "bigint", true, None), column("text", "text", false, None)]);
    note["index"] = json!([{"method": "btree", "on": "post_id, id"}]);
    note["parent"] = json!([{"column": "post_id", "table": POST}]);
    let deployment = Deployment::new("foreign");
    deployment.schema(&schema(json!({POST: post, NOTE: note})).to_string());
    let (code, message) = deployment.stops(&postgres_url());
    assert_eq!(code, Some(1));
    assert!(message.contains(&format!("electron: table '{NOTE}' foreign key '{tie}' was not made by Electron, and it has the name Electron gives the parent of column 'post_id': rename it or drop it")), "got: {message}");
    assert_eq!(sql(&format!("SELECT count(*) FROM information_schema.columns WHERE table_name = '{NOTE}' AND column_name = 'text'")), ["0"]);
    assert_eq!(sql(&format!("SELECT count(*) FROM pg_indexes WHERE tablename = '{NOTE}' AND indexname LIKE '%btree'")), ["0"]);
    // renamed, it is another service's and left alone; Electron adds its own beside it
    sql(&format!("ALTER TABLE {NOTE} RENAME CONSTRAINT {tie} TO {NOTE}_other"));
    let run = deployment.command(&postgres_url()).arg("schema-plan").output().expect("the server binary starts");
    let out = String::from_utf8_lossy(&run.stdout).to_string();
    assert!(run.status.code() == Some(0) && out.contains(&format!("ADD CONSTRAINT \"{tie}\" FOREIGN KEY")), "{out}");
    sql(&format!("DROP TABLE {NOTE}, {POST}"));
}

// A limit of settings.json: left out, not said; another, the server uses it and says so at start.
#[test]
fn a_limit_set_in_the_settings_is_what_the_server_runs_with() {
    let port = free_port();
    let mut deployment = Deployment::new("limit");
    deployment.schema(SCHEMA_EMPTY);
    let said = |deployment: &Deployment| {
        let run = deployment.command(&postgres_url()).arg("schema-plan").output().expect("the server binary starts");
        assert_eq!(run.status.code(), Some(0), "{}", String::from_utf8_lossy(&run.stderr));
        String::from_utf8_lossy(&run.stdout).lines().filter(|line| line.contains("; default ")).map(str::to_string).collect::<Vec<_>>()
    };
    assert_eq!(said(&deployment), Vec::<String>::new());
    deployment.setting = vec![("limit.read_limit_default", json!(2)), ("limit.read_limit_max", json!(3))];
    assert_eq!(said(&deployment), ["electron: limit.read_limit_default=2 (rows; default 100)", "electron: limit.read_limit_max=3 (rows; default 1000)"]);

    let _server = deployment.serve(port);
    let admin = root_token(port);
    let mark = format!("electron_test_limit_{}", std::process::id());
    for _ in 0..4 {
        sql(&format!("INSERT INTO test (title, code, slug, status, type, rating) VALUES ('{mark}', gen_random_uuid()::text, gen_random_uuid()::text, 1, 1, 1)"));
    }
    let marked = format!(r#"[["title","=","{mark}"]]"#);
    let read = |limit: Option<&str>| {
        let pairs: Vec<(&str, &str)> = [("filter", marked.as_str())].into_iter().chain(limit.map(|limit| ("limit", limit))).collect();
        call(port, "GET", &with_query("/admin/object-read/test", &pairs), Some(&admin), Value::Null)
    };
    // no limit: the set default, with a next-page cursor
    let (code, page) = read(None);
    assert!(code == 200 && page["message"]["rows"].as_array().is_some_and(|rows| rows.len() == 2) && page["message"]["after"].is_string(), "{page}");
    // the set max is allowed; one more is refused naming it
    assert_eq!(read(Some("3")).1["message"]["rows"].as_array().map(Vec::len), Some(3));
    assert_eq!(read(Some("4")), (400, json!({"status": 0, "message": "limit is a number from 1 to 3"})));
    // group takes the same limits; the API list shows the set default
    assert_eq!(refused(port, "GET", "/admin/object-group/test?group=status&limit=4", Some(&admin), Value::Null), (400, "limit is a number from 1 to 3".to_string()));
    let (_, list) = call(port, "GET", "/openapi.json", None, Value::Null);
    let shown = list["paths"]["/admin/object-read/{table}"]["get"]["parameters"].as_array().unwrap().iter().find(|parameter| parameter["name"] == "limit").unwrap()["schema"]["default"].clone();
    assert_eq!(shown, 2);
    sql(&format!("DELETE FROM test WHERE title = '{mark}'"));
}

// Wrong settings stop the start, all said at once: out of range or not whole, unknown, missing, a read
// default above its max, a setting in .env.
#[test]
fn a_setting_written_wrongly_stops_startup() {
    let mut deployment = Deployment::new("setting_wrong");
    deployment.schema(&schema_plain("electron_test_setting_wrong"));
    deployment.setting = vec![("limit.read_limit_max", json!(0)), ("job.log_api_cleanup.retention_day", json!("forever")), ("server.request_timeout_sec", json!(10)), ("user.access_token_expire_sec", json!(3600))];
    deployment.secret = vec![("is_read_only", "true")];
    let (code, message) = deployment.stops(&postgres_url());
    assert_eq!(code, Some(1));
    for problem in [
        "electron: 'limit.read_limit_max' must be a whole number from 1 to 10000 (rows), got 0\n",
        "electron: 'job.log_api_cleanup.retention_day' must be a whole number from 1 to 3650 (days), got \"forever\"\n",
        "electron: settings.json: unknown key 'server.request_timeout_sec': server holds Electron's is_behind_proxy,",
        "electron: settings.json: 'user.access_token_expire_sec' says nothing (Electron's default, 3600): leave it out, a missing key holds Electron's default ('electron format' does it)\n",
    ] {
        assert!(message.contains(problem), "got: {message}");
    }
    // with no .env, only the environment's config_ and app_ keys are read: a setting there is not
    assert!(!message.contains("unknown key 'is_read_only'") && !message.contains(".env"), "the environment is read only for config_ and app_ keys: {message}");
    deployment.secret = Vec::new();
    deployment.setting = vec![("limit.read_limit_default", json!(50)), ("limit.read_limit_max", json!(20))];
    assert_eq!(deployment.stops(&postgres_url()), (Some(1), "electron: 'limit.read_limit_default' (50) must not be more than 'limit.read_limit_max' (20)\n".to_string()));
    // a zone Postgres does not know stops after it connects, before anything is applied
    deployment.setting = vec![("server.timezone", json!("Mars/Base"))];
    assert!(deployment.stops(&postgres_url()).1.contains("electron: 'server.timezone' must be a time zone Postgres names"));
    // schema-plan checks it too
    let plan = deployment.command(&postgres_url()).arg("schema-plan").output().expect("the server binary starts");
    assert!(plan.status.code() == Some(1) && String::from_utf8_lossy(&plan.stderr).contains("'server.timezone' must be a time zone Postgres names"));
    // an offset Postgres would read with the sign inverted (UTC-5) is refused
    deployment.setting = vec![("server.timezone", json!("UTC+5"))];
    assert!(deployment.stops(&postgres_url()).1.contains("never an offset such as UTC+5, got 'UTC+5'"));
    assert_eq!(sql("SELECT to_regclass('electron_test_setting_wrong')::text IS NULL"), ["t"]);
}

// Electron writes a read's JSON from Postgres's bytes. For every column datatype, with the hardest
// values, it must equal Postgres's own `row_to_json` (UTC): same values, same number digits.
#[test]
fn a_row_is_written_as_postgres_would_write_it() {
    let port = free_port();
    const TABLE: &str = "electron_test_types";
    let columns = [("t", "text"), ("s", "smallint"), ("i", "integer"), ("b", "bigint"), ("n", "numeric"), ("d", "double precision"), ("f", "boolean"), ("dt", "date"), ("ts", "timestamptz"), ("j", "jsonb"), ("u", "uuid"), ("ta", "text[]"), ("ia", "integer[]"), ("ba", "bigint[]")];
    let deployment = Deployment::new("types");
    let mut all = vec![column("id", "bigint", true, None)];
    all.extend(columns.iter().map(|(name, datatype)| column(name, datatype, false, None)));
    deployment.schema(&schema(json!({TABLE: {"column": all, "primary_key": ["id"]}})).to_string());
    let mut access: Value = serde_json::from_str(ACCESS_EMPTY).unwrap();
    access["GET /public/object-read/{table}"] = json!({TABLE: {}});
    deployment.access(&access.to_string());
    let mut api: Value = api_unlogged();
    api["GET /public/object-read/{table}"]["rate_limit"] = Value::Null;
    deployment.api(&api.to_string());
    let _server = deployment.serve(port);

    let rows = [
        r#"'plain', 1, 1, 1, 1.50, 1.5, true, '2026-12-04', '2026-12-04 10:05:09.5+00', '{"a": [1, {"b": null}], "é": "x"}', 'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11', '{a,b}', '{1,2}', '{1,2}'"#,
        r#"E'quote " slash \\ line\nbreak\ttab \x01 control, é and 😀', -32768, -2147483648, -9223372036854775808, -0.000123, 1e20, false, '0001-01-01', '1999-12-31 23:59:59.999999+00', '[]', '00000000-0000-0000-0000-000000000000', '{}', '{}', '{}'"#,
        "NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL",
        r#"'', 32767, 2147483647, 9223372036854775807, 12345678901234567890.123456789000, 'NaN', NULL, 'infinity', 'infinity', '"just text"', NULL, '{NULL,"x y","q\"uote",""}', '{NULL,-5}', '{9223372036854775807,NULL}'"#,
        r#"'n', 0, 0, 0, 1000000, '-Infinity', NULL, '-infinity', '-infinity', 'null', NULL, '{{a,b},{c,d}}', '{{1,2},{3,4}}', NULL"#,
        r#"'n', NULL, NULL, NULL, 0.0001, 0.1, NULL, '1900-02-28', '1900-01-01 00:00:00+00', '12.50', NULL, NULL, NULL, NULL"#,
        r#"'n', NULL, NULL, NULL, -99999999.9999, -0.0, NULL, '2024-02-29', '2026-12-04 10:05:09.00012+05:30', 'true', NULL, NULL, NULL, NULL"#,
        r#"'n', NULL, NULL, NULL, 0.0000000001, 123456.789, NULL, '9999-12-31', '2026-12-04 23:59:59+00', '{"deep": {"er": [[], {}]}}', NULL, NULL, NULL, NULL"#,
        r#"'n', NULL, NULL, NULL, 123456789012345678901234567890, 5e-324, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL"#,
        r#"'n', NULL, NULL, NULL, 'NaN', 1.7976931348623157e308, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL"#,
        r#"'n', NULL, NULL, NULL, 0, 0, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL"#,
        r#"'n', NULL, NULL, NULL, 100, 100, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL"#,
        r#"'n', NULL, NULL, NULL, 0.50, 3, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL"#,
        r#"'n', NULL, NULL, NULL, 10000.0001, 1e-7, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL"#,
        r#"'n', NULL, NULL, NULL, NULL, NULL, NULL, '0044-03-15 BC', '0001-12-31 23:00:00.5 BC', NULL, NULL, NULL, NULL, NULL"#,
    ];
    let names: Vec<&str> = columns.iter().map(|(name, _)| *name).collect();
    // a run that failed midway leaves its rows
    sql(&format!("DELETE FROM {TABLE}"));
    for (position, row) in rows.iter().enumerate() {
        sql(&format!("INSERT INTO {TABLE} (id, {}) VALUES ({}, {row})", names.join(", "), position + 1));
    }
    let by_postgres = sql(&format!("SET TimeZone = 'UTC'; SELECT row_to_json(x)::text FROM (SELECT id, {} FROM {TABLE} ORDER BY id) x", names.join(", ")));
    let numbers = sql(&format!("SELECT coalesce(n::text, 'null') FROM {TABLE} ORDER BY id"));
    let (code, text) = send(port, "GET", &with_query(&format!("/public/object-read/{TABLE}"), &[("order", "id")]), &[], "");
    assert_eq!(code, 200, "{text}");
    let answer: Value = serde_json::from_str(&text).unwrap();
    let by_electron = answer["message"]["rows"].as_array().unwrap();
    assert_eq!(by_electron.len(), rows.len());
    for (position, (ours, theirs)) in by_electron.iter().zip(&by_postgres).enumerate() {
        let theirs: Value = serde_json::from_str(theirs).unwrap();
        assert_eq!(ours, &theirs, "row {}", position + 1);
        // keys in the order asked, as Postgres writes them
        assert_eq!(ours.as_object().unwrap().keys().collect::<Vec<_>>(), theirs.as_object().unwrap().keys().collect::<Vec<_>>());
    }
    // numbers keep every digit as Postgres shows them, not rounded
    for (position, number) in numbers.iter().enumerate() {
        let written = if number == "NaN" { "\"n\":\"NaN\"".to_string() } else { format!("\"n\":{number}") };
        assert!(text.contains(&format!("{{\"id\":{},\"t\":", position + 1)) && text.contains(&written), "row {}: {written} is not in {text}", position + 1);
    }

    sql(&format!("DROP TABLE {TABLE}"));
}

// A read pages by the whole primary key: rows tied on the order's columns are never skipped or repeated across pages, on a
// composite key too. An `after` belongs to its list. A page ends early at `limit.read_answer_mb`, with `after`. Postgres reads
// "now" in a route's where on a time column, in a read and an export alike. No min or max of a boolean (400, not a fault).
#[test]
fn a_read_pages_by_the_whole_key_and_ends_a_page_at_its_bytes() {
    let port = free_port();
    const TABLE: &str = "electron_test_pair";
    let mut deployment = Deployment::new("pair");
    let columns = vec![column("a", "bigint", true, None), column("b", "bigint", true, None), column("flag", "boolean", false, None), column("body", "text", false, None), column("at", "timestamptz", true, Some("now()"))];
    deployment.schema(&json!({"table": {TABLE: {"column": columns, "primary_key": ["a", "b"]}}}).to_string());
    let mut access: Value = serde_json::from_str(ACCESS_EMPTY).unwrap();
    access["GET /public/object-read/{table}"] = json!({TABLE: {"where": [["at", "<=", "now"]]}});
    deployment.access(&access.to_string());
    let mut api: Value = api_unlogged();
    for route in ["GET /public/object-read/{table}", "GET /public/object-group/{table}", "GET /public/object-export/{table}"] {
        api[route]["rate_limit"] = Value::Null;
    }
    deployment.api(&api.to_string());
    deployment.setting = vec![("limit.read_answer_mb", json!(1))];
    let _server = deployment.serve(port);
    sql(&format!("DELETE FROM {TABLE}"));
    // two values of `a`, six rows each: every page edge falls inside a tie; one row later than now, outside the where
    sql(&format!("INSERT INTO {TABLE} (a, b, flag) SELECT a, b, b % 2 = 0 FROM generate_series(1, 2) a, generate_series(1, 6) b; INSERT INTO {TABLE} (a, b, at) VALUES (3, 1, now() + interval '1 day')"));
    let read = |pairs: &[(&str, &str)]| {
        let (code, text) = send(port, "GET", &with_query(&format!("/public/object-read/{TABLE}"), pairs), &[], "");
        (code, serde_json::from_str::<Value>(&text).unwrap()["message"].clone())
    };
    for order in ["a", "a desc", "flag, a", "b desc"] {
        let (mut seen, mut after) = (Vec::new(), None::<String>);
        loop {
            let mut pairs = vec![("order", order), ("limit", "5"), ("column", "a,b")];
            if let Some(after) = &after {
                pairs.push(("after", after));
            }
            let (code, page) = read(&pairs);
            assert_eq!(code, 200, "{page}");
            seen.extend(page["rows"].as_array().unwrap().iter().map(|row| (row["a"].as_i64().unwrap(), row["b"].as_i64().unwrap())));
            match page["after"].as_str() {
                Some(next) => after = Some(next.to_string()),
                None => break,
            }
        }
        let mut sorted = seen.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!((seen.len(), sorted.len()), (12, 12), "{order}: {seen:?}");
    }
    // an `after` of another order with as many values is refused, not answered as a wrong page
    let first = read(&[("order", "a"), ("limit", "5")]).1;
    let lost = (400, json!("after does not belong to this list: start from the first page"));
    assert_eq!(read(&[("order", "b"), ("limit", "5"), ("after", first["after"].as_str().unwrap())]), lost);
    assert_eq!(read(&[("order", "a"), ("limit", "5"), ("filter", r#"[["flag","=",true]]"#), ("after", first["after"].as_str().unwrap())]), lost);
    // the export keeps the where: "now" read by Postgres
    let (code, file) = send(port, "GET", &with_query(&format!("/public/object-export/{TABLE}"), &[("column", "a,b")]), &[], "");
    assert_eq!((code, file.lines().count()), (200, 13), "{file}");
    // a boolean has no min or max in Postgres: refused as the caller's mistake
    let (code, said) = send(port, "GET", &with_query(&format!("/public/object-group/{TABLE}"), &[("group", "a"), ("max", "flag")]), &[], "");
    assert!(code == 400 && said.contains("'max' cannot be taken of 'flag', a boolean column"), "{said}");
    // wide rows: the page ends past 1 MB with `after`, the next takes the rest
    sql(&format!("UPDATE {TABLE} SET body = repeat('x', 300000) WHERE a = 1"));
    let wide = [("filter", r#"[["a","=",1]]"#), ("order", "b"), ("limit", "10"), ("column", "b,body")];
    let (code, page) = read(&wide);
    assert_eq!((code, page["rows"].as_array().unwrap().len()), (200, 4));
    let (code, rest) = read(&[&wide[..], &[("after", page["after"].as_str().unwrap())]].concat());
    assert_eq!((code, rest["rows"].as_array().unwrap().iter().map(|row| row["b"].as_i64().unwrap()).collect::<Vec<_>>(), rest["after"].clone()), (200, vec![5, 6], Value::Null));

    sql(&format!("DROP TABLE {TABLE}"));
}

// server.root_page: `/` answers a packed page (default `api`) or "ok" (null); the API page lists them (x-page); other values stop startup.
#[test]
fn the_root_address_serves_the_page_named_in_the_settings() {
    let port = free_port();
    let mut deployment = Deployment::new("root_page");
    deployment.schema(SCHEMA_EMPTY);
    deployment.api(&api_unlogged().to_string());
    deployment.root_page = json!("nothing");
    assert!(deployment.stops(&postgres_url()).1.contains("'server.root_page' must be null or a page (api, monitor); got 'nothing'"));
    // null: `/` only says it is up
    deployment.root_page = Value::Null;
    {
        let _server = deployment.serve(port);
        assert_eq!(request(port, "GET", "/"), (200, r#"{"status":1,"message":"ok"}"#.to_string()));
    }
    // left out: the API page, Electron's default
    deployment.root_page = json!("api");
    let port = free_port();
    let _server = deployment.serve(port);
    let head = head_of(port, "/", &[]).to_lowercase();
    assert!(head.starts_with("http/1.1 200") && head.contains("content-type: text/html") && head.contains("content-security-policy"), "{head}");
    let (code, page) = request(port, "GET", "/");
    assert!(code == 200 && page == request(port, "GET", "/page/api").1 && page.contains("pagesMenu"));
    let (_, list) = call(port, "GET", "/openapi.json", None, Value::Null);
    assert_eq!(list["x-page"], json!(["api", "monitor", "pgweb"]));
}

// Project routes in SQL: an api.json entry that is not Electron's, its statement a file in `sql`.
// Checked by its entry like every route; takes what `input` names (path, query, body, or a file as
// body); knows the caller; answers the statement's rows.
#[test]
fn a_project_adds_its_own_routes() {
    let port = free_port();
    let mut deployment = Deployment::new("routes");
    deployment.schema(SCHEMA_EMPTY);
    // the deployer sets the largest file a route takes
    deployment.setting = vec![("limit.route_file_mb_max", json!(1))];
    let mark = mark("route");
    // a project's own entry: only keys that say something
    let entry = |id: u32, is_token: bool, more: Value| {
        let mut entry = if is_token { json!({"id": id, "is_unlogged": true}) } else { json!({"id": id, "is_public": true, "is_unlogged": true}) };
        entry.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        entry.as_object_mut().unwrap().retain(|_, value| value != &json!(false));
        entry
    };
    // `is_required` written only when true, `in` only where the route does not say it (a POST or PUT's query string, or a refusal)
    let taken = |datatype: &str, is_required: bool, place: &str| {
        let mut input = json!({"datatype": datatype});
        if is_required {
            input["is_required"] = json!(true);
        }
        if !place.is_empty() {
            input["in"] = json!(place);
        }
        input
    };
    let mut api: Value = api_unlogged();
    api["GET /test/count"] = entry(1000, true, json!({"sql": "test_count", "input": {"code": taken("text", false, ""), "type": taken("smallint", false, "")}, "is_one_row": true}));
    api["POST /test/add"] = entry(1001, true, json!({"sql": "test_add", "input": {"title": taken("text", true, ""), "code": taken("text", true, ""), "tags": taken("text[]", false, ""), "tags_int": taken("integer[]", false, ""), "metadata": taken("jsonb", false, "")}, "is_one_row": true}));
    api["GET /test/list"] = entry(1002, false, json!({"sql": "test_list", "input": {"code": taken("text", false, "")}, "is_one_row": false}));
    // a path value, a query-string list, a file body
    api["PUT /test/{id}/title"] = entry(1004, true, json!({"sql": "test_title", "input": {"id": taken("bigint", false, ""), "title": taken("text", true, ""), "suffix": taken("text", false, "query")}, "is_one_row": true}));
    api["GET /test/tagged/{code}"] = entry(1005, false, json!({"sql": "test_tagged", "input": {"code": taken("text", false, ""), "tags": taken("text[]", true, "")}, "is_one_row": false}));
    api["POST /test/{code}/file"] = entry(1006, true, json!({"sql": "test_file", "input": {"code": taken("text", false, ""), "title": taken("text", false, "query"), "file": taken("file", true, "")}, "is_one_row": true}));
    // a statement refusing in its own words, and one echoing what it was sent
    api["GET /test/refuse/{code}"] = entry(1010, false, json!({"sql": "test_refuse", "input": {"code": taken("integer", false, ""), "message": taken("text", false, "")}, "is_one_row": false}));
    api["POST /test/echo"] = entry(1011, false, json!({"sql": "test_echo", "input": {"amount": taken("numeric", false, ""), "rate": taken("numeric", false, "query"), "detail": taken("jsonb", false, ""), "day": taken("date", false, ""), "flag": taken("boolean", false, "query"), "count": taken("bigint", false, "")}, "is_one_row": true}));
    // a JSON body over 2 MB, taken by `body_mb`
    api["POST /test/big"] = entry(1012, false, json!({"body_mb": 5, "sql": "test_big", "input": {"note": taken("text", true, "")}, "is_one_row": true}));
    deployment.api(&api.to_string());
    let write = |name: &str, text: &str| {
        std::fs::create_dir_all(deployment.folder.join("sql")).unwrap();
        std::fs::write(deployment.folder.join("sql").join(name), text).unwrap();
    };
    // no row has this code: a statement's refusal is decided once, whatever its rows
    write("test_refuse.sql", "SELECT title FROM test WHERE code = 'electron-test-no-row-has-this'\n  AND (SELECT CASE WHEN :code = 0 THEN true ELSE electron_refuse(:code, :message) END)");
    write("test_echo.sql", "SELECT :amount AS amount, :rate AS rate, :detail AS detail, :day AS day, :flag AS flag, :count AS count");
    write("test_big.sql", "SELECT octet_length(:note) AS bytes");
    write("test_add.sql", "INSERT INTO test (title, code, created_by_id, tags, tags_int, metadata) VALUES (:title, :code, :caller, :tags, :tags_int, :metadata) RETURNING id, title, created_by_id, tags, tags_int, metadata;");
    write("test_list.sql", "SELECT title -- the titles of a code\nFROM test WHERE code = :code ORDER BY id");
    write("test_title.sql", "UPDATE test SET title = :title || coalesce(:suffix, '') WHERE id = :id AND created_by_id = :caller RETURNING id, title");
    write("test_tagged.sql", "SELECT title FROM test WHERE code = :code AND tags && :tags ORDER BY id");
    write("test_file.sql", "INSERT INTO test (title, code, description, created_by_id) VALUES (coalesce(:title, 'file'), :code, convert_from(:file, 'UTF8'), :caller) RETURNING title, description, octet_length(:file) AS bytes");

    // a missing statement, and one Postgres rejects, stop the start, named
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains("'GET /test/count': 'sql/test_count.sql' cannot be read"), "got: {message}");
    write("test_count.sql", "SELECT count(*) AS total FROM test WHERE nothing = :code");
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains(r#"'sql/test_count.sql': column "nothing" does not exist"#), "got: {message}");
    // :caller needs a token: using it on a route without one stops the start; so does a path an
    // Electron route answers
    write("test_list.sql", "SELECT title FROM test WHERE code = :code AND created_by_id = :caller");
    write("test_count.sql", "SELECT 1 AS total");
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains("'GET /test/list': 'sql/test_list.sql' uses :caller or :role, which only a token gives: the route cannot be is_public"), "got: {message}");
    write("test_list.sql", "SELECT title -- the titles of a code\nFROM test WHERE code = :code ORDER BY id");
    let mut taken_path = api.clone();
    taken_path["GET /my/object-read/test"] = entry(1003, true, json!({"sql": "test_list", "input": {"code": taken("text", false, "")}, "is_one_row": false}));
    // also refused: one path written two ways (value named differently), an input with a key of its own,
    // and an `in` other than its route gives
    taken_path["GET /test/{key}/title"] = entry(1007, false, json!({"sql": "test_list", "input": {"key": taken("text", false, ""), "code": {"datatype": "text", "place": "query"}}, "is_one_row": false}));
    taken_path["DELETE /test/{key}/title"] = entry(1008, false, json!({"sql": "test_list", "input": {"key": taken("text", false, ""), "code": taken("text", false, "")}, "is_one_row": false}));
    taken_path["DELETE /test/placed/{key}"] = entry(1009, false, json!({"sql": "test_list", "input": {"key": taken("text", true, "query"), "code": taken("text", false, "body")}, "is_one_row": false}));
    deployment.api(&taken_path.to_string());
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains("'GET /my/object-read/test': Electron's route 'GET /my/object-read/{table}' answers this path"), "got: {message}");
    assert!(message.contains("'GET /test/{key}/title': input 'code' must be a name in lowercase letters, digits and _ (not caller or role, which Electron gives) with {\"datatype\": one of the datatypes of schema.json or \"file\"}, plus \"is_required\": true when it must be sent, and \"in\": \"query\" for a query-string value of a POST or PUT route"), "got: {message}");
    assert!(message.contains("'DELETE /test/placed/{key}': input 'key' is the path's '{key}': leave \"in\" out") && message.contains("'DELETE /test/placed/{key}': input 'code' is in the body, and only a POST or PUT route reads one"), "got: {message}");
    assert!(message.contains("'DELETE /test/{key}/title': its path is the path of 'PUT /test/{id}/title' with its values named differently"), "got: {message}");
    deployment.api(&api.to_string());
    write("test_count.sql", "SELECT count(*) AS total, :caller AS caller, :role AS role FROM test WHERE code = :code AND (:type IS NULL OR type = :type)");
    // an `.sql` file no route names stops the start, named; non-`.sql` files are ignored
    write("old.sql", "SELECT 1");
    write("notes.txt", "not a statement");
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains("electron: 'sql/old.sql' is used by no route or job: remove it, or name it in a route's 'sql' or 'check_sql' in api.json or a job's 'sql' in settings.json") && !message.contains("notes.txt"), "got: {message}");
    std::fs::remove_file(deployment.folder.join("sql").join("old.sql")).unwrap();

    let _server = deployment.serve(port);
    let username = format!("electron_test_{mark}");
    let (_, pair) = call(port, "POST", "/signup", None, json!({"username": username, "password": "password-1", "role": 2}));
    let token = pair["message"]["access_token"].as_str().expect("a token").to_string();
    let id = call(port, "GET", "/my/profile", Some(&token), Value::Null).1["message"]["id"].clone();

    // a write answers its row; :caller is the token's user
    let (code, added) = call(port, "POST", "/test/add", Some(&token), json!({"title": "one", "code": mark}));
    assert!(code == 200 && added["message"]["title"] == "one" && added["message"]["created_by_id"] == id, "{added}");
    // lists and JSON in a body reach the statement as such
    let (code, added) = call(port, "POST", "/test/add", Some(&token), json!({"title": "two", "code": mark, "tags": ["a", "b c", "say \"hi\", {x}"], "tags_int": [3, 4], "metadata": {"deep": ["x", 1]}}));
    assert_eq!((code, &added["message"]["tags"], &added["message"]["tags_int"], &added["message"]["metadata"]), (200, &json!(["a", "b c", "say \"hi\", {x}"]), &json!([3, 4]), &json!({"deep": ["x", 1]})), "{added}");
    let two = added["message"]["id"].as_i64().expect("the new row's id");
    assert_eq!(refused(port, "POST", "/test/add", Some(&token), json!({"title": "three", "code": mark, "tags": "a"})), (400, "'tags' must be a list".to_string()));
    assert_eq!(refused(port, "POST", "/test/add", Some(&token), json!({"title": "three", "code": mark, "tags": ["a", 1], "tags_int": [1, 3_000_000_000_i64]})), (400, "'tags' must be a list (text[]); 'tags_int' must be a list (integer[])".to_string()));
    // a read takes query-string values; unsent is null
    let (code, counted) = call(port, "GET", &format!("/test/count?code={mark}"), Some(&token), Value::Null);
    assert_eq!((code, counted["message"].clone()), (200, json!({"total": 2, "caller": id, "role": 2})));
    assert_eq!(call(port, "GET", &format!("/test/count?code={mark}&type=3"), Some(&token), Value::Null).1["message"]["total"], 0);
    assert_eq!(call(port, "GET", &format!("/test/list?code={mark}"), None, Value::Null).1["message"], json!([{"title": "one"}, {"title": "two"}]));
    assert_eq!(call(port, "GET", "/test/list?code=nothing-has-this", None, Value::Null).1["message"], json!([]));

    // path values from the path, others from where `input` says: a PUT takes query values beside body
    // ones, each only in its place
    assert_eq!(call(port, "PUT", &format!("/test/{two}/title?suffix=!"), Some(&token), json!({"title": "second"})).1["message"]["title"], "second!");
    assert_eq!(refused(port, "PUT", &format!("/test/{two}/title?title=x"), Some(&token), json!({"suffix": "!"})), (400, "'title' is not accepted; 'suffix' is not accepted; 'title' is required".to_string()));
    assert_eq!(call(port, "PUT", &format!("/test/{two}/title"), Some(&token), json!({"title": "second"})), (200, json!({"status": 1, "message": {"id": two, "title": "second"}})));
    assert_eq!(refused(port, "PUT", "/test/abc/title", Some(&token), json!({"title": "second"})), (400, "'id' must be a whole number".to_string()));
    assert_eq!(refused(port, "PUT", &format!("/test/{two}/title"), Some(&token), json!({"title": "x", "id": 5})), (400, "'id' is not accepted".to_string()));
    // a query-string list is a JSON list
    assert_eq!(call(port, "GET", &with_query(&format!("/test/tagged/{mark}"), &[("tags", r#"["b c","none"]"#)]), None, Value::Null).1["message"], json!([{"title": "second"}]));
    assert_eq!(refused(port, "GET", &with_query(&format!("/test/tagged/{mark}"), &[("tags", "{a}")]), None, Value::Null), (400, "'tags' must be a list".to_string()));
    // missing required values refused, each named
    assert_eq!(refused(port, "POST", "/test/add", Some(&token), json!({"code": null})), (400, "'title' is required; 'code' is required".to_string()));
    assert_eq!(refused(port, "GET", &format!("/test/tagged/{mark}"), None, Value::Null), (400, "'tags' is required".to_string()));
    // input read as Electron's routes read theirs, same words, all problems at once: unknown key, sent
    // twice, blank text, \u0000
    assert_eq!(refused(port, "POST", "/test/add", Some(&token), json!({"title": "  ", "other": 1})), (400, "'other' is not accepted; 'title' cannot be empty or only spaces; 'code' is required".to_string()));
    assert_eq!(refused(port, "POST", "/test/add", Some(&token), json!({"title": "a\u{0}", "code": mark})), (400, "the body has a character that cannot be stored (\\u0000)".to_string()));
    assert_eq!(refused(port, "POST", "/test/add", Some(&token), json!(["title"])), (400, "the body must be a JSON object".to_string()));
    assert_eq!(refused(port, "GET", &format!("/test/count?code={mark}&code=b&other=1"), Some(&token), Value::Null), (400, "'code' is sent twice; 'other' is not accepted".to_string()));

    // a file is the raw body whatever its type; other values go in the query string
    let bearer = format!("Bearer {token}");
    let upload = |path: &str, body: &str| {
        let (code, text) = send(port, "POST", path, &[("Content-Type", "text/plain"), ("Authorization", &bearer)], body);
        (code, serde_json::from_str::<Value>(&text).expect("a JSON answer")["message"].clone())
    };
    assert_eq!(upload(&format!("/test/{mark}/file?title=notes"), "line one\nline two"), (200, json!({"title": "notes", "description": "line one\nline two", "bytes": 17})));
    assert_eq!(upload(&format!("/test/{mark}/file"), "{\"title\": \"not read as JSON\"}").1["title"], "file");
    assert_eq!(upload(&format!("/test/{mark}/file"), ""), (400, json!("'file' is required")));
    assert_eq!(upload(&format!("/test/{mark}/file?other=1"), "x"), (400, json!("'other' is not accepted")));
    // over the constant refused; other routes keep the usual limit
    assert_eq!(upload(&format!("/test/{mark}/file"), &"x".repeat(1024 * 1024 + 1)), (413, json!("the body is larger than 1048576 bytes")));
    assert_eq!(upload(&format!("/test/{mark}/file"), &"x".repeat(1024 * 1024)).0, 200);
    // `body_mb` 5 takes a 3 MB JSON body; a route without it refuses one past 2 MB
    let note = "x".repeat(3 * 1024 * 1024);
    assert_eq!(call(port, "POST", "/test/big", None, json!({"note": note})), (200, json!({"status": 1, "message": {"bytes": 3 * 1024 * 1024}})));
    // just past the cap, as the file route's test above: a body far past it may be cut off under the answer
    assert_eq!(refused(port, "POST", "/test/echo", None, json!({"detail": "x".repeat(2 * 1024 * 1024)})), (413, "the body is larger than 2097152 bytes".to_string()));

    // entry checks and input checks apply
    assert_eq!(call(port, "GET", &format!("/test/count?code={mark}"), None, Value::Null).0, 401);
    assert_eq!(refused(port, "GET", "/test/count?other=1", Some(&token), Value::Null), (400, "'other' is not accepted".to_string()));
    // each value checked against its datatype before the statement runs, in code routes' words: wrong
    // kind, and right kind but out of the datatype
    assert_eq!(refused(port, "GET", "/test/count?type=abc", Some(&token), Value::Null), (400, "'type' must be a whole number".to_string()));
    assert_eq!(refused(port, "GET", "/test/count?type=40000", Some(&token), Value::Null), (400, "'type' must be a whole number (smallint)".to_string()));
    assert_eq!(refused(port, "POST", "/test/echo?flag=yes", None, json!({"amount": "1.5", "count": 1.5, "day": 20260131})), (400, "'amount' must be a number; 'day' must be text; 'flag' must be true or false; 'count' must be a whole number".to_string()));
    // a date is text; Postgres reads it, its words
    let (code, message) = refused(port, "POST", "/test/echo", None, json!({"day": "tomorrow week"}));
    assert!(code == 400 && message.contains("date"), "{message}");
    // what reaches Postgres is what the caller wrote: every digit, in body and query, and JSON as sent
    const LONG: &str = "12345678901234567890.123456789012345678901234567890";
    let (code, echoed) = send(port, "POST", &format!("/test/echo?rate={LONG}&flag=true"), &[("Content-Type", "application/json")], &format!(r#"{{"amount": {LONG}, "count": 9007199254740993, "day": "2026-01-31", "detail": {{"price": 1.10, "long": {LONG}}}}}"#));
    assert!(code == 200 && echoed.contains(&format!(r#""amount":{LONG},"rate":{LONG},"#)) && echoed.contains(r#""day":"2026-01-31","flag":true,"count":9007199254740993"#) && echoed.contains("1.10") && echoed.matches(LONG).count() == 3, "{echoed}");

    // `electron_refuse` picks a status and words: each of the four allowed statuses, rows or not; none
    // answers the rows
    assert_eq!(call(port, "GET", "/test/refuse/0", None, Value::Null), (200, json!({"status": 1, "message": []})));
    for (status, words) in [(400, "the dates are the wrong way round"), (403, "only its owner closes a task"), (404, "task not found"), (409, "50% of 'it' is taken; try $1 :other")] {
        assert_eq!(refused(port, "GET", &with_query(&format!("/test/refuse/{status}"), &[("message", words)]), None, Value::Null), (status, words.to_string()));
    }
    // any other status is the statement's bug, never its answer: 500, words withheld
    for (path, message) in [("/test/refuse/500", Some("forged")), ("/test/refuse/503", Some("forged")), ("/test/refuse/200", Some("forged")), ("/test/refuse/401", Some("forged")), ("/test/refuse/404", None)] {
        let pairs: Vec<(&str, &str)> = message.iter().map(|message| ("message", *message)).collect();
        assert_eq!(refused(port, "GET", &with_query(path, &pairs), None, Value::Null), (500, "something went wrong".to_string()), "{path}");
    }
    // listed with its inputs: place and required
    let (_, list) = call(port, "GET", "/openapi.json", None, Value::Null);
    assert_eq!(list["paths"]["/test/count"]["get"]["x-id"], 1000);
    assert_eq!(list["paths"]["/test/count"]["get"]["parameters"][1], json!({"name": "type", "in": "query", "required": false, "schema": {"type": "integer"}}));
    let body = &list["paths"]["/test/add"]["post"]["requestBody"]["content"]["application/json"]["schema"];
    assert_eq!((&body["properties"]["title"]["type"], &body["properties"]["tags"]["type"], &body["required"]), (&json!("string"), &json!("array"), &json!(["title", "code"])));
    let titled = &list["paths"]["/test/{id}/title"]["put"];
    assert_eq!((&titled["parameters"], &titled["requestBody"]["content"]["application/json"]["schema"]["required"]), (&json!([{"name": "id", "in": "path", "required": true, "schema": {"type": "integer"}}, {"name": "suffix", "in": "query", "required": false, "schema": {"type": "string"}}]), &json!(["title"])));
    let filed = &list["paths"]["/test/{code}/file"]["post"];
    assert_eq!(filed["requestBody"], json!({"required": true, "content": {"application/octet-stream": {"schema": {"type": "string", "format": "binary"}}}}));
    assert_eq!(filed["parameters"], json!([{"name": "code", "in": "path", "required": true, "schema": {"type": "string"}}, {"name": "title", "in": "query", "required": false, "schema": {"type": "string"}}]));
    sql(&format!("DELETE FROM test WHERE code = '{mark}'"));
}

// Project pages in `static`: a file, or a folder with index.html, named as the page; opens at
// /page/<name>, listed, may be `/`. Every file is served at /static/<path>.
#[test]
fn a_project_serves_its_own_pages() {
    let port = free_port();
    let mut deployment = Deployment::new("pages");
    deployment.schema(SCHEMA_EMPTY);
    let write = |path: &str, text: &str| {
        let path = deployment.folder.join("static").join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write("hello.html", "<p>hello</p>");
    write("panel/index.html", r#"<script src="/static/panel/js/app.js"></script>"#);
    write("panel/js/app.js", "let panel = 1;");
    write("panel/css/panel.css", "body { margin: 0 }");
    write("data/city.csv", "id,name\n1,Pune\n");
    // /info sends settings.json's label (laid on Electron's) and public as written
    deployment.setting = vec![("label", json!({"test": {"type": {"1": "Bug"}}})), ("public", json!({"country": ["India", "Japan"], "title_max": 100}))];
    // a folder problem stops startup, named; the root page must exist
    write("api.html", "");
    assert!(deployment.stops(&postgres_url()).1.contains("'static/api.html': page 'api' is Electron's own, choose another name"));
    std::fs::remove_file(deployment.folder.join("static/api.html")).unwrap();
    deployment.root_page = json!("nothing");
    assert!(deployment.stops(&postgres_url()).1.contains("'server.root_page' must be null or a page (api, monitor, hello, panel); got 'nothing'"));

    deployment.root_page = json!("panel");
    let _server = deployment.serve(port);
    let index = request(port, "GET", "/page/panel");
    assert_eq!(index, (200, r#"<script src="/static/panel/js/app.js"></script>"#.to_string()));
    assert_eq!(request(port, "GET", "/"), index);
    assert_eq!(request(port, "GET", "/page/hello"), (200, "<p>hello</p>".to_string()));
    let said = call(port, "GET", "/info", None, Value::Null).1["message"].clone();
    assert!(said["public"] == json!({"country": ["India", "Japan"], "title_max": 100}) && said["label"]["test"]["type"]["1"] == "Bug" && said["label"]["users"]["role"]["1"] == "Admin" && said["version"].is_string() && said.get("meta").is_none(), "{said}");
    assert_eq!(request(port, "GET", "/static/panel/js/app.js"), (200, "let panel = 1;".to_string()));
    // any static file, page or not, under its path; Electron's pages too
    assert_eq!(request(port, "GET", "/static/data/city.csv"), (200, "id,name\n1,Pune\n".to_string()));
    assert_eq!(request(port, "GET", "/static/hello.html"), (200, "<p>hello</p>".to_string()));
    assert_eq!(request(port, "GET", "/static/panel/index.html"), index);
    assert_eq!(request(port, "GET", "/static/api.html"), request(port, "GET", "/page/api"));
    // content types by file; a page sends CSP and etag
    let head = |path: &str| head_of(port, path, &[]).to_lowercase();
    assert!(head("/static/panel/js/app.js").contains("content-type: text/javascript") && head("/static/panel/css/panel.css").contains("content-type: text/css") && head("/static/data/city.csv").contains("content-type: text/csv"));
    assert!(head("/page/panel").contains("content-security-policy") && head("/page/panel").contains("etag"));
    // missing, and outside the folder
    assert_eq!(request(port, "GET", "/static/panel/js/none.js").0, 404);
    assert_eq!(request(port, "GET", "/static/../schema.json").0, 404);
    assert_eq!(request(port, "GET", "/page/js").0, 404);
    let (_, list) = call(port, "GET", "/openapi.json", None, Value::Null);
    assert_eq!(list["x-page"], json!(["api", "monitor", "hello", "panel", "pgweb"]));
    assert_eq!(list["paths"]["/page/{name}"]["get"]["parameters"][0]["schema"]["enum"], json!(["api", "monitor", "hello", "panel", "pgweb"]));
}

// `mode=buffer`: only where the route's table entry has `buffer_rows`. Answers "buffered" at once;
// a worker writes rows together when that many wait or every few seconds, each with its creator; a
// row the table refuses is dropped alone; on stop, waiting rows are written first.
#[test]
fn rows_are_written_later_where_its_access_buffers_the_table() {
    let port = free_port();
    let deployment = Deployment::new("buffer");
    deployment.schema(SCHEMA_EMPTY);
    let mut access: Value = access_whole();
    // `test` buffered on the public and own create routes as these tests write them, and on the admin's here
    for route in ["POST /public/object-create/{table}", "POST /my/object-create/{table}"] {
        assert_eq!(access[route]["test"]["buffer_rows"], json!(100), "{route}");
    }
    access["POST /admin/object-create/{table}"] = json!({"test": {"buffer_rows": 100}});
    access["POST /my/object-create/{table}"] = json!({"test": {"buffer_rows": 3}});
    access["POST /public/object-create/{table}"] = json!({"test": {}});
    deployment.access(&access.to_string());
    let mut api: Value = api_unlogged();
    api["POST /my/object-create/{table}"]["rate_limit"] = Value::Null;
    // logged: a row refused at write time is a log line for its call
    api["POST /my/object-create/{table}"]["is_unlogged"] = Value::Null;
    deployment.api(&api.to_string());
    // refused on another route, or out of range
    for (route, rule, problem) in [
        ("PUT /my/object-update/{table}", json!({"test": {"buffer_rows": 3}}), "buffer_rows is only for a table under an object create route"),
        ("POST /my/object-create/{table}", json!({"test": {"buffer_rows": 0}}), "buffer_rows is a number from 1 to 10000"),
    ] {
        let mut wrong = access.clone();
        wrong[route] = rule;
        let other = Deployment::new("buffer_wrong");
        other.schema(SCHEMA_EMPTY);
        other.api(&api.to_string());
        other.access(&wrong.to_string());
        assert!(other.stops(&postgres_url()).1.contains(problem), "{problem}");
    }
    let mut server = deployment.serve(port);
    let mark = mark("electron_test_buffer");
    let (code, pair) = call(port, "POST", "/signup", None, json!({"username": mark, "password": "password-1", "role": 2}));
    assert_eq!(code, 200, "{pair}");
    let token = pair["message"]["access_token"].as_str().unwrap().to_string();
    let user_id = call(port, "GET", "/my/profile", Some(&token), Value::Null).1["message"]["id"].as_i64().unwrap();
    let written = || sql(&format!("SELECT count(*) FROM test WHERE title = '{mark}'"))[0].parse::<i64>().unwrap();
    let until = |rows: i64, sec: u64| {
        let start = std::time::Instant::now();
        while written() < rows && start.elapsed() < std::time::Duration::from_secs(sec) {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        written()
    };

    // rows checked on arrival; problems told to the caller
    assert_eq!(refused(port, "POST", "/my/object-create/test?mode=later", Some(&token), json!({"title": mark})), (400, "'mode' is now or buffer".to_string()));
    assert_eq!(refused(port, "POST", "/my/object-create/test?mode=buffer", Some(&token), json!({"title": mark, "nothing": 1})).0, 400);
    assert_eq!(refused(port, "POST", "/public/object-create/test?mode=buffer", None, json!({"title": mark})), (400, "table 'test' is not written later here: the route's access has no buffer_rows".to_string()));
    // a NOT NULL column without default (`title`), missing or null, is refused on arrival with the
    // immediate create's words: nothing is "buffered" then dropped
    let at_once = refused(port, "POST", "/my/object-create/test", Some(&token), json!({"description": mark}));
    assert_eq!(at_once, (400, "'title' cannot be null".to_string()));
    assert_eq!(refused(port, "POST", "/my/object-create/test?mode=buffer", Some(&token), json!({"description": mark})), at_once);
    assert_eq!(refused(port, "POST", "/my/object-create/test?mode=buffer", Some(&token), json!({"title": null, "description": mark})), at_once);
    assert_eq!(refused(port, "POST", "/my/object-create/test?mode=buffer", Some(&token), json!({"obj_list": [{"title": mark, "description": "a"}, {"title": null, "description": "b"}]})), at_once);
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(written(), 0);

    // the third row reaches buffer_rows: written together at once, each with its creator; the one the
    // table refuses (rating out of range) alone is dropped
    assert_eq!(call(port, "POST", "/my/object-create/test?mode=buffer", Some(&token), json!({"title": mark, "rating": 4})), (200, json!({"status": 1, "message": "buffered"})));
    assert_eq!(call(port, "POST", "/my/object-create/test?mode=buffer", Some(&token), json!({"title": mark, "rating": 99})).0, 200);
    assert_eq!(call(port, "POST", "/my/object-create/test?mode=buffer", Some(&token), json!({"title": mark, "rating": 5})).0, 200);
    assert_eq!(until(2, 3), 2);
    assert_eq!(sql(&format!("SELECT string_agg(rating::text || ' by ' || created_by_id, ', ' ORDER BY rating) FROM test WHERE title = '{mark}'")), [format!("4 by {user_id}, 5 by {user_id}")]);
    // the dropped row is a log line for its sender's call: the create route, POST, the code and words the call would have had,
    // no time or address of its own, the request id of one of the three buffered calls
    let refusal = format!("SELECT api_id || ' ' || method || ' ' || status_code || ' ' || response_time_ms || ' ' || (ip_address IS NULL) || ' ' || error || ' ' || (request_id IN (SELECT request_id FROM log_api WHERE created_by_id = {user_id} AND status_code = 200 AND api_id = 27)) FROM log_api WHERE created_by_id = {user_id} AND error LIKE 'buffer: %'");
    let start = std::time::Instant::now();
    while sql(&refusal).is_empty() && start.elapsed() < std::time::Duration::from_secs(15) {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    assert_eq!(sql(&refusal), ["27 2 400 0 true buffer: a row of 'test' was left out: check failed: test_rating_range true"]);
    // without `mode`, a create answers its row
    assert_eq!(call(port, "POST", "/my/object-create/test", Some(&token), json!({"title": mark})).1["message"]["title"], json!(mark));

    // the database refusing for its own state (here read-only, 25006, raised by a trigger while the hold names the row), not
    // for the row: the rows wait and are written once it takes them, never dropped
    let (held, hold) = (format!("{mark}_held"), format!("{mark}_hold"));
    sql(&format!("CREATE TABLE {hold} (title text); INSERT INTO {hold} VALUES ('{held}'); CREATE FUNCTION {hold}() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF EXISTS (SELECT 1 FROM {hold} WHERE title = NEW.title) THEN RAISE EXCEPTION 'read-only for now' USING ERRCODE = '25006'; END IF; RETURN NEW; END $$; CREATE TRIGGER {hold} BEFORE INSERT ON test FOR EACH ROW EXECUTE FUNCTION {hold}()"));
    let held_written = || sql(&format!("SELECT count(*) FROM test WHERE title = '{held}'"))[0].parse::<i64>().unwrap();
    for _ in 0..3 {
        assert_eq!(call(port, "POST", "/my/object-create/test?mode=buffer", Some(&token), json!({"title": held})).0, 200);
    }
    std::thread::sleep(std::time::Duration::from_secs(1));
    assert_eq!((held_written(), sql(&format!("SELECT count(*) FROM log_api WHERE created_by_id = {user_id} AND error LIKE 'buffer: %'"))), (0, vec!["1".to_string()]));
    sql(&format!("DELETE FROM {hold}"));
    let start = std::time::Instant::now();
    while held_written() < 3 && start.elapsed() < std::time::Duration::from_secs(15) {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    assert_eq!(held_written(), 3);
    sql(&format!("DROP TRIGGER {hold} ON test; DROP FUNCTION {hold}(); DROP TABLE {hold}; DELETE FROM test WHERE title = '{held}'"));

    // SIGTERM with rows waiting (several in one body): written before exit
    assert_eq!(call(port, "POST", "/my/object-create/test?mode=buffer", Some(&token), json!({"obj_list": [{"title": mark}, {"title": mark}]})).1["message"], json!("buffered"));
    let before = written();
    assert!(Command::new("kill").args(["-TERM", &server.0.id().to_string()]).status().unwrap().success());
    assert!(server.0.wait().unwrap().success());
    assert_eq!((before <= 5, written()), (true, 5));

    sql(&format!("DELETE FROM test WHERE title = '{mark}'"));
    sql(&format!("DELETE FROM log_api WHERE created_by_id = {user_id}"));
    sql(&users_delete(&format!("id = {user_id}")));
}

// A buffered create takes no connection it does not use (only a route's check needs one): Postgres refusing every connection,
// it still answers "buffered" at once (before, it took a write-lane connection first and answered 503).
#[test]
fn a_buffered_create_waits_while_postgres_cannot_be_reached() {
    let port = free_port();
    let deployment = Deployment::new("buffer_unreachable");
    deployment.schema(SCHEMA_EMPTY);
    deployment.access(&access_whole().to_string());
    let url = postgres_url();
    let config: electron::tokio_postgres::Config = url.parse().unwrap();
    let relay = Relay::open(config.get_ports().first().copied().unwrap_or(5432));
    let (scheme, rest) = url.split_once("://").unwrap();
    let (login, address) = rest.split_once('@').map_or(("", rest), |(login, address)| (login, address));
    let path = &address[address.find(['/', '?']).unwrap_or(address.len())..];
    let through = format!("{scheme}://{login}{}127.0.0.1:{}{path}", if login.is_empty() { "" } else { "@" }, relay.port);
    let _server = deployment.serve_on(port, &through);
    let mark = mark("electron_test_buffer_unreachable");
    let (code, pair) = call(port, "POST", "/signup", None, json!({"username": mark, "password": "password-1", "role": 2}));
    assert_eq!(code, 200, "{pair}");
    let token = pair["message"]["access_token"].as_str().unwrap().to_string();
    relay.close();
    let asked = Instant::now();
    assert_eq!(call(port, "POST", "/my/object-create/test?mode=buffer", Some(&token), json!({"title": mark})), (200, json!({"status": 1, "message": "buffered"})));
    assert!(asked.elapsed() < Duration::from_secs(1), "{:?}", asked.elapsed());
    // without the buffer the create needs the database
    assert_eq!(call(port, "POST", "/my/object-create/test", Some(&token), json!({"title": mark})).0, 503);
    sql(&users_delete(&format!("username = '{mark}'")));
}

// `example/`: a project with code, built as its builder would and run as a deployment. The only user
// of the library's public surface here, so a break in it fails here. Its code routes are reached only
// through their entries: the middleware checks each request first.
#[test]
fn the_example_project_runs_its_routes_in_code_and_its_job() {
    let port = free_port();
    const SOURCE: &str = "test-suite-source";
    // its declared secret, `app_webhook_key`: sent to the webhook, never printed
    const WEBHOOK_KEY: &str = "test-suite-webhook-key";
    // its lock file holds every package of Electron's at Electron's version (its own client's beside them), so its build
    // fetches none of Electron's again; a package by its name and version lines
    let versions = |lock: &str| lock.split("\n[[package]]\n").skip(1).map(|package| package.lines().take(2).collect::<Vec<_>>().join(" ")).collect::<std::collections::BTreeSet<String>>();
    let (own, example) = (versions(include_str!("../Cargo.lock")), versions(include_str!("../example/Cargo.lock")));
    let differ: Vec<&String> = own.difference(&example).collect();
    assert!(differ.is_empty(), "example/Cargo.lock holds another version of Electron's packages {differ:?}: copy Cargo.lock over it and build the example once");
    // into this run's target folder and profile
    let target = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).parent().expect("the target folder").to_path_buf();
    let profile = if cfg!(debug_assertions) { "debug" } else { "release" };
    let mut build = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string()));
    build.args(["build", "--locked", "--manifest-path", "example/Cargo.toml", "--target-dir"]).arg(&target);
    // cargo's env for this test's own package must not reach the example: a dependency whose build reads
    // one would be rebuilt here, and again next run
    for (name, _) in std::env::vars_os() {
        let text = name.to_string_lossy();
        if ["CARGO_PKG_", "CARGO_MANIFEST_", "CARGO_BIN_"].iter().any(|own| text.starts_with(own)) || ["CARGO_CRATE_NAME", "CARGO_PRIMARY_PACKAGE", "CARGO_TARGET_TMPDIR", "OUT_DIR"].contains(&&*text) {
            build.env_remove(&name);
        }
    }
    if profile == "release" {
        build.arg("--release");
    }
    let built = build.output().expect("cargo starts");
    let said = String::from_utf8_lossy(&built.stderr);
    assert!(built.status.success() && !said.contains("warning"), "the example does not build cleanly:\n{said}");

    let mut deployment = Deployment::new("example");
    deployment.program = target.join(profile).join("example");
    for file in ["schema.json", "api.json", "tests.json", "sql/note_title.sql", "sql/note_count.sql"] {
        std::fs::create_dir_all(deployment.folder.join("sql")).unwrap();
        std::fs::copy(PathBuf::from("example").join(file), deployment.folder.join(file)).unwrap();
    }

    // its declared setting and job in Rust are required, each value read exactly into its type, undeclared ones refused; values never shown
    let message = deployment.stops(&postgres_url()).1;
    assert_eq!(message, "electron: .env: missing key 'app_webhook_key': the program declares the secret 'webhook_key'\nelectron: settings.json: missing key 'note.source'\nelectron: settings.json: missing key 'note.webhook_url'\nelectron: settings.json: missing key 'job.note_backup'\n");
    // a job in SQL: its file's :names filled from its entry, each value used
    let counted = json!({"schedule": "off", "sql": "note_count", "stat_name": "note_count"});
    let backup = json!({"schedule": "off", "folder": "backup", "retry": 1});
    deployment.setting = vec![("note.source", json!(SOURCE)), ("note.webhook_url", json!("")), ("note.other", json!("1")), ("job.note_backup", json!({"schedule": "off", "folder": "backup", "retry": 1, "extra": 1})), ("job.note_count", json!({"schedule": "off", "sql": "note_count", "stat_name": "note_count", "extra": 1}))];
    deployment.secret = vec![("app_webhook_key", WEBHOOK_KEY), ("app_note_source", SOURCE)];
    let message = deployment.stops(&postgres_url()).1;
    for problem in [
        "electron: .env: unknown key 'app_note_source': a secret of the project's own is accepted only when its program declares it (.secret(\"note_source\")), and it declares app_webhook_key",
        "electron: settings.json: unknown key 'note.other': it holds exactly the keys the program declares (.setting::<Type>(\"note.<key>\")): source",
        "electron: unknown key 'job.note_backup.extra': the program's type has no such field",
    ] {
        assert!(message.contains(problem), "{problem}\ngot: {message}");
    }
    deployment.setting = vec![("note.source", json!(SOURCE)), ("note.webhook_url", json!("")), ("job.note_backup", json!({"schedule": "off", "folder": "backup", "retry": "x"})), ("job.note_count", json!({"schedule": "off", "sql": "note_count", "stat_name": "note_count", "extra": 1}))];
    deployment.secret = vec![("app_webhook_key", WEBHOOK_KEY)];
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains("electron: 'job.note_backup': invalid type: string \"x\", expected u32"), "got: {message}");
    deployment.setting = vec![("note.source", json!(SOURCE)), ("note.webhook_url", json!("")), ("job.note_backup", backup.clone()), ("job.note_count", json!({"schedule": "off", "sql": "note_count", "stat_name": "note_count", "extra": 1}))];
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains("the job's value 'extra' is used by no :extra: use it, or leave it out of the entry"), "got: {message}");
    deployment.setting = vec![("note.source", json!(SOURCE)), ("note.webhook_url", json!("")), ("job.note_backup", backup.clone()), ("job.note_count", counted.clone())];
    let Output { stdout, stderr, .. } = deployment.command("postgres://localhost:1/nothing").output().unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&stdout), String::from_utf8_lossy(&stderr));
    assert!(said.contains("electron: the program's settings read: note.source, note.webhook_url; secrets: webhook_key\n") && !said.contains(SOURCE) && !said.contains(WEBHOOK_KEY), "{said}");
    // its tests.json passes, run by its own program on a test database
    let output = deployment.command(&postgres_url()).arg("test").output().unwrap();
    assert_eq!((output.status.code(), String::from_utf8_lossy(&output.stdout).as_ref()), (Some(0), "tests: 3 passed, 0 failed\n"), "{}", String::from_utf8_lossy(&output.stderr));
    // closed loop both ways: a registered code route no entry names stops the start, as does an entry
    // naming code the program lacks (`electron` has none, and takes no `app_*` setting)
    let whole = std::fs::read_to_string("example/api.json").unwrap();
    let mut api: Value = serde_json::from_str(&whole).unwrap();
    api.as_object_mut().unwrap().remove("GET /note/download");
    api["POST /note"]["code"] = json!("note_make");
    deployment.api(&api.to_string());
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains("'api.json': 'POST /note': code 'note_make' is not a route of this program") && message.contains("'api.json': code route 'note_create' is registered by the program (.route) and no entry of api.json names it") && message.contains("code route 'note_download' is registered by the program"), "got: {message}");
    deployment.api(&whole);
    let own = std::mem::replace(&mut deployment.program, PathBuf::from(env!("CARGO_BIN_EXE_electron")));
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains("electron: settings.json: unknown key 'note': the groups are Electron's (server, user, limit, label, job, public) and those the program declares (none)"), "got: {message}");
    assert!(message.contains("electron: settings.json: unknown key 'job.note_backup': job holds Electron's jobs (log_api_cleanup, job_run_cleanup), jobs in SQL (\"sql\": a file of 'sql') and those the program registers (.job(\"<name>\", run)): none") && !message.contains("'job.note_count'"), "got: {message}");
    assert!(message.contains("electron: .env: unknown key 'app_webhook_key': a secret of the project's own is accepted only when its program declares it (.secret(\"webhook_key\")), and it declares none"), "got: {message}");
    deployment.setting = Vec::new();
    deployment.secret = Vec::new();
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains("'api.json': 'POST /note': code 'note_create' is not a route of this program: a project with routes in code is started by its own program"), "got: {message}");
    deployment.program = own;
    deployment.secret = vec![("app_webhook_key", WEBHOOK_KEY)];
    // its client posts each new note to the webhook its setting names: here a listener of the test's
    const HOOK_WAIT: Duration = Duration::from_secs(10);
    let hook = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let hook_url = format!("http://127.0.0.1:{}/hook", hook.local_addr().unwrap().port());
    deployment.setting = vec![("note.source", json!(SOURCE)), ("note.webhook_url", json!(hook_url)), ("job.note_backup", backup), ("job.note_count", counted)];

    // a job run by hand (POST /admin/job-run): answered at once, its job_run row says how it went
    let _server = deployment.serve(port);
    sql("DELETE FROM example_stat");
    let root = root_token(port);
    let ran = |id: i64| {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            let row = sql(&format!("SELECT status || ' ' || started_by || ' ' || coalesce(message, '') || ' ' || (created_by_id = 1) FROM job_run WHERE id = {id} AND finished_at IS NOT NULL"));
            if !row.is_empty() {
                return row[0].clone();
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("job run {id} did not finish");
    };
    let (code, begun) = call(port, "POST", "/admin/job-run", Some(&root), json!({"job": "note_count"}));
    assert_eq!(code, 200, "{begun}");
    let id = begun["message"]["id"].as_i64().unwrap();
    let notes = sql("SELECT count(*) FROM example_note")[0].clone();
    assert_eq!(ran(id), "2 2 rows changed: 1 true");
    assert_eq!(sql("SELECT value::text FROM example_stat WHERE name = 'note_count'"), std::slice::from_ref(&notes));
    // the job in Rust writes its file in the folder its entry names
    let id = call(port, "POST", "/admin/job-run", Some(&root), json!({"job": "note_backup"})).1["message"]["id"].as_i64().unwrap();
    let day = sql("SELECT to_char(now(), 'YYYY-MM-DD')")[0].clone();
    assert_eq!(ran(id), format!("2 2 {notes} notes written to backup/{SOURCE}-notes-{day}.csv true"));
    let backup = std::fs::read_to_string(deployment.folder.join("backup").join(format!("{SOURCE}-notes-{day}.csv"))).unwrap();
    assert!(backup.starts_with("id,title,source\n") && backup.lines().count() == notes.parse::<usize>().unwrap() + 1, "{backup}");
    // Electron's own job too; an unknown one is named
    let id = call(port, "POST", "/admin/job-run", Some(&root), json!({"job": "log_api_cleanup"})).1["message"]["id"].as_i64().unwrap();
    assert!(ran(id).starts_with("2 2 "), "log_api_cleanup failed");
    assert_eq!(refused(port, "POST", "/admin/job-run", Some(&root), json!({"job": "nothing"})), (400, "'nothing' is no job: log_api_cleanup, job_run_cleanup, note_backup, note_count".to_string()));
    // one run at a time across servers: while another holds the job's advisory lock, none begins
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let other = runtime.block_on(async {
        let (client, connection) = tokio_postgres::connect(&postgres_url(), tokio_postgres::NoTls).await.expect("the test database answers");
        tokio::spawn(connection);
        assert!(client.query_one("SELECT pg_try_advisory_lock(7316102, hashtext('note_count'))", &[]).await.unwrap().get::<_, bool>(0));
        client
    });
    assert_eq!(refused(port, "POST", "/admin/job-run", Some(&root), json!({"job": "note_count"})), (409, "job 'note_count' is running: one run at a time".to_string()));
    drop(other);
    drop(runtime);
    // each job: its schedule as written and its last runs, newest first
    let (code, read) = call(port, "GET", "/admin/job-read", Some(&root), Value::Null);
    assert_eq!((code, &read["message"]["timezone"], &read["message"]["job"][3]["name"], &read["message"]["job"][3]["schedule"]), (200, &json!("UTC"), &json!("note_count"), &json!("off")), "{read}");
    let last = &read["message"]["job"][3]["run"][0];
    assert_eq!((&last["status"], &last["started_by"], &last["slot"], &last["message"]), (&json!(2), &json!(2), &Value::Null, &json!("rows changed: 1")), "{read}");

    let mark = mark("electron_test_example");
    let (code, pair) = call(port, "POST", "/signup", None, json!({"username": mark, "password": "password-1", "role": 2}));
    assert_eq!(code, 200, "{pair}");
    let token = pair["message"]["access_token"].as_str().unwrap().to_string();
    let user_id = call(port, "GET", "/my/profile", Some(&token), Value::Null).1["message"]["id"].as_i64().unwrap();

    // the middleware guards the code: no token, a role its entry doesn't name, and (below) a rate-limited
    // call never reach it
    assert_eq!(refused(port, "POST", "/note", None, json!({"title": mark})), (401, "token missing".to_string()));
    assert_eq!(refused(port, "POST", "/note", Some("not-a-token"), json!({"title": mark})).0, 401);
    assert_eq!(refused(port, "POST", "/note", Some(&root), json!({"title": mark})), (403, "role not allowed".to_string()));
    assert_eq!(sql(&format!("SELECT count(*) FROM example_note WHERE title = '{mark}'")), ["0"]);
    // a code route: inputs checked first; it reads the setting and writes a row
    // the one call reaching the code: its note posted to the webhook, answered 204, before the route answers
    let posted = std::thread::spawn(move || {
        // a route that never posts fails the test, never hangs it
        hook.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + HOOK_WAIT;
        let mut stream = loop {
            match hook.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
                Err(error) => panic!("the webhook was not called: {error}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream.set_read_timeout(Some(HOOK_WAIT)).unwrap();
        let mut received = Vec::new();
        let mut part = [0; 4096];
        let whole = |received: &[u8]| {
            let text = String::from_utf8_lossy(received).to_string();
            let (head, body) = text.split_once("\r\n\r\n")?;
            let length: usize = head.lines().find_map(|line| line.to_lowercase().strip_prefix("content-length: ").map(str::to_string))?.trim().parse().ok()?;
            let key = head.lines().find_map(|line| line.to_lowercase().strip_prefix("authorization: ").map(str::to_string)).unwrap_or_default();
            (body.len() >= length).then(|| (head.lines().next().unwrap_or_default().to_string(), key, body.to_string()))
        };
        loop {
            let read = stream.read(&mut part).unwrap();
            received.extend_from_slice(&part[..read]);
            if let Some(found) = whole(&received) {
                stream.write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n").unwrap();
                return found;
            }
            assert!(read > 0, "the webhook call ended early: {}", String::from_utf8_lossy(&received));
        }
    });
    let (code, made) = call(port, "POST", "/note", Some(&token), json!({"title": mark}));
    assert_eq!((code, &made["message"]["title"], &made["message"]["source"]), (200, &json!(mark), &json!(SOURCE)), "{made}");
    let note_id = made["message"]["id"].as_i64().expect("the new note's id");
    let (line, key, body) = posted.join().unwrap();
    assert_eq!((line.as_str(), key, serde_json::from_str::<Value>(&body).unwrap()), ("POST /hook HTTP/1.1", format!("bearer {WEBHOOK_KEY}"), json!({"id": note_id, "title": mark, "source": SOURCE})));
    assert_eq!(sql(&format!("SELECT created_by_id || ' ' || source FROM example_note WHERE id = {note_id}")), [format!("{user_id} {SOURCE}")]);
    assert_eq!(refused(port, "POST", "/note", Some(&token), json!({})), (400, "'title' is required".to_string()));
    assert_eq!(refused(port, "POST", "/note", Some(&token), json!({"title": 5})), (400, "'title' must be text".to_string()));
    assert_eq!(refused(port, "POST", "/note", Some(&token), json!({"title": mark, "other": 1})), (400, "'other' is not accepted".to_string()));
    // Postgres refusals answered in Postgres's words
    let (code, message) = refused(port, "POST", "/note", Some(&token), json!({"title": "x".repeat(201)}));
    assert!(code == 400 && message.contains("example_note_title_length"), "{message}");
    // entry allows five a minute: the sixth refused before the code runs
    assert_eq!(refused(port, "POST", "/note", Some(&token), json!({"title": mark})).0, 429);
    assert_eq!(sql(&format!("SELECT count(*) FROM example_note WHERE title = '{mark}'")), ["1"]);

    // a SQL route with a path value and a required body value
    assert_eq!(call(port, "PUT", &format!("/note/{note_id}/title"), Some(&token), json!({"title": "renamed"})), (200, json!({"status": 1, "message": {"id": note_id, "title": "renamed", "source": SOURCE}})));
    assert_eq!(refused(port, "PUT", &format!("/note/{note_id}/title"), Some(&token), json!({})), (400, "'title' is required".to_string()));
    assert_eq!(refused(port, "PUT", &format!("/note/{note_id}/title"), None, json!({"title": "renamed"})).0, 401);
    // which rows a caller may change is the route's own logic; it refuses via `electron_refuse` with its
    // own status and words: another's note is 404, an unchanged title 409
    assert_eq!(refused(port, "PUT", &format!("/note/{note_id}/title"), Some(&root), json!({"title": "taken"})), (404, "note not found".to_string()));
    assert_eq!(refused(port, "PUT", "/note/999999999999/title", Some(&token), json!({"title": "none"})), (404, "note not found".to_string()));
    assert_eq!(refused(port, "PUT", &format!("/note/{note_id}/title"), Some(&token), json!({"title": "renamed"})), (409, "the note already has this title".to_string()));
    assert_eq!(refused(port, "PUT", "/note/abc/title", Some(&token), json!({"title": "renamed"})), (400, "'id' must be a whole number".to_string()));

    // open body (`*` in input): keys reach the function as sent, nulls too, beside path and query values
    let detail = format!("/note/{note_id}/detail");
    assert_eq!(call(port, "PUT", &detail, Some(&token), json!({"color": "red", "size": null, "tags": ["a", 1]})), (200, json!({"status": 1, "message": {"id": note_id, "detail": {"color": "red", "size": null, "tags": ["a", 1]}}})));
    assert_eq!(call(port, "PUT", &format!("{detail}?is_merged=true"), Some(&token), json!({"size": 2})).1["message"]["detail"], json!({"color": "red", "size": 2, "tags": ["a", 1]}));
    assert_eq!(call(port, "PUT", &detail, Some(&token), json!({"only": true})).1["message"]["detail"], json!({"only": true}));
    // named inputs still checked before the function; the rest by the function
    assert_eq!(refused(port, "PUT", &format!("{detail}?is_merged=yes&other=1"), Some(&token), json!({"size": 2})), (400, "'other' is not accepted; 'is_merged' must be true or false".to_string()));
    assert_eq!(refused(port, "PUT", &detail, Some(&token), json!({"note": "a\u{0}"})), (400, "the body has a character that cannot be stored (\\u0000)".to_string()));
    assert_eq!(refused(port, "PUT", &detail, Some(&token), json!({})), (400, "send 1 to 20 keys to keep with the note".to_string()));
    assert_eq!(refused(port, "PUT", &detail, Some(&root), json!({"taken": true})), (404, "note not found".to_string()));

    // a file body on a code route, with a query value beside it
    let bearer = format!("Bearer {token}");
    let upload = |path: &str, token: &[(&str, &str)], body: &str| {
        let (code, text) = send(port, "POST", path, token, body);
        (code, serde_json::from_str::<Value>(&text).expect("a JSON answer")["message"].clone())
    };
    assert_eq!(upload("/note/import?prefix=in-", &[("Authorization", &bearer)], "one\n\n two \n"), (200, json!({"created": 2})));
    assert_eq!(upload("/note/import", &[("Authorization", &bearer)], ""), (400, json!("'file' is required")));
    // a code route's statement refuses the same way (`electron_refuse` via `Failure::postgres`): its
    // status and words; nothing written
    assert_eq!(upload("/note/import?prefix=in-", &[("Authorization", &bearer)], "three\none\n"), (409, json!("a note of the file is already there: in-one")));
    assert_eq!(upload("/note/import", &[("Authorization", &bearer)], "four\nfour\n"), (400, json!("the file holds 'four' twice")));
    assert_eq!(sql(&format!("SELECT count(*) FROM example_note WHERE created_by_id = {user_id}")), ["3"]);
    assert_eq!(upload("/note/import", &[], "one\n").0, 401);
    // a file answer: own notes, as a download
    let head = head_of(port, "/note/download", &[("Authorization", &bearer)]).to_lowercase();
    assert!(head.starts_with("http/1.1 200") && head.contains("content-type: text/plain; charset=utf-8") && head.contains("content-disposition: attachment; filename=\"note.txt\""), "{head}");
    assert_eq!(send(port, "GET", "/note/download", &[("Authorization", &bearer)], ""), (200, "renamed\nin-one\nin-two\n".to_string()));

    // listed like every route, with entry and inputs
    let (_, list) = call(port, "GET", "/openapi.json", None, Value::Null);
    let import = &list["paths"]["/note/import"]["post"];
    assert_eq!((&import["x-id"], &import["x-role"], &import["parameters"][0]["name"], import["requestBody"]["content"]["application/octet-stream"].is_object()), (&json!(1002), &json!([2]), &json!("prefix"), true));
    assert_eq!(list["paths"]["/note/{id}/title"]["put"]["parameters"][0], json!({"name": "id", "in": "path", "required": true, "schema": {"type": "integer"}}));
    let detailed = &list["paths"]["/note/{id}/detail"]["put"];
    assert_eq!((&detailed["parameters"][1], &detailed["requestBody"]["content"]["application/json"]["schema"]), (&json!({"name": "is_merged", "in": "query", "required": false, "schema": {"type": "boolean"}}), &json!({"type": "object", "properties": {}, "required": [], "additionalProperties": true})));

    drop(_server);
    sql("DROP TABLE example_note, example_stat");
    sql(&users_delete(&format!("id = {user_id}")));
}

// Deactivate/activate routes: keys in the body, where access writes the table; on /my all must be
// the caller's; all or nothing; no other object write takes the two columns.
#[test]
fn rows_are_switched_off_and_on_only_by_their_own_routes() {
    let port = free_port();
    let deployment = Deployment::new("object_switch");
    deployment.schema(SCHEMA_LETTER);
    // a table needs `deactivated_at`; startup refuses another, named
    deployment.access(r#"{"PUT /admin/object-deactivate/{table}": {"letter": {}}, "PUT /my/object-deactivate/{table}": {"test": {"blocked_column": ["title"]}}}"#);
    let (code, stderr) = deployment.stops(&postgres_url());
    assert_eq!(code, Some(1), "{stderr}");
    for problem in ["'PUT /admin/object-deactivate/{table}': 'access': table 'letter' needs a column 'deactivated_at' of type timestamptz, which says a row is switched off", "'PUT /my/object-deactivate/{table}': 'access': table 'test': a deactivate or activate takes no column: leave blocked_column out"] {
        assert!(stderr.contains(problem), "{problem} in {stderr}");
    }
    deployment.access(ACCESS_EMPTY);
    let mut api: Value = api_unlogged();
    api["PUT /my/object-deactivate/{table}"]["rate_limit"] = Value::Null;
    deployment.api(&api.to_string());
    let _server = deployment.serve(port);
    // API list: body is the keys alone, whatever the table; the table box lists the tables
    let document: Value = serde_json::from_str(&request(port, "GET", "/openapi.json").1).expect("the API list is JSON");
    let listed = &document["paths"]["/my/object-deactivate/{table}"]["put"];
    assert_eq!(listed["x-tables"], json!({"test": {"owner_column": ["created_by_id"]}}));
    assert_eq!(listed["requestBody"]["content"]["application/json"]["schema"], json!({"type": "object", "properties": {"id": {"type": "array"}}, "required": ["id"], "additionalProperties": false}));
    assert_eq!(document["paths"]["/my/object-activate/{table}"]["put"]["x-tables"], json!({"test": {"owner_column": ["created_by_id"]}}));
    let mark = mark("electron_test_switch");
    let signup = |name: &str| user_made(port, &format!("{mark}_{name}"));
    let ((first, first_id), (second, second_id)) = (signup("a"), signup("b"));
    let admin = root_token(port);
    let make = |token: &str| call(port, "POST", "/my/object-create/test", Some(token), json!({"title": mark})).1["message"]["id"].as_i64().expect("the row is created");
    let (one, two, three, other) = (make(&first), make(&first), make(&first), make(&second));
    let off = || sql(&format!("SELECT count(*) FROM test WHERE title = '{mark}' AND deactivated_at IS NOT NULL"))[0].clone();
    let state = |id: i64| sql(&format!("SELECT (deactivated_at IS NOT NULL)::text || ' ' || coalesce(deactivated_by_id::text, 'none') || ' ' || coalesce(updated_by_id::text, 'none') FROM test WHERE id = {id}"))[0].clone();
    let mine = |token: Option<&str>, body: Value| call(port, "PUT", "/my/object-deactivate/test", token, body);
    let refuse = |body: Value| refused(port, "PUT", "/my/object-deactivate/test", Some(&first), body);

    // refusals, each named; none changes anything
    assert_eq!(refuse(json!({})), (400, "'id' is required".to_string()));
    assert_eq!(refuse(json!({"id": one})), (400, "'id' must be a list".to_string()));
    assert_eq!(refuse(json!({"id": []})), (400, "'id' holds 1 to 100 values".to_string()));
    assert_eq!(refuse(json!({"id": (1..=101).collect::<Vec<i64>>()})), (400, "'id' holds 1 to 100 values".to_string()));
    assert_eq!(refuse(json!({"id": ["one"]})), (400, "'id' is a list of whole numbers".to_string()));
    assert_eq!(refuse(json!({"id": [one, two, one]})), (400, format!("'id' names {one} twice")));
    assert_eq!(refuse(json!({"id": [one], "reason": "old"})), (400, "'reason' is not accepted".to_string()));
    assert_eq!(refused(port, "PUT", "/my/object-deactivate/test?limit=5", Some(&first), json!({"id": [one]})), (400, "'limit' is not accepted".to_string()));
    assert_eq!(refused(port, "PUT", "/my/object-deactivate/test?owner=updated_by_id", Some(&first), json!({"id": [one]})), (400, "owner is one of created_by_id".to_string()));
    assert_eq!(refused(port, "PUT", "/my/object-deactivate/test", None, json!({"id": [one]})), (401, "token missing".to_string()));
    for table in ["message", "users", "log_api"] {
        assert_eq!(refused(port, "PUT", &format!("/my/object-deactivate/{table}"), Some(&first), json!({"id": [1]})), (400, format!("table '{table}' cannot be deactivated")));
        assert_eq!(refused(port, "PUT", &format!("/admin/object-activate/{table}"), Some(&admin), json!({"id": [1]})), (400, format!("table '{table}' cannot be activated")));
    }
    // admin routes each need their own permission; a user reactivates only what they deactivated (a row still on is not found)
    for action in ["deactivate", "activate"] {
        assert_eq!(refused(port, "PUT", &format!("/admin/object-{action}/test"), Some(&first), json!({"id": [one]})), (403, "permission missing".to_string()));
    }
    assert_eq!(refused(port, "PUT", "/my/object-activate/test", Some(&first), json!({"id": [one]})), (404, "row not found or not deactivated".to_string()));
    // another's row answers like a missing one; one among several stops them all
    assert_eq!(refuse(json!({"id": [other]})), (404, "row not found or already deactivated".to_string()));
    assert_eq!(refuse(json!({"id": [999_999_999_999_i64]})), (404, "row not found or already deactivated".to_string()));
    assert_eq!(refuse(json!({"id": [one, other, two]})), (404, "1 of 3 rows not found or already deactivated: nothing is changed".to_string()));
    assert_eq!(off(), "0");

    // owner switches two off in one call: when and by whom written
    assert_eq!(mine(Some(&first), json!({"id": [one, two]})), (200, json!({"status": 1, "message": {"deactivated": 2}})));
    assert_eq!((state(one), state(two), state(three)), (format!("true {first_id} {first_id}"), format!("true {first_id} {first_id}"), "false none none".to_string()));
    // one already off among those named stops them all
    assert_eq!(refuse(json!({"id": [three, one]})), (404, "1 of 2 rows not found or already deactivated: nothing is changed".to_string()));
    assert_eq!(refuse(json!({"id": [one]})), (404, "row not found or already deactivated".to_string()));
    assert_eq!((off(), state(three)), ("2".to_string(), "false none none".to_string()));

    // reads unchanged: off rows come with `deactivated_at`; a filter leaves them out
    let read = |filter: &str| call(port, "GET", &with_query("/my/object-read/test", &[("column", "id,deactivated_at"), ("order", "id"), ("filter", filter)]), Some(&first), Value::Null).1["message"]["rows"].clone();
    let rows = read(&format!(r#"[["title","=","{mark}"]]"#));
    assert!(rows.as_array().unwrap().len() == 3 && rows[0]["id"] == json!(one) && rows[0]["deactivated_at"].is_string() && rows[2]["deactivated_at"].is_null(), "{rows}");
    assert_eq!(read(&format!(r#"[["title","=","{mark}"],["deactivated_at","is null"]]"#)), json!([{"id": three, "deactivated_at": null}]));

    // one way: no create, update or import takes the two columns, any tier
    for column in ["deactivated_at", "deactivated_by_id"] {
        let not_accepted = (400, format!("'{column}' is not accepted"));
        assert_eq!(refused(port, "PUT", "/my/object-update/test", Some(&first), json!({"id": one, column: null})), not_accepted);
        assert_eq!(refused(port, "PUT", "/admin/object-update/test", Some(&admin), json!({"id": one, column: null})), not_accepted);
        assert_eq!(refused(port, "POST", "/my/object-create/test", Some(&first), json!({"title": mark, column: null})), not_accepted);
        let (code, text) = send(port, "PUT", "/admin/object-import-update/test", &[("Authorization", &format!("Bearer {admin}")), ("Content-Type", "text/csv")], &format!("id,{column}\n{one},\n"));
        assert_eq!((code, serde_json::from_str::<Value>(&text).unwrap()["message"].clone()), (400, json!(format!("'{column}' is not accepted"))));
    }
    assert_eq!(off(), "2");

    // admin reactivates: both columns cleared; all or nothing too
    let admin_call = |action: &str, body: Value| call(port, "PUT", &format!("/admin/object-{action}/test"), Some(&admin), body);
    assert_eq!(admin_call("activate", json!({"id": [one, three]})), (404, json!({"status": 0, "message": "1 of 2 rows not found or not deactivated: nothing is changed"})));
    assert_eq!(admin_call("activate", json!({"id": [three]})), (404, json!({"status": 0, "message": "row not found or not deactivated"})));
    assert_eq!(off(), "2");
    assert_eq!(admin_call("activate", json!({"id": [two, one]})), (200, json!({"status": 1, "message": {"activated": 2}})));
    assert_eq!((state(one), state(two), off()), ("false none 1".to_string(), "false none 1".to_string(), "0".to_string()));
    // admin switches any row off
    assert_eq!(admin_call("deactivate", json!({"id": [other, three]})), (200, json!({"status": 1, "message": {"deactivated": 2}})));
    assert_eq!((state(other), state(three)), ("true 1 1".to_string(), "true 1 1".to_string()));

    sql(&format!("DELETE FROM test WHERE title = '{mark}'"));
    sql(&users_delete(&format!("id IN ({first_id}, {second_id})")));
}

// Logout: tokens aren't stored, so the user's session number moves on and every token of the earlier one stops: refresh
// tokens, and access tokens at once where the route reads the user.
#[test]
fn a_logout_ends_the_tokens_made_before_it() {
    let port = free_port();
    let deployment = Deployment::new("logout");
    deployment.schema(SCHEMA_EMPTY);
    // one logged-in route reads the user every request; /my/profile stays token-only
    let mut api: Value = api_unlogged();
    api["GET /private/user-read"]["user_check_mode"] = json!("postgres");
    deployment.api(&api.to_string());
    let _server = deployment.serve(port);
    let mark = mark("electron_test_logout");
    let tokens = |pair: &Value| (pair["message"]["access_token"].as_str().unwrap_or_else(|| panic!("no token: {pair}")).to_string(), pair["message"]["refresh_token"].as_str().unwrap().to_string());
    let signup = |name: &str| {
        let (code, pair) = call(port, "POST", "/signup", None, json!({"username": format!("{mark}_{name}"), "password": "password-1", "role": 2}));
        assert_eq!(code, 200, "{pair}");
        let (access, refresh) = tokens(&pair);
        let id = call(port, "GET", "/my/profile", Some(&access), Value::Null).1["message"]["id"].as_i64().unwrap();
        (access, refresh, id)
    };
    let ((access, refresh, id), (other_access, other_refresh, other_id), (third_access, _, third_id)) = (signup("a"), signup("b"), signup("c"));
    let admin = root_token(port);
    let read_by_row = |token: &str| call(port, "GET", "/private/user-read?limit=1", Some(token), Value::Null).0;
    assert_eq!((read_by_row(&access), read_by_row(&other_access), read_by_row(&third_access)), (200, 200, 200));
    assert_eq!(sql(&format!("SELECT session::text FROM users WHERE id = {id}")), ["0"]);
    // this server ends access tokens on token-only routes by the second: a later one
    std::thread::sleep(Duration::from_millis(1100));

    // logout: earlier refresh token refused; access token at once where the row is read, and on token-only
    // routes at once on this server, which remembers when it ended them (elsewhere it lives until expiry).
    // A refresh token renewed just before (as one stolen and renewed every few seconds) ends too: no clock is compared
    let (code, renewed) = call(port, "POST", "/token-refresh", Some(&refresh), Value::Null);
    assert_eq!(code, 200, "{renewed}");
    let (_, renewed_refresh) = tokens(&renewed);
    assert_eq!(refused(port, "POST", "/my/logout", None, Value::Null), (401, "token missing".to_string()));
    assert_eq!(call(port, "POST", "/my/logout", Some(&access), Value::Null), (200, json!({"status": 1, "message": "logged out"})));
    assert_eq!(sql(&format!("SELECT session::text FROM users WHERE id = {id}")), ["1"]);
    let logged_out = (401, "session ended: log in again".to_string());
    assert_eq!(refused(port, "POST", "/token-refresh", Some(&refresh), Value::Null), logged_out);
    assert_eq!(refused(port, "POST", "/token-refresh", Some(&renewed_refresh), Value::Null), logged_out);
    assert_eq!(refused(port, "GET", "/private/user-read?limit=1", Some(&access), Value::Null), logged_out);
    let ended = (401, "token ended: renew it".to_string());
    assert_eq!(refused(port, "GET", "/my/profile", Some(&access), Value::Null), ended);
    // session: never written by a caller nor read by others
    assert_eq!(refused(port, "PUT", "/my/profile-update", Some(&other_access), json!({"session": 9})), (400, "'session' is not accepted".to_string()));
    assert_eq!(refused(port, "PUT", "/admin/user-update", Some(&admin), json!({"id": id, "session": 9})), (400, "'session' is not accepted".to_string()));
    assert_eq!(refused(port, "GET", "/private/user-read?column=session", Some(&other_access), Value::Null), (400, "column 'session' cannot be read".to_string()));
    // other users untouched
    assert_eq!((read_by_row(&other_access), call(port, "POST", "/token-refresh", Some(&other_refresh), Value::Null).0), (200, 200));
    // logging in again gives later tokens that work everywhere
    let (code, pair) = call(port, "POST", "/login", None, json!({"username": format!("{mark}_a"), "password": "password-1", "role": 2}));
    assert_eq!(code, 200, "{pair}");
    let (access, refresh) = tokens(&pair);
    assert_eq!((read_by_row(&access), call(port, "POST", "/token-refresh", Some(&refresh), Value::Null).0), (200, 200));

    // admin logs another user out, by its own permission
    assert_eq!(refused(port, "PUT", "/admin/user-logout", Some(&access), json!({"id": other_id})), (403, "permission missing".to_string()));
    assert_eq!(refused(port, "PUT", "/admin/user-logout", Some(&admin), json!({})), (400, "'id' is required".to_string()));
    assert_eq!(refused(port, "PUT", "/admin/user-logout", Some(&admin), json!({"id": 999_999_999_999_i64})), (404, "user not found".to_string()));
    assert_eq!(call(port, "PUT", "/admin/user-logout", Some(&admin), json!({"id": other_id})), (200, json!({"status": 1, "message": "logged out"})));
    assert_eq!(refused(port, "POST", "/token-refresh", Some(&other_refresh), Value::Null), logged_out);
    assert_eq!(refused(port, "GET", "/private/user-read?limit=1", Some(&other_access), Value::Null), logged_out);
    assert_eq!(refused(port, "GET", "/my/profile", Some(&other_access), Value::Null), ended);
    assert_eq!(call(port, "POST", "/login", None, json!({"username": format!("{mark}_b"), "password": "password-1", "role": 2})).0, 200);
    // root holds the permission from the start, like every permission route
    let permission = api["PUT /admin/user-logout"]["id"].as_i64().unwrap();
    assert_eq!(sql(&format!("SELECT (permissions @> ARRAY[{permission}]::int[])::text FROM users WHERE id = 1")), ["true"]);

    // a changed password ends the access token the same way where the row is read
    assert_eq!(call(port, "PUT", "/admin/user-password-update", Some(&admin), json!({"id": third_id, "password": "password-2"})).0, 200);
    assert_eq!(refused(port, "GET", "/private/user-read?limit=1", Some(&third_access), Value::Null), logged_out);
    assert_eq!(refused(port, "GET", "/my/profile", Some(&third_access), Value::Null), ended);

    // role/permission change and deactivation end earlier tokens on this server too: the page renews and
    // the new token carries the current state. (Same-second tokens pass: wait past it.)
    let (code, pair) = call(port, "POST", "/login", None, json!({"username": format!("{mark}_c"), "password": "password-2", "role": 2}));
    assert_eq!(code, 200, "{pair}");
    let (mut access, mut refresh) = tokens(&pair);
    let profile = |token: &str| call(port, "GET", "/my/profile", Some(token), Value::Null);
    for (path, body, column, now) in [("/admin/user-role-update", json!({"id": third_id, "role": 3}), "role", json!(3)), ("/admin/user-permission-update", json!({"id": third_id, "permissions": [permission]}), "permissions", json!([permission]))] {
        std::thread::sleep(Duration::from_millis(1100));
        assert_eq!(call(port, "PUT", path, Some(&admin), body).0, 200);
        assert_eq!(refused(port, "GET", "/my/profile", Some(&access), Value::Null), ended, "{path}");
        let (code, pair) = call(port, "POST", "/token-refresh", Some(&refresh), Value::Null);
        assert_eq!(code, 200, "{pair}");
        (access, refresh) = tokens(&pair);
        let (code, row) = profile(&access);
        assert_eq!((code, &row["message"][column]), (200, &now), "{path}: {row}");
    }
    std::thread::sleep(Duration::from_millis(1100));
    assert_eq!(call(port, "PUT", "/admin/user-deactivate", Some(&admin), json!({"id": third_id, "reason": "left"})).0, 200);
    assert_eq!(refused(port, "GET", "/my/profile", Some(&access), Value::Null), ended);
    assert_eq!(refused(port, "POST", "/token-refresh", Some(&refresh), Value::Null), (403, "account deactivated".to_string()));

    sql(&users_delete(&format!("id IN ({id}, {other_id}, {third_id})")));
}

// A column a project adds to `users` stays closed until `access` opens it: neither update route
// takes it (block lists let users write their own tenant), and another user reached by relation
// under /my shows only allowed columns.
#[test]
fn a_column_added_to_users_is_closed_until_an_access_opens_it() {
    let port = free_port();
    // a database apart: dropping the column locks `users`, which every other test uses
    let url = postgres_url_apart("users");
    const CLEAN: &str = "DROP TABLE IF EXISTS electron_test_doc; ALTER TABLE IF EXISTS users DROP COLUMN IF EXISTS electron_test_company_id";
    sql_on(&url, CLEAN);
    let deployment = Deployment::new("users_allow");
    let doc = table(vec![json!("id"), column("created_by_id", "bigint", false, None), column("shared_with_id", "bigint", false, None), column("title", "text", true, None), column("electron_test_old", "text", false, None)]);
    let mut files = schema(json!({"electron_test_doc": doc}));
    files["table"]["users"] = json!({"column": [column("electron_test_company_id", "bigint", false, None)]});
    deployment.schema(&files.to_string());
    let mut access = json!({
        "POST /my/object-create/{table}": {"electron_test_doc": {}},
        "GET /my/object-read/{table}": {"electron_test_doc": {"owner_column": ["created_by_id", "shared_with_id"]}, "users": {"blocked_column": ["password", "session"]}},
    });
    // a block list for others' user rows is refused; the error says what to write
    deployment.access(&access.to_string());
    let message = deployment.stops(&url).1;
    assert!(message.contains(r#"'api.json': 'GET /my/object-read/{table}': 'access': table 'users' is shown to others here, so it names allowed_column, the only columns answered, and no blocked_column: write {"users": {"allowed_column": ["id", "name"]}}"#), "got: {message}");
    access["GET /my/object-read/{table}"]["users"] = json!({"allowed_column": ["id", "name"]});
    // same for a route changing a user row, and for allowing a column that has its own route
    access["PUT /my/profile-update"] = json!({"users": {"blocked_column": ["username", "password", "role", "permissions", "deactivated_at", "deactivated_by_id", "deactivated_reason"]}});
    access["PUT /admin/user-update"] = json!({"users": {"allowed_column": ["name", "permissions"]}});
    deployment.access(&access.to_string());
    let message = deployment.stops(&url).1;
    assert!(message.contains(r#"'api.json': 'PUT /my/profile-update': 'access': table 'users' is changed here, so it names allowed_column, the only columns the route takes, and no blocked_column: write {"users": {"allowed_column": ["name", "email", "mobile"]}}"#), "got: {message}");
    access.as_object_mut().unwrap().remove("PUT /my/profile-update");
    deployment.access(&access.to_string());
    let message = deployment.stops(&url).1;
    assert!(message.contains("'api.json': 'PUT /admin/user-update': 'access': table 'users' cannot allow 'permissions' (it has its own route)"), "got: {message}");
    access.as_object_mut().unwrap().remove("PUT /admin/user-update");
    deployment.access(&access.to_string());

    let mark = mark("electron_test_allow");
    let company = |id: i64| sql_on(&url, &format!("SELECT coalesce(electron_test_company_id::text, 'none') FROM users WHERE id = {id}"))[0].clone();
    let (first, first_id, second, second_id);
    {
        let _server = deployment.serve_on(port, &url);
        let signup = |name: &str| {
            let (token, id) = user_made(port, &format!("{mark}_{name}"));
            call(port, "PUT", "/my/profile-update", Some(&token), json!({"name": format!("Name {name}"), "email": format!("{name}@example.com"), "mobile": "9876543210"}));
            (token, id)
        };
        ((first, first_id), (second, second_id)) = (signup("a"), signup("b"));
        let admin = root_token(port);
        // shipped: nobody can write the new column, owner or admin
        assert_eq!(refused(port, "PUT", "/my/profile-update", Some(&first), json!({"electron_test_company_id": 7})), (400, "'electron_test_company_id' is not accepted".to_string()));
        assert_eq!(refused(port, "PUT", "/my/profile-update", Some(&first), json!({"parent_id": second_id})), (400, "'parent_id' is not accepted".to_string()));
        assert_eq!(refused(port, "PUT", "/admin/user-update", Some(&admin), json!({"id": first_id, "electron_test_company_id": 7})), (400, "'electron_test_company_id' is not accepted".to_string()));
        assert_eq!(company(first_id), "none");
        // the API list shows what each takes
        let (_, list) = call(port, "GET", "/openapi.json", None, Value::Null);
        let fields = |path: &str| list["paths"][path]["put"]["requestBody"]["content"]["application/json"]["schema"]["properties"].as_object().unwrap().keys().cloned().collect::<Vec<_>>();
        assert_eq!((fields("/my/profile-update"), fields("/admin/user-update")), (vec!["name".to_string(), "email".to_string(), "mobile".to_string()], vec!["id".to_string(), "name".to_string(), "email".to_string(), "mobile".to_string(), "parent_id".to_string()]));

        // a row shared by the second user: the first reads it and its maker by relation, allowed columns only
        let (code, made) = call(port, "POST", "/my/object-create/electron_test_doc", Some(&second), json!({"title": mark, "shared_with_id": first_id}));
        assert_eq!(code, 200, "{made}");
        let relation = r#"[{"table":"users","from":"created_by_id","to":"id","take":"row"}]"#;
        let (code, found) = call(port, "GET", &with_query("/my/object-read/electron_test_doc", &[("owner", "shared_with_id"), ("column", "title"), ("relation", relation)]), Some(&first), Value::Null);
        assert_eq!((code, &found["message"]["rows"]), (200, &json!([{"title": mark, "users": {"id": second_id, "name": "Name b"}}])), "{found}");
        for hidden in ["email", "mobile", "permissions", "deactivated_reason", "electron_test_company_id", "password"] {
            let relation = format!(r#"[{{"table":"users","from":"created_by_id","to":"id","take":"row","column":"id,{hidden}"}}]"#);
            assert_eq!(refused(port, "GET", &with_query("/my/object-read/electron_test_doc", &[("owner", "shared_with_id"), ("relation", &relation)]), Some(&first), Value::Null), (400, format!("relation: column '{hidden}' of 'users' cannot be read")));
        }
    }

    // allowing it on admin update lets the admin set it; the owner still cannot
    access["PUT /admin/user-update"] = json!({"users": {"allowed_column": ["name", "electron_test_company_id"]}});
    deployment.access(&access.to_string());
    {
        let _server = deployment.serve_on(port, &url);
        let admin = root_token(port);
        let (code, row) = call(port, "PUT", "/admin/user-update", Some(&admin), json!({"id": first_id, "electron_test_company_id": 7}));
        assert_eq!((code, &row["message"]["electron_test_company_id"]), (200, &json!(7)), "{row}");
        assert_eq!(refused(port, "PUT", "/admin/user-update", Some(&admin), json!({"id": first_id, "email": "other@example.com"})), (400, "'email' is not accepted".to_string()));
        assert_eq!(refused(port, "PUT", "/my/profile-update", Some(&first), json!({"electron_test_company_id": 8})), (400, "'electron_test_company_id' is not accepted".to_string()));
        assert_eq!((company(first_id), company(second_id)), ("7".to_string(), "none".to_string()));
    }

    // removed from the file, a column stays in the database and is never answered: a written row, the profile, the admin's
    // reads; `session` and `password` never
    let doc = table(vec![json!("id"), column("created_by_id", "bigint", false, None), column("shared_with_id", "bigint", false, None), column("title", "text", true, None)]);
    deployment.schema(&schema(json!({"electron_test_doc": doc})).to_string());
    deployment.access(&json!({"POST /my/object-create/{table}": {"electron_test_doc": {}}, "PUT /my/object-update/{table}": {"electron_test_doc": {}}, "GET /my/object-read/{table}": {"electron_test_doc": {}}}).to_string());
    {
        let _server = deployment.serve_on(port, &url);
        let admin = root_token(port);
        let keys = |answer: &Value| {
            let mut keys = answer.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
            keys.sort();
            keys
        };
        let (code, made) = call(port, "POST", "/my/object-create/electron_test_doc", Some(&first), json!({"title": "kept"}));
        assert_eq!((code, keys(&made["message"])), (200, vec!["created_by_id".to_string(), "id".to_string(), "shared_with_id".to_string(), "title".to_string()]), "{made}");
        let (code, changed) = call(port, "PUT", "/my/object-update/electron_test_doc", Some(&first), json!({"id": made["message"]["id"], "title": "changed"}));
        assert!(code == 200 && !changed["message"].as_object().unwrap().contains_key("electron_test_old"), "{changed}");
        for (path, token) in [("/my/profile".to_string(), &first), (with_query("/admin/user-read", &[("filter", &json!([["id", "=", first_id]]).to_string())]), &admin)] {
            let (code, read) = call(port, "GET", &path, Some(token), Value::Null);
            let row = if read["message"]["rows"].is_array() { read["message"]["rows"][0].clone() } else { read["message"].clone() };
            assert!(code == 200 && row["id"] == json!(first_id), "{read}");
            for hidden in ["electron_test_company_id", "session", "password"] {
                assert!(!row.as_object().unwrap().contains_key(hidden), "{path}: {hidden}: {read}");
            }
        }
        assert_eq!(refused(port, "GET", "/admin/user-read?column=id,session", Some(&admin), Value::Null), (400, "column 'session' cannot be read".to_string()));
    }
    sql_on(&url, &users_delete(&format!("id IN ({first_id}, {second_id})")));
    sql_on(&url, CLEAN);
}

// Postgres refusals are answered alike by built-in and project SQL routes: a rule by name (unique,
// partial, exclusion, check), a null by column, a trigger in its words. Never 500.
#[test]
fn what_postgres_refuses_is_answered_alike_by_every_route() {
    let port = free_port();
    const CLEAN: &str = "DROP TABLE IF EXISTS electron_test_slot; DROP FUNCTION IF EXISTS electron_test_slot_guard(); DROP FUNCTION IF EXISTS electron_test_raise(text)";
    sql(CLEAN);
    let deployment = Deployment::new("refused");
    let mut slot = table(vec![json!("id"), column("created_by_id", "bigint", false, None), column("resource_id", "bigint", true, None), column("status", "smallint", true, Some("1")), column("code", "text", false, None)]);
    slot["unique"] = json!([{"column": ["code"]}, {"column": ["resource_id"], "where": "status = 1"}]);
    slot["check"] = json!({"electron_test_slot_resource_positive": "resource_id > 0"});
    let mut files = schema(json!({"electron_test_slot": slot}));
    // what the keys can't express is the file's own SQL, rerunnable
    files["sql"] = json!({
        "a_guard": "CREATE OR REPLACE FUNCTION electron_test_slot_guard() RETURNS trigger LANGUAGE plpgsql AS $f$ BEGIN IF NEW.code = 'forbidden' THEN RAISE EXCEPTION 'code % is not allowed', NEW.code; END IF; IF NEW.code = 'kept' THEN PERFORM electron_refuse(409, 'code kept is the rule''s'); END IF; RETURN NEW; END $f$",
        "b_trigger": "DROP TRIGGER IF EXISTS electron_test_slot_guard ON electron_test_slot; CREATE TRIGGER electron_test_slot_guard BEFORE INSERT OR UPDATE ON electron_test_slot FOR EACH ROW EXECUTE FUNCTION electron_test_slot_guard()",
        "d_raise": "CREATE OR REPLACE FUNCTION electron_test_raise(code text) RETURNS boolean LANGUAGE plpgsql AS $f$ BEGIN RAISE EXCEPTION 'raised %', code USING ERRCODE = code; END $f$",
        "c_exclude": "DO $$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'electron_test_slot_one_held') THEN ALTER TABLE electron_test_slot ADD CONSTRAINT electron_test_slot_one_held EXCLUDE USING btree (resource_id WITH =) WHERE (status = 2); END IF; END $$",
    });
    deployment.schema(&files.to_string());
    // the admin's object routes reach the table unless closed: no access to write
    let mut api: Value = api_unlogged();
    api["POST /slot"] = json!({"id": 1000, "is_unlogged": true, "sql": "slot_add", "is_one_row": true,
        "input": {"resource_id": {"datatype": "bigint"}, "status": {"datatype": "smallint"}, "code": {"datatype": "text"}}});
    api["POST /raise"] = json!({"id": 1001, "is_unlogged": true, "sql": "raise", "is_one_row": true, "input": {"code": {"datatype": "text"}}});
    deployment.api(&api.to_string());
    std::fs::create_dir_all(deployment.folder.join("sql")).unwrap();
    std::fs::write(deployment.folder.join("sql").join("raise.sql"), "SELECT electron_test_raise(:code) AS raised").unwrap();
    std::fs::write(deployment.folder.join("sql").join("slot_add.sql"), "INSERT INTO electron_test_slot (resource_id, status, code) VALUES (:resource_id, coalesce(:status, 1), :code) RETURNING id").unwrap();
    let _server = deployment.serve(port);
    let admin = root_token(port);
    // built-in create and project route must answer alike
    let both = |body: Value| {
        let built_in = refused(port, "POST", "/admin/object-create/electron_test_slot", Some(&admin), body.clone());
        let own = refused(port, "POST", "/slot", Some(&admin), body.clone());
        assert_eq!(built_in, own, "{body}");
        built_in
    };
    assert_eq!(call(port, "POST", "/admin/object-create/electron_test_slot", Some(&admin), json!({"resource_id": 1, "code": "a"})).0, 200);
    assert_eq!(call(port, "POST", "/slot", Some(&admin), json!({"resource_id": 2, "status": 2, "code": "b"})).0, 200);
    assert_eq!(both(json!({"resource_id": 5, "code": "a"})), (409, "already exists: electron_test_slot_code_unique".to_string()));
    // a partial unique rule's name ends with the hash of its condition
    assert_eq!(both(json!({"resource_id": 1, "code": "c"})), (409, "already exists: electron_test_slot_resource_id_unique_3f21aea8".to_string()));
    assert_eq!(both(json!({"resource_id": 2, "status": 2, "code": "d"})), (409, "conflicts with another row: electron_test_slot_one_held".to_string()));
    assert_eq!(both(json!({"resource_id": 0, "code": "e"})), (400, "check failed: electron_test_slot_resource_positive".to_string()));
    assert_eq!(both(json!({"code": "f"})), (400, "'resource_id' cannot be null".to_string()));
    assert_eq!(both(json!({"resource_id": 9, "code": "forbidden"})), (400, "code forbidden is not allowed".to_string()));
    // a trigger's electron_refuse: its code and words; a list and an import name the row and line it refused
    assert_eq!(both(json!({"resource_id": 9, "code": "kept"})), (409, "code kept is the rule's".to_string()));
    assert_eq!(refused(port, "POST", "/admin/object-create/electron_test_slot", Some(&admin), json!({"obj_list": [{"resource_id": 11, "code": "x1"}, {"resource_id": 12, "code": "kept"}]})), (409, "obj_list row 2: code kept is the rule's".to_string()));
    let (code, said) = send(port, "POST", "/admin/object-import-create/electron_test_slot", &[("Authorization", &format!("Bearer {admin}")), ("Content-Type", "text/csv")], "resource_id,code\n11,x1\n12,kept\n");
    assert_eq!((code, said.as_str()), (409, r#"{"status":0,"message":"line 3: code kept is the rule's"}"#));
    // a value past its datatype: refused before Postgres, alike
    assert_eq!(both(json!({"resource_id": 9, "status": 99999, "code": "g"})), (400, "'status' must be a whole number (smallint)".to_string()));
    // a statement stopped, rows locked, a row still referenced, a change at the same moment: by Postgres's code
    for (code, status, message) in [
        ("57014", 504, "the database took too long and the statement was stopped: narrow the request"),
        ("55P03", 503, "the rows are locked by another change: try again"),
        ("23503", 409, "rows of another table still belong to it: a foreign key"),
        ("40001", 409, "another change was made at the same moment: try again"),
        ("40P01", 409, "another change was made at the same moment: try again"),
    ] {
        assert_eq!(refused(port, "POST", "/raise", Some(&admin), json!({"code": code})), (status, message.to_string()), "{code}");
    }
    // updates meet the same rules: trigger and exclusion
    let id = sql("SELECT id FROM electron_test_slot WHERE code = 'a'")[0].parse::<i64>().unwrap();
    assert_eq!(refused(port, "PUT", "/admin/object-update/electron_test_slot", Some(&admin), json!({"id": id, "code": "forbidden"})), (400, "code forbidden is not allowed".to_string()));
    assert_eq!(refused(port, "PUT", "/admin/object-update/electron_test_slot", Some(&admin), json!({"id": id, "resource_id": 2, "status": 2})), (409, "conflicts with another row: electron_test_slot_one_held".to_string()));
    assert_eq!(sql("SELECT count(*) FROM electron_test_slot"), ["2"]);
    drop(_server);

    // the project's words for its rules, one map by constraint name: a unique rule, a check, a rule made in `sql`; the code is kept
    let mut worded = files.clone();
    worded["message"] = json!({"electron_test_slot_code_unique": "that code is taken", "electron_test_slot_resource_positive": "a resource is a positive number", "electron_test_slot_one_held": "the resource is already held"});
    deployment.schema(&worded.to_string());
    deployment.api(&api.to_string());
    let _server = deployment.serve(port);
    let admin = root_token(port);
    let both = |body: Value| {
        let built_in = refused(port, "POST", "/admin/object-create/electron_test_slot", Some(&admin), body.clone());
        assert_eq!(built_in, refused(port, "POST", "/slot", Some(&admin), body.clone()), "{body}");
        built_in
    };
    assert_eq!(both(json!({"resource_id": 5, "code": "a"})), (409, "that code is taken".to_string()));
    assert_eq!(both(json!({"resource_id": 1, "code": "c"})), (409, "already exists: electron_test_slot_resource_id_unique_3f21aea8".to_string()));
    assert_eq!(both(json!({"resource_id": 2, "status": 2, "code": "d"})), (409, "the resource is already held".to_string()));
    assert_eq!(both(json!({"resource_id": 0, "code": "e"})), (400, "a resource is a positive number".to_string()));
    // an empty message stops the start
    worded["message"] = json!({"electron_test_slot_code_unique": "taken", "electron_test_slot_one_held": " "});
    deployment.schema(&worded.to_string());
    deployment.api(&api.to_string());
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains("message 'electron_test_slot_one_held' is empty") && !message.contains("electron_test_slot_code_unique"), "got: {message}");
    drop(_server);
    sql(CLEAN);
}

// `is_read_only` refuses every write of a user row like any table write: 403, same words.
#[test]
fn a_read_only_server_refuses_every_write_of_a_user_the_same_way() {
    let port = free_port();
    let mut deployment = Deployment::new("read_only_users");
    deployment.schema(SCHEMA_EMPTY);
    // messages on; a SQL route that writes, and one that only refuses
    let mut api: Value = api_unlogged();
    for (key, entry) in api.as_object_mut().unwrap() {
        if key.contains(" /my/message-") {
            entry["is_off"] = json!(false);
        }
    }
    api["GET /refuse"] = json!({"id": 1000, "is_public": true, "is_unlogged": true, "sql": "refuse", "is_one_row": true});
    api["POST /write"] = json!({"id": 1001, "is_unlogged": true, "sql": "write", "is_one_row": true});
    deployment.api(&api.to_string());
    std::fs::create_dir_all(deployment.folder.join("sql")).unwrap();
    std::fs::write(deployment.folder.join("sql").join("refuse.sql"), "SELECT 1 AS found WHERE (SELECT electron_refuse(404, 'nothing is here'))").unwrap();
    std::fs::write(deployment.folder.join("sql").join("write.sql"), "INSERT INTO test (title, created_by_id) VALUES ('electron_test_read_only', :caller) RETURNING id").unwrap();
    // tables must exist before a server that applies nothing starts
    deployment.starts(port);
    // a database that takes no write (a read replica) stops a start that would write
    let url = postgres_url();
    let replica = format!("{url}{}options=-c%20default_transaction_read_only%3Don", if url.contains('?') { '&' } else { '?' });
    let (code, said) = deployment.stops(&replica);
    assert_eq!((code, said.as_str()), (Some(1), "electron: 'server.is_read_only' is false but the database is read-only (a replica or a read-only login): set it to true\n"));
    deployment.is_read_only = true;
    let _server = deployment.serve(port);
    let nothing = (403, "nothing is written here (server.is_read_only)".to_string());
    // login only reads, so it works; signup writes
    let admin = root_token(port);
    assert_eq!(refused(port, "POST", "/signup", None, json!({"username": "electron_test_read_only", "password": "password-1", "role": 2})), nothing);
    assert_eq!(call(port, "GET", "/my/profile", Some(&admin), Value::Null).0, 200);
    for (method, path, body) in [
        ("PUT", "/my/profile-update", json!({"name": "x"})),
        ("PUT", "/my/username-update", json!({"password_current": root_password(), "username": "electron_test_read_only"})),
        ("PUT", "/my/password-update", json!({"password_current": root_password(), "password": "password-2"})),
        ("PUT", "/my/account-deactivate", json!({"password_current": root_password(), "reason": "x"})),
        ("POST", "/my/logout", json!({})),
        ("POST", "/admin/user-create", json!({"username": "electron_test_read_only", "password": "password-1", "role": 2})),
        ("PUT", "/admin/user-update", json!({"id": 1, "name": "x"})),
        ("PUT", "/admin/user-password-update", json!({"id": 1, "password": "password-2"})),
        ("PUT", "/admin/user-deactivate", json!({"id": 1, "reason": "x"})),
        ("PUT", "/admin/user-activate", json!({"id": 1})),
        ("PUT", "/admin/user-logout", json!({"id": 1})),
        ("POST", "/my/object-create/test", json!({"title": "x"})),
        // a route in SQL: Postgres refuses the write; message writes are Electron's statements, refused first, even a
        // message to oneself (root is user 1)
        ("POST", "/write", json!({})),
        ("POST", "/my/message-send", json!({"receiver_id": 2, "body": "x"})),
        ("POST", "/my/message-send", json!({"receiver_id": 1, "body": "x"})),
        ("PUT", "/my/message-mark-read", json!({"user_id": 2})),
        ("DELETE", "/my/message-thread-delete?user_id=2", Value::Null),
    ] {
        assert_eq!(refused(port, method, path, Some(&admin), body), nothing, "{method} {path}");
    }
    // a statement still refuses in its own words: `electron_refuse` was made by the applying server, and
    // a refusal writes nothing
    assert_eq!(refused(port, "GET", "/refuse", None, Value::Null), (404, "nothing is here".to_string()));
    assert_eq!(sql("SELECT count(*) FROM users WHERE username = 'electron_test_read_only'"), ["0"]);
}

// Two servers starting at once both start: on a new database the second to write the root user finds it there and goes on;
// on a changed schema.json each change is made once.
#[test]
fn two_servers_that_start_at_once_both_start() {
    let ports = [free_port(), free_port()];
    sql("DROP SCHEMA IF EXISTS electron_test_twice CASCADE");
    sql("CREATE SCHEMA electron_test_twice");
    let url = postgres_url();
    let fresh = format!("{url}{}options=-c%20search_path%3Delectron_test_twice", if url.contains('?') { '&' } else { '?' });
    let deployment = Deployment::new("twice");
    deployment.schema(SCHEMA_EMPTY);
    let both = || {
        let mut servers: Vec<Server> = ports.iter().map(|port| spawn(&mut deployment.command(&fresh), *port)).collect();
        for (port, server) in ports.iter().zip(servers.iter_mut()) {
            wait_until_listening(*port, server);
        }
    };
    both();
    assert_eq!(sql("SELECT count(*) FROM electron_test_twice.users WHERE id = 1"), ["1"]);
    // a changed schema.json applied by both at once: a column, a unique rule and an index added once
    // added to Electron's `test`, as a project adds to one of Electron's tables
    let changed = json!({"table": {"test": {"column": [column("twice", "text", false, None)], "unique": [{"column": ["twice"]}], "index": [{"method": "btree", "on": "twice, id"}]}}});
    deployment.schema(&changed.to_string());
    both();
    assert_eq!(sql("SELECT count(*) FROM pg_indexes WHERE schemaname = 'electron_test_twice' AND tablename = 'test' AND indexdef LIKE '%(twice%'"), ["2"]);
    sql("DROP SCHEMA electron_test_twice CASCADE");
}

// A schedule's minute runs once however many servers wake on it: each run is a job_run row unique by
// (job, slot), so the second server's insert takes nothing. Up to a minute: it waits for the next one.
#[test]
fn a_scheduled_minute_is_run_by_one_server_of_several() {
    let mut deployment = Deployment::new("job_schedule");
    deployment.schema(SCHEMA_EMPTY);
    deployment.setting = vec![("job.job_run_cleanup.schedule", json!("every 1m"))];
    let after = sql("SELECT coalesce(max(id), 0) FROM job_run")[0].clone();
    let _one = deployment.serve(free_port());
    let _two = deployment.serve(free_port());
    let runs = || sql(&format!("SELECT slot::text || ' ' || started_by || ' ' || status FROM job_run WHERE job = 'job_run_cleanup' AND id > {after} AND slot IS NOT NULL AND finished_at IS NOT NULL ORDER BY id"));
    let start = Instant::now();
    while runs().is_empty() {
        assert!(start.elapsed() < Duration::from_secs(70), "no scheduled run within a minute");
        std::thread::sleep(Duration::from_millis(200));
    }
    // the other server had its chance in the same second
    std::thread::sleep(Duration::from_secs(2));
    let first = runs()[0].clone();
    assert!(first.ends_with(" 1 2"), "{first}");
    let slot = first.rsplitn(3, ' ').nth(2).unwrap().to_string();
    assert_eq!(sql(&format!("SELECT count(*) FROM job_run WHERE job = 'job_run_cleanup' AND slot = '{slot}'")), ["1"]);
}

// A table's `where` in a route's access holds on every call, whatever the caller sends; group and export take the read's.
// A write's where takes its values as parameters (a quote stays a value). The /my routes reach their own: activate what the
// caller deactivated, import a file; a group by a time step; a relation's row in an order.
#[test]
fn a_where_holds_on_every_call_and_the_my_routes_reach_their_own() {
    let port = free_port();
    let deployment = Deployment::new("object_where");
    deployment.schema(SCHEMA_EMPTY);
    let mut access = access_whole();
    access["GET /public/object-read/{table}"] = json!({"test": {"allowed_column": ["id", "title", "code"], "where": [["status", "=", 2], ["created_at", "<=", "now"]]}});
    access["PUT /my/object-update/{table}"] = json!({"test": {"where": [["status", "=", 1]], "blocked_column": ["status"]}});
    let kept = json!({"test": {"where": [["title", "!=", "it's kept"]]}});
    access["DELETE /my/object-delete/{table}"] = kept.clone();
    access["POST /admin/object-import-delete/{table}"] = kept;
    deployment.access(&access.to_string());
    let _server = deployment.serve(port);
    let document: Value = serde_json::from_str(&request(port, "GET", "/openapi.json").1).expect("the API list is JSON");
    let delete_input: Vec<(Value, Value)> = document["paths"]["/my/object-delete/{table}"]["delete"]["parameters"].as_array().unwrap().iter().map(|parameter| (parameter["name"].clone(), parameter["required"].clone())).collect();
    assert_eq!(delete_input, [(json!("table"), json!(true)), (json!("id"), json!(true)), (json!("owner"), json!(false))]);
    let mark = mark("electron_test_where");
    let signup = |name: &str| user_made(port, &format!("{mark}_{name}"));
    let ((first, first_id), (second, second_id)) = (signup("a"), signup("b"));
    let admin = root_token(port);
    let make = |token: &str, title: &str, status: i64| call(port, "POST", "/my/object-create/test", Some(token), json!({"title": title, "code": mark, "status": status})).1["message"]["id"].as_i64().expect("the row is created");
    let (open, shown, shown_too) = (make(&first, "open", 1), make(&first, "shown", 2), make(&first, "shown too", 2));
    make(&second, "theirs", 2);
    let titles = |path: &str, token: Option<&str>| {
        let (code, answer) = call(port, "GET", path, token, Value::Null);
        assert_eq!(code, 200, "{answer}");
        let mut found: Vec<String> = answer["message"]["rows"].as_array().unwrap().iter().filter(|row| row["code"] == json!(mark) || row.get("code").is_none()).map(|row| row["title"].as_str().unwrap_or_default().to_string()).collect();
        found.sort();
        found
    };
    let marked = format!(r#"[["code","=","{mark}"]]"#);

    // public read: the where holds with no filter, with the caller's filter, and against one contradicting it
    assert_eq!(titles("/public/object-read/test?limit=1000", None), ["shown", "shown too", "theirs"]);
    assert_eq!(titles(&with_query("/public/object-read/test", &[("filter", &marked)]), None), ["shown", "shown too", "theirs"]);
    assert!(titles(&with_query("/public/object-read/test", &[("filter", &format!(r#"[["code","=","{mark}"],["title","=","open"]]"#))]), None).is_empty());
    assert_eq!(titles(&with_query("/public/object-read/test", &[("filter", &format!(r#"[{{"or":[["title","=","open"],["code","=","{mark}"]]}}]"#))]), None), ["shown", "shown too", "theirs"]);
    // its column filters, it is never answered or asked for
    assert_eq!(refused(port, "GET", &with_query("/public/object-read/test", &[("filter", r#"[["status","=",1]]"#)]), None, Value::Null), (400, "column 'status' cannot be read".to_string()));
    // group and export take the read's rule, its where too
    let (code, counted) = call(port, "GET", &with_query("/public/object-group/test", &[("group", "title"), ("filter", &marked)]), None, Value::Null);
    assert_eq!(code, 200, "{counted}");
    let mut grouped: Vec<String> = counted["message"]["rows"].as_array().unwrap().iter().map(|row| row["title"].as_str().unwrap().to_string()).collect();
    grouped.sort();
    assert_eq!(grouped, ["shown", "shown too", "theirs"]);
    let (code, file) = request(port, "GET", &with_query("/public/object-export/test", &[("filter", &marked), ("column", "title")]));
    assert!(code == 200 && file.lines().count() == 4 && !file.contains("open"), "{file}");

    // a write's where: a row outside it is not found
    assert_eq!(call(port, "PUT", "/my/object-update/test", Some(&first), json!({"id": open, "description": "changed"})).0, 200);
    assert_eq!(refused(port, "PUT", "/my/object-update/test", Some(&first), json!({"id": shown, "description": "changed"})), (404, "row not found".to_string()));

    // group by a time step, named as written
    let (code, counted) = call(port, "GET", &with_query("/my/object-group/test", &[("group", "created_at:day"), ("filter", &marked)]), Some(&first), Value::Null);
    assert_eq!(code, 200, "{counted}");
    let day = &counted["message"]["rows"][0];
    assert!(day["count"] == json!(3) && day["created_at:day"].as_str().is_some_and(|start| start.contains("T00:00:00")), "{counted}");

    // a relation's row in the order named (the caller's own rows, under /my)
    let related = |order: &str| {
        let relation = json!([{"table": "test", "from": "code", "to": "code", "take": "row", "column": "title", "as": "first", "order": order}]).to_string();
        let (code, answer) = call(port, "GET", &with_query("/my/object-read/test", &[("filter", &format!(r#"[["id","=",{open}]]"#)), ("relation", &relation)]), Some(&first), Value::Null);
        assert_eq!(code, 200, "{answer}");
        answer["message"]["rows"][0]["first"]["title"].as_str().unwrap().to_string()
    };
    assert_eq!((related("title"), related("title desc")), ("open".to_string(), "shown too".to_string()));

    // /my activate: only rows the caller deactivated
    assert_eq!(call(port, "PUT", "/my/object-deactivate/test", Some(&first), json!({"id": [shown]})).1["message"], json!({"deactivated": 1}));
    assert_eq!(call(port, "PUT", "/admin/object-deactivate/test", Some(&admin), json!({"id": [shown_too]})).1["message"], json!({"deactivated": 1}));
    assert_eq!(refused(port, "PUT", "/my/object-activate/test", Some(&first), json!({"id": [shown, shown_too]})), (404, "1 of 2 rows not found or not deactivated: nothing is changed".to_string()));
    assert_eq!(refused(port, "PUT", "/my/object-activate/test", Some(&second), json!({"id": [shown]})), (404, "row not found or not deactivated".to_string()));
    assert_eq!(call(port, "PUT", "/my/object-activate/test", Some(&first), json!({"id": [shown]})).1["message"], json!({"activated": 1}));
    assert_eq!(sql(&format!("SELECT count(*) FROM test WHERE code = '{mark}' AND deactivated_at IS NULL")), ["3"]);

    // /my import: rows the caller creates; an owner column of Electron's is not taken
    let import = |token: &str, csv: &str| {
        let (code, text) = send(port, "POST", "/my/object-import-create/test", &[("Authorization", &format!("Bearer {token}")), ("Content-Type", "text/csv")], csv);
        (code, serde_json::from_str::<Value>(&text).unwrap()["message"].clone())
    };
    assert_eq!(import(&first, &format!("title,code\nimported,{mark}\n")), (200, json!({"created": 1})));
    assert_eq!(sql(&format!("SELECT created_by_id FROM test WHERE code = '{mark}' AND title = 'imported'")), [first_id.to_string()]);
    assert_eq!(import(&first, &format!("title,code,created_by_id\nx,{mark},{second_id}\n")), (400, json!("'created_by_id' is not accepted")));

    // a delete's where, its value with a quote a parameter: the row outside it is not found, by the route or the admin's import
    let kept = make(&first, "it's kept", 1);
    let imported = sql(&format!("SELECT id FROM test WHERE code = '{mark}' AND title = 'imported'"))[0].clone();
    let delete = |query: &str| call(port, "DELETE", &format!("/my/object-delete/test?{query}"), Some(&first), Value::Null);
    assert_eq!(refused(port, "DELETE", "/my/object-delete/test", Some(&first), Value::Null), (400, "'id' is required".to_string()));
    assert_eq!(delete(&format!("id={kept}")), (404, json!({"status": 0, "message": "row not found"})));
    let (code, text) = send(port, "POST", "/admin/object-import-delete/test", &[("Authorization", &format!("Bearer {admin}")), ("Content-Type", "text/csv")], &format!("id\n{kept}\n"));
    assert!(code == 404 && text.contains("1 of 1 rows not found: nothing is deleted"), "{text}");
    assert_eq!(delete(&format!("id={open},{shown},{shown_too},{imported}")).1["message"], json!({"deleted": 4}));
    assert_eq!(sql(&format!("SELECT title FROM test WHERE code = '{mark}' ORDER BY title")), ["it's kept", "theirs"]);

    sql(&format!("DELETE FROM test WHERE code = '{mark}'"));
    sql(&users_delete(&format!("id IN ({first_id}, {second_id})")));
}

// `check_sql` on one of Electron's routes: the project's statement decides whether the work runs; checked at start. On a write
// of rows (create, update, import) it is asked of each row, `:<column>` the row's value: messages between users.
#[test]
fn a_check_in_sql_decides_whether_a_route_runs() {
    let port = free_port();
    const ROUTE: &str = "POST /my/object-create/{table}";
    let deployment = Deployment::new("check_sql");
    deployment.schema(SCHEMA_LETTER);
    let mut api: Value = api_unlogged();
    for route in [ROUTE, "PUT /my/object-update/{table}", "POST /my/object-import-create/{table}"] {
        api[route]["check_sql"] = json!("message_check");
        api[route]["access"] = json!({"letter": {}});
    }
    deployment.api(&api.to_string());
    let folder = deployment.folder.join("sql");
    std::fs::create_dir_all(&folder).unwrap();
    let stops_saying = |text: Option<&str>, said: &str| {
        if let Some(text) = text {
            std::fs::write(folder.join("message_check.sql"), text).unwrap();
        }
        let (code, error) = deployment.stops(&postgres_url());
        assert!(code == Some(1) && error.contains(said), "{error}");
    };
    stops_saying(None, "'POST /my/object-create/{table}': 'sql/message_check.sql' cannot be read");
    stops_saying(Some("SELECT :nothing IS NULL"), "'POST /my/object-create/{table}': 'sql/message_check.sql': :nothing is not in the route's input, a column of a row the route writes, :caller or :role");
    stops_saying(Some("SELECT 1"), "'POST /my/object-create/{table}': 'sql/message_check.sql' is its check_sql, which answers one row of one boolean column (SELECT ... AS is_allowed)");
    stops_saying(Some("SELECT :received_by_id > 0, true"), "'POST /my/object-create/{table}': 'sql/message_check.sql' is its check_sql, which answers one row of one boolean column (SELECT ... AS is_allowed)");
    stops_saying(Some("SELECT :file IS NULL"), "'POST /my/object-import-create/{table}': 'sql/message_check.sql' is a check of each row the file holds: it reads the rows' columns, never the file");
    // the route's input (`:table`), the caller, and each row's values (`:received_by_id`)
    std::fs::write(folder.join("message_check.sql"), "SELECT CASE\n  WHEN :table = 'letter' AND EXISTS (SELECT 1 FROM users WHERE id = :caller AND name = 'quiet') THEN electron_refuse(403, 'this user sends no messages')\n  WHEN :table = 'letter' AND :received_by_id = :caller THEN electron_refuse(400, 'a message goes to another user')\n  ELSE :table <> 'letter' OR NOT EXISTS (SELECT 1 FROM users WHERE id IN (:caller, :received_by_id) AND name = 'blocked') END AS is_allowed\n").unwrap();
    let _server = deployment.serve(port);
    let document: Value = serde_json::from_str(&request(port, "GET", "/openapi.json").1).expect("the API list is JSON");
    assert_eq!(document["paths"]["/my/object-create/{table}"]["post"]["x-check-sql"], json!("message_check"));
    let mark = mark("electron_test_check");
    let signup = |name: &str| {
        let (token, id) = user_made(port, &format!("{mark}_{name}"));
        assert_eq!(call(port, "PUT", "/my/profile-update", Some(&token), json!({"name": name})).0, 200);
        (token, id)
    };
    let ((open, open_id), (blocked, blocked_id), (quiet, quiet_id)) = (signup("open"), signup("blocked"), signup("quiet"));
    let send = |token: &str, body: Value| call(port, "POST", "/my/object-create/letter", Some(token), body);
    let (code, sent) = send(&open, json!({"received_by_id": quiet_id, "description": "hi"}));
    assert_eq!(code, 200, "{sent}");
    assert_eq!(send(&open, json!({"received_by_id": blocked_id, "description": "hi"})), (403, json!({"status": 0, "message": "not allowed"})));
    assert_eq!(send(&blocked, json!({"received_by_id": open_id, "description": "hi"})), (403, json!({"status": 0, "message": "not allowed"})));
    assert_eq!(send(&quiet, json!({"received_by_id": open_id, "description": "hi"})), (403, json!({"status": 0, "message": "this user sends no messages"})));
    assert_eq!(send(&open, json!({"received_by_id": open_id, "description": "hi"})), (400, json!({"status": 0, "message": "a message goes to another user"})));
    // each row of a list: one refused writes none, named by its place
    assert_eq!(send(&open, json!({"obj_list": [{"received_by_id": quiet_id, "description": "a"}, {"received_by_id": blocked_id, "description": "b"}]})), (403, json!({"status": 0, "message": "obj_list row 2: not allowed"})));
    // the route's own checks of the body come first; a column not sent is null to the check
    assert_eq!(send(&open, json!({"received_by_id": quiet_id, "nothing": 1})).0, 400);
    assert_eq!(send(&open, json!({"description": "hi"})).0, 400);
    // an update's rows and an import's lines alike
    let message = sent["message"]["id"].as_i64().unwrap();
    assert_eq!(call(port, "PUT", "/my/object-update/letter", Some(&open), json!({"id": message, "received_by_id": blocked_id})), (403, json!({"status": 0, "message": "not allowed"})));
    assert_eq!(call(port, "PUT", "/my/object-update/letter", Some(&open), json!({"id": message, "description": "edited"})).0, 200);
    let import = |text: &str| send_file(port, "/my/object-import-create/letter", &open, text);
    let (code, text) = import(&format!("received_by_id,description\n{quiet_id},a\n{blocked_id},b\n"));
    assert!(code == 403 && text.contains("line 3: not allowed"), "{text}");
    assert_eq!(import(&format!("received_by_id,description\n{quiet_id},a\n")).0, 200);
    assert_eq!(sql(&format!("SELECT count(*) FROM letter WHERE created_by_id IN ({open_id}, {blocked_id}, {quiet_id})")), ["2"]);

    sql(&format!("DELETE FROM letter WHERE created_by_id IN ({open_id}, {blocked_id}, {quiet_id}) OR received_by_id IN ({open_id}, {blocked_id}, {quiet_id})"));
    sql(&users_delete(&format!("id IN ({open_id}, {blocked_id}, {quiet_id})")));
}

// a CSV file sent by a user
fn send_file(port: u16, path: &str, token: &str, text: &str) -> (u16, String) {
    send(port, "POST", path, &[("Authorization", &format!("Bearer {token}")), ("Content-Type", "text/csv")], text)
}

// The hand-in recipe: a submission names its assignment, checked against the student's enrolment by check_sql (no
// parent_owner: the first step of the teacher's owner path is the project's check); the teacher reads it by that path.
#[test]
fn a_row_addressed_to_another_is_checked_by_the_routes_check() {
    let port = free_port();
    const CLEAN: &str = "DROP TABLE IF EXISTS electron_test_handin_submission, electron_test_handin_assignment, electron_test_handin_enrolment, electron_test_handin_course";
    sql(CLEAN);
    let deployment = Deployment::new("handin");
    let index = |column: &str| json!([{"method": "btree", "on": column}]);
    deployment.schema(&schema(json!({
        "electron_test_handin_course": {"column": ["id", "created_by_id", column("teacher_id", "bigint", true, None)]},
        "electron_test_handin_enrolment": {"column": ["id", "created_by_id", column("course_id", "bigint", true, None), column("student_id", "bigint", true, None)], "index": index("course_id"), "parent": [{"column": "course_id", "table": "electron_test_handin_course"}]},
        "electron_test_handin_assignment": {"column": ["id", "created_by_id", column("course_id", "bigint", true, None)], "index": index("course_id"), "parent": [{"column": "course_id", "table": "electron_test_handin_course"}]},
        "electron_test_handin_submission": {"column": ["id", "created_by_id", column("assignment_id", "bigint", true, None), column("answer", "text", true, None)], "index": index("assignment_id"), "parent": [{"column": "assignment_id", "table": "electron_test_handin_assignment"}]}
    })).to_string());
    let mut api: Value = api_unlogged();
    api["POST /my/object-create/{table}"]["check_sql"] = json!("handin_check");
    deployment.api(&api.to_string());
    let path = json!({"owner_column": ["created_by_id", "assignment_id.course_id.teacher_id"]});
    let mut access = access_whole();
    access["GET /my/object-read/{table}"] = json!({"electron_test_handin_submission": path});
    access["POST /my/object-create/{table}"] = json!({"electron_test_handin_submission": {}});
    deployment.access(&access.to_string());
    std::fs::create_dir_all(deployment.folder.join("sql")).unwrap();
    std::fs::write(deployment.folder.join("sql").join("handin_check.sql"), "SELECT EXISTS (SELECT 1 FROM electron_test_handin_assignment a JOIN electron_test_handin_enrolment e ON e.course_id = a.course_id WHERE a.id = :assignment_id AND e.student_id = :caller) AS is_allowed\n").unwrap();
    let _server = deployment.serve(port);
    let mark = mark("electron_test_handin");
    let ((teacher, teacher_id), (student, student_id), (other, other_id)) = (user_made(port, &format!("{mark}_t")), user_made(port, &format!("{mark}_s")), user_made(port, &format!("{mark}_o")));
    let course = sql(&format!("INSERT INTO electron_test_handin_course (created_by_id, teacher_id) VALUES (1, {teacher_id}) RETURNING id"))[0].clone();
    sql(&format!("INSERT INTO electron_test_handin_enrolment (created_by_id, course_id, student_id) VALUES (1, {course}, {student_id})"));
    let assignment = sql(&format!("INSERT INTO electron_test_handin_assignment (created_by_id, course_id) VALUES ({teacher_id}, {course}) RETURNING id"))[0].parse::<i64>().unwrap();
    let hand_in = |token: &str| call(port, "POST", "/my/object-create/electron_test_handin_submission", Some(token), json!({"assignment_id": assignment, "answer": "42"}));
    assert_eq!(hand_in(&other), (403, json!({"status": 0, "message": "not allowed"})));
    let (code, made) = hand_in(&student);
    assert_eq!(code, 200, "{made}");
    let rows = |token: &str, owner: &str| call(port, "GET", &format!("/my/object-read/electron_test_handin_submission?column=answer&owner={owner}"), Some(token), Value::Null).1["message"]["rows"].clone();
    assert_eq!(rows(&teacher, "assignment_id.course_id.teacher_id"), json!([{"answer": "42"}]));
    assert_eq!((rows(&student, "created_by_id"), rows(&other, "created_by_id")), (json!([{"answer": "42"}]), json!([])));

    sql(CLEAN);
    sql(&users_delete(&format!("id IN ({teacher_id}, {student_id}, {other_id})")));
}

// Owner through parents, a sent parent the caller owns, blocked columns by owner, owner-only columns, and the change log:
// a school (course <- assignment <- submission), a tracker issue.
#[test]
fn whose_row_it_is_reaches_through_parents_and_changes_are_logged() {
    let port = free_port();
    const CLEAN: &str = "DROP TABLE IF EXISTS electron_test_submission, electron_test_assignment, electron_test_course, electron_test_issue";
    // made by the first start
    const LOG_CLEAN: &str = "DELETE FROM log_change WHERE table_name LIKE 'electron_test_%'";
    sql(CLEAN);
    let deployment = Deployment::new("owner_path");
    let index = |column: &str| json!([{"method": "btree", "on": column}]);
    let tables = |is_logged: bool| {
        let mut tables = json!({
            "electron_test_course": {"column": ["id", "created_by_id", column("teacher_id", "bigint", false, None)]},
            "electron_test_assignment": {"column": ["id", "created_by_id", column("course_id", "bigint", true, None), column("title", "text", false, None)], "index": index("course_id"), "parent": [{"column": "course_id", "table": "electron_test_course"}]},
            "electron_test_submission": {"column": ["id", "created_by_id", column("assignment_id", "bigint", true, None), column("grade", "integer", false, None)], "index": index("assignment_id"), "parent": [{"column": "assignment_id", "table": "electron_test_assignment"}]},
            "electron_test_issue": {"column": ["id", "created_by_id", "updated_at", "updated_by_id", column("assignee_id", "bigint", false, None), column("title", "text", false, None), column("status", "smallint", false, None)]}
        });
        if is_logged {
            tables["electron_test_submission"]["is_log_change"] = json!(true);
            tables["electron_test_issue"]["is_log_change"] = json!(true);
        }
        schema(tables).to_string()
    };
    deployment.schema(&tables(true));
    let teaching = json!({"owner_column": ["created_by_id", "assignment_id.course_id.teacher_id"]});
    let issue = json!({"owner_column": ["created_by_id", "assignee_id"]});
    let mut access = access_whole();
    access["GET /my/object-read/{table}"] = json!({"electron_test_submission": teaching, "electron_test_issue": issue});
    access["POST /my/object-create/{table}"] = json!({"electron_test_assignment": {"parent_owner": {"course_id": "teacher_id"}}, "electron_test_issue": {}});
    access["POST /my/object-import-create/{table}"] = json!({"electron_test_assignment": {"parent_owner": {"course_id": "teacher_id"}}});
    // the first step of an owner path is never moved by its row's owner: blocked (or a parent_owner), else the start stops
    access["PUT /my/object-update/{table}"] = json!({"electron_test_submission": {"owner_column": ["created_by_id", "assignment_id.course_id.teacher_id"], "blocked_column": ["assignment_id"]}, "electron_test_issue": issue});
    access["DELETE /my/object-delete/{table}"] = json!({"electron_test_issue": {}});
    // an admin read reaches log_change only where written
    access["GET /admin/object-read/{table}"]["log_change"] = json!({});
    deployment.access(&access.to_string());
    let server = deployment.serve(port);
    sql(LOG_CLEAN);
    let mark = mark("electron_test_owner");
    let signup = |name: &str| user_made(port, &format!("{mark}_{name}"));
    let ((teacher, teacher_id), (student, student_id)) = (signup("teacher"), signup("student"));
    let course = sql(&format!("INSERT INTO electron_test_course (created_by_id, teacher_id) VALUES (1, {teacher_id}) RETURNING id"))[0].parse::<i64>().unwrap();

    // a sent course must be one the caller teaches; another's answers as a missing one
    assert_eq!(refused(port, "POST", "/my/object-create/electron_test_assignment", Some(&student), json!({"course_id": course, "title": "x"})), (404, "'course_id' names no row of 'electron_test_course' that is yours".to_string()));
    assert_eq!(refused(port, "POST", "/my/object-create/electron_test_assignment", Some(&teacher), json!({"obj_list": [{"course_id": course}, {"course_id": course + 1000}]})), (404, "'course_id' names no row of 'electron_test_course' that is yours".to_string()));
    let import = |token: &str, file: &str| send(port, "POST", "/my/object-import-create/electron_test_assignment", &[("Authorization", &format!("Bearer {token}"))], file);
    let (code, text) = import(&student, &format!("course_id,title\n{course},a\n"));
    assert!(code == 404 && text.contains("'course_id' names no row of 'electron_test_course' that is yours"), "{text}");
    let (code, text) = import(&teacher, &format!("course_id,title\n{course},a\n{course},b\n"));
    assert_eq!(code, 200, "{text}");
    let (code, made) = call(port, "POST", "/my/object-create/electron_test_assignment", Some(&teacher), json!({"course_id": course, "title": "essay"}));
    assert_eq!(code, 200, "{made}");
    let assignment = made["message"]["id"].as_i64().unwrap();
    // the student's submission: theirs by created_by_id, the teacher's through the assignment's course (made by a
    // project's checked route: a /my create taking assignment_id unchecked stops the start)
    let submission = sql(&format!("INSERT INTO electron_test_submission (created_by_id, assignment_id) VALUES ({student_id}, {assignment}) RETURNING id"))[0].parse::<i64>().unwrap();
    let rows = |token: &str, path: &str| call(port, "GET", path, Some(token), Value::Null).1["message"]["rows"].clone();
    assert_eq!(rows(&student, "/my/object-read/electron_test_submission?column=id"), json!([{"id": submission}]));
    assert_eq!(rows(&teacher, "/my/object-read/electron_test_submission?column=id"), json!([]));
    assert_eq!(rows(&teacher, "/my/object-read/electron_test_submission?column=id&owner=assignment_id.course_id.teacher_id"), json!([{"id": submission}]));
    assert_eq!(rows(&student, "/my/object-read/electron_test_submission?column=id&owner=assignment_id.course_id.teacher_id"), json!([]));
    assert_eq!(refused(port, "PUT", "/my/object-update/electron_test_submission", Some(&teacher), json!({"id": submission, "grade": 9})), (404, "row not found".to_string()));
    let (code, graded) = call(port, "PUT", "/my/object-update/electron_test_submission?owner=assignment_id.course_id.teacher_id", Some(&teacher), json!({"id": submission, "grade": 9}));
    assert_eq!((code, &graded["message"]["grade"]), (200, &json!(9)), "{graded}");

    // the assignee changes the status, the creator the title
    let issue = call(port, "POST", "/my/object-create/electron_test_issue", Some(&teacher), json!({"assignee_id": student_id, "title": "broken", "status": 1})).1["message"]["id"].as_i64().unwrap();
    assert_eq!(call(port, "PUT", "/my/object-update/electron_test_issue?owner=assignee_id", Some(&student), json!({"id": issue, "status": 2})).0, 200);
    // the same value again changes nothing but updated_at and updated_by_id: not logged
    assert_eq!(call(port, "PUT", "/my/object-update/electron_test_issue?owner=assignee_id", Some(&student), json!({"id": issue, "status": 2})).0, 200);
    assert_eq!(call(port, "PUT", "/my/object-update/electron_test_issue", Some(&teacher), json!({"id": issue, "title": "fixed"})).0, 200);
    assert_eq!(call(port, "DELETE", &format!("/my/object-delete/electron_test_issue?id={issue}"), Some(&teacher), Value::Null).0, 200);

    // the change log, read by the admin: who changed, what, the row before
    let admin = root_token(port);
    let logged = |table: &str, row: i64| rows(&admin, &with_query("/admin/object-read/log_change", &[("filter", &json!([["table_name", "=", table], ["row_id", "=", row]]).to_string()), ("order", "id"), ("column", "created_by_id,action,old")]));
    let issue_log = logged("electron_test_issue", issue);
    let summary: Vec<(Value, Value, Value, Value)> = issue_log.as_array().unwrap().iter().map(|row| (row["created_by_id"].clone(), row["action"].clone(), row["old"]["status"].clone(), row["old"]["title"].clone())).collect();
    assert_eq!(summary, [(json!(student_id), json!(1), json!(1), json!("broken")), (json!(teacher_id), json!(1), json!(2), json!("broken")), (json!(teacher_id), json!(2), json!(2), json!("fixed"))], "{issue_log}");
    let submission_log = logged("electron_test_submission", submission);
    assert_eq!((&submission_log[0]["created_by_id"], &submission_log[0]["action"], &submission_log[0]["old"]["grade"]), (&json!(teacher_id), &json!(1), &Value::Null), "{submission_log}");
    // a write of Electron's elsewhere names no caller: a project's own statement logs null
    sql(&format!("UPDATE electron_test_submission SET grade = 10 WHERE id = {submission}"));
    assert_eq!(logged("electron_test_submission", submission)[1]["created_by_id"], Value::Null);
    // the log is read, never written, through object routes
    assert_eq!(refused(port, "DELETE", "/admin/object-delete/log_change?id=1", Some(&admin), Value::Null), (400, "table 'log_change' cannot be deleted from".to_string()));

    drop(server);

    // the key removed: its trigger goes, the rows stay
    deployment.schema(&tables(false));
    deployment.access(&access.to_string());
    deployment.starts(port);
    assert_eq!(sql("SELECT count(*) FROM pg_trigger WHERE tgname = 'electron_log_change' AND tgrelid::regclass::text LIKE 'electron_test_%'"), ["0"]);
    assert_eq!(sql("SELECT count(*) FROM log_change WHERE table_name = 'electron_test_issue'")[0].parse::<i64>().unwrap(), 3);

    sql(CLEAN);
    sql(LOG_CLEAN);
    sql(&users_delete(&format!("id IN ({teacher_id}, {student_id})")));
}

// `electron pgweb`, started in the root (its `.env` database) on a port of its own; its token read from the address it prints;
// what it saves goes to a config folder of its port's own, never the developer's
struct Pgweb {
    server: Server,
    port: u16,
    token: String,
}

fn pgweb_start() -> Pgweb {
    let port = free_port();
    let config = std::env::temp_dir().join(format!("electron_pgweb_config_{port}"));
    let mut server = Server(electron().args(["pgweb", "--port", &port.to_string()]).env("XDG_CONFIG_HOME", &config).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().expect("electron pgweb starts"));
    let stdout = server.0.stdout.take().expect("its stdout is piped");
    let (sender, said) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::BufRead::lines(std::io::BufReader::new(stdout)).map_while(Result::ok) {
            let _ = sender.send(line);
        }
    });
    let prefix = format!("electron: pgweb: open http://127.0.0.1:{port}/");
    loop {
        let line = said.recv_timeout(Duration::from_secs(START_TIMEOUT_SEC)).expect("electron pgweb prints its address");
        if let Some(rest) = line.strip_prefix(&prefix) {
            let token = rest.split('/').next().unwrap().to_string();
            assert_eq!(token.len(), 32, "{line}");
            return Pgweb { server, port, token };
        }
    }
}

impl Pgweb {
    fn post(&self, body: &str) -> (u16, String) {
        send(self.port, "POST", &format!("/{}/api", self.token), &[("Content-Type", "application/json")], body)
    }

    fn call(&self, body: Value) -> (u16, Value) {
        let (code, text) = self.post(&body.to_string());
        (code, serde_json::from_str(&text).expect("a JSON answer"))
    }

    fn ok(&self, body: Value) -> Value {
        let (code, answer) = self.call(body.clone());
        assert_eq!(code, 200, "{body}: {answer}");
        answer["message"].clone()
    }

    fn refused(&self, body: Value) -> String {
        let (code, answer) = self.call(body.clone());
        assert_eq!(code, 400, "{body}: {answer}");
        answer["message"].as_str().unwrap().to_string()
    }
}

// a command on this machine, never a route of the server: its page and api only under the token, only on 127.0.0.1; Ctrl+C stops it
#[test]
fn pgweb_is_a_local_command_under_a_token() {
    // the deployed server has none of it
    assert!(!include_str!("../api.json").contains("pgweb"));
    let pgweb = pgweb_start();
    let (port, token) = (pgweb.port, pgweb.token.clone());

    // the page: as in the repo with this version, gzip and an ETag, kept for good (its address changes each run)
    let (code, page) = request(port, "GET", &format!("/{token}/"));
    assert_eq!(code, 200);
    assert_eq!(page, include_str!("../static/pgweb.html").replace("{{electron_version}}", env!("CARGO_PKG_VERSION")));
    let head = head_of(port, &format!("/{token}/"), &[("Accept-Encoding", "gzip")]);
    assert!(head.contains("content-encoding: gzip") && head.contains("cache-control: private, max-age=31536000, immutable"), "{head}");
    let mark = head.lines().find_map(|line| line.strip_prefix("etag: ")).expect("a mark").to_string();
    assert!(head_of(port, &format!("/{token}/"), &[("If-None-Match", &mark)]).starts_with("HTTP/1.1 304"));

    // without the token, nothing
    let refused = (403, r#"{"status":0,"message":"pgweb answers only under the address it printed, with its token"}"#.to_string());
    assert_eq!(request(port, "GET", "/"), refused);
    assert_eq!(send(port, "POST", "/api", &[], r#"{"action":"schema"}"#), refused);
    assert_eq!(send(port, "POST", &format!("/{}/api", "0".repeat(32)), &[], r#"{"action":"schema"}"#), refused);
    assert_eq!(request(port, "GET", &format!("/{token}/nothing")).0, 404);
    // only this machine's IPv4 loopback listens
    assert!(TcpStream::connect(("::1", port)).is_err());

    // the body: one JSON object naming its action
    assert_eq!(pgweb.post("not json"), (400, r#"{"status":0,"message":"the body must be a JSON object"}"#.to_string()));
    assert_eq!(pgweb.refused(json!({"dsn": "x"})), "'action' is required");
    assert_eq!(pgweb.refused(json!({"action": "nothing"})), "invalid action: nothing");

    // opened at start on .env's database
    let database = sql("SELECT current_database()").remove(0);
    let schema = pgweb.ok(json!({"action": "schema"}));
    assert_eq!(schema["database"], database);
    assert!(schema["version"].as_str().unwrap().starts_with("PostgreSQL "));
    let info = pgweb.ok(json!({"action": "info"}));
    assert_eq!((&info["database"], &info["schema_scope"]), (&json!(database), &json!("public")));
    assert!(info["tables"].as_u64().unwrap() >= 1 && info["tables_size_bytes"].is_string());

    // another URL; a password given as a parameter is never shown
    assert_eq!(pgweb.refused(json!({"action": "connect"})), "dsn is required");
    assert_eq!(pgweb.call(json!({"action": "connect", "dsn": "postgres://localhost:1/nothing"})).0, 400);
    let url = postgres_url();
    // the URL's own password when it has one (a database that checks it), else any word
    let password = url.parse::<tokio_postgres::Config>().ok().and_then(|config| config.get_password().map(|password| String::from_utf8_lossy(password).into_owned())).unwrap_or_else(|| "not-shown".to_string());
    let with_password = format!("{url}{}password={password}", if url.contains('?') { "&" } else { "?" });
    let connected = pgweb.ok(json!({"action": "connect", "dsn": with_password}));
    let shown = connected["connection_url"].as_str().unwrap();
    assert!(shown.contains(":***@") && !shown.contains(&format!(":{password}@")) && !shown.contains("password="), "{shown}");
    assert_eq!(pgweb.ok(json!({"action": "disconnect"})), json!({}));
    assert_eq!(pgweb.refused(json!({"action": "schema"})), "not_connected");

    // saved connections and history: a 0600 file of this machine's user, through the token's API, connected or not
    let file = std::env::temp_dir().join(format!("electron_pgweb_config_{port}")).join("electron/pgweb.json");
    assert_eq!(pgweb.ok(json!({"action": "stored"})), json!({}));
    assert_eq!(pgweb.ok(json!({"action": "store", "key": "connections", "value": [{"name": "db", "dsn": "postgresql://u:p@h/db"}]})), json!({}));
    assert_eq!(pgweb.ok(json!({"action": "stored"}))["connections"][0]["dsn"], "postgresql://u:p@h/db");
    assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&file).unwrap().permissions()) & 0o777, 0o600);
    assert!(pgweb.refused(json!({"action": "store", "key": "theme", "value": "dark"})).starts_with("'key' is one of"));
    std::fs::remove_dir_all(file.parent().unwrap().parent().unwrap()).unwrap();

    // Ctrl+C: stopped cleanly
    let mut pgweb = pgweb;
    let child = &mut pgweb.server.0;
    Command::new("kill").args(["-INT", &child.id().to_string()]).status().unwrap();
    let ended = Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success(), "{status}");
            break;
        }
        assert!(ended.elapsed() < Duration::from_secs(START_TIMEOUT_SEC), "pgweb did not stop");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn pgweb_grid_console_and_catalog() {
    sql("DROP TABLE IF EXISTS electron_test_grid");
    sql("CREATE TABLE electron_test_grid (id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, name text NOT NULL, amount numeric(10,2), is_ok boolean, born date, seen_at timestamptz, tags text[], data jsonb, ratio float8, uid uuid, span interval, big bigint, note varchar(20) DEFAULT 'none', code char(3), rank int)");
    sql("INSERT INTO electron_test_grid (name, amount, is_ok, born, seen_at, tags, data, ratio, uid, span, big, rank) SELECT 'row ' || n, n + 0.5, n % 2 = 0, DATE '2026-12-01' + n::int, TIMESTAMPTZ '2026-12-02 10:05:09.5+00', ARRAY['a', NULL, 'c \"q\"'], jsonb_build_object('n', n), n / 4.0, '12121212-1212-1212-1212-121212121212', INTERVAL '1 day 2 hours', 9007199254740993, CASE WHEN n % 5 = 0 THEN NULL ELSE n % 3 END FROM generate_series(1, 25) n");
    sql("CREATE INDEX electron_test_grid_rank ON electron_test_grid (rank)");
    let pgweb = pgweb_start();
    let table = "electron_test_grid";

    // first page with metadata, newest first since the key is a whole-number id; the page sends flags as 1/0
    let first = pgweb.ok(json!({"action": "rows", "table": table, "limit": 10, "is_meta": 1}));
    assert_eq!(first["cols"], json!(["id", "name", "amount", "is_ok", "born", "seen_at", "tags", "data", "ratio", "uid", "span", "big", "note", "code", "rank"]));
    assert_eq!(first["rows"].as_array().unwrap().len(), 10);
    // values as the page expects: exact numbers as text, ISO dates, json as text, unknown types as Postgres writes them
    assert_eq!(first["rows"][0], json!([25, "row 25", "25.50", false, "2026-12-26", "2026-12-02T10:05:09.500000+00:00", ["a", null, "c \"q\""], "{\"n\": 25}", 6.25, "12121212-1212-1212-1212-121212121212", "1 day 02:00:00", "9007199254740993", "none", null, null]));
    assert_eq!(first["after"], "[\"16\"]");
    assert_eq!((&first["meta"]["pk"], &first["meta"]["latest_first"]), (&json!("id"), &json!(true)));
    assert_eq!(first["meta"]["columns"][0], json!({"position": 1, "name": "id", "type": "bigint", "key_type": "Primary", "nullable": false, "default_value": null, "generated": "Identity always", "is_indexed": true}));
    assert_eq!((&first["meta"]["columns"][2]["type"], &first["meta"]["columns"][14]["is_indexed"], &first["meta"]["columns"][1]["is_indexed"]), (&json!("numeric(10,2)"), &json!(true), &json!(false)));
    assert!(first["ms"].is_number());
    // never counted with a page: the planner's estimate, the exact count when asked
    assert!(first["meta"]["stats"].get("estimated_rows").is_some());
    assert_eq!(pgweb.ok(json!({"action": "count", "table": table}))["count"], 25);
    assert_eq!(pgweb.ok(json!({"action": "count", "table": table, "filters": [{"col": "amount", "op": ">", "value": 20}]}))["count"], 6);

    // cursor to the end
    let second = pgweb.ok(json!({"action": "rows", "table": table, "limit": 10, "pk": "id", "is_desc": 1, "after": first["after"]}));
    assert_eq!(second["rows"][0][0], 15);
    let third = pgweb.ok(json!({"action": "rows", "table": table, "limit": 10, "pk": "id", "is_desc": true, "after": second["after"]}));
    assert_eq!((third["rows"].as_array().unwrap().len(), &third["after"]), (5, &Value::Null));

    // sorted by another column, the key breaking ties: values then NULLs ascending, NULLs then values descending, page by page
    let ids = |page: &Value| page["rows"].as_array().unwrap().iter().map(|row| row[0].as_i64().unwrap()).collect::<Vec<_>>();
    let walk = |is_desc: bool| {
        let (mut seen, mut after) = (Vec::new(), Value::Null);
        loop {
            let page = pgweb.ok(json!({"action": "rows", "table": table, "pk": "id", "sort": "rank", "is_desc": is_desc, "limit": 4, "after": after}));
            seen.extend(ids(&page));
            if page["after"].is_null() {
                return seen;
            }
            after = page["after"].clone();
        }
    };
    let ascending: Vec<String> = sql("SELECT id FROM electron_test_grid ORDER BY rank, id");
    let descending: Vec<String> = sql("SELECT id FROM electron_test_grid ORDER BY rank DESC, id DESC");
    let text = |ids: Vec<i64>| ids.iter().map(i64::to_string).collect::<Vec<_>>();
    assert_eq!(text(walk(false)), ascending);
    assert_eq!(text(walk(true)), descending);
    assert_eq!(pgweb.refused(json!({"action": "rows", "table": table, "pk": "id", "sort": "nothing"})), "unknown sort column: nothing");
    assert_eq!(pgweb.refused(json!({"action": "rows", "table": table, "pk": "id", "after": "[\"1\", \"2\"]"})), "after does not belong to this list: start from the first page");

    // every operator kind, joined by and / or
    let filtered = pgweb.ok(json!({"action": "rows", "table": table, "pk": "id", "filters": [{"col": "amount", "op": ">", "value": 20}, {"col": "is_ok", "op": "=", "value": "true"}]}));
    assert_eq!(ids(&filtered), [20, 22, 24]);
    let either = pgweb.ok(json!({"action": "rows", "table": table, "pk": "id", "filter_join": "or", "filters": [{"col": "name", "op": "ILIKE", "value": "ROW 3"}, {"col": "born", "op": "LIKE", "value": "2026-12-05%"}, {"col": "note", "op": "IS NULL"}]}));
    assert_eq!(ids(&either), [3, 4]);
    // a value compared at its own length, never cut to the column's
    assert_eq!(ids(&pgweb.ok(json!({"action": "rows", "table": table, "pk": "id", "filters": [{"col": "note", "op": "=", "value": "none and more past twenty"}]}))), Vec::<i64>::new());
    assert_eq!(pgweb.refused(json!({"action": "rows", "table": table, "filters": [{"col": "nothing", "op": "="}]})), "unknown filter column: nothing");
    assert_eq!(pgweb.refused(json!({"action": "rows", "table": table, "filters": [{"col": "name", "op": "; drop"}]})), "invalid filter operator");
    assert_eq!(pgweb.refused(json!({"action": "rows"})), "table is required");

    // long values come as a preview; the whole row is read by its key
    sql("UPDATE electron_test_grid SET name = repeat('x', 40000) WHERE id = 7");
    let cut = pgweb.ok(json!({"action": "rows", "table": table, "pk": "id", "limit": 7}));
    assert_eq!(cut["cut"], json!([[6, 1]]));
    assert_eq!(cut["rows"][6][1].as_str().unwrap().len(), 1000);
    let whole = pgweb.ok(json!({"action": "row", "table": table, "pk": "id", "pk_value": 7}));
    assert_eq!(whole["rows"][0][1].as_str().unwrap().len(), 40000);

    // update_cell: value, NULL, default; refused if the cell changed meanwhile
    let updated = pgweb.ok(json!({"action": "update_cell", "table": table, "column": "amount", "pk_value": 1, "original": "1.50", "value": "99.25"}));
    assert_eq!(updated["rows"][0][2], "99.25");
    assert_eq!(pgweb.refused(json!({"action": "update_cell", "table": table, "column": "amount", "pk_value": 1, "original": "1.50", "value": "5"})), "this cell changed since the rows were loaded; reload and try again");
    assert_eq!(pgweb.ok(json!({"action": "update_cell", "table": table, "column": "is_ok", "pk_value": 1, "original": false, "is_null": true}))["rows"][0][3], Value::Null);
    assert_eq!(pgweb.ok(json!({"action": "update_cell", "table": table, "column": "note", "pk_value": 1, "original": "none", "value": "x"}))["rows"][0][12], "x");
    assert_eq!(pgweb.ok(json!({"action": "update_cell", "table": table, "column": "note", "pk_value": 1, "original": "x", "is_default": true}))["rows"][0][12], "none");
    // past a column's length: refused by the column, never stored cut
    assert_eq!(pgweb.refused(json!({"action": "update_cell", "table": table, "column": "note", "pk_value": 1, "original": "none", "value": "x".repeat(21)})), "value too long for type character varying(20)");
    assert_eq!(pgweb.refused(json!({"action": "update_cell", "table": table, "column": "code", "pk_value": 1, "original": null, "value": "abcd"})), "value too long for type character(3)");
    assert_eq!(pgweb.ok(json!({"action": "update_cell", "table": table, "column": "code", "pk_value": 1, "original": null, "value": "ab"}))["rows"][0][13], "ab ");
    assert_eq!(sql("SELECT note FROM electron_test_grid WHERE id = 1"), ["none"]);
    assert_eq!(pgweb.refused(json!({"action": "update_cell", "table": table, "column": "id", "pk_value": 1, "value": "5"})), "the primary key column cannot be edited here");
    assert_eq!(pgweb.refused(json!({"action": "update_cell", "table": table, "column": "amount", "pk_value": 1, "value": "5", "is_read_only": true})), "read-only mode: turn it off to change data");
    assert_eq!(pgweb.refused(json!({"action": "update_cell", "table": table, "column": "amount", "pk_value": 999, "value": "5"})), "row not found: it was deleted or its key changed; reload the rows");

    let inserted = pgweb.ok(json!({"action": "insert_row", "table": table, "values": {"name": "new", "amount": "7", "tags": "{x,y}", "is_ok": null}}));
    assert_eq!((&inserted["rows"][0][0], &inserted["rows"][0][1], &inserted["rows"][0][2], &inserted["rows"][0][6]), (&json!(26), &json!("new"), &json!("7.00"), &json!(["x", "y"])));
    assert_eq!(pgweb.refused(json!({"action": "insert_row", "table": table, "values": {"name": "n", "note": "y".repeat(21)}})), "value too long for type character varying(20)");
    assert_eq!(pgweb.refused(json!({"action": "insert_row", "table": table, "values": {"id": "5", "name": "n"}})), "id is filled by the database and cannot be set");
    let shown: Value = inserted["cols"].as_array().unwrap().iter().zip(inserted["rows"][0].as_array().unwrap()).map(|(column, value)| (column.as_str().unwrap().to_string(), value.clone())).collect::<serde_json::Map<_, _>>().into();
    let mut changed = shown.clone();
    changed["name"] = json!("other");
    assert_eq!(pgweb.refused(json!({"action": "delete_row", "table": table, "pk_value": 26, "original": changed})), "this row changed since it was loaded; reload and try again");
    assert_eq!(pgweb.ok(json!({"action": "delete_row", "table": table, "pk_value": 26, "original": shown})), json!({"deleted": 1}));
    assert_eq!(sql("SELECT count(*) FROM electron_test_grid"), ["25"]);

    // query: rows, write status, script, guards, read-only
    let result = pgweb.ok(json!({"action": "query", "sql": "SELECT id, amount, span FROM electron_test_grid WHERE id <= 2 ORDER BY id;"}));
    assert_eq!(result, json!({"cols": ["id", "amount", "span"], "rows": [[1, "99.25", "1 day 02:00:00"], [2, "2.50", "1 day 02:00:00"]], "truncated": false, "limit": null}));
    let capped = pgweb.ok(json!({"action": "query", "sql": "SELECT n FROM generate_series(1, 10050) n"}));
    assert_eq!((capped["rows"].as_array().unwrap().len(), &capped["limit"]), (10000, &json!("rows")));
    assert_eq!(pgweb.ok(json!({"action": "query", "sql": "SELECT 1 AS a, '' AS b WHERE false"})), json!({"cols": ["a", "b"], "rows": [], "truncated": false, "limit": null}));
    assert_eq!(pgweb.ok(json!({"action": "query", "sql": "UPDATE electron_test_grid SET note = 'q' WHERE id <= 3"}))["rows"], json!([["UPDATE 3"]]));
    assert_eq!(pgweb.ok(json!({"action": "query", "sql": "UPDATE electron_test_grid SET note = 'r' WHERE id = 1 RETURNING id, note"}))["rows"], json!([[1, "r"]]));
    // a script answers its last statement's rows, or how many statements ran
    assert_eq!(pgweb.ok(json!({"action": "query", "sql": "SELECT 1; SELECT id, name FROM electron_test_grid WHERE id = 2"})), json!({"cols": ["id", "name"], "rows": [["2", "row 2"]], "truncated": false, "limit": null}));
    assert_eq!(pgweb.ok(json!({"action": "query", "sql": "SELECT 1; UPDATE electron_test_grid SET note = 'p' WHERE id = 2"}))["rows"], json!([["OK: 2 statements"]]));
    assert!(pgweb.ok(json!({"action": "query", "sql": "EXPLAIN SELECT * FROM electron_test_grid", "is_explain": true}))["rows"][0][0].as_str().unwrap().contains("Seq Scan"));
    assert_eq!(pgweb.ok(json!({"action": "query", "sql": "SHOW server_version_num"}))["cols"], json!(["server_version_num"]));
    assert_eq!(pgweb.refused(json!({"action": "query", "sql": "DELETE FROM electron_test_grid"})), "unbounded_write");
    assert_eq!(pgweb.refused(json!({"action": "query", "sql": "SELECT * FROM electron_test_nothing"})), "relation \"electron_test_nothing\" does not exist");
    assert!(pgweb.refused(json!({"action": "query", "sql": "UPDATE electron_test_grid SET note = 's' WHERE id = 1", "is_read_only": true})).contains("read-only transaction"));
    assert_eq!(pgweb.ok(json!({"action": "query", "sql": "SELECT count(*) FROM electron_test_grid", "is_read_only": true, "query_id": "q1"}))["rows"], json!([[25]]));
    assert_eq!(pgweb.ok(json!({"action": "cancel", "query_id": "not running"})), json!({"canceled": false}));

    // every catalog list and detail part answers
    for kind in ["tables", "views", "materialized_views", "columns", "indexes", "constraints", "primary_keys", "foreign_keys", "unique_constraints", "policies", "sequences", "functions", "procedures", "triggers", "internal_triggers", "extensions", "extension_relations", "extension_routines"] {
        let list = pgweb.ok(json!({"action": "catalog", "kind": kind}));
        assert!(list["columns"].is_array() && list["rows"].is_array(), "{kind}: {list}");
    }
    let tables = pgweb.ok(json!({"action": "catalog", "kind": "tables"}));
    assert!(tables["rows"].as_array().unwrap().iter().any(|row| row["name"] == table && row["type"] == "Table"), "{tables}");
    for part in ["overview", "indexes", "constraints", "statistics", "ddl", "triggers", "policies", "privileges", "partitions", "dependencies"] {
        assert!(pgweb.ok(json!({"action": "detail", "table": table, "part": part}))["rows"].is_array(), "{part}");
    }
    assert_eq!(pgweb.ok(json!({"action": "detail", "table": table, "part": "indexes"}))["rows"].as_array().unwrap().len(), 2);
    assert_eq!(pgweb.refused(json!({"action": "catalog", "kind": "nothing"})), "invalid catalog: nothing");
    assert_eq!(pgweb.refused(json!({"action": "detail", "table": table, "part": "nothing"})), "invalid part: nothing");

    let health = pgweb.ok(json!({"action": "health"}));
    assert_eq!(health["server"]["database"], sql("SELECT current_database()")[0]);
    assert_eq!(health["upgrade"]["signals"].as_array().unwrap().iter().map(|signal| signal["name"].as_str().unwrap()).collect::<Vec<_>>(), ["Data size", "Connections", "Memory", "Work memory", "Write load", "Deadlocks"]);
    assert!(["ok", "watch", "upgrade"].contains(&health["upgrade"]["verdict"].as_str().unwrap()));
    assert!(health["size_bytes"].as_u64().unwrap() > 0 && health["long_queries"].is_array() && health["blocked"].is_array());
    let server = pgweb.ok(json!({"action": "server"}));
    assert!(server["overview"]["version"].is_string() && server["permissions"]["is_admin"].is_boolean());
    assert!(server["roles"].is_array() && server["connections"].is_array());

    drop(pgweb);
    sql("DROP TABLE IF EXISTS electron_test_grid");
}

// the console is one session of its own (psql's model): what it sets stays there, never on the grid's connections; read-only mode is
// one read-only transaction, always rolled back, so nothing it runs stays
#[test]
fn pgweb_console_is_one_session_and_read_only_holds() {
    sql("DROP TABLE IF EXISTS electron_test_console");
    sql("CREATE TABLE electron_test_console (id int PRIMARY KEY, note text)");
    sql("INSERT INTO electron_test_console VALUES (1, 'a'), (2, 'b')");
    let pgweb = pgweb_start();
    let query = |sql: &str, is_read_only: bool| pgweb.ok(json!({"action": "query", "sql": sql, "is_read_only": is_read_only}));
    let one = |sql: &str| query(sql, false)["rows"][0][0].clone();

    // what the console sets is there for its next query, whichever came between
    query("SET application_name = 'electron_test_console'", false);
    query("CREATE TEMP TABLE electron_test_temp AS SELECT 7 AS n", false);
    for _ in 0..3 {
        pgweb.ok(json!({"action": "rows", "table": "electron_test_console", "pk": "id"}));
        assert_eq!(one("SHOW application_name"), "electron_test_console");
        assert_eq!(one("SELECT n FROM electron_test_temp"), 7);
    }
    // and never on the grid's: a table the console made visible only to it
    assert_eq!(pgweb.refused(json!({"action": "rows", "table": "electron_test_temp"})), "relation \"public.electron_test_temp\" does not exist");

    // read-only: what a query sets to lift it is undone with its transaction
    query("SELECT set_config('default_transaction_read_only', 'off', false)", true);
    assert!(pgweb.refused(json!({"action": "query", "sql": "DELETE FROM electron_test_console WHERE id = 1", "is_read_only": true})).contains("read-only transaction"));
    assert_eq!(pgweb.refused(json!({"action": "query", "sql": "SET transaction_read_only = off; DELETE FROM electron_test_console WHERE id = 1", "is_read_only": true})), "cannot set transaction read-write mode inside a read-only transaction");
    // SQL a wrap can't take runs as typed in the same transaction
    assert!(pgweb.refused(json!({"action": "query", "sql": "WITH gone AS (DELETE FROM electron_test_console RETURNING id) SELECT * FROM gone", "is_read_only": true, "is_confirmed": true})).contains("read-only transaction"));
    assert!(pgweb.refused(json!({"action": "query", "sql": "SELECT 1; COMMIT; DELETE FROM electron_test_console WHERE id = 1", "is_read_only": true})).starts_with("read-only mode runs the SQL in one read-only transaction"));
    assert!(pgweb.refused(json!({"action": "query", "sql": "SELECT 1; DELETE FROM electron_test_console WHERE id = 1", "is_read_only": true})).contains("read-only transaction"));
    // a refused read-only query leaves the session as it was: the next one runs
    assert_eq!(query("SELECT count(*) FROM electron_test_console", true)["rows"], json!([[2]]));
    assert_eq!(one("SELECT count(*) FROM electron_test_console"), 2);
    assert_eq!(sql("SELECT count(*) FROM electron_test_console"), ["2"]);

    // a download takes one statement: a script's writes never run on the way
    let download = |body: Value| pgweb.post(&body.to_string());
    assert_eq!(download(json!({"action": "stream", "sql": "SELECT 1; DELETE FROM electron_test_console WHERE id = 1"})), (400, r#"{"status":0,"message":"a download takes one statement: run a script with Execute"}"#.to_string()));
    assert_eq!(sql("SELECT count(*) FROM electron_test_console"), ["2"]);
    // each file format; read-only too, on the console's session
    let rows_sql = "SELECT id, note FROM electron_test_console ORDER BY id";
    assert_eq!(download(json!({"action": "stream", "sql": rows_sql})), (200, "id,note\n1,a\n2,b\n".to_string()));
    assert_eq!(download(json!({"action": "stream", "sql": rows_sql, "is_read_only": true})), (200, "id,note\n1,a\n2,b\n".to_string()));
    assert_eq!(download(json!({"action": "stream", "sql": "SELECT n FROM electron_test_temp"})), (200, "n\n7\n".to_string()));
    assert_eq!(download(json!({"action": "stream", "sql": "SHOW application_name"})).1, "application_name\r\nelectron_test_console\r\n");
    assert_eq!(download(json!({"action": "stream", "sql": rows_sql, "file_format": "jsonl"})).1, "{\"id\":1,\"note\":\"a\"}\n{\"id\":2,\"note\":\"b\"}\n");
    let insert = download(json!({"action": "stream", "sql": rows_sql, "file_format": "insert", "table_name": "copy_of"})).1;
    assert!(insert.contains("CREATE TABLE \"copy_of\" (\n    \"id\" integer,\n    \"note\" text\n);") && insert.ends_with("INSERT INTO \"copy_of\" (\"id\", \"note\") VALUES\n('1', 'a'),\n('2', 'b');\n"), "{insert}");
    let copy = download(json!({"action": "stream", "sql": rows_sql, "file_format": "copy", "is_create": false})).1;
    assert!(copy.ends_with("COPY \"query_result\" (\"id\", \"note\") FROM stdin;\n1\ta\n2\tb\n\\.\n") && !copy.contains("CREATE TABLE"), "{copy}");
    assert_eq!(download(json!({"action": "stream", "sql": "SELECT * FROM electron_test_nothing"})), (400, r#"{"status":0,"message":"relation \"electron_test_nothing\" does not exist"}"#.to_string()));
    assert_eq!(pgweb.refused(json!({"action": "stream", "sql": "SHOW all", "file_format": "jsonl"})), "SQL dumps and JSON Lines need SQL that reads rows (SELECT, WITH, VALUES or TABLE)");

    // the caps hold on every path: a script's last statement, and SQL that can't be wrapped (a write's RETURNING still completes)
    let script = query("SELECT n FROM generate_series(1, 20000) n; SELECT n FROM generate_series(1, 10050) n", false);
    assert_eq!((script["rows"].as_array().unwrap().len(), &script["truncated"], &script["limit"], &script["rows"][9999]), (10000, &json!(true), &json!("rows"), &json!(["10000"])));
    let returning = query("INSERT INTO electron_test_console SELECT n, 'many' FROM generate_series(3, 10052) n RETURNING id", false);
    assert_eq!((returning["rows"].as_array().unwrap().len(), &returning["limit"]), (10000, &json!("rows")));
    assert_eq!(sql("SELECT count(*) FROM electron_test_console"), ["10052"]);
    let wide = query("SELECT n, repeat('x', 4000) AS wide FROM generate_series(1, 9000) n", false);
    assert_eq!((&wide["truncated"], &wide["limit"]), (&json!(true), &json!("size")));
    assert!(wide["rows"].as_array().unwrap().len() < 9000);

    drop(pgweb);
    sql("DROP TABLE IF EXISTS electron_test_console");
}

// A request whose caller leaves while its read transaction waits (group, export) never hands its connection back inside the
// transaction: once the wait ends, no connection of this database sits idle in it, and later calls answer.
#[test]
fn a_caller_leaving_mid_transaction_leaves_no_connection_in_it() {
    const TABLE: &str = "electron_test_cancel";
    let port = free_port();
    let deployment = Deployment::new("cancel_mid_transaction");
    deployment.schema(&schema(json!({TABLE: table(vec![json!("id"), column("name", "text", true, None)])})).to_string());
    let _server = deployment.serve(port);
    let admin = root_token(port);
    sql(&format!("INSERT INTO {TABLE} (name) VALUES ('a')"));
    for path in [format!("/admin/object-group/{TABLE}?group=name"), format!("/admin/object-export/{TABLE}")] {
        // the table locked: the route's statement waits inside its transaction while the caller leaves
        let locker = std::thread::spawn(|| sql(&format!("BEGIN; LOCK TABLE {TABLE} IN ACCESS EXCLUSIVE MODE; SELECT pg_sleep(1.5)::text; COMMIT")));
        std::thread::sleep(Duration::from_millis(300));
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.write_all(format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {admin}\r\n\r\n").as_bytes()).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        drop(stream);
        locker.join().unwrap();
        std::thread::sleep(Duration::from_millis(500));
        let left = sql(&format!("SELECT count(*)::text FROM pg_stat_activity WHERE datname = current_database() AND state LIKE 'idle in transaction%' AND query LIKE '%{TABLE}%' AND pid <> pg_backend_pid()"));
        assert_eq!(left, ["0"], "{path}");
        for _ in 0..20 {
            let grouped = call(port, "GET", &format!("/admin/object-group/{TABLE}?group=name"), Some(&admin), Value::Null);
            assert_eq!(grouped.0, 200, "{}", grouped.1);
            let read = call(port, "GET", &format!("/admin/object-read/{TABLE}"), Some(&admin), Value::Null);
            assert_eq!(read.0, 200, "{}", read.1);
        }
    }
}

// A burst of calls is logged line for line (one COPY per chunk, more than one chunk); a read's answer, sent in parts, says its
// length and reads back the same plain and gzipped.
#[test]
fn a_burst_of_calls_is_logged_line_for_line_and_answers_say_their_length() {
    let port = free_port();
    let deployment = Deployment::new("burst");
    deployment.schema(SCHEMA_EMPTY);
    deployment.access(ACCESS_EMPTY);
    deployment.api(&api_shipped().to_string());
    let _server = deployment.serve(port);
    let mark = mark("electron_test_burst");
    let made: Vec<(String, i64)> = (0..3).map(|position| user_made(port, &format!("{mark}_{position}"))).collect();
    let (token, id) = made[0].clone();
    // past one chunk of the log (`LOG_CHUNK_KB`, about 2,500 lines)
    const CALLS: usize = 3_200;
    const THREADS: usize = 8;
    std::thread::scope(|scope| {
        for _ in 0..THREADS {
            scope.spawn(|| (0..CALLS / THREADS).for_each(|_| assert_eq!(request_with(port, "/my/profile", &token).0, 200)));
        }
    });
    let logged = || sql(&format!("SELECT count(*) FROM log_api WHERE created_by_id = {id}"))[0].parse::<usize>().unwrap();
    let start = Instant::now();
    while logged() < CALLS + 1 && start.elapsed() < Duration::from_secs(20) {
        std::thread::sleep(Duration::from_millis(200));
    }
    // and the one call `user_made` made
    assert_eq!(logged(), CALLS + 1);

    let root = root_token(port);
    let path = with_query("/admin/user-read", &[("limit", "100"), ("filter", &format!(r#"[["username", "like", "{mark}%"]]"#))]);
    let length = |head: &str| head.lines().find_map(|line| line.to_lowercase().strip_prefix("content-length: ").map(|value| value.parse::<usize>().unwrap()));
    let authorization = format!("Bearer {root}");
    let (head, plain) = fetch(port, "GET", &path, &[("authorization", &authorization)], "");
    assert!(head.starts_with("HTTP/1.1 200") && length(&head) == Some(plain.len()) && plain.len() >= 1024, "{head}");
    assert_eq!(serde_json::from_slice::<Value>(&plain).unwrap()["message"]["rows"].as_array().unwrap().len(), 3);
    let (head, gzip) = fetch(port, "GET", &path, &[("authorization", &authorization), ("accept-encoding", "gzip")], "");
    assert!(head.to_lowercase().contains("content-encoding: gzip") && length(&head) == Some(gzip.len()), "{head}");
    let mut read = Vec::new();
    flate2::read::GzDecoder::new(&gzip[..]).read_to_end(&mut read).unwrap();
    assert_eq!(read, plain);
    sql(&format!("DELETE FROM log_api WHERE created_by_id IN (SELECT id FROM users WHERE username LIKE '{mark}%')"));
    sql(&users_delete(&format!("username LIKE '{mark}%'")));
}

fn request_with(port: u16, path: &str, token: &str) -> (u16, String) {
    send(port, "GET", path, &[("authorization", &format!("Bearer {token}"))], "")
}

