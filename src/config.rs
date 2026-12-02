// The settings needed to start an Electron project: these six keys in `.env`, all mandatory.

pub struct Config {
    pub config_postgres_url: String,         // postgres://user:password@host:5432/database
    pub config_token_secret_key: String,     // 32+ characters
    pub config_root_user_password: String,   // 8+ characters
    pub config_is_read_only: bool,           // true on a read replica
    pub config_postgres_schema_path: String, // postgres_schema.json
    pub config_is_pgweb: bool,               // true: PgWeb works, on this machine only
}
