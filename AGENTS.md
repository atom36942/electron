# Electron agent guide
A minimal Postgres-first server in Rust: Postgres and one server, nothing else. Read by agents: dense on purpose. It holds only what exists; a step is done when its test passes and this file matches.

## Rules
- Explicit over implicit: nothing happens that is not written. No hidden default, no guessed value.
- One way to do each thing. If a rule needs an exception, change the rule.
- Postgres owns the data (types, checks, uniqueness, filter, sort, page). Rust owns the request (token, role, rate limit, cache, hashing). A trigger is only ever a guard (the `electron_*` ones of the schema); no business logic in the database.
- Fail at startup, not at run time: anything wrong stops the server with a message naming the problem; all problems of a step are listed at once.
- No bare value in logic: every number and fixed value is a named constant with its unit (`_SEC`, `_KB`, `_MAX`). A message is written where it is raised.
- A rule that code can check is checked (a test or startup), not left as a sentence.
- No leftovers: no unused code, commented-out code, compatibility code or "for later" hook.
- A feature is added only when a real project needs it, and it arrives with its test.
- A library is added only when writing it ourselves would be worse.
- Each file reads top to bottom in the order things happen. Comments say why, never what.
- A route is one word when one word says it (`/health`); so is a file name (`load.rs`, `schema.json`).
- A file holds one major job and does it fully (`middleware.rs`: check every request against its entry). A new file is created when a new job appears, never to make a file shorter; it is split only past about 500 lines, along a real seam. `src/` is flat; only PgWeb, a tool of its own, has a folder.
- A setting has one name everywhere: `.env`, `config.rs`, the code and every message (`config_postgres_url`).

## Settings
The single source of truth is `src/config.rs`: the `Config` struct holds exactly the settings needed to start the project, each field named as its `.env` key, and nothing else. Anything derived from them (the loaded schema, its shape) is internal and lives in the code that uses it. `src/load.rs` reads and checks them; a test fails when a key is not a field of `Config`. The code reads a setting only as `config.<key>` (`config.config_is_read_only`).

This project has 8 settings, all mandatory, all in `.env`:
| Key | Value |
|---|---|
| `config_postgres_url` | The one Postgres database |
| `config_token_secret_key` | Signs the login tokens; 32+ characters |
| `config_root_user_password` | Password of the root user; 8+ characters |
| `config_is_read_only` | `false`: the main database. `true`: a read replica |
| `config_signup_role` | The roles anyone may sign up as: `2`, or `2,3`; `none`: no signup. Never role 1 |
| `config_is_behind_proxy` | `false`: reached directly. `true`: a proxy (Azure, nginx) stands in front |
| `config_cors_origin` | The origins whose pages a browser lets call: `none`, `*`, or a list (`https://app.example.com,http://localhost:5173`) |
| `config_root_page` | What `/` answers: `none` (the server says `ok`), or a page packed in the program (`api`, `pgweb`, `monitor`: the names of `PAGE_NAME`), served there as at `/page/<name>` |

- `.env`: one `key=value` per line, no quotes. A missing, empty, repeated or unknown key stops startup. There is no `.env.example`; this table and `src/config.rs` are the list.
- A value that fits on one line is written in `.env`. A value with structure is a JSON file beside it, with a fixed name: `schema.json` (the tables), `api.json` (one entry per route) and `access.json` (the columns a route leaves out), read from the folder Electron is started from (`SCHEMA_FILE`, `API_FILE`). How a project extends them is decided once Electron is complete.
- A key is added only when a deployer must consciously choose it, and in `src/config.rs`, `src/load.rs` and this table together. Everything else is a standard in `src/constant.rs`, which nothing outside overrides except `PORT` (the host sets it). What belongs in `constant.rs`: every value a later version may reasonably change (limits, lifetimes, sizes, lists such as `USERS_PROFILE_COLUMN`), named with its unit. What does not: a message (written where it is raised), and Electron's own fixed names (its `electron_*` guards, the token format).
- Source: `.env` in the folder Electron is started from; only when that file does not exist, the process environment (how a host passes settings). Never both.
- `config_postgres_url` decides encryption with its `sslmode` (`postgres::tls`, for Electron's database and PgWeb's): `require` (it must be encrypted, and the server's certificate and name are checked against the public authorities), `disable` (never), or nothing written (when the server offers it).
- `config_is_behind_proxy` decides who the caller is (`middleware::caller`), which the rate limit counts by. `false`: the connecting address, and the proxy header is ignored, since anyone could write one. `true`: every request connects from the proxy, so the caller is the last entry of `X-Forwarded-For`, the one the proxy itself added; earlier entries are the caller's own claim and are not trusted.
- `config_is_read_only=true` is one fact every writing part asks: the schema is only checked, never applied, and every connection is opened read-only, so Postgres refuses any write. `false` on a read-only database stops startup.

## Schema (`schema.json`, `src/schema.rs`, `src/migrate.rs`)
Every key becomes SQL, and nothing else is in the file: who may read or write what, labels and error texts belong to the routes. Every key is mandatory (one that does not apply is `null`, `false` or `[]`); an unknown or missing key stops startup and names the table and column. Electron adds nothing by itself: a table has exactly the columns written.
| Level | Keys |
|---|---|
| Top | `control`, `table` (name → table), `sql` (name → statement) |
| `control` | `extension` (list), `is_updated_at_set`, `is_truncate_disabled`, `is_root_user_set` |
| Table | `column`, `primary_key` (column list), `unique` (list of column lists), `index` (`{"method", "on"}`), `check` (`{"name", "sql"}`), `is_update_disabled`, `is_delete_disabled` |
| Column | `name`, `datatype`, `is_not_null`, `default` (SQL text or `null`), `identity` (`"always"`, `"by_default"`, `null`), `old_name` (`null` or the previous name) |

- Names: lowercase letters, digits and `_`, starting with a letter. Datatypes: `POSTGRES_DATATYPE` in `constant.rs`; index methods: `POSTGRES_INDEX_METHOD`. `deleted_at` and `deleted_by_id` are refused: a delete removes the row, and a row is switched off with `deactivated_at`.
- An index's `on` is what SQL writes inside the brackets (`"created_at desc"`, `"lower(email), role"`, `"title gin_trgm_ops"`). Its name, and a unique rule's, is made from the table and what it covers (`users_email_btree`, `users_username_role_unique`); a check's `name` is its constraint name, which Postgres gives when it refuses a row.
- Guards are triggers named `electron_*`: `is_updated_at_set` sets `updated_at` on every update of a table that has the column; `is_truncate_disabled` refuses `TRUNCATE`; a table's `is_update_disabled` and `is_delete_disabled` refuse every update or delete.
- `is_root_user_set` (`src/users.rs`): at every start the root user exists (id `ROOT_USER_ID`, username `ROOT_USER_USERNAME`, role `ROOT_USER_ROLE`), its password is `config_root_user_password`, stored as an Argon2 hash (a password changed anywhere else is set again, so `.env` always wins), and its `permissions` are the ids of every route whose entry has `is_permission: true`, as `api.json` lists them at that start. After that it is a user like any other: nothing in the code lets it skip a check. It needs `users` with `id`, `username`, `password`, `role`, `permissions`. `false`: Electron never writes a `users` row. Skipped in read-only mode.
- `src/schema.rs` holds the file's shapes and its check; `src/migrate.rs` reads what the database holds, plans the gap and closes it:
| What | Rule |
|---|---|
| Added when missing | Extension, table, column, primary key, unique rule, index, check, guard |
| Changed | A column renamed through `old_name`; a default that differs set again; a check whose `sql` changed replaced |
| Removed | An index, unique rule or check Electron made that the file no longer lists; a guard switched off. They hold no data |
| Never touched | A table or column the file does not list, and any index or check Electron did not make (another service may own them). Electron knows its own by their comment (`electron`, and `electron: <sql>` on a check) |
| Refused, startup stops | A column that exists with another datatype, null rule or identity; another primary key; a new `is_not_null` column without a default on a table that has rows; a default or an index's `on` Postgres does not accept (asked of Postgres on an empty trial table, before anything is applied) |
- Everything but the indexes is one transaction: all of it, or none. Indexes are then built one by one with `CONCURRENTLY`, so writes to a large table go on; a build that fails stops startup and is built again at the next start. Each `sql` statement runs inside the transaction, at every start, so it must be safe to run again.
- Two servers starting together apply one after the other (an advisory lock, asked for again and again, never waited for inside a query).
- Read-only mode applies nothing and checks instead: a table or column of the file that the database lacks, or holds differently, stops startup.
- Tables shipped: `users` (17 columns; unique `username` + `role`; never deleted), `log_api` (never updated), `message`, `test`. Their safe values are in the file, and a project changes them there.

## API registry (`api.json`, `src/middleware.rs`)
One entry per route, keyed `"METHOD /path"` exactly as `router.rs` lists it. Every entry has the same keys, all mandatory (a key that does not apply is written `null` or `false`); an unknown or missing key stops startup and names the route.
| Key | Value | Meaning |
|---|---|---|
| `id` | A unique number, 1 or more | The route's id |
| `is_active` | `true` / `false` | `false`: the route answers 404 |
| `is_token` | `true` / `false` | `true`: the request needs an access token (`Authorization: Bearer ...`), else 401 |
| `role` | `null` or a list (`[2, 3]`) | The roles that may call it, else 403 `role not allowed` |
| `is_permission` | `true` / `false` | `true`: the route's `id` must be in the user's `permissions`, else 403 `permission missing` |
| `user_check_mode` | `null`, `"token"`, `"postgres"` | Where role and permissions come from. `token`: the token, no read; a change or a deactivation reaches the user at their next token. `postgres`: the `users` row, read on every request; applies at once (403 `account deactivated`) |
| `rate_limit` | `null` or `{"limit", "window_sec"}` | Calls one caller may make per window; over it 429 with `Retry-After`. The caller is the user on a route with a token, the address on one without |
| `is_log` | `true` / `false` | `true`: every request to the route is written to `log_api` (see API log) |
| `cache` | `null` or `{"ttl_sec": 60, "is_per_user": false}` | A `GET` route's 200 answer is kept in memory and served again for `ttl_sec` (see Cache) |

- The closed loop, checked at startup (`src/load.rs`): every route has an entry and every entry has a route; ids are unique. A test fails when the repo's `api.json` and the routes differ.
- `config_cors_origin` (`middleware::cors`, `Cors`): a browser asks before a page on another origin sends a request (`OPTIONS` with `Access-Control-Request-Method`), and hands the page an answer only when it names the page's origin. `none`: nothing is said, so only pages served by Electron itself can call from a browser. A list: the question is answered 204 for a listed origin (the methods, `authorization, content-type`, kept `CORS_MAX_AGE_SEC`) and 403 for another, and every answer to a listed origin names it, a refusal too. `*`: the same for any origin. An origin is `http://` or `https://` with its host and no path. It is a layer around the whole router, so it runs before a route is looked for; a caller that is not a browser (curl, a server) is not concerned. No cookies are used (the token is a header), so credentials are never allowed.
- One middleware (`middleware::check`) runs before every route, in this order: 1 the entry (`HEAD` uses the `GET` entry), 2 the token, the user, the role, the permission, 3 the rate limit, 4 the cache (an answer kept for the request is sent and the route does not run), 5 the route, 6 the log (a route that crashes answers 500 `something went wrong`; the crash is printed with its file and line). A route behind a token finds the caller as `Extension<User>` (`id`, `role`, `permissions`). Every user is checked the same way: no id skips a check. The root user reaches a route by its role (1) and by the permissions it is given at each start. Nothing else decides whether a request may proceed. A path or method no route has never reaches it.
- State is in memory, one process: rate limit windows start at a caller's first call; ended ones are removed on a timer. On a token route the token is checked first, so a call without a valid one answers 401 and is not counted; guessing is limited where it happens, on `/login` and `/signup`, by address.
- The token keys must agree, checked at startup: `is_token: false` needs `role` and `user_check_mode` `null` and `is_permission: false`; `is_token: true` needs a `user_check_mode`; `is_permission: true` needs `postgres`; `role` is never `[]`.
- A key is added to `Entry` and to every entry of `api.json` in the step that builds its feature.

## Cache (`src/cache.rs`, the middleware)
A route is cached by its `api.json` entry, never by its own code: `"cache": {"ttl_sec": 60, "is_per_user": false}`. Every entry ships with `null`.
- What is kept: the answer of a `GET` route when it is a 200, under the route's id, the path with its query string as sent, and the user when `is_per_user`. Another query string is another answer. An answer that is compressed, or larger than `CACHE_ANSWER_BYTES_MAX` (1 MB), is not kept.
- `is_per_user`: `false`, one answer for every caller; `true`, each user their own. Startup refuses `true` on a route without a token, and `false` on a `/my` route (one user would be answered another's rows).
- It ends only by its time: a write does not clear it, so for up to `ttl_sec` (1 to `CACHE_TTL_SEC_MAX`, a day) a caller reads what was true when the answer was kept. No caller can skip it. A route whose answer must always be fresh is not cached; `/my/profile` writes `last_active_at` and must not be.
- In memory only (`CACHE_BYTES_MAX`, 64 MB, all answers together): past it the answers used longest ago go first; ended ones are dropped every minute. Each server has its own, and a restart empties it.
- It is step 4 of the middleware, after the token, the role, the permission and the rate limit, which run on every request: a user who loses access gets no kept answer. A kept answer carries `x-cache: hit`, and is logged like any request.

## Access (`access.json`, `src/access.rs`)
Which columns a route does not read or write. `schema.json` says what the tables are, `api.json` who may call a route, `access.json` what the route then leaves out. A project edits it: it adds a column to `users` and decides here who reads and changes it.
```json
{
  "GET /public/user-read":  {},
  "GET /private/user-read": {"users": {"allowed_column": ["id", "username", "name"]}},
  "GET /my/profile":        {"users": {"blocked_column": ["password"]}},
  "PUT /my/profile-update": {"users": {"blocked_column": ["parent_id", "password", "role", "permissions", "deactivated_at", "deactivated_by_id", "deactivated_reason"]}},
  "GET /admin/user-read":   {"users": {"blocked_column": ["password"]}},
  "PUT /admin/user-update": {"users": {"blocked_column": ["password", "role", "permissions", "deactivated_at", "deactivated_by_id", "deactivated_reason"]}}
}
```
- One shape everywhere: the route (keyed like `api.json`), under it each table the route may touch, with `blocked_column`, and under a `/my` object route also `owner_column` (see below). On a `GET` a blocked column is never answered; on a `PUT` it is refused when sent (400 `'<column>' is not accepted`). A route's answer after a write is the row as that tier reads it (the owner: `GET /my/profile`'s list; an admin: `GET /admin/user-read`'s).
- Closed unless written: a table not under a route is not reached by it (`/admin/user-read` reaches another table through `relation` only when that table is written under it). Block lists, so a column added to a table that is written is open at once on that route until it is blocked. The one exception is `users` where it is shown to others: under a `GET /public/...` or `GET /private/...` route (its own, or an object read that reaches it by a relation) it names `allowed_column`, the only columns answered, and no `blocked_column`, so a column added to `users` later is shown to nobody until it is written there; `password` can never be. Under `/my` (the caller's own row) and `/admin` it is a block list like every table.
- Only the routes that take an entry are in the file (`access::ROUTE`), and each of them must be; a route with fixed fields (`/login`, the password, access and deactivate routes) has none. The four object routes (`GET /<tier>/object-read/{table}`) take theirs in the same shape and ship with only the table `test` under each (whole, so the routes can be tried; a project replaces it with its own tables): tables are an allow list (a table is read only where it is written under the route), its columns a block list. `users` is never the table such a route reads (it has its own routes, on every tier; 400 `table 'users' has its own routes (user-read)`); written under one, it is only what a `relation` may bring, with `password` blocked, and never a deactivated user except for an admin. A table under a `/my` object route that finds the caller's own rows (`object-read`, `object-update`) names its `owner_column`.
- `owner_column`: whose row it is. A list of bigint columns of that table, each holding a user's id (`["created_by_id", "received_by_id"]`); a row is the caller's when the column used holds them. The first is used unless the caller sends `owner=<one of the list>`; one column a call. It is per route, so the actions differ: a message is read by who sent or received it and changed only by who sent it. Mandatory, with at least one column, for every table but `users` under `GET /my/object-read/{table}`, `GET /my/object-group/{table}`, `GET /my/object-export/{table}`, `PUT /my/object-update/{table}` and `DELETE /my/object-delete/{table}`; refused anywhere else. Ownership is nowhere in `constant.rs`: a project adds a column to its table and names it here.
- Not in the file, because no caller ever sends them (`constant.rs`): `SYSTEM_COLUMN` (`id`, `created_at`, `created_by_id`, `updated_at`, `updated_by_id`, on every table) and `USERS_SYSTEM_COLUMN` (`password_changed_at`, `last_active_at`). An update route never takes them. A read route answers them unless the file blocks them.
- Checked at startup, every problem named (`'access.json': 'PUT /my/profile-update': table 'users' must block 'role' (it has its own route)`): an entry for a route that takes none, a route without its entry, a table or column not in `schema.json`, a column blocked twice, a missing, empty or misplaced `owner_column` or one that is not a bigint column of the table, a table under an update or delete route without a one-column primary key, under an update route with `is_update_disabled`, under a delete route with `is_delete_disabled` or with a blocked column (a delete takes none), a table other than `users` under a route that is only about `users`, and a column that has its own route left open: `password` on every read (`USERS_READ_BLOCKED_COLUMN`), and `password`, `role`, `permissions`, `deactivated_at`, `deactivated_by_id`, `deactivated_reason` on the two updates (`USERS_UPDATE_BLOCKED_COLUMN`). A schema without a `users` table has every entry empty (`{}`).

## Object writes (`src/object.rs`)
The rows of any table but `users` and the log, written through the object routes. Nothing in it knows a particular table.
- Create: `POST /public/object-create/{table}`, `POST /my/object-create/{table}`, `POST /admin/object-create/{table}` (there is no private one: a row a logged-in user makes is their own). The table is one written under the route in `access.json` (400 `table 'x' cannot be created in` otherwise). The body is one row: every column of the table but `SYSTEM_COLUMN` and the route's `blocked_column`, each of its column's kind, checked like any body (`object::Creatable`, made at startup); a column not sent takes its default, `null` writes null. `created_by_id` is the caller (`/my`, `/admin`) or left empty (`/public`).
- The answer is the new row as the tier reads the table: without the `blocked_column` of the tier's `object-read` entry for it; a table the tier does not read answers only its key.
- Refused, named: a column that is not accepted, an empty body (`send at least one column`), a rule of `schema.json` (400 `check failed: <its name>`, 400 `'<column>' cannot be null`, 409 `already exists: <the unique rule>`), a value Postgres cannot turn into the column's type (400, its words). With `config_is_read_only` every write answers 403.
- Update: `PUT /my/object-update/{table}`, `PUT /admin/object-update/{table}` (no public or private one: changing a row needs its owner or an admin). The body names the row by the table's key (`id`, required) with the columns to change: a column not sent is unchanged, `null` clears one; the key and what Electron fills itself are never changed. `updated_by_id` is the caller; `updated_at` is the database's. On `/my` the row must be the caller's by the route's `owner_column` (`owner=` picks one); a row that is another's answers 404 `row not found`, the same as a row that is not there. Only the key sent: 400 `send at least one column to change`. A table needs a one-column primary key and no `is_update_disabled` to be written under these routes.
- Delete: `DELETE /my/object-delete/{table}?id=5`, `DELETE /admin/object-delete/{table}?id=5,6,7`. The keys are in the query string, comma separated, at most `OBJECT_DELETE_ID_MAX` (100): a DELETE has no body a proxy must keep. On `/my` every row must be the caller's by the route's `owner_column` (`owner=` picks one). All or nothing, in one statement (the rows are removed only when every key named is found): a row that is not there, or is another's, removes none (404 `row not found`; of several, `1 of 3 rows not found: nothing is deleted`). A row is removed for good: there is no soft delete (`deleted_at` is not a column Electron knows). Answers `{"deleted": 3}`. A table with `is_delete_disabled` cannot be written under these routes; `users` never is, so no route deletes a user (a user is deactivated).
- Several rows in one body (`obj_list`): the object create and update routes take either one row, an object of its columns, or `{"obj_list": [{...}, {...}]}`, 1 to `OBJECT_LIST_MAX` (100) rows. Every row names the same columns, because one statement writes them all: so all or none, in one trip. Each row is checked as a single one is, and a refusal names its row (`obj_list row 2: 'title' cannot be empty or only spaces`). The answer is then a list of the rows, in the order sent. An update names each row once, and one row that is not there, or on `/my` is another's, changes none (404 `1 of 2 rows not found: nothing is updated`). Only the object routes take it: not the routes of `users`, nor the messages. For more rows, or for an admin loading a file, there is the import.
- Import (`object::import`): `POST /admin/object-import-create/{table}`, `PUT /admin/object-import-update/{table}`, `POST /admin/object-import-delete/{table}`, admin only, each with its own id (so its own permission and rate limit) and its own entry in `access.json`. The body is a CSV file as export writes one (`Content-Type: text/csv`), its first line the columns; a delete is a `POST` because its rows are a body, not a query string. All or none: Postgres loads the file itself (`COPY`) into a table that lives for the call (`IMPORT_TABLE`, the file's columns with the table's types and none of its rules), and one statement writes its rows from there, in one transaction.
  - create: every line is a new row; a column not in the file takes its default, an empty cell is null; `created_by_id` is the admin. update: the row named by the table's key takes the file's other columns, and no other; `updated_by_id` is the admin. delete: the file holds the key alone.
  - The first line holds only columns the route takes (not `SYSTEM_COLUMN`, not blocked; the key for update and delete), each once. A line Postgres cannot read is named (400 `line 3: invalid input syntax for type numeric: "high"`); a rule of the table is named as for one row. For update and delete each line names one row, once, and a row that is not there writes nothing (404 `1 of 2 rows not found: nothing is updated`).
  - At most `IMPORT_ROW_MAX` (100,000) rows and `IMPORT_BODY_BYTES_MAX` (50 MB) a call; these three routes alone take a body larger than `REQUEST_BODY_BYTES_MAX`. What a body's check does for one row (a text never empty) is not done for a file: its values are what Postgres reads of them.
  - Measured on the development machine against a local database, 100,000 rows (7.6 MB) into the table `test` with its indexes and rules: create 3.7 s, update 3.5 s, delete 0.13 s.
- `users` and the log table are never written here: startup refuses them under an object write route (`'POST /my/object-create/{table}': table 'users' is never written through an object route`).
- The write routes ship with the table `test` under each, like the read routes (`owner_column`: `created_by_id` on `/my`).

## Every answer (`middleware::outer`, around everything)
The outermost layer, so it also covers the answers for no route and no method. It needs no setting.
- Browser protections on every answer (`SECURITY_HEADER`): `x-content-type-options: nosniff`, `x-frame-options: DENY`, `referrer-policy: no-referrer`. A page (`text/html`) also carries `content-security-policy` (`PAGE_CONTENT_POLICY`): its own code and style, written inside it, images of its own, calls to any address (the API page's runner sends a pasted request anywhere), and no framing.
- Compression: a JSON answer of `COMPRESS_BYTES_MIN` (1024) bytes or more is sent as gzip to a caller that says it reads gzip (`accept-encoding`), with `vary: accept-encoding`. Done quickly on each request, after the cache, which keeps the plain answer. A file (an export) is passed on as it is; a page and the API list are compressed once at startup (`response::Kept`). Measured: 200 rows of `test`, 100 KB, sent as 14 KB.
- Request id: every request that reaches a route gets a name (`x-request-id`, `middleware::request_id`: when the server started, with its process, and the request's number since), on its answer and in its `log_api` line (`request_id`), so a call someone reports is found in the log. A browser page on another origin may read it (`CORS_EXPOSE_HEADER`). The monitor lists it beside each failed request.

## Limits that protect the server (constants, no setting)
- Connections (`main::serve`): HTTP/1.1, each served by itself. One that sends no request for `CONNECTION_IDLE_SEC` (75), or is that slow to say one, is closed, so silent connections cannot pile up. Asked to stop, no new one is taken, requests in progress finish, and what is still open after `SHUTDOWN_WAIT_SEC` (30) is closed, so the waiting log lines are always written.
- A request: at most `REQUEST_TIMEOUT_SEC` (330) with its body's arrival (408), a body at most `REQUEST_BODY_BYTES_MAX` (an import: `IMPORT_BODY_BYTES_MAX`).
- The database (`postgres::pool_create`, on every connection of the server's pool): Postgres stops a statement past `POSTGRES_STATEMENT_TIMEOUT_SEC` (30; answered 504), a wait for a lock past `POSTGRES_LOCK_TIMEOUT_SEC` (10; 503) and a transaction left idle past `POSTGRES_IDLE_TRANSACTION_TIMEOUT_SEC` (60) (`response::stopped`). Work that is long by nature sets its own: an export, an import (`IMPORT_TIMEOUT_SEC`), the schema at startup, the log's cleanup. PgWeb's pool is not timed here: it times its own work.
- Exports: `EXPORT_CONCURRENT_MAX` (4) at once, since each holds a connection while its caller reads; one more is 503. A caller that leaves half way has its statement cancelled.
- Password hashing: `PASSWORD_HASH_CONCURRENT_MAX` at once, the turn held by the work itself; a connection is never held while waiting for a turn.
- Rate limits count a caller without a token by address; an IPv6 address by its network (the first 64 bits).
- Code: no `unsafe` (forbidden in `Cargo.toml`), and no standard lint may warn (`[lints]`: the build fails).

## Startup (`src/main.rs`, only startup, in this order)
1. Read and check the settings, `schema.json`, `api.json` and `access.json` (`src/load.rs`, `src/schema.rs`, `src/access.rs`), and that `api.json` matches the routes and `access.json` the schema.
2. Open the Postgres pool and run one query (`src/postgres.rs`); stop if it does not answer.
3. Apply the schema (`src/migrate.rs`); read-only: only check it against the database. Started as `electron schema-plan` (`COMMAND_SCHEMA_PLAN`), it stops here instead: it prints what a start would change and the SQL it would run (`migrate::preview`), applies nothing, and ends; what a start would refuse is printed as the error. Any other word is refused.
4. Set the root user (`src/users.rs`), when `is_root_user_set` and not read-only.
5. Serve, with the timers of the rate limit and the log. Asked to stop, finish the requests in progress and write the waiting log lines.

## Routes (`src/router.rs`)
Every route is listed there once with what it takes (`.add(Method::GET, "/page/{name}", page, PAGE)`; `NONE` when it takes nothing), with its function below the list, in sections in this order: index, page, pgweb, my, admin. What a route takes (`src/input.rs`, `Input`: path names, JSON body fields) is written once, there: the route reads its body through it (`LOGIN.read(&body)?`: a key not declared, a required key missing or a value of the wrong kind is 400, all named; on every route a text is never empty or only spaces, so nothing is said with `null`, and no value holds `\u0000`, which Postgres cannot store; a body over `REQUEST_BODY_BYTES_MAX` is 413 in the same shape), and the API list is made from it. A field may name its `default`, written as it would be sent (what the route uses when the field is not sent: a read's `column` `*`, every readable column; `order` `id desc`; `limit` 100): the API page shows it in the box and sends it. Every read and export shows the same three: `column` `*`, `order` `id desc` (the newest first; the engine orders by the table's key, which is `id` in every shipped table), `limit` 100 (an export: 1000000). A box with no default (`filter`, `after`, `relation`) is empty and not sent; the page shows no placeholder text. What depends on the table is shown too: an object route's entry in `/openapi.json` carries `x-tables` (`openapi::tables`), the tables `access.json` writes under it, each with its body fields (a write route) and its owner columns (a `/my` route). From it the page makes the `table` box a list of those tables with the first chosen, lists the body's fields of the table chosen, each of its type, and shows in `owner` the column used when none is named. In a JSON body too an empty box is not sent (it was sent as null); null is sent by choosing the type `null`. A route whose body is a file says so in its declaration (`Input.file`, the media type: `text/csv` for the imports), which `/openapi.json` gives as the body's content; the page then shows a File box in place of a JSON body, sends the file picked as it is with that content type, and writes it in the cURL text as `--data-binary @name`.
| Route | Answer |
|---|---|
| `GET /` | The server is running; touches nothing else. |
| `GET /health` | Postgres answers: 200, else 503. |
| `GET /openapi.json` | The API list (see API page). |
| `POST /signup` | A new user (see Users). |
| `POST /login` | A token pair. |
| `POST /token-refresh` | A new token pair for the refresh token. |
| `GET /page/{name}` | A page packed inside the program: `pgweb`, `api`, `monitor`. |
| `POST /pgweb` | One PgWeb action, named in the body (see PgWeb). |
| `GET /public/user-read` | Users as anyone may see them, never a deactivated one. Off as shipped, and its entry names no table: a project that wants it writes the columns (`{"users": {"allowed_column": [...]}}`) and switches it on. |
| `GET /private/user-read` | Users as any logged-in user may see them: the columns its entry allows (`id`, `username`, `name` as shipped), never a deactivated one. |
| `GET /public/object-read/{table}` | The rows of a table `access.json` writes under it, for anyone. |
| `GET /private/object-read/{table}` | The same for any logged-in user. |
| `GET /public/object-group/{table}` | A table's rows counted by the values of columns, for anyone. |
| `GET /private/object-group/{table}` | The same for any logged-in user. |
| `GET /public/object-export/{table}` | A table's rows as a CSV file, for anyone. Off as shipped. |
| `GET /private/object-export/{table}` | The same for any logged-in user. Off as shipped. |
| `POST /public/object-create/{table}` | One new row of a table `access.json` writes under it, by anyone; no creator. |
| `GET /my/profile` | The user's own row. |
| `PUT /my/profile-update` | The user's own `username`, `name`, `email`, `mobile`. |
| `PUT /my/password-update` | The user's own password. |
| `PUT /my/account-deactivate` | The user's own account, switched off, with a reason. |
| `GET /my/api-usage` | The caller's own calls of the last `day` days, counted by route. |
| `GET /my/object-read/{table}` | The caller's own rows of a table (`owner`: which column says so). |
| `GET /my/object-group/{table}` | The caller's own rows counted by the values of columns. |
| `GET /my/object-export/{table}` | The caller's own rows as a CSV file, every one found. |
| `POST /my/object-create/{table}` | One new row, the caller's own. |
| `PUT /my/object-update/{table}` | A row of the caller's own, changed (`owner`: which column says so). |
| `DELETE /my/object-delete/{table}` | Rows of the caller's own, removed (`id`: one or several). |
| `POST /my/message-send` | A message from the caller to another user. |
| `GET /my/message-inbox` | The caller's conversations, each with its last message and what is unread. |
| `GET /my/message-thread` | One conversation, a page at a time. |
| `PUT /my/message-mark-read` | A conversation, marked read. |
| `DELETE /my/message-thread-delete` | A conversation, deleted for the caller alone. |
| `GET /admin/monitor` | One view of the monitor (`view`: users, log_api, database, memory, app); the root role. |
| `POST /admin/query-read` | One SQL statement of the caller's, run read-only: its rows. The root role; off as shipped. |
| `POST /admin/query-export` | The same as a CSV file. The root role; off as shipped. |
| `GET /admin/user-read` | The users, a page at a time (see Read). |
| `POST /admin/user-create` | A new user: `username`, `password`, `role`. |
| `PUT /admin/user-update` | Another user's columns, every one not blocked. |
| `PUT /admin/user-password-update` | Another user's password. |
| `PUT /admin/user-access-update` | Another user's `role` and `permissions`. |
| `PUT /admin/user-deactivate` | Another user's account, switched off, with a reason. |
| `PUT /admin/user-activate` | A deactivated account, switched on again. |
| `GET /admin/object-read/{table}` | Every row of a table `access.json` writes under it. |
| `POST /admin/object-import-create/{table}` | A CSV file's rows, created. |
| `PUT /admin/object-import-update/{table}` | A CSV file's rows, changed, each named by its key. |
| `POST /admin/object-import-delete/{table}` | The rows a CSV file names by their key, removed. |
| `GET /admin/object-group/{table}` | Every row of a table counted by the values of columns. |
| `GET /admin/object-export/{table}` | Every row of a table as a CSV file. |
| `POST /admin/object-create/{table}` | One new row, made by the admin. |
| `PUT /admin/object-update/{table}` | Any row, changed. |
| `DELETE /admin/object-delete/{table}` | Any rows, removed. |

Every answer has one shape (`src/response.rs`): `{"status": 1, "message": ...}` when it worked, `{"status": 0, "message": ...}` when it did not, with the HTTP code saying why. An unknown path is 404 `route not found`; a route whose entry has `is_active` false is 404 too, and says so (`route is switched off`), so whoever set it up does not look for a wrong path; a wrong method is 405 `method not allowed`. A route returns `Answer`: `Ok(ok(...))` or `Err(Failure(code, message))`.

## Read (`src/read.rs`)
One engine for every route that reads rows of a table. A route says which table and which of its columns may be read (`read::Table`, made at startup); the caller says the rest in the query string. It knows no table: `/admin/user-read` reads the tables written under it in `access.json`, each without its `blocked_column`.
| Key | Value | Default |
|---|---|---|
| `column` | Names, comma separated | Every column that may be read |
| `filter` | A JSON list of entries; every entry must hold | None |
| `order` | `column` or `column desc`, comma separated | The table's key, descending (newest first) |
| `limit` | 1 to `READ_LIMIT_MAX` (1000) | `READ_LIMIT_DEFAULT` (100) |
| `after` | The `after` of the page before | The first page |
| `relation` | A JSON list of relations: what each row gets from another table | None |

- A filter entry is `["column", "operator", value]`, with the value as JSON so nothing is guessed from text: `["role", "=", 2]`, `["username", "ilike", "%ra%"]`, `["id", "in", [1, 2, 3]]`, `["created_at", "between", ["2026-01-01", "2026-02-01"]]`, `["name", "is null"]`, `["permissions", "contains", [9]]`. A group is `{"or": [entries]}` or `{"and": [entries]}`, and may hold groups.
- Operators: `=`, `!=`, `>`, `>=`, `<`, `<=`, `in`, `not in`, `between`, `like`, `ilike` (text columns), `is null`, `is not null`, `contains` and `overlap` (list columns; `contains` also JSON columns). At most `READ_FILTER_MAX` conditions and `READ_LIST_MAX` values in a list.
- A relation is `{"table", "from", "to", "take"}`: the other table, the column of this one, the column of the other they are joined on (the same datatype), and what is taken. It adds one key to every row:
| `take` | Also | Key added | Value |
|---|---|---|---|
| `row` | `column` | `<table>` | The one row found, or `null` (a post's author) |
| `rows` | `limit` (`READ_RELATION_ROWS_DEFAULT` 10, at most `READ_RELATION_ROWS_MAX` 100), `column` | `<table>` | A list, the newest first (a post's last comments) |
| `count` | | `<table>_count` | How many (a post's likes) |
| `sum`, `avg`, `min`, `max` | `of`, the column | `<table>_sum`, ... | That value |
- The other table must be one a route may read (`read::Tables`), and only its readable columns are reached. At most `READ_RELATION_MAX` (5) relations. They are read inside the same statement, as part of each row's JSON, so a page with relations is still one trip. Index the `to` column in `schema.json`: it is looked up once per row; for `rows`, an index on `to` then the key (`"on": "post_id, id"`) serves the newest-first directly.
- The answer is `{"rows": [...], "after": "..." or null}`. `after` is sent back as it is to get the next page, and is `null` on the last one. There is no page number and no total: a page is found by the values of the last row of the page before, so page 500 costs what page 1 does. The order always ends with the table's key, so no row is skipped or repeated; an empty value sorts last ascending and first descending.
- Speed, by design: Postgres sends each row's columns as they are and Electron writes the JSON from those bytes in one pass (`src/encode.rs`, `Style::Api`), so the database, the one part that cannot be multiplied, does not spend its time making JSON (about 40% less of its work per read, and a quarter more reads per second as shipped). What is written is what Postgres itself would write (`row_to_json`): a number as a number with every digit, json as it is, a time in UTC (`+00:00`, whatever the database's time zone: the server's connections are set to UTC, so a relation's rows and a write's answer, which Postgres writes, say the same). A test holds the two equal for every datatype a column may have. Every value is sent as text and cast to its column's type in SQL, said to be text up front, and the statement is prepared once on each connection and kept (`postgres::kept`: Postgres reads and plans it once, which answers about 40% more reads; a connection keeps `POSTGRES_STATEMENT_KEPT_MAX` at most, since what a caller sends shapes the statement); one row more than the limit is read to know whether a page follows. Measured on 100,000 users: 100 rows of 3 columns in 0.2 ms, one user by name in 0.16 ms, page 500 as fast as page 1; 100 rows each with its parent row and a count of its children in about 1 ms, each with its 5 newest children in 5 ms.
- Refused with 400 and what is wrong: a column that may not be read (also in a filter or an order), an unknown key in the query string, an operator that does not fit the column, a value Postgres cannot turn into the column's type (its words), an `after` of another list.

## Messages (`src/message.rs`, table `message`)
Messages between two users, the one module written for a use, not for any table. A conversation is every message between the caller and one other user, who is `user_id` on every route (in the body of a write, in the query string of a read and of the delete). All five are `/my` routes; they have no entry in `access.json`, their fields being fixed.
- `POST /my/message-send` (`user_id`, `description`): one message, answered. The caller and the other user must both be there and not deactivated, checked in the same statement (404 `user not found`; a deactivated caller 403); never to oneself. The text is at most 5000 characters (`message_description_length` in `schema.json`).
- `GET /my/message-inbox` (its cost follows the number of conversations, not of messages: the other users are found by stepping through the two indexes, and each last message by the end of its index): one row a conversation, the one with the newest message first: the other user (`user_id`, `name`), the last message (`id`, `description`, `created_at`), `is_mine` (the caller wrote it), `unread_count` (messages of the other user the caller has not read). `GET /my/message-thread?user_id=`: the messages of one conversation, the newest first. Both answer `{"rows", "after"}` like a read, with `limit` (100, at most 1000) and `after`, which here is the id of the last message of the page before.
- `PUT /my/message-mark-read` (`user_id`): what the other user wrote to the caller is read now (`read_at`); answers `{"marked": 2}`. Reading a conversation does not mark it: a GET writes nothing.
- `DELETE /my/message-thread-delete?user_id=`: the conversation is gone for the caller and stays for the other user. Each side hides it for itself (`is_creator_deleted`, `is_receiver_deleted`); a message both have deleted is removed for good, in the same statement. A message sent afterwards starts the conversation again. Answers `{"deleted": 3}`.
- Every statement is fixed, kept on its connection, and one trip. A conversation is found by two indexes (`created_by_id, received_by_id, id` and the reverse).
- A message route that is on needs the table with the columns the routes use (`MESSAGE_COLUMN`), checked at startup like the log table; a project without messages switches the five routes off in `api.json`.
- The table can also be written under the object routes in `access.json` like any other; that is a project's choice, and then bypasses what these routes check.

## Group (`read::groups`)
The rows of a table counted by the values of columns: `GET /<tier>/object-group/{table}` on public, private, my (the caller's own rows) and admin. One route for the two things a page asks of a table besides its rows: how many rows have each value (a dashboard), and which values a column holds (a filter's list: the values are the groups). There is no route that counts a whole table.
- `group` is required: one to `GROUP_COLUMN_MAX` (3) columns, `status` or `status,type`. Each combination found is one row of the answer with its `count`, the largest first: `{"rows": [{"status": 1, "count": 4}], "is_more": false}`. `sum`, `avg`, `min`, `max` each take one column and add `<column>_<what>` to every row (`rating_sum`); `sum` and `avg` of a number column only. `filter` is a read's; `limit` is how many groups (100, at most 1000), and `is_more` says some were left out. A list or JSON column is not grouped by.
- Each route has its own entry in `access.json`, in the shape of its tier's `object-read`: a blocked column is not grouped by, taken of or filtered on. `users` is never written under them.
- It reads every matching row, as any count does, so it is bounded by time: past `GROUP_TIMEOUT_SEC` (5) it is stopped, on the server too (504). A route like this is what `cache` in `api.json` is for.
- Measured on the development machine against a local database: about 200,000 rows grouped in 0.015 s.

## Export (`src/export.rs`, `read::export_sql`)
A read sent as a file: `GET /my/object-export/{table}` (the caller's own rows), `GET /admin/object-export/{table}` (every row), and `GET /public/object-export/{table}` and `GET /private/object-export/{table}`, which ship switched off (`is_active`). Every export runs inside a read-only transaction. Each has its own entry in `access.json`, in the shape of its tier's `object-read` (the table, `blocked_column`, and `owner_column` under `/my`), so a table can be read and not exported, or exported with fewer columns. `users` is never written under them.
- The query string is a read's without pages: `column`, `filter`, `order`, `limit`, and `owner` under `/my`. Every row found is sent: `limit` is `EXPORT_ROW_MAX` (1,000,000) unless less is asked. `after` and `relation` are refused.
- `COPY` takes no values beside it, so each is written into the statement as a quoted text (`read::inlined`), in one pass over the statement as the engine wrote it: what a value holds is never read again, so a value that looks like another's place (`($2::text)`) stays text. A test sends exactly that.
- CSV, written by Postgres itself: the read becomes one `COPY (SELECT ...) TO STDOUT WITH (FORMAT csv, HEADER true)`, its first line the columns' names, and what Postgres sends is passed on in chunks (`EXPORT_CHUNK_BYTES`). No row is read by Electron and none is held, so a large file costs the server no memory; a slow caller slows Postgres, it does not fill a buffer (`EXPORT_QUEUE_CHUNKS`). `COPY` takes no values beside it, so each value of the read is written into the statement as a quoted text (`E'...'`, a quote and a backslash doubled), which Postgres turns into its column's type as it does for a read.
- What is refused is refused before the first row, as a JSON answer and not a file: a column that cannot be read, a filter value Postgres cannot turn into its column's type (400, its words). An export running past `EXPORT_TIMEOUT_SEC` (300) is stopped, on the server too. The answer is `text/csv` named after the table (`test.csv`), never kept (`no-store`).
- Measured on the development machine against a local database: 193,853 rows (13 MB) in 0.06 s, the first byte after 1 ms.

## Query (`src/query.rs`)
SQL the caller writes, run so that it can only read: `POST /admin/query-read` answers its rows (`{"rows": [...]}`, at most `READ_LIMIT_MAX`), `POST /admin/query-export` sends them as a CSV file (`query.csv`, at most `EXPORT_ROW_MAX`, sent by `export.rs`). The body is `{"query": "SELECT ..."}`. `access.json` does not apply: the statement reaches every table and column the database user does, the password hashes too. So both ship switched off (`is_active: false`) with `role: [1]`; a project that switches one on decides who holds its permission.
- One statement that answers rows: Postgres is asked, by preparing the statement alone before anything runs (it prepares only one whole statement, so its brackets, quotes and comments all close and it cannot end the statement it is put inside). Nothing is decided by reading the text. A `;` at its end is taken; `$1` is refused.
- It runs as `SELECT * FROM (<query>) LIMIT n` inside a read-only transaction, where Postgres refuses every write whatever the statement calls (`nextval`, a function that writes, `DELETE ... RETURNING`). The transaction is always rolled back, so nothing the statement set (`set_config`) stays on the connection.
- What Postgres refuses is answered in its own words (400): the statement is the caller's to correct. A read is stopped past `QUERY_TIMEOUT_SEC` (30, 504), a file past `EXPORT_TIMEOUT_SEC`.

## Monitor (`src/monitor.rs`, `src/monitor.html`)
The API log read back. Both routes only read, inside a read-only transaction stopped past `MONITOR_TIMEOUT_SEC` (10, 504), and both need `log_api` while they are on (startup stops otherwise). The log is written every `LOG_FLUSH_SEC`, so the newest calls show a few seconds late; a route with `is_log: false` is not counted.
- `GET /my/api-usage`: the caller's own calls of the last `day` days (`USAGE_DAY_DEFAULT` 7, at most `LOG_RETENTION_DAY`): `{"day", "count", "failed_count", "api": [{"api": "GET /my/profile", "count", "failed_count", "last_at"}]}`, the most called route first; failed is 400 and above. It reads by the index `created_by_id, created_at` of `log_api`.
- `GET /admin/monitor?view=`: one view a call, so a tab of the page reads only what it shows. It ships with `role: [1]` and is not logged itself.
  - `users`: `totals` (users, active, deactivated, new in 30 days, seen in 24 hours), `roles`, `permissions` (each route that asks for one, with how many active users hold it), and `created` and `seen` over time, a step for each of the last 7 days, 12 weeks or 24 months (`group`: `day`, `week`, `month`; UTC).
  - `log_api`: the last `MONITOR_LOG_HOUR` (24) hours: `counted` (`totals`, `statuses`, `methods`, `paths` the busiest, `slowest`, `failing` by route and status), `callers` (how many users called, and the most active with their login name), `latest` (the last failed requests), and `timeline`, the requests by day over `MONITOR_TIMELINE_DAY` (7). The day's lines are read once for everything counted (`GROUPING SETS`). A list holds at most `MONITOR_ROWS` (20).
  - `database`: `info` (version, size, connections, how much is answered from memory, waiting locks, deadlocks), the server's `pool`, `long_queries` (running past `MONITOR_LONG_QUERY_SEC`), `tables` (rows, dead rows, size, scans, last vacuum) and `statements`, the most expensive ones where `pg_stat_statements` is installed.
  - `memory`: `process` and `system` memory where the system says it (`/proc`, Linux; null elsewhere), `history` (the memory held, written down every `MEMORY_SAMPLE_SEC` for a day), and `held`: what the server keeps in memory (the cache, the pages, the waiting log lines, the rate limit counters).
  - `app`: the `server` (version, uptime, read only, routes), its `pool` and `cache`, the `tasks` it runs outside requests, every route as `api.json` sets it, and the settings (`config`: a secret only as `set` or `not set`).
- `/page/monitor` shows them with the layout of Atom's monitor page: a login page for the root role, then the header (Refresh, the account menu), the tabs Users, Log API, Database, Memory and App, and under each its key metrics, charts and tables. A figure of Users opens its users (`GET /admin/user-read` with the filter said under the title). The look, the account menu, its dialogs and its code are the API page's, copied between the same markers (`page: theme`, `page: look`, `page: account header`, `page: dialogs`, `page: account`); a test fails when the copies differ, so a change is made in both files.
- Measured on the development machine against a local database of 194,000 log lines and 5,000 users: `log_api` in 0.12 s, `users` in 0.02 s, `database` in 0.015 s, `memory` and `app` under 0.001 s; a user's usage in 0.01 s.

## API log (`src/log.rs`, table `log_api`)
One row per request to a route whose entry has `is_log: true`, whatever its answer (also 401, 403, 429 and a route switched off).
- A row holds: `request_id` (the name on the answer, `x-request-id`), `created_at` (when the request arrived), `created_by_id` (the token's user, or null), `api_id` (the route's id), `method` (1 GET, 2 POST, 3 PUT, 4 PATCH, 5 DELETE), `status_code`, `response_time_ms`, `ip_address` (the caller, as the rate limit sees it), `error` (the failure's message, cut at `LOG_ERROR_LENGTH_MAX`). Never a body or a query string, so no password or personal data reaches the log.
- A request never waits for it: its line goes into memory (`log::Buffer`) and the lines are written together in one statement, every `LOG_FLUSH_SEC` (5) or as soon as `LOG_FLUSH_ROWS` (5000) wait: few big writes, not many small ones. Lines that could not be written wait for the next try, up to `LOG_BUFFER_ROWS_MAX`; beyond it the oldest are dropped.
- Asked to stop (Ctrl+C, or the host's terminate signal), the server finishes the requests in progress, writes the waiting lines and ends. Killed outright, it loses at most the last `LOG_FLUSH_SEC` of lines.
- `log_api` is set for fast writes and little storage: its indexes besides the primary key are a `btree` on `created_by_id, created_at` (a user's own usage, `monitor.rs`) and a `brin` on `created_at` (kilobytes for millions of rows, since rows arrive in time order), which is also what the cleanup and a search by time use. Add a btree in `schema.json` only when a real query needs one; each costs write speed and about as much space as the rows.
- Rows older than `LOG_RETENTION_DAY` (30) are deleted at start and then once a day. These values are constants (`LOG_*`), not keys of `schema.json`: that file holds only what becomes SQL.
- Startup stops when a route has `is_log: true`, or a route that reads the log is on (`LOG_READ_ROUTE`), and `schema.json` has no `log_api` with the columns of `LOG_COLUMN`. A route id is 1 to 32767, the range of `log_api.api_id`.
- On a read replica (`config_is_read_only`) nothing is logged: nothing can be written there.

## Users (`src/users.rs`, `src/token.rs`)
Username and password only. The names are fixed: `/signup`, `/login` and `/token-refresh` give tokens; everything after login is under `/my` (the logged-in user: every route there has `is_token: true`), `/public`, `/private`.
- A user is one `username` per `role`, so signup and login both send `username`, `password`, `role`. A password is 8 to 200 characters, stored as an Argon2id hash (`PASSWORD_HASH_*`) made off the request threads. Each hash being made holds `PASSWORD_HASH_MEMORY_KB` (19 MB), so only `PASSWORD_HASH_CONCURRENT_MAX` (4) are made at once and a login beyond that waits its turn: a burst of logins cannot take all the memory.
- `/signup` creates a user only of a role in `config_signup_role` (403 otherwise; `none`: never) and answers like login. A rule of `schema.json` that refuses the row answers 400 `check failed: <its name>`; a taken username 409. What a value of `users` may look like is only there, as checks a project edits (`users_email_format`, `users_mobile_format`, the length checks: the same rules the API page checks before sending), so it holds on every route and in PgWeb; no route has its own format rule. `parent_id` is not checked (no foreign keys yet): the caller sends a real user. A filter value of the wrong type answers 400 in Postgres's own words.
- `/login` answers 401 `wrong username or password` for an unknown user and a wrong password alike, after the same work; a deactivated user 403 `account deactivated`.
- Tokens (JWT, HS256, signed with `config_token_secret_key`, nothing stored): a pair `{access_token, refresh_token, access_token_expires_at, refresh_token_expires_at}`, valid `ACCESS_TOKEN_EXPIRE_SEC` (1 hour) and `REFRESH_TOKEN_EXPIRE_SEC` (30 days). The access token is short on purpose: in `token` mode nothing is read, so a deactivated user, or a role or permission taken away, is stopped on reads when it ends (at once on a write to their own row and on a `postgres` route), while the refresh token keeps the login for 30 days. Both carry `id`, `type`, `role`, `permissions`, `iat`, `exp`.
- `/token-refresh` takes the refresh token in `Authorization`. It is not under `/my`: like login it takes a credential and answers tokens, and the access token may have ended, so its entry has `is_token: false` and the route checks the refresh token itself. It reads the user again, and refuses a deactivated user and a token made before the last password change (`password_changed_at`).
- A write on the user's own row (`/my/profile-update`, `/my/password-update`) carries `deactivated_at IS NULL` in its `UPDATE`, so a deactivated user is stopped at once in the same trip (403 `account deactivated`) and these routes need only `user_check_mode: token`. `postgres` is for a route where the role or a permission decides access and must stop at once.
- One trip to the database per call wherever it can be: a route's statement is prepared once on each connection and kept (`postgres::kept`, the one way every route does it), a write answers its row with `RETURNING`, and a check that can ride inside the statement does.
- `/my/profile` answers every column but the ones `access.json` blocks for it (`password`), and is the one place `last_active_at` is written (a page calls it when the user opens it), in the same trip as the read and at most once in `USERS_LAST_ACTIVE_SEC` (60), so opening it again sooner writes nothing; on a read replica (`config_is_read_only`) it only reads. `/my/profile-update` takes every column of `users` that Electron does not fill itself and `access.json` does not block for it (as shipped: `username`, `name`, `email`, `mobile`), each of its column's kind; a column not among them is refused. A key left out is unchanged, `null` clears it. A column added to `users` in `schema.json` is the owner's to change until it is blocked there. `/my/password-update` takes the new password and answers a new pair (every refresh token made before stops working); the root user is refused (its password is `config_root_user_password`).

### Tiers
A route's first path part says whose data it touches. `users` and messages are touched by routes written for a use, one by one. Other tables are read and written by the object routes, one per tier and action, where `access.json` opens them. Built: read, group, export, create, update, delete, import. Beside them, for the root role: the monitor, and SQL run read-only (query).
| Tier | Token | Touches |
|---|---|---|
| index (`/login`, `/signup`, `/token-refresh`) | None; each takes a credential and answers tokens | |
| `/my` | Always (`is_token: true`) | The caller's own row, from the token |
| `/admin` | Always, with `is_permission: true` in `api.json`, and `user_check_mode: postgres` so a permission taken away stops at once | Another user's row, named by `id` in the body |
| `/public` | None | What anyone may read: `/public/user-read`, `/public/object-read/{table}` |
| `/private` | Always, any logged-in user | What every logged-in user may read: `/private/user-read`, `/private/object-read/{table}` |

- A user's row changes in two places only: its owner through `/my`, an admin through `/admin`. Both run the same code (`users::update`, `users::password_update`, told apart by `Changer`); what differs is which columns the body may hold: each route's `blocked_column` in `access.json` (see Access), on top of the columns Electron fills itself.
- Both routes' fields are made from `schema.json` and `access.json` at startup (`router::users_columns_set`), each of its column's kind, so the API page shows them. Postgres turns each JSON value into the column's type (`jsonb_populate_record`): a number, a list, a time written as text. A value it refuses answers 400 with its words; a rule of the table 400 `check failed: <its name>`; a null where the column allows none 400.
- `updated_at` is set by the database; `updated_by_id` is the owner or the admin. An update's statement is kept on the connection like any other, with its values' types said up front (`postgres::rows`); each set of columns sent is its own statement, which the limit of `postgres::kept` bounds. The object writes do the same.
- Each sensitive thing an admin does to a user is its own route, so it has its own permission, rate limit and line in the log: the password (`/admin/user-password-update`), deactivating (`/admin/user-deactivate`, `/admin/user-activate`), and what the user may do (`/admin/user-access-update`: `id` and `role`, `permissions`, or both; `permissions` is the list of route ids the user may call where a route asks for one, written whole: each a whole number, each once, each the id of a route with `is_permission: true`, `[]` for none; anything else is refused). Someone allowed to edit names can then not hand out access.
- `/admin/user-create` takes only what a login needs (`username`, `password`, `role`); the rest of the row is changed by the routes above. `created_by_id` is the admin.
- Deactivating is its own action, like the password, so it has its own permission, rate limit and line in the log, and never happens through a stray field: `/my/account-deactivate` (body `reason`) by the owner, `/admin/user-deactivate` (`id`, `reason`) and `/admin/user-activate` (`id`) by an admin. It writes `deactivated_at`, `deactivated_by_id` (the owner or the admin) and `deactivated_reason`; activating clears all three. An owner cannot bring themself back: a deactivated user cannot log in. Already deactivated, or not deactivated, answers 409; the root user is never deactivated.
- The owner is stopped once deactivated; an admin reaches any user. An unknown `id` answers 404 `user not found`.
- Two refusals hold whoever asks, each saying why in its message: the root user (id 1) keeps its login name, role and state, so nobody can lock it out, and its password is never set by a route (`.env` sets it); role 1 is the root user's and no route gives it to anyone else. A role given by an admin is from 1 to 32767 (400 otherwise).
- Users are read on every tier by a route of their own, all through the read engine with the same query keys: `/public/user-read` and `/private/user-read` (others, as `access.json` lets them be seen: `id` and `name` as shipped, and never a deactivated user, as the row or through a relation: `USERS_ACTIVE_ONLY`), `/my/profile` (the caller's one row), `/admin/user-read` (every user). The first two ship with `is_active: false`: with signup open, anyone could make an account and read the list, so a project switches one on in `api.json` when it needs it.
- Whose row it is: `/my/object-read/{table}` answers only the rows where an owner column is the caller. The table's `owner_column` in `access.json` names them, the first used when the caller names none; the caller picks with `owner=received_by_id`. The condition is the engine's own (`read::Request.owner`), so no filter reaches another user's row, and a relation brings only the caller's own rows of the other table (by that table's first owner column); `users` has no owner and comes as others may see it.
- Every `/admin` route ships by permission, not by role (`"role": null, "is_permission": true`): a user may call one when its id is in their `permissions`, so each person is given only the routes they need (`/admin/user-access-update` writes that list). The root user holds every one of them, given at each start.

## API page (`src/openapi.rs`, `src/api.html`)
The list of every route and a runner for them, at `/page/api`.
- `GET /openapi.json` is the list, in the OpenAPI format so other tools can read it too: each route with its inputs (from `router.rs`) and its `api.json` entry as `x-` keys (`x-id`, `x-active`, `x-auth-required`, `x-roles-allowed`, `x-permission`, `x-user-check-mode`, `x-rate-limit`, `x-log`, `x-cache`). It is made once at startup. A key added to `api.json` is added there and to the page's `routeAccess`.
- `src/api.html` is Atom's `static/api.html` adapted, and from now on Electron's own file: Electron's route names, the version from the list. Kept: the catalog and its search, the runner (path, query, header, JSON, form, raw body), the response viewer (JSON tree and table), cURL view and paste, theme and density. Under the search are the group tabs: All, then `index`, `my`, `public`, `private`, `admin` (a route's first path part; a one-part path is `index`), each with its count, dimmed while it has no route; the search looks inside the selected tab, which is remembered. Removed: the WebSocket runner, the full-page login (Log in opens the runner), field descriptions and their dialog, the split layout, the API info dialog (base URL, CSV catalog, tags). A route that reads a token itself (`/token-refresh`) shows `Refresh token` as its access.
- Login is the page's own flow, as in Atom: Log in opens the runner of `POST /login`, a run that answers a token pair (`/login`, `/signup`) logs the page in, and the account menu has My profile, Sync, Settings and Logout. The token is renewed with `/token-refresh` before it ends. The Log in button shows only when the list has `POST /login`.
- My profile shows the user from `GET /my/profile` (Account: id, created, role, permissions with each route's name; Login: username, password; Profile: the fields of `PUT /my/profile-update`, as shipped `username`, `name`, `email`, `mobile`). Edit profile saves through `/my/profile-update`; Update password asks the new password twice and saves through `/my/password-update`, keeping the new token pair. The Profile fields are the fields of `PUT /my/profile-update` in the API list, so the page follows `USERS_PROFILE_COLUMN`.
- A page and the list are kept answers (`response::Kept`): made once, compressed once at startup with gzip at its strongest (sent to a caller that accepts it: the API page is 48 KB on the wire instead of 170), sent with a mark (`ETag`), and a browser that already holds one gets `304` and no body.

## PgWeb (`src/pgweb.rs`, `src/pgweb/`)
A database tool beside Electron, separate from Electron's own database: it connects to any Postgres URL typed in its page. It is the one part with its own folder. It answers only on a server reached directly: with `config_is_behind_proxy` true every request comes from the proxy, so "from this machine" cannot be told, and `POST /pgweb` is 403.
| File | Its one job |
|---|---|
| `src/pgweb.rs` | The connection, the request check, the action list, the lists of what the database holds (`schema`, `info`, `catalog`, `detail`), and what the others share |
| `src/pgweb/grid.rs` | The table grid: `rows`, `row`, `update_cell`, `insert_row`, `delete_row` |
| `src/pgweb/console.rs` | The SQL console: `query`, `cancel`, `stream` (download), and the guards on typed SQL |
| `src/pgweb/health.rs` | The two monitoring screens: `health`, `server` |
| `src/pgweb/pgweb.html` | The page. It began as Atom's `static/pgweb.html` and is Electron's own file now, edited here: no Atom wording, no call to `/info` (its version comes from `/openapi.json`), and its refusal message names `api.json`. A test fails when the served page differs from the file |
| `src/pgweb/sql.json` | The catalog and detail queries: what PgWeb lists of a database, and the details of one object. They began as Atom's and are Electron's own now |

- One route, `POST /pgweb`: the page sends `{"action": ..., ...}`; the answer is the one shape, a failure is 400 with the raw message (`not_connected` when nothing is connected). A download (`stream`) is sent as a file. The page sends yes/no as `1`/`0`: read them with `flag`, never `as_bool`.
- It has no setting. It answers only this machine (loopback address, `localhost` host, no proxy header), its own page (origin) and `Content-Type: application/json`, so on a deployed server, where requests arrive through a proxy, it always refuses. To switch it off anywhere, set `"is_active": false` on `POST /pgweb` in `api.json`. Open it as `http://localhost:<port>/page/pgweb`.
- One connection at a time, shared by everyone using the page; connecting again replaces it. Its shown URL has the password hidden. Two pools: one read and write, one whose every connection is read-only (read-only mode needs no transaction).
- Only the `public` schema. A name is always quoted (`ident`), a value always a parameter sent as text and cast in SQL (`($1::text)::<type>`).
- Speed, by design: rows go from the server's bytes to JSON in one pass (`src/encode.rs`, `Style::Page`: shared with the read routes), with no value built in between; a type `encode.rs` does not know is cast to text in SQL (`readable`), so any result can be shown; PgWeb's own statements are kept on their connection (`readable`, `query_kept`: one trip to the database, not two) while typed SQL is never kept (`readable_once`); a typed SELECT runs in one trip (`query_typed`); queries that do not depend on each other are sent together (`tokio::try_join!`); a download is passed on from Postgres's own COPY in chunks.
- `users.password` is never stored plain: with the page's "hash" on, the text typed is hashed as login expects it (`users::password_hash`); with it off, only a value that already is an argon2 hash is accepted.
- Values are written as the page expects: whole numbers as numbers (as text beyond 2^53), `numeric` as text, dates and timestamps in ISO form, `json`/`jsonb` as their text, arrays as lists.
- Where it differs from Atom's PgWeb: a type the writer does not know (interval, range, geometry) shows as Postgres writes it; a script of several statements answers the rows of its last statement (as text) or `OK: N statements`; a statement without rows answers its status rebuilt from its first words (`UPDATE 3`).

## Run and test
- Run: `cargo run --release` (port 3000, or `PORT`). Dry run of the schema: `cargo run --release -- schema-plan`. The release build is optimised as one piece and stripped (`[profile.release]` in `Cargo.toml`): a 4 MB program that holds about 4 MB of memory when idle, plus 19 MB for each password being hashed at that moment.
- Test: `cargo test --release`. `tests/api.rs` starts the real server against the database of `.env`, which must be a throwaway local one, never a real one; its tables are named `electron_test_*`.
- `.github/workflows/test.yml` runs the build and every test on each push and pull request, against a throwaway Postgres with test settings it writes itself. It runs once the repo is on GitHub.
- `README.md` is the short page for a person: what Electron is, the settings, how to run it. Keep it in step with this file.
- Never print `.env` values (key names only). Commit and push only when asked.

## Not yet
No foreign keys (`parent_id`, `created_by_id` are plain numbers). Left out of `schema.json` until its feature is built: labels for codes (Atom's `int_mapping`), generated columns (with search), more datatypes. An encrypted connection has not been run against a real hosted database yet.
