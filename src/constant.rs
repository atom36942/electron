// Electron's built-in values. Not settings: changing one means a new build.

pub const PORT: u16 = 3000;

// response
pub const RESPONSE_STATUS_OK: u8 = 1;
pub const RESPONSE_STATUS_FAILURE: u8 = 0;

// env
pub const ENV_FILE: &str = ".env";
pub const ENV_KEY_PREFIX: &str = "config_";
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
pub const POSTGRES_DATATYPE: [&str; 7] = ["text", "bigint", "numeric", "boolean", "date", "timestamptz", "jsonb"];
// Every table has these columns; a schema file lists only the table's own.
pub const POSTGRES_COLUMN_BASE: [(&str, &str); 5] = [
    ("id", "bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY"),
    ("created_at", "timestamptz NOT NULL DEFAULT now()"),
    ("created_by_id", "bigint"),
    ("updated_at", "timestamptz"),
    ("updated_by_id", "bigint"),
];

// api
pub const API_METHOD: [&str; 5] = ["GET", "POST", "PUT", "PATCH", "DELETE"];
pub const RATE_LIMIT_CLEANUP_SEC: u64 = 60;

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
