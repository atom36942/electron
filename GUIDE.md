# Building a project on Electron

Read by the agent that builds a project. It is packed in the program, so it is true of the version installed: `electron guide` prints it. `electron core` prints Electron's own tables, routes and access rules, and the statements of its routes in SQL, which this guide refers to and does not repeat.

## What a project is
A folder of files. Electron is installed apart from it and is never copied into it. There are two kinds of project, and the files are the same in both:

| Kind | What it adds | How it is started |
|---|---|---|
| Files only | Tables, routes in SQL, pages | The program `electron`, in the project's folder |
| With code | The same, and routes in code, jobs and settings of its own, written in Rust | The project's own program, which starts Electron as a library (see A project with code) |

Start with files only. Add code when a route needs what Postgres cannot do.

| File | What it holds | Empty |
|---|---|---|
| `.env` | The eight settings, the constants it tunes, and the settings of its own (`app_...`) | never |
| `schema.json` | The project's tables and what it adds to Electron's tables: everything here becomes SQL | `{"extension": [], "table": {}, "extend": {}, "sql": {}}` |
| `meta.json` | Everything else: the words for the codes its columns hold (`label`) and any key of its own; `GET /info` sends it whole | `{"label": {}}` |
| `api.json` | A route of Electron's it changes; a route of its own | `{}` |
| `access.json` | Which tables each route reaches, and which columns | `{}` |
| `sql/` | One file per route in SQL | no folder |
| `static/` | Its pages and every other static file | no folder |
| `Cargo.toml`, `src/` | Only in a project with code: its program | not there |
| `AGENTS.md` | "Run `electron guide` and follow it", then the project's own notes | |

## Rules
- Postgres first: the data, its types, rules, filters and sums are Postgres's. A project has no other store and no other server.
- Use what Electron gives before writing anything: login, users, the object routes (read, group, export, create, update, deactivate and activate, delete, import of any table), messages, the log. A route of the project's own is written only when no route of Electron's does the job, in SQL when one statement does it, in code only when it cannot.
- Every route has exactly one entry in `api.json`, and is checked by it before its work runs (see Routes). This holds for a route in code too.
- One way to do each thing. Every key of every file is written, even when empty (`null`, `false`, `[]`, `{}`); an unknown or missing key stops the start, and so does a key written twice in one object. The four JSON files are always there.
- A project never changes what Electron holds: its tables' columns, its guards, a route's work, a route's id. What is needed and not there is asked of Electron and comes with a version. Do not work around it. What `electron core` prints is read, never copied into a project: a `schema.json` that is Electron's own stops the start.
- Anything wrong in any file stops the start with a message that names it. Run `electron schema-plan` before a start: it shows what the start would change in the database and changes nothing. `schema-plan`, `guide` and `core` are the only commands.
- A change to any file is seen at the next start.
- Names (tables, columns, checks, the entries of `sql`, the files of `sql/`, inputs, `code`, settings, jobs) are lowercase letters, digits and `_`, starting with a letter; a table, column or check name is 63 characters at most.
- Users are never deleted, only deactivated. `users` and `log_api` are never written through an object route: `users` has its own routes.
- Never start a project against a real database to try something: use a throwaway local one.

## Settings (`.env`)
One `key=value` per line, no quotes. The eight `config_*` keys are all mandatory, and none is empty. A `constant_*` key is optional, and only one of the names of the second table. An `app_*` key is accepted only when the project's program declares it, and is then mandatory (see Settings of the project's own). Any other key stops the start, and so does a key written twice. With no `.env` file the same keys are read from the process environment (how a host passes them).

| Key | Value |
|---|---|
| `config_postgres_url` | `postgres://user:password@host:5432/database`; `?sslmode=require` for a database in the cloud |
| `config_token_secret_key` | 32 or more characters; signs the login tokens |
| `config_root_user_password` | 8 or more characters; the password of the user `admin` (id 1, role 1) |
| `config_is_read_only` | `false`; `true` only on a read replica: nothing is written, and the schema is only checked against the database. `false` on a database that is read-only stops the start |
| `config_signup_role` | The roles anyone may sign up as (`2`, or `2,3`), each 2 or more and once; `none` |
| `config_is_behind_proxy` | `true` behind a proxy (Azure, nginx), else `false` |
| `config_cors_origin` | `none`, `*`, or the origins whose pages may call from a browser, comma separated, each once: `http://` or `https://` with its host and no path (`https://app.example.com`) |
| `config_root_page` | What `/` shows: `none`, `api`, `pgweb`, `monitor`, or a page of the project |

The port is 3000, or the environment variable `PORT` (1 to 65535).

A constant of Electron that a deployer may tune is an optional line. Not written, its default holds. Written, it is a whole number within its range, else the start stops and names it. Write one only when the project needs another value.

| Key | Default | Range | What |
|---|---|---|---|
| `constant_log_retention_day` | 30 | 1 to 3650 | Days a row of `log_api` is kept |
| `constant_access_token_expire_sec` | 3600 | 300 to 86400 | Seconds an access token lasts |
| `constant_refresh_token_expire_sec` | 2592000 | 86400 to 31536000 | Seconds a refresh token lasts |
| `constant_read_limit_default` | 100 | 1 to 10000 | Rows a read answers when it names no `limit`; never above the next |
| `constant_read_limit_max` | 1000 | 1 to 10000 | The most rows a read's `limit` may ask for |
| `constant_export_row_max` | 1000000 | 1 to 10000000 | The most rows of one exported file |
| `constant_object_buffer_flush_sec` | 5 | 1 to 60 | Seconds between two writes of the rows created with `mode=buffer` |
| `constant_static_mb_max` | 64 | 1 to 512 | MB the files of `static/` may hold together |
| `constant_postgres_pool_size_max` | 32 | 32 to 512 | Connections of the pool; more only serve transactions, exports and slow reads |
| `constant_route_file_mb_max` | 10 | 1 to 100 | MB the file a route of the project's own takes as its body may hold |

Every other value of Electron is fixed. The start prints a line for each constant that is not its default.

## Tables (`schema.json`)
At every start the database is made to match the file: what is missing is added, and no table or column is ever removed.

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

- `table`: the project's own tables, each whole. A table of Electron's written here stops the start.
- `extend`: what is added to a table of Electron's (`users`, `message`, `log_api`, `test`): columns, unique rules, indexes, checks, each a list of only what is added (a column Electron has, written again, stops the start).
- `extension`: Postgres extensions the project's own indexes and rules need (`pg_trgm` for a fast "contains" search, `btree_gist` for an exclusion rule). Electron needs none. On a hosted database an admin may have to allow one first.
- Datatypes: `text`, `smallint`, `integer`, `bigint`, `numeric`, `double precision`, `boolean`, `date`, `timestamptz`, `jsonb`, `uuid`, `text[]`, `integer[]`, `bigint[]`.
- `default` is SQL text (`"now()"`, `"1"`) or `null`. `identity` is `"always"`, `"by_default"` or `null`; an identity column is `smallint`, `integer` or `bigint`, with `is_not_null: true` and `default: null`. `old_name` renames a column: write the previous name once.
- Columns no caller ever sends, filled by the database or Electron when the table has them: `id`, `created_at`, `created_by_id`, `updated_at`, `updated_by_id`. Give a table the ones it needs, written as in the example (`updated_at` and `updated_by_id` are a nullable `timestamptz` and `bigint`).
- `deactivated_at` (`timestamptz`) and `deactivated_by_id` (`bigint`): a table whose rows are switched off and on has the first, and the second when who did it is kept. Only the deactivate and activate routes write them. `deleted_at` and `deleted_by_id` are refused: a delete removes the row.
- A column of `primary_key` has `is_not_null: true`. A table written through the update, deactivate, activate or delete routes, or an import that updates or deletes, needs a one-column primary key.
- `is_update_disabled` and `is_delete_disabled`: `true` makes Postgres refuse every update, or every delete, of the table (a log). Such a table is not written under a route that updates, deactivates or activates, or deletes, and one that is never deleted from has no `parent`.
- Refused at the start: a column that exists with another datatype, null rule or identity; a primary key other than the one the database has; a new `is_not_null` column without a default on a table that has rows; two unique rules or indexes written alike; a `default`, an `on` or a `where` Postgres does not take; a unique rule, a check or a parent that rows already there break; a foreign key of the database that has a parent's name (`<table>_<column>_parent`) and was not made by Electron.

| Rule of a table | Written | What it does |
|---|---|---|
| `unique` | `{"column": ["code"], "where": null}` | No two rows hold the same values in the columns: 409 `already exists: <table>_<columns>_unique`. With `where` (a condition in SQL) it holds only among the rows that meet it: above, one title a user among their tasks that are on |
| `index` | `{"method": "btree", "on": "created_at desc", "where": null}` | `method`: `btree`, `gin`, `gist`, `hash`, `brin`. `on` is what SQL writes inside the index's brackets (`"lower(email), role"`, `"title gin_trgm_ops"`) and nothing more. `where` is `null`, or the condition of the rows a partial index holds (`"status = 1"`) |
| `check` | `{"name": "task_status_known", "sql": "status in (1, 2)"}` | A row that fails it is refused: 400 `check failed: <name>` |
| `parent` | `{"column": "task_id", "table": "task"}` | The rows belong to a row of another table: a key no row has is refused (400 `no such parent row: <table>_<column>_parent`), and the rows are removed with the row they belong to. Never write a trigger or a second call to delete children. The column needs a btree index that starts with it (`where` null), and the other table a one-column primary key of the same datatype |

### What the keys cannot say (`sql`)
`sql` maps a name to SQL of the project's own, for what no key above expresses: an exclusion rule, a range, a generated column, a view. This one forbids two bookings of a room at the same time (the table `booking` is written under `table` as usual):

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

- When it runs: at every start, last. First the tables, columns, checks and parents, then the unique rules and indexes, then every entry of `sql` in the order of their names, all in one transaction. So an entry may lean on any table, unique rule or index of the file (`ON CONFLICT (code) DO NOTHING` for rows a project starts with).
- It runs again at every start, so it must be safe to run again: `CREATE OR REPLACE`, `IF NOT EXISTS`, `ON CONFLICT DO NOTHING`, or the `DO $$ ... IF NOT EXISTS ... $$` form above.
- An entry Postgres refuses stops the start, named, with Postgres's words. No entry of `sql` is applied then; the tables and indexes of the file are. `schema-plan` lists the entries and does not try them.
- What an entry made is not removed when the entry is: drop it in another entry.
- Electron knows only what the keys say. A column of another datatype (a range, a generated column) is not a column of `schema.json`: the object routes neither read nor write it, so it is reached by a route of the project's own. A rule made here still guards every write: an exclusion rule answers 409 `conflicts with another row: <its name>`, a trigger's `RAISE` 400 with its words.
- A trigger only guards. What happens when a row is written (a second row, a sum kept up to date) is a route of the project's own, in one statement.

## Everything else (`meta.json`)
What is not a table (`schema.json`), a route (`api.json`) or who reaches what (`access.json`) is a key of this file, so a project never needs one more file. `GET /info` sends the whole file as `meta`, so a page reads anything written here with no route of the project's own.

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

- `label` is Electron's key, always written (`{}` for none): the word for each code a column holds, by table and column. A code is stored as a number (`smallint`), never as its word, and no page writes the words itself. The column must be there and hold whole numbers (`smallint`, `integer`, `bigint`); it may be a column of Electron's (`users.role`), but a code Electron already names (`users.role` 1, `Admin`) is not written again: that stops the start.
- Every other key is the project's own, any JSON: a list for a dropdown, a limit, a switch. To give a page something new, add a key here. Electron does not read it. The file is 1 MB at most.
- `GET /info` answers, to anyone, `version`, `signup_role`, `permission` and `meta`: the file as written, its labels laid on Electron's. A page reads `message.meta.label.task.status` and `message.meta.country`. Nothing secret goes in the file.
- An empty project writes `{"label": {}}`. Nothing here changes the database.

## Who reaches what (`access.json`)
A table is reached only by the routes it is written under. A route written here takes the place of Electron's entry for that route, whole (`electron core` shows Electron's; keep the parts still wanted).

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

Under a route, each table has these keys:

| Key | Where | Meaning |
|---|---|---|
| `blocked_column` | Every table (but `users` where the next key applies). Always written, `[]` for none | A block list: these columns are never answered on a read and refused when sent on a write (400 `'<column>' is not accepted`). Every other column is open, one added later too. A delete, a deactivate and an activate take no column: `[]` |
| `allowed_column` | Only `users`, under the routes of the next table | An allow list: the only columns answered or taken. A column added to `users` is closed there until it is written |
| `owner_column` | Every table under a `/my` read, group, export, update, deactivate or delete. Mandatory there with one column or more, refused elsewhere | The `bigint` columns that hold whose row it is (`["created_by_id", "assigned_to_id"]`). A row is the caller's when the column used holds their id: the first, or the one the caller names with `owner=` |
| `buffer_rows` | Optional, a table under a create route | The table may be created with `mode=buffer`, and this many rows waiting are written at once (1 to 10000). See Buffered create |

`users` is the one table written both ways:

| `users` written under | It names | What that means |
|---|---|---|
| `GET /public/user-read`, `GET /private/user-read` | `allowed_column` | What others see of a user. As shipped: nothing without a token (the route is off), and `id`, `username`, `name` to a logged-in user |
| `GET /public/object-read/{table}`, `GET /private/object-read/{table}`, `GET /my/object-read/{table}` | `allowed_column` | What a `relation` shows of another user (a task's maker). Not written: no relation reaches `users` there |
| `PUT /my/profile-update`, `PUT /admin/user-update` | `allowed_column` | The columns the route takes. As shipped `name`, `email`, `mobile`, and for an admin also `parent_id`. Never `username`, `password`, `role`, `permissions`, `deactivated_at`, `deactivated_by_id`, `deactivated_reason` (each has its own route), nor a column Electron fills (`id`, `created_at`, `created_by_id`, `updated_at`, `updated_by_id`, `password_changed_at`, `session_ended_at`, `last_active_at`) |
| `GET /my/profile`, `GET /admin/user-read`, `GET /admin/object-read/{table}` | `blocked_column` | The caller's own row, and an admin's reads: every column but the blocked. `password` is always blocked |

- A column added to `users` under `extend` is therefore shown to no other user and changed by nobody, the user themselves included, until the project writes it in a list. Before writing it under `PUT /my/profile-update`, ask whether a user may set it for themselves (a company, a plan, a level: no).
- Deactivated users are not answered to others, unless `deactivated_at` is among the `allowed_column` of a user read: then every user is answered, and the page leaves the deactivated out with `["deactivated_at", "is null"]` where it wants only the active (a list to pick an assignee from) and keeps them where it shows a name on old work.
- `users` is never written under an object write, group or export route (it has its own routes), and `log_api` never under an object write.
- Only a route that reaches a table through this file takes an entry: the object routes, the user reads, `GET /my/profile` and the two updates of `users` (`electron core` shows each). Any other key stops the start, and so does a table or a column `schema.json` does not have, a column listed twice, and another table than `users` under `GET /my/profile` or an update of `users`. `users` is always written under `GET /private/user-read`, `GET /admin/user-read`, `GET /my/profile` and the two updates.
- The `/public/object-...` routes are switched off as Electron ships them. Switch one on in `api.json` (`{"is_active": true}`) only when anyone without a login must reach a table, and write that table under it here.
- There is no `/my/object-activate`: only an admin switches a row on again, as for a user.

### Who may call, and who may see a row
| Tier | Who may call (`api.json`) | Which rows |
|---|---|---|
| `/public` | Anyone, no token | Every row of the table |
| `/private` | Any logged-in user | Every row of the table |
| `/my` | Any logged-in user | The caller's own: the rows whose owner column holds their id |
| `/admin` | A user whose `permissions` hold the route's id (`admin` holds them all) | Every row of the table |

- A role (`"role": [3]`) and a permission (`is_permission`) are set on a route, so they hold for every table written under it: whoever may call `PUT /admin/object-update/{table}` may change each of them. Who may call is never per table.
- The generic routes know only these three answers to "which rows": everyone's, my own, all. A rule that depends on another table (a member of the project, a user of the same company, a manager of the row's maker) is not one of them. Write it as a route of the project's own, in its SQL:

```sql
-- sql/project_task.sql: the tasks of a project, for its members alone
SELECT t.id, t.title, t.status FROM task t
WHERE t.project_id = :project_id AND EXISTS (SELECT 1 FROM project_member m WHERE m.project_id = t.project_id AND m.user_id = :caller)
ORDER BY t.id DESC LIMIT 100
```

- And then do not also write that table under a generic route that answers more (`GET /private/object-read/{table}` would answer every project's tasks to every user): leave it out of `access.json` there, or keep only the `/my` and `/admin` entries.

## Routes (`api.json`)
The rule for every route, Electron's own, a route in SQL and a route in code: it has exactly one entry in `api.json`, with every key written, and Electron checks each request against that entry before the route's work runs: is it active, the token, the role, the permission, the rate limit, the cache, the log. No route is served without an entry, and no entry is without its work: the start stops otherwise. What a caller may see or change inside the route (which rows) is the route's own work, written in its SQL or its code.

Every route of Electron's is there already (`electron core`), declared the same way as a project's: its entry names its work (`code`, a function of Electron's, or `sql`, a statement packed in the program) and what it takes (`input`). Write one only to change it, with only the keys that change:

```json
{
  "POST /public/object-create/{table}": {"is_active": false},
  "GET /private/object-read/{table}": {"cache": {"ttl_sec": 60, "is_per_user": false}},
  "POST /signup": {"rate_limit": {"limit": 5, "window_sec": 60}}
}
```

Every entry has the same thirteen keys. A route of the project's own writes them all; `null` where one does not apply.

| Key | Value |
|---|---|
| `id` | The route's number, used once. Electron's cannot be changed; the project's own are 1000 to 32767 |
| `is_active` | `false`: the route answers 404 |
| `is_token` | `true`: needs `Authorization: Bearer <access token>`. `false`: `role` and `user_check_mode` are `null` and `is_permission` is `false` |
| `role` | `null`, or the roles that may call it (`[2, 3]`), never `[]` |
| `is_permission` | `true`: the route's id must be in the user's `permissions` |
| `user_check_mode` | `null` without a token; `"token"` (no read; a change reaches the user at their next token); `"postgres"` (the user's row is read on every call; needed with `is_permission`) |
| `rate_limit` | `null`, or `{"limit": 60, "window_sec": 60}` per caller, each 1 or more |
| `is_log` | `true`: each call is one row of `log_api` |
| `cache` | `null`, or `{"ttl_sec": 60, "is_per_user": false}` on a GET, `ttl_sec` 1 to 86400; it ends only by its time. `is_per_user` is `true` on a `/my` route, and only where `is_token` is `true` |
| `sql` | The route's statement: a file of `sql/` without `.sql` (Electron's own are packed in the program, and are no files of that folder). `null` on a route in code |
| `code` | The route's function: the name it is registered under, a project's by its program. `null` on a route in SQL |
| `input` | The values a caller may send, and where each is sent (see Inputs); `{}` for none |
| `is_one_row` | On a route in SQL: `true` answers the first row (404 `not found` when none), `false` the list. `null` on a route in code |

- The last four say what the route does and takes: a project may not write them on a route of Electron's.
- A route of the project's own has exactly one of `sql` and `code`.
- The key is the method (GET, POST, PUT, DELETE), a space and the path. A path part is lowercase letters, digits, `-` and `_`, or the name of a value in braces (`/task/{id}/close`).
- The path is not under `/page/` or `/static/`, and is not one a route of Electron's could answer (`/my/object-read/task` is Electron's `/my/object-read/{table}`; `/my/{thing}` could be `/my/profile`). One path is written one way: `/task/{id}` and `/task/{task}` are the same path.

### Two ways to add a route
| | A route in SQL | A route in code |
|---|---|---|
| Its work | One statement that answers rows | A Rust function of the project's program |
| Needs | A file in `sql/` | A project with code |
| Use it for | Everything Postgres can do: reads, sums, joins, a write with its rules | What Postgres cannot do: a call to another system, a remote file, heavy processing, an answer that is a file |

SQL first. Both are checked by their entry in the same way, both take their inputs in the same way, and both are listed on the API page.

### A route in SQL
An entry and one statement in `sql/`. No code.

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

- In the statement `:name` is a value of `input` (null when not sent), `:caller` the caller's id, `:role` their role. A value is never written `$1`, and a `:name` that is not in `input` stops the start. A route that uses `:caller` or `:role` needs `is_token: true`, and `is_per_user: true` if it is cached; the start stops otherwise.
- `access.json` does not apply to it: the statement itself decides what a caller may see (`WHERE created_by_id = :caller`) and bounds its rows (`LIMIT`).
- It is one statement that answers rows (a `SELECT`, or a write with `RETURNING`), 64 KB at most. It is prepared at the start, so a statement Postgres does not take stops the start; so does an answered column of a datatype Electron does not write as JSON (a range, an interval): say what it is (`::text`, `::jsonb`). What Postgres refuses when it runs is answered as Electron's own routes answer it (see What is refused): a rule of a table by its name, a date that is none and a `RAISE` in Postgres's words.
- Every value is checked against its datatype before the statement runs (see Inputs), so the statement is never run with a text where a number belongs. It then reaches Postgres as the caller wrote it: a `numeric` keeps every digit.
- A statement refuses with a status and words of its own by calling `electron_refuse(code, 'message')`, a function Electron makes in every database. The code is 400, 403, 404 or 409, and the caller is answered that status with `{"status": 0, "message": "<the words>"}`. Without it a statement can only answer no row (`is_one_row`: 404 `not found`).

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

- Write the refusal exactly so: `AND (SELECT CASE WHEN <what is wrong> THEN electron_refuse(...) ... ELSE true END)`. Postgres evaluates the conditions of a `WHERE` in any order, and only for rows it reads. The `CASE` fixes the order (the first `WHEN` that holds refuses), and the `SELECT` in brackets around it is decided once, before any row is read or changed, also when the statement finds no row.
- Any other code, or a message that is null, is a mistake of the statement: it answers 500 `something went wrong` and the server's output names it. No status above 409 can be chosen.
- The words of a refusal are sent to the caller as written: put nothing there a caller must not read. A refusal undoes the whole statement, like any error.
- A statement of a route in code refuses the same way, through `Failure::postgres`.
- A `.sql` file no route names stops the start, and so does a file a route names that is not there.
- It answers JSON: its rows. An answer that is a file is a route in code.

### A route in code
An entry that names the function, and the function in the project's program (see A project with code).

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

- The function runs only after Electron has checked the request against the entry, and read and checked the inputs. It does not check the token or the role itself.
- `code` is the name the program registered the function under (`.route("report_import", route::report::import)`). Every `code` in `api.json` must be registered, and every function registered (each name once) must be named by exactly one entry: the start stops otherwise. Started by the program `electron`, which has no code, an entry with `code` stops the start.
- Which rows the caller may see or change is decided in the function, in each statement (`WHERE created_by_id = $1` with `call.user()`).
- A value arrives as its `input` says: `call.text`, `call.int`, `call.number`, `call.flag`, or `call.value` for a list or JSON. A value of the wrong kind is refused before the function runs (400 `'month' must be text`). Asking for a name that is not in `input`, or as another kind than its datatype, is a mistake in the program: that call answers 500 and the mistake is printed with its file and line.
- It answers `Answer::json(...)`, sent as `{"status": 1, "message": ...}`, or `Answer::file(bytes, content_type, Some("report.csv"))`, a download. It fails with `Failure::new(StatusCode::..., "why")`, sent as `{"status": 0, "message": "why"}`.
- A secret for another system is a setting of the project's own, read with `call.setting("app_storage_key")`. Never write one in the code or in `meta.json`.
- Take the connection (`call.postgres()`) when the database is needed and let it go before a slow call to another system: the pool is shared with every route. A statement is stopped after 30 seconds; never `SET` anything on the connection outside a transaction.
- A request that takes longer than 330 seconds, or whose caller leaves, is dropped where it waits: keep what belongs together in one transaction.

### Inputs (`input`)
The same for every route: a route in SQL, a route in code, and Electron's own. `input` maps each name to its datatype, whether it must be sent, and where it is sent, all three always written:

```
"input": {"id": {"datatype": "bigint", "is_required": true, "in": "path"}, "tags": {"datatype": "text[]", "is_required": false, "in": "query"}, "note": {"datatype": "text", "is_required": true, "in": "body"}}
```

| `in` | Where the value is sent | Rule |
|---|---|---|
| `"path"` | In the route's path | Exactly the names written in braces in the path (`/task/{id}/close`), each once and with `is_required: true` |
| `"query"` | In the query string | On any route |
| `"body"` | In a JSON body; a `file` is the body itself, as sent | Only on a POST or PUT route |

- `datatype` is one of the datatypes of `schema.json`, or `file`. A name is lowercase letters, digits and `_`, and never `caller` or `role`.
- A POST or PUT route may take some values in its query string and others in its body: each is taken only where its `in` says.
- One function reads what was sent for every route, and names every problem at once, joined by `; `, with 400: `'<name>' is required`, `'<name>' is not accepted` (a key that is not in `input`, or sent elsewhere than its `in` says), `'<name>' is sent twice` (in a query string), `'<name>' cannot be empty or only spaces` (a text in a JSON body), `the body has a character that cannot be stored (\u0000)`. In a JSON body `null` is not sent. A POST or PUT route without a file reads a JSON object; a body not sent is `{}`.
- Every value is checked against its datatype before the route's work runs, for a route in SQL and a route in code alike. One that is not of its kind answers `'<name>' must be a whole number` (or `text`, `a number`, `true or false`, `a list`, `JSON`), and one of the kind that is not of its datatype names it: `'<name>' must be a whole number (smallint)`.
- A value is written as JSON writes it, in a body and in a query string alike: a number as `5` or `1.50` (in a body never as a text, `"5"`), `true` or `false`, a list as `["a","b"]`. A `text` is taken as it is. A `date`, a `timestamptz` and a `uuid` are sent as text, and Postgres says what it cannot read (400, its words).
- A list (`text[]`, `integer[]`, `bigint[]`) is sent as a JSON list, in a body (`"tags": ["a", "b"]`) and in a query string (`tags=["a","b"]`), each of its values a text or a whole number, never null. A `jsonb` value is sent as JSON.
- A file: at most one input has the datatype `file`, with `"in": "body"`, on a POST or PUT route. The request's body is then the file's bytes as sent, with any content type, and every other value is in the query string or the path. It reaches a statement as a `bytea` value (`convert_from(:file, 'UTF8')`, `octet_length(:file)`) and a function as bytes (`call.file()`). It is 10 MB at most (`constant_route_file_mb_max`); a larger one answers 413. It is held in memory, and Electron stores it nowhere: the route does.
- An open body: on a route in code, the input named `*`, written `"*": {"datatype": "jsonb", "is_required": false, "in": "body"}`, says the JSON body may hold other keys than the ones named. The function reads them with `call.rest()`, each as it was sent (a `null` too), and checks them itself. Never beside a file. Electron's own routes use it where the keys are a table's columns (the object create and update routes, the two updates of `users`).

## A project with code
A project with code is a Rust program of its own. It names Electron as a library at a version, declares what it adds, and starts the server. Electron's own code stays closed: the program cannot change Electron's routes or the check in front of every route.

| Path | What it holds |
|---|---|
| `Cargo.toml` | The program, and Electron at a version |
| `src/main.rs` | What the project declares, then `start()` |
| `src/route/<subject>.rs` | The routes in code, one file a subject |
| `src/job/<name>.rs` | The jobs, one file each |
| The files of every project | `.env`, the four JSON files, `sql/`, `static/`, read from the folder the program is started in |

```toml
# Cargo.toml
[package]
name = "myproject"
version = "0.1.0"
edition = "2021"

[dependencies]
electron = { git = "https://github.com/atom36942/electron", tag = "v5.0.1" }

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

- Run it as Electron is run, in the project's folder: `cargo run --release`, and `cargo run --release -- schema-plan`, `-- guide`, `-- core` for the three commands.
- `electron::serde_json` and `electron::tokio_postgres` are the versions Electron is built with: use them and add neither to `Cargo.toml`. Any other crate the code needs (an HTTP client, a storage client) is the project's own dependency.
- The folder `example/` of Electron's repo is a whole small project with code: one route in SQL (which refuses in its own words), four in code (one with an open body), one job, one setting.

### Settings of the project's own
- A key of `.env` that starts with `app_` (`app_storage_key=...`), declared once by the program (`.setting("app_storage_key")`). A declared one that is missing or empty stops the start; so does an `app_` key that was not declared.
- Read with `call.setting("app_storage_key")` in a route and `job.setting(...)` in a job. Asking for one that was not declared is a mistake in the program, printed.
- Electron never prints, logs or sends a value: the start prints only the names, and `/info` does not have them. What a page may read goes in `meta.json` and is public.
- The program `electron` declares none, so any `app_` key stops it.

### Jobs
A job is a function that runs by itself: when the server listens, then every so many seconds.

```rust
// src/job/cleanup.rs
use electron::Job;

pub async fn run(job: Job) -> Result<(), String> {
    let postgres = job.postgres().await?;
    postgres.execute("DELETE FROM report WHERE created_at < now() - interval '2 years'", &[]).await.map_err(|error| error.to_string())?;
    Ok(())
}
```

- `.job("cleanup", 3600, job::cleanup::run)`: a name (each once), the seconds between the start of one run and the next (1 or more), the function.
- A job never runs twice at once. In one server the next run waits for the one in progress. Of several servers on one database one runs it at a time: each run first asks Postgres for the job's lock, and a server that does not get it skips that run. So every server tries at its own times, and a job may run more often than its seconds say when servers start at different times: write it so that running it again is harmless.
- A run that fails (`Err`) or crashes is printed (`electron: job cleanup: ...`), and the next run still happens.
- Jobs do not run when `config_is_read_only` is `true`.
- Asked to stop, the server starts no new run and gives a run in progress 30 seconds.
- A statement of a job is stopped after 30 seconds like any other. Work that is long does it in steps, or sets its own time inside a transaction (`SET LOCAL statement_timeout`).
- There is no clock time ("at 02:00"): a job that must run once a day checks in Postgres whether it already did.

### What the program may use
Everything is at the root of the crate `electron`. Nothing else of Electron is public. These names stay as they are within a major version.

| Name | What it is |
|---|---|
| `Project::new()` | A program that declares nothing yet. `electron` itself is `Project::new().start()` |
| `.setting(name)` | Declares a setting of the project's own (`app_...`) |
| `.route(name, function)` | Registers a route in code: `async fn(Call) -> Result<Answer, Failure>` |
| `.job(name, every_sec, function)` | Registers a job: `async fn(Job) -> Result<(), String>` |
| `.start()` | Starts the server and serves until it is asked to stop. It does not return |
| `Call::text(name)` | A `text`, `date`, `timestamptz` or `uuid` input as `Option<&str>`; `None` when not sent |
| `Call::int(name)` | A `smallint`, `integer` or `bigint` input as `Option<i64>`, within its datatype's range |
| `Call::number(name)` | A `numeric` or `double precision` input (or a whole number) as `Option<f64>` |
| `Call::flag(name)` | A `boolean` input as `Option<bool>` |
| `Call::value(name)` | Any input as `Option<&serde_json::Value>`: the way to read a list and `jsonb` |
| `Call::rest()` | The other keys of the JSON body, on a route whose `input` has `*`, as `&serde_json::Map<String, serde_json::Value>`; empty on any other |
| `Call::file()` | The body of a route with a `file` input as `Option<&[u8]>`; `None` when empty |
| `Call::user()` | The caller as `Option<&User>`: `Some` exactly when the entry has `is_token: true` |
| `Call::setting(name)` | A declared setting as `&str` |
| `Call::postgres()` | A connection of Electron's pool as `Result<Postgres, Failure>` (503 when Postgres is out of reach) |
| `User` | The caller: `id` (`i64`), `role` (`i16`), `permissions` (`Vec<i32>`) |
| `Postgres` | A connection: a `tokio_postgres::Client` (`query`, `execute`, `transaction`). It returns to the pool when dropped |
| `Answer::json(message)` | `{"status": 1, "message": message}` from anything `serde` writes as JSON |
| `Answer::file(bytes, content_type, name)` | The bytes as they are. With `Some(name)` it is a download, never kept by the cache |
| `Failure::new(code, message)` | `{"status": 0, "message": message}` with the HTTP code |
| `Failure::postgres(error)` | What Postgres refused, as every route answers it (see What is refused): a rule of a table by its name, a wrong value or a `RAISE` in its words; anything else 500, printed whole |
| `StatusCode` | The HTTP codes (`StatusCode::BAD_REQUEST`) |
| `Job::setting(name)`, `Job::postgres()` | The same two for a job; `postgres()` fails with a `String` |
| `serde_json`, `tokio_postgres` | The two crates, as Electron is built with them |

### Building it for a server
A project that is files only installs the program and copies its files:

```dockerfile
FROM rust:1 AS build
RUN cargo install --locked --git https://github.com/atom36942/electron --tag v5.0.1 --root /out electron

FROM debian:stable-slim
COPY --from=build /out/bin/electron /usr/local/bin/electron
WORKDIR /app
COPY schema.json meta.json api.json access.json ./
COPY sql ./sql
COPY static ./static
CMD ["electron"]
```

A project with code builds its own program (here named `myproject` in `Cargo.toml`):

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

- Leave out the `COPY` of a folder the project does not have. No `.env` goes into the image: the host passes the settings as environment variables, and the port as `PORT`.
- Electron needs nothing else in the image. Code that calls another system over HTTPS may need the system's certificates (`ca-certificates`).

## Static files and pages (`static/`)
- To add a static file, put it in `static/`: it is sent at `/static/<its path>` to anyone, with no login, so nothing private goes there. `static/logo.png` is `/static/logo.png`; `static/data/city.csv` is `/static/data/city.csv`.
- Kinds served: `html`, `css`, `js`, `mjs`, `json`, `map`, `txt`, `csv`, `svg`, `png`, `jpg`, `jpeg`, `gif`, `webp`, `ico`, `woff2`, `woff`, `ttf`. Another kind stops the start.
- A page is a static file with a short address: `/page/<name>` is `static/<name>.html`, or the `index.html` of a folder `static/<name>/` (the folder's name is the page's). Use the folder form when a page has its own scripts and styles. A page's name is lowercase letters, digits, `-` and `_`.
- A page links its own files by their `/static/` address, never by a relative link: `<script src="/static/task/app.js"></script>`.
- A page loads code, styles, fonts and images only from the server itself (Electron sends every page a `content-security-policy`): put a library's file in `static/`, a link to a CDN is blocked by the browser. Its calls (`fetch`) may go to any address.
- A page calls the routes on its own address. It keeps the access and refresh tokens, sends the access token as `Authorization: Bearer ...`, and on a 401 renews with `POST /token-refresh`. To log out it calls `POST /my/logout`, then forgets its tokens, whatever the answer.
- A page reads `GET /info` first: the version, the signup roles, the permissions and `meta` (see Everything else).
- What an admin does to a user is one route a job, each with its own permission: `/admin/user-update` (profile), `/admin/user-username-update`, `/admin/user-password-update`, `/admin/user-permission-update` (the whole list of route ids), `/admin/user-role-update`, `/admin/user-deactivate` (with a `reason`), `/admin/user-activate`, `/admin/user-logout` (ends the user's sessions). A role is which set of users someone belongs to and rarely moves; permissions are what they may do inside it. A user's own are apart the same way: `/my/profile-update`, `/my/username-update`, `/my/password-update`. A project that hands out the logins itself switches `/my/username-update` off in `api.json`.
- A page serves one role and sends it itself at signup and login; the user never types a role.
- Files are read once at the start and kept in memory: at most 5 MB a file, 64 MB and 2000 files together, folders 8 deep. A page named as one of Electron's (`api`, `pgweb`, `monitor`), a page written both as a file and as a folder, and a link in place of a file each stop the start.

## Calling the routes
`/page/api` lists every route, the project's too, with what each takes and a runner to try it. Read it before writing a call.

- Every answer is `{"status": 1, "message": ...}` when it worked and `{"status": 0, "message": "<why>"}` when not, with the HTTP code.
- `POST /signup` and `POST /login` take `username`, `password`, `role` and answer an access token (1 hour) and a refresh token (30 days).
- `POST /my/logout` ends the caller's sessions and answers `"logged out"`: every refresh token made before it is refused at `/token-refresh` (401 `logged out: log in again`), as after a password change (401 `password changed: log in again`). An access token made before it is refused at once on a route with `user_check_mode` `postgres`, and lives until it ends (1 hour at most) on a route with `token`. A token made up to 5 seconds before the logout still passes (the server's clock and the database's differ). `PUT /admin/user-logout` (`{"id": 7}`) does the same to another user.

### What is refused
The same from every route: Electron's own, a route in SQL, and a route in code through `Failure::postgres`.

| Code | Message | When |
|---|---|---|
| 400 | `'<name>' is required`, `'<name>' is not accepted`, `'<name>' is sent twice`, `'<name>' must be a whole number`, `'<name>' cannot be empty or only spaces` | What was sent is not what the route's `input` takes (see Inputs); every problem is named |
| 400 | `check failed: <check>` | A `check` of the table |
| 400 | `'<column>' cannot be null` | An `is_not_null` column left empty |
| 400 | `no such parent row: <table>_<column>_parent` | A `parent` column names a row that is not there |
| 400 | Postgres's own words | A value that is not its column's datatype; a trigger's or a statement's `RAISE` |
| 400, 403, 404, 409 | The statement's own words | A route of the project's own that refuses with `electron_refuse` (see A route in SQL) |
| 401 | `token missing`, `token invalid`, `token expired` | Renew with `POST /token-refresh`, or log in |
| 403 | `role not allowed`, `permission missing`, `account deactivated`, `nothing is written here (config_is_read_only)` | |
| 404 | `row not found`, `route is switched off`, `route not found` | A row of another user answers like a row that is not there |
| 409 | `already exists: <unique rule>`, `username already exists` | A `unique` rule |
| 409 | `conflicts with another row: <rule>` | An exclusion rule made in `sql` |
| 413, 429 | | A body too large; too many calls (`Retry-After` says when) |
| 503, 504 | | Postgres out of reach or the rows locked; a statement stopped after 30 seconds |
| 500 | `something went wrong` | A fault of the server or the schema. The server's output has Postgres's code, words, detail and rule |

### Reading rows
`GET /<tier>/object-read/<table>`, and the user reads (`/private/user-read`, `/admin/user-read`), take the same keys in the query string and answer `{"rows": [...], "after": "..." or null}`.

```
GET /my/object-read/task?column=id,title,status&filter=[["status","in",[1,2]],["title","ilike","%pay%"]]&order=status,id desc&limit=50
```

| Key | Value | Not sent |
|---|---|---|
| `column` | Names, comma separated | Every column the route may read |
| `filter` | A JSON list of conditions; every one must hold | Every row |
| `order` | `column` or `column desc`, comma separated; not a list or JSON column | The table's key, descending (the newest first) |
| `limit` | 1 to 1000 | 100 |
| `after` | The `after` of the answer before, as it came | The first page |
| `relation` | A JSON list of relations (see below), 5 at most | None |
| `owner` | Only on `/my`: one of the table's `owner_column` | The first of them |

- Pages: send `after` back for the next page; it is `null` on the last. There is no page number and no total: page 500 costs what page 1 does. An order should start with an indexed column.
- A condition is `["column", "operator", value]`, the value as JSON. A group is `{"or": [conditions]}` or `{"and": [conditions]}` and may hold groups: `[["status","=",1],{"or":[["title","ilike","%pay%"],["tags","contains",["urgent"]]]}]`. At most 20 conditions, and 1000 values in one list.

| Operator | Value | Columns |
|---|---|---|
| `=`, `!=`, `>`, `>=`, `<`, `<=` | One value: `["status", "=", 1]`, `["created_at", ">=", "2026-01-01"]` | Any but a list or JSON column |
| `in`, `not in` | A list: `["id", "in", [1, 2, 3]]` | The same |
| `between` | A list of two, both included: `["created_at", "between", ["2026-01-01", "2026-02-01"]]` | The same |
| `like`, `ilike` | A pattern with `%`: `["title", "ilike", "%pay%"]` (`ilike` ignores case) | `text` |
| `is null`, `is not null` | None: `["deactivated_at", "is null"]` | Any |
| `contains` | A list, all of whose values the column holds: `["tags", "contains", ["a", "b"]]`; for `jsonb`, a JSON value: `["metadata", "contains", {"plan": "pro"}]` | A list column, `jsonb` |
| `overlap` | A list, one of whose values the column holds: `["tags", "overlap", ["a", "b"]]` | A list column |

- A column the route may not read cannot be answered, filtered on or ordered by (400 `column 'email' cannot be read`). A row that is switched off is answered like any other: send `["deactivated_at", "is null"]` for the rows that are on.
- A board with one column a status is one read a status, all sent together (`filter=[["status","=",1]]`, each with its own `after`).

### Relation
`relation` brings into each row something of another table, in the same call: a task's maker, its last comments, how many it has.

```
GET /private/object-read/task?relation=[{"table":"users","from":"created_by_id","to":"id","take":"row","column":"id,name"},{"table":"task_comment","from":"id","to":"task_id","take":"rows","limit":3},{"table":"task_comment","from":"id","to":"task_id","take":"count"}]
```

answers rows like `{"id": 5, "title": "Pay", "users": {"id": 7, "name": "Asha"}, "task_comment": [{...}, {...}], "task_comment_count": 12}`.

A relation is `{"table", "from", "to", "take"}`: the other table, the column of this table, the column of the other table it is matched with (the same datatype), and what is taken.

| `take` | Also takes | Key added to the row | Its value |
|---|---|---|---|
| `row` | `column` (names, comma separated) | `<table>` | The one row found, or `null` |
| `rows` | `column`; `limit` (10, at most 100) | `<table>` | A list, the newest first |
| `count` | | `<table>_count` | How many |
| `sum`, `avg`, `min`, `max` | `of`, the column (a number for `sum` and `avg`) | `<table>_sum`, ... | That value |

- The other table must be written under the same route in `access.json`, and only the columns it may read there are reached. Not written: 400 `relation: table 'x' cannot be read`.
- Under `/my` a relation brings only the caller's own rows of the other table (by that table's first `owner_column`). So a relation there cannot show the comments other users wrote on the caller's task: that is a route of the project's own, or the `/private` read.
- `users` under an object read is only what a relation may bring: the columns allowed there, and never a deactivated user except for an admin.
- Index the `to` column (`"on": "task_id, id"`): it is looked up once for each row.

### Group
`GET /<tier>/object-group/<table>?group=status` counts the rows by the values of columns: a dashboard's numbers, the choices of a filter.

```
GET /my/object-group/task?group=status,type&sum=amount&filter=[["deactivated_at","is null"]]
```

answers `{"rows": [{"status": 1, "type": 2, "count": 4, "amount_sum": 90}], "is_more": false}`, the largest group first.

| Key | Value |
|---|---|
| `group` | Required: one to three columns. A list column is counted by the values its lists hold (`group=tags`: every tag in use, with how many times); not a JSON column |
| `sum`, `avg`, `min`, `max` | Each one column; it adds `<column>_sum`, ... to every row. `sum` and `avg` of a number column |
| `filter` | As for a read |
| `limit` | How many groups: 100, at most 1000. `is_more` says some were left out |
| `owner` | On `/my`, as for a read |

- Groups have no pages: there is no `after`. Narrow them with `filter`.
- It reads every matching row and is stopped after 5 seconds (504). On a large table give the route a `cache` in `api.json`.
- A table is grouped where it is written under the group route in `access.json`, which is its own entry.

### Writing rows
| Action | Route | Sent | Answer |
|---|---|---|---|
| Create | `POST /my/object-create/<table>` (also `/public`, `/admin`) | One row: `{"title": "Pay"}` | The row |
| Update | `PUT /my/object-update/<table>` (also `/admin`) | The key and what changes: `{"id": 5, "title": "Paid"}` | The row as it is now |
| Deactivate | `PUT /my/object-deactivate/<table>` (also `/admin`) | `{"id": [5, 6, 7]}` | `{"deactivated": 3}` |
| Activate | `PUT /admin/object-activate/<table>` | `{"id": [5, 6, 7]}` | `{"activated": 3}` |
| Delete | `DELETE /my/object-delete/<table>?id=5,6,7` (also `/admin`) | Nothing: the ids are in the query string | `{"deleted": 3}` |
| Import | `POST /admin/object-import-create/<table>`, `PUT /admin/object-import-update/<table>`, `POST /admin/object-import-delete/<table>` | A CSV file as the body (`Content-Type: text/csv`), its first line the columns | `{"created": 900}` |
| Export | `GET /<tier>/object-export/<table>` | A read's `column`, `filter`, `order`, `limit` | A CSV file, every row found |

- A body takes the table's columns but the ones Electron fills (`id`, `created_at`, `created_by_id`, `updated_at`, `updated_by_id`), the two that switch a row off, and the route's `blocked_column`. A column not sent takes its default on a create and is unchanged on an update; `null` writes null. A text is never empty or only spaces.
- Several rows in one call: `{"obj_list": [{...}, {...}]}` on a create or an update, 1 to 100 rows, every row naming the same columns. All or none; the answer is the list of rows, and a refusal names its row (`obj_list row 2: ...`).
- What a create or an update answers is the row as that tier reads the table: without the `blocked_column` of the tier's `object-read` entry. Where the tier does not read the table (it is not written under that read route), only its key: `{"id": 5}`.
- `created_by_id` is the caller on `/my` and `/admin` and empty on `/public`; `updated_by_id` is whoever changed the row.
- On `/my` an update, a deactivate and a delete reach only the caller's own rows (`owner=` picks the column, as for a read). Another user's row answers 404 `row not found`, like a row that is not there.
- Ids: 1 to 100 a call, each once. All or none: when one row is not there, is not the caller's, or (for a deactivate or an activate) is already in that state, nothing is changed (404 `1 of 3 rows not found: nothing is deleted`, `1 of 3 rows not found or already deactivated: nothing is changed`).
- A deactivate writes `deactivated_at`, and `deactivated_by_id` where the table has it; an activate clears both. No create, update or import takes either column.
- An import is all or none, at most 100,000 rows and 50 MB. Create: every line is a new row. Update: each line names its row by the key and changes the file's other columns. Delete: the file holds the key alone. A line Postgres cannot read is named (400 `line 3: ...`).

### Buffered create
For rows that come in great number and are each worth little (events, readings): `POST /<tier>/object-create/<table>?mode=buffer` answers `"buffered"` at once, and the rows are written together a little later.

- Only where the table's entry under that create route has `buffer_rows` (`{"event": {"blocked_column": [], "buffer_rows": 500}}`); anywhere else 400. One row or `obj_list`, as for any create.
- Written when `buffer_rows` of the table wait, and every 5 seconds whatever their number (`constant_object_buffer_flush_sec`). `created_at` is when a row is written.
- The answer holds no row and no id.
- Refused as it arrives, like any create: a column the route does not take, a value of the wrong kind, and an `is_not_null` column without a default left out or `null` (400 `'title' cannot be null`).
- Refused only when it is written: a `check`, a `unique` rule, a `parent` that is not there, a value Postgres cannot read as its datatype. That row alone is dropped, and said in the server's output (`electron: buffer: a row of 'event' cannot be written and is left out: ...`), never to its caller. Do not buffer rows whose refusal the caller must hear of.
- At most 100,000 rows wait; past that (the database is out of reach) a create answers 503. A server asked to stop writes what waits first; one that is killed loses at most the last 5 seconds.

## Security checklist for a project
What the generic routes do not decide for a project. Go through it before the first user logs in.

| Check | Why |
|---|---|
| A table under `POST /my/object-create/{table}` may get a row from every logged-in user | The route knows no "who may add": list there only a table any user may add to (their own task, their own comment). A shared table (a catalog, a setting, a project) is created by an admin (`/admin/object-create`) or by a route of the project's own |
| A foreign column a user sends (`project_id`, `property_id`, `assigned_to_id`) is not checked | `parent` only says the row is there, not that it is the caller's. Block the column on the create and the update (`blocked_column`) and set it in a route of the project's own that checks, or accept that any user may attach a row to any parent |
| An owner changes every column of their row that is not blocked | Block what the owner must not move on `PUT /my/object-update/{table}`: a status someone else sets, a price, the other owner columns |
| `GET /private/object-read/{table}` answers every row to every logged-in user of every role | For rows only some may see (a tenant, a team), use `/my` or a route of the project's own (see Who may call, and who may see a row), and do not list the table there |
| `GET /private/user-read` shows every active user, `POST /my/message-send` reaches any user by id | Where users must not see or reach each other (customers of a shop, tenants), switch them off in `api.json` (`{"is_active": false}`), with the other `/my/message-...` routes |
| A column added to `users` is in no `allowed_column` until written | Write it under `PUT /my/profile-update` only when a user may set it for themselves; never a company, a plan or anything that decides what they reach |
| `config_signup_role` lists the roles anyone may give themselves | Only the role of an ordinary user. A staff role is given by an admin (`/admin/user-create`, `/admin/user-role-update`) |
| A role or a permission taken away, and a deactivation, reach a `token` route when the access token ends (1 hour) | Give a route `"user_check_mode": "postgres"` where it must hold at once (it costs one read a call), or shorten `constant_access_token_expire_sec` |
| A route of the project's own decides its rows itself | Every statement that reads or changes a user's data has `:caller` in its `WHERE`, and a `LIMIT` |
| `/public` routes, `static/` and `meta.json` are open to anyone | Give each `/public` route a `rate_limit`; nothing private in a static file or in `meta.json` |

## Upgrading
- Files only: install the newer version of `electron` and start again.
- With code: change the `tag` of `electron` in `Cargo.toml`, run `cargo update -p electron`, and build. A new minor or patch version compiles as it is; a major one may change what the program uses, and says so.
- In both, the project's files change only when a major version says so. Run `schema-plan` first, then read the guide again: it is the new version's.

From 4.x to 5.0.0 no file of a project changes. What a project must act on is what calls its routes in SQL:

| What | Change |
|---|---|
| Calls to a route in SQL | Each value is checked against its datatype before the statement runs, as on a route in code. A number is written as a number: in a JSON body `"amount": "5"` is refused (`'amount' must be a number`), in a query string `status=05`, `amount=NaN` and `is_done=yes` are (`5`, a number as JSON writes it, `true` or `false`). A list holds no null |
| Its refusals of a value | Electron's words in place of Postgres's: `'status' must be a whole number`, `'status' must be a whole number (smallint)`, `'tags' must be a list` (was `'tags' must be a JSON list of values (["a", "b"])`). A `date`, a `timestamptz` and a `uuid` are still Postgres's to read |
| A statement that must say why | `electron_refuse(code, 'message')` is new (see A route in SQL): a route that answered 404 `not found` for every reason can now say which |
| A project that changed `is_token` to `false` on `POST /my/message-send`, `PUT /my/message-mark-read` or `DELETE /my/message-thread-delete` | The start stops: these are statements that use `:caller`. Switch the route off (`is_active`) instead |
| A server with `config_is_read_only=true` | Start a server that writes on 5.0.0 first: it makes `electron_refuse` in the database, and a read-only server checks that it is there |

Nothing a program used is changed. What a caller of Electron's own routes sees differently, and every earlier version, is in `CHANGELOG.md` of Electron's repo (https://github.com/atom36942/electron/blob/main/CHANGELOG.md).
