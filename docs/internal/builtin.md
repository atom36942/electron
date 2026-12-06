# builtin

## Electron's routes (`src/router/mod.rs`)
Each function is registered once under its entry's `code` (`router::electron`: `named("page", page)`), in sections: index, page, pgweb, public and private, my, admin. A route that is only a statement has no function (its entry names `sql`, as three message routes do). Each is a `project::Handler`: takes values from the call (`call.text("username")`), calls one function of its subject's file, returns its answer.
- `pub(crate)` on `Call` and `Answer` for Electron's functions only: shared state (`app`), the route's key (the name its `access` is read by, so one function serves every tier), headers (a kept answer's 304, the refresh token), who connected (PgWeb), `take`, `take_rest`, `take_file` (moved, not copied), `Answer::ready`.
- The router (`router::create`, one `serve` for every route) reads path, query and body only where the input takes them; the body limit is the route's (`Route::body_bytes_max`, read by the router and the middleware's 413: `IMPORT_BODY_BYTES_MAX` for Electron's file routes, `ROUTE_FILE_MB_MAX` for a project's, else `REQUEST_BODY_BYTES_MAX`). The middleware is layered on each route and handed it.

| Route | Answer |
|---|---|
| `GET /` | The server runs; touches nothing else |
| `GET /health` | 200 when Postgres answers, else 503; a query string is ignored. Asked on its own connection (`AppState.health`, `POSTGRES_HEALTH_POOL_SIZE`), apart from the pool, so a pool busy to its last connection does not look down |
| `GET /info` | `version`, `signup_role` (roles a signup may take; `[]` none), `limit` (`docs/guide/meta.md`), `permission` (id and route of each permission route), `meta` (labels laid on Electron's). Made once at start |
| `GET /openapi.json` | The API list (API page) |
| `POST /signup`, `POST /login`, `POST /token-refresh` | `docs/internal/accounts.md` |
| `GET /page/{name}`, `GET /static/{*path}` | A packed page (`pgweb`, `api`, `monitor`) or the project's; a static file |
| `POST /pgweb` | One PgWeb action |
| `GET /public/user-read`, `GET /private/user-read` | Users as others see them; public off and empty as shipped. A deactivated user only when the entry allows `deactivated_at` |
| `GET /<tier>/object-read/{table}`, `-group/`, `-export/` | Read, Group, Export (`docs/internal/read-engine.md`), on the four tiers; the private export ships on, reaching no table |
| `POST /<tier>/object-create/{table}`, `PUT .../object-update/`, `PUT .../object-deactivate/`, `PUT /admin/object-activate/`, `DELETE .../object-delete/`, the three `/admin/object-import-*` | Object writes (`docs/internal/writes.md`). Every `/public/object-...` route ships off |
| `GET /my/profile`, `PUT /my/profile-update`, `/my/username-update`, `/my/password-update`, `/my/account-deactivate`, `POST /my/logout` | The user's own row, login name, password, account, sessions |
| `GET /my/api-usage` | The caller's calls of the last `day` days, by route (Monitor) |
| `/my/message-*` (five) | Messages |
| `GET /admin/monitor`, `POST /admin/query-read`, `POST /admin/query-export` | Monitor; Query (`docs/internal/read-engine.md`). Root role |
| `GET /admin/user-read`, `POST /admin/user-create`, `PUT /admin/user-update`, `-password-update`, `-username-update`, `-permission-update`, `-role-update`, `-deactivate`, `-activate`, `-logout` | Users, one route per job (`docs/internal/accounts.md`) |

## Messages (`src/function/message.rs`, table `message`)
The one module written for a use. `user_id` is the other user on all five `/my` routes; no `access`.
- Send, mark read, thread delete are packed statements (root `sql/my_message_*.sql`) refusing with `electron_refuse`, in `Lane::Write`. Inbox and thread are functions, since their pages use the tunable read limits.
- Send (`user_id`, `description`, at most 5000 characters by `message_description_length`): checked in one statement, in order: not to oneself (400), caller deactivated (403 `account deactivated`), other user missing or deactivated (404 `user not found`).
- Inbox: one row per conversation, newest first (`user_id`, `name`, last message `id`, `description`, `created_at`, `is_mine`, `unread_count`); cost follows conversations, not messages. Thread: newest first. Both `{"rows", "after"}` with `limit` and `after` (the last message id).
- Mark read sets `read_at` on the other user's messages (`{"marked": 2}`); a GET writes nothing. Thread delete hides per side (`is_creator_deleted`, `is_receiver_deleted`) and removes rows both deleted (`{"deleted": 3}`).
- Indexes `created_by_id, received_by_id, id` and the reverse. A project without messages switches the five off; writing `message` under object routes bypasses these checks.

## Monitor (`src/function/monitor.rs`, `static/monitor.html`)
Read-only transactions stopped past `MONITOR_TIMEOUT_SEC` (504). The log lags by `LOG_FLUSH_SEC`; `is_log: false` routes are not counted.
- `GET /my/api-usage`: last `day` days (`USAGE_DAY_DEFAULT`, at most `retention_day.log_api`): `{"day", "count", "failed_count", "api": [{"api", "count", "failed_count", "last_at"}]}`, failed being 400 and above; uses index `created_by_id, created_at`.
- `GET /admin/monitor?view=` (`role: [1]`, not logged): `users` (totals, roles, permissions with holders, created and seen per day/week/month, UTC); `log_api` (last `MONITOR_LOG_HOUR` hours, one pass with `GROUPING SETS`: totals, statuses, methods, busiest paths, slowest, failing, callers, latest failures, a `MONITOR_TIMELINE_DAY` timeline; lists of `MONITOR_ROWS`); `database` (info, pool, queries past `MONITOR_LONG_QUERY_SEC`, tables, `pg_stat_statements` when installed); `memory` (`/proc` on Linux, history every `MEMORY_SAMPLE_SEC`, what the server holds); `app` (server, pool, cache, tasks, routes, settings with secrets as `set`/`not set`).
- `/page/monitor` follows Atom's monitor layout. Its theme, look, account header, dialogs and account code are copied from the API page between markers (`page: theme`, `page: look`, `page: account header`, `page: dialogs`, `page: account`); a test fails when they differ, so change both files.

## API log (`src/function/log.rs`, table `log_api`)
- One row per request to an `is_log` route, any status: `request_id`, `created_at`, `created_by_id`, `api_id`, `method` (`LOG_METHOD`), `status_code`, `response_time_ms`, `ip_address` (as the rate limit sees it), `error` (cut at `LOG_ERROR_LENGTH_MAX`). Never a body or query string.
- Buffered (`log::Buffer`), written in one statement every `LOG_FLUSH_SEC` or at `LOG_FLUSH_ROWS`; failures wait up to `LOG_BUFFER_ROWS_MAX`, then the oldest drop. On stop the lines are written; killed, at most `LOG_FLUSH_SEC` is lost. Nothing is logged read-only.
- Indexes: btree `created_by_id, created_at` and btree `created_at`. Not `brin`: after cleanup refills old pages every range spans old and new times, and reads by time became full scans.
- Rows older than `retention_day.log_api` are deleted by Electron's job `log_api_cleanup` (`src/job/log_api_cleanup.rs`, as `schedule.log_api_cleanup` says; `job_run` rows older than `retention_day.job_run`, never a running one, by `job_run_cleanup`), `LOG_RETENTION_BATCH_ROWS` per short transaction, oldest first. Add a btree only for a real query.

## Jobs (`src/function/job.rs`, table `job_run`)
- `POST /admin/job-run` (`{"job"}`, role 1, permission): begins a run now as the caller (`created_by_id`), answers `{"id"}` of its `job_run` row without waiting; 400 unknown job, 409 while it runs anywhere, 403 read-only.
- `GET /admin/job-read` (role 1, not logged): `{"timezone", "is_on", "job": [{"name", "schedule", "run": [last `JOB_READ_RUNS` rows, newest first]}]}`.
- `job_run`: `job`, `slot` (the scheduled minute; null by hand), `started_by` (1 schedule, 2 manual), `server` (its address as Postgres sees it), `status` (1 running, 2 ok, 3 error), `message` (cut at `JOB_MESSAGE_LENGTH_MAX`), `finished_at`. Unique `(job, slot)`. A row left running means the server died mid-run.

## Pages
A new page of Electron's: a file in root `static/`, an `include_str!` beside the code that needs it, a line in `start.rs`.

## API page (`src/router/openapi.rs`, `static/api.html`)
- `GET /openapi.json`, made once at startup: every route with inputs from `input` and its entry as `x-` keys (`x-id`, `x-active`, `x-auth-required`, `x-roles-allowed`, `x-permission`, `x-user-check-mode`, `x-rate-limit`, `x-log`, `x-cache`). Electron's routes in `router/mod.rs` order, then the project's.
- Fixed choices (`Field.options`: `mode`, monitor `view` and `group`, a page's `name`) publish as `enum`, the default chosen.
- `openapi::shown` (Electron's routes only, display only): defaults written as sent (a read's `column` `*`, `limit` `READ_LIMIT_DEFAULT`, a user read's `order` `id desc` (an object read's default order is its table's key, unknown before a table is chosen, so none is shown); an export's `EXPORT_ROW_MAX`; a test holds these to the engine), the `id` of a deactivate/activate as a list; `is_bearer` for `/token-refresh`; `file_media` `text/csv` for imports (`ROUTE_FILE_MEDIA` for a project's file route). A box with no default is not sent; null is sent by choosing type `null`.
- Object routes carry `x-tables` (`openapi::tables`): the tables their `access` writes, with body fields (writes) and owner columns (`/my`); the page makes `table` a list, shows the chosen table's fields and the default `owner`.
- The page: Atom's `api.html` adapted, now Electron's own. One searchable list of all routes (no tabs or grouping), runner, response viewer, cURL. Log in opens the `POST /login` runner (shown only when the list has it); a token pair from `/login` or `/signup` logs in; renewed before expiry. Logout calls `POST /my/logout` first and never stays logged in after 5 seconds or a refusal (the monitor shares the code). My profile uses `/my/profile`, `/my/profile-update`, `/my/username-update`, `/my/password-update`; its fields follow `PUT /my/profile-update` in the list.
- Pages and the list are `response::Kept`: gzipped once at maximum (the API page 48 KB instead of 170), with `ETag` and `304`.

## PgWeb (`src/function/pgweb.rs`, `src/function/pgweb/`)
A developer database tool on the machine running the server, connecting to any Postgres URL typed in its page (not Electron's database).
- Local only: 403 with `PGWEB_LOCAL_ONLY` (`Pgweb::local_only`, naming the port) when `server.is_behind_proxy` is true, a proxy header (`PGWEB_PROXY_HEADER`) is present, the address is not this machine's, or the host is not `PGWEB_HOST`; the page shows that line alone. Also 403 `pgweb only accepts requests from its own page` (origin) and 415 `pgweb requires Content-Type: application/json`. The body is read as every route's first. Off anywhere: `"is_active": false` on `POST /pgweb`.

| File | Job |
|---|---|
| `src/function/pgweb.rs` | Connection, request check, action list, `schema`, `info`, `catalog`, `detail`, shared parts |
| `src/function/pgweb/grid.rs` | `rows`, `row`, `update_cell`, `insert_row`, `delete_row` |
| `src/function/pgweb/console.rs` | `query`, `cancel`, guards on typed SQL |
| `src/function/pgweb/download.rs` | `stream`: every row of a query as a file (CSV, SQL dump, JSON Lines) |
| `src/function/pgweb/health.rs` | `health`, `server` |
| `static/pgweb.html` | The page, Electron's own (version from `/openapi.json`, no `/info`); a test holds the served page to the file |
| `src/function/pgweb/sql.rs` | Catalog and detail queries (`CATALOG`, `DETAIL`): PgWeb's alone |

- `POST /pgweb` with `{"action": ..., ...}`; failures 400 with the raw message (`not_connected`). Yes/no arrives as `1`/`0`: read with `flag`, never `as_bool`.
- One shared connection (reconnect replaces it; password hidden), two pools: read-write and read-only. `public` schema only; names always quoted (`ident`), values always text parameters cast in SQL (`($1::text)::<type>`).
- Encoding via `encode.rs` `Style::Page`; unknown types cast to text (`readable`); own statements kept (`readable`, `query_kept`), typed SQL never (`readable_once`); typed SELECT in one trip (`query_typed`); independent queries together (`tokio::try_join!`); downloads streamed from `COPY`.
- `users.password`: with "hash" on the text is hashed as login expects (`users::password_hash`); off, only an argon2 hash is accepted.
- Output: whole numbers as numbers (text past 2^53), `numeric` as text, ISO dates, json as text, arrays as lists; unknown types as Postgres writes them; a multi-statement script answers its last statement's rows (as text) or `OK: N statements`; a statement without rows its rebuilt status (`UPDATE 3`).
