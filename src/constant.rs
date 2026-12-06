// Every built-in value of Electron. Two sections:
// 1. Tunable: a project sets it in `settings.json`, `<group>.<name>` (list: `electron guide settings`).
// 2. Fixed: changing one means a new build.
// A comment says only what the name does not: why the value, or what it bounds.

// ================================================================================================
// 1. Tunable
// ================================================================================================
// Declared once in `tunable!`: group, name, field: type = default, min, max, unit. `<group>.<name>` is its path in
// `settings.json`; code reads `tuned().<field>`; that line is the default, what startup checks (`load.rs`). Every value in range is safe.

pub struct Tunable {
    pub group: &'static str,
    pub name: &'static str,
    pub default: u64,
    pub min: u64,
    pub max: u64,
    pub unit: &'static str,
}

// makes TUNABLE (what startup checks) and `Tuned` (the values served) from the one list
macro_rules! tunable {
    ($($group:literal $name:literal $field:ident: $kind:ty = $default:literal, $min:literal, $max:literal, $unit:literal;)*) => {
        pub const TUNABLE: &[Tunable] = &[$(Tunable { group: $group, name: $name, default: $default, min: $min, max: $max, unit: $unit }),*];

        #[derive(Clone, Copy)]
        pub struct Tuned {
            $(pub $field: $kind),*
        }

        impl Tuned {
            const DEFAULT: Tuned = Tuned { $($field: $default),* };

            // `values`: one per TUNABLE entry, in order, each in range
            pub fn new(values: &[u64]) -> Tuned {
                let mut values = values.iter();
                Tuned { $($field: values.next().and_then(|value| <$kind>::try_from(*value).ok()).unwrap_or($default)),* }
            }
        }
    };
}

tunable! {
    // min = default: the POSTGRES_SHARED_* lanes were measured at this size; more only adds connections for work alone
    "server" "postgres_pool_size_max" postgres_pool_size_max: usize = 32, 32, 512, "connections";
    "server" "object_buffer_flush_sec" object_buffer_flush_sec: u64 = 5, 1, 60, "seconds"; // also the most a killed server loses
    // short on purpose: a `token`-mode route reads nothing, so a removed role or user stops when it ends.
    // max access = min refresh: an access token never outlives its refresh token (a test holds it)
    "user" "access_token_expire_sec" access_token_expire_sec: u64 = 3600, 300, 86_400, "seconds";
    "user" "refresh_token_expire_sec" refresh_token_expire_sec: u64 = 2_592_000, 86_400, 31_536_000, "seconds";
    "limit" "read_limit_default" read_limit_default: usize = 100, 1, 10_000, "rows"; // never above read_limit_max (startup refuses)
    "limit" "read_limit_max" read_limit_max: usize = 1000, 1, 10_000, "rows";
    "limit" "export_row_max" export_row_max: usize = 1_000_000, 1, 10_000_000, "rows";
    "limit" "static_mb_max" static_mb_max: usize = 64, 1, 512, "MB"; // all static files, held in memory
    "limit" "route_file_mb_max" route_file_mb_max: usize = 10, 1, 100, "MB"; // a file body, held in memory while its route runs
    "retention_day" "log_api" log_api_retention_day: i32 = 30, 1, 3650, "days"; // also the most days a usage read covers
    "retention_day" "job_run" job_run_retention_day: i32 = 90, 1, 3650, "days"; // a running one is never deleted
}

// set once at startup (`start::run`); unset (unit tests) every value is its default
static TUNED: std::sync::OnceLock<Tuned> = std::sync::OnceLock::new();

pub fn tune(tuned: Tuned) {
    let _ = TUNED.set(tuned);
}

pub fn tuned() -> &'static Tuned {
    TUNED.get().unwrap_or(&Tuned::DEFAULT)
}

// ================================================================================================
// 2. Fixed
// ================================================================================================
// Fixed because it is a name code and files share, a format, a guard (a line of `.env` could weaken
// it silently), or measured together with other values.

// --- commands ---
pub const COMMAND_SCHEMA_PLAN: &str = "schema-plan";
pub const COMMAND_CORE: &str = "core";
pub const COMMAND_GUIDE: &str = "guide";
pub const COMMAND_FORMAT: &str = "format";
pub const COMMAND_TEST: &str = "test";
pub const COMMAND_NEW: &str = "new";
pub const COMMAND_NEW_POSTGRES_URL: &str = "--postgres-url";
pub const COMMAND_FORMAT_CHECK: &str = "--check"; // changes nothing; fails when a file is not in layout
pub const FORMAT_TOPIC: &str = "start"; // the guide topic a layout problem points to
pub const COMMAND_JSON: &str = "--json"; // one JSON object on stdout
// `electron guide`: GUIDE.md ends with `Topics:` and one `<name> — <line>` per topic (`docs/guide/<name>.md`)
pub const COMMAND_GUIDE_ALL: &str = "all";
pub const GUIDE_INDEX_HEADING: &str = "\n\nTopics:\n";
pub const GUIDE_TOPIC_SEPARATOR: &str = " — ";

// --- electron test (`test.rs`): database `<prefix><database>_<16 hex>`, made and dropped ---
pub const TESTS_FILE: &str = "tests.json";
pub const TEST_DATABASE_PREFIX: &str = "electron_test_";
pub const TEST_DATABASE_NAME_BYTES_MAX: usize = 63; // Postgres's name limit
pub const TEST_MAINTENANCE_DATABASE: &str = "postgres";
pub const TEST_BIND_ADDRESS: &str = "127.0.0.1";
pub const TEST_CALL_TIMEOUT_SEC: u64 = 60;
pub const TEST_ANSWER_SHOWN_CHARS_MAX: usize = 200;
pub const TEST_PASSWORD_BYTES: usize = 16;
pub const TEST_EXIT_PASSED: i32 = 0;
pub const TEST_EXIT_FAILED: i32 = 1;
pub const TEST_EXIT_NOT_RUN: i32 = 2;
// it makes and drops databases, so never on a hosted server (a unix socket counts as local)
pub const TEST_LOCAL_HOST: [&str; 3] = ["localhost", "127.0.0.1", "::1"];

// --- electron new (`new.rs`): secrets are random bytes as hex, so at least each setting's min length ---
pub const NEW_POSTGRES_SERVER: &str = "postgresql://localhost";
pub const NEW_TOKEN_SECRET_KEY_BYTES: usize = 32;
pub const NEW_ROOT_USER_PASSWORD_BYTES: usize = 16;

// --- server ---
pub const PORT: u16 = 3000;
pub const PORT_ENV: &str = "PORT"; // a host sets the port through it
pub const BIND_ADDRESS: &str = "0.0.0.0";
pub const CONNECTION_IDLE_SEC: u64 = 75; // also closes a connection slow to send its request
pub const SHUTDOWN_WAIT_SEC: u64 = 30; // for requests in progress
pub const ACCEPT_RETRY_MS: u64 = 50; // when the system refuses a new connection
pub const REQUEST_TIMEOUT_SEC: u64 = 330; // body arrival included (imports, slow uploads); then 408
pub const REFUSAL_BYTES_MAX: usize = 4096; // of an HTTP-layer refusal passed on as the message
pub const REQUEST_BODY_BYTES_MAX: usize = 2 * 1024 * 1024; // then 413
pub const RESPONSE_STATUS_OK: u8 = 1;
pub const RESPONSE_STATUS_FAILURE: u8 = 0;

// --- project files ---
pub const ENV_FILE: &str = ".env"; // secrets only
pub const ENV_KEY_PREFIX: &str = "config_";
pub const SETTINGS_FILE: &str = "settings.json"; // every other setting
pub const APP_KEY_PREFIX: &str = "app_"; // the project's own, in either file; accepted only when its program declares it
pub const SCHEMA_FILE: &str = "schema.json";
pub const API_FILE: &str = "api.json";
pub const ACCESS_KEY: &str = "access"; // an object on routes that reach tables, null on every other
pub const META_FILE: &str = "meta.json"; // sent whole by /info
pub const META_KEY_LABEL: &str = "label"; // the only meta key Electron reads
pub const META_BYTES_MAX: usize = 1024 * 1024; // held in memory: what pages need, not a store
pub const TOKEN_SECRET_KEY_LENGTH_MIN: usize = 32;
pub const ROOT_USER_PASSWORD_LENGTH_MIN: usize = 8;

// --- postgres pool ---
pub const POSTGRES_STATEMENT_KEPT_MAX: usize = 256; // prepared statements per connection
// shared lanes (`postgres::Shared`): connections shared by keyed reads, row writes and table reads,
// and statements in flight on each. Measured together; the rest of the pool is for work alone
pub const POSTGRES_SHARED_KEYED_MAX: usize = 8;
pub const POSTGRES_SHARED_WRITE_MAX: usize = 8;
pub const POSTGRES_SHARED_READ_MAX: usize = 8;
pub const POSTGRES_SHARED_DEPTH: usize = 32;
// a lane silent for SILENT_TIMES x the usual time + SILENT_MICROS is held up: new statements skip it
pub const POSTGRES_SHARED_SILENT_TIMES: u64 = 8;
// a read shares a lane while it usually takes <= READ_TIMES x a keyed read + READ_MICROS
pub const POSTGRES_SHARED_READ_TIMES: u64 = 2;
pub const POSTGRES_SHARED_READ_MICROS: u64 = 20_000;
pub const POSTGRES_SHARED_READ_KNOWN_MAX: usize = 4096; // statements whose times are remembered
pub const POSTGRES_SHARED_SILENT_MICROS: u64 = 10_000;
pub const POSTGRES_POOL_WARM: usize = 5; // open before the first request: a far database takes a dozen trips to connect
pub const POSTGRES_POOL_WARM_ALONE: usize = 2; // also open, for the first export or untimed read
// a network drops quiet connections silently: probe after IDLE, every INTERVAL, close after RETRIES;
// unacknowledged sends close after UNANSWERED (Linux). So a dead connection fails one request, not many
pub const POSTGRES_KEEPALIVE_IDLE_SEC: u64 = 60;
pub const POSTGRES_KEEPALIVE_INTERVAL_SEC: u64 = 10;
pub const POSTGRES_KEEPALIVE_RETRIES: u32 = 3;
pub const POSTGRES_UNANSWERED_TIMEOUT_SEC: u64 = 30;
pub const POSTGRES_CONNECT_TIMEOUT_SEC: u64 = 5;
pub const POSTGRES_POOL_WAIT_TIMEOUT_SEC: u64 = 5;
pub const POSTGRES_HEALTH_POOL_SIZE: usize = 1; // its own pool: /health answers when the main pool is full
pub const POSTGRES_READ_ONLY_OPTION: &str = "-c default_transaction_read_only=on";
// set by Postgres on every pool connection so no request holds one long; long work sets its own
pub const POSTGRES_STATEMENT_TIMEOUT_SEC: u64 = 30;
pub const POSTGRES_LOCK_TIMEOUT_SEC: u64 = 10;
pub const POSTGRES_IDLE_TRANSACTION_TIMEOUT_SEC: u64 = 60;

// --- postgres schema ---
pub const POSTGRES_NAME_LENGTH_MAX: usize = 63;
pub const POSTGRES_SCHEMA_LOCK_ID: i64 = 7_316_101;
pub const POSTGRES_SCHEMA_LOCK_WAIT_SEC: u64 = 300;
pub const POSTGRES_SCHEMA_LOCK_RETRY_MS: u64 = 100;
pub const POSTGRES_DATATYPE: [&str; 14] = ["text", "smallint", "integer", "bigint", "numeric", "double precision", "boolean", "date", "timestamptz", "jsonb", "uuid", "text[]", "integer[]", "bigint[]"];
pub const POSTGRES_DATATYPE_IDENTITY: [&str; 3] = ["smallint", "integer", "bigint"];
pub const POSTGRES_INDEX_METHOD: [&str; 5] = ["btree", "gin", "gist", "hash", "brin"];
pub const POSTGRES_LOOKUP_INDEX_METHOD: &str = "btree"; // must lead a parent column and a relation's `to` (looked up per row)
pub const POSTGRES_COLUMN_FORBIDDEN: [&str; 2] = ["deleted_at", "deleted_by_id"]; // a delete removes; deactivated_at switches off

// --- own routes, jobs, static files ---
pub const ROUTE_FOLDER: &str = "sql";
pub const ROUTE_KEY: [&str; 4] = ["sql", "code", "input", "is_one_row"]; // a route's work; null on Electron's
pub const ROUTE_CALLER: &str = "caller";
pub const ROUTE_ROLE: &str = "role";
pub const ROUTE_ID_MIN: u32 = 1000; // below: Electron's
pub const ROUTE_PATH_TAKEN: [&str; 2] = ["/page/", "/static/"];
pub const ROUTE_SQL_BYTES_MAX: usize = 64 * 1024;
pub const ROUTE_FILE: &str = "file"; // input datatype: the body as sent (size: route_file_mb_max)
pub const ROUTE_INPUT_OPEN: &str = "*"; // a JSON body may hold keys not named
pub const ROUTE_FILE_MEDIA: &str = "application/octet-stream";
// --- jobs (`function/job.rs`): schedule in settings.json, each run a row of job_run ---
pub const JOB_LOCK_CLASS: i32 = 7_316_102; // with the job's name: one run at a time, on any server
pub const JOB_RUN_TABLE: &str = "job_run";
pub const JOB_SCHEDULE_OFF: &str = "off";
pub const JOB_EVERY_MINUTE: [u32; 11] = [1, 2, 3, 4, 5, 6, 10, 12, 15, 20, 30]; // divide an hour: the same minutes every hour
pub const JOB_EVERY_HOUR: [u32; 7] = [1, 2, 3, 4, 6, 8, 12]; // divide a day: the same hours every day
pub const JOB_MONTH_DAY_MAX: u32 = 28; // every month has it
pub const JOB_WEEKDAY: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"]; // ISO order, 1 to 7
pub const JOB_STARTED_BY_SCHEDULE: i16 = 1;
pub const JOB_STARTED_BY_MANUAL: i16 = 2;
pub const JOB_STATUS_RUNNING: i16 = 1; // still so after a crash of its server: the next run is not held by it
pub const JOB_STATUS_OK: i16 = 2;
pub const JOB_STATUS_ERROR: i16 = 3;
pub const JOB_MESSAGE_LENGTH_MAX: usize = 2000;
pub const JOB_RUN_SEC_MAX: u64 = 3600; // a job is one run that ends: past this it is stopped, an error; continuous work is a service of its own
pub const JOB_READ_RUNS: i64 = 10; // last runs per job in /admin/job-read
pub const STATIC_FOLDER: &str = "static";
pub const PAGE_INDEX: &str = "index.html"; // makes a folder a page
pub const STATIC_KIND: [(&str, &str); 18] = [("html", "text/html; charset=utf-8"), ("css", "text/css; charset=utf-8"), ("js", "text/javascript; charset=utf-8"), ("mjs", "text/javascript; charset=utf-8"), ("json", "application/json"), ("map", "application/json"), ("txt", "text/plain; charset=utf-8"), ("csv", "text/csv; charset=utf-8"), ("svg", "image/svg+xml"), ("png", "image/png"), ("jpg", "image/jpeg"), ("jpeg", "image/jpeg"), ("gif", "image/gif"), ("webp", "image/webp"), ("ico", "image/x-icon"), ("woff2", "font/woff2"), ("woff", "font/woff"), ("ttf", "font/ttf")];
pub const STATIC_FILE_BYTES_MAX: usize = 5 * 1024 * 1024; // held in memory, as are the next two
pub const MB_BYTES: usize = 1024 * 1024;
pub const STATIC_FILES_MAX: usize = 2000;
pub const STATIC_DEPTH_MAX: usize = 8;

// --- users ---
pub const ROOT_USER_ID: i64 = 1;
pub const ROOT_USER_USERNAME: &str = "admin";
pub const ROOT_USER_ROLE: i16 = 1;
pub const PASSWORD_LENGTH_MIN: usize = 8;
pub const PASSWORD_LENGTH_MAX: usize = 200;
// Argon2id; a hash keeps its own values, so a change affects only passwords set after it
pub const PASSWORD_HASH_MEMORY_KB: u32 = 19 * 1024;
pub const PASSWORD_HASH_ITERATIONS: u32 = 2;
pub const PASSWORD_HASH_PARALLELISM: u32 = 1;
pub const PASSWORD_HASH_CONCURRENT_MAX: usize = 4; // caps login memory at 4 x 19 MB; more wait
pub const SYSTEM_COLUMN: [&str; 5] = ["id", "created_at", "created_by_id", "updated_at", "updated_by_id"]; // filled by Electron or Postgres, never by a caller
pub const CREATOR_COLUMN: &str = "created_by_id";
pub const UPDATER_COLUMN: &str = "updated_by_id";
pub const USERS_LAST_ACTIVE_SEC: i32 = 60; // last_active_at written at most this often
pub const USERS_SYSTEM_COLUMN: [&str; 3] = ["password_changed_at", "session_ended_at", "last_active_at"];
// each has its own route, so `access` may never allow it on the two users update routes
pub const USERS_OWN_ROUTE_COLUMN: [&str; 7] = ["username", "password", "role", "permissions", "deactivated_at", "deactivated_by_id", "deactivated_reason"];
pub const USERS_TOKEN_COLUMN: [&str; 2] = ["role", "permissions"]; // a change ends the user's tokens (`token::Ended`)
pub const USERS_READ_BLOCKED_COLUMN: [&str; 1] = ["password"]; // `access` must block it wherever users is read
pub const USERS_ACTIVE_ONLY: &str = "{t}.\"deactivated_at\" IS NULL"; // users shown to others; `{t}` the table
pub const TOKEN_CLOCK_TOLERANCE_SEC: u64 = 5; // server and database clocks differ

// --- object writes ---
pub const OBJECT_LIST_KEY: &str = "obj_list";
pub const OBJECT_LIST_MAX: usize = 100; // rows per create or update call (import takes more)
pub const OBJECT_MODE_KEY: &str = "mode";
pub const OBJECT_MODE_NOW: &str = "now";
pub const OBJECT_MODE_BUFFER: &str = "buffer";
pub const OBJECT_MODE: [&str; 2] = [OBJECT_MODE_NOW, OBJECT_MODE_BUFFER];
pub const OBJECT_BUFFERED: &str = "buffered";
pub const OBJECT_BUFFER_ROWS_LIMIT: usize = 10_000; // most `buffer_rows` in an access entry
pub const OBJECT_BUFFER_STATEMENT_ROWS: usize = 1000;
pub const OBJECT_BUFFER_ROWS_MAX: usize = 100_000; // waiting in all; past it a create is refused, never dropped
pub const OBJECT_BUFFER_STOP_TRIES: u32 = 3;
pub const OBJECT_BUFFER_STOP_PAUSE_MS: u64 = 1000;
pub const OBJECT_ID_MAX: usize = 100; // ids per delete/deactivate/activate: a page, never a table
pub const OBJECT_ID_KEY: &str = "id";
// written only by the deactivate and activate routes, never by a create, update or import
pub const DEACTIVATED_AT_COLUMN: &str = "deactivated_at";
pub const DEACTIVATED_BY_COLUMN: &str = "deactivated_by_id";
pub const DEACTIVATED_COLUMN: [&str; 2] = [DEACTIVATED_AT_COLUMN, DEACTIVATED_BY_COLUMN];
pub const DEACTIVATED_AT_DATATYPE: &str = "timestamptz";
pub const DEACTIVATED_BY_DATATYPE: &str = "bigint";

// --- log_api: written in batches for speed; a killed server loses up to LOG_FLUSH_SEC ---
pub const LOG_FLUSH_ROWS: usize = 5000;
pub const LOG_FLUSH_SEC: u64 = 5;
pub const LOG_BUFFER_ROWS_MAX: usize = 50_000; // while the database is unreachable; then the oldest drop
pub const LOG_ERROR_LENGTH_MAX: usize = 500;
pub const LOG_RETENTION_BATCH_ROWS: i64 = 10_000; // log_api_cleanup deletes in batches: one huge delete would block vacuum and flood a replica
pub const LOG_TABLE: &str = "log_api";
pub const LOG_METHOD: [(&str, i16); 5] = [("GET", 1), ("POST", 2), ("PUT", 3), ("PATCH", 4), ("DELETE", 5)]; // HEAD logs as GET

// --- read, import, group, export, query ---
pub const READ_FILTER_MAX: usize = 20;
pub const READ_LIST_MAX: usize = 1000; // values in one filter list
pub const READ_RELATION_MAX: usize = 5;
pub const READ_RELATION_ROWS_DEFAULT: usize = 10;
pub const READ_RELATION_ROWS_MAX: usize = 100;
pub const IMPORT_ROW_MAX: i64 = 100_000;
pub const IMPORT_BODY_BYTES_MAX: usize = 50 * 1024 * 1024; // only import; every other route keeps REQUEST_BODY_BYTES_MAX
pub const IMPORT_TABLE: &str = "electron_import"; // temporary, gone with the call
pub const IMPORT_TIMEOUT_SEC: u64 = 300;
pub const GROUP_COLUMN_MAX: usize = 3;
pub const GROUP_TIMEOUT_SEC: u64 = 5; // it reads every matching row, so it is bounded by time
pub const EXPORT_CHUNK_BYTES: usize = 65536;
pub const EXPORT_QUEUE_CHUNKS: usize = 16; // waiting for a slow caller
pub const EXPORT_TIMEOUT_SEC: u64 = 300;
pub const EXPORT_CONCURRENT_MAX: usize = 4; // each holds a pool connection
pub const EXPORT_CALLER_MAX: usize = 1; // per caller, so one cannot take every turn
pub const EXPORT_STALLED_SEC: u64 = 20; // a caller not reading loses its turn
pub const QUERY_TIMEOUT_SEC: u64 = 30;
pub const QUERY_FILE_NAME: &str = "query";

// --- monitor ---
pub const USAGE_DAY_DEFAULT: i32 = 7;
pub const MONITOR_TIMEOUT_SEC: u64 = 10;
pub const MONITOR_VIEW: [&str; 5] = ["users", "log_api", "database", "memory", "app"];
pub const MONITOR_LOG_HOUR: i32 = 24;
pub const MONITOR_TIMELINE_DAY: i32 = 7;
pub const MONITOR_ROWS: usize = 20;
pub const MONITOR_LONG_QUERY_SEC: u64 = 5;
pub const MONITOR_GROUP_NAME: [&str; 3] = [MONITOR_GROUP[0].0, MONITOR_GROUP[1].0, MONITOR_GROUP[2].0];
pub const MONITOR_GROUP: [(&str, &str, &str); 3] = [("day", "6 days", "1 day"), ("week", "11 weeks", "1 week"), ("month", "23 months", "1 month")]; // step, how far back, one step
pub const MEMORY_SAMPLE_SEC: u64 = 60;
pub const MEMORY_HISTORY_MAX: usize = 1440; // a day of samples

// --- HTTP: api, cors, headers, cache ---
pub const API_TITLE: &str = "Electron";
pub const OPENAPI_VERSION: &str = "3.1.0";
pub const API_METHOD: [&str; 5] = ["GET", "POST", "PUT", "PATCH", "DELETE"];
pub const RATE_LIMIT_CLEANUP_SEC: u64 = 60;
pub const CORS_ORIGIN_ANY: &str = "*";
pub const CORS_MAX_AGE_SEC: u64 = 600;
pub const CORS_ALLOW_HEADER: &str = "authorization, content-type";
pub const CORS_EXPOSE_HEADER: &str = "retry-after, x-cache, x-request-id";
pub const SECURITY_HEADER: [(&str, &str); 3] = [("x-content-type-options", "nosniff"), ("x-frame-options", "DENY"), ("referrer-policy", "no-referrer")];
// own code, style and images; calls anywhere (the API page's runner sends a pasted request anywhere)
pub const PAGE_CONTENT_POLICY: &str = "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; connect-src *; frame-ancestors 'none'; base-uri 'none'; object-src 'none'";
pub const COMPRESS_BYTES_MIN: usize = 1024; // gzip a JSON answer from this size
pub const REQUEST_ID_HEADER: &str = "x-request-id";
pub const CACHE_BYTES_MAX: usize = 64 * 1024 * 1024; // all answers as kept (gzip where smaller)
pub const CACHE_ANSWER_BYTES_MAX: usize = 1024 * 1024; // one answer before gzip; larger is not kept
pub const CACHE_ITEM_BYTES: usize = 128; // overhead per answer
pub const CACHE_TTL_SEC_MAX: u64 = 24 * 3600;
pub const CACHE_HEADER: &str = "x-cache";
pub const CACHE_HEADER_HIT: &str = "hit";
pub const PROXY_ADDRESS_HEADER: &str = "x-forwarded-for"; // read only when is_behind_proxy

// --- pgweb ---
pub const PGWEB_POOL_SIZE_MAX: usize = 4;
pub const PGWEB_SCHEMA: &str = "public";
pub const PGWEB_PROXY_HEADER: [&str; 7] = ["x-forwarded-for", "x-forwarded-host", "x-forwarded-proto", "forwarded", "x-real-ip", "cf-connecting-ip", "true-client-ip"]; // any one: not local
pub const PGWEB_HOST: [&str; 3] = ["localhost", "127.0.0.1", "[::1]"];
pub const PGWEB_LOCAL_ONLY: &str = "PgWeb is a developer tool: it works only on your own machine."; // the page knows the refusal by this
pub const PGWEB_LOCAL_ONLY_OPEN: &str = "Open it at http://localhost:{port}/page/pgweb on the machine that runs the server.";
pub const PGWEB_QUERY_TIMEOUT_SEC: u64 = 30;
pub const PGWEB_STREAM_TIMEOUT_SEC: u64 = 300;
pub const PGWEB_HEALTH_TIMEOUT_SEC: u64 = 20;
pub const PGWEB_LONG_QUERY_SEC: u64 = 5;
pub const PGWEB_HEALTH_IDLE_TRANSACTION_SEC: u64 = 60;
pub const PGWEB_TOP_ROWS: i64 = 50;
pub const PGWEB_PAGE_ROWS: i64 = 1000;
pub const PGWEB_PAGE_ROWS_MAX: i64 = 5000;
pub const PGWEB_FILTER_MAX: usize = 10;
pub const PGWEB_FILTER_OPERATOR: [&str; 10] = ["=", "<>", ">", "<", ">=", "<=", "LIKE", "ILIKE", "IS NULL", "IS NOT NULL"];
pub const PGWEB_CUT_BYTES: usize = 16384; // a larger cell comes as a preview
pub const PGWEB_CUT_PREVIEW_CHARS: usize = 1000;
pub const PGWEB_RESULT_ROWS_MAX: usize = 10000; // shown by the console; a download sends all
pub const PGWEB_RESULT_BYTES_MAX: usize = 16 * 1024 * 1024;
pub const PGWEB_INSERT_ROWS: usize = 500;
pub const PGWEB_CHUNK_BYTES: usize = 65536;
pub const PGWEB_STREAM_QUEUE_CHUNKS: usize = 16; // a slow browser never fills memory

#[cfg(test)]
mod tests {
    use super::*;

    // unset, every value is its default; values are taken in the list's order
    #[test]
    fn every_tunable_starts_at_its_default() {
        for tunable in TUNABLE {
            assert!(tunable.min <= tunable.default && tunable.default <= tunable.max, "{}", tunable.name);
        }
        assert_eq!((tuned().log_api_retention_day, tuned().refresh_token_expire_sec, tuned().read_limit_max, tuned().static_mb_max), (30, 30 * 24 * 3600, 1000, 64));
        let defaults: Vec<u64> = TUNABLE.iter().map(|tunable| tunable.default).collect();
        let tuned = Tuned::new(&[&[64], &defaults[1..]].concat());
        assert_eq!((tuned.postgres_pool_size_max, tuned.access_token_expire_sec, tuned.job_run_retention_day), (64, 3600, 90));
    }

    // the settings topic lists every tunable as declared, and no other
    #[test]
    fn the_documents_list_the_tunables_as_they_are() {
        let guide = include_str!("../docs/guide/settings.md");
        for tunable in TUNABLE {
            let Tunable { group, name, default, min, max, .. } = *tunable;
            assert!(guide.contains(&format!("| `{group}.{name}` | {default} | {min} to {max} | ")), "docs/guide/settings.md: {group}.{name}");
        }
    }

    // The smallest pool still holds every shared lane, the exports that may run at once and the
    // connections kept warm for what needs one alone.
    #[test]
    fn the_smallest_pool_leaves_connections_for_what_needs_one_alone() {
        let pool = TUNABLE.iter().find(|tunable| tunable.name == "postgres_pool_size_max").unwrap();
        assert!(usize::try_from(pool.min).unwrap() >= POSTGRES_SHARED_KEYED_MAX + POSTGRES_SHARED_WRITE_MAX + POSTGRES_SHARED_READ_MAX + EXPORT_CONCURRENT_MAX + POSTGRES_POOL_WARM_ALONE);
    }

    // An access token never outlives its refresh token, whatever the two are set to.
    #[test]
    fn the_longest_access_token_is_no_longer_than_the_shortest_refresh_token() {
        let of = |name: &str| TUNABLE.iter().find(|tunable| tunable.name == name).unwrap();
        assert!(of("access_token_expire_sec").max <= of("refresh_token_expire_sec").min);
    }
}
