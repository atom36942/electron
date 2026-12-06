// Electron's built-in values, in two sections. 1, Tunable: the few a deployer may change with an
// optional `constant_*` line of `.env`. 2, Fixed: everything else; changing one means a new build.

// ================================================================================================
// 1. Tunable
// ================================================================================================
// A value is here when a deployer has a reason of their own to change it (how long a log is kept,
// how long a login lasts, how much one call may read) and every value of its range is safe. Each
// is declared once, in `tunable!` below: its name, the name the code reads it by, its type, its
// default, its minimum, its maximum and its unit. That one declaration is the default, what
// startup checks a written value against (`load.rs`) and what the code reads (`tuned().<name>`).
// Its key in `.env` is its name in lowercase behind ENV_CONSTANT_KEY_PREFIX
// (`constant_log_retention_day=90`); not written, the default holds.

pub struct Tunable {
    pub name: &'static str,
    pub default: u64,
    pub min: u64,
    pub max: u64,
    pub unit: &'static str,
}

impl Tunable {
    pub fn key(&self) -> String {
        format!("{ENV_CONSTANT_KEY_PREFIX}{}", self.name.to_lowercase())
    }
}

// From the one list: TUNABLE (what startup checks and the documentation lists) and `Tuned` (the
// values the server runs with, each of the type its use needs).
macro_rules! tunable {
    ($($name:ident $field:ident: $kind:ty = $default:literal, $min:literal, $max:literal, $unit:literal;)*) => {
        pub const TUNABLE: &[Tunable] = &[$(Tunable { name: stringify!($name), default: $default, min: $min, max: $max, unit: $unit }),*];

        #[derive(Clone, Copy)]
        pub struct Tuned {
            $(pub $field: $kind),*
        }

        impl Tuned {
            const DEFAULT: Tuned = Tuned { $($field: $default),* };

            // `values`: one for each entry of TUNABLE, in its order, each within its range
            pub fn new(values: &[u64]) -> Tuned {
                let mut values = values.iter();
                Tuned { $($field: values.next().and_then(|value| <$kind>::try_from(*value).ok()).unwrap_or($default)),* }
            }
        }

        #[cfg(test)]
        const TUNABLE_FIELD: &[&str] = &[$(stringify!($field)),*];
    };
}

tunable! {
    // rows of `log_api` older than this are deleted, once at start and then every
    // LOG_RETENTION_CHECK_SEC; it is also the most days a user's usage may cover
    LOG_RETENTION_DAY log_retention_day: i32 = 30, 1, 3650, "days";
    // short on purpose: a token route in `token` mode reads nothing, so a deactivated user, or a role
    // or permission taken away, is stopped when this token ends; the refresh token keeps the login.
    // The longest access token is the shortest refresh token, so the first never outlives the second
    ACCESS_TOKEN_EXPIRE_SEC access_token_expire_sec: u64 = 3600, 300, 86_400, "seconds";
    REFRESH_TOKEN_EXPIRE_SEC refresh_token_expire_sec: u64 = 2_592_000, 86_400, 31_536_000, "seconds";
    // read: the rows one call answers when it names no `limit`, and the most it may ask for (a
    // read of a table, a group, a conversation, an admin's query); startup refuses a default above the most
    READ_LIMIT_DEFAULT read_limit_default: usize = 100, 1, 10_000, "rows";
    READ_LIMIT_MAX read_limit_max: usize = 1000, 1, 10_000, "rows";
    // export: the most rows one file holds, which is also what its `limit` may ask for
    EXPORT_ROW_MAX export_row_max: usize = 1_000_000, 1, 10_000_000, "rows";
    // a create that asks to be written later (`buffer.rs`): how often the rows that wait are
    // written whatever their number, so also the most a killed server loses of them
    OBJECT_BUFFER_FLUSH_SEC object_buffer_flush_sec: u64 = 5, 1, 60, "seconds";
    // a project's static files, all together: they are kept in memory (STATIC_FILE_BYTES_MAX
    // bounds one file)
    STATIC_MB_MAX static_mb_max: usize = 64, 1, 512, "MB";
    // the pool's connections. Its minimum is its default: POSTGRES_SHARED_* of them are the shared
    // lanes, whose sizes were measured together, and the rest serve what needs a connection alone
    // (a transaction, an export, a read not yet known to be quick). So a larger pool only adds
    // connections of the second kind, and a smaller one would leave them too few
    POSTGRES_POOL_SIZE_MAX postgres_pool_size_max: usize = 32, 32, 512, "connections";
    // the largest file a project's route takes as its body (an input of datatype ROUTE_FILE): it
    // is held in memory while the route runs, so it is bounded
    ROUTE_FILE_MB_MAX route_file_mb_max: usize = 10, 1, 100, "MB";
}

// Set once, at startup, before anything reads a value (`tune`, from `start::run`); never changed after.
// Where it was not set (the unit tests), every value is its default.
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
// Not set from outside, each for one of four reasons. It is a name code and files agree on (a
// route, a table, a column, a file, a header, a key of a project's file): changed alone, the two
// no longer meet. It is a format (the datatypes, the kinds of static file, the method codes of
// the log). It guards (the password hash, the least length of a secret, the browser protections,
// PgWeb's hosts, the timeouts that stop a statement): weakened by a line of `.env`, nothing would
// say so. Or other constants are made from it when the program is built, or were measured
// together with it (the shared lanes of the pool, the sizes that are a list's length).

// the words Electron may be started with; each prints and ends: what a start would change in the
// database, what every project inherits, how a project is built, and the three files laid out
pub const COMMAND_SCHEMA_PLAN: &str = "schema-plan";
pub const COMMAND_CORE: &str = "core";
pub const COMMAND_GUIDE: &str = "guide";
pub const COMMAND_FORMAT: &str = "format";
pub const COMMAND_TEST: &str = "test";
// `electron migrate` moves the folder's `access.json` into `api.json` (`migrate.rs`)
pub const COMMAND_MIGRATE: &str = "migrate";
// `electron new <folder>` makes a project instead (`new.rs`); with this word and a URL after the
// folder, the URL is its `config_postgres_url`
pub const COMMAND_NEW: &str = "new";
pub const COMMAND_NEW_POSTGRES_URL: &str = "--postgres-url";
// `electron format` with this word changes nothing: it fails when a file is not in layout
pub const COMMAND_FORMAT_CHECK: &str = "--check";
// the guide's topic that says the layout (a file not in it is a problem of that topic, not the file's)
pub const FORMAT_TOPIC: &str = "start";
// with this word, anywhere, a command that an agent reads answers one JSON object on stdout
// (`command.rs`): a start, `schema-plan`, `format`, `test`, `new`, `migrate`
pub const COMMAND_JSON: &str = "--json";
// `electron guide` by topic: each topic of `GUIDE.md` starts at a heading `## <name> — <line>`;
// this word prints them all
pub const COMMAND_GUIDE_ALL: &str = "all";
pub const GUIDE_TOPIC_HEADING: &str = "\n## ";
pub const GUIDE_TOPIC_SEPARATOR: &str = " — ";
// `electron test` (`test.rs`): the file it reads (never read by a start), the prefix of the
// database it makes beside the one of `.env` and drops at the end (`<prefix><database>_<16 hex>`,
// at most Postgres's 63-byte name), the server's database it makes and drops it from, the address
// it serves on, how long a call may take, how much of an answer a failure shows, the length of a
// test user's generated password, and its exit codes
pub const TESTS_FILE: &str = "tests.json";
pub const TEST_DATABASE_PREFIX: &str = "electron_test_";
pub const TEST_DATABASE_NAME_BYTES_MAX: usize = 63;
pub const TEST_MAINTENANCE_DATABASE: &str = "postgres";
pub const TEST_BIND_ADDRESS: &str = "127.0.0.1";
pub const TEST_CALL_TIMEOUT_SEC: u64 = 60;
pub const TEST_ANSWER_SHOWN_CHARS_MAX: usize = 200;
pub const TEST_PASSWORD_BYTES: usize = 16;
pub const TEST_EXIT_PASSED: i32 = 0;
pub const TEST_EXIT_FAILED: i32 = 1;
pub const TEST_EXIT_NOT_RUN: i32 = 2;
// the hosts `electron test` runs on (`test::local`), with a unix socket's path and no host: it makes
// and drops databases on the server, which must never be a hosted one
pub const TEST_LOCAL_HOST: [&str; 3] = ["localhost", "127.0.0.1", "::1"];
// `electron new` (`new.rs`): without `--postgres-url`, the database is a local one named after the
// folder, on this server; the generated secrets are this many random bytes, written as hex (two
// characters a byte, so each is at least the least length its setting takes: a test holds it)
pub const NEW_POSTGRES_SERVER: &str = "postgresql://localhost";
pub const NEW_TOKEN_SECRET_KEY_BYTES: usize = 32;
pub const NEW_ROOT_USER_PASSWORD_BYTES: usize = 16;
pub const PORT: u16 = 3000;
// The host sets the port through this environment variable (Azure and others do).
pub const PORT_ENV: &str = "PORT";
// Every network interface of the machine, so a host or a container can reach the server.
pub const BIND_ADDRESS: &str = "0.0.0.0";
// A connection that sends no request for this long is closed (also one that is slow to say its
// request); asked to stop, the server waits this long for the requests in progress; and when the
// system lets no connection be taken, it tries again after this.
pub const CONNECTION_IDLE_SEC: u64 = 75;
pub const SHUTDOWN_WAIT_SEC: u64 = 30;
pub const ACCEPT_RETRY_MS: u64 = 50;
// The longest one request may take, its body's arrival included: a file's import and a slow
// upload are the long ones. Past it the caller gets 408 and the work is dropped.
pub const REQUEST_TIMEOUT_SEC: u64 = 330;
// the most of a refusal written by the HTTP layer that is passed on as the message
pub const REFUSAL_BYTES_MAX: usize = 4096;
// The most a request body may hold; a larger one is refused (413).
pub const REQUEST_BODY_BYTES_MAX: usize = 2 * 1024 * 1024;

// response
pub const RESPONSE_STATUS_OK: u8 = 1;
pub const RESPONSE_STATUS_FAILURE: u8 = 0;

// env
pub const ENV_FILE: &str = ".env";
pub const ENV_KEY_PREFIX: &str = "config_";
// the optional keys of `.env`: a tunable constant's name in lowercase behind this
pub const ENV_CONSTANT_KEY_PREFIX: &str = "constant_";
// a project's own settings: a key behind this, accepted only when its program declared it
pub const ENV_APP_KEY_PREFIX: &str = "app_";
// The three files beside `.env`, in the folder Electron is started from.
pub const SCHEMA_FILE: &str = "schema.json";
pub const API_FILE: &str = "api.json";
// the key of an `api.json` entry that says which tables the route reaches (`access.rs`), written
// on exactly the routes that reach tables through it
pub const ACCESS_KEY: &str = "access";
// the file that held those rules before they were entries' keys: a folder holding it stops the
// start, and `electron migrate` moves it into `api.json`
pub const ACCESS_FILE: &str = "access.json";
// everything of a project that is not its tables, its routes or who reaches what; /info sends it whole
pub const META_FILE: &str = "meta.json";
// its one key that Electron reads: the words for codes. Every other key is the project's own.
pub const META_KEY_LABEL: &str = "label";
// it is kept in memory and sent whole by /info: what pages need, not a store
pub const META_BYTES_MAX: usize = 1024 * 1024;
pub const TOKEN_SECRET_KEY_LENGTH_MIN: usize = 32;
pub const ROOT_USER_PASSWORD_LENGTH_MIN: usize = 8;

// postgres
// how many prepared statements one connection keeps (`postgres::kept`)
pub const POSTGRES_STATEMENT_KEPT_MAX: usize = 256;
// how many of the pool's connections are shared by the statements that stand alone
// (`postgres::Shared`): by the ones found by a key, by the ones that write a row, and by the reads
// of a table; the rest of the pool is for what needs a connection alone. And how many statements
// may be in flight on each. Fixed, while the pool's size is tunable: the three were measured
// together, and the pool's least size leaves the rest its connections (a test holds it)
pub const POSTGRES_SHARED_KEYED_MAX: usize = 8;
pub const POSTGRES_SHARED_WRITE_MAX: usize = 8;
pub const POSTGRES_SHARED_READ_MAX: usize = 8;
pub const POSTGRES_SHARED_DEPTH: usize = 32;
// a shared connection with statements in flight that has answered none for this many times what a
// statement usually takes, and this long more, is held up by a slow one: new ones pass it over
pub const POSTGRES_SHARED_SILENT_TIMES: u64 = 8;
// a read shares a connection while its statement usually takes no more than this many times what
// a statement found by its key takes, and this long more; and how many statements are remembered
pub const POSTGRES_SHARED_READ_TIMES: u64 = 2;
pub const POSTGRES_SHARED_READ_MICROS: u64 = 20_000;
pub const POSTGRES_SHARED_READ_KNOWN_MAX: usize = 4096;
pub const POSTGRES_SHARED_SILENT_MICROS: u64 = 10_000;
// how many connections are open before the first request: opening one to a database far away
// takes a dozen trips (encryption, sign-in), which the first callers after a start would wait for
pub const POSTGRES_POOL_WARM: usize = 5;
// and how many more are open and resting for what needs a connection alone, so the first read of
// a table (not yet known to be quick) and the first export do not wait for one to be opened
pub const POSTGRES_POOL_WARM_ALONE: usize = 2;
// a connection that rests is probed after this long, then every POSTGRES_KEEPALIVE_INTERVAL_SEC,
// and is closed after POSTGRES_KEEPALIVE_RETRIES unanswered: a network between the server and
// the database drops what is quiet for minutes without telling either side. What is sent and
// not acknowledged for POSTGRES_UNANSWERED_TIMEOUT_SEC closes it too (Linux), so a dead
// connection fails one request, not every request for a quarter of an hour
pub const POSTGRES_KEEPALIVE_IDLE_SEC: u64 = 60;
pub const POSTGRES_KEEPALIVE_INTERVAL_SEC: u64 = 10;
pub const POSTGRES_KEEPALIVE_RETRIES: u32 = 3;
pub const POSTGRES_UNANSWERED_TIMEOUT_SEC: u64 = 30;
pub const POSTGRES_CONNECT_TIMEOUT_SEC: u64 = 5;
pub const POSTGRES_POOL_WAIT_TIMEOUT_SEC: u64 = 5;
// `GET /health` asks Postgres on connections of its own, apart from the pool: a pool every
// connection of which is busy (slow reads, exports) still has its health answered
pub const POSTGRES_HEALTH_POOL_SIZE: usize = 1;
pub const POSTGRES_READ_ONLY_OPTION: &str = "-c default_transaction_read_only=on";
// What Postgres itself stops on every connection of the server's pool, so no request holds one
// for long: a statement running past its time, one waiting this long for a lock, and a
// transaction left open and idle. Work that is long by nature sets its own time for itself (an
// export, an import, the schema at startup, the log's cleanup).
pub const POSTGRES_STATEMENT_TIMEOUT_SEC: u64 = 30;
pub const POSTGRES_LOCK_TIMEOUT_SEC: u64 = 10;
pub const POSTGRES_IDLE_TRANSACTION_TIMEOUT_SEC: u64 = 60;

// postgres schema
pub const POSTGRES_NAME_LENGTH_MAX: usize = 63;
pub const POSTGRES_SCHEMA_LOCK_ID: i64 = 7_316_101;
pub const POSTGRES_SCHEMA_LOCK_WAIT_SEC: u64 = 300;
pub const POSTGRES_SCHEMA_LOCK_RETRY_MS: u64 = 100;
pub const POSTGRES_DATATYPE: [&str; 14] = ["text", "smallint", "integer", "bigint", "numeric", "double precision", "boolean", "date", "timestamptz", "jsonb", "uuid", "text[]", "integer[]", "bigint[]"];
pub const POSTGRES_DATATYPE_IDENTITY: [&str; 3] = ["smallint", "integer", "bigint"];
pub const POSTGRES_INDEX_METHOD: [&str; 5] = ["btree", "gin", "gist", "hash", "brin"];
// the index that finds rows by a value of its first column: what a parent's column and a
// relation's `to` must lead (`schema::is_found_by`), as they are looked up once per row
pub const POSTGRES_LOOKUP_INDEX_METHOD: &str = "btree";
// A delete always removes the row; a row is kept and switched off with deactivated_at.
pub const POSTGRES_COLUMN_FORBIDDEN: [&str; 2] = ["deleted_at", "deleted_by_id"];

// pages: each at /page/<name>, the ones packed inside the program and the project's own;
// `config_root_page` names the one `/` serves, or ROOT_PAGE_NONE
pub const ROOT_PAGE_NONE: &str = "none";
// a project's own routes (`function/route.rs`, `function/statement.rs`): the folder their statements are in, the keys that
// say a route's work (null on every route of Electron's), the names Electron gives a statement,
// the ids they start at (the ones below are Electron's), the paths they may not be under, and how
// long a statement may be
pub const ROUTE_FOLDER: &str = "sql";
pub const ROUTE_KEY: [&str; 4] = ["sql", "code", "input", "is_one_row"];
pub const ROUTE_CALLER: &str = "caller";
pub const ROUTE_ROLE: &str = "role";
pub const ROUTE_ID_MIN: u32 = 1000;
pub const ROUTE_PATH_TAKEN: [&str; 2] = ["/page/", "/static/"];
pub const ROUTE_SQL_BYTES_MAX: usize = 64 * 1024;
// an input whose value is the request's body as sent (its size: ROUTE_FILE_MB_MAX, tunable), and
// what the API list says such a body is: any bytes
pub const ROUTE_FILE: &str = "file";
// the input that says a JSON body may hold other keys than the ones named
pub const ROUTE_INPUT_OPEN: &str = "*";
pub const ROUTE_FILE_MEDIA: &str = "application/octet-stream";
// a project's jobs (`function/job.rs`): the least seconds between two runs of one, and the first
// number of the lock a server holds in Postgres while it runs one (the second is made from the
// job's name), so of several servers one runs it at a time
pub const JOB_EVERY_SEC_MIN: u64 = 1;
pub const JOB_LOCK_CLASS: i32 = 7_316_102;
// a project's static files (`function/page.rs`): the folder they are in, the file that makes a
// folder of it a page, and what a file may be by its name's ending. All are kept in memory, so
// they are bounded: one file, all together (STATIC_MB_MAX, tunable), how many, and how deep the folders go
pub const STATIC_FOLDER: &str = "static";
pub const PAGE_INDEX: &str = "index.html";
pub const STATIC_KIND: [(&str, &str); 18] = [("html", "text/html; charset=utf-8"), ("css", "text/css; charset=utf-8"), ("js", "text/javascript; charset=utf-8"), ("mjs", "text/javascript; charset=utf-8"), ("json", "application/json"), ("map", "application/json"), ("txt", "text/plain; charset=utf-8"), ("csv", "text/csv; charset=utf-8"), ("svg", "image/svg+xml"), ("png", "image/png"), ("jpg", "image/jpeg"), ("jpeg", "image/jpeg"), ("gif", "image/gif"), ("webp", "image/webp"), ("ico", "image/x-icon"), ("woff2", "font/woff2"), ("woff", "font/woff"), ("ttf", "font/ttf")];
pub const STATIC_FILE_BYTES_MAX: usize = 5 * 1024 * 1024;
// the bytes of one MB: STATIC_MB_MAX is written in MB and compared in bytes
pub const MB_BYTES: usize = 1024 * 1024;
pub const STATIC_FILES_MAX: usize = 2000;
pub const STATIC_DEPTH_MAX: usize = 8;

// users
pub const ROOT_USER_ID: i64 = 1;
pub const ROOT_USER_USERNAME: &str = "admin";
pub const ROOT_USER_ROLE: i16 = 1;
pub const PASSWORD_LENGTH_MIN: usize = 8;
pub const PASSWORD_LENGTH_MAX: usize = 200;
pub const SIGNUP_ROLE_NONE: &str = "none";
// How a password is hashed (Argon2id). A hash carries the values it was made with, so changing
// them here only affects passwords set from then on.
pub const PASSWORD_HASH_MEMORY_KB: u32 = 19 * 1024;
pub const PASSWORD_HASH_ITERATIONS: u32 = 2;
pub const PASSWORD_HASH_PARALLELISM: u32 = 1;
// Each hash being made holds PASSWORD_HASH_MEMORY_KB, so the number made at once is the most memory
// logins can take: 4 x 19 MB. A login beyond that waits its turn.
pub const PASSWORD_HASH_CONCURRENT_MAX: usize = 4;
// The columns Electron or Postgres fills itself, on every table that has them: no route takes one
// from a caller. Everything else a route may or may not read and write is in the `access` key of its `api.json` entry.
pub const SYSTEM_COLUMN: [&str; 5] = ["id", "created_at", "created_by_id", "updated_at", "updated_by_id"];
// Two of them by name: who made a row and who last changed it, set by Electron to the caller.
pub const CREATOR_COLUMN: &str = "created_by_id";
pub const UPDATER_COLUMN: &str = "updated_by_id";
// several rows in the body of an object create or update route: the key they are sent under, and
// how many one call may hold (a file takes more: the import routes)
pub const OBJECT_LIST_KEY: &str = "obj_list";
pub const OBJECT_LIST_MAX: usize = 100;
// a create that asks to be written later (`buffer.rs`): what the caller sends for it; the most a
// table's `buffer_rows` in an entry's `access` may be (that many of its rows waiting are written at
// once; how often they are written whatever their number is OBJECT_BUFFER_FLUSH_SEC, tunable); how
// many one statement writes; the most that may wait in all (a create past it is refused, never
// dropped); and how often the last write is tried as the server stops, with what pause
pub const OBJECT_MODE_KEY: &str = "mode";
pub const OBJECT_MODE_NOW: &str = "now";
pub const OBJECT_MODE_BUFFER: &str = "buffer";
pub const OBJECT_MODE: [&str; 2] = [OBJECT_MODE_NOW, OBJECT_MODE_BUFFER];
// what a create that is written later answers
pub const OBJECT_BUFFERED: &str = "buffered";
pub const OBJECT_BUFFER_ROWS_LIMIT: usize = 10_000;
pub const OBJECT_BUFFER_STATEMENT_ROWS: usize = 1000;
pub const OBJECT_BUFFER_ROWS_MAX: usize = 100_000;
pub const OBJECT_BUFFER_STOP_TRIES: u32 = 3;
pub const OBJECT_BUFFER_STOP_PAUSE_MS: u64 = 1000;
// how many rows one call of an object delete, deactivate or activate route may name: enough for a
// page of selected rows, and never a table (100 of the longest ids are about 2,000 characters of
// a delete's query string)
pub const OBJECT_ID_MAX: usize = 100;
// the key they are named under: in a delete's query string, in a deactivate's or activate's body
pub const OBJECT_ID_KEY: &str = "id";
// The two columns that say a row is switched off, and by whom. Only the routes that switch a row
// off and on write them (object-deactivate, object-activate; for `users` its own routes), so no
// object create, update or import takes either from a caller, on any table.
pub const DEACTIVATED_AT_COLUMN: &str = "deactivated_at";
pub const DEACTIVATED_BY_COLUMN: &str = "deactivated_by_id";
pub const DEACTIVATED_COLUMN: [&str; 2] = [DEACTIVATED_AT_COLUMN, DEACTIVATED_BY_COLUMN];
// the datatype each must have on a table written under an object-deactivate or object-activate route
pub const DEACTIVATED_AT_DATATYPE: &str = "timestamptz";
pub const DEACTIVATED_BY_DATATYPE: &str = "bigint";
// The same for `users`: written when the password changes, when the user's sessions are ended
// (logout), and when the user opens their profile.
// `last_active_at` is written when the profile is opened, at most once in this long: opening it again sooner only reads
pub const USERS_LAST_ACTIVE_SEC: i32 = 60;
pub const USERS_SYSTEM_COLUMN: [&str; 3] = ["password_changed_at", "session_ended_at", "last_active_at"];
// What `access` can never allow on `users` for the two update routes (/my/profile-update,
// /admin/user-update): each has its own route (the login name, the password, the role, the
// permissions, deactivating and activating), so the server does not start when one is allowed there.
pub const USERS_OWN_ROUTE_COLUMN: [&str; 7] = ["username", "password", "role", "permissions", "deactivated_at", "deactivated_by_id", "deactivated_reason"];

// the columns of `users` a token carries: changing one ends the user's tokens on this server (`token::Ended`)
pub const USERS_TOKEN_COLUMN: [&str; 2] = ["role", "permissions"];

// token (how long each lives is tunable: ACCESS_TOKEN_EXPIRE_SEC, REFRESH_TOKEN_EXPIRE_SEC)
// a token made up to this long before a password change or a logout still works: the two clocks
// (the server's, which dates a token, and the database's, which dates the change) differ
pub const TOKEN_CLOCK_TOLERANCE_SEC: u64 = 5;

// log: the lines of `log_api`, held in memory and written together. Set for speed: a few big
// writes instead of many small ones, at the price of losing up to LOG_FLUSH_SEC of lines when the
// server is killed outright.
// written when this many wait, or every LOG_FLUSH_SEC, whichever comes first
pub const LOG_FLUSH_ROWS: usize = 5000;
pub const LOG_FLUSH_SEC: u64 = 5;
// the most lines held while the database cannot be reached; beyond it the oldest are dropped
pub const LOG_BUFFER_ROWS_MAX: usize = 50_000;
pub const LOG_ERROR_LENGTH_MAX: usize = 500;
// rows older than LOG_RETENTION_DAY (tunable) are deleted, once at start and then this often
pub const LOG_RETENTION_CHECK_SEC: u64 = 24 * 3600;
// how many old rows one statement of the cleanup deletes
pub const LOG_RETENTION_BATCH_ROWS: i64 = 10_000;
pub const LOG_TABLE: &str = "log_api";
// the code of each method in `log_api.method`; HEAD is logged as the GET it is answered by
pub const LOG_METHOD: [(&str, i16); 5] = [("GET", 1), ("POST", 2), ("PUT", 3), ("PATCH", 4), ("DELETE", 5)];

// read: a route that reads rows of a table (how many: READ_LIMIT_DEFAULT, READ_LIMIT_MAX, tunable)
// the most conditions one filter may hold, and the most values one list in it
pub const READ_FILTER_MAX: usize = 20;
pub const READ_LIST_MAX: usize = 1000;
// what one read may bring from other tables: this many relations, and for one that takes rows
// this many of them for each row
pub const READ_RELATION_MAX: usize = 5;
pub const READ_RELATION_ROWS_DEFAULT: usize = 10;
pub const READ_RELATION_ROWS_MAX: usize = 100;
// import: a CSV file whose rows are created, changed or removed in one call. The most rows and
// the largest body one call may hold (the body limit of every other route stays as it is), and
// the name of the table the file is loaded into before its rows are written, gone with the call.
pub const IMPORT_ROW_MAX: i64 = 100_000;
pub const IMPORT_BODY_BYTES_MAX: usize = 50 * 1024 * 1024;
pub const IMPORT_TABLE: &str = "electron_import";
// how long one import may run before Postgres stops it
pub const IMPORT_TIMEOUT_SEC: u64 = 300;
// group: rows counted by the values of some columns. How many columns one call groups by, and
// how long it may run before it is stopped (every matching row is read, so it is bounded by time).
pub const GROUP_COLUMN_MAX: usize = 3;
pub const GROUP_TIMEOUT_SEC: u64 = 5;
// export: a read sent as a CSV file (the most rows of one: EXPORT_ROW_MAX, tunable). How the rows
// are passed on (in chunks, a few waiting when the caller is slow), and how long one export may
// run before it is stopped.
pub const EXPORT_CHUNK_BYTES: usize = 65536;
pub const EXPORT_QUEUE_CHUNKS: usize = 16;
pub const EXPORT_TIMEOUT_SEC: u64 = 300;
// how many exports run at once: each holds a connection while its caller reads, and the pool has POSTGRES_POOL_SIZE_MAX
pub const EXPORT_CONCURRENT_MAX: usize = 4;
// how many of those one caller runs at once (the user, or the address without a token), so one
// caller cannot take every turn; and how long an export waits for a caller who stopped reading
// before it is ended and its turn given back
pub const EXPORT_CALLER_MAX: usize = 1;
pub const EXPORT_STALLED_SEC: u64 = 20;
// query: SQL an admin writes, run read-only (`query.rs`). How long a read may run (a file: as any
// export), and the name of the file sent.
pub const QUERY_TIMEOUT_SEC: u64 = 30;
pub const QUERY_FILE_NAME: &str = "query";
// monitor: the reads of the API log (`monitor.rs`). The days a user's usage covers
// when none is named (the most is what the log keeps: LOG_RETENTION_DAY), and how long one read
// of the log or the database may run.
pub const USAGE_DAY_DEFAULT: i32 = 7;
pub const MONITOR_TIMEOUT_SEC: u64 = 10;
// the monitor's views, one a call; the traffic it counts (the last hours) and draws (the last
// days); the most rows a list of it holds; from how long a running query is listed
pub const MONITOR_VIEW: [&str; 5] = ["users", "log_api", "database", "memory", "app"];
pub const MONITOR_LOG_HOUR: i32 = 24;
pub const MONITOR_TIMELINE_DAY: i32 = 7;
pub const MONITOR_ROWS: usize = 20;
pub const MONITOR_LONG_QUERY_SEC: u64 = 5;
// how the users view counts over time (`group`): the step, how far back, and one step
pub const MONITOR_GROUP_NAME: [&str; 3] = [MONITOR_GROUP[0].0, MONITOR_GROUP[1].0, MONITOR_GROUP[2].0];
pub const MONITOR_GROUP: [(&str, &str, &str); 3] = [("day", "6 days", "1 day"), ("week", "11 weeks", "1 week"), ("month", "23 months", "1 month")];
// the memory held is written down this often, and this many times are kept (a day)
pub const MEMORY_SAMPLE_SEC: u64 = 60;
pub const MEMORY_HISTORY_MAX: usize = 1440;
// what no route reads of `users`: `access` must block it, and cannot allow it, wherever `users` is read
pub const USERS_READ_BLOCKED_COLUMN: [&str; 1] = ["password"];
// what a route that shows users to others reads of `users` (a user read or an object read of
// /public and /private, an object read of /my): never a deactivated user (`{t}` is the table's
// name in the statement)
pub const USERS_ACTIVE_ONLY: &str = "{t}.\"deactivated_at\" IS NULL";

// api
pub const API_TITLE: &str = "Electron";
pub const OPENAPI_VERSION: &str = "3.1.0";
pub const API_METHOD: [&str; 5] = ["GET", "POST", "PUT", "PATCH", "DELETE"];
pub const RATE_LIMIT_CLEANUP_SEC: u64 = 60;
// cors: `config_cors_origin` is one of these two words or a list of origins. A browser keeps the
// answer to its question for this long, and a page reads these headers besides the usual ones.
pub const CORS_ORIGIN_NONE: &str = "none";
pub const CORS_ORIGIN_ANY: &str = "*";
pub const CORS_MAX_AGE_SEC: u64 = 600;
pub const CORS_ALLOW_HEADER: &str = "authorization, content-type";
pub const CORS_EXPOSE_HEADER: &str = "retry-after, x-cache, x-request-id";
// every answer carries these, so a browser does not guess a type, show the answer inside another
// site's page, or pass its address on
pub const SECURITY_HEADER: [(&str, &str); 3] = [("x-content-type-options", "nosniff"), ("x-frame-options", "DENY"), ("referrer-policy", "no-referrer")];
// what a page may load, Electron's own and a project's: code and style of its own server (also
// written inside it), images of its own, and calls to any address (the API page's runner sends a
// pasted request anywhere)
pub const PAGE_CONTENT_POLICY: &str = "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; connect-src *; frame-ancestors 'none'; base-uri 'none'; object-src 'none'";
// a JSON answer of this size or more is sent compressed to a caller that reads gzip
pub const COMPRESS_BYTES_MIN: usize = 1024;
// the name of one request, on its answer and in its log line
pub const REQUEST_ID_HEADER: &str = "x-request-id";
// cache: the answers kept in memory. All of them together, as kept (one copy each, gzip where it
// compresses); one alone, as the route made it before gzip (a larger one is not kept); what holds
// each besides its body and key; and the longest a route may keep one.
pub const CACHE_BYTES_MAX: usize = 64 * 1024 * 1024;
pub const CACHE_ANSWER_BYTES_MAX: usize = 1024 * 1024;
pub const CACHE_ITEM_BYTES: usize = 128;
pub const CACHE_TTL_SEC_MAX: u64 = 24 * 3600;
// what an answer taken from the cache carries, so a caller can tell
pub const CACHE_HEADER: &str = "x-cache";
pub const CACHE_HEADER_HIT: &str = "hit";
// Where a proxy writes the address of the caller it received; read only when `config_is_behind_proxy`.
pub const PROXY_ADDRESS_HEADER: &str = "x-forwarded-for";

// pgweb
pub const PGWEB_POOL_SIZE_MAX: usize = 4;
pub const PGWEB_SCHEMA: &str = "public";
// A request that came through a proxy or tunnel carries one of these: internet traffic made to look local.
pub const PGWEB_PROXY_HEADER: [&str; 7] = ["x-forwarded-for", "x-forwarded-host", "x-forwarded-proto", "forwarded", "x-real-ip", "cf-connecting-ip", "true-client-ip"];
pub const PGWEB_HOST: [&str; 3] = ["localhost", "127.0.0.1", "[::1]"];
// What PgWeb says wherever it is not reached on the machine that runs the server: its first
// sentence, which its page knows it by, and the rest with `{port}` the server's own.
pub const PGWEB_LOCAL_ONLY: &str = "PgWeb is a developer tool: it works only on your own machine.";
pub const PGWEB_LOCAL_ONLY_OPEN: &str = "Open it at http://localhost:{port}/page/pgweb on the machine that runs the server.";
pub const PGWEB_QUERY_TIMEOUT_SEC: u64 = 30;
pub const PGWEB_STREAM_TIMEOUT_SEC: u64 = 300;
pub const PGWEB_HEALTH_TIMEOUT_SEC: u64 = 20;
pub const PGWEB_LONG_QUERY_SEC: u64 = 5;
pub const PGWEB_HEALTH_IDLE_TRANSACTION_SEC: u64 = 60;
pub const PGWEB_TOP_ROWS: i64 = 50;
// the table grid
pub const PGWEB_PAGE_ROWS: i64 = 1000;
pub const PGWEB_PAGE_ROWS_MAX: i64 = 5000;
pub const PGWEB_FILTER_MAX: usize = 10;
pub const PGWEB_FILTER_OPERATOR: [&str; 10] = ["=", "<>", ">", "<", ">=", "<=", "LIKE", "ILIKE", "IS NULL", "IS NOT NULL"];
// a grid cell over this size comes as a preview; the page reads the whole row when it needs the value
pub const PGWEB_CUT_BYTES: usize = 16384;
pub const PGWEB_CUT_PREVIEW_CHARS: usize = 1000;
// the SQL console shows at most this many rows and this much data; a download sends every row
pub const PGWEB_RESULT_ROWS_MAX: usize = 10000;
pub const PGWEB_RESULT_BYTES_MAX: usize = 16 * 1024 * 1024;
pub const PGWEB_INSERT_ROWS: usize = 500;
pub const PGWEB_CHUNK_BYTES: usize = 65536;
// a download waits when this many chunks are not yet taken by the browser, so a slow one never fills the memory
pub const PGWEB_STREAM_QUEUE_CHUNKS: usize = 16;

#[cfg(test)]
mod tests {
    use super::*;

    // The code reads a tunable by its name in lowercase, and unset it is its default.
    #[test]
    fn every_tunable_is_read_by_its_name_and_starts_at_its_default() {
        assert_eq!(TUNABLE.iter().map(|tunable| tunable.name.to_lowercase()).collect::<Vec<_>>(), TUNABLE_FIELD);
        for tunable in TUNABLE {
            assert!(tunable.min <= tunable.default && tunable.default <= tunable.max, "{}", tunable.name);
        }
        assert_eq!((tuned().log_retention_day, tuned().refresh_token_expire_sec, tuned().read_limit_max, tuned().static_mb_max), (30, 30 * 24 * 3600, 1000, 64));
        // the values are taken in the order of the list
        let defaults: Vec<u64> = TUNABLE.iter().map(|tunable| tunable.default).collect();
        let tuned = Tuned::new(&[&[90], &defaults[1..]].concat());
        assert_eq!((tuned.log_retention_day, tuned.access_token_expire_sec, tuned.postgres_pool_size_max), (90, 3600, 32));
    }

    // What the documents say of the tunables is the list: the agent guide's table whole, and the
    // project guide's key, default and range; neither lists one more.
    #[test]
    fn the_documents_list_the_tunables_as_they_are() {
        let agents = include_str!("../AGENTS.md");
        let guide = include_str!("../GUIDE.md");
        for tunable in TUNABLE {
            let Tunable { name, default, min, max, unit } = *tunable;
            let key = tunable.key();
            assert!(agents.contains(&format!("| `{name}` | `{key}` | {default} | {min} to {max} | {unit} |")), "AGENTS.md: {name}");
            assert!(guide.contains(&format!("| `{key}` | {default} | {min} to {max} | ")), "GUIDE.md: {key}");
        }
        assert_eq!((agents.matches("| `constant_").count(), guide.matches("| `constant_").count()), (TUNABLE.len(), TUNABLE.len()));
    }

    // The smallest pool still holds every shared lane, the exports that may run at once and the
    // connections kept warm for what needs one alone.
    #[test]
    fn the_smallest_pool_leaves_connections_for_what_needs_one_alone() {
        let pool = TUNABLE.iter().find(|tunable| tunable.name == "POSTGRES_POOL_SIZE_MAX").unwrap();
        assert!(usize::try_from(pool.min).unwrap() >= POSTGRES_SHARED_KEYED_MAX + POSTGRES_SHARED_WRITE_MAX + POSTGRES_SHARED_READ_MAX + EXPORT_CONCURRENT_MAX + POSTGRES_POOL_WARM_ALONE);
    }

    // An access token never outlives its refresh token, whatever the two are set to.
    #[test]
    fn the_longest_access_token_is_no_longer_than_the_shortest_refresh_token() {
        let of = |name: &str| TUNABLE.iter().find(|tunable| tunable.name == name).unwrap();
        assert!(of("ACCESS_TOKEN_EXPIRE_SEC").max <= of("REFRESH_TOKEN_EXPIRE_SEC").min);
    }
}
