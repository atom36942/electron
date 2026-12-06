// Starts the built server and calls it. Most tests run in the repo root (empty project, packed files) with its `.env`: its database must be a throwaway one, never real.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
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

// stderr kept, so a failed start says why
fn spawn(command: &mut Command, port: u16) -> Server {
    let said = std::fs::File::create(server_said(port)).expect("the file for the server's words is made");
    Server(command.env("PORT", port.to_string()).stdout(Stdio::null()).stderr(said).spawn().expect("the server binary starts"))
}

// panics with the server's output if it ended or did not listen in time
fn wait_until_listening(port: u16, server: &mut Server) {
    let deadline = Instant::now() + Duration::from_secs(START_TIMEOUT_SEC);
    let said = || std::fs::read_to_string(server_said(port)).unwrap_or_default();
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        if let Ok(Some(status)) = server.0.try_wait() {
            panic!("the server on port {port} ended at its start ({status}): {}", said());
        }
        assert!(Instant::now() < deadline, "the server on port {port} did not start within {START_TIMEOUT_SEC} seconds: is the root's .env present and Postgres running? It printed: {}", said());
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = std::fs::remove_file(server_said(port));
}

fn request(port: u16, method: &str, path: &str) -> (u16, String) {
    send(port, method, path, &[], "")
}

fn send(port: u16, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> (u16, String) {
    let extra: String = headers.iter().map(|(name, value)| format!("{name}: {value}\r\n")).collect();
    // a request refused before its body is read (no token, rate limit) may be reset under the answer
    // (Connection: close): the route never ran, so retry
    let once = || -> std::io::Result<String> {
        let mut stream = TcpStream::connect(("127.0.0.1", port))?;
        write!(stream, "{method} {path} HTTP/1.1\r\nHost: localhost\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())?;
        let mut response = String::new();
        stream.read_to_string(&mut response)?;
        Ok(response)
    };
    let mut tries = 0;
    let response = loop {
        match once() {
            Ok(response) => break response,
            Err(error) if tries < 3 && matches!(error.kind(), std::io::ErrorKind::ConnectionReset | std::io::ErrorKind::BrokenPipe) => tries += 1,
            Err(error) => panic!("{method} {path}: {error}"),
        }
    };
    let (head, body) = response.split_once("\r\n\r\n").expect("a response has a head and a body");
    let code = head.split(' ').nth(1).expect("a status code").parse().expect("a numeric status code");
    if !head.to_lowercase().contains("transfer-encoding: chunked") {
        return (code, body.to_string());
    }
    // chunked: hex size, CRLF, that many bytes
    let (mut joined, mut rest) = (String::new(), body);
    while let Some((size, after)) = rest.split_once("\r\n") {
        let size = usize::from_str_radix(size, 16).expect("a chunk size");
        if size == 0 {
            break;
        }
        joined.push_str(&after[..size]);
        rest = &after[size + 2..];
    }
    (code, joined)
}

// status line and headers only
fn head_of(port: u16, path: &str, headers: &[(&str, &str)]) -> String {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("the server accepts a connection");
    let extra: String = headers.iter().map(|(name, value)| format!("{name}: {value}\r\n")).collect();
    write!(stream, "GET {path} HTTP/1.1\r\nHost: localhost\r\n{extra}Connection: close\r\n\r\n").unwrap();
    let mut response = Vec::new();
    stream.read_to_end(&mut response).unwrap();
    String::from_utf8_lossy(&response).split("\r\n\r\n").next().unwrap_or_default().to_string()
}

// sent as the PgWeb page sends it; answer as JSON
fn pgweb(port: u16, body: Value) -> (u16, Value) {
    let (code, text) = send(port, "POST", "/pgweb", &[("Content-Type", "application/json")], &body.to_string());
    (code, serde_json::from_str(&text).expect("a JSON answer"))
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

// separate database `<database>_<name>` on the same server, made when missing: for tests holding
// long transactions or blocking connections, which in the tests' database would stall every other
// test's start (its CREATE INDEX CONCURRENTLY waits for them)
fn postgres_url_apart(name: &str) -> String {
    static MADE: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let url = postgres_url();
    let (address, options) = url.split_once('?').map_or((url.as_str(), None), |(address, options)| (address, Some(options)));
    let (server, database) = address.rsplit_once('/').expect("the database is named in config_postgres_url");
    let apart = format!("{database}_{name}");
    let mut made = MADE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if !made.contains(&apart) {
        if sql(&format!("SELECT count(*) FROM pg_database WHERE datname = '{apart}'")) == ["0"] {
            sql(&format!("CREATE DATABASE \"{apart}\""));
        }
        made.push(apart.clone());
    }
    format!("{server}/{apart}{}", options.map(|options| format!("?{options}")).unwrap_or_default())
}

// Every server sets the root password from .env, so all share it. The test changing it holds this
// for writing; root logins hold it for reading.
static ROOT_USER: std::sync::RwLock<()> = std::sync::RwLock::new(());

fn root_token(port: u16) -> String {
    let _unchanged = ROOT_USER.read().unwrap_or_else(std::sync::PoisonError::into_inner);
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

fn sql_try_on(postgres_url: &str, query: &str) -> Result<Vec<String>, String> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    runtime.block_on(async {
        let (client, connection) = tokio_postgres::connect(postgres_url, tokio_postgres::NoTls).await.expect("the test database answers");
        tokio::spawn(connection);
        let rows = client.simple_query(query).await.map_err(|error| error.as_db_error().map_or(error.to_string(), |error| error.message().to_string()))?;
        Ok(rows.iter().filter_map(|message| if let tokio_postgres::SimpleQueryMessage::Row(row) = message { Some(row.get(0).unwrap_or("").to_string()) } else { None }).collect())
    })
}

fn column(name: &str, datatype: &str, is_not_null: bool, default: Option<&str>) -> Value {
    json!({"name": name, "datatype": datatype, "is_not_null": is_not_null, "default": default, "identity": null, "old_name": null})
}

fn table(columns: Vec<Value>) -> Value {
    json!({"column": columns, "primary_key": [], "unique": [], "index": [], "check": [], "parent": [], "is_update_disabled": false, "is_delete_disabled": false})
}

fn schema(tables: Value) -> Value {
    json!({"extension": [], "table": tables, "extend": {}, "sql": {}})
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

// `access` for table `test` on /public, /private, /my object routes: Electron ships it only under
// /admin, so these routes otherwise reach no table
fn access_tried(route: &str) -> Option<Value> {
    let tier = route.split('/').nth(1)?;
    if !["public", "private", "my"].contains(&tier) || !route.contains("/object-") {
        return None;
    }
    let mut rule = json!({"blocked_column": []});
    if route.contains("/object-create/") {
        rule["buffer_rows"] = json!(100);
    } else if tier == "my" {
        rule["owner_column"] = json!(["created_by_id"]);
    }
    Some(json!({"test": rule}))
}

// logging off on every route, so a schema without log_api can start
fn api_unlogged() -> String {
    let mut api = api_shipped();
    for (key, entry) in api.as_object_mut().unwrap() {
        entry["is_log"] = json!(false);
        if let Some(access) = access_tried(key) {
            entry["access"] = access;
        }
        // shared group routes ship cached a few seconds; tests read counts right after writes
        if key.ends_with("/public/object-group/{table}") || key.ends_with("/private/object-group/{table}") {
            entry["cache"] = Value::Null;
        }
        // public object routes ship off (nothing open by accident); tests call them
        if key.contains(" /public/object-") {
            entry["is_active"] = json!(true);
        }
        // message routes need table `message` (their test switches them on); api-usage and monitor need `log_api`
        if key.contains(" /my/message-") || ["GET /my/api-usage", "GET /admin/monitor"].contains(&key.as_str()) {
            entry["is_active"] = json!(false);
        }
    }
    api.to_string()
}

// the empty project: every table and route is Electron's
const SCHEMA_EMPTY: &str = r#"{"extension": [], "table": {}, "extend": {}, "sql": {}}"#;
const ACCESS_EMPTY: &str = "{}";
const META_EMPTY: &str = r#"{"label": {}}"#;

// every route's `access` as `api_unlogged` writes it: the whole a test changes part of
fn access_whole() -> Value {
    let api: Value = serde_json::from_str(&api_unlogged()).unwrap();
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
    // settings.json values over the base (`settings`) by path (`limit.read_limit_max`); null removes the key: a limit, a schedule, a project's `app`
    setting: Vec<(&'static str, Value)>,
    // environment keys beside the three secrets: a project's secret `app_*`
    secret: Vec<(&'static str, &'static str)>,
    // api.json source: entries, plus `access` laid in by route
    api: std::cell::RefCell<String>,
    access: std::cell::RefCell<String>,
}

impl Deployment {
    fn new(name: &str) -> Deployment {
        let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
        // emptied every run: leftovers would change results
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        let deployment = Deployment { folder, program: PathBuf::from(env!("CARGO_BIN_EXE_electron")), is_read_only: false, cors_origin: json!([]), root_page: Value::Null, setting: Vec::new(), secret: Vec::new(), api: std::cell::RefCell::new("{}".to_string()), access: std::cell::RefCell::new(ACCESS_EMPTY.to_string()) };
        deployment.api(&api_unlogged());
        deployment.access(ACCESS_EMPTY);
        deployment.meta(META_EMPTY);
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

    fn meta(&self, text: &str) {
        std::fs::write(self.folder.join("meta.json"), text).unwrap();
    }

    fn api(&self, text: &str) {
        *self.api.borrow_mut() = text.to_string();
        self.api_write();
    }

    // entries as-is when no access is named (so invalid JSON or a duplicate key reaches the server),
    // else with each `access` laid in
    fn api_write(&self) {
        let (api, access) = (self.api.borrow(), self.access.borrow());
        let text = match (serde_json::from_str::<Value>(&api), serde_json::from_str::<Value>(&access)) {
            (Ok(Value::Object(mut entries)), Ok(Value::Object(rules))) if !rules.is_empty() => {
                for (route, rule) in rules {
                    entries.entry(route).or_insert_with(|| json!({}))["access"] = rule;
                }
                Value::Object(entries).to_string()
            }
            _ => api.clone(),
        };
        std::fs::write(self.folder.join("api.json"), text).unwrap();
    }

    // every key Electron's program asks, at its default, then `setting` over it
    fn settings(&self) -> Value {
        let mut file = json!({
            "server": {"is_behind_proxy": false, "cors_origin": self.cors_origin, "is_read_only": self.is_read_only, "root_page": self.root_page, "timezone": "UTC", "postgres_pool_size_max": 32, "object_buffer_flush_sec": 5},
            "user": {"signup_role": [2], "access_token_expire_sec": 3600, "refresh_token_expire_sec": 2592000},
            "limit": {"read_limit_default": 100, "read_limit_max": 1000, "export_row_max": 1000000, "static_mb_max": 64, "route_file_mb_max": 10},
            "retention_day": {"log_api": 30, "job_run": 90},
            "schedule": {"log_api_cleanup": "off", "job_run_cleanup": "off"},
            "app": {}
        });
        for (at, value) in &self.setting {
            let (group, key) = at.split_once('.').expect("a setting's path");
            let keys = file[group].as_object_mut().expect("a group of settings.json");
            if value.is_null() { keys.remove(key); } else { keys.insert(key.to_string(), value.clone()); }
        }
        file
    }

    fn command(&self, postgres_url: &str) -> Command {
        std::fs::write(self.folder.join("settings.json"), self.settings().to_string()).unwrap();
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
    const PORT: u16 = 8052;
    let mut _server = spawn(&mut electron(), PORT);
    wait_until_listening(PORT, &mut _server);
    // `/` is the project's choice (root_page): "ok" or a page
    assert_eq!(request(PORT, "GET", "/").0, 200);
    assert_eq!(request(PORT, "GET", "/health"), (200, r#"{"status":1,"message":"ok"}"#.to_string()));
    // a page's first read: version, signup roles, labels (Electron's and the repo's)
    let (code, info) = call(PORT, "GET", "/info", None, Value::Null);
    let mut said = info["message"].clone();
    // permissions by id; a route needing none (`/my/profile`, 9) is absent
    let permission = said.as_object_mut().unwrap().remove("permission").unwrap();
    // limits a page checks before a call
    let limit = said.as_object_mut().unwrap().remove("limit").unwrap();
    assert_eq!(limit, json!({"password_length_min": 8, "password_length_max": 200, "read_limit_default": 100, "read_limit_max": 1000, "export_row_max": 1_000_000, "request_body_bytes_max": 2_097_152, "import_row_max": 100_000, "import_body_bytes_max": 52_428_800, "route_file_bytes_max": 10_485_760}));
    assert!(permission["18"] == "PUT /admin/user-permission-update" && permission["55"] == "PUT /admin/user-role-update" && permission["12"] == "PUT /admin/user-update" && permission.get("9").is_none(), "{permission}");
    assert_eq!((code, said), (200, json!({"version": env!("CARGO_PKG_VERSION"), "signup_role": [2], "meta": {"label": {"users": {"role": {"1": "Admin"}}, "test": {"status": {"1": "Active", "2": "Closed"}}, "job_run": {"started_by": {"1": "Schedule", "2": "Manual"}, "status": {"1": "Running", "2": "Ok", "3": "Error"}}}}})));
    // one failure shape
    assert_eq!(request(PORT, "GET", "/nothing"), (404, r#"{"status":0,"message":"route not found"}"#.to_string()));
    assert_eq!(request(PORT, "POST", "/health"), (405, r#"{"status":0,"message":"method not allowed"}"#.to_string()));
    // Electron's routes take only what their input names (else refused; unsent body = nothing).
    // Pages, static files and `/` leave the query to the page; `/health` ignores it (probes).
    assert_eq!(request(PORT, "GET", "/info?probe=1"), (400, r#"{"status":0,"message":"'probe' is not accepted"}"#.to_string()));
    assert_eq!(request(PORT, "GET", "/health?probe=1"), (200, r#"{"status":1,"message":"ok"}"#.to_string()));
    assert_eq!((request(PORT, "GET", "/?task=5").0, request(PORT, "GET", "/page/api?task=5&task=6").0, request(PORT, "GET", "/static/nothing.js?v=2")), (200, 200, (404, r#"{"status":0,"message":"file not found"}"#.to_string())));
    assert_eq!(refused(PORT, "POST", "/login", None, Value::Null), (400, "'username' is required; 'password' is required; 'role' is required".to_string()));
    assert_eq!(refused(PORT, "POST", "/login?role=2", None, json!({"username": "admin", "password": "password-1"})), (400, "'role' is not accepted; 'role' is required".to_string()));
    assert_eq!(refused(PORT, "POST", "/token-refresh", None, json!({"refresh_token": "x"})), (400, "'refresh_token' is not accepted".to_string()));

    // repo's schema.json enables the root user: id 1, argon2 hash
    const ROOT: &str = "SELECT username || ' ' || role || ' ' || (password LIKE '$argon2id$%') FROM users WHERE id = 1";
    assert_eq!(sql(ROOT), ["admin 1 true"]);
    // .env password wins: reset at next start. Meanwhile root logins wait on `ROOT_USER`.
    drop(_server);
    let _changing = ROOT_USER.write().unwrap_or_else(std::sync::PoisonError::into_inner);
    sql("UPDATE users SET password = 'changed' WHERE id = 1");
    let mut _server = spawn(&mut electron(), PORT);
    wait_until_listening(PORT, &mut _server);
    assert_eq!(sql(ROOT), ["admin 1 true"]);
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
    let deployment = Deployment::new("schema_file");
    let (code, message) = deployment.stops(&postgres_url());
    assert_eq!(code, Some(1));
    assert!(message.contains("'schema.json' cannot be read"), "got: {message}");

    // a key written twice is refused (would keep only the last), in every file
    let twice = table(vec![column("name", "text", true, None)]).to_string();
    deployment.schema(&format!(r#"{{"extension": [], "table": {{"electron_test_none": {twice}, "electron_test_none": {twice}}}, "extend": {{}}, "sql": {{}}}}"#));
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains("electron: 'schema.json': not a valid schema: key 'electron_test_none' is written twice"), "got: {message}");
    deployment.schema(&schema_plain("electron_test_none"));
    deployment.api(r#"{"GET /my/profile": {"access": {"users": {}, "users": {}}}}"#);
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains("electron: 'api.json': not a valid api file: key 'users' is written twice"), "got: {message}");
    deployment.api(&api_unlogged());
    deployment.meta(r#"{"label": {}, "label": {}}"#);
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains("electron: 'meta.json': not a valid meta file: key 'label' is written twice"), "got: {message}");
    deployment.meta(META_EMPTY);

    // missing key: error names table and column
    deployment.schema(&schema_plain("electron_test_none").replace(r#","old_name":null"#, ""));
    let (code, message) = deployment.stops(&postgres_url());
    assert_eq!(code, Some(1));
    assert!(message.contains("'schema.json': table 'electron_test_none' column 'name': missing field `old_name`"), "got: {message}");

    deployment.schema(&schema(json!({"electron_test_none": table(vec![column("name", "varchar", true, None), column("deleted_at", "timestamptz", false, None)])})).to_string());
    let (code, message) = deployment.stops(&postgres_url());
    assert_eq!(code, Some(1));
    assert!(message.contains("datatype 'varchar' must be one of"), "got: {message}");
    // a label's column must exist and hold whole numbers
    deployment.schema(&schema(json!({"electron_test_none": table(vec![column("name", "text", true, None)])})).to_string());
    deployment.meta(r#"{"label": {"electron_test_none": {"name": {"1": "One"}, "other": {"1": "One"}}}}"#);
    let named = deployment.stops(&postgres_url()).1;
    assert!(named.contains("'meta.json': label 'electron_test_none.name': a column with labels holds whole numbers") && named.contains("'meta.json': label 'electron_test_none.other': the table has no such column"), "got: {named}");
    deployment.meta(META_EMPTY);
    assert!(message.contains("column 'deleted_at' is not allowed"), "got: {message}");
    assert_eq!(sql("SELECT to_regclass('electron_test_none')::text IS NULL"), ["t"]);
}

#[test]
fn schema_is_applied_and_only_adds() {
    const PORT: u16 = 8053;
    const COLUMNS: &str = "SELECT string_agg(column_name || ' ' || data_type || ' ' || is_nullable, ', ' ORDER BY ordinal_position) FROM information_schema.columns WHERE table_name = 'electron_test_apply'";
    const CLEAN: &str = "DROP VIEW IF EXISTS electron_test_apply_view; DROP TABLE IF EXISTS electron_test_apply, electron_test_replica";
    sql(CLEAN);
    let mut deployment = Deployment::new("schema_apply");
    let id = json!({"name": "id", "datatype": "bigint", "is_not_null": true, "default": null, "identity": "always", "old_name": null});
    let fixed = || vec![id.clone(), column("updated_at", "timestamptz", false, None)];

    // missing table created with exactly its columns, rules and guards
    let mut columns = fixed();
    columns.extend([column("name", "text", true, None), column("score", "smallint", false, Some("1"))]);
    let mut first = table(columns);
    first["primary_key"] = json!(["id"]);
    // unique and index may be partial: `where`
    first["unique"] = json!([{"column": ["name"], "where": null}, {"column": ["score"], "where": "score = 5"}]);
    first["index"] = json!([{"method": "btree", "on": "lower(name)", "where": null}, {"method": "btree", "on": "score", "where": "score > 1"}]);
    first["check"] = json!([{"name": "electron_test_apply_score", "sql": "score between 1 and 5"}]);
    deployment.schema(&schema(json!({"electron_test_apply": first})).to_string());
    deployment.starts(PORT);
    let created = "id bigint NO, updated_at timestamp with time zone YES, name text NO, score smallint YES";
    assert_eq!(sql(COLUMNS), [created]);
    assert_eq!(sql("SELECT indexname::text FROM pg_indexes WHERE tablename = 'electron_test_apply' ORDER BY 1"), ["electron_test_apply_lower_name_btree", "electron_test_apply_name_unique", "electron_test_apply_pkey", "electron_test_apply_score_where_score_1_btree", "electron_test_apply_score_where_score_5_unique"]);
    assert_eq!(sql("SELECT string_agg(split_part(indexdef, ' WHERE ', 2), ' | ' ORDER BY indexname) FROM pg_indexes WHERE tablename = 'electron_test_apply' AND indexdef LIKE '% WHERE %'"), ["(score > 1) | (score = 5)"]);

    // restart: no change, rows kept
    sql("INSERT INTO electron_test_apply (name) VALUES ('first'), ('second'), ('third'), ('fourth')");
    deployment.starts(PORT);
    assert_eq!(sql(COLUMNS), [created]);
    assert_eq!(sql("SELECT id::text || ' ' || name || ' ' || score FROM electron_test_apply WHERE id = 1"), ["1 first 1"]);

    // Postgres enforces rules and guards
    assert_eq!(sql_try("INSERT INTO electron_test_apply (name) VALUES ('first')").unwrap_err(), r#"duplicate key value violates unique constraint "electron_test_apply_name_unique""#);
    assert!(sql_try("UPDATE electron_test_apply SET score = 7 WHERE id = 2").unwrap_err().contains(r#"violates check constraint "electron_test_apply_score""#));
    assert_eq!(sql("UPDATE electron_test_apply SET score = 5 WHERE id = 2 RETURNING updated_at IS NOT NULL"), ["t"]);
    // partial unique applies only to rows matching its condition
    assert_eq!(sql_try("UPDATE electron_test_apply SET score = 5 WHERE id = 3").unwrap_err(), r#"duplicate key value violates unique constraint "electron_test_apply_score_where_score_5_unique""#);
    assert_eq!(sql_try("TRUNCATE electron_test_apply").unwrap_err(), "electron_test_apply: truncate is disabled");
    sql("DELETE FROM electron_test_apply WHERE id > 2");
    // another service's additions stay untouched
    sql("CREATE INDEX electron_test_apply_other ON electron_test_apply (score); ALTER TABLE electron_test_apply ADD COLUMN other text, ADD CONSTRAINT electron_test_apply_other_check CHECK (other <> '')");

    // column renamed and added; default reset; changed check replaced; guard swapped; schema `sql` runs
    let mut columns = fixed();
    columns.extend([json!({"name": "title", "datatype": "text", "is_not_null": true, "default": null, "identity": null, "old_name": "name"}), column("score", "smallint", false, Some("2")), column("joined_at", "timestamptz", false, None)]);
    let mut second = table(columns);
    second["primary_key"] = json!(["id"]);
    second["check"] = json!([{"name": "electron_test_apply_score", "sql": "score between 1 and 10"}]);
    second["is_delete_disabled"] = json!(true);
    let mut changed = schema(json!({"electron_test_apply": second}));
    changed["sql"] = json!({"view": "CREATE OR REPLACE VIEW electron_test_apply_view AS SELECT id, title FROM electron_test_apply"});
    deployment.schema(&changed.to_string());
    deployment.starts(PORT);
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
    deployment.starts(PORT);
    assert_eq!(sql(COLUMNS), std::slice::from_ref(&renamed));

    // existing column with other datatype or null rule stops startup; nothing applied
    let mut columns = fixed();
    columns.extend([column("title", "bigint", false, None), column("extra", "text", false, None)]);
    let mut wrong = table(columns);
    wrong["primary_key"] = json!(["id"]);
    deployment.schema(&schema(json!({"electron_test_apply": wrong})).to_string());
    let (code, message) = deployment.stops(&postgres_url());
    assert_eq!(code, Some(1));
    assert!(message.contains("table 'electron_test_apply' column 'title' is (text, is_not_null: true, identity: null) in the database but (bigint, is_not_null: false, identity: null) in the schema"), "got: {message}");
    assert_eq!(sql(COLUMNS), std::slice::from_ref(&renamed));

    // caught before applying: index Postgres rejects; new is_not_null column without default on a table with rows
    let mut columns = fixed();
    columns.extend([column("title", "text", true, None), column("score", "smallint", false, Some("2")), column("joined_at", "timestamptz", false, None)]);
    let mut good = table(columns.clone());
    good["primary_key"] = json!(["id"]);
    good["check"] = json!([{"name": "electron_test_apply_score", "sql": "score between 1 and 10"}]);
    good["is_delete_disabled"] = json!(true);
    let mut typo = good.clone();
    typo["index"] = json!([{"method": "btree", "on": "joined_at", "where": null}, {"method": "btree", "on": "nothing_here", "where": null}]);
    deployment.schema(&schema(json!({"electron_test_apply": typo})).to_string());
    let (code, message) = deployment.stops(&postgres_url());
    assert_eq!(code, Some(1));
    assert!(message.contains("table 'electron_test_apply' index on 'nothing_here' (btree) is not accepted: ERROR 42703: column \"nothing_here\" does not exist"), "got: {message}");
    assert_eq!(sql("SELECT count(*) FROM pg_indexes WHERE tablename = 'electron_test_apply'"), ["2"]);
    // same for a bad `where`, on index and unique
    typo["index"] = json!([{"method": "btree", "on": "joined_at", "where": "nothing_here = 1"}]);
    deployment.schema(&schema(json!({"electron_test_apply": typo})).to_string());
    let (_, message) = deployment.stops(&postgres_url());
    assert!(message.contains("table 'electron_test_apply' index on 'joined_at' (btree) where 'nothing_here = 1' is not accepted: ERROR 42703"), "got: {message}");
    typo["index"] = json!([]);
    typo["unique"] = json!([{"column": ["title"], "where": "nothing_here = 1"}]);
    deployment.schema(&schema(json!({"electron_test_apply": typo})).to_string());
    let (_, message) = deployment.stops(&postgres_url());
    assert!(message.contains("table 'electron_test_apply' unique where 'nothing_here = 1' is not accepted: ERROR 42703"), "got: {message}");
    // `on` is only the bracket contents: SQL closing them is refused at file read, before any database call
    typo["unique"] = json!([]);
    typo["index"] = json!([{"method": "btree", "on": "joined_at) WHERE (score = 1", "where": null}]);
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
    seeded["unique"] = json!([{"column": ["name"], "where": null}]);
    let mut leaning = schema(json!({"electron_test_replica": seeded}));
    leaning["sql"] = json!({"seed": "INSERT INTO electron_test_replica (name) VALUES ('one') ON CONFLICT (name) DO NOTHING"});
    deployment.schema(&leaning.to_string());
    deployment.starts(PORT);
    deployment.starts(PORT);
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

    // read-only: nothing applied; schema checked against the database
    deployment.is_read_only = true;
    deployment.schema(&schema(json!({"electron_test_apply": good.clone()})).to_string());
    deployment.starts(PORT);
    deployment.schema(&schema(json!({"electron_test_apply": filled, "electron_test_replica": table(vec![column("name", "text", true, None)])})).to_string());
    let (code, message) = deployment.stops(&postgres_url());
    assert_eq!(code, Some(1));
    assert!(message.contains("table 'electron_test_apply' column 'must' is in the schema but not in the database"), "got: {message}");
    assert!(message.contains("table 'electron_test_replica' is in the schema but not in the database"), "got: {message}");
    assert_eq!(sql("SELECT to_regclass('electron_test_replica')::text IS NULL"), ["t"]);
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

#[test]
fn pgweb_page_and_first_actions() {
    const PORT: u16 = 8054;
    sql("DROP TABLE IF EXISTS electron_test_pgweb");
    let deployment = Deployment::new("pgweb");
    deployment.schema(&schema_plain("electron_test_pgweb"));
    let _server = deployment.serve(PORT);

    // page served as in repo; no other page
    let (code, page) = request(PORT, "GET", "/page/pgweb");
    assert_eq!(code, 200);
    assert_eq!(page, include_str!("../static/pgweb.html"));
    assert_eq!(request(PORT, "GET", "/page/nothing"), (404, r#"{"status":0,"message":"page not found"}"#.to_string()));

    // API page and /openapi.json: every api.json route with its id and inputs
    assert_eq!(request(PORT, "GET", "/page/api"), (200, include_str!("../static/api.html").to_string()));
    let (code, text) = request(PORT, "GET", "/openapi.json");
    assert_eq!(code, 200);
    let document: Value = serde_json::from_str(&text).expect("the API list is JSON");
    let api: Value = serde_json::from_str(include_str!("../api.json")).unwrap();
    for (key, entry) in api.as_object().unwrap() {
        let (method, path) = key.split_once(' ').unwrap();
        assert_eq!(document["paths"][path][method.to_lowercase()]["x-id"], entry["id"], "{key}");
    }
    assert_eq!(document["paths"]["/page/{name}"]["get"]["parameters"][0]["name"], "name");
    assert_eq!(document["paths"]["/pgweb"]["post"]["requestBody"]["content"]["application/json"]["schema"]["required"], json!(["action"]));
    // ETag: 304, no body
    for path in ["/page/api", "/page/pgweb", "/openapi.json"] {
        let head = head_of(PORT, path, &[]);
        let mark = head.lines().find_map(|line| line.strip_prefix("etag: ")).expect("a mark").to_string();
        assert!(head_of(PORT, path, &[("If-None-Match", &mark)]).starts_with("HTTP/1.1 304"), "{path}");
    }

    // only its own page on this machine may call it
    assert_eq!(send(PORT, "POST", "/pgweb", &[], r#"{"action":"schema"}"#), (415, r#"{"status":0,"message":"pgweb requires Content-Type: application/json"}"#.to_string()));
    // not local (here: proxy header): one answer, saying where to open it
    let local_only = format!(r#"{{"status":0,"message":"PgWeb is a developer tool: it works only on your own machine. Open it at http://localhost:{PORT}/page/pgweb on the machine that runs the server."}}"#);
    assert_eq!(send(PORT, "POST", "/pgweb", &[("Content-Type", "application/json"), ("X-Forwarded-For", "1.2.3.4")], r#"{"action":"schema"}"#), (403, local_only));
    assert_eq!(send(PORT, "POST", "/pgweb", &[("Content-Type", "application/json"), ("Origin", "http://evil.example")], r#"{"action":"schema"}"#).0, 403);

    // nothing before connect; bad URL doesn't connect
    assert_eq!(pgweb(PORT, json!({"action": "schema"})), (400, json!({"status": 0, "message": "not_connected"})));
    assert_eq!(pgweb(PORT, json!({"action": "connect"})), (400, json!({"status": 0, "message": "dsn is required"})));
    // body read like every route's: `action` required, its keys follow
    assert_eq!(pgweb(PORT, json!({"dsn": "postgres://localhost:1/nothing"})), (400, json!({"status": 0, "message": "'action' is required"})));
    assert_eq!(send(PORT, "POST", "/pgweb", &[("Content-Type", "application/json")], "not json"), (400, r#"{"status":0,"message":"the body must be a JSON object"}"#.to_string()));
    assert_eq!(pgweb(PORT, json!({"action": "connect", "dsn": "postgres://localhost:1/nothing"})).0, 400);
    assert_eq!(pgweb(PORT, json!({"action": "schema"})).1["message"], "not_connected");

    // connect returns the tree; then schema and info work
    let database = sql("SELECT current_database()").remove(0);
    let (code, answer) = pgweb(PORT, json!({"action": "connect", "dsn": postgres_url()}));
    assert_eq!(code, 200, "{answer}");
    assert_eq!(answer["message"]["database"], database);
    assert!(answer["message"]["version"].as_str().unwrap().starts_with("PostgreSQL "));
    let tables = |answer: &Value| answer["message"]["tree"]["public"]["table"].as_array().unwrap().clone();
    assert!(tables(&answer).contains(&json!({"name": "electron_test_pgweb"})));
    assert_eq!(pgweb(PORT, json!({"action": "nothing"})), (400, json!({"status": 0, "message": "invalid action: nothing"})));
    let (code, again) = pgweb(PORT, json!({"action": "schema"}));
    assert_eq!(code, 200);
    assert!(tables(&again).contains(&json!({"name": "electron_test_pgweb"})));

    let (code, info) = pgweb(PORT, json!({"action": "info"}));
    assert_eq!(code, 200, "{info}");
    let message = &info["message"];
    assert_eq!(message["database"], database);
    assert_eq!(message["schema_scope"], "public");
    // other tests create and drop tables meanwhile: no exact count
    assert!(message["tables"].as_u64().unwrap() >= 1);
    assert!(message["database_size_bytes"].as_u64().unwrap() > 0);
    assert!(message["tables_size_bytes"].is_string());
    assert_eq!(message["connection_url"], answer["message"]["connection_url"]);

    assert_eq!(pgweb(PORT, json!({"action": "disconnect"})), (200, json!({"status": 1, "message": {}})));
    assert_eq!(pgweb(PORT, json!({"action": "info"})).1["message"], "not_connected");
    sql("DROP TABLE IF EXISTS electron_test_pgweb");
}

// PgWeb has no setting of its own: switched off in api.json like any route
#[test]
fn pgweb_is_switched_off_in_api_json() {
    const PORT: u16 = 8055;
    let deployment = Deployment::new("pgweb_disabled");
    deployment.api(&api_with("POST /pgweb", r#"{"id": 4, "is_active": false, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": null, "is_log": false, "cache": null}"#));
    deployment.schema(&schema_plain("electron_test_pgweb_off"));
    let _server = deployment.serve(PORT);
    assert_eq!(pgweb(PORT, json!({"action": "schema"})), (404, json!({"status": 0, "message": "route is switched off"})));
    drop(_server);
    // behind a proxy it answers local-only to everyone; its page shows that line alone
    let mut deployment = deployment;
    deployment.api(&api_unlogged());
    deployment.setting = vec![("server.is_behind_proxy", json!(true))];
    let _server = deployment.serve(PORT);
    assert_eq!(pgweb(PORT, json!({"action": "schema"})), (403, json!({"status": 0, "message": format!("PgWeb is a developer tool: it works only on your own machine. Open it at http://localhost:{PORT}/page/pgweb on the machine that runs the server.")})));
    assert!(request(PORT, "GET", "/page/pgweb").1.contains("const LOCAL_ONLY = 'PgWeb is a developer tool: it works only on your own machine.';"));
    sql("DROP TABLE IF EXISTS electron_test_pgweb_off");
}

// `api_unlogged` with one entry set to `value`
fn api_with(key: &str, value: &str) -> String {
    let mut api: serde_json::Map<String, Value> = serde_json::from_str(&api_unlogged()).unwrap();
    api.insert(key.to_string(), serde_json::from_str(value).unwrap());
    Value::Object(api).to_string()
}

#[test]
fn api_file_problems_stop_startup() {
    let deployment = Deployment::new("api_file");
    deployment.schema(&schema_plain("electron_test_api_file"));

    // an unwritten Electron route keeps its entry; an entry for no route stops startup
    let mut api: serde_json::Map<String, Value> = serde_json::from_str(&api_unlogged()).unwrap();
    api.remove("GET /health");
    api.insert("GET /nothing".to_string(), json!({"id": 90, "is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": null, "is_log": false, "cache": null}));
    deployment.api(&Value::Object(api).to_string());
    let (code, message) = deployment.stops(&postgres_url());
    assert_eq!(code, Some(1));
    assert!(message.contains("'api.json': 'GET /nothing': is not a route of Electron's, so it is the project's own, with every key of an entry written: missing field `sql`") && !message.contains("'GET /health'"), "got: {message}");
    // a project route's work is a statement or code; the `electron` binary has no code, so naming code
    // stops it and says who starts such a project
    let own = |work: Value| {
        let mut api: Value = serde_json::from_str(&api_unlogged()).unwrap();
        api["GET /nothing"] = json!({"id": 1000, "is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": null, "is_log": false, "cache": null, "access": null});
        api["GET /nothing"].as_object_mut().unwrap().extend(work.as_object().unwrap().clone());
        deployment.api(&api.to_string());
        deployment.stops(&postgres_url())
    };
    let (code, message) = own(json!({"sql": null, "code": null, "input": {}, "is_one_row": null}));
    assert!(code == Some(1) && message.contains("'api.json': 'GET /nothing': is not a route of Electron's, so it is the project's own and needs its work: sql (a file of the folder 'sql') or code (a route of the project's program)"), "got: {message}");
    let (code, message) = own(json!({"sql": null, "code": "nothing_read", "input": {}, "is_one_row": null}));
    assert!(code == Some(1) && message.contains("'api.json': 'GET /nothing': code 'nothing_read' is not a route of this program: a project with routes in code is started by its own program, which names each with .route(\"nothing_read\", ...) (see 'electron guide code')"), "got: {message}");
    // `--json`: problems as one stdout object (file, key, topic each); stderr only the introduction
    let Output { status, stdout, stderr } = deployment.command(&postgres_url()).arg("--json").output().expect("the server binary starts");
    let answer: Value = serde_json::from_slice(&stdout).expect("one JSON object");
    assert_eq!((status.code(), String::from_utf8_lossy(&stderr).as_ref()), (Some(1), INTRODUCED));
    assert_eq!(answer, json!({"ok": false, "problems": [{"file": "api.json", "key": "GET /nothing", "message": "code 'nothing_read' is not a route of this program: a project with routes in code is started by its own program, which names each with .route(\"nothing_read\", ...) (see 'electron guide code')", "topic": "code"}]}));
    // an Electron route's four work keys are not a project's to write
    deployment.api(&api_with("GET /health", r#"{"is_active": true, "sql": null, "input": {}}"#));
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains("'api.json': 'GET /health': 'sql' is not written on a route of Electron's: its work is Electron's own") && message.contains("'GET /health': 'input' is not written"), "got: {message}");

    // an Electron route writes only the keys it changes, never its id; an unknown key is named with its route
    deployment.api(&api_with("GET /health", r#"{"id": 3, "is_active": true}"#));
    let (code, message) = deployment.stops(&postgres_url());
    assert_eq!(code, Some(1));
    assert!(message.contains("'api.json': 'GET /health': id 2 is Electron's own and cannot be changed"), "got: {message}");
    deployment.api(&api_with("GET /health", r#"{"id": 2, "is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": null, "is_log": false, "cache": null, "timeout": 5}"#));
    assert!(deployment.stops(&postgres_url()).1.contains("'api.json': 'GET /health': unknown field `timeout`"));
    // a cache that would answer wrongly is refused: on a write route, without a user, or shared on /my
    let mut api: Value = serde_json::from_str(&api_unlogged()).unwrap();
    api["POST /login"]["cache"] = json!({"ttl_sec": 60, "is_per_user": false});
    api["GET /health"]["cache"] = json!({"ttl_sec": 0, "is_per_user": true});
    api["GET /my/profile"]["cache"] = json!({"ttl_sec": 60, "is_per_user": false});
    deployment.api(&api.to_string());
    let message = deployment.stops(&postgres_url()).1;
    for problem in ["'POST /login': cache is only for a GET route", "'GET /health': cache ttl_sec must be 1 to 86400", "'GET /health': cache is_per_user is true, so is_token must be true (without a token there is no user)", "'GET /my/profile': a /my route answers the caller's own data, so cache is_per_user must be true"] {
        assert!(message.contains(&format!("'api.json': {problem}")), "got: {message}");
    }

    // a route written twice is refused (would keep only the last), and so is a key twice in one entry
    deployment.api(r#"{"GET /health": {"is_active": false}, "GET /health": {"is_active": true}}"#);
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains("electron: 'api.json': not a valid api file: key 'GET /health' is written twice at line 1 column 51"), "got: {message}");
    deployment.api(r#"{"GET /health": {"is_active": false, "is_active": true}}"#);
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains("electron: 'api.json': not a valid api file: key 'is_active' is written twice"), "got: {message}");

    std::fs::remove_file(deployment.folder.join("api.json")).unwrap();
    assert!(deployment.stops(&postgres_url()).1.contains("'api.json' cannot be read"));
    assert_eq!(sql("SELECT to_regclass('electron_test_api_file')::text IS NULL"), ["t"]);
}

// stdout gets one object once listening; own lines go to stderr
#[test]
fn a_start_with_json_says_one_object_when_it_listens() {
    const PORT: u16 = 8061;
    let mut command = electron();
    command.arg("--json").env("PORT", PORT.to_string()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut server = Server(command.spawn().expect("the server binary starts"));
    let mut line = String::new();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(server.0.stdout.take().unwrap()), &mut line).unwrap();
    assert_eq!(line, format!("{{\"ok\":true,\"port\":{PORT}}}\n"));
    assert_eq!(request(PORT, "GET", "/health").0, 200);
}

#[test]
fn api_entry_is_enforced_on_each_request() {
    const PORT: u16 = 8056;
    let deployment = Deployment::new("api_enforced");
    deployment.schema(&schema_plain("electron_test_api_enforced"));
    let api: Value = serde_json::from_str(&api_with("GET /", r#"{"id": 1, "is_active": false, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": null, "is_log": false, "cache": null}"#)).unwrap();
    let mut api = api.as_object().unwrap().clone();
    api.insert("GET /health".to_string(), json!({"id": 2, "is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": {"limit": 2, "window_sec": 60}, "is_log": false, "cache": null}));
    deployment.api(&Value::Object(api).to_string());
    let _server = deployment.serve(PORT);

    // switched off: answers as if missing
    assert_eq!(request(PORT, "GET", "/"), (404, r#"{"status":0,"message":"route is switched off"}"#.to_string()));

    // third call in the window refused; other routes unaffected
    assert_eq!(request(PORT, "GET", "/health").0, 200);
    assert_eq!(request(PORT, "GET", "/health").0, 200);
    let (code, body) = request(PORT, "GET", "/health");
    assert_eq!(code, 429);
    assert!(body.starts_with(r#"{"status":0,"message":"rate limit reached: try again in "#), "got: {body}");
    assert_eq!(request(PORT, "GET", "/page/pgweb").0, 200);

    // unknown path or method is answered without an entry
    assert_eq!(request(PORT, "GET", "/nothing").0, 404);
    assert_eq!(request(PORT, "POST", "/health").0, 405);
    sql("DROP TABLE IF EXISTS electron_test_api_enforced");
}

fn pgweb_ok(port: u16, body: Value) -> Value {
    let (code, answer) = pgweb(port, body.clone());
    assert_eq!(code, 200, "{body}: {answer}");
    answer["message"].clone()
}

fn pgweb_refused(port: u16, body: Value) -> String {
    let (code, answer) = pgweb(port, body.clone());
    assert_eq!(code, 400, "{body}: {answer}");
    answer["message"].as_str().unwrap().to_string()
}

#[test]
fn pgweb_grid_console_and_catalog() {
    const PORT: u16 = 8057;
    sql("DROP TABLE IF EXISTS electron_test_grid");
    sql("CREATE TABLE electron_test_grid (id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, name text NOT NULL, amount numeric(10,2), is_ok boolean, born date, seen_at timestamptz, tags text[], data jsonb, ratio float8, uid uuid, span interval, big bigint, note varchar(20) DEFAULT 'none')");
    sql("INSERT INTO electron_test_grid (name, amount, is_ok, born, seen_at, tags, data, ratio, uid, span, big) SELECT 'row ' || n, n + 0.5, n % 2 = 0, DATE '2026-12-01' + n::int, TIMESTAMPTZ '2026-12-02 10:05:09.5+00', ARRAY['a', NULL, 'c \"q\"'], jsonb_build_object('n', n), n / 4.0, '12121212-1212-1212-1212-121212121212', INTERVAL '1 day 2 hours', 9007199254740993 FROM generate_series(1, 25) n");
    let deployment = Deployment::new("pgweb_grid");
    deployment.schema(&schema_plain("electron_test_grid_none"));
    let _server = deployment.serve(PORT);
    pgweb_ok(PORT, json!({"action": "connect", "dsn": postgres_url()}));
    let table = "electron_test_grid";

    // first page with metadata, newest first since the key is a whole-number id; the page sends flags as 1/0
    let first = pgweb_ok(PORT, json!({"action": "rows", "table": table, "limit": 10, "is_meta": 1}));
    assert_eq!(first["cols"], json!(["id", "name", "amount", "is_ok", "born", "seen_at", "tags", "data", "ratio", "uid", "span", "big", "note"]));
    assert_eq!(first["rows"].as_array().unwrap().len(), 10);
    // values as the page expects: exact numbers as text, ISO dates, json as text, unknown types as Postgres writes them
    assert_eq!(first["rows"][0], json!([25, "row 25", "25.50", false, "2026-12-26", "2026-12-02T10:05:09.500000+00:00", ["a", null, "c \"q\""], "{\"n\": 25}", 6.25, "12121212-1212-1212-1212-121212121212", "1 day 02:00:00", "9007199254740993", "none"]));
    assert_eq!(first["after"], "[\"16\"]");
    assert_eq!(first["meta"]["pk"], "id");
    assert_eq!(first["meta"]["latest_first"], true);
    assert_eq!(first["meta"]["columns"][0], json!({"position": 1, "name": "id", "type": "bigint", "key_type": "Primary", "nullable": false, "default_value": null, "generated": "Identity always"}));
    assert_eq!(first["meta"]["columns"][2]["type"], "numeric(10,2)");
    assert!(first["ms"].is_number());

    // cursor to the end
    let second = pgweb_ok(PORT, json!({"action": "rows", "table": table, "limit": 10, "pk": "id", "is_desc": 1, "after": first["after"]}));
    assert_eq!(second["rows"][0][0], 15);
    let third = pgweb_ok(PORT, json!({"action": "rows", "table": table, "limit": 10, "pk": "id", "is_desc": true, "after": second["after"]}));
    assert_eq!((third["rows"].as_array().unwrap().len(), &third["after"]), (5, &Value::Null));

    // every operator kind, joined by and / or
    let filtered = pgweb_ok(PORT, json!({"action": "rows", "table": table, "pk": "id", "filters": [{"col": "amount", "op": ">", "value": 20}, {"col": "is_ok", "op": "=", "value": "true"}]}));
    assert_eq!(filtered["rows"].as_array().unwrap().iter().map(|row| row[0].as_i64().unwrap()).collect::<Vec<_>>(), [20, 22, 24]);
    let either = pgweb_ok(PORT, json!({"action": "rows", "table": table, "pk": "id", "filter_join": "or", "filters": [{"col": "name", "op": "ILIKE", "value": "ROW 3"}, {"col": "born", "op": "LIKE", "value": "2026-12-05%"}, {"col": "note", "op": "IS NULL"}]}));
    assert_eq!(either["rows"].as_array().unwrap().iter().map(|row| row[0].as_i64().unwrap()).collect::<Vec<_>>(), [3, 4]);
    assert_eq!(pgweb_refused(PORT, json!({"action": "rows", "table": table, "filters": [{"col": "nothing", "op": "="}]})), "unknown filter column: nothing");
    assert_eq!(pgweb_refused(PORT, json!({"action": "rows", "table": table, "filters": [{"col": "name", "op": "; drop"}]})), "invalid filter operator");
    assert_eq!(pgweb_refused(PORT, json!({"action": "rows"})), "table is required");

    // long values come as a preview; the whole row is read by its key
    sql("UPDATE electron_test_grid SET name = repeat('x', 40000) WHERE id = 7");
    let cut = pgweb_ok(PORT, json!({"action": "rows", "table": table, "pk": "id", "limit": 7}));
    assert_eq!(cut["cut"], json!([[6, 1]]));
    assert_eq!(cut["rows"][6][1].as_str().unwrap().len(), 1000);
    let whole = pgweb_ok(PORT, json!({"action": "row", "table": table, "pk": "id", "pk_value": 7}));
    assert_eq!(whole["rows"][0][1].as_str().unwrap().len(), 40000);

    // update_cell: value, NULL, default; refused if the cell changed meanwhile
    let updated = pgweb_ok(PORT, json!({"action": "update_cell", "table": table, "column": "amount", "pk_value": 1, "original": "1.50", "value": "99.25"}));
    assert_eq!(updated["rows"][0][2], "99.25");
    assert_eq!(pgweb_refused(PORT, json!({"action": "update_cell", "table": table, "column": "amount", "pk_value": 1, "original": "1.50", "value": "5"})), "this cell changed since the rows were loaded; reload and try again");
    assert_eq!(pgweb_ok(PORT, json!({"action": "update_cell", "table": table, "column": "is_ok", "pk_value": 1, "original": false, "is_null": true}))["rows"][0][3], Value::Null);
    assert_eq!(pgweb_ok(PORT, json!({"action": "update_cell", "table": table, "column": "note", "pk_value": 1, "original": "none", "value": "x"}))["rows"][0][12], "x");
    assert_eq!(pgweb_ok(PORT, json!({"action": "update_cell", "table": table, "column": "note", "pk_value": 1, "original": "x", "is_default": true}))["rows"][0][12], "none");
    assert_eq!(pgweb_refused(PORT, json!({"action": "update_cell", "table": table, "column": "id", "pk_value": 1, "value": "5"})), "the primary key column cannot be edited here");
    assert_eq!(pgweb_refused(PORT, json!({"action": "update_cell", "table": table, "column": "amount", "pk_value": 1, "value": "5", "is_read_only": true})), "read-only mode: turn it off to change data");
    assert_eq!(pgweb_refused(PORT, json!({"action": "update_cell", "table": table, "column": "amount", "pk_value": 999, "value": "5"})), "row not found: it was deleted or its key changed; reload the rows");

    let inserted = pgweb_ok(PORT, json!({"action": "insert_row", "table": table, "values": {"name": "new", "amount": "7", "tags": "{x,y}", "is_ok": null}}));
    assert_eq!((&inserted["rows"][0][0], &inserted["rows"][0][1], &inserted["rows"][0][2], &inserted["rows"][0][6]), (&json!(26), &json!("new"), &json!("7.00"), &json!(["x", "y"])));
    assert_eq!(pgweb_refused(PORT, json!({"action": "insert_row", "table": table, "values": {"id": "5", "name": "n"}})), "id is filled by the database and cannot be set");
    let shown: Value = inserted["cols"].as_array().unwrap().iter().zip(inserted["rows"][0].as_array().unwrap()).map(|(column, value)| (column.as_str().unwrap().to_string(), value.clone())).collect::<serde_json::Map<_, _>>().into();
    let mut changed = shown.clone();
    changed["name"] = json!("other");
    assert_eq!(pgweb_refused(PORT, json!({"action": "delete_row", "table": table, "pk_value": 26, "original": changed})), "this row changed since it was loaded; reload and try again");
    assert_eq!(pgweb_ok(PORT, json!({"action": "delete_row", "table": table, "pk_value": 26, "original": shown})), json!({"deleted": 1}));
    assert_eq!(sql("SELECT count(*) FROM electron_test_grid"), ["25"]);

    // query: rows, write status, script, guards, read-only
    let result = pgweb_ok(PORT, json!({"action": "query", "sql": "SELECT id, amount, span FROM electron_test_grid WHERE id <= 2 ORDER BY id;"}));
    assert_eq!(result, json!({"cols": ["id", "amount", "span"], "rows": [[1, "99.25", "1 day 02:00:00"], [2, "2.50", "1 day 02:00:00"]], "truncated": false, "limit": null}));
    assert_eq!(pgweb_ok(PORT, json!({"action": "query", "sql": "SELECT n FROM generate_series(1, 10050) n"}))["rows"].as_array().unwrap().len(), 10000);
    assert_eq!(pgweb_ok(PORT, json!({"action": "query", "sql": "SELECT n FROM generate_series(1, 10050) n"}))["limit"], "rows");
    assert_eq!(pgweb_ok(PORT, json!({"action": "query", "sql": "UPDATE electron_test_grid SET note = 'q' WHERE id <= 3"}))["rows"], json!([["UPDATE 3"]]));
    assert_eq!(pgweb_ok(PORT, json!({"action": "query", "sql": "UPDATE electron_test_grid SET note = 'r' WHERE id = 1 RETURNING id, note"}))["rows"], json!([[1, "r"]]));
    // a script answers its last statement's rows, or how many statements ran
    assert_eq!(pgweb_ok(PORT, json!({"action": "query", "sql": "SELECT 1; SELECT id, name FROM electron_test_grid WHERE id = 2"})), json!({"cols": ["id", "name"], "rows": [["2", "row 2"]], "truncated": false, "limit": null}));
    assert_eq!(pgweb_ok(PORT, json!({"action": "query", "sql": "SELECT 1; UPDATE electron_test_grid SET note = 'p' WHERE id = 2"}))["rows"], json!([["OK: 2 statements"]]));
    assert!(pgweb_ok(PORT, json!({"action": "query", "sql": "EXPLAIN SELECT * FROM electron_test_grid", "is_explain": true}))["rows"][0][0].as_str().unwrap().contains("Seq Scan"));
    assert_eq!(pgweb_ok(PORT, json!({"action": "query", "sql": "SHOW server_version_num"}))["cols"], json!(["server_version_num"]));
    assert_eq!(pgweb_refused(PORT, json!({"action": "query", "sql": "DELETE FROM electron_test_grid"})), "unbounded_write");
    assert_eq!(pgweb_refused(PORT, json!({"action": "query", "sql": "SELECT * FROM electron_test_nothing"})), "relation \"electron_test_nothing\" does not exist");
    assert!(pgweb_refused(PORT, json!({"action": "query", "sql": "UPDATE electron_test_grid SET note = 's' WHERE id = 1", "is_read_only": true})).contains("read-only transaction"));
    assert_eq!(pgweb_ok(PORT, json!({"action": "query", "sql": "SELECT count(*) FROM electron_test_grid", "is_read_only": true, "query_id": "q1"}))["rows"], json!([[25]]));
    assert_eq!(pgweb_ok(PORT, json!({"action": "cancel", "query_id": "not running"})), json!({"canceled": false}));

    // stream: each file format
    let download = |body: Value| send(PORT, "POST", "/pgweb", &[("Content-Type", "application/json")], &body.to_string());
    let rows_sql = "SELECT id, name, is_ok FROM electron_test_grid WHERE id BETWEEN 2 AND 3 ORDER BY id";
    assert_eq!(download(json!({"action": "stream", "sql": rows_sql})), (200, "id,name,is_ok\n2,row 2,t\n3,row 3,f\n".to_string()));
    assert_eq!(download(json!({"action": "stream", "sql": "SHOW server_version_num"})).1.lines().next(), Some("server_version_num"));
    assert_eq!(download(json!({"action": "stream", "sql": rows_sql, "file_format": "jsonl"})).1, "{\"id\":2,\"name\":\"row 2\",\"is_ok\":true}\n{\"id\":3,\"name\":\"row 3\",\"is_ok\":false}\n");
    let insert = download(json!({"action": "stream", "sql": rows_sql, "file_format": "insert", "table_name": "copy_of"})).1;
    assert!(insert.contains("CREATE TABLE \"copy_of\" (\n    \"id\" bigint,\n    \"name\" text,\n    \"is_ok\" boolean\n);"), "{insert}");
    assert!(insert.ends_with("INSERT INTO \"copy_of\" (\"id\", \"name\", \"is_ok\") VALUES\n('2', 'row 2', 'true'),\n('3', 'row 3', 'false');\n"), "{insert}");
    let copy = download(json!({"action": "stream", "sql": rows_sql, "file_format": "copy", "is_create": false})).1;
    assert!(copy.ends_with("COPY \"query_result\" (\"id\", \"name\", \"is_ok\") FROM stdin;\n2\trow 2\tt\n3\trow 3\tf\n\\.\n") && !copy.contains("CREATE TABLE"), "{copy}");
    assert_eq!(download(json!({"action": "stream", "sql": "SELECT * FROM electron_test_nothing"})), (400, r#"{"status":0,"message":"relation \"electron_test_nothing\" does not exist"}"#.to_string()));
    assert_eq!(pgweb_refused(PORT, json!({"action": "stream", "sql": "SHOW all", "file_format": "jsonl"})), "SQL dumps and JSON Lines need SQL that reads rows (SELECT, WITH, VALUES or TABLE)");

    // every catalog list and detail part answers
    for kind in ["tables", "views", "materialized_views", "columns", "indexes", "constraints", "primary_keys", "foreign_keys", "unique_constraints", "policies", "sequences", "functions", "procedures", "triggers", "internal_triggers", "extensions", "extension_relations", "extension_routines"] {
        let list = pgweb_ok(PORT, json!({"action": "catalog", "kind": kind}));
        assert!(list["columns"].is_array() && list["rows"].is_array(), "{kind}: {list}");
    }
    let tables = pgweb_ok(PORT, json!({"action": "catalog", "kind": "tables"}));
    assert!(tables["rows"].as_array().unwrap().iter().any(|row| row["name"] == table && row["type"] == "Table"), "{tables}");
    for part in ["overview", "indexes", "constraints", "statistics", "ddl", "triggers", "policies", "privileges", "partitions", "dependencies"] {
        assert!(pgweb_ok(PORT, json!({"action": "detail", "table": table, "part": part}))["rows"].is_array(), "{part}");
    }
    assert_eq!(pgweb_ok(PORT, json!({"action": "detail", "table": table, "part": "indexes"}))["rows"].as_array().unwrap().len(), 1);
    assert_eq!(pgweb_refused(PORT, json!({"action": "catalog", "kind": "nothing"})), "invalid catalog: nothing");
    assert_eq!(pgweb_refused(PORT, json!({"action": "detail", "table": table, "part": "nothing"})), "invalid part: nothing");

    let health = pgweb_ok(PORT, json!({"action": "health"}));
    assert_eq!(health["server"]["database"], sql("SELECT current_database()")[0]);
    assert_eq!(health["upgrade"]["signals"].as_array().unwrap().iter().map(|signal| signal["name"].as_str().unwrap()).collect::<Vec<_>>(), ["Data size", "Connections", "Memory", "Work memory", "Write load", "Deadlocks"]);
    assert!(["ok", "watch", "upgrade"].contains(&health["upgrade"]["verdict"].as_str().unwrap()));
    assert!(health["size_bytes"].as_u64().unwrap() > 0 && health["long_queries"].is_array() && health["blocked"].is_array());
    let server = pgweb_ok(PORT, json!({"action": "server"}));
    assert!(server["overview"]["version"].is_string() && server["permissions"]["is_admin"].is_boolean());
    assert!(server["databases"].as_array().unwrap().iter().any(|database| database["name"] == health["server"]["database"]));
    assert!(server["roles"].is_array() && server["connections"].is_array());

    sql("DROP TABLE IF EXISTS electron_test_grid, electron_test_grid_none");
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

// repo's own schema.json and api.json, project .env (signup_role=2)
#[test]
fn a_user_signs_up_logs_in_and_owns_their_row() {
    const PORT: u16 = 8058;
    let mut _server = spawn(&mut electron(), PORT);
    wait_until_listening(PORT, &mut _server);
    let username = format!("electron_test_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let user = |password: &str, role: i64| json!({"username": username, "password": password, "role": role});

    // signup: role allowed by signup_role, password long enough, username the schema accepts, once
    let (code, pair) = call(PORT, "POST", "/signup", None, user("password-1", 2));
    assert_eq!(code, 200, "{pair}");
    let (access, refresh) = (pair["message"]["access_token"].as_str().unwrap().to_string(), pair["message"]["refresh_token"].as_str().unwrap().to_string());
    assert!(pair["message"]["refresh_token_expires_at"].as_u64() > pair["message"]["access_token_expires_at"].as_u64());
    assert_eq!(refused(PORT, "POST", "/signup", None, user("password-1", 3)), (403, "signup is not allowed for role 3".to_string()));
    assert_eq!(refused(PORT, "POST", "/signup", None, user("password-1", 2)), (409, "username already exists".to_string()));
    assert_eq!(refused(PORT, "POST", "/signup", None, json!({"username": "electron_test_short", "password": "short", "role": 2})), (400, "password must be 8 to 200 characters".to_string()));
    assert_eq!(refused(PORT, "POST", "/signup", None, json!({"username": "Electron_Test", "password": "password-1", "role": 2})), (400, "check failed: users_username_lowercase".to_string()));
    assert_eq!(sql(&format!("SELECT (password LIKE '$argon2id$%')::text || ' ' || (last_active_at IS NOT NULL)::text FROM users WHERE username = '{username}'")), ["true false"]);

    // login: body as declared; one answer for wrong password and unknown user
    assert_eq!(refused(PORT, "POST", "/login", None, json!({"username": username, "password": 5, "extra": 1})), (400, "'extra' is not accepted; 'password' must be text; 'role' is required".to_string()));
    let wrong = (401, "wrong username or password".to_string());
    assert_eq!(refused(PORT, "POST", "/login", None, user("password-2", 2)), wrong);
    assert_eq!(refused(PORT, "POST", "/login", None, json!({"username": "electron_test_nobody", "password": "password-1", "role": 2})), wrong);
    assert_eq!(refused(PORT, "POST", "/login", None, user("password-1", 3)), wrong);
    assert_eq!(call(PORT, "POST", "/login", None, user("password-1", 2)).0, 200);

    // /my needs the access token; nothing else passes for one
    assert_eq!(refused(PORT, "GET", "/my/profile", None, Value::Null), (401, "token missing".to_string()));
    assert_eq!(refused(PORT, "GET", "/my/profile", Some(&refresh), Value::Null), (401, "token invalid".to_string()));
    assert_eq!(refused(PORT, "GET", "/my/profile", Some("not-a-token"), Value::Null), (401, "token invalid".to_string()));
    let (code, profile) = call(PORT, "GET", "/my/profile", Some(&access), Value::Null);
    assert_eq!((code, &profile["message"]["username"], &profile["message"]["role"]), (200, &json!(username), &json!(2)));
    assert!(profile["message"].get("password").is_none(), "{profile}");
    // profile read is the only writer of last_active_at; the answer already has it
    assert!(profile["message"]["last_active_at"].is_string(), "{profile}");
    assert_eq!(sql(&format!("SELECT (last_active_at IS NOT NULL)::text FROM users WHERE username = '{username}'")), ["true"]);

    // only own name, email, mobile
    let (code, profile) = call(PORT, "PUT", "/my/profile-update", Some(&access), json!({"name": "Test User", "email": "test@example.com"}));
    assert_eq!((code, &profile["message"]["name"], &profile["message"]["email"], &profile["message"]["mobile"]), (200, &json!("Test User"), &json!("test@example.com"), &Value::Null));
    assert_eq!(call(PORT, "PUT", "/my/profile-update", Some(&access), json!({"email": null})).1["message"]["email"], Value::Null);
    assert_eq!(refused(PORT, "PUT", "/my/profile-update", Some(&access), json!({})), (400, "send at least one column to change".to_string()));
    assert_eq!(refused(PORT, "PUT", "/my/profile-update", Some(&access), json!({"role": 1})), (400, "'role' is not accepted".to_string()));

    // table `test` ships only under /admin: until a project writes access, other tiers' object routes reach no table
    for path in ["/my/object-read/test", "/private/object-read/test", "/private/object-export/test"] {
        assert_eq!(refused(PORT, "GET", path, Some(&access), Value::Null), (400, "table 'test' cannot be read".to_string()), "{path}");
    }
    assert_eq!(refused(PORT, "POST", "/my/object-create/test", Some(&access), json!({"title": "x"})), (400, "table 'test' cannot be created in".to_string()));

    // refresh takes the refresh token, never the access token
    assert_eq!(refused(PORT, "POST", "/token-refresh", Some(&access), Value::Null), (401, "token invalid".to_string()));
    let (code, renewed) = call(PORT, "POST", "/token-refresh", Some(&refresh), Value::Null);
    assert_eq!(code, 200, "{renewed}");
    assert_eq!(call(PORT, "GET", "/my/profile", renewed["message"]["access_token"].as_str(), Value::Null).0, 200);

    // new password, accepted length; old one then fails
    assert_eq!(refused(PORT, "PUT", "/my/password-update", Some(&access), json!({"password": "short"})), (400, "password must be 8 to 200 characters".to_string()));
    assert_eq!(refused(PORT, "PUT", "/my/password-update", Some(&access), json!({"password_current": "password-1", "password": "password-2"})), (400, "'password_current' is not accepted".to_string()));
    // tokens dated in whole seconds: wait into a second after `access` was made
    let second = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let made = second();
    while second() == made {
        std::thread::sleep(Duration::from_millis(20));
    }
    let (code, pair) = call(PORT, "PUT", "/my/password-update", Some(&access), json!({"password": "password-2"}));
    assert_eq!(code, 200, "{pair}");
    assert_eq!(refused(PORT, "GET", "/my/profile", Some(&access), Value::Null), (401, "token ended: renew it".to_string()));
    assert_eq!(refused(PORT, "POST", "/login", None, user("password-1", 2)), wrong);
    assert_eq!(call(PORT, "POST", "/login", None, user("password-2", 2)).0, 200);
    // refresh token older than a password change refused (change moved past the clock tolerance)
    sql(&format!("UPDATE users SET password_changed_at = now() + interval '1 minute' WHERE username = '{username}'"));
    assert_eq!(refused(PORT, "POST", "/token-refresh", Some(&refresh), Value::Null), (401, "password changed: log in again".to_string()));

    // the pair the change answered was made in the second it ended the others, so it is not ended
    let access = pair["message"]["access_token"].as_str().expect("the change answers a new pair").to_string();

    // deactivated: login, refresh and own-row writes refused at once; a read with an unexpired token still answers
    sql(&format!("UPDATE users SET deactivated_at = now(), password_changed_at = NULL WHERE username = '{username}'"));
    let deactivated = (403, "account deactivated".to_string());
    assert_eq!(refused(PORT, "POST", "/login", None, user("password-2", 2)), deactivated);
    assert_eq!(refused(PORT, "POST", "/token-refresh", Some(&refresh), Value::Null), deactivated);
    assert_eq!(refused(PORT, "PUT", "/my/profile-update", Some(&access), json!({"name": "x"})), deactivated);
    assert_eq!(refused(PORT, "PUT", "/my/password-update", Some(&access), json!({"password": "password-3"})), deactivated);
    assert_eq!(call(PORT, "GET", "/my/profile", Some(&access), Value::Null).0, 200);

    // on SIGTERM (as a host stops it) the server flushes held log lines; every logged call above is there
    let id = sql(&format!("SELECT id FROM users WHERE username = '{username}'"))[0].clone();
    let mut server = _server;
    Command::new("kill").args(["-TERM", &server.0.id().to_string()]).status().expect("the signal is sent");
    assert!(server.0.wait().expect("the server stops").success());
    let logged = |filter: &str| sql(&format!("SELECT count(*) FROM log_api WHERE created_at > now() - interval '1 minute' AND {filter}"))[0].parse::<i64>().unwrap();
    assert!(logged(&format!("created_by_id = {id} AND api_id = 9 AND method = 1 AND status_code = 200 AND error IS NULL")) >= 2, "the profile reads");
    assert_eq!(logged(&format!("created_by_id = {id} AND api_id = 10 AND method = 3 AND status_code = 400 AND error LIKE '%role%not accepted'")), 1);
    assert_eq!(logged(&format!("created_by_id = {id} AND api_id = 10 AND status_code = 403 AND error = 'account deactivated'")), 1);
    assert!(logged("created_by_id IS NULL AND api_id = 7 AND method = 2 AND status_code = 401 AND error = 'wrong username or password' AND ip_address = '127.0.0.1'") >= 3, "the refused logins");
    assert_eq!(logged("api_id = 2"), 0, "a route with is_log false is not logged");
    sql(&format!("DELETE FROM log_api WHERE created_by_id = {id}"));

    // the schema's guard refuses deleting a user: removed by hand
    sql(&format!("BEGIN; ALTER TABLE users DISABLE TRIGGER electron_delete_disabled; DELETE FROM users WHERE username = '{username}'; ALTER TABLE users ENABLE TRIGGER electron_delete_disabled; COMMIT"));
}

// `user_check_mode: postgres`: row read every request, so deactivation and lost role/permission apply
// at once. The repo's api.json has no such route, so /my/profile is switched to it (role 2, permission).
#[test]
fn postgres_mode_reads_the_user_on_every_request() {
    const PORT: u16 = 8060;
    let deployment = Deployment::new("postgres_mode");
    deployment.schema(SCHEMA_EMPTY);
    let mut api = api_shipped();
    let id = api["GET /my/profile"]["id"].clone();
    api["GET /my/profile"]["user_check_mode"] = json!("postgres");
    api["GET /my/profile"]["role"] = json!([2]);
    api["GET /my/profile"]["is_permission"] = json!(true);
    deployment.api(&api.to_string());
    let _server = deployment.serve(PORT);
    let username = format!("electron_test_mode_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let (code, pair) = call(PORT, "POST", "/signup", None, json!({"username": username, "password": "password-1", "role": 2}));
    assert_eq!(code, 200, "{pair}");
    let access = pair["message"]["access_token"].as_str().unwrap().to_string();
    let set = |change: &str| sql(&format!("UPDATE users SET {change} WHERE username = '{username}'"));

    // token made without the permission; the row decides at once, both ways
    assert_eq!(refused(PORT, "GET", "/my/profile", Some(&access), Value::Null), (403, "permission missing".to_string()));
    set(&format!("permissions = '{{{id}}}'"));
    assert_eq!(call(PORT, "GET", "/my/profile", Some(&access), Value::Null).0, 200);
    set("role = 3");
    assert_eq!(refused(PORT, "GET", "/my/profile", Some(&access), Value::Null), (403, "role not allowed".to_string()));
    set("role = 2, deactivated_at = now()");
    assert_eq!(refused(PORT, "GET", "/my/profile", Some(&access), Value::Null), (403, "account deactivated".to_string()));

    sql(&format!("BEGIN; ALTER TABLE users DISABLE TRIGGER electron_delete_disabled; DELETE FROM users WHERE username = '{username}'; ALTER TABLE users ENABLE TRIGGER electron_delete_disabled; COMMIT"));
}

// /admin routes change another user's row; only role 1 may call them
#[test]
fn an_admin_changes_another_users_profile_and_password() {
    const PORT: u16 = 8061;
    let deployment = Deployment::new("admin");
    deployment.schema(SCHEMA_EMPTY);
    // `deactivated_at` readable by any logged-in user: deactivated users are then answered too
    deployment.access(r#"{"GET /private/user-read": {"users": {"allowed_column": ["id", "username", "name", "deactivated_at"]}}}"#);
    let _server = deployment.serve(PORT);
    let username = format!("electron_test_admin_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let login = |name: &str, password: &str, role: i64| call(PORT, "POST", "/login", None, json!({"username": name, "password": password, "role": role}));
    let token = |answer: &(u16, Value)| answer.1["message"]["access_token"].as_str().expect("a token").to_string();

    let user = token(&call(PORT, "POST", "/signup", None, json!({"username": username, "password": "password-1", "role": 2})));
    let id: i64 = sql(&format!("SELECT id FROM users WHERE username = '{username}'"))[0].parse().unwrap();
    let admin = root_token(PORT);

    // admin routes need their own permission: refused without it, and without a token
    assert_eq!(refused(PORT, "PUT", "/admin/user-update", Some(&user), json!({"id": id, "name": "x"})), (403, "permission missing".to_string()));
    assert_eq!(refused(PORT, "PUT", "/admin/user-update", None, json!({"id": id, "name": "x"})), (401, "token missing".to_string()));

    // same columns as /my, for the user named by id
    let (code, profile) = call(PORT, "PUT", "/admin/user-update", Some(&admin), json!({"id": id, "name": "Set By Admin", "mobile": "9876543210"}));
    assert_eq!((code, &profile["message"]["id"], &profile["message"]["name"], &profile["message"]["updated_by_id"]), (200, &json!(id), &json!("Set By Admin"), &json!(1)));
    // any other unblocked column, cast by Postgres
    let (code, row) = call(PORT, "PUT", "/admin/user-update", Some(&admin), json!({"id": id, "parent_id": 1}));
    assert_eq!((code, &row["message"]["parent_id"]), (200, &json!(1)), "{row}");
    call(PORT, "PUT", "/admin/user-update", Some(&admin), json!({"id": id, "parent_id": null}));
    // username is its own action and permission; the profile route refuses it
    let (code, row) = call(PORT, "PUT", "/admin/user-username-update", Some(&admin), json!({"id": id, "username": format!("{username}_renamed")}));
    assert_eq!((code, &row["message"]["username"]), (200, &json!(format!("{username}_renamed"))), "{row}");
    call(PORT, "PUT", "/admin/user-username-update", Some(&admin), json!({"id": id, "username": username}));
    assert_eq!(refused(PORT, "PUT", "/admin/user-update", Some(&admin), json!({"id": id, "username": "other"})), (400, "'username' is not accepted".to_string()));
    assert_eq!(refused(PORT, "PUT", "/my/profile-update", Some(&user), json!({"username": "other"})), (400, "'username' is not accepted".to_string()));
    // permissions and role are separate actions/permissions: who hands out permissions cannot change roles
    let (code, row) = call(PORT, "PUT", "/admin/user-permission-update", Some(&admin), json!({"id": id, "permissions": [15, 16]}));
    assert_eq!((code, &row["message"]["role"], &row["message"]["permissions"]), (200, &json!(2), &json!([15, 16])), "{row}");
    let (code, row) = call(PORT, "PUT", "/admin/user-role-update", Some(&admin), json!({"id": id, "role": 3}));
    assert_eq!((code, &row["message"]["role"], &row["message"]["permissions"]), (200, &json!(3), &json!([15, 16])), "{row}");
    call(PORT, "PUT", "/admin/user-role-update", Some(&admin), json!({"id": id, "role": 2}));
    assert_eq!(refused(PORT, "PUT", "/admin/user-permission-update", Some(&admin), json!({"id": id, "permissions": [], "role": 3})), (400, "'role' is not accepted".to_string()));
    assert_eq!(refused(PORT, "PUT", "/admin/user-role-update", Some(&admin), json!({"id": id, "role": 3, "permissions": []})), (400, "'permissions' is not accepted".to_string()));
    assert_eq!(refused(PORT, "PUT", "/admin/user-role-update", Some(&admin), json!({"id": id})), (400, "'role' is required".to_string()));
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
        assert_eq!(refused(PORT, "PUT", "/admin/user-permission-update", Some(&admin), json!({"id": id, "permissions": permissions})), (400, message.to_string()));
    }
    let (_, row) = call(PORT, "PUT", "/admin/user-permission-update", Some(&admin), json!({"id": id, "permissions": []}));
    assert_eq!(row["message"]["permissions"], json!([]));
    call(PORT, "PUT", "/admin/user-permission-update", Some(&admin), json!({"id": id, "permissions": [15, 16]}));
    assert_eq!(refused(PORT, "PUT", "/admin/user-update", Some(&admin), json!({"id": id, "role": 3})), (400, "'role' is not accepted".to_string()));
    assert_eq!(refused(PORT, "PUT", "/admin/user-permission-update", Some(&admin), json!({"id": id})), (400, "'permissions' is required".to_string()));
    assert_eq!(refused(PORT, "PUT", "/admin/user-permission-update", Some(&admin), json!({"id": id, "permissions": [], "name": "x"})), (400, "'name' is not accepted".to_string()));
    // changed role or permissions ended the user's earlier tokens on token routes: log in again
    let user = token(&login(&username, "password-1", 2));
    // admin creates a user of any role but root's
    let made = format!("{username}_made");
    let (code, row) = call(PORT, "POST", "/admin/user-create", Some(&admin), json!({"username": made, "password": "password-1", "role": 3}));
    assert_eq!((code, &row["message"]["username"], &row["message"]["role"], &row["message"]["created_by_id"]), (200, &json!(made), &json!(3), &json!(1)), "{row}");
    assert!(row["message"].get("password").is_none());
    assert_eq!(login(&made, "password-1", 3).0, 200);
    assert_eq!(refused(PORT, "POST", "/admin/user-create", Some(&admin), json!({"username": made, "password": "password-1", "role": 3})), (409, "username already exists".to_string()));
    assert_eq!(refused(PORT, "POST", "/admin/user-create", Some(&admin), json!({"username": format!("{made}_2"), "password": "password-1", "role": 1})), (403, "role 1 is the root user's and cannot be given".to_string()));
    assert_eq!(refused(PORT, "POST", "/admin/user-create", Some(&admin), json!({"username": format!("{made}_2"), "password": "password-1", "role": 3, "name": "x"})), (400, "'name' is not accepted".to_string()));
    assert_eq!(refused(PORT, "POST", "/admin/user-create", Some(&user), json!({"username": format!("{made}_2"), "password": "password-1", "role": 3})), (403, "permission missing".to_string()));
    sql(&format!("BEGIN; ALTER TABLE users DISABLE TRIGGER electron_delete_disabled; DELETE FROM users WHERE username = '{made}'; ALTER TABLE users ENABLE TRIGGER electron_delete_disabled; COMMIT"));

    // each sensitive thing (password, role/permissions, state) has its own route; refused by the general
    // update, the owner's update, and each other's routes
    for column in ["password", "role", "permissions", "deactivated_at", "deactivated_by_id", "deactivated_reason"] {
        assert_eq!(refused(PORT, "PUT", "/admin/user-update", Some(&admin), json!({"id": id, column: null})), (400, format!("'{column}' is not accepted")));
        assert_eq!(refused(PORT, "PUT", "/my/profile-update", Some(&user), json!({column: null})), (400, format!("'{column}' is not accepted")));
    }
    assert_eq!(refused(PORT, "PUT", "/admin/user-permission-update", Some(&admin), json!({"id": id, "permissions": [], "password": "password-9"})), (400, "'password' is not accepted".to_string()));
    assert_eq!(refused(PORT, "PUT", "/admin/user-password-update", Some(&admin), json!({"id": id, "password": "password-1", "role": 3})), (400, "'role' is not accepted".to_string()));
    assert_eq!(refused(PORT, "PUT", "/admin/user-deactivate", Some(&admin), json!({"id": id, "reason": "x", "role": 3})), (400, "'role' is not accepted".to_string()));
    assert_eq!(refused(PORT, "PUT", "/admin/user-activate", Some(&admin), json!({"id": id, "permissions": []})), (400, "'permissions' is not accepted".to_string()));
    // blocked column, unknown column, wrong kind of value, value the table refuses
    assert_eq!(refused(PORT, "PUT", "/admin/user-update", Some(&admin), json!({"id": id, "created_at": "2026-01-01", "password": "x", "nothing": 1})), (400, "'created_at' is not accepted; 'password' is not accepted; 'nothing' is not accepted".to_string()));
    assert_eq!(refused(PORT, "PUT", "/admin/user-role-update", Some(&admin), json!({"id": id, "role": "three"})), (400, "'role' must be a whole number".to_string()));
    assert_eq!(refused(PORT, "PUT", "/admin/user-role-update", Some(&admin), json!({"id": id, "role": null})), (400, "'role' is required".to_string()));
    // role is a smallint from 1: out of range refused by the route's input like any value
    for (role, message) in [(0, "'role' must be from 1 to 32767"), (-1, "'role' must be from 1 to 32767"), (99999, "'role' must be a whole number (smallint)")] {
        assert_eq!(refused(PORT, "PUT", "/admin/user-role-update", Some(&admin), json!({"id": id, "role": role})), (400, message.to_string()));
        assert_eq!(refused(PORT, "POST", "/admin/user-create", Some(&admin), json!({"username": format!("{username}_never"), "password": "password-1", "role": role})), (400, message.to_string()));
    }
    // every route: text never empty or only spaces, no \u0000, oversized body refused in the same shape
    assert_eq!(refused(PORT, "PUT", "/admin/user-update", Some(&admin), json!({"id": id, "name": "  "})), (400, "'name' cannot be empty or only spaces".to_string()));
    assert_eq!(refused(PORT, "PUT", "/my/profile-update", Some(&user), json!({"name": ""})), (400, "'name' cannot be empty or only spaces".to_string()));
    assert_eq!(refused(PORT, "PUT", "/admin/user-password-update", Some(&admin), json!({"id": id, "password": "         "})), (400, "'password' cannot be empty or only spaces".to_string()));
    assert_eq!(refused(PORT, "PUT", "/admin/user-deactivate", Some(&admin), json!({"id": id, "reason": " "})), (400, "'reason' cannot be empty or only spaces".to_string()));
    assert_eq!(refused(PORT, "POST", "/login", None, json!({"username": "ad\u{0}min", "password": "password-1", "role": 1})), (400, "the body has a character that cannot be stored (\\u0000)".to_string()));
    assert_eq!(call(PORT, "PUT", "/admin/user-update", Some(&admin), json!({"id": id, "name": null})).0, 200);
    // schema.json's format and length checks hold on every route, named
    for (route, token, body, check) in [
        ("/my/profile-update", &user, json!({"email": "not an email"}), "users_email_format"),
        ("/my/profile-update", &user, json!({"mobile": "abc"}), "users_mobile_format"),
        ("/my/profile-update", &user, json!({"name": "x".repeat(201)}), "users_name_length"),
        ("/admin/user-update", &admin, json!({"id": id, "email": format!("{}@example.com", "x".repeat(200))}), "users_email_length"),
        ("/admin/user-deactivate", &admin, json!({"id": id, "reason": "x".repeat(501)}), "users_deactivated_reason_length"),
    ] {
        assert_eq!(refused(PORT, "PUT", route, Some(token), body), (400, format!("check failed: {check}")));
    }
    assert_eq!(call(PORT, "PUT", "/my/profile-update", Some(&user), json!({"email": "ravi@example.com", "mobile": "+91 98765-43210", "name": "Ravi"})).0, 200);
    // role 1 is the root user's: no route gives it
    assert_eq!(refused(PORT, "PUT", "/admin/user-role-update", Some(&admin), json!({"id": id, "role": 1})), (403, "role 1 is the root user's and cannot be given".to_string()));
    // root keeps its username, role and state
    assert_eq!(refused(PORT, "PUT", "/admin/user-role-update", Some(&admin), json!({"id": 1, "role": 2})), (403, "the root user's 'role' cannot be changed".to_string()));
    assert_eq!(refused(PORT, "PUT", "/admin/user-username-update", Some(&admin), json!({"id": 1, "username": "other"})), (403, "the root user's 'username' cannot be changed".to_string()));
    assert_eq!(refused(PORT, "PUT", "/my/username-update", Some(&admin), json!({"username": "other"})), (403, "the root user's 'username' cannot be changed".to_string()));
    // own username change: schema rules hold, taken refused, new one logs in
    assert_eq!(refused(PORT, "PUT", "/my/username-update", Some(&user), json!({"username": "Upper_Case"})), (400, "check failed: users_username_lowercase".to_string()));
    assert_eq!(refused(PORT, "PUT", "/my/username-update", Some(&user), json!({"username": null})), (400, "'username' is required".to_string()));
    let (code, row) = call(PORT, "PUT", "/my/username-update", Some(&user), json!({"username": format!("{username}_own")}));
    assert_eq!((code, &row["message"]["username"]), (200, &json!(format!("{username}_own"))), "{row}");
    call(PORT, "PUT", "/my/username-update", Some(&user), json!({"username": username}));
    assert_eq!(refused(PORT, "PUT", "/admin/user-update", Some(&admin), json!({"name": "x"})), (400, "'id' is required".to_string()));
    assert_eq!(refused(PORT, "PUT", "/admin/user-update", Some(&admin), json!({"id": 999999999, "name": "x"})), (404, "user not found".to_string()));

    // root's password is never set here
    assert_eq!(call(PORT, "PUT", "/admin/user-password-update", Some(&admin), json!({"id": id, "password": "password-2"})), (200, json!({"status": 1, "message": "password updated"})));
    assert_eq!(login(&username, "password-1", 2).0, 401);
    assert_eq!(login(&username, "password-2", 2).0, 200);
    assert_eq!(refused(PORT, "PUT", "/admin/user-password-update", Some(&admin), json!({"id": 1, "password": "password-9"})), (403, "the root user's password is config_root_user_password".to_string()));

    // permissions are per route: user-read's id lets the user read users, not change them; root holds
    // every one from startup
    let ids = |path: &str| serde_json::from_str::<Value>(include_str!("../api.json")).unwrap()[path]["id"].clone();
    assert_eq!(call(PORT, "PUT", "/admin/user-permission-update", Some(&admin), json!({"id": id, "permissions": [ids("GET /admin/user-read")]})).0, 200);
    assert_eq!(call(PORT, "GET", "/admin/user-read?limit=1", Some(&user), Value::Null).0, 200);
    assert_eq!(refused(PORT, "PUT", "/admin/user-update", Some(&user), json!({"id": id, "name": "x"})), (403, "permission missing".to_string()));
    let asked: Vec<String> = serde_json::from_str::<Value>(include_str!("../api.json")).unwrap().as_object().unwrap().values().filter(|entry| entry["is_permission"] == true).map(|entry| entry["id"].to_string()).collect();
    assert_eq!(sql(&format!("SELECT (permissions @> '{{{}}}')::text FROM users WHERE id = 1", asked.join(","))), ["true"]);
    // deactivating is its own action, with who and why; user-update can't touch it
    assert_eq!(refused(PORT, "PUT", "/admin/user-update", Some(&admin), json!({"id": id, "deactivated_at": "2026-01-02T03:04:05Z"})), (400, "'deactivated_at' is not accepted".to_string()));
    assert_eq!(refused(PORT, "PUT", "/admin/user-deactivate", Some(&admin), json!({"id": id})), (400, "'reason' is required".to_string()));
    assert_eq!(refused(PORT, "PUT", "/admin/user-deactivate", Some(&user), json!({"id": id, "reason": "x"})), (403, "permission missing".to_string()));
    // a token made in the second its user's tokens end still passes: deactivate in a later second
    std::thread::sleep(Duration::from_millis(1100));
    assert_eq!(call(PORT, "PUT", "/admin/user-deactivate", Some(&admin), json!({"id": id, "reason": "left the company"})), (200, json!({"status": 1, "message": "deactivated"})));
    assert_eq!(sql(&format!("SELECT (deactivated_at IS NOT NULL)::text || ' ' || deactivated_by_id || ' ' || deactivated_reason FROM users WHERE id = {id}")), ["true 1 left the company"]);
    assert_eq!(refused(PORT, "PUT", "/admin/user-deactivate", Some(&admin), json!({"id": id, "reason": "again"})), (409, "user is already deactivated".to_string()));
    assert_eq!(refused(PORT, "PUT", "/admin/user-deactivate", Some(&admin), json!({"id": 1, "reason": "x"})), (403, "the root user cannot be deactivated".to_string()));
    assert_eq!(refused(PORT, "PUT", "/admin/user-deactivate", Some(&admin), json!({"id": 999999999, "reason": "x"})), (404, "user not found".to_string()));
    // deactivated: no login, earlier tokens ended; an admin still reaches them
    assert_eq!(login(&username, "password-2", 2), (403, json!({"status": 0, "message": "account deactivated"})));
    assert_eq!(refused(PORT, "PUT", "/my/profile-update", Some(&user), json!({"name": "x"})), (401, "token ended: renew it".to_string()));
    assert_eq!(call(PORT, "PUT", "/admin/user-update", Some(&admin), json!({"id": id, "name": "Still Reachable"})).0, 200);
    // where `deactivated_at` is readable, deactivated users are answered too (name on what they made);
    // a filter leaves them out
    let found = |filter: String| call(PORT, "GET", &with_query("/private/user-read", &[("filter", filter.as_str())]), Some(&admin), Value::Null).1["message"]["rows"].clone();
    let rows = found(format!(r#"[["id","=",{id}]]"#));
    assert!(rows[0]["username"] == json!(username) && rows[0]["deactivated_at"].is_string(), "{rows}");
    assert_eq!(found(format!(r#"[["id","=",{id}],["deactivated_at","is null"]]"#)), json!([]));
    // activating clears who and why; refused if not deactivated
    assert_eq!(call(PORT, "PUT", "/admin/user-activate", Some(&admin), json!({"id": id})), (200, json!({"status": 1, "message": "activated"})));
    assert_eq!(sql(&format!("SELECT (deactivated_at IS NULL AND deactivated_by_id IS NULL AND deactivated_reason IS NULL)::text FROM users WHERE id = {id}")), ["true"]);
    assert_eq!(refused(PORT, "PUT", "/admin/user-activate", Some(&admin), json!({"id": id})), (409, "user is not deactivated".to_string()));
    assert_eq!(refused(PORT, "PUT", "/admin/user-activate", Some(&admin), json!({"id": 999999999})), (404, "user not found".to_string()));
    // owner self-deactivates with a reason; nothing works after
    let user = token(&login(&username, "password-2", 2));
    assert_eq!(refused(PORT, "PUT", "/my/account-deactivate", Some(&user), json!({})), (400, "'reason' is required".to_string()));
    std::thread::sleep(Duration::from_millis(1100));
    assert_eq!(call(PORT, "PUT", "/my/account-deactivate", Some(&user), json!({"reason": "no longer needed"})), (200, json!({"status": 1, "message": "deactivated"})));
    assert_eq!(sql(&format!("SELECT (deactivated_by_id = id)::text || ' ' || deactivated_reason FROM users WHERE id = {id}")), ["true no longer needed"]);
    assert_eq!(refused(PORT, "PUT", "/my/account-deactivate", Some(&user), json!({"reason": "again"})), (401, "token ended: renew it".to_string()));

    sql(&format!("BEGIN; ALTER TABLE users DISABLE TRIGGER electron_delete_disabled; DELETE FROM users WHERE id = {id}; ALTER TABLE users ENABLE TRIGGER electron_delete_disabled; COMMIT"));
}

// A non-root admin gives only permissions it holds and changes only users holding none it lacks:
// the permission to write permissions is not every permission.
#[test]
fn an_admin_reaches_only_users_holding_no_more_than_it_does() {
    const PORT: u16 = 8096;
    let deployment = Deployment::new("admin_reach");
    deployment.schema(SCHEMA_EMPTY);
    let _server = deployment.serve(PORT);
    let mark = format!("electron_test_reach_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let route = |key: &str| serde_json::from_str::<Value>(include_str!("../api.json")).unwrap()[key]["id"].as_i64().unwrap();
    let (grant, password, username, deactivate, logout, query) = (route("PUT /admin/user-permission-update"), route("PUT /admin/user-password-update"), route("PUT /admin/user-username-update"), route("PUT /admin/user-deactivate"), route("PUT /admin/user-logout"), route("POST /admin/query-read"));
    let root = root_token(PORT);
    // sub-admin with five permissions; user with none; peer with one the sub-admin lacks
    let made = |name: &str, permissions: Value| {
        let username = format!("{mark}_{name}");
        let (_, row) = call(PORT, "POST", "/admin/user-create", Some(&root), json!({"username": username, "password": "password-1", "role": 2}));
        let id = row["message"]["id"].as_i64().unwrap_or_else(|| panic!("{row}"));
        assert_eq!(call(PORT, "PUT", "/admin/user-permission-update", Some(&root), json!({"id": id, "permissions": permissions})).0, 200);
        (id, username)
    };
    let (sub, sub_name) = made("sub", json!([grant, password, username, deactivate, logout]));
    let (user, user_name) = made("user", json!([]));
    let (peer, _) = made("peer", json!([grant, password, query]));
    let token = call(PORT, "POST", "/login", None, json!({"username": sub_name, "password": "password-1", "role": 2})).1["message"]["access_token"].as_str().unwrap().to_string();
    let as_sub = |path: &str, body: Value| call(PORT, "PUT", path, Some(&token), body);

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
    let beyond = json!({"status": 0, "message": format!("user {peer} holds permissions you do not ({query}): only an admin holding all of them changes this user")});
    assert_eq!(as_sub("/admin/user-password-update", json!({"id": peer, "password": "password-2"})), (403, beyond.clone()));
    assert_eq!(as_sub("/admin/user-username-update", json!({"id": peer, "username": format!("{mark}_taken")})), (403, beyond.clone()));
    assert_eq!(as_sub("/admin/user-permission-update", json!({"id": peer, "permissions": []})), (403, beyond.clone()));
    assert_eq!(as_sub("/admin/user-deactivate", json!({"id": peer, "reason": "x"})), (403, beyond.clone()));
    assert_eq!(as_sub("/admin/user-logout", json!({"id": peer})), (403, beyond.clone()));
    assert_eq!(call(PORT, "POST", "/login", None, json!({"username": format!("{mark}_peer"), "password": "password-1", "role": 2})).0, 200);
    assert_eq!(as_sub("/admin/user-password-update", json!({"id": 999_999_999, "password": "password-2"})), (404, json!({"status": 0, "message": "user not found"})));
    assert_eq!(call(PORT, "POST", "/login", None, json!({"username": user_name, "password": "password-2", "role": 2})).0, 200);
    assert_eq!(call(PORT, "PUT", "/admin/user-password-update", Some(&root), json!({"id": peer, "password": "password-3"})).0, 200);
    assert_eq!(call(PORT, "PUT", "/admin/user-permission-update", Some(&root), json!({"id": sub, "permissions": every})).0, 200);

    sql(&format!("BEGIN; ALTER TABLE users DISABLE TRIGGER electron_delete_disabled; DELETE FROM users WHERE username LIKE '{mark}%'; ALTER TABLE users ENABLE TRIGGER electron_delete_disabled; COMMIT"));
}

// path with a percent-encoded query
fn with_query(path: &str, pairs: &[(&str, &str)]) -> String {
    let encode = |text: &str| text.bytes().map(|byte| if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) { (byte as char).to_string() } else { format!("%{byte:02X}") }).collect::<String>();
    let query: Vec<String> = pairs.iter().map(|(key, value)| format!("{key}={}", encode(value))).collect();
    format!("{path}?{}", query.join("&"))
}

#[test]
fn an_admin_reads_users_with_filters_order_and_pages() {
    const PORT: u16 = 8062;
    let deployment = Deployment::new("read");
    deployment.schema(SCHEMA_EMPTY);
    let _server = deployment.serve(PORT);
    let prefix = format!("electron_test_read_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let admin = root_token(PORT);
    // users a..e, roles 2 2 3 3 4; b and d have no name
    for (letter, role) in [("a", 2), ("b", 2), ("c", 3), ("d", 3), ("e", 4)] {
        assert_eq!(call(PORT, "POST", "/admin/user-create", Some(&admin), json!({"username": format!("{prefix}_{letter}"), "password": "password-1", "role": role})).0, 200);
    }
    sql(&format!("UPDATE users SET name = upper(right(username, 1)), permissions = '{{9}}' WHERE username LIKE '{prefix}%' AND right(username, 1) IN ('a', 'c', 'e')"));
    let mine = format!(r#"["username", "like", "{prefix}%"]"#);
    let read = |pairs: &[(&str, &str)]| call(PORT, "GET", &with_query("/admin/user-read", pairs), Some(&admin), Value::Null);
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

    let refused_read = |pairs: &[(&str, &str)]| refused(PORT, "GET", &with_query("/admin/user-read", pairs), Some(&admin), Value::Null);
    assert_eq!(refused_read(&[("relation", r#"[{"table": "users", "from": "id", "to": "parent_id", "take": "row"}, {"table": "users", "from": "parent_id", "to": "id", "take": "row"}]"#)]), (400, r#"relation: the row already has 'users': name this relation's key with "as""#.to_string()));
    assert_eq!(refused_read(&[("column", "username,password")]), (400, "column 'password' cannot be read".to_string()));
    assert_eq!(refused_read(&[("filter", r#"[["password", "like", "%"]]"#)]), (400, "column 'password' cannot be read".to_string()));
    assert_eq!(refused_read(&[("page", "2")]), (400, "'page' is not accepted".to_string()));
    assert_eq!(refused_read(&[("relation", r#"[{"table": "log_api", "from": "id", "to": "created_by_id", "take": "count"}]"#)]), (400, "relation: table 'log_api' cannot be read".to_string()));
    assert_eq!(refused_read(&[("relation", r#"[{"table": "users", "from": "id", "to": "password", "take": "count"}]"#)]), (400, "relation: column 'password' of 'users' cannot be read".to_string()));
    // a relation looks up `to` once per row: refused unless an index starts with it (`email` has one)
    assert_eq!(refused_read(&[("relation", r#"[{"table": "users", "from": "username", "to": "name", "take": "count"}]"#)]), (400, r#"relation: 'users.name' has no index that starts with it, and a relation looks it up once per row: add one to 'users' in schema.json ("index": [{"method": "btree", "on": "name", "where": null}])"#.to_string()));
    assert_eq!(read(&[("filter", &format!("[{mine}]")), ("relation", r#"[{"table": "users", "from": "username", "to": "email", "take": "count"}]"#)]).0, 200);
    assert_eq!(refused_read(&[("limit", "100000")]), (400, "limit is a number from 1 to 1000".to_string()));
    assert_eq!(refused_read(&[("filter", r#"[["role", "=", "admin"]]"#)]).0, 400);
    assert_eq!(refused(PORT, "GET", "/admin/user-read", None, Value::Null), (401, "token missing".to_string()));

    sql(&format!("BEGIN; ALTER TABLE users DISABLE TRIGGER electron_delete_disabled; DELETE FROM users WHERE username LIKE '{prefix}%'; ALTER TABLE users ENABLE TRIGGER electron_delete_disabled; COMMIT"));
}

// `access` decides what a users route reads and takes. Here stricter than Electron's: the owner
// does not read their mobile and cannot change their email.
#[test]
fn access_decides_what_the_users_routes_read_and_take() {
    const PORT: u16 = 8063;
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

    access["GET /my/profile"]["users"]["blocked_column"] = json!(["password", "mobile"]);
    access["PUT /my/profile-update"]["users"]["allowed_column"] = json!(["name", "mobile"]);
    deployment.access(&access.to_string());
    let _server = deployment.serve(PORT);
    let username = format!("electron_test_access_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let (code, pair) = call(PORT, "POST", "/signup", None, json!({"username": username, "password": "password-1", "role": 2}));
    assert_eq!(code, 200, "{pair}");
    let user = pair["message"]["access_token"].as_str().unwrap().to_string();
    let admin = root_token(PORT);

    // owner: mobile taken but never answered; email not taken
    let (code, row) = call(PORT, "PUT", "/my/profile-update", Some(&user), json!({"name": "Ravi", "mobile": "9876543210"}));
    assert_eq!((code, &row["message"]["name"]), (200, &json!("Ravi")), "{row}");
    assert!(row["message"].get("mobile").is_none() && row["message"].get("password").is_none() && row["message"].get("username").is_some(), "{row}");
    let (_, row) = call(PORT, "GET", "/my/profile", Some(&user), Value::Null);
    assert!(row["message"].get("mobile").is_none() && row["message"].get("password").is_none(), "{row}");
    assert_eq!(refused(PORT, "PUT", "/my/profile-update", Some(&user), json!({"email": "ravi@example.com"})), (400, "'email' is not accepted".to_string()));
    // admin entries are the repo's: mobile read, email changed
    let id = row["message"]["id"].clone();
    let (code, row) = call(PORT, "PUT", "/admin/user-update", Some(&admin), json!({"id": id, "email": "ravi@example.com"}));
    assert_eq!((code, &row["message"]["mobile"], &row["message"]["email"]), (200, &json!("9876543210"), &json!("ravi@example.com")), "{row}");
    let (_, rows) = call(PORT, "GET", &with_query("/admin/user-read", &[("filter", &format!(r#"[["id","=",{id}]]"#))]), Some(&admin), Value::Null);
    assert_eq!(rows["message"]["rows"][0]["mobile"], json!("9876543210"), "{rows}");
    assert!(rows["message"]["rows"][0].get("password").is_none());
    // a table not written under the route is unreachable by relation
    let relation = r#"[{"table":"message","from":"id","to":"created_by_id","take":"count"}]"#;
    assert_eq!(refused(PORT, "GET", &with_query("/admin/user-read", &[("relation", relation)]), Some(&admin), Value::Null), (400, "relation: table 'message' cannot be read".to_string()));
    sql(&format!("BEGIN; ALTER TABLE users DISABLE TRIGGER electron_delete_disabled; DELETE FROM users WHERE username = '{username}'; ALTER TABLE users ENABLE TRIGGER electron_delete_disabled; COMMIT"));
}

// Users shown to others by the columns access allows. Shipped: logged-in gets id, username, name
// (/private/user-read); /public/user-read is off with no table until a project writes columns.
// Never a deactivated user.
#[test]
fn users_are_shown_to_others_only_when_switched_on() {
    const PORT: u16 = 8064;
    let deployment = Deployment::new("user_read");
    deployment.schema(SCHEMA_EMPTY);
    let mut api: Value = serde_json::from_str(&api_unlogged()).unwrap();
    assert_eq!((&api["GET /public/user-read"]["is_active"], &api["GET /private/user-read"]["is_active"]), (&json!(false), &json!(true)));
    let shipped: Value = access_whole();
    assert_eq!((&shipped["GET /public/user-read"], &shipped["GET /private/user-read"]), (&json!({}), &json!({"users": {"allowed_column": ["id", "username", "name"]}})));
    // a project showing users to everyone switches the route on and writes the columns
    api["GET /public/user-read"]["is_active"] = json!(true);
    api["GET /public/user-read"]["rate_limit"] = Value::Null;
    deployment.api(&api.to_string());
    let mut access = shipped.clone();
    access["GET /public/user-read"] = json!({"users": {"allowed_column": ["id", "name"]}});
    deployment.access(&access.to_string());
    let _server = deployment.serve(PORT);
    let username = format!("electron_test_shown_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let (code, pair) = call(PORT, "POST", "/signup", None, json!({"username": username, "password": "password-1", "role": 2}));
    assert_eq!(code, 200, "{pair}");
    let user = pair["message"]["access_token"].as_str().unwrap().to_string();
    let (_, row) = call(PORT, "PUT", "/my/profile-update", Some(&user), json!({"name": "Shown To Others", "email": "shown@example.com"}));
    let id = row["message"]["id"].clone();
    let mine = with_query("/private/user-read", &[("filter", &format!(r#"[["id","=",{id}]]"#))]);

    // allowed columns only; nothing else can be asked, filtered or ordered by
    assert_eq!(call(PORT, "GET", &mine, Some(&user), Value::Null), (200, json!({"status": 1, "message": {"rows": [{"id": id, "username": username, "name": "Shown To Others"}], "after": null}})));
    assert_eq!(refused(PORT, "GET", "/private/user-read", None, Value::Null), (401, "token missing".to_string()));
    for (key, value) in [("column", "id,email"), ("filter", r#"[["email","=","shown@example.com"]]"#), ("order", "mobile"), ("filter", r#"[["deactivated_at","is null"]]"#)] {
        assert_eq!(refused(PORT, "GET", &with_query("/private/user-read", &[(key, value)]), Some(&user), Value::Null).0, 400, "{key}={value}");
    }
    let public = with_query("/public/user-read", &[("filter", &format!(r#"[["id","=",{id}]]"#))]);
    assert_eq!(call(PORT, "GET", &public, None, Value::Null).1["message"]["rows"], json!([{"id": id, "name": "Shown To Others"}]));
    // a deactivated user is shown by neither, as a row or through a relation
    let relation = r#"[{"table":"users","from":"id","to":"id","take":"count"}]"#;
    assert_eq!(call(PORT, "GET", &format!("{public}&{}", &with_query("", &[("relation", relation)])[1..]), None, Value::Null).1["message"]["rows"][0]["users_count"], json!(1));
    sql(&format!("UPDATE users SET deactivated_at = now() WHERE id = {id}"));
    assert_eq!(call(PORT, "GET", &public, None, Value::Null).1["message"]["rows"], json!([]));
    sql(&format!("BEGIN; ALTER TABLE users DISABLE TRIGGER electron_delete_disabled; DELETE FROM users WHERE id = {id}; ALTER TABLE users ENABLE TRIGGER electron_delete_disabled; COMMIT"));
}

// Object routes: a table is read only where its access writes it under the route, minus blocked
// columns; /my answers the caller's own rows; `users` is never read here.
#[test]
fn a_table_is_read_where_its_access_writes_it() {
    const PORT: u16 = 8065;
    let deployment = Deployment::new("object_read");
    deployment.schema(SCHEMA_EMPTY);
    let mut access: Value = access_whole();
    access["GET /public/object-read/{table}"] = json!({"test": {"blocked_column": ["email"]}});
    access["GET /private/object-read/{table}"] = json!({"test": {"blocked_column": []}, "users": access["GET /private/user-read"]["users"].clone()});
    access["GET /my/object-read/{table}"] = json!({"message": {"blocked_column": ["read_at"], "owner_column": ["created_by_id", "received_by_id"]}});
    access["GET /admin/object-read/{table}"] = json!({"message": {"blocked_column": []}});
    deployment.access(&access.to_string());
    let mut api: Value = serde_json::from_str(&api_unlogged()).unwrap();
    api["GET /public/object-read/{table}"]["rate_limit"] = Value::Null;
    deployment.api(&api.to_string());
    let _server = deployment.serve(PORT);

    // two users; a `test` row by the first; three messages between them
    let mark = format!("electron_test_object_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let signup = |name: &str| {
        let (code, pair) = call(PORT, "POST", "/signup", None, json!({"username": format!("{mark}_{name}"), "password": "password-1", "role": 2}));
        assert_eq!(code, 200, "{pair}");
        let token = pair["message"]["access_token"].as_str().unwrap().to_string();
        let id = call(PORT, "PUT", "/my/profile-update", Some(&token), json!({"name": format!("Name {name}")})).1["message"]["id"].as_i64().unwrap();
        (token, id)
    };
    let ((first, first_id), (second, second_id)) = (signup("a"), signup("b"));
    sql(&format!("INSERT INTO test (title, email, created_by_id) VALUES ('{mark}', 'kept@example.com', {first_id})"));
    sql(&format!("INSERT INTO message (description, created_by_id, received_by_id) VALUES ('{mark} 1', {first_id}, {second_id}), ('{mark} 2', {first_id}, {second_id}), ('{mark} 3', {second_id}, {first_id})"));
    let marked = |path: &str, column: &str, more: &[(&str, &str)]| with_query(path, &[&[("filter", format!(r#"[["{column}","like","{mark}%"]]"#).as_str())], more].concat());
    let rows = |answer: (u16, Value)| answer.1["message"]["rows"].as_array().unwrap_or_else(|| panic!("no rows: {}", answer.1)).clone();

    // public: no token; blocked column not answered nor askable
    let found = rows(call(PORT, "GET", &marked("/public/object-read/test", "title", &[]), None, Value::Null));
    assert!(found.len() == 1 && found[0]["title"] == json!(mark) && found[0].get("email").is_none(), "{found:?}");
    assert_eq!(refused(PORT, "GET", "/public/object-read/test?column=id,email", None, Value::Null), (400, "column 'email' cannot be read".to_string()));
    // a table not written under the route, and `users`, are not read
    assert_eq!(refused(PORT, "GET", "/public/object-read/message", None, Value::Null), (400, "table 'message' cannot be read".to_string()));
    assert_eq!(refused(PORT, "GET", "/private/object-read/users", Some(&first), Value::Null), (400, "table 'users' has its own routes (user-read)".to_string()));
    assert_eq!(refused(PORT, "GET", "/admin/object-read/users", Some(&first), Value::Null).0, 403);
    // private: token; email readable; creator via relation, as others may see a user
    assert_eq!(refused(PORT, "GET", "/private/object-read/test", None, Value::Null), (401, "token missing".to_string()));
    let relation = r#"[{"table":"users","from":"created_by_id","to":"id","take":"row"}]"#;
    let found = rows(call(PORT, "GET", &marked("/private/object-read/test", "title", &[("column", "title,email"), ("relation", relation)]), Some(&second), Value::Null));
    assert_eq!(found, [json!({"title": mark, "email": "kept@example.com", "users": {"id": first_id, "username": format!("{mark}_a"), "name": "Name a"}})]);

    // my: own rows by the owner column named; a filter cannot reach another's
    let mine = |token: &str, more: &[(&str, &str)]| rows(call(PORT, "GET", &marked("/my/object-read/message", "description", &[&[("column", "description"), ("order", "id asc")], more].concat()), Some(token), Value::Null));
    assert_eq!(mine(&first, &[]), [json!({"description": format!("{mark} 1")}), json!({"description": format!("{mark} 2")})]);
    assert_eq!(mine(&first, &[("owner", "received_by_id")]), [json!({"description": format!("{mark} 3")})]);
    assert_eq!(mine(&second, &[]), [json!({"description": format!("{mark} 3")})]);
    let others = with_query("/my/object-read/message", &[("filter", &format!(r#"[["created_by_id","=",{first_id}]]"#))]);
    assert_eq!(rows(call(PORT, "GET", &others, Some(&second), Value::Null)), Vec::<Value>::new());
    assert_eq!(refused(PORT, "GET", "/my/object-read/message?owner=user_id", Some(&first), Value::Null), (400, "owner is one of created_by_id, received_by_id".to_string()));
    assert_eq!(refused(PORT, "GET", "/my/object-read/message?owner=description", Some(&first), Value::Null), (400, "owner is one of created_by_id, received_by_id".to_string()));
    assert_eq!(refused(PORT, "GET", "/my/object-read/message?owner=created_by_id&owner=received_by_id", Some(&first), Value::Null), (400, "'owner' is sent twice".to_string()));
    assert_eq!(refused(PORT, "GET", "/my/object-read/message?column=read_at", Some(&first), Value::Null), (400, "column 'read_at' cannot be read".to_string()));
    assert_eq!(refused(PORT, "GET", "/my/object-read/test", Some(&first), Value::Null), (400, "table 'test' cannot be read".to_string()));

    // admin: by permission, every row
    assert_eq!(refused(PORT, "GET", "/admin/object-read/message", Some(&first), Value::Null), (403, "permission missing".to_string()));
    let admin = root_token(PORT);
    assert_eq!(rows(call(PORT, "GET", &marked("/admin/object-read/message", "description", &[]), Some(&admin), Value::Null)).len(), 3);

    sql(&format!("DELETE FROM message WHERE description LIKE '{mark}%'"));
    sql(&format!("DELETE FROM test WHERE title = '{mark}'"));
    sql(&format!("BEGIN; ALTER TABLE users DISABLE TRIGGER electron_delete_disabled; DELETE FROM users WHERE id IN ({first_id}, {second_id}); ALTER TABLE users ENABLE TRIGGER electron_delete_disabled; COMMIT"));
}

// `allowed_column` answers and takes those columns alone, on every route kind (as `blocked_column`
// does all but those): others are not answered, askable, filterable, orderable, groupable or reachable
// by relation, and are refused when sent.
#[test]
fn a_table_that_allows_columns_is_answered_and_taken_by_those_alone() {
    const PORT: u16 = 8098;
    let deployment = Deployment::new("object_allowed");
    deployment.schema(SCHEMA_EMPTY);
    let mut access: Value = access_whole();
    access["GET /private/object-read/{table}"] = json!({"message": {"blocked_column": []}, "test": {"allowed_column": ["id", "title", "created_by_id"]}});
    access["GET /admin/object-read/{table}"] = json!({"test": {"allowed_column": ["id", "title", "code"]}});
    access["GET /admin/object-group/{table}"] = json!({"test": {"allowed_column": ["code", "type"]}});
    access["GET /admin/object-export/{table}"] = json!({"test": {"allowed_column": ["id", "title"]}});
    access["POST /admin/object-create/{table}"] = json!({"test": {"allowed_column": ["title", "code", "type"]}});
    access["PUT /admin/object-update/{table}"] = json!({"test": {"allowed_column": ["title"]}});
    access["POST /admin/object-import-create/{table}"] = json!({"test": {"allowed_column": ["title", "code"]}});
    access["PUT /admin/object-import-update/{table}"] = json!({"test": {"allowed_column": ["title"]}});
    deployment.access(&access.to_string());
    let mut api: Value = serde_json::from_str(&api_unlogged()).unwrap();
    for route in ["POST /admin/object-import-create/{table}", "PUT /admin/object-import-update/{table}"] {
        api[route]["rate_limit"] = Value::Null;
    }
    deployment.api(&api.to_string());
    let _server = deployment.serve(PORT);
    let mark = format!("electron_test_allowed_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let admin = root_token(PORT);
    let (code, pair) = call(PORT, "POST", "/signup", None, json!({"username": mark, "password": "password-1", "role": 2}));
    assert_eq!(code, 200, "{pair}");
    let user = pair["message"]["access_token"].as_str().unwrap().to_string();
    let user_id = call(PORT, "GET", "/my/profile", Some(&user), Value::Null).1["message"]["id"].as_i64().unwrap();
    let marked = format!(r#"[["code","=","{mark}"]]"#);

    // create: listed columns taken, others refused; row returned as the admin reads it
    let (code, row) = call(PORT, "POST", "/admin/object-create/test", Some(&admin), json!({"title": "one", "code": mark, "type": 1}));
    assert_eq!(code, 200, "{row}");
    assert_eq!(row["message"].as_object().unwrap().keys().collect::<Vec<_>>(), ["id", "code", "title"], "{row}");
    let id = row["message"]["id"].as_i64().unwrap();
    assert_eq!(refused(PORT, "POST", "/admin/object-create/test", Some(&admin), json!({"title": "x", "rating": 4})), (400, "'rating' is not accepted".to_string()));
    assert_eq!(call(PORT, "PUT", "/admin/object-update/test", Some(&admin), json!({"id": id, "title": "one changed"})).0, 200);
    assert_eq!(refused(PORT, "PUT", "/admin/object-update/test", Some(&admin), json!({"id": id, "code": "x"})), (400, "'code' is not accepted".to_string()));
    // imports: the header names only listed columns
    let file = |method: &str, action: &str, csv: &str| {
        let (code, text) = send(PORT, method, &format!("/admin/object-import-{action}/test"), &[("Authorization", &format!("Bearer {admin}")), ("Content-Type", "text/csv")], csv);
        (code, serde_json::from_str::<Value>(&text).unwrap_or_else(|_| panic!("not JSON: {text}"))["message"].clone())
    };
    assert_eq!(file("POST", "create", &format!("title,code\ntwo,{mark}\n")), (200, json!({"created": 1})));
    assert_eq!(file("POST", "create", &format!("title,code,rating\nthree,{mark},1\n")), (400, json!("'rating' is not accepted")));
    assert_eq!(file("PUT", "update", &format!("id,title\n{id},one again\n")), (200, json!({"updated": 1})));
    assert_eq!(file("PUT", "update", &format!("id,code\n{id},x\n")), (400, json!("'code' is not accepted")));

    // read: listed columns only; others not askable, filterable or orderable
    let (code, found) = call(PORT, "GET", &with_query("/admin/object-read/test", &[("filter", &marked), ("order", "id asc")]), Some(&admin), Value::Null);
    assert_eq!((code, &found["message"]["rows"][0]), (200, &json!({"id": id, "title": "one again", "code": mark})), "{found}");
    let read = |query: &[(&str, &str)]| refused(PORT, "GET", &with_query("/admin/object-read/test", query), Some(&admin), Value::Null);
    assert_eq!(read(&[("column", "id,rating")]), (400, "column 'rating' cannot be read".to_string()));
    assert_eq!(read(&[("filter", r#"[["rating","=",1]]"#)]), (400, "column 'rating' cannot be read".to_string()));
    assert_eq!(read(&[("order", "rating")]), (400, "column 'rating' cannot be read".to_string()));
    let (code, groups) = call(PORT, "GET", &with_query("/admin/object-group/test", &[("filter", &marked), ("group", "code")]), Some(&admin), Value::Null);
    assert_eq!((code, groups["message"]["rows"].clone()), (200, json!([{"code": mark, "count": 2}])));
    assert_eq!(refused(PORT, "GET", "/admin/object-group/test?group=status", Some(&admin), Value::Null), (400, "column 'status' cannot be read".to_string()));
    let (code, csv) = send(PORT, "GET", &with_query("/admin/object-export/test", &[("filter", &format!(r#"[["id","=",{id}]]"#))]), &[("Authorization", &format!("Bearer {admin}"))], "");
    assert_eq!((code, csv), (200, format!("id,title\n{id},one again\n")));
    assert_eq!(refused(PORT, "GET", "/admin/object-export/test?column=code", Some(&admin), Value::Null), (400, "column 'code' cannot be read".to_string()));

    // a relation reaches the table by its listed columns only
    sql(&format!("UPDATE test SET created_by_id = {user_id} WHERE code = '{mark}'"));
    sql(&format!("INSERT INTO message (description, created_by_id, received_by_id) VALUES ('{mark}', {user_id}, {user_id})"));
    let relation = |relation: &str| with_query("/private/object-read/message", &[("filter", &format!(r#"[["description","=","{mark}"]]"#)), ("column", "description"), ("relation", relation)]);
    let (code, found) = call(PORT, "GET", &relation(r#"[{"table":"test","from":"created_by_id","to":"created_by_id","take":"rows"}]"#), Some(&user), Value::Null);
    assert_eq!(code, 200, "{found}");
    assert!(found["message"]["rows"][0]["test"].as_array().is_some_and(|rows| rows.len() == 2 && rows.iter().all(|row| row.as_object().unwrap().keys().collect::<Vec<_>>() == ["id", "created_by_id", "title"])), "{found}");
    assert_eq!(refused(PORT, "GET", &relation(r#"[{"table":"test","from":"created_by_id","to":"created_by_id","take":"rows","column":"code"}]"#), Some(&user), Value::Null), (400, "relation: column 'code' of 'test' cannot be read".to_string()));
    assert_eq!(refused(PORT, "GET", &relation(r#"[{"table":"test","from":"created_by_id","to":"created_by_id","take":"max","of":"rating"}]"#), Some(&user), Value::Null), (400, "relation: column 'rating' of 'test' cannot be read".to_string()));

    sql(&format!("DELETE FROM message WHERE description = '{mark}'"));
    sql(&format!("DELETE FROM test WHERE code = '{mark}'"));
    sql(&format!("BEGIN; ALTER TABLE users DISABLE TRIGGER electron_delete_disabled; DELETE FROM users WHERE id = {user_id}; ALTER TABLE users ENABLE TRIGGER electron_delete_disabled; COMMIT"));
}

// Create routes: one row of a table written under the route's access; Electron-filled and blocked
// columns are refused.
#[test]
fn a_row_is_created_where_its_access_writes_the_table() {
    const PORT: u16 = 8066;
    let deployment = Deployment::new("object_create");
    deployment.schema(SCHEMA_EMPTY);
    let mut access: Value = access_whole();
    // public: creates, can't set status, reads back no email; admin: creates, its tier doesn't read the table
    access["POST /public/object-create/{table}"] = json!({"test": {"blocked_column": ["status"]}});
    access["GET /public/object-read/{table}"] = json!({"test": {"blocked_column": ["email"]}});
    access["GET /admin/object-read/{table}"] = json!({});
    deployment.access(&access.to_string());
    let mut api: Value = serde_json::from_str(&api_unlogged()).unwrap();
    api["POST /public/object-create/{table}"]["rate_limit"] = Value::Null;
    deployment.api(&api.to_string());
    let _server = deployment.serve(PORT);
    let mark = format!("electron_test_create_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let (code, pair) = call(PORT, "POST", "/signup", None, json!({"username": mark, "password": "password-1", "role": 2}));
    assert_eq!(code, 200, "{pair}");
    let user = pair["message"]["access_token"].as_str().unwrap().to_string();
    let user_id = call(PORT, "GET", "/my/profile", Some(&user), Value::Null).1["message"]["id"].as_i64().unwrap();
    let admin = root_token(PORT);

    // my: row is the caller's; values cast to column types; unsent columns take defaults
    let (code, row) = call(PORT, "POST", "/my/object-create/test", Some(&user), json!({"title": mark, "email": "made@example.com", "rating": 4.5, "tags": ["a", "b"], "metadata": {"k": 1}}));
    let made = &row["message"];
    assert_eq!((code, &made["title"], &made["created_by_id"], &made["rating"], &made["tags"], &made["metadata"], &made["status"]), (200, &json!(mark), &json!(user_id), &json!(4.5), &json!(["a", "b"]), &json!({"k": 1}), &json!(1)), "{row}");
    assert!(made["id"].as_i64().is_some() && made["created_at"].is_string());
    assert_eq!(call(PORT, "GET", &with_query("/my/object-read/test", &[("column", "title")]), Some(&user), Value::Null).1["message"]["rows"], json!([{"title": mark}]));

    let refuse = |body: Value| refused(PORT, "POST", "/my/object-create/test", Some(&user), body);
    assert_eq!(refuse(json!({"title": "x", "id": 5, "created_by_id": 1, "created_at": "2026-01-01", "nothing": 1})), (400, "'id' is not accepted; 'created_by_id' is not accepted; 'created_at' is not accepted; 'nothing' is not accepted".to_string()));
    assert_eq!(refuse(json!({})), (400, "send at least one column".to_string()));
    assert_eq!(refuse(json!({"title": "x", "rating": "high", "tags": "a"})), (400, "'tags' must be a list; 'rating' must be a number".to_string()));
    assert_eq!(refuse(json!({"title": "  "})), (400, "'title' cannot be empty or only spaces".to_string()));
    assert_eq!(refuse(json!({"email": "made@example.com"})), (400, "'title' cannot be null".to_string()));
    assert_eq!(refuse(json!({"title": "x", "rating": 11})), (400, "check failed: test_rating_range".to_string()));
    assert_eq!(refuse(json!({"title": "x", "email": "not an email"})), (400, "check failed: test_email_format".to_string()));
    assert_eq!(call(PORT, "POST", "/my/object-create/test", Some(&user), json!({"title": mark, "code": mark, "type": 1})).0, 200);
    assert_eq!(refuse(json!({"title": mark, "code": mark, "type": 1})).0, 409);
    assert_eq!(refused(PORT, "POST", "/my/object-create/test", None, json!({"title": "x"})), (401, "token missing".to_string()));
    // a table not written under the route; `users` and the log never
    for table in ["message", "users", "log_api"] {
        assert_eq!(refused(PORT, "POST", &format!("/my/object-create/{table}"), Some(&user), json!({"description": "x"})), (400, format!("table '{table}' cannot be created in")));
    }

    // public: no token, no creator; blocked column refused; row returned as the public reads it
    let (code, row) = call(PORT, "POST", "/public/object-create/test", None, json!({"title": mark, "email": "public@example.com"}));
    assert_eq!((code, &row["message"]["created_by_id"], &row["message"]["title"]), (200, &Value::Null, &json!(mark)), "{row}");
    assert!(row["message"].get("email").is_none(), "{row}");
    assert_eq!(refused(PORT, "POST", "/public/object-create/test", None, json!({"title": "x", "status": 2})), (400, "'status' is not accepted".to_string()));
    // admin: by permission, admin is creator; its tier doesn't read the table, so only the key returns
    assert_eq!(refused(PORT, "POST", "/admin/object-create/test", Some(&user), json!({"title": "x"})), (403, "permission missing".to_string()));
    let (code, row) = call(PORT, "POST", "/admin/object-create/test", Some(&admin), json!({"title": mark, "status": 3}));
    assert_eq!(code, 200, "{row}");
    assert_eq!(row["message"].as_object().unwrap().keys().collect::<Vec<_>>(), ["id"], "{row}");
    assert_eq!(sql(&format!("SELECT created_by_id || ' ' || status FROM test WHERE id = {}", row["message"]["id"])), ["1 3"]);

    assert_eq!(sql(&format!("SELECT count(*) FROM test WHERE title = '{mark}'")), ["4"]);
    sql(&format!("DELETE FROM test WHERE title = '{mark}'"));
    sql(&format!("BEGIN; ALTER TABLE users DISABLE TRIGGER electron_delete_disabled; DELETE FROM users WHERE id = {user_id}; ALTER TABLE users ENABLE TRIGGER electron_delete_disabled; COMMIT"));
}

// Update routes: a row by key, where access writes the table under the route; on /my it must be the
// caller's by the route's owner_column.
#[test]
fn a_row_is_updated_only_by_who_its_access_lets() {
    const PORT: u16 = 8067;
    let deployment = Deployment::new("object_update");
    deployment.schema(SCHEMA_EMPTY);
    let mut access: Value = access_whole();
    // a message is read by sender or receiver, changed only by the sender
    access["GET /my/object-read/{table}"] = json!({"test": {"blocked_column": [], "owner_column": ["created_by_id"]}, "message": {"blocked_column": [], "owner_column": ["created_by_id", "received_by_id"]}});
    access["PUT /my/object-update/{table}"] = json!({"test": {"blocked_column": ["status"], "owner_column": ["created_by_id"]}, "message": {"blocked_column": ["received_by_id"], "owner_column": ["created_by_id"]}});
    access["GET /admin/object-read/{table}"] = json!({});
    deployment.access(&access.to_string());
    deployment.api(&api_unlogged());
    let _server = deployment.serve(PORT);
    let mark = format!("electron_test_update_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let signup = |name: &str| {
        let (code, pair) = call(PORT, "POST", "/signup", None, json!({"username": format!("{mark}_{name}"), "password": "password-1", "role": 2}));
        assert_eq!(code, 200, "{pair}");
        let token = pair["message"]["access_token"].as_str().unwrap().to_string();
        let id = call(PORT, "GET", "/my/profile", Some(&token), Value::Null).1["message"]["id"].as_i64().unwrap();
        (token, id)
    };
    let ((first, first_id), (second, second_id)) = (signup("a"), signup("b"));
    let admin = root_token(PORT);
    let id = call(PORT, "POST", "/my/object-create/test", Some(&first), json!({"title": mark, "rating": 4, "email": "kept@example.com"})).1["message"]["id"].as_i64().expect("the row is created");

    // owner: sent columns change, null clears, unsent stay; updated_by_id written
    let (code, row) = call(PORT, "PUT", "/my/object-update/test", Some(&first), json!({"id": id, "title": format!("{mark} changed"), "rating": null}));
    let now = &row["message"];
    assert_eq!((code, &now["title"], &now["rating"], &now["email"], &now["updated_by_id"], &now["created_by_id"]), (200, &json!(format!("{mark} changed")), &Value::Null, &json!("kept@example.com"), &json!(first_id), &json!(first_id)), "{row}");
    assert!(now["updated_at"].is_string(), "{row}");
    let refuse = |body: Value| refused(PORT, "PUT", "/my/object-update/test", Some(&first), body);
    assert_eq!(refuse(json!({"title": "x"})), (400, "'id' is required".to_string()));
    assert_eq!(refuse(json!({"id": id})), (400, "send at least one column to change".to_string()));
    assert_eq!(refuse(json!({"id": id, "status": 2, "created_by_id": second_id, "updated_at": "2026-01-01", "nothing": 1})), (400, "'status' is not accepted; 'created_by_id' is not accepted; 'updated_at' is not accepted; 'nothing' is not accepted".to_string()));
    assert_eq!(refuse(json!({"id": "one", "title": "x"})), (400, "'id' must be a whole number".to_string()));
    assert_eq!(refuse(json!({"id": id, "rating": 11})), (400, "check failed: test_rating_range".to_string()));
    assert_eq!(refuse(json!({"id": id, "title": null})), (400, "'title' cannot be null".to_string()));
    assert_eq!(refuse(json!({"id": 999_999_999_999_i64, "title": "x"})), (404, "row not found".to_string()));
    assert_eq!(refused(PORT, "PUT", "/my/object-update/test?limit=5", Some(&first), json!({"id": id, "title": "x"})), (400, "'limit' is not accepted".to_string()));
    assert_eq!(refused(PORT, "PUT", "/my/object-update/test", None, json!({"id": id, "title": "x"})), (401, "token missing".to_string()));
    for table in ["log_api", "users", "nothing"] {
        assert_eq!(refused(PORT, "PUT", &format!("/my/object-update/{table}"), Some(&first), json!({"id": 1, "name": "x"})), (400, format!("table '{table}' cannot be updated")));
    }
    // another's row answers like a missing one, and stays unchanged
    assert_eq!(refused(PORT, "PUT", "/my/object-update/test", Some(&second), json!({"id": id, "title": "taken"})), (404, "row not found".to_string()));
    assert_eq!(sql(&format!("SELECT title FROM test WHERE id = {id}")), [format!("{mark} changed")]);

    // whose row differs by action: receiver reads but cannot change; sender can
    let message = sql(&format!("INSERT INTO message (description, created_by_id, received_by_id) VALUES ('{mark}', {first_id}, {second_id}) RETURNING id"))[0].parse::<i64>().unwrap();
    let received = with_query("/my/object-read/message", &[("owner", "received_by_id"), ("column", "id")]);
    assert_eq!(call(PORT, "GET", &received, Some(&second), Value::Null).1["message"]["rows"], json!([{"id": message}]));
    assert_eq!(refused(PORT, "PUT", "/my/object-update/message", Some(&second), json!({"id": message, "description": "rewritten"})), (404, "row not found".to_string()));
    assert_eq!(refused(PORT, "PUT", "/my/object-update/message?owner=received_by_id", Some(&second), json!({"id": message, "description": "rewritten"})), (400, "owner is one of created_by_id".to_string()));
    assert_eq!(refused(PORT, "PUT", "/my/object-update/message", Some(&first), json!({"id": message, "received_by_id": first_id})), (400, "'received_by_id' is not accepted".to_string()));
    let (code, row) = call(PORT, "PUT", "/my/object-update/message?owner=created_by_id", Some(&first), json!({"id": message, "description": format!("{mark} edited")}));
    assert_eq!((code, &row["message"]["description"], &row["message"]["received_by_id"]), (200, &json!(format!("{mark} edited")), &json!(second_id)), "{row}");

    // admin: by permission, any row, owner-blocked columns too; tier doesn't read the table, so only the key returns
    assert_eq!(refused(PORT, "PUT", "/admin/object-update/test", Some(&first), json!({"id": id, "status": 3})), (403, "permission missing".to_string()));
    assert_eq!(call(PORT, "PUT", "/admin/object-update/test", Some(&admin), json!({"id": id, "status": 3})), (200, json!({"status": 1, "message": {"id": id}})));
    assert_eq!(sql(&format!("SELECT status || ' ' || updated_by_id || ' ' || created_by_id FROM test WHERE id = {id}")), [format!("3 1 {first_id}")]);
    assert_eq!(refused(PORT, "PUT", "/admin/object-update/message", Some(&admin), json!({"id": message, "description": "x"})), (400, "table 'message' cannot be updated".to_string()));

    sql(&format!("DELETE FROM message WHERE id = {message}"));
    sql(&format!("DELETE FROM test WHERE id = {id}"));
    sql(&format!("BEGIN; ALTER TABLE users DISABLE TRIGGER electron_delete_disabled; DELETE FROM users WHERE id IN ({first_id}, {second_id}); ALTER TABLE users ENABLE TRIGGER electron_delete_disabled; COMMIT"));
}

// Delete routes: keys in the query string, where access writes the table; on /my all must be the
// caller's; all or nothing.
#[test]
fn rows_are_deleted_only_by_who_its_access_lets() {
    const PORT: u16 = 8068;
    let deployment = Deployment::new("object_delete");
    deployment.schema(SCHEMA_EMPTY);
    deployment.access(ACCESS_EMPTY);
    deployment.api(&api_unlogged());
    let _server = deployment.serve(PORT);
    let document: Value = serde_json::from_str(&request(PORT, "GET", "/openapi.json").1).expect("the API list is JSON");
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
    let mark = format!("electron_test_delete_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let signup = |name: &str| {
        let (code, pair) = call(PORT, "POST", "/signup", None, json!({"username": format!("{mark}_{name}"), "password": "password-1", "role": 2}));
        assert_eq!(code, 200, "{pair}");
        let token = pair["message"]["access_token"].as_str().unwrap().to_string();
        let id = call(PORT, "GET", "/my/profile", Some(&token), Value::Null).1["message"]["id"].as_i64().unwrap();
        (token, id)
    };
    let ((first, first_id), (second, second_id)) = (signup("a"), signup("b"));
    let admin = root_token(PORT);
    let make = |token: &str| call(PORT, "POST", "/my/object-create/test", Some(token), json!({"title": mark})).1["message"]["id"].as_i64().expect("the row is created");
    let (one, two, three, other) = (make(&first), make(&first), make(&first), make(&second));
    let left = || sql(&format!("SELECT count(*) FROM test WHERE title = '{mark}'"))[0].clone();
    let delete = |tier: &str, token: Option<&str>, query: &str| call(PORT, "DELETE", &format!("/{tier}/object-delete/test?{query}"), token, Value::Null);
    let refused_with = |tier: &str, token: Option<&str>, query: &str| { let (code, answer) = delete(tier, token, query); (code, answer["message"].as_str().unwrap_or_default().to_string()) };

    // refusals, each named; none removes anything
    assert_eq!(refused_with("my", Some(&first), ""), (400, "'id' is required".to_string()));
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
        assert_eq!(refused(PORT, "DELETE", &format!("/my/object-delete/{table}?id=1"), Some(&first), Value::Null), (400, format!("table '{table}' cannot be deleted from")));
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

    sql(&format!("BEGIN; ALTER TABLE users DISABLE TRIGGER electron_delete_disabled; DELETE FROM users WHERE id IN ({first_id}, {second_id}); ALTER TABLE users ENABLE TRIGGER electron_delete_disabled; COMMIT"));
}

// `cache`: a GET answers from memory until ttl ends; checks still run every request; writes unseen
// until then.
#[test]
fn a_cached_route_answers_from_memory_until_its_time_ends() {
    const PORT: u16 = 8069;
    let deployment = Deployment::new("cache");
    deployment.schema(SCHEMA_EMPTY);
    let mut api: Value = serde_json::from_str(&api_unlogged()).unwrap();
    api["GET /public/object-read/{table}"]["cache"] = json!({"ttl_sec": 2, "is_per_user": false});
    api["GET /public/object-read/{table}"]["rate_limit"] = Value::Null;
    api["GET /my/object-read/{table}"]["cache"] = json!({"ttl_sec": 60, "is_per_user": true});
    api["GET /my/object-export/{table}"]["cache"] = json!({"ttl_sec": 60, "is_per_user": true});
    deployment.api(&api.to_string());
    let _server = deployment.serve(PORT);
    let mark = format!("electron_test_cache_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let signup = |name: &str| {
        let (code, pair) = call(PORT, "POST", "/signup", None, json!({"username": format!("{mark}_{name}"), "password": "password-1", "role": 2}));
        assert_eq!(code, 200, "{pair}");
        let token = pair["message"]["access_token"].as_str().unwrap().to_string();
        let id = call(PORT, "GET", "/my/profile", Some(&token), Value::Null).1["message"]["id"].as_i64().unwrap();
        (token, id)
    };
    let ((first, first_id), (second, second_id)) = (signup("a"), signup("b"));
    let make = |token: &str| call(PORT, "POST", "/my/object-create/test", Some(token), json!({"title": mark})).1["message"]["id"].as_i64().expect("the row is created");
    let count = |path: &str, token: Option<&str>| call(PORT, "GET", path, token, Value::Null).1["message"]["rows"].as_array().map(Vec::len);
    let public = with_query("/public/object-read/test", &[("filter", &format!(r#"[["title","=","{mark}"]]"#)), ("column", "id")]);
    let mine = with_query("/my/object-read/test", &[("column", "id")]);

    // shared: first answer kept; a later row is unseen until ttl ends
    make(&first);
    assert_eq!(count(&public, None), Some(1));
    make(&first);
    assert_eq!(count(&public, None), Some(1));
    let (head, _) = request(PORT, "GET", &public);
    assert!(head == 200);
    // another query string is another entry
    assert_eq!(count(&format!("{public}&limit=50"), None), Some(2));
    // non-200 not kept
    assert_eq!(refused(PORT, "GET", "/public/object-read/test?column=nothing", None, Value::Null), (400, "column 'nothing' cannot be read".to_string()));
    std::thread::sleep(std::time::Duration::from_millis(2100));
    assert_eq!(count(&public, None), Some(2));

    // per user: own answer each; token still checked every request
    assert_eq!((count(&mine, Some(&first)), count(&mine, Some(&second))), (Some(2), Some(0)));
    make(&second);
    assert_eq!((count(&mine, Some(&first)), count(&mine, Some(&second))), (Some(2), Some(0)));
    assert_eq!(refused(PORT, "GET", &mine, None, Value::Null), (401, "token missing".to_string()));
    assert_eq!(refused(PORT, "GET", &mine, Some("not-a-token"), Value::Null).0, 401);

    // downloads are never cached, even on a cached route: the cache keeps body and type only, so a kept
    // export would lose its file name
    let export = with_query("/my/object-export/test", &[("column", "id")]);
    let bearer = format!("Bearer {second}");
    let exported = || {
        let head = head_of(PORT, &export, &[("Authorization", &bearer)]).to_lowercase();
        assert!(head.starts_with("http/1.1 200") && head.contains("content-disposition: attachment; filename=\"test.csv\"") && head.contains("content-type: text/csv; charset=utf-8") && head.contains("cache-control: no-store") && !head.contains("x-cache"), "{head}");
        send(PORT, "GET", &export, &[("Authorization", &bearer)], "").1.lines().count()
    };
    assert_eq!(exported(), 2);
    make(&second);
    assert_eq!(exported(), 3);

    // expired: concurrent requests make it once; the rest wait and get that answer
    std::thread::sleep(std::time::Duration::from_millis(2100));
    let together: Vec<String> = std::thread::scope(|scope| (0..8).map(|_| scope.spawn(|| head_of(PORT, &public, &[]).to_lowercase())).collect::<Vec<_>>().into_iter().map(|thread| thread.join().unwrap()).collect());
    assert_eq!(together.iter().filter(|head| head.starts_with("http/1.1 200") && !head.contains("x-cache: hit")).count(), 1, "{together:?}");
    assert_eq!(together.iter().filter(|head| head.contains("x-cache: hit")).count(), 7);

    // large answer gzipped once when kept: gzip readers get that, others the plain one
    sql(&format!("INSERT INTO test (title, code, type) SELECT '{mark}', '{mark} makes twenty rows a large answer', g FROM generate_series(1, 20) g"));
    let large = with_query("/public/object-read/test", &[("filter", &format!(r#"[["title","=","{mark}"]]"#)), ("limit", "20")]);
    let read = |headers: &[(&str, &str)]| {
        let mut stream = TcpStream::connect(("127.0.0.1", PORT)).expect("the server accepts a connection");
        let extra: String = headers.iter().map(|(name, value)| format!("{name}: {value}\r\n")).collect();
        write!(stream, "GET {large} HTTP/1.1\r\nHost: localhost\r\n{extra}Connection: close\r\n\r\n").unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).unwrap();
        let end = response.windows(4).position(|part| part == b"\r\n\r\n").expect("a response has a head and a body");
        let (head, body) = (String::from_utf8_lossy(&response[..end]).to_lowercase(), &response[end + 4..]);
        let mut text = String::new();
        if head.contains("content-encoding: gzip") {
            flate2::read::GzDecoder::new(body).read_to_string(&mut text).expect("a gzip body");
        } else {
            text = String::from_utf8_lossy(body).to_string();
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
    sql(&format!("BEGIN; ALTER TABLE users DISABLE TRIGGER electron_delete_disabled; DELETE FROM users WHERE id IN ({first_id}, {second_id}); ALTER TABLE users ENABLE TRIGGER electron_delete_disabled; COMMIT"));
}

// server.cors_origin: `[]` (every other test) says nothing to a browser; a list answers only its origins.
#[test]
fn a_browser_page_on_a_listed_origin_may_call() {
    const PORT: u16 = 8070;
    let raw = |port: u16, method: &str, path: &str, headers: &[(&str, &str)]| {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("the server accepts a connection");
        let extra: String = headers.iter().map(|(name, value)| format!("{name}: {value}\r\n")).collect();
        write!(stream, "{method} {path} HTTP/1.1\r\nHost: localhost\r\n{extra}Content-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).unwrap();
        String::from_utf8_lossy(&response).to_lowercase()
    };
    let mut deployment = Deployment::new("cors");
    deployment.schema(SCHEMA_EMPTY);
    deployment.cors_origin = json!(["https://app.example.com", "http://localhost:5173"]);
    {
        let _server = deployment.serve(PORT);
        const MINE: (&str, &str) = ("Origin", "https://app.example.com");
        const OTHER: (&str, &str) = ("Origin", "https://other.example.com");
        const ASKS: (&str, &str) = ("Access-Control-Request-Method", "PUT");
        // preflight: answered for a listed origin, with what may be sent
        let answer = raw(PORT, "OPTIONS", "/my/profile-update", &[MINE, ASKS]);
        assert!(answer.starts_with("http/1.1 204"), "{answer}");
        for line in ["access-control-allow-origin: https://app.example.com", "access-control-allow-methods: get, post, put, patch, delete", "access-control-allow-headers: authorization, content-type", "access-control-max-age: 600", "vary: origin"] {
            assert!(answer.contains(line), "{line} in {answer}");
        }
        let answer = raw(PORT, "OPTIONS", "/my/profile-update", &[OTHER, ASKS]);
        assert!(answer.starts_with("http/1.1 403") && answer.contains("origin not allowed (server.cors_origin)") && !answer.contains("access-control-allow-origin"), "{answer}");
        // every answer to a listed origin names it, refusals too; other or no origin: nothing
        let answer = raw(PORT, "GET", "/health", &[MINE]);
        assert!(answer.starts_with("http/1.1 200") && answer.contains("access-control-allow-origin: https://app.example.com") && answer.contains("access-control-expose-headers: retry-after, x-cache"), "{answer}");
        let answer = raw(PORT, "GET", "/my/profile", &[("Origin", "http://localhost:5173")]);
        assert!(answer.starts_with("http/1.1 401") && answer.contains("access-control-allow-origin: http://localhost:5173"), "{answer}");
        for headers in [&[OTHER][..], &[]] {
            let answer = raw(PORT, "GET", "/health", headers);
            assert!(answer.starts_with("http/1.1 200") && !answer.contains("access-control-allow-origin") && answer.contains("vary: origin"), "{answer}");
        }
    }
    // `*`: any origin; `none`: nothing said, and preflight is no route's method
    deployment.cors_origin = json!(["*"]);
    {
        let _server = deployment.serve(PORT);
        let answer = raw(PORT, "GET", "/health", &[("Origin", "https://anything.example.com")]);
        assert!(answer.contains("access-control-allow-origin: *") && !answer.contains("vary: origin"), "{answer}");
    }
    deployment.cors_origin = json!([]);
    {
        let _server = deployment.serve(PORT);
        let answer = raw(PORT, "GET", "/health", &[("Origin", "https://app.example.com")]);
        assert!(answer.starts_with("http/1.1 200") && !answer.contains("access-control") && !answer.contains("vary: origin"), "{answer}");
        assert!(raw(PORT, "OPTIONS", "/health", &[("Origin", "https://app.example.com"), ("Access-Control-Request-Method", "GET")]).starts_with("http/1.1 405"));
    }
    deployment.cors_origin = json!(["app.example.com"]);
    assert!(deployment.stops(&postgres_url()).1.contains("'server.cors_origin' must be [] (none), [\"*\"] (any), or origins"));
}

// Export routes: object-read's read, every row, as a CSV file.
#[test]
fn a_table_is_sent_as_a_csv_file() {
    const PORT: u16 = 8071;
    let deployment = Deployment::new("object_export");
    deployment.schema(SCHEMA_EMPTY);
    deployment.access(ACCESS_EMPTY);
    deployment.api(&api_unlogged());
    let _server = deployment.serve(PORT);
    let mark = format!("electron_test_export_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let signup = |name: &str| {
        let (code, pair) = call(PORT, "POST", "/signup", None, json!({"username": format!("{mark}_{name}"), "password": "password-1", "role": 2}));
        assert_eq!(code, 200, "{pair}");
        let token = pair["message"]["access_token"].as_str().unwrap().to_string();
        let id = call(PORT, "GET", "/my/profile", Some(&token), Value::Null).1["message"]["id"].as_i64().unwrap();
        (token, id)
    };
    let ((first, first_id), (second, second_id)) = (signup("a"), signup("b"));
    let admin = root_token(PORT);
    let make = |token: &str, title: &str| call(PORT, "POST", "/my/object-create/test", Some(token), json!({"title": title, "code": mark, "rating": 2.5})).1["message"]["id"].as_i64().expect("the row is created");
    let ids = [make(&first, "plain"), make(&first, "with, a comma and a \"quote\""), make(&first, "O'Neil \\ slash"), make(&second, "another's")];
    let file = |path: &str, token: &str| send(PORT, "GET", path, &[("Authorization", &format!("Bearer {token}"))], "");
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
    // admin: every row; limit; file headers
    let (_, csv) = file(&with_query("/admin/object-export/test", &[("column", "id"), ("filter", &marked), ("order", "id asc")]), &admin);
    assert_eq!(csv, format!("id\n{}\n{}\n{}\n{}\n", ids[0], ids[1], ids[2], ids[3]));
    let (_, csv) = file(&with_query("/admin/object-export/test", &[("column", "id"), ("filter", &marked), ("order", "id desc"), ("limit", "2")]), &admin);
    assert_eq!(csv, format!("id\n{}\n{}\n", ids[3], ids[2]));
    let head = head_of(PORT, &with_query("/admin/object-export/test", &[("filter", &marked)]), &[("Authorization", &format!("Bearer {admin}"))]).to_lowercase();
    assert!(head.contains("content-type: text/csv; charset=utf-8") && head.contains("content-disposition: attachment; filename=\"test.csv\"") && head.contains("cache-control: no-store"), "{head}");

    // refusals are JSON, not a file
    let refuse = |tier: &str, token: Option<&str>, query: &[(&str, &str)]| refused(PORT, "GET", &with_query(&format!("/{tier}/object-export/test"), query), token, Value::Null);
    assert_eq!(refuse("my", Some(&first), &[("relation", "[]")]), (400, "'relation' is not accepted".to_string()));
    assert_eq!(refuse("my", Some(&first), &[("after", "x")]), (400, "'after' is not accepted".to_string()));
    assert_eq!(refuse("my", Some(&first), &[("limit", "1000001")]), (400, "limit is a number from 1 to 1000000".to_string()));
    assert_eq!(refuse("my", Some(&first), &[("column", "nothing")]), (400, "column 'nothing' cannot be read".to_string()));
    assert_eq!(refuse("my", Some(&first), &[("owner", "updated_by_id")]), (400, "owner is one of created_by_id".to_string()));
    assert_eq!(refuse("my", Some(&first), &[("filter", r#"[["id","=","abc"]]"#)]), (400, "invalid input syntax for type bigint: \"abc\"".to_string()));
    assert_eq!(refuse("my", None, &[("column", "id")]), (401, "token missing".to_string()));
    assert_eq!(refuse("admin", Some(&first), &[("column", "id")]), (403, "permission missing".to_string()));
    for table in ["message", "users"] {
        assert_eq!(refused(PORT, "GET", &format!("/admin/object-export/{table}"), Some(&admin), Value::Null).0, 400, "{table}");
    }
    assert_eq!(sql(&format!("SELECT count(*) FROM test WHERE code = '{mark}'")), ["4"]);

    sql(&format!("DELETE FROM test WHERE code = '{mark}'"));
    sql(&format!("BEGIN; ALTER TABLE users DISABLE TRIGGER electron_delete_disabled; DELETE FROM users WHERE id IN ({first_id}, {second_id}); ALTER TABLE users ENABLE TRIGGER electron_delete_disabled; COMMIT"));
}

// message module: send, conversations, one conversation, mark read, delete for the caller alone
#[test]
fn users_message_each_other() {
    const PORT: u16 = 8072;
    let deployment = Deployment::new("message");
    deployment.schema(SCHEMA_EMPTY);
    let mut api: Value = serde_json::from_str(&api_unlogged()).unwrap();
    for (key, entry) in api.as_object_mut().unwrap() {
        if key.contains(" /my/message-") {
            entry["is_active"] = json!(true);
        }
    }
    deployment.api(&api.to_string());
    let _server = deployment.serve(PORT);
    let mark = format!("electron_test_message_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let signup = |name: &str| {
        let (code, pair) = call(PORT, "POST", "/signup", None, json!({"username": format!("{mark}_{name}"), "password": "password-1", "role": 2}));
        assert_eq!(code, 200, "{pair}");
        let token = pair["message"]["access_token"].as_str().unwrap().to_string();
        let id = call(PORT, "PUT", "/my/profile-update", Some(&token), json!({"name": format!("User {name}")})).1["message"]["id"].as_i64().unwrap();
        (token, id)
    };
    let ((a, a_id), (b, b_id), (c, c_id)) = (signup("a"), signup("b"), signup("c"));
    let send = |token: &str, to: i64, text: &str| call(PORT, "POST", "/my/message-send", Some(token), json!({"user_id": to, "description": text}));
    let rows = |path: &str, token: &str| { let (code, answer) = call(PORT, "GET", path, Some(token), Value::Null); assert_eq!(code, 200, "{answer}"); (answer["message"]["rows"].as_array().unwrap().clone(), answer["message"]["after"].clone()) };

    // send: answered; refusals named
    let (code, sent) = send(&a, b_id, "one");
    assert_eq!((code, &sent["message"]["created_by_id"], &sent["message"]["received_by_id"], &sent["message"]["description"], &sent["message"]["read_at"]), (200, &json!(a_id), &json!(b_id), &json!("one"), &Value::Null), "{sent}");
    assert_eq!((send(&a, b_id, "two").0, send(&b, a_id, "three").0, send(&c, a_id, "from c").0), (200, 200, 200));
    let refuse = |body: Value| refused(PORT, "POST", "/my/message-send", Some(&a), body);
    assert_eq!(refuse(json!({"user_id": a_id, "description": "to myself"})), (400, "'user_id' is another user, not the caller".to_string()));
    assert_eq!(refuse(json!({"user_id": 999_999_999_999_i64, "description": "x"})), (404, "user not found".to_string()));
    assert_eq!(refuse(json!({"user_id": b_id, "description": "  "})), (400, "'description' cannot be empty or only spaces".to_string()));
    assert_eq!(refuse(json!({"description": "x"})), (400, "'user_id' is required".to_string()));
    assert_eq!(refuse(json!({"user_id": b_id, "description": "x".repeat(5001)})), (400, "check failed: message_description_length".to_string()));
    assert_eq!(refused(PORT, "POST", "/my/message-send", None, json!({"user_id": b_id, "description": "x"})), (401, "token missing".to_string()));

    // inbox: one row per conversation, newest first: other user, last writer, unread count
    let (inbox, after) = rows("/my/message-inbox", &a);
    assert_eq!(after, Value::Null);
    let seen: Vec<Value> = inbox.iter().map(|row| json!([row["user_id"], row["name"], row["description"], row["is_mine"], row["unread_count"]])).collect();
    assert_eq!(seen, [json!([c_id, "User c", "from c", false, 1]), json!([b_id, "User b", "three", false, 1])]);
    let (inbox, _) = rows("/my/message-inbox", &b);
    assert_eq!(json!([inbox[0]["user_id"], inbox[0]["description"], inbox[0]["is_mine"], inbox[0]["unread_count"]]), json!([a_id, "three", true, 2]));
    let (page, after) = rows("/my/message-inbox?limit=1", &a);
    assert!(page.len() == 1 && page[0]["user_id"] == json!(c_id) && after.is_i64(), "{page:?} {after}");
    assert_eq!(rows(&format!("/my/message-inbox?limit=1&after={after}"), &a).0[0]["user_id"], json!(b_id));

    // one conversation, newest first, paged; both sides see the same
    let thread = format!("/my/message-thread?user_id={b_id}");
    let texts = |found: &[Value]| found.iter().map(|row| row["description"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(texts(&rows(&thread, &a).0), ["three", "two", "one"]);
    assert_eq!(texts(&rows(&format!("/my/message-thread?user_id={a_id}"), &b).0), ["three", "two", "one"]);
    let (page, after) = rows(&format!("{thread}&limit=2"), &a);
    assert_eq!((texts(&page), after.is_i64()), (vec!["three".to_string(), "two".to_string()], true));
    let (page, last) = rows(&format!("{thread}&limit=2&after={after}"), &a);
    assert_eq!((texts(&page), last), (vec!["one".to_string()], Value::Null));
    assert!(rows(&format!("/my/message-thread?user_id={c_id}"), &b).0.is_empty());
    for (path, message) in [("/my/message-thread", "'user_id' is required"), ("/my/message-thread?user_id=x", "'user_id' must be a whole number"), ("/my/message-thread?user_id=5&limit=0", "limit is a number from 1 to 1000"), ("/my/message-thread?user_id=5&order=id", "'order' is not accepted"), ("/my/message-inbox?limit=1&limit=2", "'limit' is sent twice")] {
        assert_eq!(refused(PORT, "GET", path, Some(&a), Value::Null), (400, message.to_string()), "{path}");
    }

    // mark read: what the other wrote to the caller, once
    assert_eq!(call(PORT, "PUT", "/my/message-mark-read", Some(&b), json!({"user_id": a_id})), (200, json!({"status": 1, "message": {"marked": 2}})));
    assert_eq!(call(PORT, "PUT", "/my/message-mark-read", Some(&b), json!({"user_id": a_id})).1["message"]["marked"], json!(0));
    assert_eq!(rows("/my/message-inbox", &b).0[0]["unread_count"], json!(0));
    let (found, _) = rows(&thread, &a);
    assert_eq!(found.iter().map(|row| row["read_at"].is_string()).collect::<Vec<_>>(), [false, true, true]);

    // delete is for the caller alone; when both have deleted, the messages are gone
    let delete = |token: &str, other: i64| call(PORT, "DELETE", &format!("/my/message-thread-delete?user_id={other}"), Some(token), Value::Null);
    assert_eq!(delete(&a, b_id), (200, json!({"status": 1, "message": {"deleted": 3}})));
    assert!(rows(&thread, &a).0.is_empty());
    assert_eq!(rows("/my/message-inbox", &a).0.iter().map(|row| row["user_id"].clone()).collect::<Vec<_>>(), [json!(c_id)]);
    assert_eq!(texts(&rows(&format!("/my/message-thread?user_id={a_id}"), &b).0), ["three", "two", "one"]);
    assert_eq!(delete(&a, b_id).1["message"]["deleted"], json!(0));
    // a message after the delete restarts the conversation for the deleter
    assert_eq!(send(&b, a_id, "four").0, 200);
    assert_eq!(texts(&rows(&thread, &a).0), ["four"]);
    let between = format!("SELECT count(*) FROM message WHERE (created_by_id = {a_id} AND received_by_id = {b_id}) OR (created_by_id = {b_id} AND received_by_id = {a_id})");
    assert_eq!(sql(&between), ["4"]);
    assert_eq!(delete(&b, a_id).1["message"]["deleted"], json!(4));
    assert_eq!(sql(&between), ["1"]);
    assert_eq!(refused(PORT, "DELETE", "/my/message-thread-delete", Some(&a), Value::Null), (400, "'user_id' is required".to_string()));

    // deactivated: receives none, sends none
    sql(&format!("UPDATE users SET deactivated_at = now() WHERE id = {c_id}"));
    assert_eq!(refused(PORT, "POST", "/my/message-send", Some(&a), json!({"user_id": c_id, "description": "x"})), (404, "user not found".to_string()));
    assert_eq!(refused(PORT, "POST", "/my/message-send", Some(&c), json!({"user_id": a_id, "description": "x"})), (403, "account deactivated".to_string()));

    sql(&format!("DELETE FROM message WHERE created_by_id IN ({a_id}, {b_id}, {c_id}) OR received_by_id IN ({a_id}, {b_id}, {c_id})"));
    sql(&format!("BEGIN; ALTER TABLE users DISABLE TRIGGER electron_delete_disabled; DELETE FROM users WHERE id IN ({a_id}, {b_id}, {c_id}); ALTER TABLE users ENABLE TRIGGER electron_delete_disabled; COMMIT"));
}

// Group routes: rows counted by column values, where access writes the table under the route.
#[test]
fn rows_are_counted_by_the_values_of_their_columns() {
    const PORT: u16 = 8073;
    let deployment = Deployment::new("object_group");
    deployment.schema(SCHEMA_EMPTY);
    let mut access: Value = access_whole();
    access["GET /public/object-group/{table}"] = json!({"test": {"blocked_column": ["email", "rating"]}});
    deployment.access(&access.to_string());
    let mut api: Value = serde_json::from_str(&api_unlogged()).unwrap();
    api["GET /public/object-group/{table}"]["rate_limit"] = Value::Null;
    deployment.api(&api.to_string());
    let _server = deployment.serve(PORT);
    let mark = format!("electron_test_group_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let signup = |name: &str| {
        let (code, pair) = call(PORT, "POST", "/signup", None, json!({"username": format!("{mark}_{name}"), "password": "password-1", "role": 2}));
        assert_eq!(code, 200, "{pair}");
        let token = pair["message"]["access_token"].as_str().unwrap().to_string();
        let id = call(PORT, "GET", "/my/profile", Some(&token), Value::Null).1["message"]["id"].as_i64().unwrap();
        (token, id)
    };
    let ((first, first_id), (second, second_id)) = (signup("a"), signup("b"));
    let admin = root_token(PORT);
    // first user: status 1 x3 (types 1, 1, 2), status 2 x1; second: status 1 x1
    for (token, status, kind, rating) in [(&first, 1, 1, 2), (&first, 1, 1, 4), (&first, 1, 2, 6), (&first, 2, 1, 10), (&second, 1, 1, 8)] {
        sql(&format!("INSERT INTO test (title, code, slug, status, type, rating, created_by_id) VALUES ('{mark}', gen_random_uuid()::text, gen_random_uuid()::text, {status}, {kind}, {rating}, {})", if std::ptr::eq(token, &first) { first_id } else { second_id }));
    }
    let marked = format!(r#"[["title","=","{mark}"]]"#);
    let groups = |tier: &str, token: Option<&str>, more: &[(&str, &str)]| call(PORT, "GET", &with_query(&format!("/{tier}/object-group/test"), &[&[("filter", marked.as_str())], more].concat()), token, Value::Null).1["message"].clone();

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

    let refuse = |tier: &str, token: Option<&str>, query: &[(&str, &str)]| refused(PORT, "GET", &with_query(&format!("/{tier}/object-group/test"), query), token, Value::Null);
    assert_eq!(refuse("private", Some(&first), &[("filter", &marked)]), (400, "'group' is required".to_string()));
    assert_eq!(refuse("private", Some(&first), &[("group", "status,type,code,slug")]), (400, "group holds at most 3 columns".to_string()));
    assert_eq!(refuse("private", Some(&first), &[("group", "metadata")]), (400, "group: 'metadata' is a JSON column".to_string()));
    assert_eq!(refuse("private", Some(&first), &[("group", "status"), ("sum", "title")]), (400, "'sum' cannot be taken of 'title', a text column".to_string()));
    assert_eq!(refuse("private", Some(&first), &[("group", "status"), ("order", "status")]), (400, "'order' is not accepted".to_string()));
    assert_eq!(refuse("public", None, &[("group", "email")]), (400, "column 'email' cannot be read".to_string()));
    assert_eq!(refuse("public", None, &[("group", "status"), ("sum", "rating")]), (400, "column 'rating' cannot be read".to_string()));
    assert_eq!(refuse("my", Some(&first), &[("group", "status"), ("owner", "updated_by_id")]), (400, "owner is one of created_by_id".to_string()));
    assert_eq!(refuse("private", None, &[("group", "status")]), (401, "token missing".to_string()));
    assert_eq!(refuse("admin", Some(&first), &[("group", "status")]), (403, "permission missing".to_string()));
    for table in ["message", "users"] {
        assert_eq!(refused(PORT, "GET", &format!("/private/object-group/{table}?group=id"), Some(&first), Value::Null), (400, format!("table '{table}' cannot be read")));
    }

    sql(&format!("DELETE FROM test WHERE title = '{mark}'"));
    sql(&format!("BEGIN; ALTER TABLE users DISABLE TRIGGER electron_delete_disabled; DELETE FROM users WHERE id IN ({first_id}, {second_id}); ALTER TABLE users ENABLE TRIGGER electron_delete_disabled; COMMIT"));
}

// Import routes: CSV rows created, changed or removed in one call, all or none.
#[test]
fn a_csv_file_is_imported_all_or_none() {
    const PORT: u16 = 8074;
    let deployment = Deployment::new("object_import");
    deployment.schema(SCHEMA_EMPTY);
    let mut access: Value = access_whole();
    access["POST /admin/object-import-create/{table}"] = json!({"test": {"blocked_column": ["status"]}});
    deployment.access(&access.to_string());
    let mut api: Value = serde_json::from_str(&api_unlogged()).unwrap();
    for route in ["POST /admin/object-import-create/{table}", "PUT /admin/object-import-update/{table}", "POST /admin/object-import-delete/{table}"] {
        api[route]["rate_limit"] = Value::Null;
    }
    deployment.api(&api.to_string());
    let _server = deployment.serve(PORT);
    let mark = format!("electron_test_import_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let admin = root_token(PORT);
    let (code, pair) = call(PORT, "POST", "/signup", None, json!({"username": mark, "password": "password-1", "role": 2}));
    assert_eq!(code, 200, "{pair}");
    let user = pair["message"]["access_token"].as_str().unwrap().to_string();
    let user_id = call(PORT, "GET", "/my/profile", Some(&user), Value::Null).1["message"]["id"].as_i64().unwrap();
    let file = |method: &str, action: &str, token: &str, csv: &str| {
        let (code, text) = send(PORT, method, &format!("/admin/object-import-{action}/test"), &[("Authorization", &format!("Bearer {token}")), ("Content-Type", "text/csv")], csv);
        (code, serde_json::from_str::<Value>(&text).unwrap_or_else(|_| panic!("not JSON: {text}"))["message"].clone())
    };
    let count = || sql(&format!("SELECT count(*) FROM test WHERE code = '{mark}'"))[0].clone();

    // create: line per row; CSV quoting; empty cell = null; admin is creator; missing columns default
    let csv = format!("title,code,type,rating,email\nplain,{mark},1,2.5,a@example.com\n\"with, a comma and a \"\"quote\"\"\",{mark},2,,\nthird,{mark},3,9,\n");
    assert_eq!(file("POST", "create", &admin, &csv), (200, json!({"created": 3})));
    assert_eq!(sql(&format!("SELECT title || '|' || type || '|' || coalesce(rating::text, 'null') || '|' || coalesce(email, 'null') || '|' || status || '|' || created_by_id FROM test WHERE code = '{mark}' ORDER BY type")), ["plain|1|2.5|a@example.com|1|1", "with, a comma and a \"quote\"|2|null|null|1|1", "third|3|9|null|1|1"]);
    // all or none: a Postgres-refused line and a table rule are named; nothing written
    assert_eq!(file("POST", "create", &admin, &format!("title,code,type,rating\nfine,{mark},4,1\nbad,{mark},5,high\n")), (400, json!("line 3: invalid input syntax for type numeric: \"high\"")));
    assert_eq!(file("POST", "create", &admin, &format!("title,code,type,rating\nfine,{mark},4,1\nbad,{mark},5,11\n")), (400, json!("check failed: test_rating_range")));
    assert_eq!(file("POST", "create", &admin, &format!("title,code,type\nfine,{mark},4\nsame,{mark},1\n")).0, 409);
    assert_eq!(file("POST", "create", &admin, &format!("code,type\n{mark},4\n")), (400, json!("'title' cannot be null")));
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
        let (code, text) = send(PORT, "POST", &format!("/admin/object-import-create/{table}"), &[("Authorization", &format!("Bearer {admin}"))], "id\n1\n");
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

    // delete: rows by id; the file holds nothing else
    let all = sql(&format!("SELECT id FROM test WHERE code = '{mark}'"));
    assert_eq!(file("POST", "delete", &admin, &format!("id,title\n{},x\n", ids[0])), (400, json!("a delete takes 'id' alone, not 'title'")));
    assert_eq!(file("POST", "delete", &admin, &format!("id\n{}\n999999999999\n", ids[0])), (404, json!("1 of 2 rows not found: nothing is deleted")));
    assert_eq!(count(), "30003");
    assert_eq!(file("POST", "delete", &admin, &format!("id\n{}\n", all.join("\n"))), (200, json!({"deleted": 30003})));
    assert_eq!(count(), "0");

    sql(&format!("BEGIN; ALTER TABLE users DISABLE TRIGGER electron_delete_disabled; DELETE FROM users WHERE id = {user_id}; ALTER TABLE users ENABLE TRIGGER electron_delete_disabled; COMMIT"));
}

// {"obj_list": [...]} on object create and update: one statement, all or none.
#[test]
fn several_rows_are_written_from_one_body() {
    const PORT: u16 = 8075;
    let deployment = Deployment::new("object_list");
    deployment.schema(SCHEMA_EMPTY);
    deployment.access(ACCESS_EMPTY);
    let mut api: Value = serde_json::from_str(&api_unlogged()).unwrap();
    api["POST /public/object-create/{table}"]["rate_limit"] = Value::Null;
    deployment.api(&api.to_string());
    let _server = deployment.serve(PORT);
    let mark = format!("electron_test_list_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let signup = |name: &str| {
        let (code, pair) = call(PORT, "POST", "/signup", None, json!({"username": format!("{mark}_{name}"), "password": "password-1", "role": 2}));
        assert_eq!(code, 200, "{pair}");
        let token = pair["message"]["access_token"].as_str().unwrap().to_string();
        let id = call(PORT, "GET", "/my/profile", Some(&token), Value::Null).1["message"]["id"].as_i64().unwrap();
        (token, id)
    };
    let ((first, first_id), (second, second_id)) = (signup("a"), signup("b"));
    let admin = root_token(PORT);
    let count = || sql(&format!("SELECT count(*) FROM test WHERE code = '{mark}'"))[0].clone();

    // create: answered as a list, in order sent, each the caller's
    let (code, made) = call(PORT, "POST", "/my/object-create/test", Some(&first), json!({"obj_list": [{"title": "one", "code": mark, "type": 1}, {"title": "two", "code": mark, "type": 2}, {"title": "three", "code": mark, "type": 3}]}));
    let made = made["message"].as_array().unwrap_or_else(|| panic!("not a list: {made}")).clone();
    assert_eq!((code, made.iter().map(|row| json!([row["title"], row["created_by_id"], row["status"]])).collect::<Vec<_>>()), (200, vec![json!(["one", first_id, 1]), json!(["two", first_id, 1]), json!(["three", first_id, 1])]));
    let ids: Vec<i64> = made.iter().map(|row| row["id"].as_i64().unwrap()).collect();
    // a one-row obj_list is still a list; a body without it is one row
    assert!(call(PORT, "POST", "/public/object-create/test", None, json!({"obj_list": [{"title": "public", "code": mark, "type": 4}]})).1["message"].is_array());
    assert!(call(PORT, "POST", "/admin/object-create/test", Some(&admin), json!({"title": "single", "code": mark, "type": 5})).1["message"].is_object());
    assert_eq!(count(), "5");

    // all or none; refusals name their row
    let refuse = |body: Value| refused(PORT, "POST", "/my/object-create/test", Some(&first), body);
    assert_eq!(refuse(json!({"obj_list": [{"title": "fine", "code": mark, "type": 6, "rating": 1}, {"title": "bad", "code": mark, "type": 7, "rating": 11}]})), (400, "check failed: test_rating_range".to_string()));
    assert_eq!(refuse(json!({"obj_list": [{"title": "fine", "code": mark, "type": 6}, {"title": "same", "code": mark, "type": 1}]})).0, 409);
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
    let (code, changed) = call(PORT, "PUT", "/my/object-update/test", Some(&first), json!({"obj_list": [{"id": ids[0], "title": "one changed", "rating": 1}, {"id": ids[1], "title": "two changed", "rating": 2}]}));
    assert_eq!((code, changed["message"].as_array().map(|rows| rows.iter().map(|row| json!([row["title"], row["rating"], row["updated_by_id"]])).collect::<Vec<_>>())), (200, Some(vec![json!(["one changed", 1, first_id]), json!(["two changed", 2, first_id])])), "{changed}");
    // one missing or another's row changes none
    let refuse = |token: &str, body: Value| refused(PORT, "PUT", "/my/object-update/test", Some(token), body);
    assert_eq!(refuse(&first, json!({"obj_list": [{"id": ids[0], "title": "again"}, {"id": 999_999_999_999_i64, "title": "missing"}]})), (404, "1 of 2 rows not found: nothing is updated".to_string()));
    assert_eq!(refuse(&second, json!({"obj_list": [{"id": ids[0], "title": "taken"}, {"id": ids[1], "title": "taken"}]})), (404, "2 of 2 rows not found: nothing is updated".to_string()));
    assert_eq!(refuse(&first, json!({"obj_list": [{"id": ids[0], "title": "a"}, {"id": ids[0], "title": "b"}]})), (400, format!("obj_list names the row {} twice", ids[0])));
    assert_eq!(refuse(&first, json!({"obj_list": [{"id": ids[0], "title": "a"}, {"title": "b"}]})), (400, "obj_list row 2: 'id' is required".to_string()));
    assert_eq!(sql(&format!("SELECT title FROM test WHERE id = {}", ids[0])), ["one changed"]);
    assert_eq!(call(PORT, "PUT", "/admin/object-update/test", Some(&admin), json!({"obj_list": [{"id": ids[0], "status": 3}, {"id": ids[2], "status": 3}]})).1["message"].as_array().map(Vec::len), Some(2));
    assert_eq!(sql(&format!("SELECT count(*) FROM test WHERE code = '{mark}' AND status = 3")), ["2"]);

    sql(&format!("DELETE FROM test WHERE code = '{mark}'"));
    sql(&format!("BEGIN; ALTER TABLE users DISABLE TRIGGER electron_delete_disabled; DELETE FROM users WHERE id IN ({first_id}, {second_id}); ALTER TABLE users ENABLE TRIGGER electron_delete_disabled; COMMIT"));
}

// Log read back: own calls by route, and the monitor for the root role.
#[test]
fn the_log_is_read_by_its_user_and_by_the_monitor() {
    const PORT: u16 = 8076;
    let deployment = Deployment::new("monitor");
    deployment.schema(SCHEMA_EMPTY);
    deployment.access(ACCESS_EMPTY);
    deployment.api(&api_shipped().to_string());
    let _server = deployment.serve(PORT);
    let mark = format!("electron_test_monitor_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let signup = |name: &str| {
        let (code, pair) = call(PORT, "POST", "/signup", None, json!({"username": format!("{mark}_{name}"), "password": "password-1", "role": 2}));
        assert_eq!(code, 200, "{pair}");
        let token = pair["message"]["access_token"].as_str().unwrap().to_string();
        let id = call(PORT, "GET", "/my/profile", Some(&token), Value::Null).1["message"]["id"].as_i64().unwrap();
        (token, id)
    };
    let ((first, first_id), (second, second_id)) = (signup("a"), signup("b"));
    for _ in 0..2 {
        assert_eq!(call(PORT, "GET", "/my/profile", Some(&first), Value::Null).0, 200);
    }
    assert_eq!(call(PORT, "PUT", "/my/profile-update", Some(&first), json!({"name": " "})).0, 400);
    // log lines are written in batches every few seconds
    let written = |id: i64, count: usize| (0..100).any(|_| sql(&format!("SELECT count(*) FROM log_api WHERE created_by_id = {id}"))[0].parse::<usize>().unwrap() >= count || { std::thread::sleep(Duration::from_millis(100)); false });
    assert!(written(first_id, 4) && written(second_id, 1), "the log lines are written");

    // my: own calls, most called route first, with failures
    let (code, usage) = call(PORT, "GET", "/my/api-usage", Some(&first), Value::Null);
    assert_eq!(code, 200, "{usage}");
    let usage = &usage["message"];
    assert_eq!((&usage["day"], &usage["count"], &usage["failed_count"]), (&json!(7), &json!(4), &json!(1)));
    let line = |position: usize| (usage["api"][position]["api"].as_str().unwrap(), usage["api"][position]["count"].as_i64().unwrap(), usage["api"][position]["failed_count"].as_i64().unwrap());
    assert_eq!((line(0), line(1), usage["api"].as_array().unwrap().len()), (("GET /my/profile", 3, 0), ("PUT /my/profile-update", 1, 1), 2));
    assert!(usage["api"][0]["last_at"].is_string());
    let (_, other) = call(PORT, "GET", "/my/api-usage?day=1", Some(&second), Value::Null);
    assert_eq!((&other["message"]["count"], other["message"]["api"].as_array().unwrap().len()), (&json!(1), 1));
    for (query, message) in [("day=0", "day is a number from 1 to 30"), ("day=31", "day is a number from 1 to 30"), ("day=x", "'day' must be a whole number"), ("hour=1", "'hour' is not accepted")] {
        assert_eq!(refused(PORT, "GET", &format!("/my/api-usage?{query}"), Some(&first), Value::Null), (400, message.to_string()));
    }
    assert_eq!(refused(PORT, "GET", "/my/api-usage", None, Value::Null), (401, "token missing".to_string()));

    // monitor: root role only, one view per call
    assert_eq!(refused(PORT, "GET", "/admin/monitor?view=app", Some(&first), Value::Null), (403, "role not allowed".to_string()));
    let admin = root_token(PORT);
    let view = |query: &str| {
        let (code, report) = call(PORT, "GET", &format!("/admin/monitor?view={query}"), Some(&admin), Value::Null);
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
    assert!(server["routes"].as_array().unwrap().iter().any(|route| route["api"] == "GET /admin/monitor" && route["role"] == json!([1]) && route["is_log"] == json!(false)));
    // secrets shown only as "set"
    let text = server.to_string();
    assert!(server["config"].as_array().unwrap().iter().any(|line| line["name"] == "config_token_secret_key" && line["value"] == "set") && !text.contains(TOKEN_SECRET_KEY) && !text.contains(&root_password()));
    for (query, message) in [("", "'view' is required"), ("?view=all", "view is one of users, log_api, database, memory, app"), ("?view=app&group=day", "'group' is only for view users"), ("?view=users&group=year", "group is one of day, week, month"), ("?view=app&hour=1", "'hour' is not accepted")] {
        assert_eq!(refused(PORT, "GET", &format!("/admin/monitor{query}"), Some(&admin), Value::Null), (400, message.to_string()));
    }
    // the page is public; its data needs the login
    let (code, page) = request(PORT, "GET", "/page/monitor");
    assert!(code == 200 && page.contains("<title>Monitor</title>"));

    sql(&format!("DELETE FROM log_api WHERE created_by_id IN ({first_id}, {second_id})"));
    sql(&format!("BEGIN; ALTER TABLE users DISABLE TRIGGER electron_delete_disabled; DELETE FROM users WHERE id IN ({first_id}, {second_id}); ALTER TABLE users ENABLE TRIGGER electron_delete_disabled; COMMIT"));
}

// One export per caller at a time, so it cannot take every turn; one whose caller stops reading is
// ended after EXPORT_STALLED_SEC (20), its turn given back.
#[test]
fn a_caller_runs_one_export_at_a_time_and_one_left_unread_is_ended() {
    const PORT: u16 = 8094;
    const STALLED_SEC: u64 = 20;
    let deployment = Deployment::new("export_caller");
    deployment.schema(SCHEMA_EMPTY);
    let _server = deployment.serve_on(PORT, &postgres_url_apart("export"));
    let admin = root_token(PORT);
    let username = format!("electron_test_export_caller_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let (_, pair) = call(PORT, "POST", "/signup", None, json!({"username": username, "password": "password-1", "role": 2}));
    let user = pair["message"]["access_token"].as_str().expect("the user signs up").to_string();
    let export = |token: &str, query: &str| send(PORT, "POST", "/admin/query-export", &[("Authorization", &format!("Bearer {token}")), ("Content-Type", "application/json")], &json!({"query": query}).to_string());
    // far larger than the send buffers hold; only the start is read
    let body = json!({"query": "SELECT g, repeat('x', 200) FROM generate_series(1, 2000000) g"}).to_string();
    let mut unread = TcpStream::connect(("127.0.0.1", PORT)).unwrap();
    write!(unread, "POST /admin/query-export HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {admin}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    let mut start = [0_u8; 1024];
    let read = unread.read(&mut start).unwrap();
    assert!(String::from_utf8_lossy(&start[..read]).starts_with("HTTP/1.1 200"), "{}", String::from_utf8_lossy(&start[..read]));

    // same caller refused a second; another caller is not
    assert_eq!(export(&admin, "SELECT 1"), (429, r#"{"status":0,"message":"1 export of yours is running, the most at once: try again when it ends"}"#.to_string()));
    let (code, csv) = send(PORT, "GET", "/private/object-export/test?limit=1&column=id", &[("Authorization", &format!("Bearer {user}"))], "");
    assert_eq!(code, 200, "{csv}");
    // left unread, the first is ended: the caller exports again
    std::thread::sleep(Duration::from_secs(STALLED_SEC + 5));
    assert_eq!(export(&admin, "SELECT 1 AS one"), (200, "one\n1\n".to_string()));
    drop(unread);
    sql_try_on(&postgres_url_apart("export"), &format!("BEGIN; ALTER TABLE users DISABLE TRIGGER electron_delete_disabled; DELETE FROM users WHERE username = '{username}'; ALTER TABLE users ENABLE TRIGGER electron_delete_disabled; COMMIT")).expect("the user is removed");
}

// /health uses its own connection: answers at once while every pool connection is busy and none can
// open. The pool isn't filled to 32 (with other tests running that passes the database's limit): the
// database stops taking connections instead.
#[test]
fn health_answers_while_the_pool_has_no_connection_to_give() {
    const PORT: u16 = 8095;
    const SLOW_SEC: u64 = 6;
    // more than the pool keeps resting (POSTGRES_POOL_WARM_ALONE, plus those the start used)
    const SLOW_CALLS: usize = 10;
    let url = postgres_url_apart("busy");
    let database = url.split('?').next().and_then(|address| address.rsplit('/').next()).unwrap().to_string();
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
    let _server = deployment.serve_on(PORT, &url);
    assert_eq!(request(PORT, "GET", "/health").0, 200);
    let admin = root_token(PORT);
    let slow: Vec<_> = (0..SLOW_CALLS)
        .map(|_| {
            let admin = admin.clone();
            std::thread::spawn(move || call(PORT, "POST", "/admin/query-read", Some(&admin), json!({"query": format!("SELECT pg_sleep({SLOW_SEC})")})).0)
        })
        .collect();
    std::thread::sleep(Duration::from_millis(1500));
    sql(&format!("ALTER DATABASE \"{}\" ALLOW_CONNECTIONS false", reopened.0));
    // pool exhausted: work needing a pool connection gets 503
    assert_eq!(call(PORT, "POST", "/admin/query-read", Some(&admin), json!({"query": "SELECT 1"})).0, 503);
    let asked = Instant::now();
    let (code, body) = request(PORT, "GET", "/health");
    assert_eq!((code, body.as_str()), (200, r#"{"status":1,"message":"ok"}"#));
    assert!(asked.elapsed() < Duration::from_secs(2), "health waited {:?} for a connection", asked.elapsed());
    assert!(slow.into_iter().all(|thread| thread.join().unwrap() == 200));
}

// SQL from the root role runs read-only.
#[test]
fn an_admin_runs_sql_that_only_reads() {
    const PORT: u16 = 8077;
    // all four ship on: the query routes are root-role only, the exports reach only table `test`
    let api: Value = serde_json::from_str(&api_unlogged()).unwrap();
    for key in ["POST /admin/query-read", "POST /admin/query-export", "GET /public/object-export/{table}", "GET /private/object-export/{table}"] {
        assert_eq!(api[key]["is_active"], json!(true), "{key} ships switched on");
    }
    let deployment = Deployment::new("query");
    deployment.schema(SCHEMA_EMPTY);
    deployment.access(ACCESS_EMPTY);
    deployment.api(&api.to_string());
    let _server = deployment.serve(PORT);
    let mark = format!("electron_test_query_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let (_, pair) = call(PORT, "POST", "/signup", None, json!({"username": format!("{mark}_a"), "password": "password-1", "role": 2}));
    let user = pair["message"]["access_token"].as_str().expect("the user signs up").to_string();
    let user_id = call(PORT, "GET", "/my/profile", Some(&user), Value::Null).1["message"]["id"].as_i64().unwrap();
    let admin = root_token(PORT);
    let id = call(PORT, "POST", "/admin/object-create/test", Some(&admin), json!({"title": "plain", "code": mark})).1["message"]["id"].as_i64().expect("the row is created");
    let read = |query: &str| call(PORT, "POST", "/admin/query-read", Some(&admin), json!({"query": query}));
    let refuse = |query: &str| refused(PORT, "POST", "/admin/query-read", Some(&admin), json!({"query": query}));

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
    assert_eq!(refused(PORT, "POST", "/admin/query-read", Some(&admin), json!({"sql": "SELECT 1"})).0, 400);
    assert_eq!(refused(PORT, "POST", "/admin/query-read", Some(&user), json!({"query": "SELECT 1"})), (403, "role not allowed".to_string()));
    // settings a statement makes die with it
    assert_eq!(read("SELECT set_config('search_path', 'nothing', false)").0, 200);
    assert_eq!(read(&select).0, 200);
    assert_eq!(sql(&format!("SELECT count(*) FROM test WHERE code = '{mark}'")), ["1"]);

    // same as CSV
    let file = |query: &str| send(PORT, "POST", "/admin/query-export", &[("Authorization", &format!("Bearer {admin}")), ("Content-Type", "application/json")], &json!({"query": query}).to_string());
    assert_eq!(file(&format!("SELECT id, title FROM test WHERE code = '{mark}';")), (200, format!("id,title\n{id},plain\n")));
    let (code, answer) = file("SELECT nextval(pg_get_serial_sequence('test', 'id'))");
    assert!(code == 400 && answer.contains("cannot execute nextval() in a read-only transaction"), "{answer}");
    let (code, answer) = file(&format!("DELETE FROM test WHERE code = '{mark}' RETURNING id"));
    assert!(code == 400 && answer.contains("'query' must be a SELECT"), "{answer}");
    assert_eq!(sql(&format!("SELECT count(*) FROM test WHERE code = '{mark}'")), ["1"]);

    // table export for anyone / any logged-in caller once switched on
    let export = |tier: &str, token: Option<&str>| send(PORT, "GET", &with_query(&format!("/{tier}/object-export/test"), &[("column", "id,title"), ("filter", &format!(r#"[["code","=","{mark}"]]"#))]), &token.map(|token| ("Authorization", format!("Bearer {token}"))).iter().map(|(name, value)| (*name, value.as_str())).collect::<Vec<_>>(), "");
    assert_eq!(export("public", None), (200, format!("id,title\n{id},plain\n")));
    assert_eq!(export("private", Some(&user)), (200, format!("id,title\n{id},plain\n")));
    assert_eq!(refused(PORT, "GET", "/private/object-export/test", None, Value::Null), (401, "token missing".to_string()));

    sql(&format!("DELETE FROM test WHERE code = '{mark}'"));
    sql(&format!("BEGIN; ALTER TABLE users DISABLE TRIGGER electron_delete_disabled; DELETE FROM users WHERE id = {user_id}; ALTER TABLE users ENABLE TRIGGER electron_delete_disabled; COMMIT"));
}

// Every answer: browser protections and a request id (also in its log line); large JSON gzipped for
// callers that accept it.
#[test]
fn every_answer_is_protected_named_and_a_large_one_compressed() {
    const PORT: u16 = 8078;
    let deployment = Deployment::new("outer");
    deployment.schema(SCHEMA_EMPTY);
    deployment.access(ACCESS_EMPTY);
    // Electron's entries logged as shipped, public read on and reaching `test`
    let mut api = api_shipped();
    api["GET /public/object-read/{table}"]["is_active"] = json!(true);
    api["GET /public/object-read/{table}"]["access"] = access_tried("GET /public/object-read/{table}").unwrap();
    deployment.api(&api.to_string());
    let _server = deployment.serve(PORT);
    let gzip = [("Accept-Encoding", "gzip")];
    for path in ["/health", "/nothing", "/page/api", "/openapi.json"] {
        let head = head_of(PORT, path, &[]).to_lowercase();
        assert!(head.contains("x-content-type-options: nosniff") && head.contains("x-frame-options: deny") && head.contains("referrer-policy: no-referrer"), "{path}: {head}");
        // only a page sends a CSP
        assert_eq!(head.contains("content-security-policy: default-src 'self'"), path == "/page/api", "{path}: {head}");
    }
    // small: plain; large: gzip only for callers that accept it
    let small = head_of(PORT, "/health", &gzip).to_lowercase();
    assert!(!small.contains("content-encoding") && small.contains("vary: accept-encoding"), "{small}");
    let mark = format!("electron_test_outer_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    sql(&format!("INSERT INTO test (title, code, type) SELECT 'a row long enough to make the answer large when twenty are read', '{mark}', g FROM generate_series(1, 20) g"));
    let large = with_query("/public/object-read/test", &[("filter", &format!(r#"[["code","=","{mark}"]]"#))]);
    assert!(head_of(PORT, &large, &gzip).to_lowercase().contains("content-encoding: gzip"));
    assert!(!head_of(PORT, &large, &[]).to_lowercase().contains("content-encoding"));
    assert_eq!(call(PORT, "GET", &large, None, Value::Null).1["message"]["rows"].as_array().unwrap().len(), 20);

    // HTTP-layer refusals use the same shape; a bad character doesn't stop the log
    let (code, message) = refused(PORT, "GET", "/public/object-read/test?filter=%ff", None, Value::Null);
    assert!(code == 400 && !message.is_empty(), "{message}");
    assert_eq!(refused(PORT, "GET", "/public/object-read/a%00b", None, Value::Null).0, 400);

    // the answer's request id is the logged one, unique per request
    let name = |head: &str| head.lines().find_map(|line| line.to_lowercase().strip_prefix("x-request-id: ").map(str::to_string)).expect("the answer names its request");
    let (first, second) = (name(&head_of(PORT, "/public/object-read/test?limit=1", &[])), name(&head_of(PORT, "/public/object-read/test?limit=1", &[])));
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
    let deployment = Deployment::new("own");
    let root = std::path::Path::new(PROJECT);
    for path in ["schema.json", "api.json", "meta.json", "sql", "static"] {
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
    deployment.starts(8093);
    std::fs::write(deployment.folder.join("static/mine.html"), "<p>mine</p>").unwrap();
    std::fs::write(deployment.folder.join("meta.json"), r#"{"label": {}}"#).unwrap();
    let (code, error) = deployment.stops(&postgres_url());
    assert_eq!((code, error.as_str()), (Some(1), "electron: this folder holds Electron's own files (the root of its repo), but not all as this program packed them (changed, or not packed: meta.json, static/mine.html). Electron's own files are changed only to change Electron, and building the program packs them (cargo run --release); a project is a folder of its own, holding only what is its own (see 'electron guide start')\n"));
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
    deployment.api(&api_unlogged());
    let run = |word: &str| {
        let output = deployment.command(&postgres_url()).arg(word).output().expect("the server binary starts");
        (output.status.code(), String::from_utf8_lossy(&output.stdout).to_string(), String::from_utf8_lossy(&output.stderr).to_string())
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
    assert!(code == Some(0) && out.contains("# schema.json") && out.contains(r#""users": {"#) && out.contains("# api.json") && out.contains(r#""GET /health":"#) && out.contains(r#""access": {"users": {"blocked_column": ["password"]}}"#) && out.contains(r#""GET /my/profile":"#), "{out}");
    // plus each route's SQL
    assert!(out.contains("# my_message_send.sql") && out.contains("INSERT INTO message AS m"), "{out}");
    // `electron guide`: head and one line per topic; then one topic, `all`, or the topic list for an unknown word
    let version = format!("Electron {}", env!("CARGO_PKG_VERSION"));
    let (code, out, error) = run("guide");
    assert!(code == Some(0) && error.is_empty() && out.starts_with("# Electron guide") && out.contains("\nTopics:\nstart — ") && out.contains("\ncache — answers kept in memory for GET routes\n") && !out.contains("# routes") && out.trim_end().ends_with(&version), "{out}");
    let guide = |words: &[&str]| {
        let output = deployment.command(&postgres_url()).args(words).output().expect("the server binary starts");
        (output.status.code(), String::from_utf8_lossy(&output.stdout).to_string(), String::from_utf8_lossy(&output.stderr).to_string())
    };
    let (code, out, error) = guide(&["guide", "cache"]);
    assert!(code == Some(0) && error.is_empty() && out.starts_with("# cache\n") && !out.contains("# routes") && out.trim_end().ends_with(&version), "{out}");
    let (code, out, _) = guide(&["guide", "all"]);
    assert!(code == Some(0) && out.starts_with("# Electron guide") && out.contains("\nTopics:\nstart — ") && out.contains("\n# routes\n") && out.contains("\n# errors\n"), "{out}");
    let (code, _, error) = guide(&["guide", "nothing"]);
    assert!(code == Some(1) && error.contains("'nothing' is not a topic of the guide: start, settings,"), "{error}");
}

// `electron format` lays out the project's JSON files, values kept, naming those changed, adding a missing
// key of Electron's to settings.json; `--check` changes nothing and fails naming them; invalid JSON leaves all as written.
#[test]
fn format_lays_out_the_files_and_check_names_those_not_in_layout() {
    let deployment = Deployment::new("format");
    std::fs::write(deployment.folder.join("settings.json"), r#"{"user": {"signup_role": [2]}, "app": {"x": "y"}}"#).unwrap();
    deployment.schema(r#"{"extension": [], "table": {}, "extend": {}, "sql": {"seed": "SELECT 1"}}"#);
    deployment.api("{}\n");
    deployment.access("{\"GET /private/user-read\":{\"users\":{\"allowed_column\":[\"id\"]}}}");
    let run = |words: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_electron")).current_dir(&deployment.folder).env_clear().args(words).output().expect("the server binary starts");
        (output.status.code(), String::from_utf8_lossy(&output.stdout).to_string(), String::from_utf8_lossy(&output.stderr).to_string())
    };
    let read = |name: &str| std::fs::read_to_string(deployment.folder.join(name)).unwrap();
    let before: Vec<Value> = ["schema.json", "meta.json", "api.json"].iter().map(|name| serde_json::from_str(&read(name)).unwrap()).collect();
    let (code, _, error) = run(&["format", "--check"]);
    assert_eq!((code, error), (Some(1), format!("{INTRODUCED}electron: not in layout (run 'electron format'): schema.json, meta.json, api.json, settings.json\n")));
    let (code, out, _) = run(&["format", "--check", "--json"]);
    let problem = |file: &str| json!({"file": file, "key": null, "message": "not in layout (run 'electron format')", "topic": "start"});
    assert_eq!((code, serde_json::from_str::<Value>(&out).unwrap()), (Some(1), json!({"ok": false, "problems": [problem("schema.json"), problem("meta.json"), problem("api.json"), problem("settings.json")]})));
    assert_eq!(read("meta.json"), META_EMPTY);
    let (code, out, _) = run(&["format"]);
    assert_eq!((code, out.as_str()), (Some(0), "electron: laid out: schema.json, meta.json, api.json, settings.json\n"));
    let settings = read("settings.json");
    assert!(settings.starts_with("{\n  \"server\": {\n    \"is_behind_proxy\": false,\n") && settings.contains("    \"signup_role\": [2],\n") && settings.ends_with("    \"job_run_cleanup\": \"daily 02:00\"\n  },\n  \"app\": {\n    \"x\": \"y\"\n  }\n}\n"), "{settings}");
    assert_eq!(read("api.json"), "{\n  \"GET /private/user-read\": {\"access\": {\"users\": {\"allowed_column\": [\"id\"]}}}\n}\n");
    assert_eq!(read("meta.json"), "{\n  \"label\": {}\n}\n");
    let after: Vec<Value> = ["schema.json", "meta.json", "api.json"].iter().map(|name| serde_json::from_str(&read(name)).unwrap()).collect();
    assert_eq!(before, after);
    let (code, out, _) = run(&["format", "--check"]);
    assert_eq!((code, out.as_str()), (Some(0), "electron: the files are in layout\n"));
    let (code, out, _) = run(&["--json", "format", "--check"]);
    assert_eq!((code, out.as_str()), (Some(0), "{\"ok\":true,\"laid_out\":[]}\n"));
    // still valid for a start: a plan reads them all
    let plan = deployment.command(&postgres_url()).arg("schema-plan").output().expect("the server binary starts");
    assert_eq!(plan.status.code(), Some(0), "{}", String::from_utf8_lossy(&plan.stderr));
    deployment.api(r#"{"GET /x": }"#);
    deployment.meta(META_EMPTY);
    let (code, _, error) = run(&["format"]);
    assert!(code == Some(1) && error.starts_with(&format!("{INTRODUCED}electron: api.json: not a valid JSON object: ")) && !error.contains("meta.json"), "{error}");
    assert_eq!(read("meta.json"), META_EMPTY);
    let (code, _, error) = run(&["format", "--fix"]);
    assert!(code == Some(1) && error.contains("'--fix' is not a word of 'format'"), "{error}");
}

// An earlier-version project route without `access` stops the start, saying what to write; other
// files in the folder are not read.
#[test]
fn a_project_route_without_access_stops_the_start_saying_what_to_write() {
    let deployment = Deployment::new("access_missing");
    deployment.schema(SCHEMA_EMPTY);
    let mut api: Value = serde_json::from_str(&api_unlogged()).unwrap();
    api["GET /count"] = json!({"id": 1000, "is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": null, "is_log": false, "cache": null, "sql": "count", "code": null, "input": {}, "is_one_row": true});
    deployment.api(&api.to_string());
    std::fs::create_dir_all(deployment.folder.join("sql")).unwrap();
    std::fs::write(deployment.folder.join("sql").join("count.sql"), "SELECT count(*) FROM test").unwrap();
    std::fs::write(deployment.folder.join("notes.json"), "{}").unwrap();
    let (code, message) = deployment.stops(&postgres_url());
    assert_eq!((code, message.as_str()), (Some(1), "electron: 'api.json': 'GET /count': missing field `access`: write \"access\": null (a route of the project's own reaches tables through its statement or code; see 'electron guide access')\n"));
    api["GET /count"]["access"] = Value::Null;
    deployment.api(&api.to_string());
    deployment.starts(8099);
}

// `electron test` runs tests.json on a database it makes beside the settings' one and always drops;
// the settings' database is never touched.
#[test]
fn electron_test_runs_tests_json_on_a_database_of_its_own() {
    let deployment = Deployment::new("runner");
    deployment.schema(r#"{"extension": [], "table": {"runner_note": {"column": [{"name": "id", "datatype": "bigint", "is_not_null": true, "default": null, "identity": "always", "old_name": null}, {"name": "name", "datatype": "text", "is_not_null": true, "default": null, "identity": null, "old_name": null}], "primary_key": ["id"], "unique": [], "index": [], "check": [], "parent": [], "is_update_disabled": false, "is_delete_disabled": false}}, "extend": {}, "sql": {}}"#);
    deployment.access(r#"{"POST /public/object-create/{table}": {"runner_note": {"blocked_column": []}}}"#);
    let settings = postgres_url_apart("tests");
    let tests = |text: &str| std::fs::write(deployment.folder.join("tests.json"), text).unwrap();
    let run = |words: &[&str]| {
        let output = deployment.command(&settings).arg("test").args(words).output().expect("the server binary starts");
        (output.status.code(), String::from_utf8_lossy(&output.stdout).to_string(), String::from_utf8_lossy(&output.stderr).to_string())
    };
    // test databases left on the server (none after each run), and tables in the settings' database (none)
    let left = || sql("SELECT count(*) FROM pg_database WHERE datname LIKE 'electron_test_electron_agent_tests_%'");
    let touched = || sql_try_on(&settings, "SELECT count(*) FROM pg_tables WHERE tablename IN ('users', 'runner_note')").unwrap();
    tests(r#"{
      "user": {"ravi": {"role": 2, "permissions": []}, "mira": {"role": 3, "permissions": ["PUT /admin/user-update"]}},
      "test": {
        "a user is changed by who may": [
          {"as": "ravi", "call": "GET /my/profile", "query": {}, "body": null, "status": 200, "answer": {"message": {"username": "ravi", "role": 2}}, "keep": {"ravi_id": "message.id"}},
          {"as": "mira", "call": "PUT /admin/user-update", "query": {}, "body": {"id": "{ravi_id}", "name": "Ravi {ravi_id}"}, "status": 200, "answer": {"message": {"id": "{ravi_id}", "name": "Ravi {ravi_id}"}}, "keep": {}},
          {"as": "ravi", "call": "PUT /admin/user-update", "query": {}, "body": {"id": "{ravi_id}", "name": "x"}, "status": 403, "answer": {"status": 0, "message": "permission missing"}, "keep": {}},
          {"as": "admin", "call": "PUT /admin/user-update", "query": {}, "body": {"id": "{ravi_id}", "name": "Ravi"}, "status": 200, "answer": null, "keep": {}}
        ],
        "anyone writes a note": [
          {"as": null, "call": "POST /public/object-create/runner_note", "query": {}, "body": {"name": "a"}, "status": 200, "answer": {"message": {"id": 1}}, "keep": {"note_id": "message.id"}},
          {"as": null, "call": "POST /public/object-create/runner_note", "query": {}, "body": {"name": "b"}, "status": 200, "answer": {"message": {"id": 2}}, "keep": {}}
        ],
        "a token is needed": [
          {"as": null, "call": "GET /my/profile", "query": {}, "body": null, "status": 200, "answer": null, "keep": {}}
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
    tests(&text.replace(r#""status": 200, "answer": null, "keep": {}}
        ]
      }"#, r#""status": 401, "answer": {"message": "token missing"}, "keep": {}}
        ]
      }"#));
    assert_eq!(run(&[]), (Some(0), "tests: 3 passed, 0 failed\n".to_string(), INTRODUCED.to_string()));
    // a wrong file runs nothing, every problem named: exit 2
    tests(r#"{"user": {"ravi": {"role": 2, "permissions": []}}, "test": {"t": [{"as": "nobody", "call": "GET /nothing", "query": {}, "body": null, "status": 200, "answer": null, "keep": {}, "more": 1}]}}"#);
    let (code, out, error) = run(&[]);
    assert_eq!((code, out.as_str(), error), (Some(2), "", format!("{INTRODUCED}electron: 'tests.json': 't': step 1: unknown key 'more'\n")));
    tests(r#"{"user": {"ravi": {"role": 2, "permissions": []}}, "test": {"t": [{"as": "nobody", "call": "GET /nothing", "query": {}, "body": null, "status": 200, "answer": {"id": "{x}"}, "keep": {}}]}}"#);
    let (code, out, _) = run(&["--json"]);
    let problem = |message: &str| json!({"file": "tests.json", "key": "t", "message": format!("step 1: {message}"), "topic": "test"});
    assert_eq!((code, serde_json::from_str::<Value>(&out).unwrap()), (Some(2), json!({"ok": false, "problems": [problem("'as' must be null, \"admin\" or a user of 'user', got \"nobody\""), problem("'call' GET /nothing is no route of api.json (Electron's or the project's)"), problem("{x} is used and no earlier step keeps 'x'")]})));
    // never on a hosted server (it makes and drops databases there): nothing tried
    tests(&text);
    let hosted = deployment.command("postgres://someone:secret@db.example.com:5432/shop?sslmode=require").arg("test").output().expect("the server binary starts");
    assert_eq!((hosted.status.code(), String::from_utf8_lossy(&hosted.stdout).as_ref(), String::from_utf8_lossy(&hosted.stderr).to_string()), (Some(2), "", format!("{INTRODUCED}electron: 'config_postgres_url' names the host 'db.example.com': electron test makes and drops databases on its server, so it runs only on a local Postgres (localhost, 127.0.0.1, ::1, or a unix socket), never a hosted one: point .env at a local server (see 'electron guide test')\n")));
    std::fs::remove_file(deployment.folder.join("tests.json")).unwrap();
    let (code, _, error) = run(&[]);
    assert!(code == Some(2) && error.starts_with(&format!("{INTRODUCED}electron: 'tests.json' cannot be read: ")), "{error}");
    assert_eq!((left(), touched()), (vec!["0".to_string()], vec!["0".to_string()]));
}

// `electron new` makes a files-only project in a new folder: starts at once, tests pass, in layout,
// nothing secret printed; a non-empty folder is refused.
#[test]
fn electron_new_makes_a_project_that_starts_at_once() {
    const PORT: u16 = 8097;
    let place = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("new");
    let _ = std::fs::remove_dir_all(&place);
    std::fs::create_dir_all(&place).unwrap();
    let run = |folder: &std::path::Path, words: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_electron")).current_dir(folder).env_clear().args(words).output().expect("the server binary starts");
        (output.status.code(), String::from_utf8_lossy(&output.stdout).to_string(), String::from_utf8_lossy(&output.stderr).to_string())
    };
    let files = ".env, settings.json, schema.json, meta.json, api.json, tests.json, AGENTS.md, .gitignore, Dockerfile";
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
    let mut server = spawn(Command::new(env!("CARGO_BIN_EXE_electron")).current_dir(&folder).env_clear(), PORT);
    wait_until_listening(PORT, &mut server);
    assert_eq!(request(PORT, "GET", "/health"), (200, r#"{"status":1,"message":"ok"}"#.to_string()));
    assert_eq!(request(PORT, "GET", "/").0, 200);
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

// `parent` in schema.json: the column holds the parent's key, an unknown key is refused, and the row
// is removed with its parent.
#[test]
fn a_row_goes_with_its_parent() {
    const PORT: u16 = 8084;
    const POST: &str = "electron_test_parent_post";
    const NOTE: &str = "electron_test_parent_note";
    let tie = format!("{NOTE}_post_id_parent");
    sql(&format!("DROP TABLE IF EXISTS {NOTE}, {POST}"));
    let key = json!({"name": "id", "datatype": "bigint", "is_not_null": true, "default": null, "identity": "always", "old_name": null});
    let mut post = table(vec![key.clone(), column("title", "text", true, None)]);
    post["primary_key"] = json!(["id"]);
    let mut note = table(vec![key, column("post_id", "bigint", true, None), column("text", "text", true, None)]);
    note["primary_key"] = json!(["id"]);
    note["parent"] = json!([{"column": "post_id", "table": POST}]);
    let deployment = Deployment::new("parent");
    // access goes after the schema, which resets it
    let reach = || {
        let both = json!({POST: {"blocked_column": []}, NOTE: {"blocked_column": []}});
        deployment.access(&json!({"POST /admin/object-create/{table}": both, "DELETE /admin/object-delete/{table}": both}).to_string());
    };
    // deleting a parent looks children up by the column: no index on it stops startup
    deployment.schema(&schema(json!({POST: post, NOTE: note})).to_string());
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains(&format!("table '{NOTE}' parent column 'post_id' needs a btree index that starts with it")), "got: {message}");
    note["index"] = json!([{"method": "btree", "on": "post_id, id", "where": null}]);
    deployment.schema(&schema(json!({POST: post, NOTE: note})).to_string());
    reach();
    {
        let _server = deployment.serve(PORT);
        let admin = root_token(PORT);
        let create = |table: &str, row: Value| call(PORT, "POST", &format!("/admin/object-create/{table}"), Some(&admin), row);
        let made = create(POST, json!({"title": "one"}));
        let first = made.1["message"]["id"].as_i64().unwrap_or_else(|| panic!("the post's id: {made:?}"));
        let second = create(POST, json!({"title": "two"})).1["message"]["id"].as_i64().unwrap();
        for (parent, text) in [(first, "a"), (first, "b"), (second, "c")] {
            assert_eq!(create(NOTE, json!({"post_id": parent, "text": text})).0, 200);
        }
        // unknown parent refused, naming the tie
        assert_eq!(refused(PORT, "POST", &format!("/admin/object-create/{NOTE}"), Some(&admin), json!({"post_id": 999999999, "text": "x"})), (400, format!("no such parent row: {tie}")));
        // post removed with its notes; the other post keeps its own
        assert_eq!(call(PORT, "DELETE", &format!("/admin/object-delete/{POST}?id={first}"), Some(&admin), Value::Null).1["message"], json!({"deleted": 1}));
        assert_eq!(sql(&format!("SELECT string_agg(text, ',') FROM {NOTE}")), ["c"]);
    }
    // no longer written: the tie is dropped at next start; rows stay
    note["parent"] = json!([]);
    deployment.schema(&schema(json!({POST: post, NOTE: note})).to_string());
    reach();
    deployment.starts(PORT);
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
    let key = json!({"name": "id", "datatype": "bigint", "is_not_null": true, "default": null, "identity": "always", "old_name": null});
    let mut post = table(vec![key.clone(), column("title", "text", true, None)]);
    post["primary_key"] = json!(["id"]);
    // the schema also adds a column and an index, which a stopped start must not apply
    let mut note = table(vec![key, column("post_id", "bigint", true, None), column("text", "text", false, None)]);
    note["primary_key"] = json!(["id"]);
    note["index"] = json!([{"method": "btree", "on": "post_id, id", "where": null}]);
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

// A limit of settings.json: at its default not said; another, the server uses it and says so at start.
#[test]
fn a_limit_set_in_the_settings_is_what_the_server_runs_with() {
    const PORT: u16 = 8085;
    let mut deployment = Deployment::new("limit");
    deployment.schema(SCHEMA_EMPTY);
    let said = |deployment: &Deployment| {
        let run = deployment.command(&postgres_url()).arg("schema-plan").output().expect("the server binary starts");
        assert_eq!(run.status.code(), Some(0), "{}", String::from_utf8_lossy(&run.stderr));
        String::from_utf8_lossy(&run.stdout).lines().filter(|line| line.contains("; default ")).map(str::to_string).collect::<Vec<_>>()
    };
    assert_eq!(said(&deployment), Vec::<String>::new());
    // one set to its default is not said
    deployment.setting = vec![("limit.read_limit_default", json!(2)), ("limit.read_limit_max", json!(3)), ("retention_day.log_api", json!(30))];
    assert_eq!(said(&deployment), ["electron: limit.read_limit_default=2 (rows; default 100)", "electron: limit.read_limit_max=3 (rows; default 1000)"]);

    let _server = deployment.serve(PORT);
    let admin = root_token(PORT);
    let mark = format!("electron_test_limit_{}", std::process::id());
    for _ in 0..4 {
        sql(&format!("INSERT INTO test (title, code, slug, status, type, rating) VALUES ('{mark}', gen_random_uuid()::text, gen_random_uuid()::text, 1, 1, 1)"));
    }
    let marked = format!(r#"[["title","=","{mark}"]]"#);
    let read = |limit: Option<&str>| {
        let pairs: Vec<(&str, &str)> = [("filter", marked.as_str())].into_iter().chain(limit.map(|limit| ("limit", limit))).collect();
        call(PORT, "GET", &with_query("/admin/object-read/test", &pairs), Some(&admin), Value::Null)
    };
    // no limit: the set default, with a next-page cursor
    let (code, page) = read(None);
    assert!(code == 200 && page["message"]["rows"].as_array().is_some_and(|rows| rows.len() == 2) && page["message"]["after"].is_string(), "{page}");
    // the set max is allowed; one more is refused naming it
    assert_eq!(read(Some("3")).1["message"]["rows"].as_array().map(Vec::len), Some(3));
    assert_eq!(read(Some("4")), (400, json!({"status": 0, "message": "limit is a number from 1 to 3"})));
    // group takes the same limits; the API list shows the set default
    assert_eq!(refused(PORT, "GET", "/admin/object-group/test?group=status&limit=4", Some(&admin), Value::Null), (400, "limit is a number from 1 to 3".to_string()));
    let (_, list) = call(PORT, "GET", "/openapi.json", None, Value::Null);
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
    deployment.setting = vec![("limit.read_limit_max", json!(0)), ("retention_day.log_api", json!("forever")), ("limit.request_timeout_sec", json!(10)), ("schedule.job_run_cleanup", Value::Null)];
    deployment.secret = vec![("is_read_only", "true")];
    let (code, message) = deployment.stops(&postgres_url());
    assert_eq!(code, Some(1));
    for problem in [
        "electron: 'limit.read_limit_max' must be a whole number from 1 to 10000 (rows), got 0\n",
        "electron: 'retention_day.log_api' must be a whole number from 1 to 3650 (days), got \"forever\"\n",
        "electron: settings.json: unknown key 'limit.request_timeout_sec': limit holds read_limit_default,",
        "electron: settings.json: missing key 'schedule.job_run_cleanup'\n",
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
    assert!(deployment.stops(&postgres_url()).1.contains("electron: 'server.timezone' must be a time zone Postgres knows"));
    assert_eq!(sql("SELECT to_regclass('electron_test_setting_wrong')::text IS NULL"), ["t"]);
}

// Electron writes a read's JSON from Postgres's bytes. For every column datatype, with the hardest
// values, it must equal Postgres's own `row_to_json` (UTC): same values, same number digits.
#[test]
fn a_row_is_written_as_postgres_would_write_it() {
    const PORT: u16 = 8079;
    const TABLE: &str = "electron_test_types";
    let columns = [("t", "text"), ("s", "smallint"), ("i", "integer"), ("b", "bigint"), ("n", "numeric"), ("d", "double precision"), ("f", "boolean"), ("dt", "date"), ("ts", "timestamptz"), ("j", "jsonb"), ("u", "uuid"), ("ta", "text[]"), ("ia", "integer[]"), ("ba", "bigint[]")];
    let deployment = Deployment::new("types");
    let mut all = vec![column("id", "bigint", true, None)];
    all.extend(columns.iter().map(|(name, datatype)| column(name, datatype, false, None)));
    deployment.schema(&schema(json!({TABLE: table(all)})).to_string());
    let mut access: Value = serde_json::from_str(ACCESS_EMPTY).unwrap();
    access["GET /public/object-read/{table}"] = json!({TABLE: {"blocked_column": []}});
    deployment.access(&access.to_string());
    let mut api: Value = serde_json::from_str(&api_unlogged()).unwrap();
    api["GET /public/object-read/{table}"]["rate_limit"] = Value::Null;
    deployment.api(&api.to_string());
    let _server = deployment.serve(PORT);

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
    ];
    let names: Vec<&str> = columns.iter().map(|(name, _)| *name).collect();
    // a run that failed midway leaves its rows
    sql(&format!("DELETE FROM {TABLE}"));
    for (position, row) in rows.iter().enumerate() {
        sql(&format!("INSERT INTO {TABLE} (id, {}) VALUES ({}, {row})", names.join(", "), position + 1));
    }
    let by_postgres = sql(&format!("SET TimeZone = 'UTC'; SELECT row_to_json(x)::text FROM (SELECT id, {} FROM {TABLE} ORDER BY id) x", names.join(", ")));
    let numbers = sql(&format!("SELECT coalesce(n::text, 'null') FROM {TABLE} ORDER BY id"));
    let (code, text) = send(PORT, "GET", &with_query(&format!("/public/object-read/{TABLE}"), &[("order", "id")]), &[], "");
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

// server.root_page: `/` answers "ok" or a packed page; the API page lists them (x-page); other values stop startup.
#[test]
fn the_root_address_serves_the_page_named_in_the_settings() {
    const PORT: u16 = 8080;
    let mut deployment = Deployment::new("root_page");
    deployment.schema(SCHEMA_EMPTY);
    deployment.api(&api_unlogged());
    deployment.root_page = json!("nothing");
    assert!(deployment.stops(&postgres_url()).1.contains("'server.root_page' must be null or a page (api, pgweb, monitor); got 'nothing'"));
    deployment.root_page = json!("api");
    let _server = deployment.serve(PORT);
    let head = head_of(PORT, "/", &[]).to_lowercase();
    assert!(head.starts_with("http/1.1 200") && head.contains("content-type: text/html") && head.contains("content-security-policy"), "{head}");
    let (code, page) = request(PORT, "GET", "/");
    assert!(code == 200 && page == request(PORT, "GET", "/page/api").1 && page.contains("pagesMenu"));
    let (_, list) = call(PORT, "GET", "/openapi.json", None, Value::Null);
    assert_eq!(list["x-page"], json!(["api", "pgweb", "monitor"]));
}

// Project routes in SQL: an api.json entry that is not Electron's, its statement a file in `sql`.
// Checked by its entry like every route; takes what `input` names (path, query, body, or a file as
// body); knows the caller; answers the statement's rows.
#[test]
fn a_project_adds_its_own_routes() {
    const PORT: u16 = 8083;
    let mut deployment = Deployment::new("routes");
    deployment.schema(SCHEMA_EMPTY);
    // the deployer sets the largest file a route takes
    deployment.setting = vec![("limit.route_file_mb_max", json!(1))];
    let mark = format!("route_{}", std::process::id());
    let entry = |id: u32, is_token: bool, more: Value| {
        let mut entry = json!({"id": id, "is_active": true, "is_token": is_token, "role": null, "is_permission": false, "user_check_mode": if is_token { json!("token") } else { Value::Null }, "rate_limit": null, "is_log": false, "cache": null, "code": null, "access": null});
        entry.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        entry
    };
    let taken = |datatype: &str, is_required: bool, place: &str| json!({"datatype": datatype, "is_required": is_required, "in": place});
    let mut api: Value = serde_json::from_str(&api_unlogged()).unwrap();
    api["GET /test/count"] = entry(1000, true, json!({"sql": "test_count", "input": {"code": taken("text", false, "query"), "type": taken("smallint", false, "query")}, "is_one_row": true}));
    api["POST /test/add"] = entry(1001, true, json!({"sql": "test_add", "input": {"title": taken("text", true, "body"), "code": taken("text", true, "body"), "tags": taken("text[]", false, "body"), "tags_int": taken("integer[]", false, "body"), "metadata": taken("jsonb", false, "body")}, "is_one_row": true}));
    api["GET /test/list"] = entry(1002, false, json!({"sql": "test_list", "input": {"code": taken("text", false, "query")}, "is_one_row": false}));
    // a path value, a query-string list, a file body
    api["PUT /test/{id}/title"] = entry(1004, true, json!({"sql": "test_title", "input": {"id": taken("bigint", true, "path"), "title": taken("text", true, "body"), "suffix": taken("text", false, "query")}, "is_one_row": true}));
    api["GET /test/tagged/{code}"] = entry(1005, false, json!({"sql": "test_tagged", "input": {"code": taken("text", true, "path"), "tags": taken("text[]", true, "query")}, "is_one_row": false}));
    api["POST /test/{code}/file"] = entry(1006, true, json!({"sql": "test_file", "input": {"code": taken("text", true, "path"), "title": taken("text", false, "query"), "file": taken("file", true, "body")}, "is_one_row": true}));
    // a statement refusing in its own words, and one echoing what it was sent
    api["GET /test/refuse/{code}"] = entry(1010, false, json!({"sql": "test_refuse", "input": {"code": taken("integer", true, "path"), "message": taken("text", false, "query")}, "is_one_row": false}));
    api["POST /test/echo"] = entry(1011, false, json!({"sql": "test_echo", "input": {"amount": taken("numeric", false, "body"), "rate": taken("numeric", false, "query"), "detail": taken("jsonb", false, "body"), "day": taken("date", false, "body"), "flag": taken("boolean", false, "query"), "count": taken("bigint", false, "body")}, "is_one_row": true}));
    deployment.api(&api.to_string());
    let write = |name: &str, text: &str| {
        std::fs::create_dir_all(deployment.folder.join("sql")).unwrap();
        std::fs::write(deployment.folder.join("sql").join(name), text).unwrap();
    };
    // no row has this code: a statement's refusal is decided once, whatever its rows
    write("test_refuse.sql", "SELECT title FROM test WHERE code = 'electron-test-no-row-has-this'\n  AND (SELECT CASE WHEN :code = 0 THEN true ELSE electron_refuse(:code, :message) END)");
    write("test_echo.sql", "SELECT :amount AS amount, :rate AS rate, :detail AS detail, :day AS day, :flag AS flag, :count AS count");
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
    assert!(message.contains("'GET /test/list': 'sql/test_list.sql' uses :caller or :role, which only a token gives: is_token must be true"), "got: {message}");
    write("test_list.sql", "SELECT title -- the titles of a code\nFROM test WHERE code = :code ORDER BY id");
    let mut taken_path = api.clone();
    taken_path["GET /my/object-read/test"] = entry(1003, true, json!({"sql": "test_list", "input": {"code": taken("text", false, "query")}, "is_one_row": false}));
    // also refused: one path written two ways (value named differently), an old-style input (no `in`),
    // and an `in` other than its route gives
    taken_path["GET /test/{key}/title"] = entry(1007, false, json!({"sql": "test_list", "input": {"key": taken("text", true, "path"), "code": {"datatype": "text", "is_required": false}}, "is_one_row": false}));
    taken_path["DELETE /test/{key}/title"] = entry(1008, false, json!({"sql": "test_list", "input": {"key": taken("text", true, "path"), "code": taken("text", false, "query")}, "is_one_row": false}));
    taken_path["DELETE /test/placed/{key}"] = entry(1009, false, json!({"sql": "test_list", "input": {"key": taken("text", true, "query"), "code": taken("text", false, "body")}, "is_one_row": false}));
    deployment.api(&taken_path.to_string());
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains("'GET /my/object-read/test': Electron's route 'GET /my/object-read/{table}' answers this path"), "got: {message}");
    assert!(message.contains("'GET /test/{key}/title': input 'code' must be a name in lowercase letters, digits and _ (not caller or role, which Electron gives) with {\"datatype\": one of the datatypes of schema.json or \"file\", \"is_required\": true or false, \"in\": \"path\", \"query\" or \"body\"}"), "got: {message}");
    assert!(message.contains("'DELETE /test/placed/{key}': input 'key' is the path's '{key}', so its 'in' must be \"path\"") && message.contains("'DELETE /test/placed/{key}': input 'code' is in the body, and only a POST or PUT route reads one"), "got: {message}");
    assert!(message.contains("'DELETE /test/{key}/title': its path is the path of 'PUT /test/{id}/title' with its values named differently"), "got: {message}");
    deployment.api(&api.to_string());
    write("test_count.sql", "SELECT count(*) AS total, :caller AS caller, :role AS role FROM test WHERE code = :code AND (:type IS NULL OR type = :type)");
    // an `.sql` file no route names stops the start, named; non-`.sql` files are ignored
    write("old.sql", "SELECT 1");
    write("notes.txt", "not a statement");
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains("electron: 'sql/old.sql' is used by no route: remove it, or name it in a route's 'sql' in api.json") && !message.contains("notes.txt"), "got: {message}");
    std::fs::remove_file(deployment.folder.join("sql").join("old.sql")).unwrap();

    let _server = deployment.serve(PORT);
    let username = format!("electron_test_route_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let (_, pair) = call(PORT, "POST", "/signup", None, json!({"username": username, "password": "password-1", "role": 2}));
    let token = pair["message"]["access_token"].as_str().expect("a token").to_string();
    let id = call(PORT, "GET", "/my/profile", Some(&token), Value::Null).1["message"]["id"].clone();

    // a write answers its row; :caller is the token's user
    let (code, added) = call(PORT, "POST", "/test/add", Some(&token), json!({"title": "one", "code": mark}));
    assert!(code == 200 && added["message"]["title"] == "one" && added["message"]["created_by_id"] == id, "{added}");
    // lists and JSON in a body reach the statement as such
    let (code, added) = call(PORT, "POST", "/test/add", Some(&token), json!({"title": "two", "code": mark, "tags": ["a", "b c", "say \"hi\", {x}"], "tags_int": [3, 4], "metadata": {"deep": ["x", 1]}}));
    assert_eq!((code, &added["message"]["tags"], &added["message"]["tags_int"], &added["message"]["metadata"]), (200, &json!(["a", "b c", "say \"hi\", {x}"]), &json!([3, 4]), &json!({"deep": ["x", 1]})), "{added}");
    let two = added["message"]["id"].as_i64().expect("the new row's id");
    assert_eq!(refused(PORT, "POST", "/test/add", Some(&token), json!({"title": "three", "code": mark, "tags": "a"})), (400, "'tags' must be a list".to_string()));
    assert_eq!(refused(PORT, "POST", "/test/add", Some(&token), json!({"title": "three", "code": mark, "tags": ["a", 1], "tags_int": [1, 3_000_000_000_i64]})), (400, "'tags' must be a list (text[]); 'tags_int' must be a list (integer[])".to_string()));
    // a read takes query-string values; unsent is null
    let (code, counted) = call(PORT, "GET", &format!("/test/count?code={mark}"), Some(&token), Value::Null);
    assert_eq!((code, counted["message"].clone()), (200, json!({"total": 2, "caller": id, "role": 2})));
    assert_eq!(call(PORT, "GET", &format!("/test/count?code={mark}&type=3"), Some(&token), Value::Null).1["message"]["total"], 0);
    assert_eq!(call(PORT, "GET", &format!("/test/list?code={mark}"), None, Value::Null).1["message"], json!([{"title": "one"}, {"title": "two"}]));
    assert_eq!(call(PORT, "GET", "/test/list?code=nothing-has-this", None, Value::Null).1["message"], json!([]));

    // path values from the path, others from where `input` says: a PUT takes query values beside body
    // ones, each only in its place
    assert_eq!(call(PORT, "PUT", &format!("/test/{two}/title?suffix=!"), Some(&token), json!({"title": "second"})).1["message"]["title"], "second!");
    assert_eq!(refused(PORT, "PUT", &format!("/test/{two}/title?title=x"), Some(&token), json!({"suffix": "!"})), (400, "'title' is not accepted; 'suffix' is not accepted; 'title' is required".to_string()));
    assert_eq!(call(PORT, "PUT", &format!("/test/{two}/title"), Some(&token), json!({"title": "second"})), (200, json!({"status": 1, "message": {"id": two, "title": "second"}})));
    assert_eq!(refused(PORT, "PUT", "/test/abc/title", Some(&token), json!({"title": "second"})), (400, "'id' must be a whole number".to_string()));
    assert_eq!(refused(PORT, "PUT", &format!("/test/{two}/title"), Some(&token), json!({"title": "x", "id": 5})), (400, "'id' is not accepted".to_string()));
    // a query-string list is a JSON list
    assert_eq!(call(PORT, "GET", &with_query(&format!("/test/tagged/{mark}"), &[("tags", r#"["b c","none"]"#)]), None, Value::Null).1["message"], json!([{"title": "second"}]));
    assert_eq!(refused(PORT, "GET", &with_query(&format!("/test/tagged/{mark}"), &[("tags", "{a}")]), None, Value::Null), (400, "'tags' must be a list".to_string()));
    // missing required values refused, each named
    assert_eq!(refused(PORT, "POST", "/test/add", Some(&token), json!({"code": null})), (400, "'title' is required; 'code' is required".to_string()));
    assert_eq!(refused(PORT, "GET", &format!("/test/tagged/{mark}"), None, Value::Null), (400, "'tags' is required".to_string()));
    // input read as Electron's routes read theirs, same words, all problems at once: unknown key, sent
    // twice, blank text, \u0000
    assert_eq!(refused(PORT, "POST", "/test/add", Some(&token), json!({"title": "  ", "other": 1})), (400, "'other' is not accepted; 'title' cannot be empty or only spaces; 'code' is required".to_string()));
    assert_eq!(refused(PORT, "POST", "/test/add", Some(&token), json!({"title": "a\u{0}", "code": mark})), (400, "the body has a character that cannot be stored (\\u0000)".to_string()));
    assert_eq!(refused(PORT, "POST", "/test/add", Some(&token), json!(["title"])), (400, "the body must be a JSON object".to_string()));
    assert_eq!(refused(PORT, "GET", &format!("/test/count?code={mark}&code=b&other=1"), Some(&token), Value::Null), (400, "'code' is sent twice; 'other' is not accepted".to_string()));

    // a file is the raw body whatever its type; other values go in the query string
    let bearer = format!("Bearer {token}");
    let upload = |path: &str, body: &str| {
        let (code, text) = send(PORT, "POST", path, &[("Content-Type", "text/plain"), ("Authorization", &bearer)], body);
        (code, serde_json::from_str::<Value>(&text).expect("a JSON answer")["message"].clone())
    };
    assert_eq!(upload(&format!("/test/{mark}/file?title=notes"), "line one\nline two"), (200, json!({"title": "notes", "description": "line one\nline two", "bytes": 17})));
    assert_eq!(upload(&format!("/test/{mark}/file"), "{\"title\": \"not read as JSON\"}").1["title"], "file");
    assert_eq!(upload(&format!("/test/{mark}/file"), ""), (400, json!("'file' is required")));
    assert_eq!(upload(&format!("/test/{mark}/file?other=1"), "x"), (400, json!("'other' is not accepted")));
    // over the constant refused; other routes keep the usual limit
    assert_eq!(upload(&format!("/test/{mark}/file"), &"x".repeat(1024 * 1024 + 1)), (413, json!("the body is larger than 1048576 bytes")));
    assert_eq!(upload(&format!("/test/{mark}/file"), &"x".repeat(1024 * 1024)).0, 200);

    // entry checks and input checks apply
    assert_eq!(call(PORT, "GET", &format!("/test/count?code={mark}"), None, Value::Null).0, 401);
    assert_eq!(refused(PORT, "GET", "/test/count?other=1", Some(&token), Value::Null), (400, "'other' is not accepted".to_string()));
    // each value checked against its datatype before the statement runs, in code routes' words: wrong
    // kind, and right kind but out of the datatype
    assert_eq!(refused(PORT, "GET", "/test/count?type=abc", Some(&token), Value::Null), (400, "'type' must be a whole number".to_string()));
    assert_eq!(refused(PORT, "GET", "/test/count?type=40000", Some(&token), Value::Null), (400, "'type' must be a whole number (smallint)".to_string()));
    assert_eq!(refused(PORT, "POST", "/test/echo?flag=yes", None, json!({"amount": "1.5", "count": 1.5, "day": 20260131})), (400, "'amount' must be a number; 'day' must be text; 'flag' must be true or false; 'count' must be a whole number".to_string()));
    // a date is text; Postgres reads it, its words
    let (code, message) = refused(PORT, "POST", "/test/echo", None, json!({"day": "tomorrow week"}));
    assert!(code == 400 && message.contains("date"), "{message}");
    // what reaches Postgres is what the caller wrote: every digit, in body and query, and JSON as sent
    const LONG: &str = "12345678901234567890.123456789012345678901234567890";
    let (code, echoed) = send(PORT, "POST", &format!("/test/echo?rate={LONG}&flag=true"), &[("Content-Type", "application/json")], &format!(r#"{{"amount": {LONG}, "count": 9007199254740993, "day": "2026-01-31", "detail": {{"price": 1.10, "long": {LONG}}}}}"#));
    assert!(code == 200 && echoed.contains(&format!(r#""amount":{LONG},"rate":{LONG},"#)) && echoed.contains(r#""day":"2026-01-31","flag":true,"count":9007199254740993"#) && echoed.contains("1.10") && echoed.matches(LONG).count() == 3, "{echoed}");

    // `electron_refuse` picks a status and words: each of the four allowed statuses, rows or not; none
    // answers the rows
    assert_eq!(call(PORT, "GET", "/test/refuse/0", None, Value::Null), (200, json!({"status": 1, "message": []})));
    for (status, words) in [(400, "the dates are the wrong way round"), (403, "only its owner closes a task"), (404, "task not found"), (409, "50% of 'it' is taken; try $1 :other")] {
        assert_eq!(refused(PORT, "GET", &with_query(&format!("/test/refuse/{status}"), &[("message", words)]), None, Value::Null), (status, words.to_string()));
    }
    // any other status is the statement's bug, never its answer: 500, words withheld
    for (path, message) in [("/test/refuse/500", Some("forged")), ("/test/refuse/503", Some("forged")), ("/test/refuse/200", Some("forged")), ("/test/refuse/401", Some("forged")), ("/test/refuse/404", None)] {
        let pairs: Vec<(&str, &str)> = message.iter().map(|message| ("message", *message)).collect();
        assert_eq!(refused(PORT, "GET", &with_query(path, &pairs), None, Value::Null), (500, "something went wrong".to_string()), "{path}");
    }
    // listed with its inputs: place and required
    let (_, list) = call(PORT, "GET", "/openapi.json", None, Value::Null);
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
    const PORT: u16 = 8082;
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
    // /info's meta is the project's to extend: labels and any key of its own
    deployment.meta(r#"{"label": {"test": {"type": {"1": "Bug"}}}, "country": ["India", "Japan"], "limit": {"title": 100}}"#);
    // a folder problem stops startup, named; the root page must exist
    write("api.html", "");
    assert!(deployment.stops(&postgres_url()).1.contains("'static/api.html': page 'api' is Electron's own, choose another name"));
    std::fs::remove_file(deployment.folder.join("static/api.html")).unwrap();
    deployment.root_page = json!("nothing");
    assert!(deployment.stops(&postgres_url()).1.contains("'server.root_page' must be null or a page (api, pgweb, monitor, hello, panel); got 'nothing'"));

    deployment.root_page = json!("panel");
    let _server = deployment.serve(PORT);
    let index = request(PORT, "GET", "/page/panel");
    assert_eq!(index, (200, r#"<script src="/static/panel/js/app.js"></script>"#.to_string()));
    assert_eq!(request(PORT, "GET", "/"), index);
    assert_eq!(request(PORT, "GET", "/page/hello"), (200, "<p>hello</p>".to_string()));
    let said = call(PORT, "GET", "/info", None, Value::Null).1["message"].clone();
    let meta = &said["meta"];
    assert!(meta["country"] == json!(["India", "Japan"]) && meta["limit"]["title"] == 100 && meta["label"]["test"]["type"]["1"] == "Bug" && meta["label"]["users"]["role"]["1"] == "Admin" && said["version"].is_string(), "{said}");
    assert_eq!(request(PORT, "GET", "/static/panel/js/app.js"), (200, "let panel = 1;".to_string()));
    // any static file, page or not, under its path; Electron's pages too
    assert_eq!(request(PORT, "GET", "/static/data/city.csv"), (200, "id,name\n1,Pune\n".to_string()));
    assert_eq!(request(PORT, "GET", "/static/hello.html"), (200, "<p>hello</p>".to_string()));
    assert_eq!(request(PORT, "GET", "/static/panel/index.html"), index);
    assert_eq!(request(PORT, "GET", "/static/api.html"), request(PORT, "GET", "/page/api"));
    // content types by file; a page sends CSP and etag
    let head = |path: &str| head_of(PORT, path, &[]).to_lowercase();
    assert!(head("/static/panel/js/app.js").contains("content-type: text/javascript") && head("/static/panel/css/panel.css").contains("content-type: text/css") && head("/static/data/city.csv").contains("content-type: text/csv"));
    assert!(head("/page/panel").contains("content-security-policy") && head("/page/panel").contains("etag"));
    // missing, and outside the folder
    assert_eq!(request(PORT, "GET", "/static/panel/js/none.js").0, 404);
    assert_eq!(request(PORT, "GET", "/static/../schema.json").0, 404);
    assert_eq!(request(PORT, "GET", "/page/js").0, 404);
    let (_, list) = call(PORT, "GET", "/openapi.json", None, Value::Null);
    assert_eq!(list["x-page"], json!(["api", "pgweb", "monitor", "hello", "panel"]));
    assert_eq!(list["paths"]["/page/{name}"]["get"]["parameters"][0]["schema"]["enum"], json!(["api", "pgweb", "monitor", "hello", "panel"]));
}

// `mode=buffer`: only where the route's table entry has `buffer_rows`. Answers "buffered" at once;
// a worker writes rows together when that many wait or every few seconds, each with its creator; a
// row the table refuses is dropped alone; on stop, waiting rows are written first.
#[test]
fn rows_are_written_later_where_its_access_buffers_the_table() {
    const PORT: u16 = 8081;
    let deployment = Deployment::new("buffer");
    deployment.schema(SCHEMA_EMPTY);
    let mut access: Value = access_whole();
    // shipped: `test` buffered on every create route
    for route in ["POST /public/object-create/{table}", "POST /my/object-create/{table}", "POST /admin/object-create/{table}"] {
        assert_eq!(access[route]["test"]["buffer_rows"], json!(100), "{route}");
    }
    access["POST /my/object-create/{table}"] = json!({"test": {"blocked_column": [], "buffer_rows": 3}});
    access["POST /public/object-create/{table}"] = json!({"test": {"blocked_column": []}});
    deployment.access(&access.to_string());
    let mut api: Value = serde_json::from_str(&api_unlogged()).unwrap();
    api["POST /my/object-create/{table}"]["rate_limit"] = Value::Null;
    deployment.api(&api.to_string());
    // refused on another route, or out of range
    for (route, rule, problem) in [
        ("PUT /my/object-update/{table}", json!({"test": {"blocked_column": [], "owner_column": ["created_by_id"], "buffer_rows": 3}}), "buffer_rows is only for a table under an object create route"),
        ("POST /my/object-create/{table}", json!({"test": {"blocked_column": [], "buffer_rows": 0}}), "buffer_rows is a number from 1 to 10000"),
    ] {
        let mut wrong = access.clone();
        wrong[route] = rule;
        let other = Deployment::new("buffer_wrong");
        other.schema(SCHEMA_EMPTY);
        other.api(&api.to_string());
        other.access(&wrong.to_string());
        assert!(other.stops(&postgres_url()).1.contains(problem), "{problem}");
    }
    let mut server = deployment.serve(PORT);
    let mark = format!("electron_test_buffer_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let (code, pair) = call(PORT, "POST", "/signup", None, json!({"username": mark, "password": "password-1", "role": 2}));
    assert_eq!(code, 200, "{pair}");
    let token = pair["message"]["access_token"].as_str().unwrap().to_string();
    let user_id = call(PORT, "GET", "/my/profile", Some(&token), Value::Null).1["message"]["id"].as_i64().unwrap();
    let written = || sql(&format!("SELECT count(*) FROM test WHERE title = '{mark}'"))[0].parse::<i64>().unwrap();
    let until = |rows: i64, sec: u64| {
        let start = std::time::Instant::now();
        while written() < rows && start.elapsed() < std::time::Duration::from_secs(sec) {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        written()
    };

    // rows checked on arrival; problems told to the caller
    assert_eq!(refused(PORT, "POST", "/my/object-create/test?mode=later", Some(&token), json!({"title": mark})), (400, "'mode' is now or buffer".to_string()));
    assert_eq!(refused(PORT, "POST", "/my/object-create/test?mode=buffer", Some(&token), json!({"title": mark, "nothing": 1})).0, 400);
    assert_eq!(refused(PORT, "POST", "/public/object-create/test?mode=buffer", None, json!({"title": mark})), (400, "table 'test' is not written later here: the route's access has no buffer_rows".to_string()));
    // a NOT NULL column without default (`title`), missing or null, is refused on arrival with the
    // immediate create's words: nothing is "buffered" then dropped
    let at_once = refused(PORT, "POST", "/my/object-create/test", Some(&token), json!({"description": mark}));
    assert_eq!(at_once, (400, "'title' cannot be null".to_string()));
    assert_eq!(refused(PORT, "POST", "/my/object-create/test?mode=buffer", Some(&token), json!({"description": mark})), at_once);
    assert_eq!(refused(PORT, "POST", "/my/object-create/test?mode=buffer", Some(&token), json!({"title": null, "description": mark})), at_once);
    assert_eq!(refused(PORT, "POST", "/my/object-create/test?mode=buffer", Some(&token), json!({"obj_list": [{"title": mark, "description": "a"}, {"title": null, "description": "b"}]})), at_once);
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert_eq!(written(), 0);

    // the third row reaches buffer_rows: written together at once, each with its creator; the one the
    // table refuses (rating out of range) alone is dropped
    assert_eq!(call(PORT, "POST", "/my/object-create/test?mode=buffer", Some(&token), json!({"title": mark, "rating": 4})), (200, json!({"status": 1, "message": "buffered"})));
    assert_eq!(call(PORT, "POST", "/my/object-create/test?mode=buffer", Some(&token), json!({"title": mark, "rating": 99})).0, 200);
    assert_eq!(call(PORT, "POST", "/my/object-create/test?mode=buffer", Some(&token), json!({"title": mark, "rating": 5})).0, 200);
    assert_eq!(until(2, 3), 2);
    assert_eq!(sql(&format!("SELECT string_agg(rating::text || ' by ' || created_by_id, ', ' ORDER BY rating) FROM test WHERE title = '{mark}'")), [format!("4 by {user_id}, 5 by {user_id}")]);
    // without `mode`, a create answers its row
    assert_eq!(call(PORT, "POST", "/my/object-create/test", Some(&token), json!({"title": mark})).1["message"]["title"], json!(mark));

    // SIGTERM with rows waiting (several in one body): written before exit
    assert_eq!(call(PORT, "POST", "/my/object-create/test?mode=buffer", Some(&token), json!({"obj_list": [{"title": mark}, {"title": mark}]})).1["message"], json!("buffered"));
    let before = written();
    assert!(Command::new("kill").args(["-TERM", &server.0.id().to_string()]).status().unwrap().success());
    assert!(server.0.wait().unwrap().success());
    assert_eq!((before <= 5, written()), (true, 5));

    sql(&format!("DELETE FROM test WHERE title = '{mark}'"));
    sql(&format!("BEGIN; ALTER TABLE users DISABLE TRIGGER electron_delete_disabled; DELETE FROM users WHERE id = {user_id}; ALTER TABLE users ENABLE TRIGGER electron_delete_disabled; COMMIT"));
}

// `example/`: a project with code, built as its builder would and run as a deployment. The only user
// of the library's public surface here, so a break in it fails here. Its code routes are reached only
// through their entries: the middleware checks each request first.
#[test]
fn the_example_project_runs_its_routes_in_code_and_its_job() {
    const PORT: u16 = 8086;
    const SOURCE: &str = "test-suite-source";
    // its lock file is Electron's plus itself, so its build reuses compiled dependencies: nothing
    // fetched or compiled twice
    let own_lock = include_str!("../example/Cargo.lock").split("\n[[package]]\n").filter(|package| !package.starts_with("name = \"example\"\n")).collect::<Vec<_>>().join("\n[[package]]\n");
    assert!(own_lock == include_str!("../Cargo.lock"), "example/Cargo.lock differs from Cargo.lock in more than the example itself: copy Cargo.lock over it and build the example once");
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
    for file in ["schema.json", "api.json", "meta.json", "tests.json", "sql/note_title.sql"] {
        std::fs::create_dir_all(deployment.folder.join("sql")).unwrap();
        std::fs::copy(PathBuf::from("example").join(file), deployment.folder.join(file)).unwrap();
    }

    // its declared setting is required (in either file), each of its jobs scheduled, undeclared `app_*` refused; values never shown
    let message = deployment.stops(&postgres_url()).1;
    assert_eq!(message, "electron: settings.json: missing key 'schedule.note_count'\nelectron: missing key 'app.note_source': the program declares app_note_source; write it in settings.json, or as app_note_source in .env if it is a secret\n");
    deployment.setting = vec![("schedule.note_count", json!("off")), ("app.note_source", json!(SOURCE)), ("app.other", json!("1"))];
    deployment.secret = vec![("app_note_source", SOURCE)];
    let message = deployment.stops(&postgres_url()).1;
    assert_eq!(message, "electron: 'app_note_source' is written in both .env and settings.json (as 'app.note_source'): a secret goes in .env, any other setting in settings.json, once\nelectron: settings.json: unknown key 'app_other': a setting of the project's own is accepted only when its program declares it (.setting(\"app_other\")), and it declares app_note_source\n");
    deployment.setting = vec![("schedule.note_count", json!("off")), ("app.note_source", json!(SOURCE))];
    deployment.secret = Vec::new();
    let Output { stdout, stderr, .. } = deployment.command("postgres://localhost:1/nothing").output().unwrap();
    let said = format!("{}{}", String::from_utf8_lossy(&stdout), String::from_utf8_lossy(&stderr));
    assert!(said.contains("electron: app settings read (1): app_note_source\n") && !said.contains(SOURCE), "{said}");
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
    assert!(message.contains("electron: settings.json: unknown key 'app_note_source': a setting of the project's own is accepted only when its program declares it (.setting(\"app_note_source\")), and it declares none"), "got: {message}");
    assert!(message.contains("electron: settings.json: 'schedule.note_count' schedules no job of this program: its jobs are log_api_cleanup, job_run_cleanup"), "got: {message}");
    deployment.setting = Vec::new();
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains("'api.json': 'POST /note': code 'note_create' is not a route of this program: a project with routes in code is started by its own program"), "got: {message}");
    deployment.program = own;
    deployment.setting = vec![("schedule.note_count", json!("off")), ("app.note_source", json!(SOURCE))];

    // a job run by hand (POST /admin/job-run): answered at once, its job_run row says how it went
    let _server = deployment.serve(PORT);
    sql("DELETE FROM example_stat");
    let root = root_token(PORT);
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
    let (code, begun) = call(PORT, "POST", "/admin/job-run", Some(&root), json!({"job": "note_count"}));
    assert_eq!(code, 200, "{begun}");
    let id = begun["message"]["id"].as_i64().unwrap();
    let notes = sql("SELECT count(*) FROM example_note")[0].clone();
    assert_eq!(ran(id), format!("2 2 {notes} notes counted true"));
    assert_eq!(sql("SELECT value::text FROM example_stat WHERE name = 'note_count'"), std::slice::from_ref(&notes));
    // Electron's own job too; an unknown one is named
    let id = call(PORT, "POST", "/admin/job-run", Some(&root), json!({"job": "log_api_cleanup"})).1["message"]["id"].as_i64().unwrap();
    assert!(ran(id).starts_with("2 2 "), "log_api_cleanup failed");
    assert_eq!(refused(PORT, "POST", "/admin/job-run", Some(&root), json!({"job": "nothing"})), (400, "'nothing' is no job: log_api_cleanup, job_run_cleanup, note_count".to_string()));
    // one run at a time across servers: while another holds the job's advisory lock, none begins
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let other = runtime.block_on(async {
        let (client, connection) = tokio_postgres::connect(&postgres_url(), tokio_postgres::NoTls).await.expect("the test database answers");
        tokio::spawn(connection);
        assert!(client.query_one("SELECT pg_try_advisory_lock(7316102, hashtext('note_count'))", &[]).await.unwrap().get::<_, bool>(0));
        client
    });
    assert_eq!(refused(PORT, "POST", "/admin/job-run", Some(&root), json!({"job": "note_count"})), (409, "job 'note_count' is running: one run at a time".to_string()));
    drop(other);
    drop(runtime);
    // each job: its schedule as written and its last runs, newest first
    let (code, read) = call(PORT, "GET", "/admin/job-read", Some(&root), Value::Null);
    assert_eq!((code, &read["message"]["timezone"], &read["message"]["job"][2]["name"], &read["message"]["job"][2]["schedule"]), (200, &json!("UTC"), &json!("note_count"), &json!("off")), "{read}");
    let last = &read["message"]["job"][2]["run"][0];
    assert_eq!((&last["status"], &last["started_by"], &last["slot"], &last["message"]), (&json!(2), &json!(2), &Value::Null, &json!(format!("{notes} notes counted"))), "{read}");

    let mark = format!("electron_test_example_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let (code, pair) = call(PORT, "POST", "/signup", None, json!({"username": mark, "password": "password-1", "role": 2}));
    assert_eq!(code, 200, "{pair}");
    let token = pair["message"]["access_token"].as_str().unwrap().to_string();
    let user_id = call(PORT, "GET", "/my/profile", Some(&token), Value::Null).1["message"]["id"].as_i64().unwrap();

    // the middleware guards the code: no token, a role its entry doesn't name, and (below) a rate-limited
    // call never reach it
    assert_eq!(refused(PORT, "POST", "/note", None, json!({"title": mark})), (401, "token missing".to_string()));
    assert_eq!(refused(PORT, "POST", "/note", Some("not-a-token"), json!({"title": mark})).0, 401);
    assert_eq!(refused(PORT, "POST", "/note", Some(&root), json!({"title": mark})), (403, "role not allowed".to_string()));
    assert_eq!(sql(&format!("SELECT count(*) FROM example_note WHERE title = '{mark}'")), ["0"]);
    // a code route: inputs checked first; it reads the setting and writes a row
    let (code, made) = call(PORT, "POST", "/note", Some(&token), json!({"title": mark}));
    assert_eq!((code, &made["message"]["title"], &made["message"]["source"]), (200, &json!(mark), &json!(SOURCE)), "{made}");
    let note_id = made["message"]["id"].as_i64().expect("the new note's id");
    assert_eq!(sql(&format!("SELECT created_by_id || ' ' || source FROM example_note WHERE id = {note_id}")), [format!("{user_id} {SOURCE}")]);
    assert_eq!(refused(PORT, "POST", "/note", Some(&token), json!({})), (400, "'title' is required".to_string()));
    assert_eq!(refused(PORT, "POST", "/note", Some(&token), json!({"title": 5})), (400, "'title' must be text".to_string()));
    assert_eq!(refused(PORT, "POST", "/note", Some(&token), json!({"title": mark, "other": 1})), (400, "'other' is not accepted".to_string()));
    // Postgres refusals answered in Postgres's words
    let (code, message) = refused(PORT, "POST", "/note", Some(&token), json!({"title": "x".repeat(201)}));
    assert!(code == 400 && message.contains("example_note_title_length"), "{message}");
    // entry allows five a minute: the sixth refused before the code runs
    assert_eq!(refused(PORT, "POST", "/note", Some(&token), json!({"title": mark})).0, 429);
    assert_eq!(sql(&format!("SELECT count(*) FROM example_note WHERE title = '{mark}'")), ["1"]);

    // a SQL route with a path value and a required body value
    assert_eq!(call(PORT, "PUT", &format!("/note/{note_id}/title"), Some(&token), json!({"title": "renamed"})), (200, json!({"status": 1, "message": {"id": note_id, "title": "renamed", "source": SOURCE}})));
    assert_eq!(refused(PORT, "PUT", &format!("/note/{note_id}/title"), Some(&token), json!({})), (400, "'title' is required".to_string()));
    assert_eq!(refused(PORT, "PUT", &format!("/note/{note_id}/title"), None, json!({"title": "renamed"})).0, 401);
    // which rows a caller may change is the route's own logic; it refuses via `electron_refuse` with its
    // own status and words: another's note is 404, an unchanged title 409
    assert_eq!(refused(PORT, "PUT", &format!("/note/{note_id}/title"), Some(&root), json!({"title": "taken"})), (404, "note not found".to_string()));
    assert_eq!(refused(PORT, "PUT", "/note/999999999999/title", Some(&token), json!({"title": "none"})), (404, "note not found".to_string()));
    assert_eq!(refused(PORT, "PUT", &format!("/note/{note_id}/title"), Some(&token), json!({"title": "renamed"})), (409, "the note already has this title".to_string()));
    assert_eq!(refused(PORT, "PUT", "/note/abc/title", Some(&token), json!({"title": "renamed"})), (400, "'id' must be a whole number".to_string()));

    // open body (`*` in input): keys reach the function as sent, nulls too, beside path and query values
    let detail = format!("/note/{note_id}/detail");
    assert_eq!(call(PORT, "PUT", &detail, Some(&token), json!({"color": "red", "size": null, "tags": ["a", 1]})), (200, json!({"status": 1, "message": {"id": note_id, "detail": {"color": "red", "size": null, "tags": ["a", 1]}}})));
    assert_eq!(call(PORT, "PUT", &format!("{detail}?is_merged=true"), Some(&token), json!({"size": 2})).1["message"]["detail"], json!({"color": "red", "size": 2, "tags": ["a", 1]}));
    assert_eq!(call(PORT, "PUT", &detail, Some(&token), json!({"only": true})).1["message"]["detail"], json!({"only": true}));
    // named inputs still checked before the function; the rest by the function
    assert_eq!(refused(PORT, "PUT", &format!("{detail}?is_merged=yes&other=1"), Some(&token), json!({"size": 2})), (400, "'other' is not accepted; 'is_merged' must be true or false".to_string()));
    assert_eq!(refused(PORT, "PUT", &detail, Some(&token), json!({"note": "a\u{0}"})), (400, "the body has a character that cannot be stored (\\u0000)".to_string()));
    assert_eq!(refused(PORT, "PUT", &detail, Some(&token), json!({})), (400, "send 1 to 20 keys to keep with the note".to_string()));
    assert_eq!(refused(PORT, "PUT", &detail, Some(&root), json!({"taken": true})), (404, "not found".to_string()));

    // a file body on a code route, with a query value beside it
    let bearer = format!("Bearer {token}");
    let upload = |path: &str, token: &[(&str, &str)], body: &str| {
        let (code, text) = send(PORT, "POST", path, token, body);
        (code, serde_json::from_str::<Value>(&text).expect("a JSON answer")["message"].clone())
    };
    assert_eq!(upload("/note/import?prefix=in-", &[("Authorization", &bearer)], "one\n\n two \n"), (200, json!({"created": 2})));
    assert_eq!(upload("/note/import", &[("Authorization", &bearer)], ""), (400, json!("'file' is required")));
    // a code route's statement refuses the same way (`electron_refuse` via `Failure::postgres`): its
    // status and words; nothing written
    assert_eq!(upload("/note/import?prefix=in-", &[("Authorization", &bearer)], "three\none\n"), (409, json!("a note of the file is already there: in-one")));
    assert_eq!(sql(&format!("SELECT count(*) FROM example_note WHERE created_by_id = {user_id}")), ["3"]);
    assert_eq!(upload("/note/import", &[], "one\n").0, 401);
    // a file answer: own notes, as a download
    let head = head_of(PORT, "/note/download", &[("Authorization", &bearer)]).to_lowercase();
    assert!(head.starts_with("http/1.1 200") && head.contains("content-type: text/plain; charset=utf-8") && head.contains("content-disposition: attachment; filename=\"note.txt\""), "{head}");
    assert_eq!(send(PORT, "GET", "/note/download", &[("Authorization", &bearer)], ""), (200, "renamed\nin-one\nin-two\n".to_string()));

    // listed like every route, with entry and inputs
    let (_, list) = call(PORT, "GET", "/openapi.json", None, Value::Null);
    let import = &list["paths"]["/note/import"]["post"];
    assert_eq!((&import["x-id"], &import["x-roles-allowed"], &import["parameters"][0]["name"], import["requestBody"]["content"]["application/octet-stream"].is_object()), (&json!(1002), &json!({"roles": [2]}), &json!("prefix"), true));
    assert_eq!(list["paths"]["/note/{id}/title"]["put"]["parameters"][0], json!({"name": "id", "in": "path", "required": true, "schema": {"type": "integer"}}));
    let detailed = &list["paths"]["/note/{id}/detail"]["put"];
    assert_eq!((&detailed["parameters"][1], &detailed["requestBody"]["content"]["application/json"]["schema"]), (&json!({"name": "is_merged", "in": "query", "required": false, "schema": {"type": "boolean"}}), &json!({"type": "object", "properties": {}, "required": [], "additionalProperties": true})));

    drop(_server);
    sql("DROP TABLE example_note, example_stat");
    sql(&format!("BEGIN; ALTER TABLE users DISABLE TRIGGER electron_delete_disabled; DELETE FROM users WHERE id = {user_id}; ALTER TABLE users ENABLE TRIGGER electron_delete_disabled; COMMIT"));
}

// Deactivate/activate routes: keys in the body, where access writes the table; on /my all must be
// the caller's; all or nothing; no other object write takes the two columns.
#[test]
fn rows_are_switched_off_and_on_only_by_their_own_routes() {
    const PORT: u16 = 8087;
    let deployment = Deployment::new("object_switch");
    deployment.schema(SCHEMA_EMPTY);
    // a table needs `deactivated_at`; startup refuses another, named
    deployment.access(r#"{"PUT /admin/object-deactivate/{table}": {"message": {"blocked_column": []}}, "PUT /my/object-deactivate/{table}": {"test": {"blocked_column": ["title"]}}}"#);
    let (code, stderr) = deployment.stops(&postgres_url());
    assert_eq!(code, Some(1), "{stderr}");
    for problem in ["'PUT /admin/object-deactivate/{table}': 'access': table 'message' needs a column 'deactivated_at' of type timestamptz, which says a row is switched off", "'PUT /my/object-deactivate/{table}': 'access': table 'test': blocked_column is empty for a deactivate or activate, which takes no column", "'PUT /my/object-deactivate/{table}': 'access': table 'test' needs owner_column, the columns that make a row the caller's"] {
        assert!(stderr.contains(problem), "{problem} in {stderr}");
    }
    deployment.access(ACCESS_EMPTY);
    let mut api: Value = serde_json::from_str(&api_unlogged()).unwrap();
    api["PUT /my/object-deactivate/{table}"]["rate_limit"] = Value::Null;
    deployment.api(&api.to_string());
    let _server = deployment.serve(PORT);
    // API list: body is the keys alone, whatever the table; the table box lists the tables
    let document: Value = serde_json::from_str(&request(PORT, "GET", "/openapi.json").1).expect("the API list is JSON");
    let listed = &document["paths"]["/my/object-deactivate/{table}"]["put"];
    assert_eq!(listed["x-tables"], json!({"test": {"owner_column": ["created_by_id"]}}));
    assert_eq!(listed["requestBody"]["content"]["application/json"]["schema"], json!({"type": "object", "properties": {"id": {"type": "array"}}, "required": ["id"], "additionalProperties": false}));
    assert!(document["paths"].get("/my/object-activate/{table}").is_none());
    let mark = format!("electron_test_switch_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let signup = |name: &str| {
        let (code, pair) = call(PORT, "POST", "/signup", None, json!({"username": format!("{mark}_{name}"), "password": "password-1", "role": 2}));
        assert_eq!(code, 200, "{pair}");
        let token = pair["message"]["access_token"].as_str().unwrap().to_string();
        let id = call(PORT, "GET", "/my/profile", Some(&token), Value::Null).1["message"]["id"].as_i64().unwrap();
        (token, id)
    };
    let ((first, first_id), (second, second_id)) = (signup("a"), signup("b"));
    let admin = root_token(PORT);
    let make = |token: &str| call(PORT, "POST", "/my/object-create/test", Some(token), json!({"title": mark})).1["message"]["id"].as_i64().expect("the row is created");
    let (one, two, three, other) = (make(&first), make(&first), make(&first), make(&second));
    let off = || sql(&format!("SELECT count(*) FROM test WHERE title = '{mark}' AND deactivated_at IS NOT NULL"))[0].clone();
    let state = |id: i64| sql(&format!("SELECT (deactivated_at IS NOT NULL)::text || ' ' || coalesce(deactivated_by_id::text, 'none') || ' ' || coalesce(updated_by_id::text, 'none') FROM test WHERE id = {id}"))[0].clone();
    let mine = |token: Option<&str>, body: Value| call(PORT, "PUT", "/my/object-deactivate/test", token, body);
    let refuse = |body: Value| refused(PORT, "PUT", "/my/object-deactivate/test", Some(&first), body);

    // refusals, each named; none changes anything
    assert_eq!(refuse(json!({})), (400, "'id' is required".to_string()));
    assert_eq!(refuse(json!({"id": one})), (400, "'id' must be a list".to_string()));
    assert_eq!(refuse(json!({"id": []})), (400, "'id' holds 1 to 100 values".to_string()));
    assert_eq!(refuse(json!({"id": (1..=101).collect::<Vec<i64>>()})), (400, "'id' holds 1 to 100 values".to_string()));
    assert_eq!(refuse(json!({"id": ["one"]})), (400, "'id' is a list of whole numbers".to_string()));
    assert_eq!(refuse(json!({"id": [one, two, one]})), (400, format!("'id' names {one} twice")));
    assert_eq!(refuse(json!({"id": [one], "reason": "old"})), (400, "'reason' is not accepted".to_string()));
    assert_eq!(refused(PORT, "PUT", "/my/object-deactivate/test?limit=5", Some(&first), json!({"id": [one]})), (400, "'limit' is not accepted".to_string()));
    assert_eq!(refused(PORT, "PUT", "/my/object-deactivate/test?owner=updated_by_id", Some(&first), json!({"id": [one]})), (400, "owner is one of created_by_id".to_string()));
    assert_eq!(refused(PORT, "PUT", "/my/object-deactivate/test", None, json!({"id": [one]})), (401, "token missing".to_string()));
    for table in ["message", "users", "log_api"] {
        assert_eq!(refused(PORT, "PUT", &format!("/my/object-deactivate/{table}"), Some(&first), json!({"id": [1]})), (400, format!("table '{table}' cannot be deactivated")));
        assert_eq!(refused(PORT, "PUT", &format!("/admin/object-activate/{table}"), Some(&admin), json!({"id": [1]})), (400, format!("table '{table}' cannot be activated")));
    }
    // admin routes each need their own permission; users cannot reactivate
    for action in ["deactivate", "activate"] {
        assert_eq!(refused(PORT, "PUT", &format!("/admin/object-{action}/test"), Some(&first), json!({"id": [one]})), (403, "permission missing".to_string()));
    }
    assert_eq!(refused(PORT, "PUT", "/my/object-activate/test", Some(&first), json!({"id": [one]})), (404, "route not found".to_string()));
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
    let read = |filter: &str| call(PORT, "GET", &with_query("/my/object-read/test", &[("column", "id,deactivated_at"), ("order", "id"), ("filter", filter)]), Some(&first), Value::Null).1["message"]["rows"].clone();
    let rows = read(&format!(r#"[["title","=","{mark}"]]"#));
    assert!(rows.as_array().unwrap().len() == 3 && rows[0]["id"] == json!(one) && rows[0]["deactivated_at"].is_string() && rows[2]["deactivated_at"].is_null(), "{rows}");
    assert_eq!(read(&format!(r#"[["title","=","{mark}"],["deactivated_at","is null"]]"#)), json!([{"id": three, "deactivated_at": null}]));

    // one way: no create, update or import takes the two columns, any tier
    for column in ["deactivated_at", "deactivated_by_id"] {
        let not_accepted = (400, format!("'{column}' is not accepted"));
        assert_eq!(refused(PORT, "PUT", "/my/object-update/test", Some(&first), json!({"id": one, column: null})), not_accepted);
        assert_eq!(refused(PORT, "PUT", "/admin/object-update/test", Some(&admin), json!({"id": one, column: null})), not_accepted);
        assert_eq!(refused(PORT, "POST", "/my/object-create/test", Some(&first), json!({"title": mark, column: null})), not_accepted);
        let (code, text) = send(PORT, "PUT", "/admin/object-import-update/test", &[("Authorization", &format!("Bearer {admin}")), ("Content-Type", "text/csv")], &format!("id,{column}\n{one},\n"));
        assert_eq!((code, serde_json::from_str::<Value>(&text).unwrap()["message"].clone()), (400, json!(format!("'{column}' is not accepted"))));
    }
    assert_eq!(off(), "2");

    // admin reactivates: both columns cleared; all or nothing too
    let admin_call = |action: &str, body: Value| call(PORT, "PUT", &format!("/admin/object-{action}/test"), Some(&admin), body);
    assert_eq!(admin_call("activate", json!({"id": [one, three]})), (404, json!({"status": 0, "message": "1 of 2 rows not found or not deactivated: nothing is changed"})));
    assert_eq!(admin_call("activate", json!({"id": [three]})), (404, json!({"status": 0, "message": "row not found or not deactivated"})));
    assert_eq!(off(), "2");
    assert_eq!(admin_call("activate", json!({"id": [two, one]})), (200, json!({"status": 1, "message": {"activated": 2}})));
    assert_eq!((state(one), state(two), off()), ("false none 1".to_string(), "false none 1".to_string(), "0".to_string()));
    // admin switches any row off
    assert_eq!(admin_call("deactivate", json!({"id": [other, three]})), (200, json!({"status": 1, "message": {"deactivated": 2}})));
    assert_eq!((state(other), state(three)), ("true 1 1".to_string(), "true 1 1".to_string()));

    sql(&format!("DELETE FROM test WHERE title = '{mark}'"));
    sql(&format!("BEGIN; ALTER TABLE users DISABLE TRIGGER electron_delete_disabled; DELETE FROM users WHERE id IN ({first_id}, {second_id}); ALTER TABLE users ENABLE TRIGGER electron_delete_disabled; COMMIT"));
}

// Logout: tokens aren't stored, so the moment is written and every earlier token stops: refresh
// tokens, and access tokens at once where the route reads the user.
#[test]
fn a_logout_ends_the_tokens_made_before_it() {
    const PORT: u16 = 8088;
    // tokens are dated by the server, logouts by the database: within TOKEN_CLOCK_TOLERANCE_SEC (5)
    // before a logout a token still passes, so wait past it
    const PAST_TOLERANCE_SEC: u64 = 7;
    let deployment = Deployment::new("logout");
    deployment.schema(SCHEMA_EMPTY);
    // one logged-in route reads the user every request; /my/profile stays token-only
    let mut api: Value = serde_json::from_str(&api_unlogged()).unwrap();
    api["GET /private/user-read"]["user_check_mode"] = json!("postgres");
    deployment.api(&api.to_string());
    let _server = deployment.serve(PORT);
    let mark = format!("electron_test_logout_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let tokens = |pair: &Value| (pair["message"]["access_token"].as_str().unwrap_or_else(|| panic!("no token: {pair}")).to_string(), pair["message"]["refresh_token"].as_str().unwrap().to_string());
    let signup = |name: &str| {
        let (code, pair) = call(PORT, "POST", "/signup", None, json!({"username": format!("{mark}_{name}"), "password": "password-1", "role": 2}));
        assert_eq!(code, 200, "{pair}");
        let (access, refresh) = tokens(&pair);
        let id = call(PORT, "GET", "/my/profile", Some(&access), Value::Null).1["message"]["id"].as_i64().unwrap();
        (access, refresh, id)
    };
    let ((access, refresh, id), (other_access, other_refresh, other_id), (third_access, _, third_id)) = (signup("a"), signup("b"), signup("c"));
    let admin = root_token(PORT);
    let read_by_row = |token: &str| call(PORT, "GET", "/private/user-read?limit=1", Some(token), Value::Null).0;
    assert_eq!((read_by_row(&access), read_by_row(&other_access), read_by_row(&third_access)), (200, 200, 200));
    assert_eq!(sql(&format!("SELECT (session_ended_at IS NULL)::text FROM users WHERE id = {id}")), ["true"]);
    std::thread::sleep(Duration::from_secs(PAST_TOLERANCE_SEC));

    // logout: earlier refresh token refused; access token at once where the row is read, and on token-only
    // routes at once on this server, which remembers when it ended them (elsewhere it lives until expiry)
    assert_eq!(refused(PORT, "POST", "/my/logout", None, Value::Null), (401, "token missing".to_string()));
    assert_eq!(call(PORT, "POST", "/my/logout", Some(&access), Value::Null), (200, json!({"status": 1, "message": "logged out"})));
    let logged_out = (401, "logged out: log in again".to_string());
    assert_eq!(refused(PORT, "POST", "/token-refresh", Some(&refresh), Value::Null), logged_out);
    assert_eq!(refused(PORT, "GET", "/private/user-read?limit=1", Some(&access), Value::Null), logged_out);
    let ended = (401, "token ended: renew it".to_string());
    assert_eq!(refused(PORT, "GET", "/my/profile", Some(&access), Value::Null), ended);
    // session_ended_at: never written by a caller nor read by others
    assert_eq!(refused(PORT, "PUT", "/my/profile-update", Some(&other_access), json!({"session_ended_at": null})), (400, "'session_ended_at' is not accepted".to_string()));
    assert_eq!(refused(PORT, "PUT", "/admin/user-update", Some(&admin), json!({"id": id, "session_ended_at": null})), (400, "'session_ended_at' is not accepted".to_string()));
    assert_eq!(refused(PORT, "GET", "/private/user-read?column=session_ended_at", Some(&other_access), Value::Null), (400, "column 'session_ended_at' cannot be read".to_string()));
    // other users untouched
    assert_eq!((read_by_row(&other_access), call(PORT, "POST", "/token-refresh", Some(&other_refresh), Value::Null).0), (200, 200));
    // logging in again gives later tokens that work everywhere
    let (code, pair) = call(PORT, "POST", "/login", None, json!({"username": format!("{mark}_a"), "password": "password-1", "role": 2}));
    assert_eq!(code, 200, "{pair}");
    let (access, refresh) = tokens(&pair);
    assert_eq!((read_by_row(&access), call(PORT, "POST", "/token-refresh", Some(&refresh), Value::Null).0), (200, 200));

    // admin logs another user out, by its own permission
    assert_eq!(refused(PORT, "PUT", "/admin/user-logout", Some(&access), json!({"id": other_id})), (403, "permission missing".to_string()));
    assert_eq!(refused(PORT, "PUT", "/admin/user-logout", Some(&admin), json!({})), (400, "'id' is required".to_string()));
    assert_eq!(refused(PORT, "PUT", "/admin/user-logout", Some(&admin), json!({"id": 999_999_999_999_i64})), (404, "user not found".to_string()));
    assert_eq!(call(PORT, "PUT", "/admin/user-logout", Some(&admin), json!({"id": other_id})), (200, json!({"status": 1, "message": "logged out"})));
    assert_eq!(refused(PORT, "POST", "/token-refresh", Some(&other_refresh), Value::Null), logged_out);
    assert_eq!(refused(PORT, "GET", "/private/user-read?limit=1", Some(&other_access), Value::Null), logged_out);
    assert_eq!(refused(PORT, "GET", "/my/profile", Some(&other_access), Value::Null), ended);
    assert_eq!(call(PORT, "POST", "/login", None, json!({"username": format!("{mark}_b"), "password": "password-1", "role": 2})).0, 200);
    // root holds the permission from the start, like every permission route
    let permission = api["PUT /admin/user-logout"]["id"].as_i64().unwrap();
    assert_eq!(sql(&format!("SELECT (permissions @> ARRAY[{permission}]::int[])::text FROM users WHERE id = 1")), ["true"]);

    // a changed password ends the access token the same way where the row is read
    assert_eq!(call(PORT, "PUT", "/admin/user-password-update", Some(&admin), json!({"id": third_id, "password": "password-2"})).0, 200);
    assert_eq!(refused(PORT, "GET", "/private/user-read?limit=1", Some(&third_access), Value::Null), (401, "password changed: log in again".to_string()));
    assert_eq!(refused(PORT, "GET", "/my/profile", Some(&third_access), Value::Null), ended);

    // role/permission change and deactivation end earlier tokens on this server too: the page renews and
    // the new token carries the current state. (Same-second tokens pass: wait past it.)
    let (code, pair) = call(PORT, "POST", "/login", None, json!({"username": format!("{mark}_c"), "password": "password-2", "role": 2}));
    assert_eq!(code, 200, "{pair}");
    let (mut access, mut refresh) = tokens(&pair);
    let profile = |token: &str| call(PORT, "GET", "/my/profile", Some(token), Value::Null);
    for (path, body, column, now) in [("/admin/user-role-update", json!({"id": third_id, "role": 3}), "role", json!(3)), ("/admin/user-permission-update", json!({"id": third_id, "permissions": [permission]}), "permissions", json!([permission]))] {
        std::thread::sleep(Duration::from_millis(1100));
        assert_eq!(call(PORT, "PUT", path, Some(&admin), body).0, 200);
        assert_eq!(refused(PORT, "GET", "/my/profile", Some(&access), Value::Null), ended, "{path}");
        let (code, pair) = call(PORT, "POST", "/token-refresh", Some(&refresh), Value::Null);
        assert_eq!(code, 200, "{pair}");
        (access, refresh) = tokens(&pair);
        let (code, row) = profile(&access);
        assert_eq!((code, &row["message"][column]), (200, &now), "{path}: {row}");
    }
    std::thread::sleep(Duration::from_millis(1100));
    assert_eq!(call(PORT, "PUT", "/admin/user-deactivate", Some(&admin), json!({"id": third_id, "reason": "left"})).0, 200);
    assert_eq!(refused(PORT, "GET", "/my/profile", Some(&access), Value::Null), ended);
    assert_eq!(refused(PORT, "POST", "/token-refresh", Some(&refresh), Value::Null), (403, "account deactivated".to_string()));

    sql(&format!("BEGIN; ALTER TABLE users DISABLE TRIGGER electron_delete_disabled; DELETE FROM users WHERE id IN ({id}, {other_id}, {third_id}); ALTER TABLE users ENABLE TRIGGER electron_delete_disabled; COMMIT"));
}

// A column a project adds to `users` stays closed until `access` opens it: neither update route
// takes it (block lists let users write their own tenant), and another user reached by relation
// under /my shows only allowed columns.
#[test]
fn a_column_added_to_users_is_closed_until_an_access_opens_it() {
    const PORT: u16 = 8089;
    const CLEAN: &str = "DROP TABLE IF EXISTS electron_test_doc; ALTER TABLE IF EXISTS users DROP COLUMN IF EXISTS electron_test_company_id";
    sql(CLEAN);
    let deployment = Deployment::new("users_allow");
    let mut doc = table(vec![json!({"name": "id", "datatype": "bigint", "is_not_null": true, "default": null, "identity": "always", "old_name": null}), column("created_by_id", "bigint", false, None), column("shared_with_id", "bigint", false, None), column("title", "text", true, None)]);
    doc["primary_key"] = json!(["id"]);
    let mut files = schema(json!({"electron_test_doc": doc}));
    files["extend"] = json!({"users": {"column": [column("electron_test_company_id", "bigint", false, None)], "unique": [], "index": [], "check": []}});
    deployment.schema(&files.to_string());
    let mut access = json!({
        "POST /my/object-create/{table}": {"electron_test_doc": {"blocked_column": []}},
        "GET /my/object-read/{table}": {"electron_test_doc": {"blocked_column": [], "owner_column": ["created_by_id", "shared_with_id"]}, "users": {"blocked_column": ["password"]}},
    });
    // a block list for others' user rows is refused; the error says what to write
    deployment.access(&access.to_string());
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains(r#"'api.json': 'GET /my/object-read/{table}': 'access': table 'users' is shown to others here, so it names allowed_column, the only columns answered, and no blocked_column: write {"users": {"allowed_column": ["id", "name"]}}"#), "got: {message}");
    access["GET /my/object-read/{table}"]["users"] = json!({"allowed_column": ["id", "name"]});
    // same for a route changing a user row, and for allowing a column that has its own route
    access["PUT /my/profile-update"] = json!({"users": {"blocked_column": ["username", "password", "role", "permissions", "deactivated_at", "deactivated_by_id", "deactivated_reason"]}});
    access["PUT /admin/user-update"] = json!({"users": {"allowed_column": ["name", "permissions"]}});
    deployment.access(&access.to_string());
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains(r#"'api.json': 'PUT /my/profile-update': 'access': table 'users' is changed here, so it names allowed_column, the only columns the route takes, and no blocked_column: write {"users": {"allowed_column": ["name", "email", "mobile"]}}"#), "got: {message}");
    access.as_object_mut().unwrap().remove("PUT /my/profile-update");
    deployment.access(&access.to_string());
    let message = deployment.stops(&postgres_url()).1;
    assert!(message.contains("'api.json': 'PUT /admin/user-update': 'access': table 'users' cannot allow 'permissions' (it has its own route)"), "got: {message}");
    access.as_object_mut().unwrap().remove("PUT /admin/user-update");
    deployment.access(&access.to_string());

    let mark = format!("electron_test_allow_{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let company = |id: i64| sql(&format!("SELECT coalesce(electron_test_company_id::text, 'none') FROM users WHERE id = {id}"))[0].clone();
    let (first, first_id, second, second_id);
    {
        let _server = deployment.serve(PORT);
        let signup = |name: &str| {
            let (code, pair) = call(PORT, "POST", "/signup", None, json!({"username": format!("{mark}_{name}"), "password": "password-1", "role": 2}));
            assert_eq!(code, 200, "{pair}");
            let token = pair["message"]["access_token"].as_str().unwrap().to_string();
            let id = call(PORT, "PUT", "/my/profile-update", Some(&token), json!({"name": format!("Name {name}"), "email": format!("{name}@example.com"), "mobile": "9876543210"})).1["message"]["id"].as_i64().unwrap();
            (token, id)
        };
        ((first, first_id), (second, second_id)) = (signup("a"), signup("b"));
        let admin = root_token(PORT);
        // shipped: nobody can write the new column, owner or admin
        assert_eq!(refused(PORT, "PUT", "/my/profile-update", Some(&first), json!({"electron_test_company_id": 7})), (400, "'electron_test_company_id' is not accepted".to_string()));
        assert_eq!(refused(PORT, "PUT", "/my/profile-update", Some(&first), json!({"parent_id": second_id})), (400, "'parent_id' is not accepted".to_string()));
        assert_eq!(refused(PORT, "PUT", "/admin/user-update", Some(&admin), json!({"id": first_id, "electron_test_company_id": 7})), (400, "'electron_test_company_id' is not accepted".to_string()));
        assert_eq!(company(first_id), "none");
        // the API list shows what each takes
        let (_, list) = call(PORT, "GET", "/openapi.json", None, Value::Null);
        let fields = |path: &str| list["paths"][path]["put"]["requestBody"]["content"]["application/json"]["schema"]["properties"].as_object().unwrap().keys().cloned().collect::<Vec<_>>();
        assert_eq!((fields("/my/profile-update"), fields("/admin/user-update")), (vec!["name".to_string(), "email".to_string(), "mobile".to_string()], vec!["id".to_string(), "name".to_string(), "email".to_string(), "mobile".to_string(), "parent_id".to_string()]));

        // a row shared by the second user: the first reads it and its maker by relation, allowed columns only
        // (was the whole row minus password)
        let (code, made) = call(PORT, "POST", "/my/object-create/electron_test_doc", Some(&second), json!({"title": mark, "shared_with_id": first_id}));
        assert_eq!(code, 200, "{made}");
        let relation = r#"[{"table":"users","from":"created_by_id","to":"id","take":"row"}]"#;
        let (code, found) = call(PORT, "GET", &with_query("/my/object-read/electron_test_doc", &[("owner", "shared_with_id"), ("column", "title"), ("relation", relation)]), Some(&first), Value::Null);
        assert_eq!((code, &found["message"]["rows"]), (200, &json!([{"title": mark, "users": {"id": second_id, "name": "Name b"}}])), "{found}");
        for hidden in ["email", "mobile", "permissions", "deactivated_reason", "electron_test_company_id", "password"] {
            let relation = format!(r#"[{{"table":"users","from":"created_by_id","to":"id","take":"row","column":"id,{hidden}"}}]"#);
            assert_eq!(refused(PORT, "GET", &with_query("/my/object-read/electron_test_doc", &[("owner", "shared_with_id"), ("relation", &relation)]), Some(&first), Value::Null), (400, format!("relation: column '{hidden}' of 'users' cannot be read")));
        }
    }

    // allowing it on admin update lets the admin set it; the owner still cannot
    access["PUT /admin/user-update"] = json!({"users": {"allowed_column": ["name", "electron_test_company_id"]}});
    deployment.access(&access.to_string());
    {
        let _server = deployment.serve(PORT);
        let admin = root_token(PORT);
        let (code, row) = call(PORT, "PUT", "/admin/user-update", Some(&admin), json!({"id": first_id, "electron_test_company_id": 7}));
        assert_eq!((code, &row["message"]["electron_test_company_id"]), (200, &json!(7)), "{row}");
        assert_eq!(refused(PORT, "PUT", "/admin/user-update", Some(&admin), json!({"id": first_id, "email": "other@example.com"})), (400, "'email' is not accepted".to_string()));
        assert_eq!(refused(PORT, "PUT", "/my/profile-update", Some(&first), json!({"electron_test_company_id": 8})), (400, "'electron_test_company_id' is not accepted".to_string()));
        assert_eq!((company(first_id), company(second_id)), ("7".to_string(), "none".to_string()));
    }
    sql(&format!("BEGIN; ALTER TABLE users DISABLE TRIGGER electron_delete_disabled; DELETE FROM users WHERE id IN ({first_id}, {second_id}); ALTER TABLE users ENABLE TRIGGER electron_delete_disabled; COMMIT"));
    sql(CLEAN);
}

// Postgres refusals are answered alike by built-in and project SQL routes: a rule by name (unique,
// partial, exclusion, check), a null by column, a trigger in its words. Never 500.
#[test]
fn what_postgres_refuses_is_answered_alike_by_every_route() {
    const PORT: u16 = 8090;
    const CLEAN: &str = "DROP TABLE IF EXISTS electron_test_slot; DROP FUNCTION IF EXISTS electron_test_slot_guard()";
    sql(CLEAN);
    let deployment = Deployment::new("refused");
    let mut slot = table(vec![json!({"name": "id", "datatype": "bigint", "is_not_null": true, "default": null, "identity": "always", "old_name": null}), column("created_by_id", "bigint", false, None), column("resource_id", "bigint", true, None), column("status", "smallint", true, Some("1")), column("code", "text", false, None)]);
    slot["primary_key"] = json!(["id"]);
    slot["unique"] = json!([{"column": ["code"], "where": null}, {"column": ["resource_id"], "where": "status = 1"}]);
    slot["check"] = json!([{"name": "electron_test_slot_resource_positive", "sql": "resource_id > 0"}]);
    let mut files = schema(json!({"electron_test_slot": slot}));
    // what the keys can't express is the file's own SQL, rerunnable
    files["sql"] = json!({
        "a_guard": "CREATE OR REPLACE FUNCTION electron_test_slot_guard() RETURNS trigger LANGUAGE plpgsql AS $f$ BEGIN IF NEW.code = 'forbidden' THEN RAISE EXCEPTION 'code % is not allowed', NEW.code; END IF; RETURN NEW; END $f$",
        "b_trigger": "DROP TRIGGER IF EXISTS electron_test_slot_guard ON electron_test_slot; CREATE TRIGGER electron_test_slot_guard BEFORE INSERT OR UPDATE ON electron_test_slot FOR EACH ROW EXECUTE FUNCTION electron_test_slot_guard()",
        "c_exclude": "DO $$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'electron_test_slot_one_held') THEN ALTER TABLE electron_test_slot ADD CONSTRAINT electron_test_slot_one_held EXCLUDE USING btree (resource_id WITH =) WHERE (status = 2); END IF; END $$",
    });
    deployment.schema(&files.to_string());
    deployment.access(&json!({"POST /admin/object-create/{table}": {"electron_test_slot": {"blocked_column": []}}, "PUT /admin/object-update/{table}": {"electron_test_slot": {"blocked_column": []}}, "GET /admin/object-read/{table}": {"electron_test_slot": {"blocked_column": []}}}).to_string());
    let mut api: Value = serde_json::from_str(&api_unlogged()).unwrap();
    api["POST /slot"] = json!({"id": 1000, "is_active": true, "is_token": true, "role": null, "is_permission": false, "user_check_mode": "token", "rate_limit": null, "is_log": false, "cache": null, "sql": "slot_add", "code": null, "is_one_row": true,
        "input": {"resource_id": {"datatype": "bigint", "is_required": false, "in": "body"}, "status": {"datatype": "smallint", "is_required": false, "in": "body"}, "code": {"datatype": "text", "is_required": false, "in": "body"}}, "access": null});
    deployment.api(&api.to_string());
    std::fs::create_dir_all(deployment.folder.join("sql")).unwrap();
    std::fs::write(deployment.folder.join("sql").join("slot_add.sql"), "INSERT INTO electron_test_slot (resource_id, status, code) VALUES (:resource_id, coalesce(:status, 1), :code) RETURNING id").unwrap();
    let _server = deployment.serve(PORT);
    let admin = root_token(PORT);
    // built-in create and project route must answer alike
    let both = |body: Value| {
        let built_in = refused(PORT, "POST", "/admin/object-create/electron_test_slot", Some(&admin), body.clone());
        let own = refused(PORT, "POST", "/slot", Some(&admin), body.clone());
        assert_eq!(built_in, own, "{body}");
        built_in
    };
    assert_eq!(call(PORT, "POST", "/admin/object-create/electron_test_slot", Some(&admin), json!({"resource_id": 1, "code": "a"})).0, 200);
    assert_eq!(call(PORT, "POST", "/slot", Some(&admin), json!({"resource_id": 2, "status": 2, "code": "b"})).0, 200);
    assert_eq!(both(json!({"resource_id": 5, "code": "a"})), (409, "already exists: electron_test_slot_code_unique".to_string()));
    assert_eq!(both(json!({"resource_id": 1, "code": "c"})), (409, "already exists: electron_test_slot_resource_id_where_status_1_unique".to_string()));
    assert_eq!(both(json!({"resource_id": 2, "status": 2, "code": "d"})), (409, "conflicts with another row: electron_test_slot_one_held".to_string()));
    assert_eq!(both(json!({"resource_id": 0, "code": "e"})), (400, "check failed: electron_test_slot_resource_positive".to_string()));
    assert_eq!(both(json!({"code": "f"})), (400, "'resource_id' cannot be null".to_string()));
    assert_eq!(both(json!({"resource_id": 9, "code": "forbidden"})), (400, "code forbidden is not allowed".to_string()));
    // a value past its datatype: Postgres's words, 400 from both
    for route in ["/admin/object-create/electron_test_slot", "/slot"] {
        let (code, message) = refused(PORT, "POST", route, Some(&admin), json!({"resource_id": 9, "status": 99999, "code": "g"}));
        assert!(code == 400 && message.contains("smallint"), "{route}: {message}");
    }
    // updates meet the same rules: trigger and exclusion
    let id = sql("SELECT id FROM electron_test_slot WHERE code = 'a'")[0].parse::<i64>().unwrap();
    assert_eq!(refused(PORT, "PUT", "/admin/object-update/electron_test_slot", Some(&admin), json!({"id": id, "code": "forbidden"})), (400, "code forbidden is not allowed".to_string()));
    assert_eq!(refused(PORT, "PUT", "/admin/object-update/electron_test_slot", Some(&admin), json!({"id": id, "resource_id": 2, "status": 2})), (409, "conflicts with another row: electron_test_slot_one_held".to_string()));
    assert_eq!(sql("SELECT count(*) FROM electron_test_slot"), ["2"]);
    drop(_server);
    sql(CLEAN);
}

// `is_read_only` refuses every write of a user row like any table write: 403, same words. (Each was a 500.)
#[test]
fn a_read_only_server_refuses_every_write_of_a_user_the_same_way() {
    const PORT: u16 = 8059;
    let mut deployment = Deployment::new("read_only_users");
    deployment.schema(SCHEMA_EMPTY);
    // messages on, plus a SQL route that only refuses
    let mut api: Value = serde_json::from_str(&api_unlogged()).unwrap();
    for (key, entry) in api.as_object_mut().unwrap() {
        if key.contains(" /my/message-") {
            entry["is_active"] = json!(true);
        }
    }
    api["GET /refuse"] = json!({"id": 1000, "is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null, "rate_limit": null, "is_log": false, "cache": null, "sql": "refuse", "code": null, "input": {}, "is_one_row": true, "access": null});
    deployment.api(&api.to_string());
    std::fs::create_dir_all(deployment.folder.join("sql")).unwrap();
    std::fs::write(deployment.folder.join("sql").join("refuse.sql"), "SELECT 1 AS found WHERE (SELECT electron_refuse(404, 'nothing is here'))").unwrap();
    // tables must exist before a server that applies nothing starts
    deployment.starts(PORT);
    deployment.is_read_only = true;
    let _server = deployment.serve(PORT);
    let nothing = (403, "nothing is written here (server.is_read_only)".to_string());
    // login only reads, so it works; signup writes
    let admin = root_token(PORT);
    assert_eq!(refused(PORT, "POST", "/signup", None, json!({"username": "electron_test_read_only", "password": "password-1", "role": 2})), nothing);
    assert_eq!(call(PORT, "GET", "/my/profile", Some(&admin), Value::Null).0, 200);
    for (method, path, body) in [
        ("PUT", "/my/profile-update", json!({"name": "x"})),
        ("PUT", "/my/username-update", json!({"username": "electron_test_read_only"})),
        ("PUT", "/my/password-update", json!({"password": "password-2"})),
        ("PUT", "/my/account-deactivate", json!({"reason": "x"})),
        ("POST", "/my/logout", json!({})),
        ("POST", "/admin/user-create", json!({"username": "electron_test_read_only", "password": "password-1", "role": 2})),
        ("PUT", "/admin/user-update", json!({"id": 1, "name": "x"})),
        ("PUT", "/admin/user-password-update", json!({"id": 1, "password": "password-2"})),
        ("PUT", "/admin/user-deactivate", json!({"id": 1, "reason": "x"})),
        ("PUT", "/admin/user-activate", json!({"id": 1})),
        ("PUT", "/admin/user-logout", json!({"id": 1})),
        ("POST", "/my/object-create/test", json!({"title": "x"})),
        // message writes are statements: Postgres refuses each first, even a message to oneself (root is user 1)
        ("POST", "/my/message-send", json!({"user_id": 2, "description": "x"})),
        ("POST", "/my/message-send", json!({"user_id": 1, "description": "x"})),
        ("PUT", "/my/message-mark-read", json!({"user_id": 2})),
        ("DELETE", "/my/message-thread-delete?user_id=2", Value::Null),
    ] {
        assert_eq!(refused(PORT, method, path, Some(&admin), body), nothing, "{method} {path}");
    }
    // a statement still refuses in its own words: `electron_refuse` was made by the applying server, and
    // a refusal writes nothing
    assert_eq!(refused(PORT, "GET", "/refuse", None, Value::Null), (404, "nothing is here".to_string()));
    assert_eq!(sql("SELECT count(*) FROM users WHERE username = 'electron_test_read_only'"), ["0"]);
}

// Two servers starting at once on a new database both start: the second to write the root user finds
// it there and goes on.
#[test]
fn two_servers_that_start_on_a_new_database_at_once_both_start() {
    const PORTS: [u16; 2] = [8091, 8092];
    sql("DROP SCHEMA IF EXISTS electron_test_twice CASCADE");
    sql("CREATE SCHEMA electron_test_twice");
    let url = postgres_url();
    let fresh = format!("{url}{}options=-c%20search_path%3Delectron_test_twice", if url.contains('?') { '&' } else { '?' });
    let deployment = Deployment::new("twice");
    deployment.schema(SCHEMA_EMPTY);
    let mut servers: Vec<Server> = PORTS.iter().map(|port| spawn(&mut deployment.command(&fresh), *port)).collect();
    for (port, server) in PORTS.iter().zip(servers.iter_mut()) {
        wait_until_listening(*port, server);
    }
    assert_eq!(sql("SELECT count(*) FROM electron_test_twice.users WHERE id = 1"), ["1"]);
    drop(servers);
    sql("DROP SCHEMA electron_test_twice CASCADE");
}

// A schedule's minute runs once however many servers wake on it: each run is a job_run row unique by
// (job, slot), so the second server's insert takes nothing. Up to a minute: it waits for the next one.
#[test]
fn a_scheduled_minute_is_run_by_one_server_of_several() {
    let mut deployment = Deployment::new("job_schedule");
    deployment.schema(SCHEMA_EMPTY);
    deployment.setting = vec![("schedule.job_run_cleanup", json!("every 1m"))];
    let after = sql("SELECT coalesce(max(id), 0) FROM job_run")[0].clone();
    let _one = deployment.serve(8100);
    let _two = deployment.serve(8101);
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
