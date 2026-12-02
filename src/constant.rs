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
