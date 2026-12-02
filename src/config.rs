// The settings needed to start an Electron project. These five, and nothing else.
// Each is a key in `.env` with exactly this name; all are mandatory.

pub struct Config {
    // the one Postgres database: postgres://user:password@host:5432/database
    pub config_postgres_url: String,

    // signs the login tokens: at least 32 characters, random
    pub config_token_secret_key: String,

    // password of the admin user: at least 8 characters
    pub config_root_user_password: String,

    // false: the main database; Electron applies the schema and writes
    // true: a read replica; Electron changes nothing and every connection is read-only
    pub config_is_read_only: bool,

    // path of the JSON file that lists the tables, e.g. postgres_schema.json
    pub config_postgres_schema_path: String,
}
