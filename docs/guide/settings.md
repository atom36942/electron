# settings
Three places, one name per value (the same in the file, the errors and `GET /info`):
- `.env`: secrets only. The three `config_*` keys below, plus the project's secret `app_*` keys. One `key=value` per line, no quotes. Never committed (`electron new` puts it in `.gitignore`). Without a `.env` file its keys come from the process environment (how a host passes them; only `config_*` and `app_*` are read there, and an unknown `config_*` stops the start), never both.
- `settings.json`: every other setting, committed. Six groups, two levels, every key required, nothing inherited. A setting is named by its path, `<group>.<key>` (`limit.read_limit_max`). `electron new` writes the whole file; `electron format` adds a missing group or key of Electron's at its default.
- `meta.json`: what pages may read, public through `GET /info` (`electron guide meta`).

```json
{
  "server": {
    "is_behind_proxy": false,
    "cors_origin": [],
    "is_read_only": false,
    "root_page": "api",
    "timezone": "UTC",
    "postgres_pool_size_max": 32,
    "object_buffer_flush_sec": 5
  },
  "user": {
    "signup_role": [],
    "access_token_expire_sec": 3600,
    "refresh_token_expire_sec": 2592000
  },
  "limit": {
    "read_limit_default": 100,
    "read_limit_max": 1000,
    "export_row_max": 1000000,
    "static_mb_max": 64,
    "route_file_mb_max": 10
  },
  "retention_day": {
    "log_api": 30,
    "job_run": 90
  },
  "schedule": {
    "log_api_cleanup": "daily 02:00",
    "job_run_cleanup": "daily 02:00"
  },
  "app": {}
}
```

| Group | Holds | Keys are |
|---|---|---|
| `server` | How this server runs and is reached | Electron's |
| `user` | Signup and tokens | Electron's |
| `limit` | Caps on what callers and the project send or get; the names `GET /info` answers under `limit` | Electron's |
| `retention_day` | Days rows are kept, by table | table names |
| `schedule` | When each job runs, Electron's and the project's | job names |
| `app` | The project's own values its code reads | `app.<name>` is the setting the program declares as `app_<name>` (`electron guide code`) |

`.env`:

| Key | Value |
|---|---|
| `config_postgres_url` | `postgres://user:password@host:5432/database`; `?sslmode=require` for a cloud database (encrypted, certificate checked), `disable`, or unset (encrypted when the server offers it). A unix socket: `postgres://%2Ftmp/database` (the folder, `/` written `%2F`), never encrypted: `require` there stops the start |
| `config_token_secret_key` | 32 or more characters; signs the tokens |
| `config_root_user_password` | 8 or more characters; password of `admin` (id 1, role 1) |

Values:

| Key | Value |
|---|---|
| `server.is_behind_proxy` | `true` behind any proxy (Azure, nginx, one on the same host), else `false` (`electron guide rate-limit`) |
| `server.cors_origin` | `[]` (only Electron's own pages call from a browser), `["*"]`, or browser origins allowed to call, each once, no path (`["https://app.example.com"]`). No cookies |
| `server.is_read_only` | `false`; `true` only on a read replica: nothing written (403 `nothing is written here (server.is_read_only)`), schema only checked, no job, no log |
| `server.root_page` | What `/` shows: `null` (answers `ok`), `"api"`, `"pgweb"`, `"monitor"`, or a project page |
| `server.timezone` | Zone of every schedule, one Postgres knows: `"UTC"`, `"Asia/Kolkata"` |
| `user.signup_role` | Roles anyone may sign up as: `[]` none, `[2]` or `[2, 3]`, each 2 or more, each once |
| `schedule.<job>` | `"off"`, `"every Nm"` (N: 1, 2, 3, 4, 5, 6, 10, 12, 15, 20, 30), `"every Nh"` (N: 1, 2, 3, 4, 6, 8, 12), `"daily HH:MM"`, `"weekly mon,thu HH:MM"`, `"monthly D HH:MM"` (D: 1 to 28) |
| `app.<name>` | A text, not empty |

Whole numbers (the start prints each one not at its default):

| Key | Default | Range | What |
|---|---|---|---|
| `server.postgres_pool_size_max` | 32 | 32 to 512 | Pool connections; more only serve transactions, exports and slow reads |
| `server.object_buffer_flush_sec` | 5 | 1 to 60 | Seconds between writes of `mode=buffer` rows |
| `user.access_token_expire_sec` | 3600 | 300 to 86400 | Access token lifetime |
| `user.refresh_token_expire_sec` | 2592000 | 86400 to 31536000 | Refresh token lifetime |
| `limit.read_limit_default` | 100 | 1 to 10000 | Rows a read answers without `limit`; never above the next |
| `limit.read_limit_max` | 1000 | 1 to 10000 | Largest `limit` a read may ask |
| `limit.export_row_max` | 1000000 | 1 to 10000000 | Most rows in one exported file |
| `limit.static_mb_max` | 64 | 1 to 512 | MB all of `static/` may hold |
| `limit.route_file_mb_max` | 10 | 1 to 100 | MB a file body of a project's route may hold |
| `retention_day.log_api` | 30 | 1 to 3650 | Days a `log_api` row is kept (job `log_api_cleanup`); also the most days `GET /my/api-usage` covers |
| `retention_day.job_run` | 90 | 1 to 3650 | Days a `job_run` row is kept (job `job_run_cleanup`); a run still going is never deleted |

Jobs: Electron's two, `log_api_cleanup` and `job_run_cleanup`, each clean the table in their name; a project's are added by its program (`electron guide code`) and scheduled here. Never two runs of a job at once; with several servers one runs each scheduled minute. Every run is a `job_run` row (`status` 1 running, 2 ok, 3 error; `message`). `POST /admin/job-run` `{"job": "<name>"}` runs one now (409 while it runs); `GET /admin/job-read` shows each job's schedule and last runs. A run is one pass that ends: past 1 hour it is stopped and recorded as an error (`ran past 3600 sec`); continuous work is a service of its own, beside Electron. No retry: a failed run is recorded, and the job runs again at its next time.

Staging and production with different values: one file per environment in the repo (`settings.staging.json`), the Dockerfile copying the right one as `settings.json`. Port: 3000, or the environment variable `PORT` (1 to 65535). Every other value is fixed.

Refused at the start, all at once: a missing or unknown group or key in either file (the known ones listed), a `.env` key set twice, a value of the wrong kind, a number out of range, `limit.read_limit_default` above `limit.read_limit_max`, a wrong schedule, an `app` setting undeclared or in both files, a zone Postgres doesn't know, `server.is_read_only` false on a read-only database.
