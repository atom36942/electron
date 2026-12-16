# settings
Two places, one name per value (the same in the file, the errors and the start's output):
- `.env`: secrets only. The three `config_*` keys below, plus `app_<name>` for each secret the program declares (`.secret("<name>")`, `electron guide code`). One `key=value` per line, no quotes. Never committed (`electron new` puts it in `.gitignore`). Without a `.env` file its keys come from the process environment (how a host passes them; only `config_*` and `app_*` are read there, and an unknown one stops the start), never both.
- `settings.json`: every other value, committed. One group per feature; in each, Electron's keys and the project's side by side. A value is named by its path: `limit.read_limit_max`, `job.partner_sync.url`, `label.task.status`. Only what the project chooses is written: a key of Electron's left out holds its default, and one written at its default, or a group written empty, says nothing and stops the start (`electron format` leaves them out). `{}` when nothing differs. Every key at its default: Electron's own `settings.json` (`electron core` prints it; the tables below).

```json
{
  "server": {
    "is_behind_proxy": true,
    "root_page": "monitor",
    "timezone": "Asia/Kolkata"
  },
  "limit": {
    "read_limit_max": 500,
    "upload_row_max": 5000
  },
  "label": {
    "users": {"role": {"2": "Member"}},
    "task": {"status": {"1": "To do", "2": "Done"}}
  },
  "job": {
    "job_run_cleanup": {"retention_day": 30},
    "task_overdue": {"schedule": "every 1h", "sql": "task_overdue", "day": 7},
    "partner_sync": {"schedule": "daily 01:00", "timeout_sec": 30},
    "cleanup": {"schedule": "daily 03:00"}
  },
  "public": {
    "country": ["India", "Japan"],
    "support_email": "help@example.com"
  },
  "partner": {
    "url": "https://partner.example.com/orders",
    "region": "west"
  }
}
```

| Group | Holds | Electron's keys | The project adds | Sent by `GET /info` |
|---|---|---|---|---|
| `server` | How this server runs | 7, fixed: only values change | Keys its program declares (`.setting::<Type>("server.<key>")`) | no |
| `user` | Signup and tokens | 3, fixed | Keys its program declares | no |
| `limit` | Caps on what callers send or get | 6, fixed | Keys its program declares (`limit.upload_row_max`); pages read them to check before a call | yes, with Electron's fixed limits |
| `label` | Words for codes, by table and column | `users.role` 1 (`Admin`) and its own tables' codes (`electron core`), not written here | Any, no code needed | yes, laid on Electron's |
| `job` | Jobs, each `schedule` and its values | `log_api_cleanup` (code), `job_run_cleanup` (SQL, its `sql` Electron's: not written): `schedule` (`"daily 02:00"`), `retention_day` | Jobs in SQL: `"sql": "<file>"` plus the values its `:name`s use, no program needed; those its program registers (`.job("<name>", run)`): `schedule` plus the fields of the job's type (`Job<Type>`) | no |
| `public` | Values pages read: lists for a form, a contact address | none | Any JSON, no code needed; never a secret | yes |
| `<group>` | A group of the project's own (`partner`) | none | Declared by its program, whole (`.setting::<Partner>("partner")`) or by key (`.setting::<String>("partner.url")`) | no |

A key of Electron's is written only to change it; any other key or group is one the program declares (or a `label`/`public` entry), else the start stops, named (`unknown key 'limit.read_limit_mx'`, `unknown key 'partnr'`). What the program declares has no default: always written. A project without code changes Electron's keys and adds only to `label` and `public`. A changed default is named in that version's CHANGELOG entry. Where a value of the project's own goes:
- Read by one job: in that job's entry (`job.partner_sync.timeout_sec`).
- Read by routes, or by several jobs: a key in the group of its feature (`limit.upload_row_max`), or a group of its own (`partner`).
- Read by pages: `public` (or a declared key of `limit`). Anyone can call `GET /info`: nothing private there.
- A secret: `.env`, `app_<name>`, declared by `.secret("<name>")`.
- A rule of the data: a `check` in `schema.json` for one row (`char_length(title) <= 100`), a route in SQL with `electron_refuse` across rows. A `limit` key of the same number only lets the page check first.

`.env`: three required secrets; `config_redis_url` optional, set only when a route says `"mode": "redis"` (its `cache` or `rate_limit`). `electron new` writes the three.

| Key | Value |
|---|---|
| `config_postgres_url` | `postgres://user:password@host:5432/database`; `?sslmode=require` for a cloud database (encrypted, certificate checked), `disable`, or unset (encrypted when the server offers it). A unix socket: `postgres://%2Ftmp/database` (the folder, `/` written `%2F`), never encrypted: `require` there stops the start |
| `config_token_secret_key` | 32 or more characters; signs the tokens |
| `config_root_user_password` | 8 to 200 characters, as every password; password of `admin` (id 1, role 1) |
| `config_redis_url` | Optional. `redis://host:6379` (`/<n>` a database index), `rediss://:<key>@host:6380` encrypted (Azure Cache for Redis; certificate checked against public authorities). Needed by a route whose `cache` or `rate_limit` says `"mode": "redis"` (else the start stops, naming each route); set and used by no route, never connected (`electron guide cache`) |

Values:

| Key | Default | Value |
|---|---|---|
| `server.is_behind_proxy` | `false` | `true` behind any proxy (Azure, nginx, one on the same host) (`electron guide rate-limit`) |
| `server.cors_origin` | `[]` | `[]`: only Electron's own pages call from a browser; `["*"]`, or browser origins allowed to call, each once, no path (`["https://app.example.com"]`). No cookies |
| `server.is_read_only` | `false` | `true` only on a read replica: nothing written (403 `nothing is written here (server.is_read_only)`), schema only checked, no job, no log |
| `server.is_pgweb` | `true` | PgWeb at `/page/pgweb` (`pgweb`), only for a caller on this machine; never served behind a proxy (`is_behind_proxy`), so never in production. `false`: off |
| `server.root_page` | `"api"` | What `/` shows: `"api"` (the API page), `"monitor"`, a project page, or `null` (answers `ok`) |
| `server.timezone` | `"UTC"` | Zone of every schedule, a name Postgres lists (`SELECT name FROM pg_timezone_names`): `"Asia/Kolkata"`; never an offset (`"UTC+5:30"`, which Postgres reads with the sign inverted). Schedules are local wall-clock minutes: where clocks move for daylight saving, a time in the hour skipped does not run that day and one in the hour repeated runs twice; use `"UTC"`, or a time outside 01:00 to 03:00 (Electron's own `daily 02:00` cleanups tolerate a day skipped or run twice) |
| `user.signup_role` | `[]` | Roles anyone may sign up as: `[]` none, `[2]` or `[2, 3]`, each 2 or more, each once |
| `label.<table>.<column>` | none | Codes to words, `{"1": "To do"}`: the column exists and holds whole numbers (`smallint`, `integer`, `bigint`), may be Electron's (`users.role`); a code Electron names keeps its word; a table or column with no words is left out. Codes are stored as numbers; pages read the words from `GET /info` (`message.label.task.status`), never hard-code them; an export with `label=true` writes them in the file |
| `job.<job>.schedule` | `"daily 02:00"` (Electron's jobs); none (the program's) | `"off"`, `"every Nm"` (N: 1, 2, 3, 4, 5, 6, 10, 12, 15, 20, 30), `"every Nh"` (N: 1, 2, 3, 4, 6, 8, 12), `"daily HH:MM"`, `"weekly mon,thu HH:MM"`, `"monthly D HH:MM"` (D: 1 to 28) |
| `public.<key>` | none | Any JSON; a page reads `message.public.<key>` |
| A declared setting, `job.<job>.<key>` | none | Any JSON the declared type reads exactly: every field written, no other, each as the type holds it (`30`, not `"30"`; `"west"`, not `5`) |

Whole numbers (the start prints each one not at its default):

| Key | Default | Range | What |
|---|---|---|---|
| `server.postgres_pool_size_max` | 32 | 32 to 512 | Pool connections; 8 serve transactions, exports and slow reads, a third of the rest each shared lane (key lookups, writes, reads): more lets more requests run at once |
| `server.object_buffer_flush_sec` | 5 | 1 to 60 | Seconds between writes of `mode=buffer` rows |
| `user.access_token_expire_sec` | 3600 | 300 to 86400 | Access token lifetime |
| `user.refresh_token_expire_sec` | 2592000 | 86400 to 31536000 | Refresh token lifetime |
| `limit.read_limit_default` | 100 | 1 to 10000 | Rows a read answers without `limit`; never above the next |
| `limit.read_limit_max` | 1000 | 1 to 10000 | Largest `limit` a read may ask |
| `limit.read_answer_mb` | 16 | 1 to 256 | MB a read's answer holds at most: past it the page ends early, with `after` |
| `limit.export_row_max` | 1000000 | 1 to 10000000 | Most rows in one exported file |
| `limit.static_mb_max` | 64 | 1 to 512 | MB all of `static/` may hold |
| `limit.route_file_mb_max` | 10 | 1 to 100 | MB a file body of a project's route may hold |
| `job.log_api_cleanup.retention_day` | 30 | 1 to 3650 | Days a `log_api` row is kept; also the most days `GET /my/api-usage` covers |
| `job.job_run_cleanup.retention_day` | 90 | 1 to 3650 | Days a `job_run` row is kept (a day is longer than any run) |

`GET /info` answers anyone `version`, `signup_role`, `permission` (id and route of each permission route), `limit` (this file's, plus Electron's fixed `password_length_min` 8, `password_length_max` 200, `request_body_bytes_max`, `import_row_max` 100000, `import_body_bytes_max`, `route_file_bytes_max`), `label` (laid on Electron's) and `public`: together at most 1 MB.

Jobs: each is SQL or code, never both.
- In SQL: an entry naming `"sql": "<file>"` runs `sql/<file>.sql`, one statement (`DELETE`, `UPDATE`, `INSERT … SELECT`), its `:<name>`s filled from the entry's other keys (`:day` ← `"day": 7`; numbers, text, JSON). Every value used, none missing; no `:caller` or `:role` (no one calls a job). Prepared at start: a statement Postgres refuses stops it. Runs in its own transaction with up to the run's hour (a pool's statement stops after 30 seconds). For work in the database alone; no program needed. The run's `message`: `rows changed: N`.
  A retention of `log_change` (Electron keeps every row): `"log_change_cleanup": {"schedule": "daily 03:30", "sql": "log_change_cleanup", "retention_day": 180}` running `DELETE FROM log_change WHERE created_at < now() - make_interval(days => :retention_day)`.
- In code: Electron's `log_api_cleanup` (deletes in batches), or registered by the program (`electron guide code`): for work leaving the database (a file, a call to a service) or that tries again within its run. Its connection is a pool's: each statement stops after 30 seconds unless it sets its own in a transaction (`SET LOCAL statement_timeout`); longer work goes in steps.
- A file of `sql/` is named by a route or a job, else the start stops.

Never two runs of a job at once; with several servers one runs each scheduled minute. Every run is a `job_run` row (`status` 1 running, 2 ok, 3 error; `message`); a run whose server stopped before it ended is closed by the next start as an error (`its server stopped before the run ended`), once no server runs the job. A minute the scheduler reaches late (a slow minute before) still runs; one over 5 minutes late (the machine slept) is skipped. On stop, no new run begins. `POST /admin/job-run` `{"job": "<name>"}` runs one now (409 while it runs, 503 once the server stops); `GET /admin/job-read` shows each job's schedule and last runs. A run is one pass that ends: past 1 hour it is stopped and recorded as an error (`ran past 3600 sec`), the connection it held closed and its statement cancelled; continuous work is a service of its own, beside Electron. Electron never retries: a failed run is recorded, and the job runs again at its next time (a job in code may try again within its run).

Staging and production with different values: one file per environment in the repo (`settings.staging.json`), the Dockerfile copying the right one as `settings.json`. Port: 3000, or the environment variable `PORT` (1 to 65535; 0 refused). Every other value is fixed.

Refused at the start, all at once, each by its path: an unknown group or key (the known ones listed), a declared one missing, a key of Electron's written at its default or a group written empty, a `.env` key set twice, a value of the wrong kind, a number out of range, `limit.read_limit_default` above `limit.read_limit_max`, a wrong schedule, a job in SQL whose file is missing, whose values its statement does not use or lacks, or with `:caller`/`:role`, a declared value its type does not read exactly, a label of no integer column or re-naming Electron's code, a declared secret missing from `.env`, a zone Postgres does not name (an offset such as `UTC+5` included), `server.is_read_only` false on a read-only database.
