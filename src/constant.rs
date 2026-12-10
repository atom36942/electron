// Every built-in value of Electron. Two sections:
// 1. Tunable: a project sets it in `settings.json`, at `<group>.<name>` (list: `electron guide settings`).
// 2. Fixed: changing one means a new build.
// A comment says only what the name does not: why the value, or what it bounds.

// ================================================================================================
// 1. Tunable
// ================================================================================================
// Declared once in `tunable!`: group (`server`, `user`, `limit` or `job.<job>`), name, field: type = default, min, max, unit. `<group>.<name>` is its path in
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
// `checked`: a job in SQL's values, only checked in range here (its statement reads them from its entry), so no field
macro_rules! tunable {
    ($($group:literal $name:literal $field:ident: $kind:ty = $default:literal, $min:literal, $max:literal, $unit:literal;)* checked: $($checked_group:literal $checked_name:literal = $checked_default:literal, $checked_min:literal, $checked_max:literal, $checked_unit:literal;)*) => {
        pub const TUNABLE: &[Tunable] = &[$(Tunable { group: $group, name: $name, default: $default, min: $min, max: $max, unit: $unit },)* $(Tunable { group: $checked_group, name: $checked_name, default: $checked_default, min: $checked_min, max: $checked_max, unit: $checked_unit }),*];

        #[derive(Clone, Copy)]
        pub struct Tuned {
            $(pub $field: $kind),*
        }

        impl Tuned {
            const DEFAULT: Tuned = Tuned { $($field: $default),* };

            // `values`: one per TUNABLE entry, in order, each in range (the checked ones last, not kept)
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
    "limit" "read_answer_mb" read_answer_mb: usize = 16, 1, 256, "MB"; // a read's answer at most: its page ends there, with `after`
    "limit" "export_row_max" export_row_max: usize = 1_000_000, 1, 10_000_000, "rows";
    "limit" "static_mb_max" static_mb_max: usize = 64, 1, 512, "MB"; // all static files, held in memory
    "limit" "route_file_mb_max" route_file_mb_max: usize = 10, 1, 100, "MB"; // a file body, held in memory while its route runs
    "job.log_api_cleanup" "retention_day" log_api_retention_day: i32 = 30, 1, 3650, "days"; // also the most days a usage read covers
    checked:
    "job.job_run_cleanup" "retention_day" = 90, 1, 3650, "days"; // at least a day: longer than any run (JOB_RUN_SEC_MAX)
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
pub const COMMAND_PGWEB: &str = "pgweb";
pub const COMMAND_PGWEB_PORT: &str = "--port";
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
pub const TEST_URL_SCHEME: [&str; 2] = ["postgres://", "postgresql://"]; // `electron test` reads .env's database as a URL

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
pub const REQUEST_TIMEOUT_SEC: u64 = 330; // body arrival included (imports, slow uploads); then 504
pub const REFUSAL_BYTES_MAX: usize = 4096; // of an HTTP-layer refusal passed on as the message
pub const REQUEST_BODY_BYTES_MAX: usize = 2 * 1024 * 1024; // then 413
pub const REQUEST_BODY_MB: usize = REQUEST_BODY_BYTES_MAX / MB_BYTES; // `body_mb` at or under it says nothing
pub const ROUTE_BODY_MB_MAX: usize = IMPORT_BODY_BYTES_MAX / MB_BYTES; // a project's route's `body_mb` at most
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
pub const INFO_BYTES_MAX: usize = 1024 * 1024; // settings.json's `limit`, `label`, `public`, sent by /info: what pages need, not a store
pub const TOKEN_SECRET_KEY_LENGTH_MIN: usize = 32;

// --- postgres pool ---
pub const POSTGRES_STATEMENT_KEPT_MAX: usize = 256; // prepared statements per connection
// shared lanes (`postgres::Shared`): keyed reads, row writes and table reads, each a third of the pool less POSTGRES_POOL_ALONE
// (8 at the smallest pool), DEPTH statements in flight per connection. A larger pool widens them (47 ms away, 1000 callers,
// pool 96: creates 1.95k -> 2.6k/s); depth 128 doubled p99 for no throughput
// Never taken by a lane. Work alone competes for them, each kind capped: exports, imports, groups, reads not timed quick
// (POSTGRES_SHARED_READ_ALONE_MAX); transactions (code and query routes, monitor, users), log and buffer writes and jobs
// (two each while running) take one when free; past POSTGRES_POOL_WAIT_TIMEOUT_SEC waiting, 503
pub const POSTGRES_POOL_ALONE: usize = EXPORT_CONCURRENT_MAX + IMPORT_CONCURRENT_MAX + POSTGRES_POOL_WARM_ALONE;
pub const POSTGRES_SHARED_LANES: usize = 3;
pub const POSTGRES_SHARED_DEPTH: usize = 32;
// a lane silent for SILENT_TIMES x the usual time + SILENT_MICROS is held up: new statements skip it
pub const POSTGRES_SHARED_SILENT_TIMES: u64 = 8;
// a read shares a lane while it usually takes <= READ_TIMES x a keyed read + READ_MICROS
pub const POSTGRES_SHARED_READ_TIMES: u64 = 2;
pub const POSTGRES_SHARED_READ_MICROS: u64 = 20_000;
pub const POSTGRES_SHARED_READ_KNOWN_MAX: usize = 4096; // statements whose times are remembered
pub const POSTGRES_SHARED_READ_ALONE_MAX: usize = 2; // reads not timed quick running alone at once; more share the read lane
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
pub const POSTGRES_HEALTH_POOL_SIZE: usize = 1; // its own pool: /health's check runs when the main pool is full
pub const POSTGRES_READ_ONLY_OPTION: &str = "-c default_transaction_read_only=on";
pub const POSTGRES_TIMEZONE: &str = "UTC"; // of every timed connection: `encode` and `group` read times in it
// set by Postgres on every pool connection so no request holds one long; long work sets its own
pub const POSTGRES_STATEMENT_TIMEOUT_SEC: u64 = 30;
pub const POSTGRES_LOCK_TIMEOUT_SEC: u64 = 10;
pub const POSTGRES_IDLE_TRANSACTION_TIMEOUT_SEC: u64 = 60;

// --- GET /health (`function/health.rs`): one check in the background, every call answered from its last result ---
pub const HEALTH_CHECK_EVERY_SEC: u64 = 1;
pub const HEALTH_CHECK_TIMEOUT_SEC: u64 = 2; // Postgres and Redis together; past it: cannot be reached
pub const HEALTH_LATE_SEC: u64 = 5; // no check ended for this long: the checking stopped, 503
// a check ends within EVERY + TIMEOUT of the last, so only a stopped one is late
const _: () = assert!(HEALTH_CHECK_EVERY_SEC + HEALTH_CHECK_TIMEOUT_SEC < HEALTH_LATE_SEC);

// --- redis: a route's cache or rate limit with `"mode": "redis"` (`redis.rs`) ---
pub const REDIS_URL_SCHEME: [&str; 2] = ["redis://", "rediss://"]; // rediss: TLS (Azure Cache for Redis)
pub const REDIS_CONNECT_TIMEOUT_SEC: u64 = 3;
// one command, waiting for a lost connection to be made again included; past it the route answers 503
pub const REDIS_COMMAND_TIMEOUT_SEC: u64 = 3;
pub const REDIS_RECONNECT_TRY_MAX: usize = 2; // tries per lost connection; the next command tries again
pub const REDIS_KEY_PREFIX_BYTES: usize = 6; // keys start with this many bytes (hex) of a hash of the Postgres server and database
pub const REDIS_HEALTH_TTL_SEC: u64 = 10; // the key /health's check writes (`redis::Redis::check`)

// --- postgres schema ---
pub const POSTGRES_NAME_LENGTH_MAX: usize = 63;
pub const POSTGRES_SCHEMA_LOCK_ID: i64 = 7_316_101;
pub const POSTGRES_SCHEMA_LOCK_WAIT_SEC: u64 = 300;
pub const POSTGRES_SCHEMA_LOCK_RETRY_MS: u64 = 100;
pub const POSTGRES_DATATYPE: [&str; 14] = ["text", "smallint", "integer", "bigint", "numeric", "double precision", "boolean", "date", "timestamptz", "jsonb", "uuid", "text[]", "integer[]", "bigint[]"];
pub const POSTGRES_DATATYPE_IDENTITY: [&str; 3] = ["smallint", "integer", "bigint"];
pub const POSTGRES_INDEX_METHOD: [&str; 5] = ["btree", "gin", "gist", "hash", "brin"];
pub const POSTGRES_LOOKUP_INDEX_METHOD: &str = "btree"; // must lead a parent column and a relation's `to` (looked up per row)
pub const IMPORT_LINE_COLUMN: &str = "electron_line"; // an import's row number, in the file's order
pub const OBJECT_LIST_POSITION_COLUMN: &str = "electron_position"; // an obj_list row's place in the list
pub const ELECTRON_COLUMN: [&str; 2] = [IMPORT_LINE_COLUMN, OBJECT_LIST_POSITION_COLUMN]; // columns Electron adds to a write's rows: never a table's
pub const POSTGRES_COLUMN_FORBIDDEN: [&str; 2] = ["deleted_at", "deleted_by_id"]; // a delete removes; deactivated_at switches off

// --- own routes, jobs, static files ---
pub const ROUTE_FOLDER: &str = "sql";
pub const ROUTE_KEY: [&str; 4] = ["sql", "code", "input", "is_one_row"]; // a route's work; null on Electron's
pub const ROUTE_CALLER: &str = "caller";
pub const ROUTE_ROLE: &str = "role";
pub const ROUTE_ID_MIN: i16 = 1000; // below: Electron's
pub const ROUTE_PATH_TAKEN: [&str; 2] = ["/page/", "/static/"];
pub const ROUTE_SQL_BYTES_MAX: usize = 64 * 1024;
pub const ROUTE_FILE: &str = "file"; // input datatype: the body as sent (size: route_file_mb_max)
pub const ROUTE_INPUT_OPEN: &str = "*"; // a JSON body may hold keys not named
pub const ROUTE_FILE_MEDIA: &str = "application/octet-stream";
// --- jobs (`function/job.rs`): schedule in settings.json, each run a row of job_run ---
pub const JOB_LOCK_CLASS: i32 = 7_316_102; // with the job's name: one run at a time, on any server
pub const JOB_RUN_TABLE: &str = "job_run"; // for Rust lists; SQL names every table as written, as it does `users`
pub const MESSAGE_TABLE: &str = "message"; // Electron's, written by the /my/message-* routes alone
pub const JOB_SCHEDULE_OFF: &str = "off";
pub const JOB_EVERY_MINUTE: [u32; 11] = [1, 2, 3, 4, 5, 6, 10, 12, 15, 20, 30]; // divide an hour: the same minutes every hour
pub const JOB_EVERY_HOUR: [u32; 7] = [1, 2, 3, 4, 6, 8, 12]; // divide a day: the same hours every day
pub const JOB_MONTH_DAY_MAX: u32 = 28; // every month has it
pub const JOB_WEEKDAY: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"]; // ISO order, 1 to 7
pub const JOB_STARTED_BY_SCHEDULE: i16 = 1;
pub const JOB_STARTED_BY_MANUAL: i16 = 2;
pub const JOB_STATUS_RUNNING: i16 = 1; // left so by a crash of its server: a start closes it as an error once the job's lock is free
pub const JOB_STATUS_OK: i16 = 2;
pub const JOB_STATUS_ERROR: i16 = 3;
pub const JOB_MESSAGE_LENGTH_MAX: usize = 2000;
pub const JOB_RUN_SEC_MAX: u64 = 3600; // a job is one run that ends: past this it is stopped, an error; continuous work is a service of its own
pub const JOB_LATE_SEC_MAX: u64 = 300; // a minute the scheduler reaches later than this (the machine slept) is skipped, not caught up
pub const MINUTE_SEC: u64 = 60;
pub const JOB_READ_RUNS: i64 = 10; // last runs per job in /admin/job-read
pub const STATIC_FOLDER: &str = "static";
pub const PAGE_INDEX: &str = "index.html"; // makes a folder a page
pub const HTML_KIND: &str = "text/html; charset=utf-8";
pub const JSON_KIND: &str = "application/json";
pub const STATIC_KIND: [(&str, &str); 18] = [("html", HTML_KIND), ("css", "text/css; charset=utf-8"), ("js", "text/javascript; charset=utf-8"), ("mjs", "text/javascript; charset=utf-8"), ("json", JSON_KIND), ("map", JSON_KIND), ("txt", "text/plain; charset=utf-8"), ("csv", "text/csv; charset=utf-8"), ("svg", "image/svg+xml"), ("png", "image/png"), ("jpg", "image/jpeg"), ("jpeg", "image/jpeg"), ("gif", "image/gif"), ("webp", "image/webp"), ("ico", "image/x-icon"), ("woff2", "font/woff2"), ("woff", "font/woff"), ("ttf", "font/ttf")];
pub const STATIC_KIND_COMPRESSED_ALREADY: [&str; 6] = ["image/png", "image/jpeg", "image/gif", "image/webp", "font/woff2", "font/woff"]; // never gzipped at start: they would not shrink
pub const STATIC_FILE_BYTES_MAX: usize = 5 * 1024 * 1024; // held in memory, as are the next two
pub const MB_BYTES: usize = 1024 * 1024;
pub const KB_BYTES: usize = 1024;
pub const STATIC_FILES_MAX: usize = 2000;
pub const STATIC_DEPTH_MAX: usize = 8;

// --- users ---
pub const ROOT_USER_ID: i64 = 1;
pub const ROOT_USER_USERNAME: &str = "admin";
// a username's length, as schema.json's `users_username_length` holds it (`core::tests`); `electron test` checks its users by it
pub const USERNAME_LENGTH_MIN: usize = 3;
pub const USERNAME_LENGTH_MAX: usize = 100;
pub const ROOT_USER_ROLE: i16 = 1;
pub const PASSWORD_LENGTH_MIN: usize = 8;
pub const PASSWORD_LENGTH_MAX: usize = 200;
pub const PASSWORD_CURRENT_INPUT: &str = "password_current"; // the /my routes changing the login take it beside their own input
// Argon2id; a hash keeps its own values, so a change affects only passwords set after it
pub const PASSWORD_HASH_MEMORY_KB: u32 = 19 * 1024;
pub const PASSWORD_HASH_ITERATIONS: u32 = 2;
pub const PASSWORD_HASH_PARALLELISM: u32 = 1;
pub const PASSWORD_HASH_CONCURRENT_MAX: usize = 4; // caps login memory at 4 x 19 MB; more wait
pub const SYSTEM_COLUMN: [&str; 5] = ["id", "created_at", "created_by_id", "updated_at", "updated_by_id"]; // filled by Electron or Postgres, never by a caller
pub const CREATOR_COLUMN: &str = "created_by_id";
pub const UPDATER_COLUMN: &str = "updated_by_id";
pub const USERS_LAST_ACTIVE_SEC: i32 = 60; // last_active_at written at most this often
pub const USERS_SYSTEM_COLUMN: [&str; 3] = ["password_changed_at", "session", "last_active_at"];
// each has its own route, so `access` may never allow it on the two users update routes
pub const USERS_OWN_ROUTE_COLUMN: [&str; 7] = ["username", "password", "role", "permissions", "deactivated_at", "deactivated_by_id", "deactivated_reason"];
pub const USERS_TOKEN_COLUMN: [&str; 2] = ["role", "permissions"]; // a change ends the user's tokens (`token::Ended`)
pub const USERS_READ_BLOCKED_COLUMN: [&str; 2] = ["password", "session"]; // `access` must block it wherever users is read
pub const USERS_ACTIVE_ONLY: &str = "{t}.\"deactivated_at\" IS NULL"; // users shown to others; `{t}` the table

// --- object writes ---
pub const OBJECT_LIST_KEY: &str = "obj_list";
pub const OBJECT_LIST_MAX: usize = 100; // rows per create or update call (import takes more)
pub const OBJECT_MODE_KEY: &str = "mode";
pub const OBJECT_MODE_NOW: &str = "now";
pub const OBJECT_MODE_BUFFER: &str = "buffer";
pub const OBJECT_MODE: [&str; 2] = [OBJECT_MODE_NOW, OBJECT_MODE_BUFFER];
pub const OBJECT_BUFFERED: &str = "buffered";
// import create's `on_conflict`: a row a unique or exclusion rule refuses stops the import, or is left out and counted
pub const OBJECT_CONFLICT_KEY: &str = "on_conflict";
pub const OBJECT_CONFLICT_REFUSE: &str = "refuse";
pub const OBJECT_CONFLICT_SKIP: &str = "skip";
pub const OBJECT_CONFLICT: [&str; 2] = [OBJECT_CONFLICT_REFUSE, OBJECT_CONFLICT_SKIP];
pub const OBJECT_BUFFER_ROWS_LIMIT: usize = 10_000; // most `buffer_rows` in an access entry
pub const OBJECT_BUFFER_STATEMENT_ROWS: usize = 1000;
pub const OBJECT_BUFFER_ROWS_MAX: usize = 100_000; // waiting in all; past it a create is refused, never dropped
pub const OBJECT_BUFFER_BYTES_MAX: usize = 256 * MB_BYTES; // the same, by the rows' JSON: a few wide rows fill memory first
pub const OBJECT_BUFFER_STOP_TRIES: u32 = 3;
pub const OBJECT_BUFFER_REFUSAL_RESPONSE_TIME_MS: i32 = 0; // a buffered row refused at write time, logged after its call answered
pub const OBJECT_BUFFER_STOP_PAUSE_MS: u64 = 1000;
pub const OBJECT_ID_MAX: usize = 100; // ids per delete/deactivate/activate: a page, never a table
pub const OBJECT_ID_KEY: &str = "id";
pub const OWNER_PATH_MARK: char = '.'; // `owner_column` `assignment_id.course_id.teacher_id`: through parent rows to the caller's column
pub const OWNER_PATH_PARENT_MAX: usize = 3; // parent steps in one owner path: each a join per row checked
pub const OWNER_ANY: &str = "any"; // `owner=any` on a /my read, group or export: the caller's by any owner column; never a column's name
// written only by the deactivate and activate routes, never by a create, update or import
pub const DEACTIVATED_AT_COLUMN: &str = "deactivated_at";
pub const DEACTIVATED_BY_COLUMN: &str = "deactivated_by_id";
pub const DEACTIVATED_COLUMN: [&str; 2] = [DEACTIVATED_AT_COLUMN, DEACTIVATED_BY_COLUMN];
pub const DEACTIVATED_AT_DATATYPE: &str = "timestamptz";
pub const DEACTIVATED_BY_DATATYPE: &str = USER_ID_DATATYPE;
pub const USER_ID_DATATYPE: &str = "bigint"; // a column holding a user's id: an owner, creator or updater

// --- log_api: written in batches for speed; a killed server loses up to LOG_FLUSH_SEC ---
pub const LOG_CHUNK_KB: usize = 256; // lines in COPY's binary form, about 2,500; one COPY each, sent when full
pub const LOG_FLUSH_SEC: u64 = 5;
pub const LOG_BUFFER_MB: usize = 16; // waiting while the database is unreachable or slower than the requests; then the oldest chunk drops
pub const LOG_ERROR_LENGTH_MAX: usize = 500;
pub const LOG_RETENTION_BATCH_ROWS: i64 = 10_000; // log_api_cleanup deletes in batches: one huge delete would block vacuum and flood a replica
pub const LOG_TABLE: &str = "log_api"; // for Rust lists; SQL names every table as written, as it does `users`
pub const LOG_METHOD: [(&str, i16); 5] = [("GET", 1), ("POST", 2), ("PUT", 3), ("PATCH", 4), ("DELETE", 5)]; // HEAD logs as GET
pub const LOG_CHANGE_TABLE: &str = "log_change"; // a row's earlier values, written by the trigger of a table `is_log_change`
pub const LOG_CHANGE_KEY_DATATYPE: &str = "bigint"; // of a logged table's one key column: `log_change.row_id`
pub const LOG_CHANGE_ACTION_UPDATE: i16 = 1;
pub const LOG_CHANGE_ACTION_DELETE: i16 = 2;
pub const LOG_CHANGE_CALLER_SETTING: &str = "electron.caller"; // set for its statement by an object write: the user the trigger writes as created_by_id
pub const LOG_CHANGE_UNCOMPARED: [&str; 2] = ["updated_at", "updated_by_id"]; // an update changing only these changes nothing: not logged

// --- read, import, group, export, query ---
pub const READ_FILTER_MAX: usize = 20;
pub const READ_AFTER_MARK_BYTES: usize = 8; // of the hash binding an `after` to its list (table, order, filter, owner, where)
pub const READ_LIST_MAX: usize = 1000; // values in one filter list
pub const READ_RELATION_MAX: usize = 5;
pub const READ_RELATION_ROWS_DEFAULT: usize = 10;
pub const READ_RELATION_ROWS_MAX: usize = 100;
pub const IMPORT_ROW_MAX: i64 = 100_000;
pub const IMPORT_BODY_BYTES_MAX: usize = 50 * MB_BYTES; // Electron's import routes; also the most a project route's `body_mb` may raise its body to
pub const IMPORT_TABLE: &str = "electron_import"; // temporary, gone with the call
pub const IMPORT_TIMEOUT_SEC: u64 = 300; // the whole import (copy, checks, write), under REQUEST_TIMEOUT_SEC
pub const IMPORT_CONCURRENT_MAX: usize = 2; // each holds a pool connection and its file
pub const IMPORT_CALLER_MAX: usize = 1; // per caller, so one cannot take every turn
pub const IMPORT_ADMIN_KEPT: usize = 1; // of IMPORT_CONCURRENT_MAX, the turns only an /admin import takes
// an import's whole run ends before its request's time does, so it is answered, not cut off
const _: () = assert!(IMPORT_TIMEOUT_SEC < REQUEST_TIMEOUT_SEC);
pub const GROUP_COLUMN_MAX: usize = 3;
pub const GROUP_STEP_MARK: char = ':'; // `created_at:day`: a time column grouped by a step (date_trunc, in POSTGRES_TIMEZONE: Electron's connections are)
pub const GROUP_STEP: [&str; 4] = ["hour", "day", "week", "month"]; // of a timestamptz
pub const GROUP_STEP_DATE: [&str; 3] = ["day", "week", "month"]; // of a date
pub const GROUP_TIMEOUT_SEC: u64 = 5; // it reads every matching row, so it is bounded by time
pub const GROUP_CONCURRENT_MAX: usize = 2; // each holds a pool connection; more wait up to POSTGRES_POOL_WAIT_TIMEOUT_SEC, then 503
pub const EXPORT_CHUNK_BYTES: usize = 65536;
pub const EXPORT_QUEUE_CHUNKS: usize = 16; // waiting for a slow caller
pub const EXPORT_TIMEOUT_SEC: u64 = 300;
pub const EXPORT_CONCURRENT_MAX: usize = 4; // each holds a pool connection
pub const EXPORT_CALLER_MAX: usize = 1; // per caller, so one cannot take every turn
pub const EXPORT_STALLED_SEC: u64 = 20; // a caller not reading loses its turn
pub const EXPORT_RATE_MIN_KB_SEC: usize = 16; // a caller reading slower on average loses its turn
pub const EXPORT_ADMIN_KEPT: usize = 1; // of EXPORT_CONCURRENT_MAX, the turns only an /admin export takes
pub const EXPORT_VALUE_SETTING: &str = "electron.export_value_"; // + number: a value of an export's statement, set for its transaction (COPY takes no parameter)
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
pub const API_METHOD: [&str; 4] = ["GET", "POST", "PUT", "DELETE"]; // every route's, Electron's and a project's; CORS answers these
pub const ENDED_CLEANUP_SEC: u64 = 60; // ended rate-limit windows, expired cache answers and ended users removed this often
pub const RATE_LIMIT_COUNTERS_MAX: usize = 262_144; // callers counted in memory at once (about 100 bytes each); past it a new caller is refused, 503
pub const RATE_LIMIT_SHARD_COUNT: usize = 16; // the counters in parts, each with its own lock and an even part of RATE_LIMIT_COUNTERS_MAX
pub const RATE_LIMIT_WINDOW_SEC_MAX: u64 = 31 * 24 * 60 * 60; // a rate limit window at most 31 days (a month)
pub const CORS_ORIGIN_ANY: &str = "*";
pub const CORS_MAX_AGE_SEC: u64 = 600;
pub const CORS_ALLOW_HEADER: &str = "authorization, content-type";
pub const CORS_EXPOSE_HEADER: &str = "content-disposition, retry-after, x-cache, x-request-id"; // content-disposition: an export's file name
pub const SECURITY_HEADER: [(&str, &str); 3] = [("x-content-type-options", "nosniff"), ("x-frame-options", "DENY"), ("referrer-policy", "no-referrer")];
// own code, style and images; calls anywhere (the API page's runner sends a pasted request anywhere)
pub const PAGE_CONTENT_POLICY: &str = "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; connect-src *; frame-ancestors 'none'; base-uri 'none'; object-src 'none'";
pub const COMPRESS_BYTES_MIN: usize = 1024; // gzip a JSON answer from this size
pub const COMPRESS_INLINE_BYTES_MAX: usize = MB_BYTES; // a larger answer is gzipped on a blocking thread, not a runtime one
pub const REQUEST_ID_HEADER: &str = "x-request-id";
pub const CACHE_BYTES_MAX: usize = 64 * 1024 * 1024; // all answers as kept (gzip where smaller)
pub const CACHE_ANSWER_BYTES_MAX: usize = MB_BYTES; // one answer before gzip; larger is not kept
// the cache's gzip and gunzip run inline: never past what a runtime thread may take
const _: () = assert!(CACHE_ANSWER_BYTES_MAX <= COMPRESS_INLINE_BYTES_MAX);
pub const CACHE_ITEM_BYTES: usize = 128; // overhead per answer
pub const CACHE_SHARD_COUNT: usize = 16; // the memory cache in parts, each with its own lock and an even part of CACHE_BYTES_MAX
pub const CACHE_TTL_SEC_MAX: u64 = 24 * 3600;
pub const CACHE_HEADER: &str = "x-cache";
pub const CACHE_HEADER_HIT: &str = "hit";
pub const PROXY_ADDRESS_HEADER: &str = "x-forwarded-for"; // read only when is_behind_proxy

// --- electron pgweb (`pgweb.rs`): its own listener on this machine only, every path under a per-run token ---
pub const PGWEB_BIND_ADDRESS: &str = "127.0.0.1";
pub const PGWEB_PORT: u16 = 5480; // tried first without --port; taken: any free one
pub const PGWEB_STORED_FILE: &str = "electron/pgweb.json"; // under $XDG_CONFIG_HOME, else ~/.config; mode 0600
pub const PGWEB_STORED_KEYS: [&str; 2] = ["connections", "sql_history"];
pub const PGWEB_STORED_BYTES_MAX: usize = 8 * 1024 * 1024;
pub const PGWEB_TOKEN_BYTES: usize = 16;
pub const PGWEB_API_PATH: &str = "api"; // `/<token>/api`; the page is `/<token>/`
pub const PGWEB_VERSION_MARK: &str = "{{electron_version}}"; // in the page, replaced once at start
pub const PGWEB_POOL_SIZE_MAX: usize = 4; // grid, lists, health; the console has its own connection
pub const PGWEB_POOL_WARM: usize = 2; // opened at connect: a table's columns and rows are read at once
pub const PGWEB_SCHEMA: &str = "public";
pub const PGWEB_QUERY_TIMEOUT_SEC: u64 = 30;
pub const PGWEB_STREAM_TIMEOUT_SEC: u64 = 300;
pub const PGWEB_HEALTH_TIMEOUT_SEC: u64 = 20;
pub const PGWEB_LONG_QUERY_SEC: u64 = 5;
pub const PGWEB_HEALTH_IDLE_TRANSACTION_SEC: u64 = 60;
pub const PGWEB_QUERY_SHOWN_CHARS: usize = 500; // a running query's text in health and server
// health: (watch, upgrade) per signal; counters judged per day, a younger window flagged
pub const PGWEB_CONNECTIONS_PERCENT: (f64, f64) = (60.0, 80.0); // of max_connections
pub const PGWEB_MEMORY_HIT_PERCENT: (f64, f64) = (99.0, 95.0); // below: reads served from RAM
pub const PGWEB_MEMORY_HIT_READS_MIN: f64 = 10000.0; // fewer: not judged
pub const PGWEB_SPILL_BYTES_A_DAY: (f64, f64) = (512.0 * 1024.0 * 1024.0, 5.0 * 1024.0 * 1024.0 * 1024.0); // work_mem spilled to temp files
pub const PGWEB_WAL_PERCENT: (f64, f64) = (50.0, 100.0); // of max_wal_size per checkpoint interval
pub const PGWEB_DAY_SEC: f64 = 86400.0;
pub const POSTGRES_VERSION_STAT_CHECKPOINTER: i64 = 170000; // server_version_num from which pg_stat_checkpointer dates the counters
pub const POSTGRES_VERSION_STAT_WAL: i64 = 140000; // server_version_num from which pg_stat_wal is there
pub const MS_PER_SEC: u64 = 1000;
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
        assert_eq!((tuned.postgres_pool_size_max, tuned.access_token_expire_sec, tuned.log_api_retention_day), (64, 3600, 30));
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

    // The smallest pool still holds every shared lane, the exports and imports that may run at once and the
    // connections kept warm for what needs one alone.
    #[test]
    fn the_smallest_pool_leaves_connections_for_what_needs_one_alone() {
        let pool = TUNABLE.iter().find(|tunable| tunable.name == "postgres_pool_size_max").unwrap();
        assert!(usize::try_from(pool.min).unwrap() >= POSTGRES_SHARED_LANES * 8 + POSTGRES_POOL_ALONE);
    }

    // An access token never outlives its refresh token, whatever the two are set to.
    #[test]
    fn the_longest_access_token_is_no_longer_than_the_shortest_refresh_token() {
        let of = |name: &str| TUNABLE.iter().find(|tunable| tunable.name == name).unwrap();
        assert!(of("access_token_expire_sec").max <= of("refresh_token_expire_sec").min);
    }
}
