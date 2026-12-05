# Building a project on Electron

Read by the agent that builds a project. It is packed in the program, so it is true of the version installed: `electron guide` prints it. `electron core` prints Electron's own tables, routes and access rules, which this guide refers to and does not repeat.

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
- One way to do each thing. Every key of every file is written, even when empty (`null`, `false`, `[]`, `{}`); an unknown or missing key stops the start.
- A project never changes what Electron holds: its tables' columns, its guards, a route's work, a route's id. What is needed and not there is asked of Electron and comes with a version. Do not work around it.
- Anything wrong in any file stops the start with a message that names it. Run `electron schema-plan` before a start: it shows what the start would change in the database and changes nothing.
- A change to any file is seen at the next start.
- Names (tables, columns, pages) are lowercase letters, digits and `_`, starting with a letter.
- Users are never deleted, only deactivated. `users` and `log_api` are never written through an object route: `users` has its own routes.
- Never start a project against a real database to try something: use a throwaway local one.

## Settings (`.env`)
One `key=value` per line, no quotes. The eight `config_*` keys are all mandatory; the `constant_*` keys below are optional; an `app_*` key is a setting of the project's own, taken only in a project with code that declares it (see Settings of the project's own). With no `.env` file the same keys are read from the process environment (how a host passes them). A key written twice, and a key that is none of these, stops the start.

| Key | Value |
|---|---|
| `config_postgres_url` | `postgres://user:password@host:5432/database`; `?sslmode=require` for a database in the cloud |
| `config_token_secret_key` | 32 or more characters; signs the login tokens |
| `config_root_user_password` | 8 or more characters; the password of the user `admin` (id 1, role 1) |
| `config_is_read_only` | `false`; `true` only on a read replica |
| `config_signup_role` | The roles anyone may sign up as (`2`, or `2,3`); `none`. Never 1 |
| `config_is_behind_proxy` | `true` behind a proxy (Azure, nginx), else `false` |
| `config_cors_origin` | `none`, `*`, or a list of origins whose pages may call from a browser |
| `config_root_page` | What `/` shows: `none`, `api`, `pgweb`, `monitor`, or a page of the project |

The port is 3000, or the environment variable `PORT`.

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
      "unique": [],
      "index": [{"method": "btree", "on": "created_by_id, id"}],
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
      "index": [{"method": "btree", "on": "task_id, id"}],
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
- `extend`: what is added to a table of Electron's (`users`, `message`, `log_api`, `test`): columns, unique rules, indexes, checks, each a list of only what is added.
- `parent`: the rows belong to a row of another table (a comment to its task): the column holds that row's key, a key no row has is refused (400 `no such parent row`), and the rows are removed with the row they belong to. Never write a trigger or a second call to delete children. The column needs a btree index that starts with it, and the other table a one-column primary key of the same datatype.
- `deactivated_at` (`timestamptz`) and `deactivated_by_id` (`bigint`): a table whose rows are switched off and on has the first, and the second when who did it is kept. Only the deactivate and activate routes write them (see Who reaches what). There is no `deleted_at`: a delete removes the row.
- `extension`: Postgres extensions the project's own indexes need (`pg_trgm` for a fast "contains" search). Electron needs none. On a hosted database an admin may have to allow one first.
- `sql`: name → a statement run at every start, inside the same transaction, so it must be safe to run again. For what the keys above cannot say.
- Datatypes: `text`, `smallint`, `integer`, `bigint`, `numeric`, `double precision`, `boolean`, `date`, `timestamptz`, `jsonb`, `uuid`, `text[]`, `integer[]`, `bigint[]`.
- Index `method`: `btree`, `gin`, `gist`, `hash`, `brin`; `on` is what SQL writes inside the brackets (`"created_at desc"`).
- `default` is SQL text (`"now()"`, `"1"`) or `null`. `identity` is `"always"`, `"by_default"` or `null`. `old_name` renames a column: write the previous name once.
- Columns no caller ever sends, filled by the database or Electron when the table has them: `id`, `created_at`, `created_by_id`, `updated_at`, `updated_by_id`. Give a table the ones it needs, written as in the example (`updated_at` and `updated_by_id` are a nullable `timestamptz` and `bigint`).
- `deleted_at` and `deleted_by_id` are refused: a delete removes the row.
- A table written through the update or delete routes needs a one-column primary key.
- Refused at the start: a column that exists with another datatype or null rule, and a new `is_not_null` column without a default on a table that has rows.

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

- `label` is Electron's key, always written (`{}` for none): the word for each code a column holds, by table and column. A code is stored as a number (`smallint`), never as its word, and no page writes the words itself. The column must be there and hold whole numbers (`smallint`, `integer`, `bigint`); it may be a column of Electron's (`users.role`), and a code Electron already names (`users.role` 1 is `Admin`) keeps its word.
- Every other key is the project's own, any JSON: a list for a dropdown, a limit, a switch. To give a page something new, add a key here. Electron does not read it. The file is 1 MB at most.
- `GET /info` answers, to anyone, `version`, `signup_role`, `permission` and `meta`: the file as written, its labels laid on Electron's. A page reads `message.meta.label.task.status` and `message.meta.country`. Nothing secret goes in the file.
- An empty project writes `{"label": {}}`. Nothing here changes the database.

## Who reaches what (`access.json`)
A table is reached only by the routes it is written under. A route written here takes the place of Electron's entry for that route, whole (`electron core` shows Electron's; keep the parts still wanted).

```json
{
  "GET /private/object-read/{table}": {"task": {"blocked_column": []}},
  "GET /my/object-read/{table}":      {"task": {"blocked_column": [], "owner_column": ["created_by_id"]}},
  "POST /my/object-create/{table}":   {"task": {"blocked_column": ["status"]}},
  "PUT /my/object-update/{table}":    {"task": {"blocked_column": [], "owner_column": ["created_by_id"]}},
  "PUT /my/object-deactivate/{table}": {"task": {"blocked_column": [], "owner_column": ["created_by_id"]}},
  "PUT /admin/object-activate/{table}": {"task": {"blocked_column": []}},
  "DELETE /my/object-delete/{table}": {"task": {"blocked_column": [], "owner_column": ["created_by_id"]}},
  "GET /private/user-read":           {"users": {"allowed_column": ["id", "username", "name", "city"]}}
}
```

- `blocked_column`: never answered on a read, refused when sent on a write. Always written, `[]` for none (a delete, a deactivate and an activate take no column, so theirs is always `[]`).
- `owner_column`: on a `/my` read, group, export, update, deactivate or delete, the bigint columns that hold whose row it is. Mandatory there, refused elsewhere.
- Switching rows off and on: `PUT /my/object-deactivate/{table}` (the caller's own rows), `PUT /admin/object-deactivate/{table}` and `PUT /admin/object-activate/{table}`. A table is written under one only when it has `deactivated_at` (`timestamptz`) and a one-column primary key; the start stops otherwise. There is no `/my/object-activate`: only an admin switches a row on again, as for a user.
- No create, update or import takes `deactivated_at` or `deactivated_by_id`, on any table (400 `'deactivated_at' is not accepted`): the deactivate and activate routes are the one way to write them.
- A read is not changed by it: a row that is switched off is still answered, with its `deactivated_at`. A page that wants only the rows that are on sends the filter `["deactivated_at", "is null"]`.
- `users` under a `/public` or `/private` read names `allowed_column` instead: only those are answered, so a column added to `users` is shown to nobody until it is written there. `password` is never readable.
- Deactivated users are not answered there, unless `deactivated_at` is among the `allowed_column`: then every user is answered, and the page leaves the deactivated out with `["deactivated_at", "is null"]` where it wants only the active (a list to pick an assignee from) and keeps them where it shows a name on old work.
- The `/public/object-...` routes are switched off as Electron ships them. Switch one on in `api.json` (`{"is_active": true}`) only when anyone without a login must reach a table, and write that table under it here.
- The four tiers: `/public` (no token), `/private` (any logged-in user), `/my` (the caller's own rows), `/admin` (a user whose `permissions` hold the route's id; `admin` holds them all).

## Routes (`api.json`)
The rule for every route, Electron's own, a route in SQL and a route in code: it has exactly one entry in `api.json`, with every key written, and Electron checks each request against that entry before the route's work runs: is it active, the token, the role, the permission, the rate limit, the cache, the log. No route is served without an entry, and no entry is without a route: the start stops otherwise. What a caller may see or change inside the route (which rows) is the route's own work, written in its SQL or its code.

Every route of Electron's is there already (`electron core`). Write one only to change it, with only the keys that change:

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
| `id` | The route's number. Electron's cannot be changed; the project's own are 1000 or more |
| `is_active` | `false`: the route answers 404 |
| `is_token` | `true`: needs `Authorization: Bearer <access token>` |
| `role` | `null`, or the roles that may call it (`[2, 3]`) |
| `is_permission` | `true`: the route's id must be in the user's `permissions` |
| `user_check_mode` | `null` without a token; `"token"` (no read; a change reaches the user at their next token); `"postgres"` (the user's row is read on every call; needed with `is_permission`) |
| `rate_limit` | `null`, or `{"limit": 60, "window_sec": 60}` per caller |
| `is_log` | `true`: each call is one row of `log_api` |
| `cache` | `null`, or `{"ttl_sec": 60, "is_per_user": false}` on a GET; it ends only by its time. `is_per_user` is `true` on a `/my` route |
| `sql` | The route's statement: a file of `sql/` without `.sql`. `null` on a route in code |
| `code` | The route's function: the name the project's program registered it under. `null` on a route in SQL |
| `input` | The values a caller may send (see Inputs); `{}` for none |
| `is_one_row` | On a route in SQL: `true` answers the first row (404 when none), `false` the list. `null` on a route in code |

- The last four say what the route does. On a route of Electron's all four are `null` and a project may not write them: its work is Electron's.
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
    "input": {"status": {"datatype": "smallint", "is_required": false}}
  },
  "PUT /task/{id}/close": {
    "id": 1001, "is_active": true, "is_token": true, "role": [2], "is_permission": false, "user_check_mode": "token",
    "rate_limit": null, "is_log": true, "cache": null,
    "sql": "task_close", "code": null, "is_one_row": true,
    "input": {"id": {"datatype": "bigint", "is_required": true}, "note": {"datatype": "text", "is_required": true}}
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

- In the statement `:name` is a value of `input` (null when not sent), `:caller` the caller's id, `:role` their role. A route that uses either needs `is_token: true`, and `is_per_user: true` if it is cached; the start stops otherwise.
- `access.json` does not apply to it: the statement itself decides what a caller may see (`WHERE created_by_id = :caller`) and bounds its rows (`LIMIT`).
- It is prepared at the start, so a statement Postgres does not take stops the start. What Postgres refuses when it runs (a value that is not its datatype, a rule of a table, a `RAISE`) is answered 400 with its words.
- A `.sql` file no route names stops the start.
- It answers JSON: its rows. An answer that is a file is a route in code.

### A route in code
An entry that names the function, and the function in the project's program (see A project with code).

```json
{
  "POST /report/import": {
    "id": 1002, "is_active": true, "is_token": true, "role": [3], "is_permission": false, "user_check_mode": "token",
    "rate_limit": {"limit": 10, "window_sec": 60}, "is_log": true, "cache": null,
    "sql": null, "code": "report_import", "is_one_row": null,
    "input": {"month": {"datatype": "date", "is_required": true}, "file": {"datatype": "file", "is_required": true}}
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
- `code` is the name the program registered the function under (`.route("report_import", route::report::import)`). Every `code` in `api.json` must be registered, and every function registered must be named by exactly one entry: the start stops otherwise. Started by the program `electron`, which has no code, an entry with `code` stops the start.
- Which rows the caller may see or change is decided in the function, in each statement (`WHERE created_by_id = $1` with `call.user()`).
- A value arrives as its `input` says: `call.text`, `call.int`, `call.number`, `call.flag`, or `call.value` for a list or JSON. A value of the wrong kind is refused before the function runs (400 `'month' must be text (date)`). Asking for a name that is not in `input`, or as another kind than its datatype, is a mistake in the program: that call answers 500 and the mistake is printed with its file and line.
- It answers `Answer::json(...)`, sent as `{"status": 1, "message": ...}`, or `Answer::file(bytes, content_type, Some("report.csv"))`, a download. It fails with `Failure::new(StatusCode::..., "why")`, sent as `{"status": 0, "message": "why"}`.
- A secret for another system is a setting of the project's own, read with `call.setting("app_storage_key")`. Never write one in the code or in `meta.json`.
- Take the connection (`call.postgres()`) when the database is needed and let it go before a slow call to another system: the pool is shared with every route. A statement is stopped after 30 seconds; never `SET` anything on the connection outside a transaction.
- A request that takes longer than 330 seconds, or whose caller leaves, is dropped where it waits: keep what belongs together in one transaction.

### Inputs (`input`)
The same for a route in SQL and a route in code. `input` maps each name to its datatype and whether it must be sent, both always written:

```
"input": {"id": {"datatype": "bigint", "is_required": true}, "tags": {"datatype": "text[]", "is_required": false}}
```

| Where a value comes from | Which values |
|---|---|
| The path | A name written in braces in the route's path (`/task/{id}/close`). It must be in `input` with `is_required: true` |
| The query string | Every other value of a GET or DELETE route, and of a route that takes a file |
| A JSON body | Every other value of a POST or PUT route |
| The body as sent | The one value of datatype `file` |

- `datatype` is one of the datatypes of `schema.json`, or `file`. A name is lowercase letters, digits and `_`, and never `caller` or `role`.
- A required value that is not sent answers 400 `'<name>' is required`. In a JSON body `null` is not sent. A key that is not in `input` answers 400.
- A list (`text[]`, `integer[]`, `bigint[]`) is sent as a JSON list, in a body (`"tags": ["a", "b"]`) and in a query string (`tags=["a","b"]`). A `jsonb` value is sent as JSON.
- A file: at most one input has the datatype `file`, on a POST or PUT route. The request's body is then the file's bytes as sent, with any content type, and every other value is in the query string. It reaches a statement as a `bytea` value (`convert_from(:file, 'UTF8')`, `octet_length(:file)`) and a function as bytes (`call.file()`). It is 10 MB at most (`constant_route_file_mb_max`); a larger one answers 413. It is held in memory, and Electron stores it nowhere: the route does.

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
electron = { git = "https://github.com/atom36942/electron", tag = "v3.0.0" }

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
- The folder `example/` of Electron's repo is a whole small project with code: one route in SQL, three in code, one job, one setting.

### Settings of the project's own
- A key of `.env` that starts with `app_` (`app_storage_key=...`). The program declares each (`.setting("app_storage_key")`). A declared one that is missing or empty stops the start; so does an `app_` key that was not declared.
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

- `.job("cleanup", 3600, job::cleanup::run)`: a name, the seconds between the start of one run and the next (1 or more), the function.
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
| `Call::file()` | The body of a route with a `file` input as `Option<&[u8]>`; `None` when empty |
| `Call::user()` | The caller as `Option<&User>`: `Some` exactly when the entry has `is_token: true` |
| `Call::setting(name)` | A declared setting as `&str` |
| `Call::postgres()` | A connection of Electron's pool as `Result<Postgres, Failure>` (503 when Postgres is out of reach) |
| `User` | The caller: `id` (`i64`), `role` (`i16`), `permissions` (`Vec<i32>`) |
| `Postgres` | A connection: a `tokio_postgres::Client` (`query`, `execute`, `transaction`). It returns to the pool when dropped |
| `Answer::json(message)` | `{"status": 1, "message": message}` from anything `serde` writes as JSON |
| `Answer::file(bytes, content_type, name)` | The bytes as they are. With `Some(name)` it is a download, never kept by the cache |
| `Failure::new(code, message)` | `{"status": 0, "message": message}` with the HTTP code |
| `Failure::postgres(error)` | What Postgres refused, as a route in SQL answers it: 400 with its words for a wrong value, a rule of a table or a `RAISE`; else 500, printed |
| `StatusCode` | The HTTP codes (`StatusCode::BAD_REQUEST`) |
| `Job::setting(name)`, `Job::postgres()` | The same two for a job; `postgres()` fails with a `String` |
| `serde_json`, `tokio_postgres` | The two crates, as Electron is built with them |

### Building it for a server
A project that is files only installs the program and copies its files:

```dockerfile
FROM rust:1 AS build
RUN cargo install --locked --git https://github.com/atom36942/electron --tag v3.0.0 --root /out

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
- A page is a static file with a short address: `/page/<name>` is `static/<name>.html`, or the `index.html` of a folder `static/<name>/` (the folder's name is the page's). Use the folder form when a page has its own scripts and styles.
- A page links its own files by their `/static/` address, never by a relative link: `<script src="/static/task/app.js"></script>`.
- A page loads code, styles, fonts and images only from the server itself (Electron sends every page a `content-security-policy`): put a library's file in `static/`, a link to a CDN is blocked by the browser. Its calls (`fetch`) may go to any address.
- `config_root_page=<name>` shows it at `/`.
- A page calls the routes on its own address. It keeps the access and refresh tokens, sends the access token as `Authorization: Bearer ...`, and on a 401 renews with `POST /token-refresh`. To log out it calls `POST /my/logout`, then forgets its tokens, whatever the answer.
- A page reads from `GET /info` the version, the signup roles, the permissions (`permission`: the id of every route that asks for one, with the route) and `meta`: the words for codes (`meta.label`) and the project's own keys.
- What an admin does to a user is one route a job, each with its own permission: `/admin/user-update` (profile), `/admin/user-username-update`, `/admin/user-password-update`, `/admin/user-permission-update` (the whole list of route ids), `/admin/user-role-update`, `/admin/user-deactivate` (with a `reason`), `/admin/user-activate`, `/admin/user-logout` (ends the user's sessions). A role is which set of users someone belongs to and rarely moves; permissions are what they may do inside it. A user's own are apart the same way: `/my/profile-update`, `/my/username-update`, `/my/password-update`. A project that hands out the logins itself switches `/my/username-update` off in `api.json`.
- A page serves one role and sends it itself at signup and login; the user never types a role.
- Files are read once at the start and kept in memory: at most 5 MB a file, 64 MB and 2000 files together, folders 8 deep. A name Electron has (`api`, `pgweb`, `monitor`) stops the start.

## Calling the routes
- Every answer is `{"status": 1, "message": ...}` when it worked and `{"status": 0, "message": "<why>"}` when not, with the HTTP code (400 a bad request, 401 no valid token, 403 not allowed, 404 not found, 409 already exists, 429 too many calls).
- `POST /signup` and `POST /login` take `username`, `password`, `role` and answer an access token (1 hour) and a refresh token (30 days).
- `POST /my/logout` ends the caller's sessions and answers `"logged out"`: every refresh token made before it is refused at `/token-refresh` (401 `logged out: log in again`), as after a password change (401 `password changed: log in again`). An access token made before it is refused at once on a route with `user_check_mode` `postgres`, and lives until it ends (1 hour at most) on a route with `token`. A token made up to 5 seconds before the logout still passes (the server's clock and the database's differ). `PUT /admin/user-logout` (`{"id": 7}`) does the same to another user.
- A read of a table takes `column`, `filter`, `order`, `limit`, `after` in its query string, and answers `{"rows": [...], "after": "..."}`; send `after` back for the next page. `relation` brings rows or counts of another table into each row.

```
GET /my/object-read/task?column=id,title,status&filter=[["status","in",[1,2]],["title","ilike","%pay%"]]&order=id desc&limit=50
```

- A create or update body is one row (`{"title": "Pay"}`; an update also names `id`) or up to 100 (`{"obj_list": [{...}, {...}]}`), all or none.
- Rows are switched off and on by their own routes, 1 to 100 ids a call, each once, all or none: `PUT /my/object-deactivate/task` with `{"id": [5, 6, 7]}` answers `{"deactivated": 3}`, and `PUT /admin/object-activate/task` answers `{"activated": 3}`. When one row is not there, is not the caller's on `/my`, or is already in that state, nothing is changed (404 `1 of 3 rows not found or already deactivated: nothing is changed`). It writes `deactivated_at`, and `deactivated_by_id` where the table has it; activating clears both.
- `GET /<tier>/object-group/<table>?group=status` counts the rows by a column's values (a dashboard, a filter's choices); `group` takes up to 3 columns. A list column is counted by the values its lists hold: `group=tags` answers every tag in use with how many times.
- A board with one column a status is one read a status, all sent together (`filter=[["status","=",1]]`, each with its own `after`).
- `/page/api` lists every route, the project's too, with what each takes and a runner to try it. Read it before writing a call.

## Upgrading
- Files only: install the newer version of `electron` and start again.
- With code: change the `tag` of `electron` in `Cargo.toml`, run `cargo update -p electron`, and build. A new minor or patch version compiles as it is; a major one may change what the program uses, and says so.
- In both, the project's files change only when a major version says so. Run `schema-plan` first, then read the guide again: it is the new version's.
- From 2.x to 3.0.0: every route of the project's own in `api.json` gets the key `code` (`null`), and each value of its `input` is written `{"datatype": "...", "is_required": false}` in place of the datatype alone. A list sent in a query string is a JSON list (`tags=["a","b"]`).
