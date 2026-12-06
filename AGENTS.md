# Electron agent guide
For an agent changing Electron itself: a minimal Postgres-first server in Rust (Postgres and one server, nothing else). What a project may write and what a caller sees is `GUIDE.md` (`electron guide <topic>`); this file names the topic instead of repeating it. It holds only what exists; a step is done when its test passes and this file matches.

## Rules
- Explicit over implicit: nothing happens that is not written; no hidden default, no guessed value.
- One way to do each thing. A rule that needs an exception is changed instead.
- Postgres owns the data (types, checks, uniqueness, filter, sort, page). Rust owns the request (token, role, rate limit, cache, hashing). A trigger is only a guard (the `electron_*` ones); no business logic in the database.
- Fail at startup, not at run time: anything wrong stops the server, named; all problems of a step are listed at once.
- No bare value in logic: every number and fixed value is a named constant with its unit (`_SEC`, `_KB`, `_MAX`). A message is written where it is raised.
- A rule code can check is checked (a test or startup), not left as a sentence.
- Every route (Electron's, a project's in SQL or in code) has exactly one `api.json` entry with every key (14, `access` among them), and the one middleware checks the request against it before the work runs. One mechanism for all: an entry names its work (`sql`, or `code`: a function registered by name) and its `input`; the router is built from the entries; one function reads what a caller sent. Electron adds its own routes the same way. No route without an entry, no registered function without one; nothing public registers a route that skips this.
- No leftovers: no unused, commented-out or compatibility code, no "for later" hook.
- A feature is added only when a real project needs it, with its test. A library only when writing it ourselves would be worse.
- Each file reads top to bottom in the order things happen. Comments say why, never what.
- A route or file name is one word when one word says it (`/health`, `load.rs`).
- A file holds one major job, done fully (`middleware.rs`: check every request against its entry). A new file for a new job, never to shorten one; split only past about 500 lines, along a real seam.
- A setting has one name everywhere: `.env`, `config.rs`, code, messages (`config_postgres_url`).
- Code: no `unsafe` (forbidden in `Cargo.toml`); no standard lint may warn (`[lints]`; CI runs `cargo clippy --release --all-targets`).
- Never print `.env` values (key names only). Commit and push only when asked.

## Layout
The repo is laid out as a project on Electron is: Electron's own files at the root, Rust only in `src/`, with no exception (`core::tests::src_holds_only_rust`): SQL only code reads is a `const` in Rust (PgWeb's `sql.rs`).

| Place | Holds |
|---|---|
| Root: `schema.json`, `api.json`, `meta.json`, `sql/`, `static/` | What every project inherits, packed by `include_str!`. No Rust. A start here runs as the empty project (`load::Folder::Electron`, `core::EMPTY_*`): nothing of the folder is laid on Electron's, since it is Electron's. Known by one file byte for byte a packed one (`core::packed`); then every one must be and `sql/`, `static/` hold nothing else, or the start stops naming what differs (changed only to change Electron, packed by building; a project is a folder of its own) |
| `static/` | Electron's three pages (`api.html`, `monitor.html`, `pgweb.html`). A new one: a file there, an `include_str!` beside the code that needs it, a line in `start.rs` |
| `src/` | `lib.rs` (library root), `main.rs` (the program `electron`), `command.rs` (the words a program is started with; `--json` answers), `start.rs`, `test.rs` (`electron test`), `migrate.rs` (`electron migrate`), `project.rs` (the public surface), `config.rs`, `constant.rs`, `load.rs`, `core.rs` (packs Electron's files, lays a project's on them), `guide.rs` (`GUIDE.md` by topic), `format.rs` (`electron format`), `new.rs` (`electron new`) |
| `src/router/` | `mod.rs` (Electron's route functions, registered by name; the router built from entries), `middleware.rs`, `input.rs` (what a route takes; the one reader of what a caller sent), `response.rs`, `openapi.rs` |
| `src/function/` | The work behind routes, one file per subject (`read.rs`, `object.rs`, `users.rs`, ...); PgWeb has a folder |
| `src/postgres/` | `mod.rs` (connections), `schema.rs`, `migrate.rs` |
| `.env` (root) | The settings of development and the tests (never in Git; a throwaway local database) |
| `example/` | A project with code (`electron guide code`) |

## Docs
A fact is written in one file and pointed to from the others.

| File | Holds |
|---|---|
| `README.md` | The entry point: what Electron is, the three ways to use it, where each rule lives. No history; nothing the guide says in full |
| `GUIDE.md` | The present version's rules for a project, packed in the program and printed by topic (`guide.rs`): each topic a heading `## <name> — <line>` (one fact per topic, others point with `electron guide <topic>`); the text before the first heading is the head. `electron guide` prints head and index (one line per topic; under `GUIDE_INDEX_BYTES_MAX`, about 625 tokens), `electron guide <topic>` one topic, `electron guide all` everything; an unknown word stops with the list. Tests: every heading parses, the index matches the topics and stays short, every `electron guide <word>` in docs, `src/` and `tests/` names a topic (`guide::tests`); its 8 `json` examples run, in order, through the real checks (`core::tests`: topics `schema` (2), `meta`, `access`, `routes`, `sql`, `code`, `test`); its tunable table is held to `TUNABLE`. Refusal messages point to a topic (`see 'electron guide code'`). Changed in the step that changes what a project may write |
| `CHANGELOG.md` | Every version's changes, newest first: new, what a project must change, what a caller sees differently. A release adds its dated entry at the top; the release notes are that entry |
| `AGENTS.md` | This file: only what someone changing Electron needs |

## A project (`src/core.rs`, `function/page.rs`, `function/route.rs`, `function/statement.rs`)
What a project is and holds: `electron guide start`. Electron's own tables (`users`, `log_api`, `message`, `test`), routes, access rules and statements are packed in the library; the project's three files are laid on them at start. So a new version brings its tables and routes, a project cannot remove anything of Electron's, and Electron's code stays closed.

| File | How a project's is laid on Electron's (`core.rs`) |
|---|---|
| `schema.json` | Its tables are added; an Electron table under `table`, or an Electron column again under `extend`, stops startup. `control` is not a project's |
| `meta.json` | Its labels are added to Electron's (a code Electron names stops startup); other keys kept as written. `label` is the only key Electron reads; nothing here is SQL. `/info` is public and in memory: `META_BYTES_MAX` (1 MB) |
| `api.json` | Keys written replace Electron's for that route, `access` too (whole); its `id` and its work (`ROUTE_KEY`: `sql`, `code`, `input`, `is_one_row`) cannot be written (`core::api`: `'sql' is not written on a route of Electron's`). A key that is no Electron route is the project's own |

- `access` (`ACCESS_KEY`; Access below) is the 14th key of every entry: an object on the `access::ROUTE` entries, `null` on every other (Electron's root `api.json` writes it; a project's own route must, its statement or code deciding). `load::api_read` takes it out of every entry before `Entry` is read, refuses it missing, `null` where an object is due and an object where `null` is (each message says what to write), and hands the objects by route to `access::parse`. Until 5.x it was the file `access.json` (`ACCESS_FILE`): a project folder holding it stops the start (`load::read`), and `electron migrate` (`COMMAND_MIGRATE`, `migrate::run`) moves each route's rule into `api.json` (beside the keys written, or `{"access": ...}`), refuses one already written there, deletes the file and lays `api.json` out.
- A key written twice in one object of any JSON file, at any depth, stops startup, named with file and place (`core::written`): JSON would keep the last silently.
- Static files (`function/page.rs`; rules: `electron guide static`): one rule for Electron's (root `static/`, packed) and a project's. Kinds: `STATIC_KIND`. A page is also at `/static/<name>.html`, listed (`x-page`), and nameable by `config_root_page`. Limits: `STATIC_FILE_BYTES_MAX`, `STATIC_MB_MAX`, `STATIC_FILES_MAX`, `STATIC_DEPTH_MAX`.
- Upgrading (`electron guide upgrade`): a project's files change only with a major version, whose `CHANGELOG.md` entry says how.

## Routes as entries (`function/route.rs`, `router/input.rs`, `function/statement.rs`)
What a project may write: `electron guide routes`. Electron's entries and a project's are read by the same code; `route::written` takes `is_core` only for what is Electron's to choose (its keys `/`, `/openapi.json`, `/static/{*path}`, its ids, an input named `role`).
- `id` unique, 1 to 32767 (the range of `log_api.api_id`); a project's from `ROUTE_ID_MIN`.
- Refused paths: one an Electron route could answer (`load::answers`: `/my/object-read/task` would pass its `access` by), two differing only in value names (`route::together`), `ROUTE_PATH_TAKEN`.
- Token keys must agree (startup): `is_token: false` needs `role` and `user_check_mode` `null` and `is_permission: false`; `is_token: true` needs a `user_check_mode`; `is_permission: true` needs `postgres`; `role` is never `[]`.
- Work keys: Electron's entries write `input` and exactly one of `code` and `sql` (with `is_one_row`), as a project's route does: `is_one_row` boolean with `sql`, `null` with `code`.
- The closed loop (`route::together`, from `load::api_read`): every `code` named is registered, every registered function named by exactly one entry, for Electron's registry (`router::electron`) and a project's, kept apart (a name of one is no name of the other); every `sql` of an Electron entry is a packed statement (`core::STATEMENT`) and every packed statement named once; ids unique. So the program `electron` stops on an entry with `code` and says a project with code is started by its own program. Tests hold Electron's side: registry, packed statements and the root `api.json` name each other one to one; every file of root `sql/` is packed; every entry writes `input` fully and one of `code`/`sql`; brace names in a key equal its `path` inputs.
- A key is added to `Entry` and to every entry of `api.json` in the step that builds its feature; also to `/openapi.json` and the API page's `routeAccess`.

### Inputs (`route::written`, `input::Input`; rules: `electron guide inputs`)
- `input` maps a name to `{"datatype", "is_required", "in"}`; datatype in `POSTGRES_DATATYPE` or `ROUTE_FILE`; `in` a `Place`. Every rule checked at startup, each problem named.
- The one reader (`Input::read`, called by `route::answer` for every route): path, then query string, then body (a JSON object on POST/PUT without a file; none sent is `{}`; GET/DELETE read none). Refusals are 400 in one wording, joined by `; ` (also `the body must be a JSON object`). A value sent as null is not sent; `\u0000` is refused anywhere in a body. A body over its limit is 413 (`REQUEST_BODY_BYTES_MAX`; a file route its own).
- Exact for every route (`Input::read`, `input::problem`): each value checked against its datatype before the work, from a body as JSON and from path or query as JSON would be written. `date`, `timestamptz`, `uuid` are text here; Postgres reads them. The reading does not know whether a statement or a function follows.
- Kept two ways (`input::Given`): the JSON value (handed to a function via `Call`) and, where reading loses something, the caller's own text (`written`: a non-text path/query value, a body number or JSON via `serde_json`'s `RawValue`), sent to a statement. So a `numeric` keeps every digit.
- Lists are written for a statement as Postgres reads a list (`statement::list_text`): every value goes as text and is cast in the statement.
- A file: body bytes, any content type, at most `ROUTE_FILE_MB_MAX` (413 past it; these routes have it in place of `REQUEST_BODY_BYTES_MAX`, as imports have theirs). An empty body is a file not sent.
- Open body (`ROUTE_INPUT_OPEN`, `*`): on a route in code, never beside a file. Keys reach the function as sent, nulls kept (`Call::rest`), and the function checks them: object create/update against the table's columns, the two `users` updates against the columns their `access` allows, both with `input::check` (same refusals and wording; kind checked, datatype left to Postgres); PgWeb as its action reads them. Only Electron's entries may write `*` with `"in": "query"`: on `/`, `/page/{name}`, `/static/{*path}` it leaves the query string to the page; on `GET /health` an uptime probe's is ignored. `GET /info` and `GET /openapi.json` refuse a query string.

### A route in SQL (`function/statement.rs`; rules: `electron guide sql`)
- Electron's route is a statement in root `sql/` when it is one fixed statement (message send, mark read, thread delete); Rust when its statement depends on the project's files or settings, built at start (`/my/profile`: the `users` columns its `access` allows, and its `last_active_at` update unless `config_is_read_only`; the object routes; inbox and thread with the tunable limits). A project's statement is always fixed text (`electron guide routes`).
- `:name` becomes a numbered value said to be its datatype (`($1::smallint)`), sent as text (`statement::text`); a name inside a text, a quoted name or a comment is left. `:caller`/`:role` need `is_token: true` and `is_per_user: true` where cached, since without a token both are null and a kept answer would be one caller's.
- `electron_refuse(code integer, message text)`: written `AND (SELECT CASE WHEN ... THEN electron_refuse(...) ELSE true END)`; the `CASE` fixes the order, and the bracketed `SELECT` has no column, so Postgres decides it once before the rows (a one-time filter over an init plan), also when no row is found. The function is volatile, so never called while planning.
- Same middleware checks as every route; listed on the API page from the same `input` (`openapi::document`). A GET in SQL shares a connection as a table read does (`Shared::read`); any other statement goes with the writes (`Lane::Write`). A function takes a connection alone when it asks.
- The work is the project's: Electron does not look at what it reaches; it takes no `access`.
- Electron's own statements (`core::STATEMENT`, the root `sql/`, each under the name its entry gives) go the same way; only the source differs (`statement::source`). A project's file of the same name is its own.
- A `.sql` file no project route names stops startup (`statement::unused`: `'sql/old.sql' is used by no route`); other endings, folders and names starting with `.` are ignored.
- Every statement is prepared at start (missing file, unknown name, rejected statement, a column Electron cannot write as JSON: stops, named). Run-time refusals go through `response::refused` (see What Postgres refuses).

## A project with code (`src/lib.rs`, `src/project.rs`, `src/function/job.rs`, `example/`)
Electron is a library and a program: `main.rs` is `electron::Project::new().start()`. What a project declares and may use: `electron guide code` (which lists every public name).
- The public surface is `project.rs` alone: every module of `lib.rs` is private; names are public only at the crate root. Stable within a major version; a name is added with a minor one and its line in the guide. `Failure` is `response.rs`'s, `User` is `middleware::User`, `Postgres` a pool connection that `Deref`s to `tokio_postgres::Client`, `Project::start() -> !` builds the runtime.
- Nothing in it reaches the router, middleware or `AppState`. `.route` only lists a function by name; it is served when an entry names it, behind the middleware.
- Handlers are boxed once (`Handler`, `JobHandler`). Declaration mistakes (a name, a setting not `app_`, a duplicate, a job every 0 seconds) stop the start, all named (`Project::problems`), before the settings are read.
- `Call`: a program mistake (a name not in `input`, a value asked as another kind, an undeclared setting) crashes that call (500, caught by the middleware) with a message naming the route. `user()` is `Some` exactly when `is_token: true`.
- `Postgres` is a connection alone (`Pool::get`), with every pool connection's limits; it returns to the pool as it is, so nothing is `SET` outside a transaction. Connections for work alone are the pool's size less the shared lanes.
- `Answer::file` with a name is a download (`content-disposition`, `no-store`) and is never cached (`middleware::is_kept`). An answer no header can carry (bad content type or file name) is 500, printed.
- Settings of its own: `AppState.setting`, read by `Call::setting` and `Job::setting`.
- Jobs (`function/job.rs`; what a project sees: `electron guide code`): one task per job, run when the server listens then every `every_sec` (`JOB_EVERY_SEC_MIN` or more) from start to start; a long run delays the next. Across servers a run first takes `pg_try_advisory_lock(JOB_LOCK_CLASS, hashtext(<name>))` without waiting, on a connection kept for the run, and releases it after; no lock, the run is skipped. No job starts when read-only. On stop, no new run; a running one has what is left of `SHUTDOWN_WAIT_SEC`. The monitor's App tab lists each (`Job <name>`).
- `example/`: a route in SQL with a path value that refuses in its own words; four in code (a setting and a row, a file whose statement refuses the same way, an open body beside a query value, a download); one job. Its own package and workspace root (`[workspace]`), with `electron = { path = ".." }`, so the root build does not see it. `tests/api.rs` starts the built program as a deployment, so the public surface cannot change without a test failing. Its `Cargo.lock` is Electron's plus itself (a test holds them equal), so it reuses compiled dependencies.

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

### Tunable constants (`src/constant.rs`, `src/load.rs`)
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

## Schema (`src/postgres/schema.rs`, `src/postgres/migrate.rs`)
What a project writes: `electron guide schema`. The schema as Electron reads it after laying the project's on its own:
| Level | Keys |
|---|---|
| Top | `control`, `table`, `sql` |
| `control` | `extension`, `is_updated_at_set`, `is_truncate_disabled`, `is_root_user_set` |
| Table | `column`, `primary_key`, `unique`, `index`, `check`, `parent`, `is_update_disabled`, `is_delete_disabled` |
| Column | `name`, `datatype`, `is_not_null`, `default`, `identity`, `old_name` |

- Every key becomes SQL; who may reach what and error texts belong to routes. Electron adds nothing by itself: a table has exactly its written columns. Lists: `POSTGRES_DATATYPE`, `POSTGRES_INDEX_METHOD`, `POSTGRES_COLUMN_FORBIDDEN`.
- `on` and `where` go between brackets Electron writes (`(<on>) WHERE (<where>)`): one that closes a bracket it did not open, or leaves one open, stops startup when read (`schema::brackets_close`; brackets in texts or quoted names not counted). The rest is asked of Postgres on an empty trial table, before anything is applied.
- Index and unique-rule names are made from table, columns and condition (`users_email_btree`, `users_username_role_unique`, `slot_resource_id_where_status_1_unique`), so a changed condition is a new index: old removed, new built. A check's `name` is its constraint name.
- `parent`: a foreign key `ON DELETE CASCADE`, the one kind Electron writes, known by its comment (`electron: parent <table>`). Startup checks: column and table exist, the table has a one-column primary key of the column's datatype, the table is not `is_delete_disabled`, and a btree index, unique rule or primary key starts with the column. Existing rows naming a missing parent stop the start. Electron's tables have none.
- Guards are triggers `electron_*`: `is_updated_at_set` sets `updated_at` on update where the column exists; `is_truncate_disabled` refuses `TRUNCATE`; `is_update_disabled`/`is_delete_disabled` refuse every update/delete.
- `electron_refuse(code integer, message text)` (`response::refuse_function`) is the one non-guard function, written again at every applying start beside the guards' two functions (it shares its name with the guards' `electron_refuse()` trigger function).
- `is_root_user_set` (`function/users.rs`): at every start the root user exists (`ROOT_USER_ID`, `ROOT_USER_USERNAME`, `ROOT_USER_ROLE`), its password is `config_root_user_password` as an Argon2 hash (`.env` always wins), and its `permissions` are the ids of every `is_permission` route at that start. Otherwise a user like any other. Needs `users` with `id`, `username`, `password`, `role`, `permissions`. `false`: Electron never writes `users`. Skipped read-only. Two servers starting at once on a new database both start (the second finds the root user there).

| What | Rule |
|---|---|
| Added when missing | Extension, table, column, primary key, unique rule, index, check, parent, guard |
| Changed | A column renamed by `old_name`; a differing default set again; a check whose `sql` changed replaced |
| Removed | An index, unique rule, check or parent Electron made that the file no longer lists; a guard switched off |
| Never touched | Tables, columns, indexes and checks Electron did not make (known by comment `electron`, and `electron: <sql>` on a check) |
| Refused, startup stops | `electron guide schema`. A trial-table refusal is answered with Postgres's code and words |

- Three steps (`migrate::apply_locked`): 1, tables, columns, checks, parents, guards in one transaction; 2, unique rules and indexes one by one `CONCURRENTLY` (a failed build stops startup and is rebuilt next start); 3, every `sql` entry in name order in one transaction, last so entries can rely on step 2 (`ON CONFLICT` on a unique rule failed at a first start when run earlier). A refused entry stops startup with Postgres's code and words (`'sql' entry 'seed' is refused by Postgres: ERROR 42P01: ...`); steps 1 and 2 stay.
- Postgres's words about the schema are printed whole (`postgres::described`: code, words, detail, hint, rule, table, column).
- Two starting servers apply one after the other (an advisory lock, retried, never awaited inside a query).
- Read-only: applies nothing; a missing or differing table or column stops startup, and so does a database without `electron_refuse(integer, text)` (`function 'electron_refuse(integer, text)' is not in the database`).
- Shipped tables (root `schema.json`): `users` (19 columns; unique `username` + `role`; never deleted), `log_api` (never updated), `message`, `test`.

## Middleware (`src/router/middleware.rs`)
- `middleware::check` runs before every route, in order: 1 the entry (`HEAD` uses `GET`'s), 2 token, user, role, permission, 3 rate limit, 4 cache (a kept answer is sent, the route does not run), 5 the route, 6 the log (a crash answers 500 `something went wrong`, printed with file and line). Project routes are added to the same router before the layer (`router::create`). No user id skips a check; the root user passes by role 1 and its permissions. A path or method no route has never reaches it.
- `user_check_mode`: `token` reads nothing, but refuses (401 `token ended: renew it`) a token made before this server ended its user's tokens (`AppState.ended`, `token::Ended`); `postgres` reads the `users` row each request: deactivation applies at once (403), and a token older than the last password change or logout is refused (401).
- Rate limit: 429 with `Retry-After`; the caller is the user on a token route, the address otherwise (IPv6 by its first 64 bits). In memory, one process; windows start at a caller's first call; ended ones removed on a timer. On a token route the token is checked first, so a call without a valid one is 401 and not counted; guessing is limited on `/login` and `/signup`, by address.
- CORS (`middleware::cors`, `Cors`), a layer around the whole router: `none` answers nothing (only Electron's own pages can call from a browser); a list answers a preflight 204 for a listed origin (methods, `authorization, content-type`, `CORS_MAX_AGE_SEC`) and 403 otherwise, and names the origin on every answer to it; `*` the same for any. No cookies, so credentials are never allowed.

## Cache (`src/function/cache.rs`, the middleware)
What a project writes: `electron guide cache`.
- Every entry ships `null` except `GET /public/object-group/{table}` and `GET /private/object-group/{table}`: `{"ttl_sec": 10, "is_per_user": false}` (the costliest read; a project wanting live counts writes `null`).
- Kept: a 200 `GET` answer, keyed by route id, path with query string as sent, and user when `is_per_user`. Not kept (`middleware::is_kept`): an answer the route compressed itself, one over `CACHE_ANSWER_BYTES_MAX` (1 MB), a download (`content-disposition`): only body and type are kept. So a cached export runs every call.
- Startup refuses `is_per_user: true` without a token and `false` on a `/my` route.
- Ends only by time (1 to `CACHE_TTL_SEC_MAX`); a write does not clear it; no caller can skip it. `/my/profile` writes `last_active_at` and must not be cached.
- Made once (`Store::making`): concurrent askers for a missing answer wait for the first.
- Kept once (`cache::Stored`): gzip when JSON that compresses (most answers), else as made; a caller not reading gzip gets it decompressed. `CACHE_ANSWER_BYTES_MAX` (1 MB) is the size as made, before gzip; `CACHE_BYTES_MAX` (64 MB) counts what is kept (body, key, `CACHE_ITEM_BYTES`). A 1.9 KB answer: 2.4 KB before (both copies), 0.5 KB now, plus key and `CACHE_ITEM_BYTES`.
- In memory: least recently used go first; ended ones dropped each minute; per server; emptied by a restart.
- Step 4, after token, role, permission and rate limit: a user who loses access gets no kept answer. Hits carry `x-cache: hit` and are logged.

## Access (`src/function/access.rs`)
What a project writes and what each key means: `electron guide access`.
- Routes that take an `access`: `access::ROUTE` (each has one, `load::api_read`; fixed-field routes such as `/login` have none), one table of every fact about each: its tier, its work (`access::Work`: user read, profile, object read, group, export, create, update, switch, delete, import, ...), whether its rows are the caller's own, whether `users` names `allowed_column` there, whether `users` is required. The route functions (`access::route(call.key())`), the API list and the checks read it there; nothing is guessed from a path. `access::parse` checks everything the guide says, asked by what each route is (reads or writes, about `users` alone, needs `users`, finds own rows, writes, updates, deletes, switches, exports), every problem named (`'api.json': 'PUT /my/profile-update': 'access': table 'users' cannot allow 'role' (it has its own route)`; `command::Problem::read` gives a line saying `'access': ` after its key the topic `access`).
- Each table under a route names exactly one of `allowed_column` and `blocked_column` (`access::parse`; both or neither stops the start, named); an allow list is turned into a block list of every other column at start (`Rule::blocked_column`), so every route applies the two alike. A route taking no column (delete, switch) names `blocked_column: []`.
- `users` has no choice: it names `allowed_column` wherever it is shown to anyone but its owner and an admin, or changed (`Route::is_users_allowed`). Written the other way, startup says what to write (`... so it names allowed_column, the only columns answered, and no blocked_column: write {"users": {"allowed_column": ["id", "name"]}}`). Why allow lists there: as block lists, a user wrote their own tenant column and joined another tenant, and a relation under `/my` answered another user's whole row.
- Constants: `USERS_OWN_ROUTE_COLUMN` and `SYSTEM_COLUMN`/`USERS_SYSTEM_COLUMN` are never allowed under the updates; `USERS_READ_BLOCKED_COLUMN` (`password`) is blocked on every read; `DEACTIVATED_COLUMN` is taken by no object create, update or import, blocked or not. Ownership is nowhere in `constant.rs`: a project names its column.
- The `/admin` object routes ship with only `test` under each (so routes can be tried); those of `/public`, `/private` and `/my` with `{}`, reaching no table until a project writes theirs. `users` is never the table an object read reads (400 `table 'users' has its own routes (user-read)`), only what a `relation` brings. A schema without `users` has every entry `{}`.
- A route's answer after a write is the row as that tier reads it (owner: `GET /my/profile`'s list; admin: `GET /admin/user-read`'s).
- A table under a deactivate route is told what it lacks (`table 'message' needs a column 'deactivated_at' of type timestamptz, which says a row is switched off`).

## Object writes (`src/function/object.rs`, `src/function/buffer.rs`)
What a caller sends and gets: `electron guide write`. Nothing here knows a particular table.
- Create on `/public`, `/my`, `/admin` (no private one). The body is checked against `object::Writable` (made at startup): the table's columns minus `SYSTEM_COLUMN`, `DEACTIVATED_COLUMN` and `blocked_column`. Refused: 400 `table 'x' cannot be created in`, a column not accepted, an empty body (`send at least one column`), and what Postgres refuses (What Postgres refuses).
- Update on `/my`, `/admin`: `id` required; only the key sent is 400 `send at least one column to change`. `updated_by_id` the caller, `updated_at` the database's.
- Deactivate/activate (`object::switch`) and delete: keys 1 to `OBJECT_ID_MAX`, each once (400 `'id' holds 1 to 100 values`, `'id' is a list of whole numbers` / `'id' is whole numbers, comma separated`, `'id' names 5 twice`). One statement, all or nothing: 404 `row not found or already deactivated` (activate: `not deactivated`), `row not found`. Delete keys are in the query string: a DELETE has no body a proxy must keep. No soft delete.
- `obj_list` (1 to `OBJECT_LIST_MAX`): one statement writes all rows, hence same columns; update: 404 `1 of 2 rows not found: nothing is updated`. Only object routes take it.
- Buffer (`?mode=buffer`; `mode=now` by default): what can be known at arrival is refused then, in a create's words. A worker writes per table and column set, one statement of at most `OBJECT_BUFFER_STATEMENT_ROWS`, when `buffer_rows` wait (1 to `OBJECT_BUFFER_ROWS_LIMIT`; shipped on `test` under the admin create, 100) or every `OBJECT_BUFFER_FLUSH_SEC`. Unwritten rows (Postgres out of reach) go back in front; one write at a time; on stop the write in progress ends, then all left are tried `OBJECT_BUFFER_STOP_TRIES` times (log lines too). Past `OBJECT_BUFFER_ROWS_MAX` waiting a create is 503, never dropped. The monitor's Memory tab shows the count.
- Import (`object::import`): three admin routes, each its own id and `access`. `COPY` loads the CSV into a per-call table (`IMPORT_TABLE`, the file's columns with the table's types and none of its rules); one statement writes from there, in one transaction. At most `IMPORT_ROW_MAX` rows and `IMPORT_BODY_BYTES_MAX`; these routes alone exceed `REQUEST_BODY_BYTES_MAX`. File values are what Postgres reads (no empty-text check). Header: only columns the route takes, each once, the key for update/delete. Measured locally, 100,000 rows (7.6 MB) into `test`: create 3.7 s, update 3.5 s, delete 0.13 s.
- With `config_is_read_only` every write is 403, users and messages too. `users` and `log_api` are refused under object write routes at startup.

## Every answer (`middleware::outer`, around everything)
Outermost, so it covers answers for no route and no method.
- `SECURITY_HEADER` on every answer: `x-content-type-options: nosniff`, `x-frame-options: DENY`, `referrer-policy: no-referrer`. Pages (`text/html`) add `PAGE_CONTENT_POLICY`: code and style of its own server (inline too), own images, calls anywhere (the API runner), no framing.
- JSON of `COMPRESS_BYTES_MIN` (1024) bytes or more is gzipped for callers that accept it (`vary: accept-encoding`), here or, for a kept answer, by the cache (which keeps the gzip). Exports pass as they are; pages and the API list are compressed once at startup (`response::Kept`).
- `x-request-id` (`middleware::request_id`: server start, process, request number) on every routed answer and its `log_api` row; exposed to other origins (`CORS_EXPOSE_HEADER`); the monitor shows it beside failed requests.
- One shape (`response.rs`): `{"status": 1|0, "message": ...}`. Unknown path 404 `route not found`; inactive 404 `route is switched off`; wrong method 405 `method not allowed`.

## Limits that protect the server (constants, no setting)
- Connections (`start::serve`): HTTP/1.1. Idle or slow-to-send past `CONNECTION_IDLE_SEC` (75): closed. On stop no new connections, requests finish, what is still open after `SHUTDOWN_WAIT_SEC` (30) is closed, and log lines are written.
- A request: `REQUEST_TIMEOUT_SEC` (330) including its body (408); body at most `REQUEST_BODY_BYTES_MAX` (imports `IMPORT_BODY_BYTES_MAX`; project file routes `ROUTE_FILE_MB_MAX`).
- Every pool connection (`postgres::pool_create`): statement `POSTGRES_STATEMENT_TIMEOUT_SEC` (30; 504), lock wait `POSTGRES_LOCK_TIMEOUT_SEC` (10; 503), idle transaction `POSTGRES_IDLE_TRANSACTION_TIMEOUT_SEC` (60) (`response::stopped`). Long work sets its own: export, import (`IMPORT_TIMEOUT_SEC`), schema, log cleanup. PgWeb's pool times its own work.
- Exports: `EXPORT_CONCURRENT_MAX` (4) at once (each holds a connection); one more is 503; `EXPORT_CALLER_MAX` (1) per caller (`middleware::counted`: the user, else the address as the rate limit sees it), one more 429, freed when the file is whole; a caller leaving, or not reading for `EXPORT_STALLED_SEC` (20; the queue stays full), cancels the statement. One user's 4 unread exports held every turn.
- Password hashing: `PASSWORD_HASH_CONCURRENT_MAX` at once; no connection is held while waiting.

## Postgres connections (`src/postgres/mod.rs`)
One pool of `POSTGRES_POOL_SIZE_MAX` connections, used two ways (and `POSTGRES_HEALTH_POOL_SIZE` more of its own for `GET /health`):
- **Shared** (`postgres::Shared`): a standalone statement (a read, one write, a login) is pipelined on a connection other requests use too, so a request never waits for a free connection. Measured 48 ms from the database: 20 unshared connections capped at 400 requests/s; shared, 200 callers got 3,400. Beside the database it costs about nothing.
- **Alone** (`Pool::get`): transactions (import, monitor, query routes), copies (export), group reads, log writes, the schema.
- Sharing's price is waiting behind earlier statements; three rules keep it small, each measured:
  - Lanes (`Lane`): `POSTGRES_SHARED_KEYED_MAX` for key lookups (user check, login, profile), `POSTGRES_SHARED_WRITE_MAX` for row writes (each waits for its commit; a lookup behind one waited too), `POSTGRES_SHARED_READ_MAX` for table reads.
  - A read earns its place (`Shared::read`): reads are timed by text; a new one, or one usually slower than `POSTGRES_SHARED_READ_TIMES` x a keyed statement plus `POSTGRES_SHARED_READ_MICROS`, runs alone, and returns to sharing when quick (an index added). With 40 slow reads running, quick reads kept 3,000/s at 0.3 ms (before: 16/s, 2.5 s).
  - Each request takes its lane's connection with fewest statements in flight, skipping one silent for `POSTGRES_SHARED_SILENT_TIMES` the usual time.
- A new route: key lookup `shared.get(Lane::Keyed)`; row write `shared.get(Lane::Write)`; caller-shaped read `shared.read(sql)`; transaction, copy or cancel `pool.get()`. Never `SET` or cancel on a shared connection.
- Warm and alive: `POSTGRES_POOL_WARM` shared connections open before the first request, `POSTGRES_POOL_WARM_ALONE` more rest for work alone; the pool hands out the last used; resting connections are probed (`POSTGRES_KEEPALIVE_*`) and closed when unacknowledged (`POSTGRES_UNANSWERED_TIMEOUT_SEC`); a dead one is replaced when next looked at, and a read whose connection died is retried once elsewhere. Every connection is UTC with the statement, lock and idle limits.
- Trips once warm: every route one (two the first time a statement is used on a connection: prepare, then kept), monitor one, export two, import eight; an `/admin` route adds one for its user check.
- One trip per call wherever possible: statements prepared once per connection and kept (`postgres::kept`, at most `POSTGRES_STATEMENT_KEPT_MAX`), a new statement asked in the same trip that prepares it (`postgres::rows`: value types said up front), writes answer with `RETURNING`, checks ride inside the statement.

## Startup (`src/start.rs`, only startup, in this order)
`Project::start` builds the runtime and runs it; `electron` and a project's program start the same way. The steps are functions that answer their problems (`read`: 1; `connect`: 2; `prepare`: 3 to 5 and the shared state; `serve_until`: 6), so `electron test` runs the same start; only `run` ends the process on a problem.
1. Check what the program declared (`Project::problems`). Read and check the settings, tunables written and declared project settings, then `schema.json`, `meta.json`, `api.json` (stopped first by a folder holding `access.json`), each laid on Electron's (`load.rs`, `core.rs`, `postgres/schema.rs`, `function/access.rs`); `api.json` against the routes and code registered, its entries' `access` against the schema; the static files (`function/page.rs`) with `config_root_page` one of the pages. `electron core [routes|<route key>|<table>]` (`COMMAND_CORE`, `command::core`) prints Electron's three files and statements, or one line per route, or one route (entry with its `access`, statement) or table (with the `access` of each route naming it), and ends; `electron guide [<topic>|all]` (`COMMAND_GUIDE`, `guide::text`) prints the guide's index, a topic or all, and ends; `electron format [--check]` (`COMMAND_FORMAT`, `format::run`) lays out the folder's three JSON files, or only fails naming those not in layout, and ends (layout: `format.rs`'s head; never checked at start, whitespace must not stop a server; Electron's root files, `example/`'s and the guide's 8 `json` examples are held to it by `format::tests`; `tests.json` is laid out too when there); `electron new <folder> [--postgres-url <url>]` (`COMMAND_NEW`, `new::run`) makes a files-only project in a new or empty folder and ends: `.env` (`load::KEYS` in order; `config_postgres_url` the given URL or `NEW_POSTGRES_SERVER/<folder as a name>`; secrets of `NEW_*_BYTES` random bytes as hex, `.env` mode 0600, never printed), the three `core::EMPTY_*` and a one-test `tests.json` laid out, `AGENTS.md` (`new::AGENTS_LINE`, which the start topic shows: a test), `.gitignore`, and the deploy topic's files-only `Dockerfile` at the package version without `COPY sql`/`static` (read from `GUIDE.md`, so the two cannot drift). `electron migrate` (`COMMAND_MIGRATE`) moves the folder's `access.json` into `api.json` and ends (A project). Any other word, or one more than a command takes, is refused (`command::read`). `--json` (`COMMAND_JSON`, anywhere; a start, `schema-plan`, `format`, `test`, `new`, `migrate`): stdout is one JSON object (shapes: `electron guide errors`); the start's lines (`command::say`) go to stderr; a problem stays a line where raised and `command::Problem::read` takes its file, key and topic from the wording (`'<file>': '<key>': ...`, `table '<name>'`, a setting's key, `see 'electron guide <topic>'`, else the file's topic from the guide's head table, `guide::file_topic`).
2. Open the Postgres pool and run one query (`postgres/mod.rs`); stop if it does not answer.
3. Apply the schema (`postgres/migrate.rs`); read-only: only check it. `electron schema-plan` (`COMMAND_SCHEMA_PLAN`) stops here instead: prints what a start would change and its SQL (`migrate::preview`), then lists the `sql` entries without trying them, applies nothing and ends. What the plan would refuse is printed as the error; an index or `sql` entry Postgres would refuse is found only by a start.
4. Set the root user (`function/users.rs`), when `is_root_user_set` and not read-only.
5. Make each route ready (`route::prepare`): statements read and prepared (`statement::prepare`), functions taken.
6. Serve, with the rate-limit and log timers and the jobs (not read-only). On stop: no new job runs, requests finish, a running job has what is left of the time, waiting log lines are written.

## Tests of a project (`src/test.rs`; what a project writes: `electron guide test`)
- `electron test` (`COMMAND_TEST`) reads `tests.json` (`TESTS_FILE`; a start never does) and step 1, checks the file against the routes (`test::parse`: every problem at once), refuses (exit 2) a `config_postgres_url` with any host not `TEST_LOCAL_HOST`, a unix socket or none (`test::local`: also `host`/`hostaddr` after `?`, `%XX` decoded; never on a hosted server, whatever its user may do), then makes `TEST_DATABASE_PREFIX` + the `.env` database's name + 16 random hex (cut to `TEST_DATABASE_NAME_BYTES_MAX`) from the server's `TEST_MAINTENANCE_DATABASE`, never connecting to the `.env` one. Steps 2 to 5 run on it (`config_is_read_only` set false), it serves on `TEST_BIND_ADDRESS` port 0 without jobs, the users are inserted (Argon2 of `TEST_PASSWORD_BYTES` random bytes), the steps are called over HTTP (a client of its own, `Connection: close`, `TEST_CALL_TIMEOUT_SEC`), then the server is stopped and the database dropped `WITH (FORCE)`. The run is a spawned task, so a panic or Ctrl+C still drops it.
- A step's token is made as a login would (`token::pair`, role and permissions read from the row), not by `POST /login`, whose rate limit and switch a project sets.
- `command::say` is silent under `test`; exit codes `TEST_EXIT_*` (2: could not run, through `command::stop_with`).

## Electron's routes (`src/router/mod.rs`)
Each function is registered once under its entry's `code` (`router::electron`: `named("page", page)`), in sections: index, page, pgweb, public and private, my, admin. A route that is only a statement has no function (its entry names `sql`, as three message routes do). Each is a `project::Handler`: takes values from the call (`call.text("username")`), calls one function of its subject's file, returns its answer.
- `pub(crate)` on `Call` and `Answer` for Electron's functions only: shared state (`app`), the route's key (the name its `access` is read by, so one function serves every tier), headers (a kept answer's 304, the refresh token), who connected (PgWeb), `take`, `take_rest`, `take_file` (moved, not copied), `Answer::ready`.
- The router (`router::create`, one `serve` for every route) reads path, query and body only where the input takes them; the body limit is the route's (`Route::body_bytes_max`, read by the router and the middleware's 413: `IMPORT_BODY_BYTES_MAX` for Electron's file routes, `ROUTE_FILE_MB_MAX` for a project's, else `REQUEST_BODY_BYTES_MAX`). The middleware is layered on each route and handed it.

| Route | Answer |
|---|---|
| `GET /` | The server runs; touches nothing else |
| `GET /health` | 200 when Postgres answers, else 503; a query string is ignored. Asked on its own connection (`AppState.health`, `POSTGRES_HEALTH_POOL_SIZE`), apart from the pool, so a pool busy to its last connection does not look down |
| `GET /info` | `version`, `signup_role`, `permission` (id and route of each permission route), `meta` (labels laid on Electron's). Made once at start |
| `GET /openapi.json` | The API list (API page) |
| `POST /signup`, `POST /login`, `POST /token-refresh` | See Users |
| `GET /page/{name}`, `GET /static/{*path}` | A packed page (`pgweb`, `api`, `monitor`) or the project's; a static file |
| `POST /pgweb` | One PgWeb action |
| `GET /public/user-read`, `GET /private/user-read` | Users as others see them; public off and empty as shipped. A deactivated user only when the entry allows `deactivated_at` |
| `GET /<tier>/object-read/{table}`, `-group/`, `-export/` | Read, Group, Export, on the four tiers; the private export ships on, reaching no table |
| `POST /<tier>/object-create/{table}`, `PUT .../object-update/`, `PUT .../object-deactivate/`, `PUT /admin/object-activate/`, `DELETE .../object-delete/`, the three `/admin/object-import-*` | Object writes. Every `/public/object-...` route ships off |
| `GET /my/profile`, `PUT /my/profile-update`, `/my/username-update`, `/my/password-update`, `/my/account-deactivate`, `POST /my/logout` | The user's own row, login name, password, account, sessions |
| `GET /my/api-usage` | The caller's calls of the last `day` days, by route (Monitor) |
| `/my/message-*` (five) | Messages |
| `GET /admin/monitor`, `POST /admin/query-read`, `POST /admin/query-export` | Monitor; Query. Root role |
| `GET /admin/user-read`, `POST /admin/user-create`, `PUT /admin/user-update`, `-password-update`, `-username-update`, `-permission-update`, `-role-update`, `-deactivate`, `-activate`, `-logout` | Users, one route per job |

### What Postgres refuses (`response::refused`)
One mapping for every route that reads or writes rows, including a project's statement and `Failure::postgres`; a refusal caused by the caller or the schema is never a 500.
| SQLSTATE | Answer |
|---|---|
| `23505` unique | 409 `already exists: <rule>` (`users`' own: `username already exists`) |
| `23P01` exclusion | 409 `conflicts with another row: <rule>` |
| `23503` foreign key | Missing parent: 400 `no such parent row: <rule>`. A parent removed while rows of a non-`parent` key still belong to it: 409 `rows of another table still belong to it: <rule>` |
| `23514` check | 400 `check failed: <rule>` |
| `23502` not null | 400 `'<column>' cannot be null` |
| Classes `22`, `23`, `P0`, `44`, `54` otherwise (`REFUSED_CLASS`) | 400 with Postgres's words |
| Class `40` | 409 `another change was made at the same moment: try again` |
| `EL400`, `EL403`, `EL404`, `EL409` | That status with the statement's words (`electron_refuse`, `response::chosen`). Any other `EL` state (`EL000` for a bad code or null message, or one a statement raised) falls to 500: a statement cannot forge another status |
| `25006` read-only | 403 `nothing is written here (config_is_read_only)` (`response::read_only`) |
| `57014`, `55P03` | 504, 503 (`response::stopped`) |
| A connection lost | 503 `postgres cannot be reached` |
| Anything else | 500 `something went wrong`; the server prints all of it (`postgres::described`) |

`/admin/query-read` is outside it: every refusal there is answered in Postgres's words.

## Read (`src/function/read.rs`)
One engine for every row read; it knows no table. A route says which table and columns may be read (`read::Table`, made at startup); the caller says the rest (`electron guide read`, `relation`). Limits: `READ_LIMIT_DEFAULT`, `READ_LIMIT_MAX`, `READ_FILTER_MAX`, `READ_LIST_MAX`, `READ_RELATION_MAX`, `READ_RELATION_ROWS_DEFAULT`, `READ_RELATION_ROWS_MAX`.
- Relations (`read::Tables`) are read in the same statement, as part of each row's JSON: one trip. `to` must be in the other table's `found_by` (`schema::is_found_by`, the parent rule: a btree index, unique rule or primary key starting with it, no `where`), made at startup, else 400: a `to` read whole once per row let 40 reads of 1,000 rows hold the whole pool. `row` and `rows` take the newest by the other table's key, the order led by `to` so its index finds them. The key added is `as` (`read::is_key_name`, since it is written into the statement) or the table's name; one key twice is refused.
- Keyset pages: the order always ends with the key, so no row is skipped or repeated; empty values sort last ascending, first descending. The page condition puts the first order column alone in front (`t."created_at" <= $1 AND (...)`), without `IS NULL` for a never-empty column, so its index starts at the page (1,000,000 rows, 600,000 deep: 352 ms before, 0.5 ms after). An ascending order on a nullable column has no such start.
- Encoding (`src/function/encode.rs`, `Style::Api`): Postgres sends raw column bytes and Electron writes JSON in one pass (about 40% less database work per read). Output equals `row_to_json` (a test holds it for every datatype): numbers with every digit, json as is, times in UTC (connections are UTC).
- Values are sent as text, cast in SQL, typed up front; statements are kept per connection (`postgres::kept`). One extra row is read to know whether a page follows. Measured on 100,000 users: 100 rows in 0.2 ms; with parent and child count in about 1 ms.
- `owner` of a `/my` read is the engine's own (`read::Request.owner`), so no filter reaches another's row; a relation under `/my` brings only the caller's rows of the other table; `users` comes by its `allowed_column`, never deactivated (`USERS_ACTIVE_ONLY`).
- 400 with what is wrong: unreadable column (also in filter or order), unknown query key, operator unfit for the column, a value Postgres cannot cast (its words), an `after` of another list.

## Group (`function/group.rs`)
`electron guide group` (`GROUP_COLUMN_MAX`). A column named `count`, or a taken value named like a grouped column or the count, is refused (400, the clash named). A list column counts a row once per value; an empty list is in no group. Each tier has its own `access`, in its `object-read` shape. Stopped past `GROUP_TIMEOUT_SEC` (504), on the server too. Measured: about 200,000 rows in 0.015 s.

## Export (`src/function/export.rs`, `read::export_sql`)
- Four tiers, each its own `access` in its `object-read` shape (a table can be read but not exported); in a read-only transaction. Query keys: a read's minus `after` and `relation` (refused); `limit` defaults to `EXPORT_ROW_MAX`.
- `COPY (SELECT ...) TO STDOUT WITH (FORMAT csv, HEADER true)`: `COPY` takes no parameters, so values are inlined as `E'...'` texts (`read::inlined`) in one pass, never re-read (a value like `($2::text)` stays text; tested). Chunks pass through (`EXPORT_CHUNK_BYTES`, `EXPORT_QUEUE_CHUNKS`): no row held, a slow caller slows Postgres.
- Refusals come before the first row, as JSON. Stopped past `EXPORT_TIMEOUT_SEC`. `text/csv`, named after the table, `no-store`, never cached. Measured: 193,853 rows (13 MB) in 0.06 s.

## Query (`src/function/query.rs`)
`POST /admin/query-read` (rows, at most `READ_LIMIT_MAX`) and `POST /admin/query-export` (CSV `query.csv`, at most `EXPORT_ROW_MAX`), body `{"query": "SELECT ..."}`. No `access` applies (password hashes too), so both ship `role: [1]` with a permission.
- Postgres prepares the statement alone first (one whole statement, so it cannot break out of the wrapper); nothing is decided by reading the text. A trailing `;` is taken; `$1` refused.
- Runs as `SELECT * FROM (<query>) LIMIT n` in a read-only transaction, always rolled back. Refusals 400 in Postgres's words. Stopped past `QUERY_TIMEOUT_SEC` (504), a file past `EXPORT_TIMEOUT_SEC`.

## Messages (`src/function/message.rs`, table `message`)
The one module written for a use. `user_id` is the other user on all five `/my` routes; no `access`.
- Send, mark read, thread delete are packed statements (root `sql/my_message_*.sql`) refusing with `electron_refuse`, in `Lane::Write`. Inbox and thread are functions, since their pages use the tunable read limits.
- Send (`user_id`, `description`, at most 5000 characters by `message_description_length`): checked in one statement, in order: not to oneself (400), caller deactivated (403 `account deactivated`), other user missing or deactivated (404 `user not found`).
- Inbox: one row per conversation, newest first (`user_id`, `name`, last message `id`, `description`, `created_at`, `is_mine`, `unread_count`); cost follows conversations, not messages. Thread: newest first. Both `{"rows", "after"}` with `limit` and `after` (the last message id).
- Mark read sets `read_at` on the other user's messages (`{"marked": 2}`); a GET writes nothing. Thread delete hides per side (`is_creator_deleted`, `is_receiver_deleted`) and removes rows both deleted (`{"deleted": 3}`).
- Indexes `created_by_id, received_by_id, id` and the reverse. A project without messages switches the five off; writing `message` under object routes bypasses these checks.

## Monitor (`src/function/monitor.rs`, `static/monitor.html`)
Read-only transactions stopped past `MONITOR_TIMEOUT_SEC` (504). The log lags by `LOG_FLUSH_SEC`; `is_log: false` routes are not counted.
- `GET /my/api-usage`: last `day` days (`USAGE_DAY_DEFAULT`, at most `LOG_RETENTION_DAY`): `{"day", "count", "failed_count", "api": [{"api", "count", "failed_count", "last_at"}]}`, failed being 400 and above; uses index `created_by_id, created_at`.
- `GET /admin/monitor?view=` (`role: [1]`, not logged): `users` (totals, roles, permissions with holders, created and seen per day/week/month, UTC); `log_api` (last `MONITOR_LOG_HOUR` hours, one pass with `GROUPING SETS`: totals, statuses, methods, busiest paths, slowest, failing, callers, latest failures, a `MONITOR_TIMELINE_DAY` timeline; lists of `MONITOR_ROWS`); `database` (info, pool, queries past `MONITOR_LONG_QUERY_SEC`, tables, `pg_stat_statements` when installed); `memory` (`/proc` on Linux, history every `MEMORY_SAMPLE_SEC`, what the server holds); `app` (server, pool, cache, tasks, routes, settings with secrets as `set`/`not set`).
- `/page/monitor` follows Atom's monitor layout. Its theme, look, account header, dialogs and account code are copied from the API page between markers (`page: theme`, `page: look`, `page: account header`, `page: dialogs`, `page: account`); a test fails when they differ, so change both files.

## API log (`src/function/log.rs`, table `log_api`)
- One row per request to an `is_log` route, any status: `request_id`, `created_at`, `created_by_id`, `api_id`, `method` (`LOG_METHOD`), `status_code`, `response_time_ms`, `ip_address` (as the rate limit sees it), `error` (cut at `LOG_ERROR_LENGTH_MAX`). Never a body or query string.
- Buffered (`log::Buffer`), written in one statement every `LOG_FLUSH_SEC` or at `LOG_FLUSH_ROWS`; failures wait up to `LOG_BUFFER_ROWS_MAX`, then the oldest drop. On stop the lines are written; killed, at most `LOG_FLUSH_SEC` is lost. Nothing is logged read-only.
- Indexes: btree `created_by_id, created_at` and btree `created_at`. Not `brin`: after cleanup refills old pages every range spans old and new times, and reads by time became full scans.
- Rows older than `LOG_RETENTION_DAY` are deleted at start and daily, `LOG_RETENTION_BATCH_ROWS` per short transaction, oldest first. Add a btree only for a real query.

## Users (`src/function/users.rs`, `src/function/token.rs`)
What a caller sees: `electron guide users`, `access`, `security`.
- One `username` per `role`. Passwords 8 to 200 characters, Argon2id (`PASSWORD_HASH_*`) off the request threads; each hash holds `PASSWORD_HASH_MEMORY_KB` (19 MB), so `PASSWORD_HASH_CONCURRENT_MAX` (4) at once.
- `/signup` only for `config_signup_role` (403 otherwise). Value formats are only `schema.json` checks (`users_email_format`, `users_mobile_format`, lengths), which the API page also checks; no route has its own format rule. `parent_id` is a plain number, unchecked.
- `/login`: 401 `wrong username or password` for unknown user and wrong password alike, after the same work; deactivated 403.
- Tokens: JWT HS256 with `config_token_secret_key`, nothing stored; `{access_token, refresh_token, access_token_expires_at, refresh_token_expires_at}`; claims `id`, `type`, `role`, `permissions`, `iat`, `exp`. The short access token bounds how long `token` mode trusts stale claims.
- `/token-refresh` (`is_token: false`; checks the refresh token itself) re-reads the user: deactivated 403; made before `password_changed_at` 401 `password changed: log in again`, before `session_ended_at` 401 `logged out: log in again` (`token::ended`).
- Logout (`users::logout`) writes `session_ended_at`; `postgres` routes refuse older tokens at once (`middleware::user_check`), `token` routes at expiry, or at once on the server that ended them: `token::Ended` (user id to the second it ended their tokens; a token made in that second passes, so a new password's pair does) is set by logout, deactivation, a password change and a change of `USERS_TOKEN_COLUMN` (`role`, `permissions`); dropped by the cleanup timer once older than `ACCESS_TOKEN_EXPIRE_SEC`. Per process: another instance does not hear of it and a restart forgets it, bounded by the token's life. `/token-refresh` reads role and permissions from the row, so a renewed token carries the change. `TOKEN_CLOCK_TOLERANCE_SEC` covers server/database clock difference. The root user can be logged out.
- Own-row writes (`/my/profile-update`, `-username-update`, `-password-update`) carry `deactivated_at IS NULL` in the `UPDATE`, so a deactivated user is stopped in the same trip and these need only `token` mode.
- `/my/profile` is the one place `last_active_at` is written, at most once per `USERS_LAST_ACTIVE_SEC`, in the read's trip (read-only: only reads). `/my/password-update` answers a new pair; the root user is refused.
- Own and admin updates share code (`users::update`, `users::password_update`, `Changer`); their open body's columns are made at startup (`access::Users`, `users_update_taken`) and checked with `input::check`; Postgres casts values (`jsonb_populate_record`). Each set of columns sent is its own kept statement.
- An admin's reach (`users::reach`, `out_of_reach`, `grant_check`): a caller other than the root user (`ROOT_USER_ID`) changes (`/admin/user-update`, `-password-update`, `-username-update`, `-permission-update`, `-role-update`, `-deactivate`, `-activate`, `-logout`) only a user not of `ROOT_USER_ROLE` whose `permissions` are within its own, said in the `UPDATE` (`u.permissions <@ $n`) so it is decided in the same trip, and gives only permissions it holds; 403 naming the permissions it lacks. A sub-admin holding only `-permission-update` gave itself every permission, then set others' passwords.
- Each admin action on a user is its own route (own permission, rate limit, log line). `/admin/user-permission-update` writes the whole list: whole numbers, each once, each an `is_permission` route id, `[]` for none. `/admin/user-create` takes `username`, `password`, `role` only.
- Deactivation writes `deactivated_at`, `deactivated_by_id`, `deactivated_reason`; activation clears them; already in that state 409. Unknown `id` 404 `user not found`.
- The root user (id 1) keeps its login name, role and state, and its password comes only from `.env`; role 1 is given to nobody else; an admin-given role is 1 to 32767.
- Every `/admin` route ships `"role": null, "is_permission": true`, `user_check_mode: postgres`; the root user holds all permissions, given at each start.

| Tier | Token | Touches |
|---|---|---|
| index (`/login`, `/signup`, `/token-refresh`) | None; takes a credential, answers tokens | |
| `/my` | Always | The caller's own data |
| `/admin` | Always, by permission, `postgres` check | Anyone's, named by `id` |
| `/public` | None | What anyone may read |
| `/private` | Any logged-in user | What every logged-in user may read |

## API page (`src/router/openapi.rs`, `static/api.html`)
- `GET /openapi.json`, made once at startup: every route with inputs from `input` and its entry as `x-` keys (`x-id`, `x-active`, `x-auth-required`, `x-roles-allowed`, `x-permission`, `x-user-check-mode`, `x-rate-limit`, `x-log`, `x-cache`). Electron's routes in `router/mod.rs` order, then the project's.
- Fixed choices (`Field.options`: `mode`, monitor `view` and `group`, a page's `name`) publish as `enum`, the default chosen.
- `openapi::shown` (Electron's routes only, display only): defaults written as sent (a read's `column` `*`, `limit` `READ_LIMIT_DEFAULT`, a user read's `order` `id desc` (an object read's default order is its table's key, unknown before a table is chosen, so none is shown); an export's `EXPORT_ROW_MAX`; a test holds these to the engine), the `id` of a deactivate/activate as a list; `is_bearer` for `/token-refresh`; `file_media` `text/csv` for imports (`ROUTE_FILE_MEDIA` for a project's file route). A box with no default is not sent; null is sent by choosing type `null`.
- Object routes carry `x-tables` (`openapi::tables`): the tables their `access` writes, with body fields (writes) and owner columns (`/my`); the page makes `table` a list, shows the chosen table's fields and the default `owner`.
- The page: Atom's `api.html` adapted, now Electron's own. One searchable list of all routes (no tabs or grouping), runner, response viewer, cURL. Log in opens the `POST /login` runner (shown only when the list has it); a token pair from `/login` or `/signup` logs in; renewed before expiry. Logout calls `POST /my/logout` first and never stays logged in after 5 seconds or a refusal (the monitor shares the code). My profile uses `/my/profile`, `/my/profile-update`, `/my/username-update`, `/my/password-update`; its fields follow `PUT /my/profile-update` in the list.
- Pages and the list are `response::Kept`: gzipped once at maximum (the API page 48 KB instead of 170), with `ETag` and `304`.

## PgWeb (`src/function/pgweb.rs`, `src/function/pgweb/`)
A developer database tool on the machine running the server, connecting to any Postgres URL typed in its page (not Electron's database).
- Local only: 403 with `PGWEB_LOCAL_ONLY` (`Pgweb::local_only`, naming the port) when `config_is_behind_proxy` is true, a proxy header (`PGWEB_PROXY_HEADER`) is present, the address is not this machine's, or the host is not `PGWEB_HOST`; the page shows that line alone. Also 403 `pgweb only accepts requests from its own page` (origin) and 415 `pgweb requires Content-Type: application/json`. The body is read as every route's first. Off anywhere: `"is_active": false` on `POST /pgweb`.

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

## Run and test
- Run: `cargo run --release` in the root (port 3000 or `PORT`), as the empty project; `cargo run --release -- schema-plan` too. `example/` runs the same in its folder with its own `.env`. The release build (`[profile.release]`: one piece, stripped) is about 4 MB and holds about 4 MB idle, plus 19 MB per password being hashed.
- Test: `cargo test --release` from the root. `electron test` in a project runs its `tests.json` (`example/tests.json` covers the example's routes but the file one). `tests/api.rs` starts the real server in the root and folders it makes, against the database of the root's `.env`, tables `electron_test_*`; two tests that hold transactions open or stop new connections use databases beside it, made when missing (`<database>_export`, `<database>_busy`), since a long transaction in the tests' own holds up every other start's `CONCURRENTLY` index builds. One test builds and starts `example/` (about a minute after Electron changes), tables `example_note` and `example_stat`, dropped after.
- CI (`.github/workflows/test.yml`), every push and pull request: writes test settings to the root's `.env` against a throwaway Postgres, runs clippy, builds, builds `example/`, runs every test.

## Release
Only when the user says. A version bump touches: `Cargo.toml` `version` (and `Cargo.lock`), `example/Cargo.toml` (the commented tag line) and `example/Cargo.lock`, the two tags in `GUIDE.md` (topics `code`, `deploy`), the install tag in `README.md`, and a dated entry at the top of `CHANGELOG.md` (what is new, what a project must change, what a caller sees differently). Then tag `vX.Y.Z` and publish the GitHub release with that entry as its notes.

## Not yet
No foreign key but `parent` (`parent_id`, `created_by_id` are plain numbers). Not in `schema.json` until a feature needs them: generated columns (with search), more datatypes. Jobs run every so many seconds, not at a time of day, each server by its own clock. No file store: a sent file is handed to the route. A route in SQL answers JSON only. The public surface cannot add a middleware, a WebSocket or a streamed answer. Encrypted connections not yet run against a real hosted database.
