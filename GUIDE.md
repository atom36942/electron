# Electron guide
Electron is a Postgres-first HTTP server in Rust: one database and one server are the whole backend. Built in: users, tokens, roles, permissions; read, group, export, write, import on any table; messages; an API log; pages `/page/api`, `/page/monitor`, `/page/pgweb`. A project is JSON and SQL files, plus Rust only where Postgres cannot. `electron core` prints Electron's own tables, routes, access rules and statements.

| File | Holds (topic) |
|---|---|
| `.env` | Settings (`settings`) |
| `schema.json` | Tables (`schema`) |
| `meta.json` | Words for codes, own keys (`meta`) |
| `api.json` | Every route's entry; `access` in it says what a route reaches (`routes`) |
| `sql/` | Routes in SQL, optional (`sql`) |
| `static/` | Pages, optional (`static`) |
| `Cargo.toml`, `src/` | Only with code (`code`) |
| `tests.json` | Tests, optional (`test`) |

`electron guide <topic>` prints one topic, `electron guide all` everything. Start with `start`.

## start — what a project is, the three ways, first steps, rules
A project is a folder of files (the table of `electron guide`), started by the program `electron` in it; with code (routes in Rust, jobs, settings of its own), the same files started by the project's own program.

| Way | Get it | A project is | Run |
|---|---|---|---|
| 1. Try it, or use only its built-ins | `git clone https://github.com/atom36942/electron` | The repo: its root runs as the empty project, with a `.env` there | `cargo run --release` in the root |
| 2. Files only | `cargo install --git https://github.com/atom36942/electron --tag <version> electron` | A folder of its own, made by `electron new <folder>`: `.env`, the three JSON files; `sql/`, `static/` when needed | `electron schema-plan`, then `electron`, in that folder |
| 3. With code | Electron as a library in the project's `Cargo.toml` (`electron guide code`) | Way 2's files plus `src/` | `cargo run --release` in that folder |

First steps:
1. `electron new <folder> [--postgres-url <url>]` (Electron is installed apart, never copied in): a new folder holding a ready project. `.env` with the eight settings, its two secrets generated, `config_postgres_url` the local database named after the folder (`postgresql://localhost/<folder>`) or the URL of `--postgres-url <url>` (`settings`); the three JSON files empty; `tests.json` with one test (`test`); `AGENTS.md` with the line "Run `electron guide` and read the topics you need. After editing a JSON file run `electron format`, then `electron test`."; `.gitignore` (`.env`); the files-only `Dockerfile` at this version (`deploy`). It refuses a folder that holds anything, and prints the files and the next commands, never a secret.
2. `createdb <folder>` (the local database; a throwaway one, never a real one), `electron schema-plan`, then `electron`: it serves on port 3000. Check `/health`; on `/page/api` (every route with its inputs and a runner) log in as `admin`, role `1`, with `config_root_user_password` of `.env`.
3. Then edit: `schema.json` the tables (`schema`), `meta.json` words for coded columns and keys pages need (`meta`), `api.json` changes to Electron's routes and the project's own (`routes`), and what each object route reaches (`access`); `sql/` one file per route in SQL (`sql`), code only when Postgres cannot (`code`); `static/` pages (`static`). After each change: `electron format`, `electron schema-plan`, `electron`, `electron test`. Before the first user: `electron guide security`.

Rules:
- Postgres first: data, types, rules, filters, sums. No other store, no other server.
- Electron's routes first, then a route in SQL, then code (`electron guide routes`).
- Every key of every file is written, even empty (`null`, `false`, `[]`, `{}`). An unknown, missing or repeated key (at any depth) stops the start. The three JSON files always exist.
- Never change what Electron holds (its tables' columns, guards, a route's work or id); what is missing is asked of Electron and comes with a version. `electron core` output is read, never copied: a `schema.json` that is Electron's own stops the start.
- Anything wrong stops the start, named, all problems at once. Files are read only at start. Commands: `schema-plan`, `guide`, `core`, `format`, `test`, `new`; any other word stops. `--json`: `electron guide errors`.
- The three JSON files are always in `electron format` layout (one route, column, index, label table per line, as the examples here): run it after editing; `electron format --check` changes nothing and fails naming the files not in it. Values and key order are kept; a file that is not JSON is refused. Never checked at start.
- Names (tables, columns, checks, `sql` entries and files, inputs, `code`, settings, jobs): lowercase letters, digits, `_`, starting with a letter; tables, columns, checks 63 characters at most.
- Users are deactivated, never deleted. `users` and `log_api` are never written through an object route.
- Try things on a throwaway local database, never a real one.
- The folder may hold other folders and files of its own (`docs/`, `data/`): a start reads only `.env`, the three JSON files, `sql/` and `static/`, and ignores the rest; `tests.json` is read only by `electron test`.
- Files at run time: a route in SQL cannot read one (it runs in Postgres). Without code, data needed at run time goes into a table (a CSV through `POST /admin/object-import-create/{table}`, `electron guide write`), public files into `static/`; private files need code (`electron guide code`).

## settings — `.env`: the eight settings, the port, tunable constants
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

## schema — `schema.json`: tables, rules, indexes, parents, own SQL
Each start adds what the database lacks; no table or column is ever removed. Top keys: `extension`, `table`, `extend`, `sql`.

```json
{
  "extension": [],
  "table": {
    "task": {
      "column": [
        {"name": "id", "datatype": "bigint", "is_not_null": true, "default": null, "identity": "always", "old_name": null},
        {"name": "created_at", "datatype": "timestamptz", "is_not_null": true, "default": "now()", "identity": null, "old_name": null},
        {"name": "created_by_id", "datatype": "bigint", "is_not_null": false, "default": null, "identity": null, "old_name": null},
        {"name": "deactivated_at", "datatype": "timestamptz", "is_not_null": false, "default": null, "identity": null, "old_name": null},
        {"name": "deactivated_by_id", "datatype": "bigint", "is_not_null": false, "default": null, "identity": null, "old_name": null},
        {"name": "status", "datatype": "smallint", "is_not_null": true, "default": "1", "identity": null, "old_name": null},
        {"name": "title", "datatype": "text", "is_not_null": true, "default": null, "identity": null, "old_name": null}
      ],
      "primary_key": ["id"],
      "unique": [
        {"column": ["created_by_id", "title"], "where": "deactivated_at IS NULL"}
      ],
      "index": [
        {"method": "btree", "on": "created_by_id, id", "where": null}
      ],
      "check": [
        {"name": "task_status_known", "sql": "status in (1, 2)"}
      ],
      "parent": [],
      "is_update_disabled": false,
      "is_delete_disabled": false
    },
    "task_comment": {
      "column": [
        {"name": "id", "datatype": "bigint", "is_not_null": true, "default": null, "identity": "always", "old_name": null},
        {"name": "created_by_id", "datatype": "bigint", "is_not_null": false, "default": null, "identity": null, "old_name": null},
        {"name": "task_id", "datatype": "bigint", "is_not_null": true, "default": null, "identity": null, "old_name": null},
        {"name": "description", "datatype": "text", "is_not_null": true, "default": null, "identity": null, "old_name": null}
      ],
      "primary_key": ["id"],
      "unique": [],
      "index": [
        {"method": "btree", "on": "task_id, id", "where": null}
      ],
      "check": [],
      "parent": [
        {"column": "task_id", "table": "task"}
      ],
      "is_update_disabled": false,
      "is_delete_disabled": false
    }
  },
  "extend": {
    "users": {
      "column": [
        {"name": "city", "datatype": "text", "is_not_null": false, "default": null, "identity": null, "old_name": null}
      ],
      "unique": [],
      "index": [],
      "check": []
    }
  },
  "sql": {}
}
```

- `table`: the project's tables, each whole; one of Electron's here stops the start.
- `extend`: additions (columns, unique rules, indexes, checks) to Electron's tables `users`, `message`, `log_api`, `test`; re-writing a column Electron has stops the start.
- `extension`: Postgres extensions the project needs (`pg_trgm` for fast "contains", `btree_gist` for exclusion rules). A hosted database may need an admin to allow one.
- Datatypes: `text`, `smallint`, `integer`, `bigint`, `numeric`, `double precision`, `boolean`, `date`, `timestamptz`, `jsonb`, `uuid`, `text[]`, `integer[]`, `bigint[]`.
- `default`: SQL text (`"now()"`, `"1"`) or `null`. `identity`: `"always"`, `"by_default"`, `null`; an identity column is `smallint`/`integer`/`bigint`, `is_not_null: true`, `default: null`. `old_name`: the previous name, to rename.
- Filled by the database or Electron, never sent by a caller: `id`, `created_at`, `created_by_id`, `updated_at` (nullable `timestamptz`), `updated_by_id` (nullable `bigint`). Add the ones a table needs.
- `deactivated_at` (`timestamptz`), plus `deactivated_by_id` (`bigint`) to keep who: rows switched off and on, written only by the deactivate and activate routes. `deleted_at`, `deleted_by_id` are refused: a delete removes the row.
- `primary_key` columns are `is_not_null: true`. Update, deactivate, activate, delete and update/delete imports need a one-column primary key.
- `is_update_disabled` / `is_delete_disabled`: Postgres refuses every update / delete (a log). Such a table is not under a route doing that; a never-deleted table has no `parent`.

| Rule | Written | Effect |
|---|---|---|
| `unique` | `{"column": ["code"], "where": null}` | 409 `already exists: <table>_<columns>_unique`. `where` (SQL) limits it to matching rows: above, one title per user among active tasks |
| `index` | `{"method": "btree", "on": "created_at desc", "where": null}` | `method`: `btree`, `gin`, `gist`, `hash`, `brin`. `on`: only what goes inside the index's brackets (`"lower(email), role"`, `"title gin_trgm_ops"`). `where`: `null` or a partial index's condition (`"status = 1"`) |
| `check` | `{"name": "task_status_known", "sql": "status in (1, 2)"}` | 400 `check failed: <name>` |
| `parent` | `{"column": "task_id", "table": "task"}` | Unknown key: 400 `no such parent row: <table>_<column>_parent`; rows are removed with their parent (never a trigger or a second delete). Needs a btree index starting with the column (`where` null), and the other table a one-column primary key of the same datatype |

Refused at the start: an existing column with another datatype, null rule or identity; a different primary key; a new `is_not_null` column without default on a table with rows; two identical unique rules or indexes; a `default`, `on` or `where` Postgres rejects; a unique rule, check or parent that existing rows break; a foreign key named like a parent (`<table>_<column>_parent`) not made by Electron.

### `sql`: what the keys cannot say
A name mapped to SQL for what no key expresses (exclusion rule, range, generated column, view). This forbids overlapping bookings of a room (`booking` itself is under `table`):

```json
{
  "extension": ["btree_gist"],
  "table": {},
  "extend": {},
  "sql": {
    "booking_no_overlap": "DO $$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'booking_no_overlap') THEN ALTER TABLE booking ADD CONSTRAINT booking_no_overlap EXCLUDE USING gist (room_id WITH =, tstzrange(start_at, end_at) WITH &&) WHERE (status = 1); END IF; END $$"
  }
}
```

- Runs at every start, last, after tables, columns, checks, parents, unique rules and indexes: every entry in name order, in one transaction. So an entry may rely on anything the file makes (`ON CONFLICT (code) DO NOTHING` for seed rows).
- Must be safe to rerun: `CREATE OR REPLACE`, `IF NOT EXISTS`, `ON CONFLICT DO NOTHING`, or the `DO $$` form above.
- An entry Postgres refuses stops the start, named, in Postgres's words; then no entry is applied (tables and indexes are). `schema-plan` lists entries without trying them.
- Removing an entry does not undo it: drop it in another entry.
- Object routes neither read nor write a column the keys cannot describe (a range, a generated column): use a project route. Rules made here still guard every write: exclusion 409 `conflicts with another row: <name>`, a trigger's `RAISE` 400 with its words.
- A trigger only guards. Side effects of a write (a second row, a running sum) belong in a project route, in one statement.

## meta — `meta.json`: words for codes, the project's own keys
Anything that is not a table, a route or access is a key here; a project never needs another file.

```json
{
  "label": {
    "task": {"status": {"1": "To do", "2": "Done"}},
    "users": {"role": {"2": "Member"}}
  },
  "country": ["India", "Japan"],
  "limit": {"title": 100}
}
```

- `label` (always written, `{}` for none): words for codes, by table and column. Codes are stored as numbers, never words, and pages never hard-code the words. The column must exist and be `smallint`, `integer` or `bigint`; it may be Electron's (`users.role`), but re-naming a code Electron names (`users.role` 1, `Admin`) stops the start.
- Every other key is the project's, any JSON (a dropdown list, a limit, a switch); Electron does not read it. 1 MB at most.
- `GET /info` answers anyone `version`, `signup_role`, `permission` (id and route of each permission route) and `meta` (labels laid on Electron's): a page reads `message.meta.label.task.status`. Nothing here touches the database.
- You decide: `meta.json` is public through `GET /info`: never a secret.

## access — `access` in `api.json`: what each route reaches; the four tiers
`access` is a key of every `api.json` entry: an object on Electron's routes that take table and columns from the caller (object routes, user reads, `GET /my/profile`, the two `users` updates), `null` on every other route. A table is reached only by the routes whose `access` writes it. Electron's entry of each has one (`electron core "GET /my/profile"`); written, it replaces Electron's whole (keep what is still wanted). A project's own route writes `"access": null` (anything else stops the start): its statement or code is the rule (`electron guide sql`).

```json
{
  "GET /private/object-read/{table}":   {"access": {"task": {"allowed_column": ["id", "title", "status"]}, "task_comment": {"blocked_column": []}, "users": {"allowed_column": ["id", "name"]}}},
  "GET /my/object-read/{table}":        {"access": {"task": {"blocked_column": [], "owner_column": ["created_by_id"]}}},
  "POST /my/object-create/{table}":     {"access": {"task": {"blocked_column": ["status"]}}},
  "PUT /my/object-update/{table}":      {"access": {"task": {"blocked_column": [], "owner_column": ["created_by_id"]}}},
  "PUT /my/object-deactivate/{table}":  {"access": {"task": {"blocked_column": [], "owner_column": ["created_by_id"]}}},
  "PUT /admin/object-activate/{table}": {"access": {"task": {"blocked_column": []}}},
  "DELETE /my/object-delete/{table}":   {"access": {"task": {"blocked_column": [], "owner_column": ["created_by_id"]}}},
  "GET /private/user-read":             {"access": {"users": {"allowed_column": ["id", "username", "name", "city"]}}},
  "PUT /my/profile-update":             {"access": {"users": {"allowed_column": ["name", "email", "mobile", "city"]}}}
}
```

| Key | Where | Meaning |
|---|---|---|
| `allowed_column` | Each table names exactly one of the two (`users`: the one the table below says) | The only columns answered or taken; a column added later is closed until listed |
| `blocked_column` | | Every column but these (`[]` for none); a column added later is open. Delete, deactivate, activate: `[]` |
| `owner_column` | Mandatory (1 or more) for each table under a `/my` read, group, export, update, deactivate, delete; refused elsewhere | `bigint` columns saying whose row it is (`["created_by_id", "assigned_to_id"]`). The row is the caller's when the column used (first, or `owner=`) holds their id |
| `buffer_rows` | Optional, under a create route | Allows `mode=buffer` (`electron guide write`); this many waiting rows are written at once (1 to 10000) |

A column not open is never answered, asked for, filtered, ordered, grouped or reached by a relation (400 `column '<column>' cannot be read`), and refused on a write (400 `'<column>' is not accepted`). Both keys or neither on a table stops the start. Rule of thumb:
- shared or public reads showing a few columns: `allowed_column` (safe as columns are added);
- own rows (`/my`) and admin: `blocked_column`.

`users` is written both ways:

| `users` under | Names | Meaning |
|---|---|---|
| `GET /public/user-read`, `GET /private/user-read` | `allowed_column` | What others see. Shipped: public off; private `id`, `username`, `name` |
| `GET /public/object-read/{table}`, `GET /private/object-read/{table}`, `GET /my/object-read/{table}` | `allowed_column` | What a `relation` shows of another user; not written: no relation reaches `users` |
| `PUT /my/profile-update`, `PUT /admin/user-update` | `allowed_column` | Columns taken. Shipped: `name`, `email`, `mobile`, plus `parent_id` for admin. Never `username`, `password`, `role`, `permissions`, `deactivated_at`, `deactivated_by_id`, `deactivated_reason` (own routes) or a column Electron fills (`id`, `created_at`, `created_by_id`, `updated_at`, `updated_by_id`, `password_changed_at`, `session_ended_at`, `last_active_at`) |
| `GET /my/profile`, `GET /admin/user-read`, `GET /admin/object-read/{table}` | `blocked_column` | Own row and admin reads: all but the blocked; `password` always blocked |

- A column added to `users` is seen and changed by nobody, the user included, until listed. List it under `PUT /my/profile-update` only if a user may set it themselves (a company, plan, level: no).
- Deactivated users are hidden from others, unless `deactivated_at` is in a user read's `allowed_column`: then all are answered, and the page filters `["deactivated_at", "is null"]` where it wants active ones (assignee list) and keeps them to show names on old work.
- `users` is never under an object write, group or export route; `log_api` never under an object write.
- Refused: an unknown key; a table or column missing from `schema.json`; a column listed twice; a table other than `users` under `GET /my/profile` or a `users` update. `users` is always written under `GET /private/user-read`, `GET /admin/user-read`, `GET /my/profile` and the two updates.
- What ships: Electron's table `test` under every `/admin` object route (so they can be tried); the `/public`, `/private` and `/my` object routes reach no table (`"access": {}`, answering 400 `table '<table>' cannot be read`) until the project writes theirs.
- `/public/object-...` routes ship off; switch one on (`{"is_active": true}` in `api.json`) only when anyone without login must reach a table, and write the table under it.
- No `/my/object-activate`: only an admin reactivates a row, as for a user.

| Tier | Who may call (`api.json`) | Which rows |
|---|---|---|
| `/public` | Anyone, no token | All |
| `/private` | Any logged-in user | All |
| `/my` | Any logged-in user | The caller's: owner column holds their id |
| `/admin` | A user whose `permissions` hold the route's id (`admin` holds all; `electron guide users`) | All |

- Role and permission are per route, so they hold for every table under it; never per table.
- Generic routes know three row scopes: everyone's, my own, all. A rule depending on another table (project member, same company, maker's manager) is a project route (`electron guide sql`):

```sql
-- sql/project_task.sql: the tasks of a project, for its members alone
SELECT t.id, t.title, t.status FROM task t
WHERE t.project_id = :project_id AND EXISTS (SELECT 1 FROM project_member m WHERE m.project_id = t.project_id AND m.user_id = :caller)
ORDER BY t.id DESC LIMIT 100
```

- Then keep that table out of generic routes that answer more (`GET /private/object-read/{table}` would show every project's tasks to every user); keep only `/my` and `/admin` entries, if any.

## routes — `api.json`: the entry's keys; which kind of route to write
Every route has exactly one entry with every key; Electron checks each request against it (active, token, role, permission, rate limit, cache, log) before the work runs. No route without an entry, no entry without its work.

| Need | Write |
|---|---|
| Electron has the route (login, users, object read/group/export/create/update/deactivate/activate/delete/import, messages, log) | Only the keys to change, in `api.json` |
| One statement does it (a project's statement is always fixed text) | A route in SQL (`electron guide sql`) |
| What SQL cannot: outside services, files on disk, a file answer, several steps with logic between them, work on a timer | Code (`electron guide code`) |

- SQL: the tasks of a project for its members (a join on `:caller`); close a task unless already closed (`electron_refuse`); totals per status for a dashboard.
- Code: send an email or call a payment service; import a file then write rows by what each line says; answer a generated PDF or a file from disk.

Electron's routes are already there (`electron core`), each naming its work and `input`. `electron core` prints all it holds; narrower: `electron core routes`, one line per route (`GET /my/profile 9 token code`: key, id, who calls (`public`, `token`, `role:2,3`, `permission`, `role:1+permission`), work (`sql`, `code`), `off` when switched off); `electron core users`, a table and each route's `access` naming it.

Writing `api.json` (flat, one level: route, then its keys in the table's order; both checked at start):
- A route of the project's own (SQL or code): all 14 keys, a value or `null`.
- One of Electron's: only the keys changed; a key written replaces Electron's (copying the whole entry freezes Electron's values and misses its fixes on upgrade). The whole entry of any route: `electron core "<route>"`.

```json
{
  "POST /public/object-create/{table}": {"is_active": false},
  "GET /private/object-read/{table}":   {"cache": {"ttl_sec": 60, "is_per_user": false}},
  "POST /signup":                       {"rate_limit": {"limit": 5, "window_sec": 60}}
}
```

| Group | Key | Value |
|---|---|---|
| Which route | `id` | Unique. Electron's are fixed; the project's 1000 to 32767 |
| | `is_active` | `false`: 404 `route is switched off` |
| Who may call | `is_token` | `true`: needs `Authorization: Bearer <access token>`. `false`: `role` and `user_check_mode` `null`, `is_permission` `false` |
| | `role` | `null` or the roles allowed (`[2, 3]`), never `[]` |
| | `is_permission` | `true`: the route's id must be in the user's `permissions` |
| | `user_check_mode` | `null` without token; `"token"` or `"postgres"` (table below) |
| How it is served | `rate_limit` | `null` or `{"limit": 60, "window_sec": 60}`, each 1 or more (`electron guide rate-limit`) |
| | `is_log` | `true`: each call is a `log_api` row (never a body or query string), seen on `/page/monitor` and `GET /my/api-usage` |
| | `cache` | `null` or, on a GET, `{"ttl_sec": 60, "is_per_user": false}` (`electron guide cache`) |
| Its work | `sql` | A file of `sql/` without `.sql`. `null` in code |
| | `code` | The function's registered name. `null` in SQL |
| | `is_one_row` | In SQL: `true` answers the first row (404 `not found` if none), `false` the list. `null` in code |
| | `input` | What a caller may send, and where (`electron guide inputs`); `{}` for none |
| What data it reaches | `access` | An object on Electron's routes that reach tables through it (`electron guide access`); `null` on every other route, a project's own always |

| `user_check_mode` | Reads | A deactivation, logout or changed password, role or permissions | Use |
|---|---|---|---|
| `"token"` | Nothing | Refused at once on the server that made it (401 `token ended: renew it`); elsewhere when the token ends | Most routes |
| `"postgres"` | The user row, every call | Refused at once everywhere: deactivated 403, a token older than the last password change or logout 401 | Required with `is_permission`; wherever it must hold at once |

- `sql`, `code`, `input`, `is_one_row` are the route's work: never written on a route of Electron's. A project route has exactly one of `sql` and `code`.
- Key: `METHOD /path` (GET, POST, PUT, DELETE). Path parts: lowercase letters, digits, `-`, `_`, or a value name in braces (`/task/{id}/close`).
- Refused paths: under `/page/` or `/static/`; one an Electron route could answer (`/my/object-read/task`; `/my/{thing}` could be `/my/profile`); two differing only in value names (`/task/{id}` and `/task/{task}`: write it one way).

## sql — routes in SQL, their `:name` values, `electron_refuse`
An entry and one statement in `sql/`.

```json
{
  "GET /task/summary":    {"id": 1000, "is_active": true, "is_token": true, "role": [2], "is_permission": false, "user_check_mode": "token", "rate_limit": {"limit": 60, "window_sec": 60}, "is_log": true, "cache": null, "sql": "task_summary", "code": null, "is_one_row": false, "input": {"status": {"datatype": "smallint", "is_required": false, "in": "query"}}, "access": null},
  "PUT /task/{id}/close": {"id": 1001, "is_active": true, "is_token": true, "role": [2], "is_permission": false, "user_check_mode": "token", "rate_limit": null, "is_log": true, "cache": null, "sql": "task_close", "code": null, "is_one_row": true, "input": {"id": {"datatype": "bigint", "is_required": true, "in": "path"}, "note": {"datatype": "text", "is_required": true, "in": "body"}}, "access": null}
}
```

```sql
-- sql/task_summary.sql
SELECT status, count(*) AS count
FROM task
WHERE created_by_id = :caller AND (:status IS NULL OR status = :status)
GROUP BY status ORDER BY status
LIMIT 100
```

```sql
-- sql/task_close.sql
UPDATE task SET status = 2, title = title || ' (' || :note || ')'
WHERE id = :id AND created_by_id = :caller
RETURNING id, status, title
```

- `:name` is an `input` value (null when not sent), `:caller` the caller's id, `:role` their role; never `$1`. A `:name` not in `input` stops the start. `:caller` or `:role` need `is_token: true`, and `is_per_user: true` if cached.
- `access` (allowed, blocked, owner columns) is only for Electron's routes, which take table and columns from the caller; a project's own route in SQL or code writes `"access": null` (anything else stops the start): its statement is the rule. Login, role, permission and rate limit are still checked from its entry before it runs.
- You decide: name the columns, never `SELECT *` on a table with private columns (a column added later would be answered); restrict private rows by the caller (`WHERE created_by_id = :caller`); bound lists with `LIMIT`.
- One statement answering rows (`SELECT`, or a write with `RETURNING`), 64 KB at most, prepared at start: one Postgres rejects stops the start, and so does an answered column Electron cannot write as JSON (range, interval): cast it (`::text`, `::jsonb`). Answers JSON rows only; a file answer is a route in code.
- Values are checked against their datatype first (`electron guide inputs`), then reach Postgres as written: a `numeric` keeps every digit.
- A `.sql` file no route names, or a named file missing, stops the start.
- `electron_refuse(code, 'message')` (made by Electron in every database) refuses with code 400, 403, 404 or 409 and `{"status": 0, "message": "<the words>"}`. Without it a statement can only answer no row (`is_one_row`: 404 `not found`).

```sql
-- sql/task_close.sql, saying why it closes nothing
UPDATE task SET status = 2, title = title || ' (' || :note || ')'
WHERE id = :id AND created_by_id = :caller
  AND (SELECT CASE
      WHEN NOT EXISTS (SELECT 1 FROM task WHERE id = :id AND created_by_id = :caller) THEN electron_refuse(404, 'task not found')
      WHEN EXISTS (SELECT 1 FROM task WHERE id = :id AND status = 2) THEN electron_refuse(409, 'the task is already closed')
      ELSE true END)
RETURNING id, status, title
```

- Write it exactly so: `AND (SELECT CASE WHEN <wrong> THEN electron_refuse(...) ... ELSE true END)`. The `CASE` fixes the order (first match refuses); the bracketed `SELECT` is decided once, before any row is read, also when none is found. A bare `WHERE` condition runs in any order and only on rows read.
- Another code or a null message: 500 `something went wrong`, named in the server output. No status above 409.
- The words reach the caller as written: nothing private. A refusal undoes the whole statement. A route in code refuses the same way, through `Failure::postgres`.

## code — a program: routes in code, jobs, own settings, its API
A Rust program: Electron as a library at a version, the project's declarations, then the server.

| Can | What for |
|---|---|
| Own routes in Rust (`.route`) and in SQL (`sql/`) | Each with its `api.json` entry, checked like every route |
| Jobs (`.job`) | Work on a timer, outside requests |
| Own settings (`app_` keys, `.setting`) | Secrets and choices of its own, never printed |
| Any crate | It is the project's own program |
| Switch off or tune Electron's routes in `api.json` | Every key but the work |

| Cannot (by design) | Why |
|---|---|
| A route without an `api.json` entry | The entry is what the one check before every route reads: token, role, permission, rate limit, inputs |
| Change the work of Electron's routes (`sql`, `code`, `input`, `is_one_row`) | They stay Electron's, so a new version brings them whole; a route of its own does the other work |
| Own middleware around requests, a WebSocket, a streamed answer | One check for every route, the same for all; what a route needs more it checks in its own work |

| Path | Holds |
|---|---|
| `Cargo.toml` | The program; Electron at a version |
| `src/main.rs` | Declarations, then `start()` |
| `src/route/<subject>.rs` | Routes in code |
| `src/job/<name>.rs` | Jobs |
| The usual files | Read from the folder the program starts in |

```toml
# Cargo.toml
[package]
name = "myproject"
version = "0.1.0"
edition = "2021"

[dependencies]
electron = { git = "https://github.com/atom36942/electron", tag = "v5.1.0" }

[profile.release]
lto = true
codegen-units = 1
strip = true
```

```rust
// src/main.rs
mod job;
mod route;

fn main() {
    electron::Project::new()
        .setting("app_storage_key")
        .route("report_import", route::report::import)
        .job("cleanup", 3600, job::cleanup::run)
        .start()
}
```

- Run in the project's folder: `cargo run --release`, and `cargo run --release -- schema-plan` (`-- guide`, `-- core`).
- Use `electron::serde_json` and `electron::tokio_postgres`; add neither to `Cargo.toml`. Other crates are the project's dependencies.
- `example/` in Electron's repo is a small complete project with code: a route in SQL (refusing in its own words), four in code (one with an open body), a job, a setting.

### A route in code
An entry naming the function, and the function.

```json
{
  "POST /report/import": {"id": 1002, "is_active": true, "is_token": true, "role": [3], "is_permission": false, "user_check_mode": "token", "rate_limit": {"limit": 10, "window_sec": 60}, "is_log": true, "cache": null, "sql": null, "code": "report_import", "is_one_row": null, "input": {"month": {"datatype": "date", "is_required": true, "in": "query"}, "file": {"datatype": "file", "is_required": true, "in": "body"}}, "access": null}
}
```

```rust
// src/route/report.rs
use electron::serde_json::json;
use electron::{Answer, Call, Failure, StatusCode};

pub async fn import(call: Call) -> Result<Answer, Failure> {
    let month = call.text("month").unwrap_or_default();
    let lines = std::str::from_utf8(call.file().unwrap_or_default()).map_err(|_| Failure::new(StatusCode::BAD_REQUEST, "the file must be text"))?;
    let mut postgres = call.postgres().await?;
    let transaction = postgres.transaction().await.map_err(Failure::postgres)?;
    for line in lines.lines() {
        transaction.execute("INSERT INTO report (month, line, created_by_id) VALUES ($1::text::date, $2, $3)", &[&month, &line, &call.user().map(|user| user.id)]).await.map_err(Failure::postgres)?;
    }
    transaction.commit().await.map_err(Failure::postgres)?;
    Ok(Answer::json(json!({"created": lines.lines().count()})))
}
```

- Runs only after the entry's checks and input checks; never checks token or role itself. No `access`: its statements are the rule, as a route in SQL's (`electron guide sql`).
- You decide: the caller's rows in each statement (`WHERE created_by_id = $1` with `call.user()`), named columns and a `LIMIT`; never print or answer a secret (an `app_` setting, a token, a password).
- `code` is the registered name (`.route("report_import", route::report::import)`). Every `code` must be registered and every registered function (unique name) named by exactly one entry, else the start stops. Under the program `electron` (no code) any `code` entry stops the start.
- A wrong kind is refused before the function runs (400 `'month' must be text`). Asking for a name not in `input`, or as another kind than its datatype, is a bug: 500, printed with file and line.
- Take `call.postgres()` only when needed and drop it before a slow outside call: the pool is shared. Statements stop after 30 seconds. Never `SET` outside a transaction.
- A request past 330 seconds, or whose caller leaves, is dropped where it waits: keep what belongs together in one transaction.
- Routes and jobs may read any file of the project: `std::fs::read("data/rates.csv")` at run time (from the start folder), or packed into the program with `include_bytes!`/`include_str!`. A route sends one with `Answer::file(bytes, content_type, Some(name))`, behind its entry's usual checks.

### Settings of its own
- An `app_` key in `.env`, declared once by the program (`.setting("app_storage_key")`). Declared but missing or empty, or present but undeclared: the start stops. The program `electron` declares none.
- Read with `call.setting(...)` / `job.setting(...)`; an undeclared name is a bug, printed.
- Secrets for other systems go here, never in code or `meta.json`. Values are never printed, logged or sent (the start prints names only; not in `/info`). What a page may read goes in `meta.json`, which is public.

### Jobs
Runs when the server listens, then every so many seconds.

```rust
// src/job/cleanup.rs
use electron::Job;

pub async fn run(job: Job) -> Result<(), String> {
    let postgres = job.postgres().await?;
    postgres.execute("DELETE FROM report WHERE created_at < now() - interval '2 years'", &[]).await.map_err(|error| error.to_string())?;
    Ok(())
}
```

- `.job("cleanup", 3600, job::cleanup::run)`: unique name, seconds from one run's start to the next (1 or more), function.
- Never runs twice at once: in one server the next run waits; across servers each run takes the job's Postgres lock or skips. Servers keep their own times, so a job may run more often than its seconds: make reruns harmless.
- You decide: a job runs with no caller, so no token, role, permission, rate limit or `access` bounds it: bound each run's work (`LIMIT`, steps).
- A failed (`Err`) or crashed run is printed (`electron: job cleanup: ...`); the next still runs.
- Jobs do not run when `config_is_read_only` is `true`. On stop, no new run starts and a running one gets 30 seconds.
- Statements stop after 30 seconds: work in steps, or `SET LOCAL statement_timeout` in a transaction.
- No clock times ("at 02:00"): a daily job checks in Postgres whether it already ran.

### What the program may use
The whole public API, at the crate root; stable within a major version.

| Name | What |
|---|---|
| `Project::new()` | Declares nothing yet; `electron` is `Project::new().start()` |
| `.setting(name)` | Declares an `app_...` setting |
| `.route(name, function)` | Registers `async fn(Call) -> Result<Answer, Failure>` |
| `.job(name, every_sec, function)` | Registers `async fn(Job) -> Result<(), String>` |
| `.start()` | Serves until stopped; never returns |
| `Call::text(name)` | `text`, `date`, `timestamptz`, `uuid` as `Option<&str>` |
| `Call::int(name)` | `smallint`, `integer`, `bigint` as `Option<i64>`, in range |
| `Call::number(name)` | `numeric`, `double precision` (or whole) as `Option<f64>` |
| `Call::flag(name)` | `boolean` as `Option<bool>` |
| `Call::value(name)` | Any input as `Option<&serde_json::Value>` (lists, `jsonb`) |
| `Call::rest()` | Other JSON body keys when `input` has `*`, as `&serde_json::Map<String, serde_json::Value>`; else empty |
| `Call::file()` | A `file` body as `Option<&[u8]>`; `None` when empty |
| `Call::user()` | `Option<&User>`: `Some` exactly when `is_token: true` |
| `Call::setting(name)` | A declared setting as `&str` |
| `Call::postgres()` | A pool connection, `Result<Postgres, Failure>` (503 when Postgres is out of reach) |
| `User` | `id` (`i64`), `role` (`i16`), `permissions` (`Vec<i32>`) |
| `Postgres` | A `tokio_postgres::Client` (`query`, `execute`, `transaction`); returns to the pool when dropped |
| `Answer::json(message)` | `{"status": 1, "message": message}` from anything `serde` serializes |
| `Answer::file(bytes, content_type, name)` | Bytes as they are; `Some(name)` makes a download, never cached |
| `Failure::new(code, message)` | `{"status": 0, "message": message}` with the HTTP code |
| `Failure::postgres(error)` | A Postgres refusal as every route answers it (`electron guide errors`); else 500, printed whole |
| `StatusCode` | HTTP codes (`StatusCode::BAD_REQUEST`) |
| `Job::setting(name)`, `Job::postgres()` | Same for a job; `postgres()` fails with a `String` |
| `serde_json`, `tokio_postgres` | The crates as Electron is built with them |

## inputs — `input`: what a route takes and how it is checked
Same for every route. Each name gives datatype, whether required, and where sent, always all three:

```
"input": {"id": {"datatype": "bigint", "is_required": true, "in": "path"}, "tags": {"datatype": "text[]", "is_required": false, "in": "query"}, "note": {"datatype": "text", "is_required": true, "in": "body"}}
```

| `in` | Sent | Rule |
|---|---|---|
| `"path"` | In the path | Exactly the names in braces, each once, `is_required: true` |
| `"query"` | Query string | Any route |
| `"body"` | JSON body; a `file` is the whole body | POST or PUT only |

- `datatype`: a `schema.json` datatype or `file`. Names: lowercase letters, digits, `_`; never `caller` or `role`.
- A POST or PUT may mix query and body values; each is taken only where its `in` says. Without a file, POST/PUT read a JSON object; no body is `{}`. `null` in a JSON body counts as not sent.
- Values as JSON writes them, body and query alike: `5`, `1.50` (never `"5"` in a body), `true`/`false`, `["a","b"]`. `text` is taken as is; `date`, `timestamptz`, `uuid` are text that Postgres reads (400, its words).
- Lists (`text[]`, `integer[]`, `bigint[]`): a JSON list in body or query (`tags=["a","b"]`), of texts or whole numbers, no null. `jsonb`: JSON.
- File: one `file` input at most, `"in": "body"`, POST/PUT. The body is the file's bytes, any content type; other values go in query or path. A statement gets `bytea` (`convert_from(:file, 'UTF8')`, `octet_length(:file)`), a function bytes (`call.file()`). 10 MB at most (`constant_route_file_mb_max`), else 413; any other body 413 past its limit. Kept in memory only: the route stores it.
- Open body (code only): `"*": {"datatype": "jsonb", "is_required": false, "in": "body"}` lets the JSON body hold other keys; `call.rest()` returns them as sent (nulls too) and the function checks them. Never beside a file. Electron uses it where keys are a table's columns (object create/update, the two `users` updates).

Refused, all named together, joined by `; `, 400: `'<name>' is required`, `'<name>' is not accepted` (not in `input`, or in the wrong place), `'<name>' is sent twice` (query), `'<name>' cannot be empty or only spaces` (text in a JSON body), `the body has a character that cannot be stored (\u0000)`, `the body must be a JSON object`; wrong kind `'<name>' must be a whole number` (or `text`, `a number`, `true or false`, `a list`, `JSON`); right kind, wrong datatype `'<name>' must be a whole number (smallint)`.

## read — reading rows: columns, filters, order, paging; export
`GET /<tier>/object-read/<table>` and the user reads take these query keys; answer `{"rows": [...], "after": "..." or null}`. What a route reaches: `electron guide access`.

```
GET /my/object-read/task?column=id,title,status&filter=[["status","in",[1,2]],["title","ilike","%pay%"]]&order=status,id desc&limit=50
```

| Key | Value | Not sent |
|---|---|---|
| `column` | Comma separated | Every readable column |
| `filter` | JSON list of conditions, all must hold | All rows |
| `order` | `column` or `column desc`, comma separated; not a list or JSON column | The key, descending (newest first) |
| `limit` | 1 to 1000 | 100 |
| `after` | The previous answer's `after`, unchanged | First page |
| `relation` | JSON list, 5 at most (`electron guide relation`) | None |
| `owner` | `/my` only: one of the table's `owner_column` | The first |

- Paging: send `after` back; `null` on the last page. No page number or total; page 500 costs what page 1 does. Start the order with an indexed column.
- Condition: `["column", "operator", value]`, value as JSON. Groups `{"or": [...]}`, `{"and": [...]}` nest: `[["status","=",1],{"or":[["title","ilike","%pay%"],["tags","contains",["urgent"]]]}]`. At most 20 conditions, 1000 values per list.

| Operator | Value | Columns |
|---|---|---|
| `=`, `!=`, `>`, `>=`, `<`, `<=` | One value: `["status", "=", 1]`, `["created_at", ">=", "2026-01-01"]` | Any but list or JSON |
| `in`, `not in` | A list: `["id", "in", [1, 2, 3]]` | Same |
| `between` | Two values, both included: `["created_at", "between", ["2026-01-01", "2026-02-01"]]` | Same |
| `like`, `ilike` | Pattern with `%`: `["title", "ilike", "%pay%"]` (`ilike` ignores case) | `text` |
| `is null`, `is not null` | None: `["deactivated_at", "is null"]` | Any |
| `contains` | List column holds all of: `["tags", "contains", ["a", "b"]]`; `jsonb`: `["metadata", "contains", {"plan": "pro"}]` | List, `jsonb` |
| `overlap` | List column holds one of: `["tags", "overlap", ["a", "b"]]` | List |

- Deactivated rows are answered too: filter `["deactivated_at", "is null"]`.
- A board with a column per status: one read per status, sent together, each with its own `after`.
- Refused, 400: an unreadable column, answered, filtered or ordered by (`column 'email' cannot be read`); an unknown key; an operator unfit for the column; a value Postgres cannot cast (its words); an `after` of another list.

### Export
`GET /<tier>/object-export/<table>` answers a CSV file (`text/csv`, named after the table) of every row found. Keys: a read's `column`, `filter`, `order`, `limit` (default and most `constant_export_row_max`); `after` and `relation` refused. Each tier has its own `access`, so a table can be read but not exported; the private export ships on, reaching only `test`.
- One at a time per caller (the user, or the address without a token; 429 `1 export of yours is running, ...`), 4 at once on a server (503 past it), also counting `POST /admin/query-export`; one whose caller stops reading for 20 seconds is ended. Never cached.

## relation — another table's rows, count or sum in each row read
Added in the same call:

```
GET /private/object-read/task?relation=[{"table":"users","from":"created_by_id","to":"id","take":"row","column":"id,name"},{"table":"task_comment","from":"id","to":"task_id","take":"rows","limit":3},{"table":"task_comment","from":"id","to":"task_id","take":"count"}]
```

answers rows like `{"id": 5, "title": "Pay", "users": {"id": 7, "name": "Asha"}, "task_comment": [{...}, {...}], "task_comment_count": 12}`.

A relation is `{"table", "from", "to", "take"}`: the other table, this table's column, the other's matching column (same datatype), what is taken. `as` names the key added instead (lowercase letters, digits, `_`; 63 at most); two relations giving one key are refused (400 `relation: the row already has 'users': name this relation's key with "as"`), so two relations to one table need it: `{"table":"users","from":"assignee_id","to":"id","take":"row","as":"assignee"}`.

| `take` | Also | Key added | Value |
|---|---|---|---|
| `row` | `column` | `<table>` | The newest row found (by the other table's key), or `null` |
| `rows` | `column`; `limit` (10, at most 100) | `<table>` | A list, newest first (by the other table's key) |
| `count` | | `<table>_count` | How many |
| `sum`, `avg`, `min`, `max` | `of`, the column (a number for `sum`, `avg`) | `<table>_sum`, ... | That value |

- The other table must be in the same route's `access`; only its readable columns are reached, else 400 `relation: table 'x' cannot be read`.
- Under `/my`, only the caller's own rows of the other table (its first `owner_column`): others' comments on the caller's task need the `/private` read or a project route.
- `users` here gives only its allowed columns, never a deactivated user except to an admin.
- `to` is looked up once per row, so it must start a btree index (`"on": "task_id, id"`, `where` null), a unique rule or the primary key of the other table; else 400 `relation: 'task_comment.task_id' has no index that starts with it, ...`, naming the index to add in `schema.json`.

## group — rows counted and summed by column values
`GET /<tier>/object-group/<table>` for dashboards and filter choices.

```
GET /my/object-group/task?group=status,type&sum=amount&filter=[["deactivated_at","is null"]]
```

answers `{"rows": [{"status": 1, "type": 2, "count": 4, "amount_sum": 90}], "is_more": false}`, largest group first.

| Key | Value |
|---|---|
| `group` | Required: 1 to 3 columns, not JSON. A list column groups by its values (`group=tags`: each tag in use, counted; an empty list is in no group) |
| `sum`, `avg`, `min`, `max` | One column each, adds `<column>_sum`, ...; `sum`, `avg` of a number column |
| `filter` | As for a read |
| `limit` | Groups: 100, at most 1000; `is_more` says some were left out |
| `owner` | `/my`, as for a read |

- No pages or `after`: narrow with `filter`. Reads every matching row; stopped after 5 seconds (504): on a large table set `cache` on the route (`electron guide cache`).
- The table must be in the group route's `access` (its own).
- Refused, 400: a column named `count`, or a taken value named like a grouped column or the count.

## write — create, update, deactivate, delete, import, buffer
| Action | Route | Sent | Answer |
|---|---|---|---|
| Create | `POST /my/object-create/<table>` (also `/public`, `/admin`) | One row: `{"title": "Pay"}` | The row |
| Update | `PUT /my/object-update/<table>` (also `/admin`) | Key and changes: `{"id": 5, "title": "Paid"}` | The row now |
| Deactivate | `PUT /my/object-deactivate/<table>` (also `/admin`) | `{"id": [5, 6, 7]}` | `{"deactivated": 3}` |
| Activate | `PUT /admin/object-activate/<table>` | `{"id": [5, 6, 7]}` | `{"activated": 3}` |
| Delete | `DELETE /my/object-delete/<table>?id=5,6,7` (also `/admin`) | Nothing: ids in the query string | `{"deleted": 3}` |
| Import | `POST /admin/object-import-create/<table>`, `PUT /admin/object-import-update/<table>`, `POST /admin/object-import-delete/<table>` | CSV body (`Content-Type: text/csv`), first line the columns | `{"created": 900}` |

- A body takes the table's columns except `id`, `created_at`, `created_by_id`, `updated_at`, `updated_by_id`, the two deactivation columns, and `blocked_column`. Not sent: default on create, unchanged on update; `null` writes null; text never empty or only spaces. An empty body: 400 `send at least one column` (update: `send at least one column to change`).
- You decide: a caller sets every column the route's `access` leaves open: block (or leave unlisted) what callers must not set, a status others set, a price, another owner column.
- `{"obj_list": [{...}, {...}]}` on create or update: 1 to 100 rows naming the same columns, all or none; answers the list; a refusal names its row (`obj_list row 2: ...`).
- Create and update answer the row as the tier's `object-read` entry shows it; if the table is not under that read route, only `{"id": 5}`.
- `created_by_id`: the caller on `/my` and `/admin`, empty on `/public`. `updated_by_id`: whoever changed it.
- On `/my`, update, deactivate and delete reach only the caller's rows (`owner=` picks the column); another's row is 404 `row not found`.
- Ids: 1 to 100, each once, all or none: if one is missing, not the caller's, or (deactivate/activate) already in that state, nothing changes (404 `1 of 3 rows not found: nothing is deleted`, `1 of 3 rows not found or already deactivated: nothing is changed`).
- Deactivate writes `deactivated_at` (and `deactivated_by_id` if present); activate clears both.
- Import: all or none, 100,000 rows and 50 MB at most. Create: one row per line. Update: each line names its row by key and sets the other columns. Delete: the key alone. A bad line is named (400 `line 3: ...`).
- Refused, 400: `table 'x' cannot be created in` (not under the route), a column not accepted, and what Postgres refuses (`electron guide errors`).

### Buffered create
For many low-value rows (events, readings): `POST /<tier>/object-create/<table>?mode=buffer` answers `"buffered"` at once (no row, no id); rows are written together shortly after. `mode=now` (the default) writes at once.

- Only where the table's entry under that create route has `buffer_rows` (`{"event": {"blocked_column": [], "buffer_rows": 500}}`), else 400. One row or `obj_list`.
- Written when `buffer_rows` rows wait, and every 5 seconds (`constant_object_buffer_flush_sec`). `created_at` is the write time.
- Refused on arrival like any create: a column not taken, a wrong kind, a missing or `null` `is_not_null` column without default (400 `'title' cannot be null`).
- Refused at write time (a `check`, `unique`, missing `parent`, unreadable value): that row alone is dropped, said only in the server output (`electron: buffer: a row of 'event' cannot be written and is left out: ...`). Do not buffer rows whose refusal the caller must hear of.
- At most 100,000 rows wait; beyond (database out of reach) a create answers 503. On stop waiting rows are written; a killed server loses at most the last 5 seconds.

## users — login, tokens, logout, roles, permissions, admin limits
- `POST /signup` (only for a role in `config_signup_role`, else 403), `POST /login` take `username`, `password`, `role`; answer `{access_token, refresh_token, access_token_expires_at, refresh_token_expires_at}`: access 1 hour, refresh 30 days (`electron guide settings`). One `username` per `role`; passwords 8 to 200 characters. Login: 401 `wrong username or password` for an unknown user and a wrong password alike; deactivated 403 `account deactivated`.
- A page serves one role and sends it at signup and login; users never type a role. A role is the set of users someone belongs to and rarely moves; permissions are what they may do in it.
- `POST /token-refresh` with the refresh token as `Authorization: Bearer ...` answers a new pair carrying the role and permissions as they are now.
- `POST /my/logout` (answers `"logged out"`) ends the caller's sessions: earlier refresh tokens get 401 `logged out: log in again` (after a password change: 401 `password changed: log in again`); earlier access tokens are refused at once on `postgres` routes; on `token` routes at once by the server that ended them (401 `token ended: renew it`), elsewhere only at expiry: each server keeps this in memory, and a restart forgets it. Deactivation and a change of password, role or permissions end tokens the same way. Tokens up to 5 seconds older still pass (clock difference). `PUT /admin/user-logout` (`{"id": 7}`) does it to another user.
- The user's own: `GET /my/profile`, `/my/profile-update`, `/my/username-update`, `/my/password-update` (answers a new pair), `/my/account-deactivate`, `/my/logout`, `GET /my/api-usage` (own calls by route). A project that hands out logins switches `/my/username-update` off.
- Each admin action on a user is its own route and permission: `/admin/user-read`, `-create` (`username`, `password`, `role` only), `-update` (profile), `-username-update`, `-password-update`, `-permission-update` (the whole list of `is_permission` route ids, each once, `[]` for none), `-role-update` (2 to 32767; 1 is the root user's alone), `-deactivate` (with `reason`), `-activate`, `-logout`. Already in that state 409; unknown `id` 404 `user not found`.
- Every `/admin` route ships `"role": null, "is_permission": true`, `user_check_mode: "postgres"`. The root user `admin` (id 1, role 1) holds every permission, given at each start; its password comes only from `.env`, and its name, role and state never change.
- An admin other than the root user gives only permissions it holds (403 `you cannot give permissions you do not hold: 51`), and changes, logs out, deactivates or activates only a user who is not role 1 and holds no permission it lacks (403 `user 7 holds permissions you do not (51): only an admin holding all of them changes this user`). So the permission to write permissions, or to set passwords, is never more than the admin holds.
- You decide: a permission is a route's id, and giving it gives that route on every table its `access` reaches (permissions are never per table).
- Value formats are `schema.json` checks (`users_email_format`, `users_mobile_format`, lengths); no route has its own format rule.

## messages — the five `/my/message-*` routes between users
| Route | Takes | Answer |
|---|---|---|
| `POST /my/message-send` | `user_id`, `description` (at most 5000 characters) | The message: `id`, `created_at`, `created_by_id`, `received_by_id`, `description`, `read_at` |
| `GET /my/message-inbox` | `limit`, `after` | One row per conversation, newest first: `user_id`, `name`, last message `id`, `description`, `created_at`, `is_mine`, `unread_count` |
| `GET /my/message-thread` | `user_id`, `limit`, `after` | The messages with that user, newest first |
| `PUT /my/message-mark-read` | `user_id` | `{"marked": 2}`: that user's messages to the caller read |
| `DELETE /my/message-thread-delete` | `user_id` | `{"deleted": 3}`: hidden for the caller; removed once both sides deleted |

- `user_id` is always the other user. Inbox and thread answer `{"rows", "after"}`; send the last message id as `after` for the next page.
- Send refuses, in order: to oneself 400; caller deactivated 403 `account deactivated`; other user missing or deactivated 404 `user not found`.
- They use `:caller`: `is_token: false` on them stops the start; switch them off with `is_active` instead. Writing `message` under object routes bypasses these checks.
- You decide: any user may message any active user by id; where users must not reach each other, switch the five off.

## cache — answers kept in memory for GET routes
`"cache": {"ttl_sec": 10, "is_per_user": false}` on a GET entry keeps its 200 answers in memory: a kept answer is sent without running the route (`x-cache: hit`, still logged). Only the `/public` and `/private` `object-group` routes ship with one (10 seconds).

| The answer | Write |
|---|---|
| Is the same for every caller | `"is_per_user": false` |
| Depends on the caller (`/my`, `:caller`, `:role`, `call.user()`) | `"is_per_user": true`, with `is_token: true` |
| Must show a write at once | `"cache": null` |
| Is costly and read often (a group, a summary) | `ttl_sec` 5 to 60 on data users change; longer only on data that rarely moves |

- You decide: `is_per_user: true` wherever the answer depends on the caller. The start catches `/my` routes and routes in SQL using `:caller` or `:role`, not a route in code reading `call.user()`.
- Writes never clear the cache: an answer stays stale up to `ttl_sec` (1 to 86400) and ends only by time; no caller can skip it.
- Keyed by route, path with query string as sent, and user when `is_per_user`.
- Sent after token, role, permission and rate limit, so a user who loses access gets no kept answer.
- One request makes a missing answer; others asking for it meanwhile wait and get it.
- Not kept: an answer over 1 MB, a download or export, one a route compressed itself. `GET /my/profile` writes `last_active_at`: never cache it.
- 64 MB per server, least recently used dropped first; each server keeps its own; a restart empties it.
- Refused at the start: `cache` on a route not GET; `ttl_sec` out of range; `is_per_user: true` without `is_token: true`; `false` on a `/my` route or a route in SQL using `:caller` or `:role`.

## rate-limit — calls per caller per window, and who a caller is
`"rate_limit": {"limit": 60, "window_sec": 60}` lets each caller `limit` calls per `window_sec` on that route; one more is 429 `rate limit reached: try again in N seconds` with `Retry-After`. Electron's routes ship with one (`electron core`).

| Route | Counted by |
|---|---|
| `is_token: true` | The user of the token, wherever they call from. The token is checked first: a call without a valid one is 401 and not counted |
| `is_token: false` | The address: IPv4 whole, IPv6 by its first 64 bits (one home or server network) |
| Behind a proxy | The address is the last `X-Forwarded-For` entry (the one the proxy added) only with `config_is_behind_proxy=true`; otherwise the proxy's own, so every caller shares one count |

- You decide: a route with `"rate_limit": null` is unlimited; set one on every route anyone can call and on every costly one (table below).
- A fixed window per route and caller, starting at the caller's first call; the count starts again when it ends.
- In memory, per server: each instance counts alone, a restart forgets. About 100 bytes per counter (route and caller with a window open); ended ones are removed every minute.
- `/login` and `/signup` are limited by address (shipped 10 and 5 per minute): what limits password guessing.

| Route | Set |
|---|---|
| `/public`, `/login`, `/signup`, `/token-refresh` | Always: anyone can call them |
| Costly (export, import, group, a heavy project route) | Low (5 to 30 per minute) |
| Reads and writes a page makes often | Room for a busy user (60 to 120 per minute) |

## static — `static/`: pages and files, served to anyone
- `static/<path>` is served at `/static/<path>`.
- You decide: everything in `static/` is public, to anyone without login: never private data.
- Kinds: `html`, `css`, `js`, `mjs`, `json`, `map`, `txt`, `csv`, `svg`, `png`, `jpg`, `jpeg`, `gif`, `webp`, `ico`, `woff2`, `woff`, `ttf`; any other stops the start.
- `/page/<name>` is `static/<name>.html` or `static/<name>/index.html` (the folder form for a page with its own scripts and styles). Names: lowercase letters, digits, `-`, `_`. `config_root_page` may name one.
- Pages link files by `/static/` address, never relatively (`<script src="/static/task/app.js"></script>`), and load code, styles, fonts and images only from the server (`content-security-policy` blocks a CDN: copy the library into `static/`). `fetch` may go anywhere.
- A page reads `GET /info` first, calls routes on its own address, keeps the access and refresh tokens, sends `Authorization: Bearer ...`, renews on 401 with `POST /token-refresh`, and logs out with `POST /my/logout`, then forgets the tokens whatever the answer (`electron guide users`).
- Files are read once at start into memory: 5 MB per file, 64 MB (`constant_static_mb_max`) and 2000 files in all, 8 folders deep. Stops the start: a page named `api`, `pgweb` or `monitor` (Electron's: the route list and runner, the server's monitor for role 1, `electron guide pgweb`); a page both file and folder; a link instead of a file.

## pgweb — the database tool at `/page/pgweb`, local only
A page to browse and edit tables, run SQL, download results (CSV, SQL dump, JSON Lines) and judge a database's health, connecting to any Postgres URL typed in it (not Electron's own database).

- Local only: 403 `PgWeb is a developer tool: it works only on your own machine.` when `config_is_behind_proxy` is `true`, a proxy header is present, the caller is not this machine, or the host is not `localhost`, `127.0.0.1` or `[::1]`. Also 403 `pgweb only accepts requests from its own page` (another origin) and 415 `pgweb requires Content-Type: application/json`.
- Switch it off anywhere: `{"POST /pgweb": {"is_active": false}}` in `api.json`.
- You decide: behind any proxy set `config_is_behind_proxy=true`: a proxy that adds no forwarding header makes every caller look local.
- `users.password` in its grid: with "hash" on, the text is hashed as login expects; off, only an argon2 hash is accepted.

## security — the checklist before the first user
| Risk | Do |
|---|---|
| `POST /my/object-create/{table}` takes rows from every logged-in user | List only tables any user may add to (own task, comment). Shared tables (catalog, settings) are created by `/admin/object-create` or a project route |
| A foreign column sent by a user (`project_id`, `assigned_to_id`) is not checked: `parent` only says the row exists | Block it on create and update and set it in a project route that checks, or accept it |
| An owner may change every column of their row the update route leaves open | Block on `PUT /my/object-update/{table}` what they must not move: a status others set, a price, other owner columns |
| `GET /private/object-read/{table}` answers every row to every logged-in user | For rows some may see (tenant, team) use `/my` or a project route, and leave the table out there |
| `GET /private/user-read` shows every active user; `POST /my/message-send` reaches anyone by id | Where users must not see or reach each other, switch them off with the other `/my/message-...` routes |
| A column added to `users` | List under `PUT /my/profile-update` only if users may set it themselves; never what decides access |
| `config_signup_role` | Only the ordinary role; staff roles come from an admin (`/admin/user-create`, `/admin/user-role-update`) |
| Ended tokens are refused on `token` routes at once only by the server that ended them, elsewhere at expiry (`electron guide users`) | `"user_check_mode": "postgres"` where it must hold at once everywhere (one read per call), or shorten `constant_access_token_expire_sec` |
| A project route decides its own rows | `:caller` in the `WHERE` of every statement on user data, and a `LIMIT` |
| `/public` routes, `static/`, `meta.json` are open to anyone | A `rate_limit` on each `/public` route; nothing private in files or `meta.json` |
| Behind any reverse proxy, even on the same host, every request looks local unless `config_is_behind_proxy=true`: rate limits count the proxy, and PgWeb (which connects to any address the host reaches) opens to callers | `config_is_behind_proxy=true` behind every proxy |
| `POST /signup` answers 409 `username already exists` for a taken name: who has an account can be learned, at its rate limit (by design) | Keep the `rate_limit` on `/signup`; `config_signup_role` `none` where accounts are private |
| `GET /my/message-inbox` shows each conversation partner's `name` | Nothing private in `users.name`, or switch the message routes off |
| Electron's table `test` is under its `/admin` object routes wherever the project does not write that route's `access` | In production write each `/admin` object route's `access` with only the project's tables |
| Electron caps no open connections and gives a body up to 330 seconds to arrive | Run behind a proxy that limits connections and slow requests |

## deploy — a server image, files only or with code
Files only: install the program, copy the files.

```dockerfile
FROM rust:1 AS build
RUN cargo install --locked --git https://github.com/atom36942/electron --tag v5.1.0 --root /out electron

FROM debian:stable-slim
COPY --from=build /out/bin/electron /usr/local/bin/electron
WORKDIR /app
COPY schema.json meta.json api.json ./
COPY sql ./sql
COPY static ./static
CMD ["electron"]
```

With code: build the project's program (here `myproject`).

```dockerfile
FROM rust:1 AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked

FROM debian:stable-slim
COPY --from=build /src/target/release/myproject /usr/local/bin/myproject
WORKDIR /app
COPY schema.json meta.json api.json ./
COPY sql ./sql
COPY static ./static
CMD ["myproject"]
```

- Drop the `COPY` of a missing folder; add one for a folder code reads at run time (`COPY data ./data`), unless packed. No `.env` in the image: the host passes settings and `PORT` as environment variables. Code calling HTTPS may need `ca-certificates`; Electron needs nothing else.
- Several servers on one database work: schema changes apply one after the other, jobs take turns; caches, rate limits and ended tokens are each server's own.

## upgrade — moving a project to a new version
Project files change only when a major version says so; a major version may also change what a program uses. There is no command that changes them: the version's `CHANGELOG.md` entry lists every change a project makes.

Files only:
1. `cargo install --git https://github.com/atom36942/electron --tag vX.Y.Z electron` (replaces the installed one; the same tag again is skipped unless `--force`).
2. Read that version's `CHANGELOG.md` entry.
3. Edit the files as it says.
4. `electron schema-plan`: names anything not yet changed, and what the start will change in the database.
5. `electron test`.
6. `electron`; `GET /info` answers the new `version`. Deploy: change the tag in the `Dockerfile` (`--tag vX.Y.Z`, `electron guide deploy`) and push.

With code: change `tag` of `electron` in `Cargo.toml`, `cargo update -p electron`, then 2 to 6 with `cargo run --release -- <command>` (the code too, as the entry says).

Two versions on one machine (a project pinned to an older one): `cargo install --git https://github.com/atom36942/electron --tag <old> --root <dir> electron`, then run `<dir>/bin/electron` in that project's folder.

From 4.x to 5.0.0 no project file changes, except:
- `is_token` set to `false` on `POST /my/message-send`, `PUT /my/message-mark-read` or `DELETE /my/message-thread-delete` stops the start (they use `:caller`): switch the route off (`is_active`) instead.
- With `config_is_read_only=true`: start a writing server on 5.0.0 first; it creates `electron_refuse`, which a read-only start checks for.
- Callers of routes in SQL: values are now checked against their datatype before the statement runs, in Electron's words (`electron guide inputs`): `"amount": "5"` in a body, and `05`, `NaN`, `yes` in a query string, are refused; a list holds no null.

Nothing a program used changed. What callers of Electron's routes see differently, and earlier versions: `CHANGELOG.md` (https://github.com/atom36942/electron/blob/main/CHANGELOG.md).

## test — `tests.json`: routes called as written, on a database of their own
`electron test` (with code: `cargo run --release -- test`) proves the project works without a script: it calls the routes as `tests.json` writes and checks each answer.

Safety: it never touches the database `.env` names. It makes one of its own on the same server (`electron_test_<database>_<16 hex>`, from the server's `postgres` database), starts the project there in its own process on a free port of 127.0.0.1, runs the tests and drops that database at the end, also when the start is refused, a test panics or Ctrl+C stops it. Only on a local Postgres: every host of `config_postgres_url` must be `localhost`, `127.0.0.1`, `::1` or a unix socket (`postgres://%2Ftmp/shop`), else it stops before anything is tried (exit 2), even where the user could create databases: it must never make and drop them on a hosted (production) server. Point `.env` at a local Postgres. The tests' database is written whatever `config_is_read_only` says; jobs do not run.

```json
{
  "user": {
    "ravi": {"role": 2, "permissions": []}
  },
  "test": {
    "a task is closed once": [
      {"as": "ravi", "call": "POST /my/object-create/task", "query": {}, "body": {"title": "Call back"}, "status": 200, "answer": {"status": 1}, "keep": {"task_id": "message.id"}},
      {"as": "ravi", "call": "PUT /task/{task_id}/close", "query": {}, "body": {"note": "done"}, "status": 200, "answer": {"message": {"id": "{task_id}", "status": 2}}, "keep": {}},
      {"as": "ravi", "call": "PUT /task/{task_id}/close", "query": {}, "body": {"note": "again"}, "status": 409, "answer": {"message": "the task is already closed"}, "keep": {}},
      {"as": "ravi", "call": "GET /task/summary", "query": {"status": 2}, "body": null, "status": 200, "answer": {"message": [{"status": 2, "count": 1}]}, "keep": {}}
    ],
    "no summary without a token": [
      {"as": null, "call": "GET /task/summary", "query": {}, "body": null, "status": 401, "answer": {"message": "token missing"}, "keep": {}}
    ]
  }
}
```

| Key | Value |
|---|---|
| `user` | Users made before the tests, by name (the username; not `admin`): `role` 2 to 32767, `permissions` the keys of `is_permission` routes. `{}` for none |
| `test` | Tests by name, run in file order on one database (a test sees what earlier ones wrote); each a list of steps, run in order until one fails |
| `as` | `null` (no token), `"admin"` (the root user) or a user's name: the step sends an access token made as a login now would (role and permissions as stored) |
| `call` | `METHOD /path` of a route of `api.json` (Electron's or the project's); a route taking a file is not callable |
| `query` | Query string values (texts, numbers, booleans); `{}` for none |
| `body` | The JSON body; `null` for none (always on GET and DELETE) |
| `status` | The HTTP code expected |
| `answer` | The whole answer (`{"status", "message"}`) expected, or `null` not to check: an object holds at least its keys written, a list exactly as many items, each as written; anything else equal |
| `keep` | Names to paths in the answer (`"message.id"`, `"message.0.id"`): later steps of the test use them as `{task_id}` in `call`, `query`, `body`, `answer`. A text that is only `{name}` is the kept value as it is (a number stays one); inside a text, its text. `{}` for none |

- Every key is written; checked before anything runs, all problems at once (unknown or missing key, a user named twice, a call that is no route, a `{name}` no earlier step keeps): exit 2.
- Rate limits hold as served: all calls come from one address.
- Output: one line per failed test (`FAIL '<test>' step 2 PUT /task/7/close: status expected 200, got 409; answer {...}`; `at` is `status`, `answer.<path>`, `keep.<name>`, `as` or `call`), then `tests: 4 passed, 1 failed`. With `--json`: `{"ok": false, "passed": 4, "failed": 1, "failures": [{"test", "step", "call", "at", "expected", "got", "answer"}]}`; a run that could not start, as `electron guide errors`.
- Exit code: 0 all passed, 1 any failed, 2 could not run.
- `electron format` lays out `tests.json` too: one line per user and per step.

## errors — the answer's shape; what is refused, by status code
Every answer is `{"status": 1, "message": ...}`, or `{"status": 0, "message": "<why>"}` with the HTTP code. Every route answers Postgres's refusals the same way (in code through `Failure::postgres`); a refusal caused by the caller or the schema is never a 500.

| Code | Message | When |
|---|---|---|
| 400 | `'<name>' is required`, `... is not accepted`, `... is sent twice`, `... must be a whole number`, `... cannot be empty or only spaces` | Input problems, all named (`electron guide inputs`) |
| 400 | `check failed: <check>` | A table `check` |
| 400 | `'<column>' cannot be null` | `is_not_null` column empty |
| 400 | `no such parent row: <table>_<column>_parent` | Missing parent row |
| 400 | Postgres's words | Value not of its column's datatype; a `RAISE` |
| 400, 403, 404, 409 | The statement's words | `electron_refuse` (`electron guide sql`) |
| 401 | `token missing`, `token invalid`, `token expired`, `token ended: renew it` | Renew with `POST /token-refresh`, or log in |
| 403 | `role not allowed`, `permission missing`, `account deactivated`, `nothing is written here (config_is_read_only)` | |
| 404 | `row not found`, `route is switched off`, `route not found` | Another user's row looks missing |
| 405 | `method not allowed` | |
| 408 | `the request took longer than 330 seconds` | |
| 409 | `already exists: <unique rule>`, `username already exists` | `unique` |
| 409 | `conflicts with another row: <rule>` | Exclusion rule from `sql` |
| 409 | `rows of another table still belong to it: <rule>` | A delete a foreign key not made by `parent` blocks |
| 409 | `another change was made at the same moment: try again` | Two writes collided |
| 413, 429 | | Body too large; too many calls (`electron guide rate-limit`) or a second export |
| 503 | `postgres cannot be reached`, `the rows are locked by another change: try again` | Postgres out of reach; rows locked past 10 seconds; 4 exports running; 100,000 buffered rows waiting |
| 504 | `the database took too long and the statement was stopped: narrow the request` | A statement past 30 seconds (a group past 5) |
| 500 | `something went wrong` | Server or schema fault; the server output has Postgres's code, words, detail, rule |

On the command line a refused command prints `electron: <problem>` lines on stderr and exits 1. With `--json` (anywhere among the words; a start, `schema-plan`, `format`, `test`, `new`) stdout is one JSON object, exit codes the same:

| Case | stdout |
|---|---|
| Refused | `{"ok": false, "problems": [{"file": "api.json", "key": "GET /x", "message": "...", "topic": "routes"}]}`: the file and key the line starts with, the topic it points to (else the file's); `null` where none |
| A start that listens | `{"ok": true, "port": 3000}`; its other lines on stderr |
| `schema-plan` | `{"ok": true, "changes": ["table task"], "statements": ["CREATE TABLE ..."], "sql": [{"name": "seed", "statement": "..."}]}` |
| `format` | `{"ok": true, "laid_out": ["api.json"]}`; with `--check` each file not in layout is a problem, `laid_out` empty when none |
| `test` | `electron guide test` |
| `new` | `{"ok": true, "folder": "shop", "files": [".env", "schema.json", ...]}` |
