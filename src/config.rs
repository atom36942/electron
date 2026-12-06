// What a start needs: three secrets from `.env`, five settings from `settings.json`; each field named as its key. Trailing comments: example values.

pub struct Config {
    pub config_postgres_url: String,       // postgres://user:password@host:5432/database
    pub config_token_secret_key: String,   // 32+ characters
    pub config_root_user_password: String, // 8+ characters
    pub is_read_only: bool,                // true on a read replica
    pub signup_role: String,               // 2 or 2,3; none: no signup
    pub is_behind_proxy: bool,             // true when a proxy (Azure, nginx) stands in front
    pub cors_origin: String,               // none, *, or https://app.example.com,https://other.example.com
    pub root_page: String,                 // none, or the page served at /: api, pgweb, monitor
}
