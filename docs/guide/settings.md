# settings
Three places, one name per value (the same in the file, the errors and `GET /info`):
- `.env`: secrets only. The three `config_*` keys below, plus the project's secret `app_*` keys. One `key=value` per line, no quotes. Never committed (`electron new` puts it in `.gitignore`). Without a `.env` file its keys come from the process environment (how a host passes them; only `config_*` and `app_*` are read there), never both.
- `settings.json`: every other setting, committed. A flat object, every key below required (`electron format` adds a missing Electron key at its default), plus `job_<name>` for each of the project's jobs and its non-secret `app_*` keys.
- `meta.json`: what pages may read, public through `GET /info` (`electron guide meta`).

An `app_*` key is accepted only when the program declares it (`.setting("app_x")`, `electron guide code`), then required, in exactly one of the two files.

`.env`:

| Key | Value |
|---|---|
| `config_postgres_url` | `postgres://user:password@host:5432/database`; `?sslmode=require` for a cloud database (encrypted, certificate checked), `disable`, or unset (encrypted when the server offers it). A unix socket: `postgres://%2Ftmp/database` (the folder, `/` written `%2F`), never encrypted: `require` there stops the start |
| `config_token_secret_key` | 32 or more characters; signs the tokens |
| `config_root_user_password` | 8 or more characters; password of `admin` (id 1, role 1) |

`settings.json`, server:

| Key | Value |
|---|---|
| `is_behind_proxy` | `true` behind any proxy (Azure, nginx, one on the same host), else `false` (`electron guide rate-limit`) |
| `cors_origin` | `"none"` (only Electron's own pages call from a browser), `"*"`, or browser origins allowed to call, comma separated, each once, no path (`"https://app.example.com"`). No cookies |
| `is_read_only` | `false`; `true` only on a read replica: nothing written (403 `nothing is written here (is_read_only)`), schema only checked, no job, no log |
| `signup_role` | Roles anyone may sign up as (`"2"`, or `"2,3"`), each 2 or more, each once; or `"none"` |
| `root_page` | What `/` shows: `"none"` (answers `ok`), `"api"`, `"pgweb"`, `"monitor"`, or a project page |

`settings.json`, limits (whole numbers; the start prints each one not at its default):

| Key | Default | Range | What |
|---|---|---|---|
| `log_retention_day` | 30 | 1 to 3650 | Days a `log_api` row is kept (job `log_cleanup`) |
| `access_token_expire_sec` | 3600 | 300 to 86400 | Access token lifetime |
| `refresh_token_expire_sec` | 2592000 | 86400 to 31536000 | Refresh token lifetime |
| `read_limit_default` | 100 | 1 to 10000 | Rows a read answers without `limit`; never above the next |
| `read_limit_max` | 1000 | 1 to 10000 | Largest `limit` a read may ask |
| `export_row_max` | 1000000 | 1 to 10000000 | Most rows in one exported file |
| `object_buffer_flush_sec` | 5 | 1 to 60 | Seconds between writes of `mode=buffer` rows |
| `static_mb_max` | 64 | 1 to 512 | MB all of `static/` may hold |
| `postgres_pool_size_max` | 32 | 32 to 512 | Pool connections; more only serve transactions, exports and slow reads |
| `route_file_mb_max` | 10 | 1 to 100 | MB a file body of a project's route may hold |

`settings.json`, jobs:

| Key | Value |
|---|---|
| `job_timezone` | Zone of every schedule, one Postgres knows: `"UTC"`, `"Asia/Kolkata"` |
| `job_log_cleanup` | Electron's job: deletes `log_api` rows older than `log_retention_day` and `job_run` rows older than 90 days. `"daily 02:00"` |
| `job_<name>` | One per job of the project (`electron guide code`) |

A schedule: `"off"`, `"every Nm"` (N: 1, 2, 3, 4, 5, 6, 10, 12, 15, 20, 30), `"every Nh"` (N: 1, 2, 3, 4, 6, 8, 12), `"daily HH:MM"`, `"weekly mon,thu HH:MM"`, `"monthly D HH:MM"` (D: 1 to 28). Never two runs of a job at once; with several servers one runs each slot. Every run is a `job_run` row (`status` 1 running, 2 ok, 3 error; `message`). `POST /admin/job-run` `{"job": "<name>"}` runs one now (409 while it runs); `GET /admin/job-read` shows each job's schedule and last runs.

Port: 3000, or the environment variable `PORT` (1 to 65535). Every other value is fixed.

Refused at the start, all at once: a missing or unknown key in either file (the known ones listed), a `.env` key set twice, a value of the wrong kind, a limit out of range, `read_limit_default` above `read_limit_max`, a wrong schedule, an `app_*` key undeclared or in both files, a zone Postgres doesn't know, `is_read_only` false on a read-only database.
