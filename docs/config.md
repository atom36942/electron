# config

## Settings (`src/config.rs`, `src/load.rs`)
The eight settings and their values: `electron guide settings`.
- `Config` holds exactly the settings needed to start, each field named as its `.env` key; derived things live in the code that uses them. `load.rs` reads and checks; a test fails when a key is not a `Config` field. Code reads `config.<key>`.
- Source: `.env` in the start folder; only when it does not exist, the process environment (keys starting `config_`, `constant_`, `app_`). Never both. No `.env.example`: the guide's table, `config.rs` and the tunables table are the list.
- A one-line value goes in `.env`; structured values are the three JSON files (`SCHEMA_FILE`, `API_FILE`, `META_FILE`).
- A setting is added only when a deployer must consciously choose it, in `config.rs`, `load.rs` and the guide's table together. Everything else is a constant in `constant.rs`; nothing overrides one except `PORT` and the tunables. `constant.rs` holds every value a later version may change (limits, lifetimes, sizes, lists such as `SYSTEM_COLUMN`), with its unit; not messages, and not Electron's fixed names (its `electron_*` guards, the token format).
- `config_root_page` `none` answers `ok` at `/`; a packed page is named by its `PAGE_NAME`.
- Project settings (`ENV_APP_KEY_PREFIX`, `load::check`; `electron guide code`): not `Config` fields; kept by key in `AppState.setting`. Never printed (the start says `electron: app settings read (2): <the names>`), sent or logged.
- `config_postgres_url` `sslmode` (`postgres::tls`, for Electron's database and PgWeb's): `require` (encrypted; certificate and name checked against public authorities), `disable`, or unset (when the server offers it). A unix socket has no name to check, so `postgres::Tls` gives it no connector (rustls refuses an empty name, which once stopped every socket URL); `require` with a socket stops the start (`pool_create`).
- `config_is_behind_proxy` (`middleware::caller`, which the rate limit counts by): `false`, the connecting address (a proxy header is ignored); `true`, the last `X-Forwarded-For` entry (the one the proxy added; earlier ones are untrusted).
- `config_is_read_only=true`: the schema is only checked, every connection opens read-only. A writing route answers 403 `nothing is written here (config_is_read_only)`: Electron's routes in code before asking Postgres, a route in SQL when Postgres refuses it (before the statement decides anything, its own refusal too). `false` on a read-only database stops startup.

## Tunable constants (`src/constant.rs`, `src/load.rs`)
`constant.rs` has two sections: Tunable (settable from `.env`) and Fixed (everything else: names code and files share, formats, values that guard, values others are derived from or measured with).
| Constant | `.env` key | Default | Range | Unit |
|---|---|---|---|---|
| `LOG_RETENTION_DAY` | `constant_log_retention_day` | 30 | 1 to 3650 | days |
| `ACCESS_TOKEN_EXPIRE_SEC` | `constant_access_token_expire_sec` | 3600 | 300 to 86400 | seconds |
| `REFRESH_TOKEN_EXPIRE_SEC` | `constant_refresh_token_expire_sec` | 2592000 | 86400 to 31536000 | seconds |
| `READ_LIMIT_DEFAULT` | `constant_read_limit_default` | 100 | 1 to 10000 | rows |
| `READ_LIMIT_MAX` | `constant_read_limit_max` | 1000 | 1 to 10000 | rows |
| `EXPORT_ROW_MAX` | `constant_export_row_max` | 1000000 | 1 to 10000000 | rows |
| `OBJECT_BUFFER_FLUSH_SEC` | `constant_object_buffer_flush_sec` | 5 | 1 to 60 | seconds |
| `STATIC_MB_MAX` | `constant_static_mb_max` | 64 | 1 to 512 | MB |
| `POSTGRES_POOL_SIZE_MAX` | `constant_postgres_pool_size_max` | 32 | 32 to 512 | connections |
| `ROUTE_FILE_MB_MAX` | `constant_route_file_mb_max` | 10 | 1 to 100 | MB |

- Key: `constant_` + the lowercase name. Out of range stops startup (`'constant_read_limit_max' must be a whole number from 1 to 10000 (rows), got '0'`); an unknown `constant_*` key stops it and lists the known ones; `READ_LIMIT_DEFAULT` above `READ_LIMIT_MAX` stops it. Said with the settings' problems, at once.
- Declared once in `tunable!` (name, default, range, unit): that list is the default, what startup checks (`TUNABLE`) and what code reads, `tuned().<lowercase name>`, set once at startup (`constant::tune`); unset (unit tests) every value is its default. No tunable is a `pub const`. Tests hold this table and the guide's to the list.
- The start prints each non-default (`electron: constant_read_limit_max=500 (rows; default 1000)`).
- Consequences: the API list shows the set `limit` default; usage covers at most `LOG_RETENTION_DAY` days (fewer than `USAGE_DAY_DEFAULT` when the log keeps fewer); the longest access token equals the shortest refresh token; the pool minimum is its default, since the fixed shared lanes (`POSTGRES_SHARED_*`) are 24 of it.
- Add one only when a deployer has a reason of their own and every value in range is safe: in `tunable!`, this table and the guide's together.
