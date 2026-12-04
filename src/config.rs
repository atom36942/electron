// The settings needed to start an Electron project: these eight keys in `.env`, all mandatory.

pub struct Config {
    pub config_postgres_url: String,         // postgres://user:password@host:5432/database
    pub config_token_secret_key: String,     // 32+ characters
    pub config_root_user_password: String,   // 8+ characters
    pub config_is_read_only: bool,           // true on a read replica
    pub config_signup_role: String,          // 2 or 2,3; none: no signup
    pub config_is_behind_proxy: bool,        // true when a proxy (Azure, nginx) stands in front
    pub config_cors_origin: String,          // none, *, or https://app.example.com,https://other.example.com
    pub config_root_page: String,            // none, or the page served at /: api, pgweb, monitor
}
