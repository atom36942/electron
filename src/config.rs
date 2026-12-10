// What a start needs: three secrets from `.env` (and `config_redis_url`, only when a route keeps its cache or rate limit in Redis), and `settings.json`'s own (non-limit) settings of `server` and `user`; each field named as its key. Trailing comments: example values.

pub struct Config {
    pub config_postgres_url: String,       // postgres://user:password@host:5432/database
    pub config_token_secret_key: String,   // 32+ characters
    pub config_root_user_password: String, // 8+ characters
    pub config_redis_url: Option<String>,  // redis://host:6379 or rediss://:password@host:6380 (TLS)
    pub is_behind_proxy: bool,             // true when a proxy (Azure, nginx) stands in front
    pub cors_origin: Vec<String>,          // [] none, ["*"] any, or ["https://app.example.com"]
    pub is_read_only: bool,                // true on a read replica
    pub root_page: Option<String>,         // the page served at /: api (default), monitor, a project's; None (null) answers ok
    pub is_pgweb: bool,                    // PgWeb at /page/pgweb, only for callers on this machine (never behind a proxy)
    pub timezone: String,                  // UTC, Asia/Kolkata: every schedule's zone
    pub signup_role: Vec<i16>,             // [2] or [2, 3]; [] no signup
}
