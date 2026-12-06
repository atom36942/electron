# settings
One `key=value` per line, no quotes. The eight `config_*` keys: mandatory, non-empty. `constant_*`: optional, from the second table. `app_*`: only when the program declares it, then mandatory (`electron guide code`). Without a `.env` file the keys come from the process environment (how a host passes them), never both.

| Key | Value |
|---|---|
| `config_postgres_url` | `postgres://user:password@host:5432/database`; `?sslmode=require` for a cloud database (encrypted, certificate checked), `disable`, or unset (encrypted when the server offers it). A unix socket: `postgres://%2Ftmp/database` (the folder, `/` written `%2F`), never encrypted: `require` there stops the start |
| `config_token_secret_key` | 32 or more characters; signs the tokens |
| `config_root_user_password` | 8 or more characters; password of `admin` (id 1, role 1) |
| `config_is_read_only` | `false`; `true` only on a read replica: nothing written (403 `nothing is written here (config_is_read_only)`), schema only checked, no job, no log |
| `config_signup_role` | Roles anyone may sign up as (`2`, or `2,3`), each 2 or more, each once; or `none` |
| `config_is_behind_proxy` | `true` behind any proxy (Azure, nginx, one on the same host), else `false` (`electron guide rate-limit`) |
| `config_cors_origin` | `none` (only Electron's own pages call from a browser), `*`, or browser origins allowed to call, comma separated, each once, no path (`https://app.example.com`). No cookies |
| `config_root_page` | What `/` shows: `none` (answers `ok`), `api`, `pgweb`, `monitor`, or a project page |

Port: 3000, or the environment variable `PORT` (1 to 65535).

Tunable constants, written only when another value is needed. The start prints each one not at its default. Every other value is fixed.

| Key | Default | Range | What |
|---|---|---|---|
| `constant_log_retention_day` | 30 | 1 to 3650 | Days a `log_api` row is kept |
| `constant_access_token_expire_sec` | 3600 | 300 to 86400 | Access token lifetime |
| `constant_refresh_token_expire_sec` | 2592000 | 86400 to 31536000 | Refresh token lifetime |
| `constant_read_limit_default` | 100 | 1 to 10000 | Rows a read answers without `limit`; never above the next |
| `constant_read_limit_max` | 1000 | 1 to 10000 | Largest `limit` a read may ask |
| `constant_export_row_max` | 1000000 | 1 to 10000000 | Most rows in one exported file |
| `constant_object_buffer_flush_sec` | 5 | 1 to 60 | Seconds between writes of `mode=buffer` rows |
| `constant_static_mb_max` | 64 | 1 to 512 | MB all of `static/` may hold |
| `constant_postgres_pool_size_max` | 32 | 32 to 512 | Pool connections; more only serve transactions, exports and slow reads |
| `constant_route_file_mb_max` | 10 | 1 to 100 | MB a file body of a project's route may hold |

- You decide: secrets only in `.env` or the host's environment (`config_*`, `app_*`), never in a committed file (`electron new` puts `.env` in `.gitignore`).

Refused at the start: a missing or empty `config_*` key, any other unknown key (the known ones listed), a repeated key, a constant not a whole number in range, `constant_read_limit_default` above `constant_read_limit_max`, `config_is_read_only=false` on a read-only database.
