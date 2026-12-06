# Building a project on Electron

Rules for building a project, as of the installed version (`electron guide`). `electron core` prints Electron's own tables, routes, access rules and statements, which this guide does not repeat.

## Quick start
1. Make the project's folder (Electron is installed apart, never copied in), with an `AGENTS.md` saying "Run `electron guide` and follow it".
2. `.env`: the eight `config_*` keys (Settings), on a throwaway local database.
3. `schema.json`: `{"extension": [], "table": {}, "extend": {}, "sql": {}}`, then the tables (Tables).
4. `meta.json`: `{"label": {}}`, then the words for coded columns and keys pages need (Everything else).
5. `access.json`: `{}`, then what each object route reaches (Who reaches what).
6. `api.json`: `{}`, then changes to Electron's routes and the project's own (Routes).
7. `sql/`: one file per route in SQL (A route in SQL). Code only when Postgres cannot (A project with code).
8. `static/`: pages, served at `/page/<name>` (Static files and pages).
9. `electron schema-plan`: what the start would change in the database; changes nothing.
10. `electron`: serves on port 3000. Check `/health`; on `/page/api` log in as `admin`, role `1`, with `config_root_user_password`, and try each route. Then the Security checklist.

## What a project is
A folder of files. Files only: started by the program `electron` in that folder. With code (routes in code, jobs, own settings, in Rust): the same files, started by the project's own program (A project with code).

| File | Holds |
|---|---|
| `.env` | The eight settings, tuned constants, the project's own settings (`app_...`) |
| `schema.json` | The project's tables and additions to Electron's; all becomes SQL |
| `meta.json` | Words for coded columns (`label`) and any key of its own; `GET /info` sends it whole |
| `api.json` | Changes to Electron's routes; the project's own routes |
| `access.json` | Which tables and columns each route reaches |
| `sql/` | One file per route in SQL (optional folder) |
| `static/` | Pages and other static files (optional folder) |
| `Cargo.toml`, `src/` | Only with code: its program |

## Rules
- Postgres first: data, types, rules, filters, sums. No other store, no other server.
- Use Electron's routes first (login, users, object read/group/export/create/update/deactivate/activate/delete/import of any table, messages, log). Otherwise a route in SQL when one statement does it; in code only when it cannot.
- Every route, in code too, has exactly one entry in `api.json` and is checked against it before its work runs.
- Every key of every file is written, even empty (`null`, `false`, `[]`, `{}`). An unknown, missing or repeated key stops the start. The four JSON files always exist.
- Never change what Electron holds (its tables' columns, guards, a route's work or id); what is missing is asked of Electron and comes with a version. `electron core` output is read, never copied: a `schema.json` that is Electron's own stops the start.
- Anything wrong stops the start, named. Run `electron schema-plan` first. Commands: `schema-plan`, `guide`, `core`. Files are read only at start.
- Names (tables, columns, checks, `sql` entries and files, inputs, `code`, settings, jobs): lowercase letters, digits, `_`, starting with a letter; tables, columns, checks 63 characters at most.
- Users are deactivated, never deleted. `users` and `log_api` are never written through an object route.
- Try things on a throwaway local database, never a real one.

## Settings (`.env`)
One `key=value` per line, no quotes. The eight `config_*` keys: mandatory, non-empty. `constant_*`: optional, from the second table. `app_*`: only when the program declares it, then mandatory (Settings of the project's own). Any other key, or a repeated one, stops the start. Without a `.env` file the keys come from the process environment (how a host passes them).

| Key | Value |
|---|---|
| `config_postgres_url` | `postgres://user:password@host:5432/database`; `?sslmode=require` for a cloud database |
| `config_token_secret_key` | 32 or more characters; signs the tokens |
| `config_root_user_password` | 8 or more characters; password of `admin` (id 1, role 1) |
| `config_is_read_only` | `false`; `true` only on a read replica (nothing written, schema only checked). `false` on a read-only database stops the start |
| `config_signup_role` | Roles anyone may sign up as (`2`, or `2,3`), each 2 or more, each once; or `none` |
| `config_is_behind_proxy` | `true` behind a proxy (Azure, nginx), else `false` |
| `config_cors_origin` | `none`, `*`, or browser origins allowed to call, comma separated, each once, no path (`https://app.example.com`) |
| `config_root_page` | What `/` shows: `none`, `api`, `pgweb`, `monitor`, or a project page |

Port: 3000, or the environment variable `PORT` (1 to 65535).

Tunable constants, written only when another value is needed: a whole number in range, else the start stops naming it. The start prints each one not at its default. Every other value is fixed.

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

## Tables (`schema.json`)
Each start adds what the database lacks; no table or column is ever removed.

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
      "unique": [{"column": ["created_by_id", "title"], "where": "deactivated_at IS NULL"}],
      "index": [{"method": "btree", "on": "created_by_id, id", "where": null}],
      "check": [{"name": "task_status_known", "sql": "status in (1, 2)"}],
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
      "index": [{"method": "btree", "on": "task_id, id", "where": null}],
      "check": [],
      "parent": [{"column": "task_id", "table": "task"}],
      "is_update_disabled": false,
      "is_delete_disabled": false
    }
  },
  "extend": {
    "users": {
      "column": [{"name": "city", "datatype": "text", "is_not_null": false, "default": null, "identity": null, "old_name": null}],
      "unique": [], "index": [], "check": []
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
- Never sent by a caller, filled by the database or Electron: `id`, `created_at`, `created_by_id`, `updated_at` (nullable `timestamptz`), `updated_by_id` (nullable `bigint`). Add the ones a table needs.
- `deactivated_at` (`timestamptz`), plus `deactivated_by_id` (`bigint`) to keep who: rows switched off and on, written only by the deactivate and activate routes. `deleted_at`, `deleted_by_id` are refused: a delete removes the row.
- `primary_key` columns are `is_not_null: true`. Update, deactivate, activate, delete and update/delete imports need a one-column primary key.
- `is_update_disabled` / `is_delete_disabled`: Postgres refuses every update / delete (a log). Such a table is not under a route doing that; a never-deleted table has no `parent`.
- Refused at the start: an existing column with another datatype, null rule or identity; a different primary key; a new `is_not_null` column without default on a table with rows; two identical unique rules or indexes; a `default`, `on` or `where` Postgres rejects; a unique rule, check or parent that existing rows break; a foreign key named like a parent (`<table>_<column>_parent`) not made by Electron.

| Rule | Written | Effect |
|---|---|---|
| `unique` | `{"column": ["code"], "where": null}` | 409 `already exists: <table>_<columns>_unique`. `where` (SQL) limits it to matching rows: above, one title per user among active tasks |
| `index` | `{"method": "btree", "on": "created_at desc", "where": null}` | `method`: `btree`, `gin`, `gist`, `hash`, `brin`. `on`: only what goes inside the index's brackets (`"lower(email), role"`, `"title gin_trgm_ops"`). `where`: `null` or a partial index's condition (`"status = 1"`) |
| `check` | `{"name": "task_status_known", "sql": "status in (1, 2)"}` | 400 `check failed: <name>` |
| `parent` | `{"column": "task_id", "table": "task"}` | Unknown key: 400 `no such parent row: <table>_<column>_parent`; rows are removed with their parent (never a trigger or a second delete). Needs a btree index starting with the column (`where` null), and the other table a one-column primary key of the same datatype |

### What the keys cannot say (`sql`)
`sql` maps a name to SQL for what no key expresses (exclusion rule, range, generated column, view). This forbids overlapping bookings of a room (`booking` itself is under `table`):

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
- The object routes neither read nor write a column the keys cannot describe (a range, a generated column): use a project route. Rules made here still guard every write: exclusion 409 `conflicts with another row: <name>`, a trigger's `RAISE` 400 with its words.
- A trigger only guards. Side effects of a write (a second row, a running sum) belong in a project route, in one statement.

## Everything else (`meta.json`)
Anything that is not a table, a route or access is a key here; a project never needs another file. `GET /info` sends the file as `meta`, so a page reads it with no route of its own.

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
- `GET /info` answers anyone `version`, `signup_role`, `permission` and `meta` (labels laid on Electron's): a page reads `message.meta.label.task.status`. Nothing secret here; nothing here touches the database.

## Who reaches what (`access.json`)
A table is reached only by the routes it is written under. A route written here replaces Electron's entry whole (see `electron core`; keep what is still wanted).

```json
{
  "GET /private/object-read/{table}": {"task": {"blocked_column": []}, "task_comment": {"blocked_column": []}, "users": {"allowed_column": ["id", "name"]}},
  "GET /my/object-read/{table}":      {"task": {"blocked_column": [], "owner_column": ["created_by_id"]}},
  "POST /my/object-create/{table}":   {"task": {"blocked_column": ["status"]}},
  "PUT /my/object-update/{table}":    {"task": {"blocked_column": [], "owner_column": ["created_by_id"]}},
  "PUT /my/object-deactivate/{table}": {"task": {"blocked_column": [], "owner_column": ["created_by_id"]}},
  "PUT /admin/object-activate/{table}": {"task": {"blocked_column": []}},
  "DELETE /my/object-delete/{table}": {"task": {"blocked_column": [], "owner_column": ["created_by_id"]}},
  "GET /private/user-read":           {"users": {"allowed_column": ["id", "username", "name", "city"]}},
  "PUT /my/profile-update":           {"users": {"allowed_column": ["name", "email", "mobile", "city"]}}
}
```

| Key | Where | Meaning |
|---|---|---|
| `blocked_column` | Every table, `[]` for none (not `users` where `allowed_column` applies) | Never answered on a read; refused on a write (400 `'<column>' is not accepted`). Other columns, later ones too, are open. Delete, deactivate, activate: `[]` |
| `allowed_column` | Only `users`, under the routes below | The only columns answered or taken; a new `users` column is closed until listed |
| `owner_column` | Mandatory (1 or more) for each table under a `/my` read, group, export, update, deactivate, delete; refused elsewhere | `bigint` columns saying whose row it is (`["created_by_id", "assigned_to_id"]`). The row is the caller's when the column used (first, or `owner=`) holds their id |
| `buffer_rows` | Optional, under a create route | Allows `mode=buffer`; this many waiting rows are written at once (1 to 10000). See Buffered create |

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
- Only routes reaching a table through this file take an entry: object routes, user reads, `GET /my/profile`, the two `users` updates. Refused: any other key; a table or column missing from `schema.json`; a column listed twice; a table other than `users` under `GET /my/profile` or a `users` update. `users` is always written under `GET /private/user-read`, `GET /admin/user-read`, `GET /my/profile` and the two updates.
- `/public/object-...` routes ship off; switch one on (`{"is_active": true}` in `api.json`) only when anyone without login must reach a table, and write the table under it.
- No `/my/object-activate`: only an admin reactivates a row, as for a user.

### Who may call, and who may see a row
| Tier | Who may call (`api.json`) | Which rows |
|---|---|---|
| `/public` | Anyone, no token | All |
| `/private` | Any logged-in user | All |
| `/my` | Any logged-in user | The caller's: owner column holds their id |
| `/admin` | A user whose `permissions` hold the route's id (`admin` holds all) | All |

- Role and permission are per route, so they hold for every table under it; never per table.
- An admin other than the root user (`admin`) gives only permissions it holds (403 `you cannot give permissions you do not hold: 51`), and changes, logs out, deactivates or activates only a user who is not role 1 and holds no permission it lacks (403 `user 7 holds permissions you do not (51): only an admin holding all of them changes this user`). So the permission to write permissions, or to set passwords, is never more than the admin holds. The root user reaches everyone.
- Generic routes know three row scopes: everyone's, my own, all. A rule depending on another table (project member, same company, maker's manager) is a project route:

```sql
-- sql/project_task.sql: the tasks of a project, for its members alone
SELECT t.id, t.title, t.status FROM task t
WHERE t.project_id = :project_id AND EXISTS (SELECT 1 FROM project_member m WHERE m.project_id = t.project_id AND m.user_id = :caller)
ORDER BY t.id DESC LIMIT 100
```

- Then keep that table out of generic routes that answer more (`GET /private/object-read/{table}` would show every project's tasks to every user); keep only `/my` and `/admin` entries, if any.

## Routes (`api.json`)
Every route has exactly one entry with every key; Electron checks each request against it (active, token, role, permission, rate limit, cache, log) before the work runs. No route without an entry, no entry without its work. Which rows a caller reaches is the route's own work.

Electron's routes are already there (`electron core`), each naming its work (`code` or `sql`) and `input`. Write one only to change it, with only the changed keys:

```json
{
  "POST /public/object-create/{table}": {"is_active": false},
  "GET /private/object-read/{table}": {"cache": {"ttl_sec": 60, "is_per_user": false}},
  "POST /signup": {"rate_limit": {"limit": 5, "window_sec": 60}}
}
```

Every entry has the same thirteen keys; a project route writes all, `null` where one does not apply.

| Key | Value |
|---|---|
| `id` | Unique. Electron's are fixed; the project's 1000 to 32767 |
| `is_active` | `false`: 404 |
| `is_token` | `true`: needs `Authorization: Bearer <access token>`. `false`: `role` and `user_check_mode` `null`, `is_permission` `false` |
| `role` | `null` or the roles allowed (`[2, 3]`), never `[]` |
| `is_permission` | `true`: the route's id must be in the user's `permissions` |
| `user_check_mode` | `null` without token; `"token"` (no read; changes reach the user at their next token; a token made before this server ended the user's tokens is refused, see Calling the routes); `"postgres"` (user row read every call; required with `is_permission`) |
| `rate_limit` | `null` or `{"limit": 60, "window_sec": 60}` per caller, each 1 or more |
| `is_log` | `true`: each call is a `log_api` row |
| `cache` | `null`, or on a GET `{"ttl_sec": 60, "is_per_user": false}`, `ttl_sec` 1 to 86400, ends only by time. `is_per_user`: `true` on `/my`, and only with `is_token: true` |
| `sql` | A file of `sql/` without `.sql` (Electron's are packed). `null` in code |
| `code` | The function's registered name. `null` in SQL |
| `input` | What a caller may send, and where (Inputs); `{}` for none |
| `is_one_row` | In SQL: `true` answers the first row (404 `not found` if none), `false` the list. `null` in code |

- `sql`, `code`, `input`, `is_one_row` are the route's work: never written on a route of Electron's. A project route has exactly one of `sql` and `code`.
- Key: `METHOD /path` (GET, POST, PUT, DELETE). Path parts: lowercase letters, digits, `-`, `_`, or a value name in braces (`/task/{id}/close`).
- Not under `/page/` or `/static/`, nor a path an Electron route could answer (`/my/object-read/task`; `/my/{thing}` could be `/my/profile`). `/task/{id}` and `/task/{task}` are one path: write it one way.

### Two ways to add a route
| | In SQL | In code |
|---|---|---|
| Work | One statement answering rows, a file in `sql/` | A Rust function; needs a project with code |
| For | All Postgres can do: reads, sums, joins, writes with rules | Other systems, remote files, heavy processing, file answers |

SQL first. Both are checked, take inputs and appear on the API page alike.

### A route in SQL
An entry and one statement in `sql/`.

```json
{
  "GET /task/summary": {
    "id": 1000, "is_active": true, "is_token": true, "role": [2], "is_permission": false, "user_check_mode": "token",
    "rate_limit": {"limit": 60, "window_sec": 60}, "is_log": true, "cache": null,
    "sql": "task_summary", "code": null, "is_one_row": false,
    "input": {"status": {"datatype": "smallint", "is_required": false, "in": "query"}}
  },
  "PUT /task/{id}/close": {
    "id": 1001, "is_active": true, "is_token": true, "role": [2], "is_permission": false, "user_check_mode": "token",
    "rate_limit": null, "is_log": true, "cache": null,
    "sql": "task_close", "code": null, "is_one_row": true,
    "input": {"id": {"datatype": "bigint", "is_required": true, "in": "path"}, "note": {"datatype": "text", "is_required": true, "in": "body"}}
  }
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
- `access.json` does not apply: the statement decides what a caller sees (`WHERE created_by_id = :caller`) and bounds rows (`LIMIT`).
- One statement answering rows (`SELECT`, or a write with `RETURNING`), 64 KB at most, prepared at start: one Postgres rejects stops the start, and so does an answered column Electron cannot write as JSON (range, interval): cast it (`::text`, `::jsonb`). Run-time refusals: What is refused.
- Values are checked against their datatype first (Inputs), then reach Postgres as written: a `numeric` keeps every digit.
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
- The words reach the caller as written: nothing private. A refusal undoes the whole statement.
- A route in code refuses the same way, through `Failure::postgres`.
- A `.sql` file no route names, or a named file missing, stops the start.
- Answers JSON rows only; a file answer is a route in code.

### A route in code
An entry naming the function, and the function in the project's program (A project with code).

```json
{
  "POST /report/import": {
    "id": 1002, "is_active": true, "is_token": true, "role": [3], "is_permission": false, "user_check_mode": "token",
    "rate_limit": {"limit": 10, "window_sec": 60}, "is_log": true, "cache": null,
    "sql": null, "code": "report_import", "is_one_row": null,
    "input": {"month": {"datatype": "date", "is_required": true, "in": "query"}, "file": {"datatype": "file", "is_required": true, "in": "body"}}
  }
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

- Runs only after the entry's checks and input checks; never checks token or role itself.
- `code` is the registered name (`.route("report_import", route::report::import)`). Every `code` must be registered and every registered function (unique name) named by exactly one entry, else the start stops. Under the program `electron` (no code) any `code` entry stops the start.
- The function decides the caller's rows in each statement (`WHERE created_by_id = $1` with `call.user()`).
- Read values with `call.text`, `call.int`, `call.number`, `call.flag`, `call.value` (lists, JSON). A wrong kind is refused before the function runs (400 `'month' must be text`). Asking for a name not in `input`, or as another kind than its datatype, is a bug: 500, printed with file and line.
- Answers `Answer::json(...)` or `Answer::file(bytes, content_type, Some("report.csv"))` (a download); fails with `Failure::new(StatusCode::..., "why")`.
- Secrets for other systems are project settings (`call.setting("app_storage_key")`), never in code or `meta.json`.
- Take `call.postgres()` only when needed and drop it before a slow outside call: the pool is shared. Statements stop after 30 seconds. Never `SET` outside a transaction.
- A request past 330 seconds, or whose caller leaves, is dropped where it waits: keep what belongs together in one transaction.

### Inputs (`input`)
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
- A POST or PUT may mix query and body values; each is taken only where its `in` says.
- Problems are named together, joined by `; `, 400: `'<name>' is required`, `'<name>' is not accepted` (not in `input`, or in the wrong place), `'<name>' is sent twice` (query), `'<name>' cannot be empty or only spaces` (text in a JSON body), `the body has a character that cannot be stored (\u0000)`. `null` in a JSON body counts as not sent. Without a file, POST/PUT read a JSON object; no body is `{}`.
- Datatype check before the work: wrong kind `'<name>' must be a whole number` (or `text`, `a number`, `true or false`, `a list`, `JSON`); right kind, wrong datatype `'<name>' must be a whole number (smallint)`.
- Values as JSON writes them, body and query alike: `5`, `1.50` (never `"5"` in a body), `true`/`false`, `["a","b"]`. `text` is taken as is; `date`, `timestamptz`, `uuid` are text that Postgres reads (400, its words).
- Lists (`text[]`, `integer[]`, `bigint[]`): a JSON list in body or query (`tags=["a","b"]`), of texts or whole numbers, no null. `jsonb`: JSON.
- File: one `file` input at most, `"in": "body"`, POST/PUT. The body is the file's bytes, any content type; other values go in query or path. A statement gets `bytea` (`convert_from(:file, 'UTF8')`, `octet_length(:file)`), a function bytes (`call.file()`). 10 MB at most (`constant_route_file_mb_max`), else 413. Kept in memory only: the route stores it.
- Open body (code only): `"*": {"datatype": "jsonb", "is_required": false, "in": "body"}` lets the JSON body hold other keys; `call.rest()` returns them as sent (nulls too) and the function checks them. Never beside a file. Electron uses it where keys are a table's columns (object create/update, the two `users` updates).

## A project with code
A Rust program: Electron as a library at a version, the project's declarations, then the server.

| Can | What for |
|---|---|
| Own routes in Rust (`.route`) and in SQL (`sql/`) | Each with its `api.json` entry, checked like every route |
| Jobs (`.job`) | Work on a timer, outside requests |
| Own settings (`app_` keys, `.setting`) | Secrets and choices of its own, never printed |
| Any crate | It is the project's own program |
| Switch off or tune Electron's routes in `api.json` | `is_active`, `role`, `rate_limit`, `cache` and the other keys but the work |

| Cannot (by design) | Why |
|---|---|
| A route without an `api.json` entry | The entry is what the one check before every route reads: token, role, permission, rate limit, inputs |
| Change the work of Electron's routes (`sql`, `code`, `input`, `is_one_row`) | They stay Electron's, so a new version brings them whole; a route of its own does the other work |
| Own middleware around requests | One check for every route, the same for all; what a route needs more it checks in its own work |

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
electron = { git = "https://github.com/atom36942/electron", tag = "v5.0.2" }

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

### Settings of the project's own
- An `app_` key in `.env`, declared once by the program (`.setting("app_storage_key")`). Declared but missing or empty, or present but undeclared: the start stops. The program `electron` declares none.
- Read with `call.setting(...)` / `job.setting(...)`; an undeclared name is a bug, printed.
- Values are never printed, logged or sent (the start prints names only; not in `/info`). What a page may read goes in `meta.json`, which is public.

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
| `Failure::postgres(error)` | A Postgres refusal as every route answers it (What is refused); else 500, printed whole |
| `StatusCode` | HTTP codes (`StatusCode::BAD_REQUEST`) |
| `Job::setting(name)`, `Job::postgres()` | Same for a job; `postgres()` fails with a `String` |
| `serde_json`, `tokio_postgres` | The crates as Electron is built with them |

### Building it for a server
Files only: install the program, copy the files.

```dockerfile
FROM rust:1 AS build
RUN cargo install --locked --git https://github.com/atom36942/electron --tag v5.0.2 --root /out electron

FROM debian:stable-slim
COPY --from=build /out/bin/electron /usr/local/bin/electron
WORKDIR /app
COPY schema.json meta.json api.json access.json ./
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
COPY schema.json meta.json api.json access.json ./
COPY sql ./sql
COPY static ./static
CMD ["myproject"]
```

- Drop the `COPY` of a missing folder. No `.env` in the image: the host passes settings and `PORT` as environment variables. Code calling HTTPS may need `ca-certificates`; Electron needs nothing else.

## Static files and pages (`static/`)
- `static/<path>` is served at `/static/<path>` to anyone without login: nothing private.
- Kinds: `html`, `css`, `js`, `mjs`, `json`, `map`, `txt`, `csv`, `svg`, `png`, `jpg`, `jpeg`, `gif`, `webp`, `ico`, `woff2`, `woff`, `ttf`; any other stops the start.
- `/page/<name>` is `static/<name>.html` or `static/<name>/index.html` (the folder form for a page with its own scripts and styles). Names: lowercase letters, digits, `-`, `_`.
- Pages link files by `/static/` address, never relatively (`<script src="/static/task/app.js"></script>`), and load code, styles, fonts and images only from the server (`content-security-policy` blocks a CDN: copy the library into `static/`). `fetch` may go anywhere.
- A page calls routes on its own address, keeps the access and refresh tokens, sends `Authorization: Bearer ...`, renews on 401 with `POST /token-refresh`, and logs out with `POST /my/logout`, then forgets the tokens whatever the answer. It reads `GET /info` first.
- A page serves one role and sends it at signup and login; users never type a role.
- Each admin action on a user is its own route and permission: `/admin/user-update` (profile), `-username-update`, `-password-update`, `-permission-update` (whole list of route ids), `-role-update`, `-deactivate` (with `reason`), `-activate`, `-logout`. A role is the set of users someone belongs to and rarely moves; permissions are what they may do in it. The user's own: `/my/profile-update`, `/my/username-update`, `/my/password-update`; a project that hands out logins switches `/my/username-update` off.
- Files are read once at start into memory: 5 MB per file, 64 MB and 2000 files in all, 8 folders deep. Stops the start: a page named `api`, `pgweb` or `monitor`; a page both file and folder; a link instead of a file.

## Calling the routes
`/page/api` lists every route with inputs and a runner: read it before writing calls.

- Answer: `{"status": 1, "message": ...}`, or `{"status": 0, "message": "<why>"}` with the HTTP code.
- `POST /signup`, `POST /login` take `username`, `password`, `role`; answer an access token (1 hour) and a refresh token (30 days).
- `POST /my/logout` (answers `"logged out"`) ends the caller's sessions: earlier refresh tokens get 401 `logged out: log in again` at `/token-refresh` (after a password change: 401 `password changed: log in again`); earlier access tokens are refused at once on `postgres` routes; on `token` routes at once by the server that ended them (401 `token ended: renew it`), and by any other server only at expiry (1 hour at most): each server keeps this in memory, and a restart forgets it. Tokens up to 5 seconds older still pass (clock difference). `PUT /admin/user-logout` (`{"id": 7}`) does it to another user.

### What is refused
Same from every route (in code via `Failure::postgres`):

| Code | Message | When |
|---|---|---|
| 400 | `'<name>' is required`, `... is not accepted`, `... is sent twice`, `... must be a whole number`, `... cannot be empty or only spaces` | Input problems (Inputs), all named |
| 400 | `check failed: <check>` | A table `check` |
| 400 | `'<column>' cannot be null` | `is_not_null` column empty |
| 400 | `no such parent row: <table>_<column>_parent` | Missing parent row |
| 400 | Postgres's words | Value not of its column's datatype; a `RAISE` |
| 400, 403, 404, 409 | The statement's words | `electron_refuse` |
| 401 | `token missing`, `token invalid`, `token expired`, `token ended: renew it` | Renew with `POST /token-refresh` (it answers the role and permissions as they are now), or log in |
| 403 | `role not allowed`, `permission missing`, `account deactivated`, `nothing is written here (config_is_read_only)` | |
| 404 | `row not found`, `route is switched off`, `route not found` | Another user's row looks missing |
| 409 | `already exists: <unique rule>`, `username already exists` | `unique` |
| 409 | `conflicts with another row: <rule>` | Exclusion rule from `sql` |
| 413, 429 | | Body too large; too many calls (`Retry-After`); a second export while the caller's first runs (`1 export of yours is running, ...`) |
| 503, 504 | | Postgres out of reach or rows locked; statement stopped after 30 seconds |
| 500 | `something went wrong` | Server or schema fault; the server output has Postgres's code, words, detail, rule |

### Reading rows
`GET /<tier>/object-read/<table>` and the user reads take these query keys; answer `{"rows": [...], "after": "..." or null}`.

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
| `relation` | JSON list (Relation), 5 at most | None |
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

- An unreadable column cannot be answered, filtered or ordered by (400 `column 'email' cannot be read`). Deactivated rows are answered too: filter `["deactivated_at", "is null"]`.
- A board with a column per status: one read per status, sent together, each with its own `after`.

### Relation
`relation` adds another table's data to each row in the same call:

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

- The other table must be under the same route in `access.json`; only its readable columns are reached, else 400 `relation: table 'x' cannot be read`.
- Under `/my`, only the caller's own rows of the other table (its first `owner_column`): others' comments on the caller's task need the `/private` read or a project route.
- `users` here gives only its allowed columns, never a deactivated user except to an admin.
- `to` is looked up once per row, so it must start a btree index (`"on": "task_id, id"`, `where` null), a unique rule or the primary key of the other table; else 400 `relation: 'task_comment.task_id' has no index that starts with it, ...`, naming the index to add in `schema.json`.

### Group
`GET /<tier>/object-group/<table>` counts rows by column values (dashboards, filter choices).

```
GET /my/object-group/task?group=status,type&sum=amount&filter=[["deactivated_at","is null"]]
```

answers `{"rows": [{"status": 1, "type": 2, "count": 4, "amount_sum": 90}], "is_more": false}`, largest group first.

| Key | Value |
|---|---|
| `group` | Required: 1 to 3 columns, not JSON. A list column groups by its values (`group=tags`: each tag in use, counted) |
| `sum`, `avg`, `min`, `max` | One column each, adds `<column>_sum`, ...; `sum`, `avg` of a number column |
| `filter` | As for a read |
| `limit` | Groups: 100, at most 1000; `is_more` says some were left out |
| `owner` | `/my`, as for a read |

- No pages or `after`: narrow with `filter`. Reads every matching row; stopped after 5 seconds (504): on a large table set `cache` on the route.
- The table must be under the group route in `access.json` (its own entry).

### Writing rows
| Action | Route | Sent | Answer |
|---|---|---|---|
| Create | `POST /my/object-create/<table>` (also `/public`, `/admin`) | One row: `{"title": "Pay"}` | The row |
| Update | `PUT /my/object-update/<table>` (also `/admin`) | Key and changes: `{"id": 5, "title": "Paid"}` | The row now |
| Deactivate | `PUT /my/object-deactivate/<table>` (also `/admin`) | `{"id": [5, 6, 7]}` | `{"deactivated": 3}` |
| Activate | `PUT /admin/object-activate/<table>` | `{"id": [5, 6, 7]}` | `{"activated": 3}` |
| Delete | `DELETE /my/object-delete/<table>?id=5,6,7` (also `/admin`) | Nothing: ids in the query string | `{"deleted": 3}` |
| Import | `POST /admin/object-import-create/<table>`, `PUT /admin/object-import-update/<table>`, `POST /admin/object-import-delete/<table>` | CSV body (`Content-Type: text/csv`), first line the columns | `{"created": 900}` |
| Export | `GET /<tier>/object-export/<table>` | A read's `column`, `filter`, `order`, `limit` | CSV of every row found |

- A body takes the table's columns except `id`, `created_at`, `created_by_id`, `updated_at`, `updated_by_id`, the two deactivation columns, and `blocked_column`. Not sent: default on create, unchanged on update; `null` writes null; text never empty or only spaces.
- `{"obj_list": [{...}, {...}]}` on create or update: 1 to 100 rows naming the same columns, all or none; answers the list; a refusal names its row (`obj_list row 2: ...`).
- Create and update answer the row as the tier's `object-read` entry shows it; if the table is not under that read route, only `{"id": 5}`.
- `created_by_id`: the caller on `/my` and `/admin`, empty on `/public`. `updated_by_id`: whoever changed it.
- On `/my`, update, deactivate and delete reach only the caller's rows (`owner=` picks the column); another's row is 404 `row not found`.
- Ids: 1 to 100, each once, all or none: if one is missing, not the caller's, or (deactivate/activate) already in that state, nothing changes (404 `1 of 3 rows not found: nothing is deleted`, `1 of 3 rows not found or already deactivated: nothing is changed`).
- Deactivate writes `deactivated_at` (and `deactivated_by_id` if present); activate clears both.
- Export (and `POST /admin/query-export`): one at a time per caller (the user, or the address without a token), 4 at once on a server (503 past it); one whose caller stops reading for 20 seconds is ended.
- Import: all or none, 100,000 rows and 50 MB at most. Create: one row per line. Update: each line names its row by key and sets the other columns. Delete: the key alone. A bad line is named (400 `line 3: ...`).

### Buffered create
For many low-value rows (events, readings): `POST /<tier>/object-create/<table>?mode=buffer` answers `"buffered"` at once (no row, no id); rows are written together shortly after.

- Only where the table's entry under that create route has `buffer_rows` (`{"event": {"blocked_column": [], "buffer_rows": 500}}`), else 400. One row or `obj_list`.
- Written when `buffer_rows` rows wait, and every 5 seconds (`constant_object_buffer_flush_sec`). `created_at` is the write time.
- Refused on arrival like any create: a column not taken, a wrong kind, a missing or `null` `is_not_null` column without default (400 `'title' cannot be null`).
- Refused at write time (a `check`, `unique`, missing `parent`, unreadable value): that row alone is dropped, said only in the server output (`electron: buffer: a row of 'event' cannot be written and is left out: ...`). Do not buffer rows whose refusal the caller must hear of.
- At most 100,000 rows wait; beyond (database out of reach) a create answers 503. On stop waiting rows are written; a killed server loses at most the last 5 seconds.

## Security checklist for a project
Check before the first user.

| Risk | Do |
|---|---|
| `POST /my/object-create/{table}` takes rows from every logged-in user | List only tables any user may add to (own task, comment). Shared tables (catalog, settings) are created by `/admin/object-create` or a project route |
| A foreign column sent by a user (`project_id`, `assigned_to_id`) is not checked: `parent` only says the row exists | Block it on create and update and set it in a project route that checks, or accept it |
| An owner may change every unblocked column of their row | Block on `PUT /my/object-update/{table}` what they must not move: a status others set, a price, other owner columns |
| `GET /private/object-read/{table}` answers every row to every logged-in user | For rows some may see (tenant, team) use `/my` or a project route, and leave the table out there |
| `GET /private/user-read` shows every active user; `POST /my/message-send` reaches anyone by id | Where users must not see or reach each other, switch them off with the other `/my/message-...` routes |
| A column added to `users` | List under `PUT /my/profile-update` only if users may set it themselves; never what decides access |
| `config_signup_role` | Only the ordinary role; staff roles come from an admin (`/admin/user-create`, `/admin/user-role-update`) |
| A logout, deactivation, or changed password, role or permissions ends earlier access tokens on `token` routes at once only on the server that made the change (in memory; not shared between instances, forgotten by a restart); elsewhere when the token ends (1 hour) | `"user_check_mode": "postgres"` where it must hold at once everywhere (one read per call), or shorten `constant_access_token_expire_sec` |
| A project route decides its own rows | `:caller` in the `WHERE` of every statement on user data, and a `LIMIT` |
| `/public` routes, `static/`, `meta.json` are open to anyone | A `rate_limit` on each `/public` route; nothing private in files or `meta.json` |
| Behind any reverse proxy, even on the same host, every request looks local unless `config_is_behind_proxy=true`: rate limits count the proxy, and PgWeb (which connects to any address the host reaches) opens to callers | `config_is_behind_proxy=true` behind every proxy |
| `POST /signup` answers 409 `username already exists` for a taken name: who has an account can be learned, at its rate limit (by design) | Keep the `rate_limit` on `/signup`; `config_signup_role` `none` where accounts are private |
| `GET /my/message-inbox` shows each conversation partner's `name` | Nothing private in `users.name`, or switch the message routes off |
| Electron's table `test` is under its object routes (the private export ships on) wherever `access.json` does not write that route | In production write each object route in `access.json` with only the project's tables |
| Electron caps no open connections and gives a body up to 330 seconds to arrive | Run behind a proxy that limits connections and slow requests |

## Upgrading
Project files change only when a major version says so, in its `CHANGELOG.md` entry; a major version may also change what a program uses.

Files only:
1. `cargo install --git https://github.com/atom36942/electron --tag <new> electron`: replaces the installed one (another tag needs no `--force`; the same tag again is skipped unless `--force`).
2. Read the new version's `CHANGELOG.md` entry and `electron guide`; change the files it names.
3. `electron schema-plan` in the project's folder: what the start will change in the database.
4. `electron`; `GET /info` answers the new `version`.

With code:
1. Change `tag` of `electron` in `Cargo.toml`, then `cargo update -p electron`.
2. Read the `CHANGELOG.md` entry; change the files and code it names.
3. `cargo run --release -- schema-plan`.
4. `cargo run --release`; `GET /info` answers the new `version`.

Two versions on one machine (a project pinned to an older one): `cargo install --git https://github.com/atom36942/electron --tag <old> --root <dir> electron`, then run `<dir>/bin/electron` in that project's folder.

From 4.x to 5.0.0 no project file changes, except:
- `is_token` set to `false` on `POST /my/message-send`, `PUT /my/message-mark-read` or `DELETE /my/message-thread-delete` stops the start (they use `:caller`): switch the route off (`is_active`) instead.
- With `config_is_read_only=true`: start a writing server on 5.0.0 first; it creates `electron_refuse`, which a read-only start checks for.
- Callers of routes in SQL: values are now checked against their datatype before the statement runs, in Electron's words (Inputs): `"amount": "5"` in a body, and `05`, `NaN`, `yes` in a query string, are refused; a list holds no null.

Nothing a program used changed. What callers of Electron's routes see differently, and earlier versions: `CHANGELOG.md` (https://github.com/atom36942/electron/blob/main/CHANGELOG.md).
