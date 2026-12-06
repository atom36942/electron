# config

## Settings (`src/config.rs`, `src/load.rs`)
The keys and their values: `electron guide settings`. One name per value: the key is the `Config` field, the error's word, the guide's row.
- `.env` (`ENV_FILE`): the three secrets (`load::KEYS`) and secret `app_` keys; only when it does not exist, the process environment (keys starting `config_`, `app_`). Never both. `settings.json` (`SETTINGS_FILE`): everything else, every key required, read with `core::written` (a repeated key refused). No `.env.example`: `electron new` writes both, `load::settings_default` is the list of Electron's keys and defaults, `electron format` adds a missing one.
- `Config` holds the secrets and the five server settings (`load::SERVER`); derived things live in the code that uses them. `load::check` reads and checks both files, all problems at once; a test fails when a key is not a `Config` field.
- A setting is added only when a deployer must consciously choose it: in `config.rs`, `load.rs` (`SERVER`, `settings_default`) and the guide's table together. Everything else is a constant in `constant.rs`, internal, never named to projects; nothing overrides one except `PORT` and the tunables.
- `server.root_page` `none` answers `ok` at `/`; a packed page is named by its `PAGE_NAME`.
- Project settings (`APP_KEY_PREFIX`, `load::check`; `electron guide code`): not `Config` fields, in either file, never both; kept by key in `AppState.setting`. Never printed (the start says `electron: app settings read (2): <the names>`), sent or logged.
- `config_postgres_url` `sslmode` (`postgres::tls`, for Electron's database and PgWeb's): `require` (encrypted; certificate and name checked against public authorities), `disable`, or unset (when the server offers it). A unix socket has no name to check, so `postgres::Tls` gives it no connector (rustls refuses an empty name, which once stopped every socket URL); `require` with a socket stops the start (`pool_create`).
- `server.is_behind_proxy` (`middleware::caller`, which the rate limit counts by): `false`, the connecting address (a proxy header is ignored); `true`, the last `X-Forwarded-For` entry (the one the proxy added; earlier ones are untrusted).
- `server.is_read_only` true: the schema is only checked, every connection opens read-only. A writing route answers 403 `nothing is written here (server.is_read_only)`: Electron's routes in code before asking Postgres, a route in SQL when Postgres refuses it (before the statement decides anything, its own refusal too). `false` on a read-only database stops startup.

## Limits (`src/constant.rs` `tunable!`, `src/load.rs`)
The `tunable!` list (name, default, range, unit) is the source: what `settings.json` must hold, what startup checks (`TUNABLE`), what code reads, `tuned().<name>`, set once at startup (`constant::tune`); unset (unit tests) every value is its default. No tunable is a `pub const`. The guide's `settings` table lists the same (a test holds it).
- Out of range or not whole stops startup (`'read_limit_max' must be a whole number from 1 to 10000 (rows), got 0`); `read_limit_default` above `read_limit_max` stops it.
- The start prints each non-default (`electron: read_limit_max=500 (rows; default 1000)`).
- Consequences: the API list shows the set `limit` default; usage covers at most `retention_day.log_api` days (fewer than `USAGE_DAY_DEFAULT` when the log keeps fewer); the longest access token equals the shortest refresh token; the pool minimum is its default, since the fixed shared lanes (`POSTGRES_SHARED_*`) are 24 of it.
- Add one only when a deployer has a reason of their own and every value in range is safe: in `tunable!`, this table and the guide's together.
