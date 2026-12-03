// Electron's built-in values. Not settings: changing one means a new build.

pub const PORT: u16 = 3000;
// The host sets the port through this environment variable (Azure and others do).
pub const PORT_ENV: &str = "PORT";
// Every network interface of the machine, so a host or a container can reach the server.
pub const BIND_ADDRESS: &str = "0.0.0.0";
// The most a request body may hold; a larger one is refused (413).
pub const REQUEST_BODY_BYTES_MAX: usize = 2 * 1024 * 1024;

// response
pub const RESPONSE_STATUS_OK: u8 = 1;
pub const RESPONSE_STATUS_FAILURE: u8 = 0;

// env
pub const ENV_FILE: &str = ".env";
pub const ENV_KEY_PREFIX: &str = "config_";
// The two files beside `.env`, in the folder Electron is started from.
pub const SCHEMA_FILE: &str = "schema.json";
pub const API_FILE: &str = "api.json";
pub const TOKEN_SECRET_KEY_LENGTH_MIN: usize = 32;
pub const ROOT_USER_PASSWORD_LENGTH_MIN: usize = 8;

// postgres
pub const POSTGRES_POOL_SIZE_MAX: usize = 20;
pub const POSTGRES_CONNECT_TIMEOUT_SEC: u64 = 5;
pub const POSTGRES_POOL_WAIT_TIMEOUT_SEC: u64 = 5;
pub const POSTGRES_READ_ONLY_OPTION: &str = "-c default_transaction_read_only=on";

// postgres schema
pub const POSTGRES_NAME_LENGTH_MAX: usize = 63;
pub const POSTGRES_SCHEMA_LOCK_ID: i64 = 7_316_101;
pub const POSTGRES_SCHEMA_LOCK_WAIT_SEC: u64 = 300;
pub const POSTGRES_SCHEMA_LOCK_RETRY_MS: u64 = 100;
pub const POSTGRES_DATATYPE: [&str; 14] = ["text", "smallint", "integer", "bigint", "numeric", "double precision", "boolean", "date", "timestamptz", "jsonb", "uuid", "text[]", "integer[]", "bigint[]"];
pub const POSTGRES_DATATYPE_IDENTITY: [&str; 3] = ["smallint", "integer", "bigint"];
pub const POSTGRES_INDEX_METHOD: [&str; 5] = ["btree", "gin", "gist", "hash", "brin"];
// A delete always removes the row; a row is kept and switched off with deactivated_at.
pub const POSTGRES_COLUMN_FORBIDDEN: [&str; 2] = ["deleted_at", "deleted_by_id"];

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
// The `users` columns a user changes themself through /my/profile-update, all text. An allow
// list: a column not here is refused. Add the column to `schema.json` and its name here.
pub const USERS_PROFILE_COLUMN: [&str; 3] = ["name", "email", "mobile"];
// An admin changes every column of `users` through /admin/user-update except these: a
// block list, so a column added to `schema.json` is an admin's to change with no code. What is
// here is set by Electron itself (who changed the row and when, the last activity) or has its own
// route (the password, deactivating and activating, the role and the permissions).
pub const USERS_ADMIN_BLOCKED_COLUMN: [&str; 13] = ["id", "created_at", "created_by_id", "updated_at", "updated_by_id", "deactivated_at", "deactivated_by_id", "deactivated_reason", "password", "password_changed_at", "last_active_at", "role", "permissions"];

// token
// short on purpose: a token route in `token` mode reads nothing, so a deactivated user, or a role
// or permission taken away, is stopped when this token ends; the refresh token keeps the login
pub const ACCESS_TOKEN_EXPIRE_SEC: u64 = 3600;
pub const REFRESH_TOKEN_EXPIRE_SEC: u64 = 30 * 24 * 3600;
// a refresh token made up to this long before a password change still works: the two clocks differ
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
// rows older than this are deleted, once at start and then every LOG_RETENTION_CHECK_SEC
pub const LOG_RETENTION_DAY: i32 = 30;
pub const LOG_RETENTION_CHECK_SEC: u64 = 24 * 3600;
pub const LOG_TABLE: &str = "log_api";
// the code of each method in `log_api.method`; HEAD is logged as the GET it is answered by
pub const LOG_METHOD: [(&str, i16); 5] = [("GET", 1), ("POST", 2), ("PUT", 3), ("PATCH", 4), ("DELETE", 5)];
// what a line holds, as `schema.json` must list it
pub const LOG_COLUMN: [(&str, &str); 8] = [("created_at", "timestamptz"), ("created_by_id", "bigint"), ("api_id", "smallint"), ("method", "smallint"), ("status_code", "smallint"), ("response_time_ms", "integer"), ("ip_address", "text"), ("error", "text")];

// read: a route that reads rows of a table
pub const READ_LIMIT_DEFAULT: usize = 100;
pub const READ_LIMIT_MAX: usize = 1000;
// the most conditions one filter may hold, and the most values one list in it
pub const READ_FILTER_MAX: usize = 20;
pub const READ_LIST_MAX: usize = 1000;
// what one read may bring from other tables: this many relations, and for one that takes rows
// this many of them for each row
pub const READ_RELATION_MAX: usize = 5;
pub const READ_RELATION_ROWS_DEFAULT: usize = 10;
pub const READ_RELATION_ROWS_MAX: usize = 100;
// what a route that reads `users` never answers
pub const USERS_READ_BLOCKED_COLUMN: [&str; 1] = ["password"];

// api
pub const API_TITLE: &str = "Electron";
pub const OPENAPI_VERSION: &str = "3.1.0";
pub const API_METHOD: [&str; 5] = ["GET", "POST", "PUT", "PATCH", "DELETE"];
pub const RATE_LIMIT_CLEANUP_SEC: u64 = 60;
// Where a proxy writes the address of the caller it received; read only when `config_is_behind_proxy`.
pub const PROXY_ADDRESS_HEADER: &str = "x-forwarded-for";

// pgweb
pub const PGWEB_POOL_SIZE_MAX: usize = 4;
pub const PGWEB_SCHEMA: &str = "public";
// A request that came through a proxy or tunnel carries one of these: internet traffic made to look local.
pub const PGWEB_PROXY_HEADER: [&str; 7] = ["x-forwarded-for", "x-forwarded-host", "x-forwarded-proto", "forwarded", "x-real-ip", "cf-connecting-ip", "true-client-ip"];
pub const PGWEB_HOST: [&str; 3] = ["localhost", "127.0.0.1", "[::1]"];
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
