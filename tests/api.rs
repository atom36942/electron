// Starts the built server and calls it, as a client and a deployer would.
// It uses the database of the project's `.env`, which must be a throwaway one, never a real one.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

const START_TIMEOUT_SEC: u64 = 10;
const TOKEN_SECRET_KEY: &str = "0123456789abcdef0123456789abcdef";
const ROOT_USER_PASSWORD: &str = "password-1";

struct Server(Child);

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn wait_until_listening(port: u16) {
    let deadline = Instant::now() + Duration::from_secs(START_TIMEOUT_SEC);
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < deadline, "the server did not start within {START_TIMEOUT_SEC} seconds: is .env present and Postgres running?");
        std::thread::sleep(Duration::from_millis(50));
    }
}

// One request; returns the status code and the body exactly as sent.
fn request(port: u16, method: &str, path: &str) -> (u16, String) {
    send(port, method, path, &[], "")
}

fn send(port: u16, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> (u16, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("the server accepts a connection");
    let extra: String = headers.iter().map(|(name, value)| format!("{name}: {value}\r\n")).collect();
    write!(stream, "{method} {path} HTTP/1.1\r\nHost: localhost\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    let (head, body) = response.split_once("\r\n\r\n").expect("a response has a head and a body");
    (head.split(' ').nth(1).expect("a status code").parse().expect("a numeric status code"), body.to_string())
}

// One PgWeb action, sent as its page sends it; returns the status code and the answer as JSON.
fn pgweb(port: u16, body: Value) -> (u16, Value) {
    let (code, text) = send(port, "POST", "/pgweb", &[("Content-Type", "application/json")], &body.to_string());
    (code, serde_json::from_str(&text).expect("a JSON answer"))
}

fn postgres_url() -> String {
    let text = std::fs::read_to_string(".env").expect("the project's .env");
    text.lines().find_map(|line| line.strip_prefix("config_postgres_url=")).expect("config_postgres_url in .env").trim().to_string()
}

// Runs SQL on the test database and returns the first column of each row as text.
fn sql(query: &str) -> Vec<String> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    runtime.block_on(async {
        let (client, connection) = tokio_postgres::connect(&postgres_url(), tokio_postgres::NoTls).await.expect("the test database answers");
        tokio::spawn(connection);
        let rows = client.simple_query(query).await.expect("the query runs");
        rows.iter().filter_map(|message| if let tokio_postgres::SimpleQueryMessage::Row(row) = message { Some(row.get(0).unwrap_or("").to_string()) } else { None }).collect()
    })
}

// A deployment in its own empty folder: no .env there, so the settings come from the environment.
struct Deployment {
    folder: PathBuf,
    is_read_only: bool,
    is_pgweb: bool,
}

impl Deployment {
    fn new(name: &str) -> Deployment {
        let folder = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
        // Empty on every run: a file left by an earlier run would change the result.
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        Deployment { folder, is_read_only: false, is_pgweb: true }
    }

    fn schema(&self, text: &str) {
        std::fs::write(self.folder.join("schema.json"), text).unwrap();
    }

    fn command(&self, postgres_url: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_electron"));
        command
            .current_dir(&self.folder)
            .env_clear()
            .env("config_postgres_url", postgres_url)
            .env("config_token_secret_key", TOKEN_SECRET_KEY)
            .env("config_root_user_password", ROOT_USER_PASSWORD)
            .env("config_is_read_only", self.is_read_only.to_string())
            .env("config_postgres_schema_path", "schema.json")
            .env("config_is_pgweb", self.is_pgweb.to_string());
        command
    }

    // Starts and waits until it listens; it stops when the returned value is dropped.
    fn serve(&self, port: u16) -> Server {
        let child = self.command(&postgres_url()).env("PORT", port.to_string()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().expect("the server binary starts");
        let server = Server(child);
        wait_until_listening(port);
        server
    }

    // Starts, waits until it listens, then stops it: startup succeeded.
    fn starts(&self, port: u16) {
        self.serve(port);
    }

    // Runs to its end: for a startup that must stop.
    fn stops(&self, postgres_url: &str) -> (Option<i32>, String) {
        let Output { status, stderr, .. } = self.command(postgres_url).output().expect("the server binary starts");
        (status.code(), String::from_utf8_lossy(&stderr).to_string())
    }
}

#[test]
fn routes_answer() {
    const PORT: u16 = 8052;
    let child = Command::new(env!("CARGO_BIN_EXE_electron")).env("PORT", PORT.to_string()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().expect("the server binary starts");
    let _server = Server(child);
    wait_until_listening(PORT);
    assert_eq!(request(PORT, "GET", "/"), (200, r#"{"status":1,"message":"ok"}"#.to_string()));
    assert_eq!(request(PORT, "GET", "/health"), (200, r#"{"status":1,"message":"ok"}"#.to_string()));
    // Every failure has the same shape.
    assert_eq!(request(PORT, "GET", "/nothing"), (404, r#"{"status":0,"message":"route not found"}"#.to_string()));
    assert_eq!(request(PORT, "POST", "/health"), (405, r#"{"status":0,"message":"method not allowed"}"#.to_string()));
}

#[test]
fn unreachable_postgres_stops_startup() {
    let deployment = Deployment::new("unreachable");
    deployment.schema(r#"[{"name": "electron_test_none", "column": [{"name": "name", "datatype": "text", "null": false}]}]"#);
    let (code, message) = deployment.stops("postgres://localhost:1/nothing");
    assert_eq!(code, Some(1));
    assert!(message.contains("electron: postgres cannot be reached"), "got: {message}");
}

#[test]
fn schema_file_problems_stop_startup() {
    let deployment = Deployment::new("schema_file");
    let (code, message) = deployment.stops(&postgres_url());
    assert_eq!(code, Some(1));
    assert!(message.contains("'config_postgres_schema_path': file 'schema.json' cannot be read"), "got: {message}");

    deployment.schema(r#"[{"name": "electron_test_none", "column": [{"name": "name", "datatype": "text"}]}]"#);
    let (code, message) = deployment.stops(&postgres_url());
    assert_eq!(code, Some(1));
    assert!(message.contains("'schema.json' is not a valid schema: missing field `null`"), "got: {message}");

    deployment.schema(r#"[{"name": "electron_test_none", "column": [{"name": "name", "datatype": "varchar", "null": false}]}]"#);
    let (code, message) = deployment.stops(&postgres_url());
    assert_eq!(code, Some(1));
    assert!(message.contains("datatype 'varchar' must be one of"), "got: {message}");
    assert_eq!(sql("SELECT to_regclass('electron_test_none')::text IS NULL"), ["t"]);
}

#[test]
fn schema_is_applied_and_only_adds() {
    const PORT: u16 = 8053;
    const COLUMNS: &str = "SELECT string_agg(column_name || ' ' || data_type || ' ' || is_nullable, ', ' ORDER BY ordinal_position) FROM information_schema.columns WHERE table_name = 'electron_test_apply'";
    sql("DROP TABLE IF EXISTS electron_test_apply, electron_test_replica");
    let mut deployment = Deployment::new("schema_apply");

    // A missing table is created with the base columns and its own.
    deployment.schema(r#"[{"name": "electron_test_apply", "column": [{"name": "name", "datatype": "text", "null": false}]}]"#);
    deployment.starts(PORT);
    let created = "id bigint NO, created_at timestamp with time zone NO, created_by_id bigint YES, updated_at timestamp with time zone YES, updated_by_id bigint YES, name text NO";
    assert_eq!(sql(COLUMNS), [created]);

    // Starting again changes nothing, and rows are kept.
    sql("INSERT INTO electron_test_apply (name) VALUES ('first')");
    deployment.starts(PORT);
    assert_eq!(sql(COLUMNS), [created]);
    assert_eq!(sql("SELECT id::text || ' ' || name FROM electron_test_apply"), ["1 first"]);

    // A missing column is added; a column the schema no longer lists is left alone.
    deployment.schema(r#"[{"name": "electron_test_apply", "column": [{"name": "joined_at", "datatype": "timestamptz", "null": true}]}]"#);
    deployment.starts(PORT);
    assert_eq!(sql(COLUMNS), [format!("{created}, joined_at timestamp with time zone YES")]);

    // A column that exists with another datatype or null rule stops startup, and nothing is applied.
    deployment.schema(r#"[{"name": "electron_test_apply", "column": [{"name": "name", "datatype": "bigint", "null": true}, {"name": "extra", "datatype": "text", "null": true}]}]"#);
    let (code, message) = deployment.stops(&postgres_url());
    assert_eq!(code, Some(1));
    assert!(message.contains("table 'electron_test_apply' column 'name' is (text, null: false) in the database but (bigint, null: true) in the schema"), "got: {message}");
    assert_eq!(sql(COLUMNS), [format!("{created}, joined_at timestamp with time zone YES")]);

    // Read-only: the schema is skipped, so a new table is not created.
    deployment.is_read_only = true;
    deployment.schema(r#"[{"name": "electron_test_replica", "column": [{"name": "name", "datatype": "text", "null": false}]}]"#);
    deployment.starts(PORT);
    assert_eq!(sql("SELECT to_regclass('electron_test_replica')::text IS NULL"), ["t"]);

    sql("DROP TABLE IF EXISTS electron_test_apply, electron_test_replica");
}

const SCHEMA_NONE: &str = r#"[{"name": "electron_test_pgweb", "column": [{"name": "name", "datatype": "text", "null": false}]}]"#;

#[test]
fn pgweb_page_and_first_actions() {
    const PORT: u16 = 8054;
    sql("DROP TABLE IF EXISTS electron_test_pgweb");
    let deployment = Deployment::new("pgweb");
    deployment.schema(SCHEMA_NONE);
    let _server = deployment.serve(PORT);

    // The page is served as it is in the repo; no other page exists.
    let (code, page) = request(PORT, "GET", "/page/pgweb");
    assert_eq!(code, 200);
    assert_eq!(page, include_str!("../src/pgweb.html"));
    assert_eq!(request(PORT, "GET", "/page/nothing"), (404, r#"{"status":0,"message":"page not found"}"#.to_string()));

    // Only its own page on this machine may call it.
    assert_eq!(send(PORT, "POST", "/pgweb", &[], r#"{"action":"schema"}"#), (415, r#"{"status":0,"message":"pgweb requires Content-Type: application/json"}"#.to_string()));
    assert_eq!(send(PORT, "POST", "/pgweb", &[("Content-Type", "application/json"), ("X-Forwarded-For", "1.2.3.4")], r#"{"action":"schema"}"#).0, 403);
    assert_eq!(send(PORT, "POST", "/pgweb", &[("Content-Type", "application/json"), ("Origin", "http://evil.example")], r#"{"action":"schema"}"#).0, 403);

    // Nothing works before connecting, and a wrong URL does not connect.
    assert_eq!(pgweb(PORT, json!({"action": "schema"})), (400, json!({"status": 0, "message": "not_connected"})));
    assert_eq!(pgweb(PORT, json!({"action": "connect"})), (400, json!({"status": 0, "message": "dsn is required"})));
    assert_eq!(pgweb(PORT, json!({"action": "connect", "dsn": "postgres://localhost:1/nothing"})).0, 400);
    assert_eq!(pgweb(PORT, json!({"action": "nothing"})), (400, json!({"status": 0, "message": "invalid action: nothing"})));
    assert_eq!(pgweb(PORT, json!({"action": "schema"})).1["message"], "not_connected");

    // connect answers with the tree; schema and info then work.
    let database = sql("SELECT current_database()").remove(0);
    let (code, answer) = pgweb(PORT, json!({"action": "connect", "dsn": postgres_url()}));
    assert_eq!(code, 200, "{answer}");
    assert_eq!(answer["message"]["database"], database);
    assert!(answer["message"]["version"].as_str().unwrap().starts_with("PostgreSQL "));
    let tables = |answer: &Value| answer["message"]["tree"]["public"]["table"].as_array().unwrap().clone();
    assert!(tables(&answer).contains(&json!({"name": "electron_test_pgweb"})));
    let (code, again) = pgweb(PORT, json!({"action": "schema"}));
    assert_eq!((code, &again), (200, &answer));

    let (code, info) = pgweb(PORT, json!({"action": "info"}));
    assert_eq!(code, 200, "{info}");
    let message = &info["message"];
    assert_eq!(message["database"], database);
    assert_eq!(message["schema_scope"], "public");
    assert_eq!(message["tables"].as_u64().unwrap(), tables(&answer).len() as u64);
    assert!(message["database_size_bytes"].as_u64().unwrap() > 0);
    assert!(message["tables_size_bytes"].is_string());
    assert_eq!(message["connection_url"], answer["message"]["connection_url"]);

    // disconnect closes it.
    assert_eq!(pgweb(PORT, json!({"action": "disconnect"})), (200, json!({"status": 1, "message": {}})));
    assert_eq!(pgweb(PORT, json!({"action": "info"})).1["message"], "not_connected");
    sql("DROP TABLE IF EXISTS electron_test_pgweb");
}

#[test]
fn pgweb_is_refused_when_disabled() {
    const PORT: u16 = 8055;
    let mut deployment = Deployment::new("pgweb_disabled");
    deployment.is_pgweb = false;
    deployment.schema(r#"[{"name": "electron_test_pgweb_off", "column": [{"name": "name", "datatype": "text", "null": false}]}]"#);
    let _server = deployment.serve(PORT);
    assert_eq!(pgweb(PORT, json!({"action": "schema"})), (404, json!({"status": 0, "message": "pgweb is disabled; set config_is_pgweb=true to use it locally"})));
    sql("DROP TABLE IF EXISTS electron_test_pgweb_off");
}
