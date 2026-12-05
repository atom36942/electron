# Electron

Build your whole application on Postgres. Electron is a fast server in Rust that turns one Postgres database into a complete backend: users, permissions, an API for every table, and your own routes on top.

**The idea.** Postgres already knows how to store, check, search, join, count and protect data, and it does it well at real traffic. Electron goes deep into that instead of adding more moving parts: your tables are the model, your rules live in the database, and one small server in front does everything a request needs. One server and one database is the whole system, so it is simple to run, simple to reason about, and fast.

| | |
|---|---|
| **Ready on day one** | Users with login, roles and permissions; read, filter, join, group, export, create, update, delete and import on any table; messages between users; an API log; three tools in the browser |
| **You describe, Electron builds** | Four JSON files say what your tables are, who reaches what, and what your pages read. The database is made to match at every start |
| **Your own logic** | A route of your own is one SQL statement, with all of Postgres behind it. For work outside the database, a route or a background job is a function in Rust |
| **Safe by design** | Every route, yours too, is checked for token, role, permission and rate limit before it runs. Every mistake in a file stops the start with a message that names it |
| **Built for traffic** | About 48,000 reads and 19,000 writes a second on one laptop; starts in 0.1 seconds; 32 MB of memory idle |
| **Upgrades stay easy** | Your project holds only your files. A new version of Electron is a version number |
| **Made for AI-assisted work** | `electron guide` prints the full rulebook, so your AI agent builds a project correctly from the first file |

What it is good for: task and issue trackers, CRMs, booking and listing sites, shops, portals, helpdesks, social apps, high-volume event logs. Most applications are data with rules around it, and that is exactly what Electron and Postgres do together.

Read [GUIDE.md](GUIDE.md) to build a project, and [AGENTS.md](AGENTS.md) for Electron itself.

## Start a project

A project is a folder of its own. It holds your settings, your tables, your routes and your pages. It needs no code (for the few routes that do, see A route in code). Electron's own tables (`users`, `log_api`, `message`, and `test` to try things on), routes and access rules are inside the program and every project inherits them.

You need Rust (to install the program once) and a Postgres database.

1. Install Electron at a version:

```bash
cargo install --git https://github.com/atom36942/electron --tag v4.0.0 electron
```

2. Make a folder for the project with these files (this repo's own `schema.json`, `meta.json`, `api.json` and `access.json` are an empty project to copy from):

| File | What you write in it |
|---|---|
| `.env` | The eight settings below, and any constant you tune |
| `schema.json` | Your tables and what you add to Electron's tables |
| `meta.json` | `{"label": {}}` to start. The words for your codes, and any key of your own; `/info` sends it whole |
| `api.json` | `{}` to start. A route of Electron's you want to change, or a route of your own |
| `access.json` | `{}` to start. Which of your tables each route reaches, and which of their columns |
| `static/` | Your pages and any other static file (optional) |
| `sql/` | The statements of your own routes (optional) |
| `AGENTS.md` | One line for your AI agent (see below) |

3. Write `.env`, one `key=value` per line, no quotes:

| Key | Value |
|---|---|
| `config_postgres_url` | `postgres://user:password@host:5432/database` |
| `config_token_secret_key` | Any text of 32 or more characters; it signs the login tokens |
| `config_root_user_password` | 8 or more characters; the password of the user `admin` |
| `config_is_read_only` | `false`; `true` only on a read replica |
| `config_signup_role` | The roles anyone may sign up as (`2`, or `2,3`); `none` for no signup |
| `config_is_behind_proxy` | `false` when the server is reached directly; `true` behind a proxy such as Azure or nginx |
| `config_cors_origin` | Which web pages on another address may call from a browser: `none`, `*` (any), or their origins (`https://app.example.com,http://localhost:5173`) |
| `config_root_page` | What the address `/` shows: `none`, a built-in page (`api`, `pgweb`, `monitor`), or one of your own pages |

A few built-in values can be tuned with an optional line, checked at the start against a range: how long the log is kept (`constant_log_retention_day=90`), how long the tokens last, how many rows a read and an export may answer, how often buffered rows are written, the size of `static/`, the size of the connection pool, and the largest file a route of your own takes. Not written, each keeps its default. [GUIDE.md](GUIDE.md) lists the keys with their defaults and ranges.

4. In the project's folder, see what a start would change in the database, then start:

```bash
electron schema-plan
```

```bash
electron
```

It listens on port 3000 (set `PORT` for another). Every setting is mandatory, and anything wrong in any file stops the start with a message that names the problem.

## Build it with an AI agent

The rules for building a project are [GUIDE.md](GUIDE.md). They are also inside the program, so they always match the version you installed:

```bash
electron guide
```

Put one line in your project's `AGENTS.md` and your agent reads them before it writes anything:

```
Run `electron guide` and follow it.
```

`electron core` prints the tables, routes and access rules every project inherits.

To work on Electron itself, clone this repo and use `cargo run --release` in it: the repo's root is a project.

## Upgrade

Install the newer version with the same command and start again; a project with code changes the `tag` in its `Cargo.toml` and builds. Your files change only when a major version says so: what a new version adds to Electron's tables and routes comes with it, and `electron schema-plan` shows what the start would change in the database first.

From 3.x to 4.0.0:

- `api.json`: each value of the `input` of a route of your own gets the key `in`, which says where it is sent: `"path"` for a name in braces in the route's path, `"body"` for a `file` and for what a POST or PUT route took in its JSON body, `"query"` for every other.
- Calls: every route reads what it is sent the same way and refuses in the same words (`'<name>' is not accepted`, `'<name>' is sent twice`, `'<name>' is required`). Your own routes now refuse a text in a JSON body that is empty or only spaces. `GET /health`, `GET /info` and `GET /openapi.json` refuse a query string. [GUIDE.md](GUIDE.md) lists every change.
- PgWeb says it is a developer tool wherever it is not opened on the machine that runs the server.

From 2.x to 3.0.0:

- `api.json`: each route of your own gets the key `code` (`null`), and each value of its `input` is written `{"datatype": "...", "is_required": false}`.
- `schema.json`: each index gets the key `where` (`null`), and a unique rule is written `{"column": ["code", "type"], "where": null}` in place of `["code", "type"]`.
- `access.json`: `users` names `allowed_column` under `PUT /my/profile-update`, `PUT /admin/user-update` and `GET /my/object-read/{table}`. If you did not write these entries, nothing changes for you, except that a column you added to `users` is no longer taken by the two updates until you write it there.

[GUIDE.md](GUIDE.md) has the whole list under Upgrading.

## What you get

| Open | What it is |
|---|---|
| `http://localhost:3000/page/api` | Every route, yours too, with a runner to try it. Log in as `admin`, role `1`, with the root password |
| `http://localhost:3000/page/monitor` | Users, the API log, the database, memory and the server, each on its tab. Log in as `admin` with the root password |
| `http://localhost:3000/page/pgweb` | A database tool for developers: tables, rows, editing, SQL, downloads. It works only on the machine the server runs on, and says so anywhere else |
| `http://localhost:3000/health` | Whether the server reaches Postgres |
| `http://localhost:3000/info` | The version, who may sign up, the name of each permission, and your `meta.json` whole |

## Your tables

`schema.json` has four keys, all written even when empty. Everything in it becomes SQL. At every start the database is made to match: what is missing is added, and nothing that holds data is ever removed.

```json
{
  "extension": [],
  "table": {
    "task": {
      "column": [
        {"name": "id", "datatype": "bigint", "is_not_null": true, "default": null, "identity": "always", "old_name": null},
        {"name": "created_by_id", "datatype": "bigint", "is_not_null": true, "default": null, "identity": null, "old_name": null},
        {"name": "status", "datatype": "smallint", "is_not_null": true, "default": "1", "identity": null, "old_name": null},
        {"name": "title", "datatype": "text", "is_not_null": true, "default": null, "identity": null, "old_name": null}
      ],
      "primary_key": ["id"], "unique": [], "index": [{"method": "btree", "on": "status, id", "where": null}], "check": [],
      "parent": [], "is_update_disabled": false, "is_delete_disabled": false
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

- `table`: your own tables, whole.
- `extend`: what you add to a table of Electron's. You cannot change or remove what Electron has there.
- `parent` (on a table): its rows belong to a row of another table, as `[{"column": "task_id", "table": "task"}]` on a comment. A key no row has is refused, and the rows are removed with the row they belong to.
- `unique` (on a table): `[{"column": ["code"], "where": null}]`. `where` on a unique rule and on an index is `null`, or a condition: the rule or the index then holds only the rows that meet it (`"status = 1"`).
- `sql`: SQL of your own for what the keys cannot say (an exclusion rule, a view). It runs at every start, after everything else, so write it so that it can run again.

## Everything else

`meta.json` holds what is not a table, a route or an access rule, so you never need one more file. `GET /info` sends the whole file as `meta`, so your pages read it without a route of your own.

```json
{
  "label": {
    "task": {"status": {"1": "To do", "2": "Done"}},
    "users": {"role": {"2": "Member"}}
  },
  "country": ["India", "Japan"]
}
```

- `label` is always written (`{}` for none): the words for the codes a column stores (a status is saved as `1`, shown as "To do"). Electron checks the column exists.
- Any other key is yours: add it and a page finds it at `meta.<key>` in the answer of `/info`. The file is public, so nothing secret goes in it.

## Who reaches what

A table is reached only by the routes it is written under in `access.json`. A route you write there takes the place of Electron's entry for it.

```json
{
  "GET /private/object-read/{table}": {"task": {"blocked_column": []}},
  "POST /my/object-create/{table}":   {"task": {"blocked_column": ["status"]}},
  "PUT /my/object-update/{table}":    {"task": {"blocked_column": [], "owner_column": ["created_by_id"]}},
  "GET /private/user-read":           {"users": {"allowed_column": ["id", "username", "name", "city"]}}
}
```

A table names the columns a route leaves out (`blocked_column`), so a column you add is open there. `users` is the other way round wherever a user is shown to someone else or their row is changed: it names the only columns answered or taken (`allowed_column`), so a column you add to `users` is closed until you write it. The generic routes know three answers to "which rows": everyone's (`/public`, `/private`), my own (`/my`, by the `owner_column`), all (`/admin`). A rule that depends on another table, such as "the members of this project", is a route of your own in SQL. [GUIDE.md](GUIDE.md) has a security checklist to go through before the first user logs in.

## Routes

Every route of Electron's has sensible settings and is on, except the ones open to anyone without a login (`/public/...`), which you switch on when you want them. In `api.json` you write a route only to change it, with only the keys you change:

```json
{
  "GET /public/object-read/{table}": {"is_active": true},
  "POST /signup": {"rate_limit": {"limit": 5, "window_sec": 60}}
}
```

Every route has exactly one entry, and Electron checks each request against it (token, role, permission, rate limit, cache, log) before the route runs. That holds for the routes you add too.

A route of your own is one more entry, with every key written (`null` where one does not apply), and its statement in a file of `sql/`:

```json
{
  "GET /task/summary": {
    "id": 1000, "is_active": true, "is_token": true, "role": null, "is_permission": false, "user_check_mode": "token",
    "rate_limit": null, "is_log": true, "cache": null,
    "sql": "task_summary", "code": null, "is_one_row": false,
    "input": {"status": {"datatype": "smallint", "is_required": false, "in": "query"}}
  }
}
```

```sql
-- sql/task_summary.sql
SELECT status, count(*) AS count
FROM task
WHERE created_by_id = :caller AND (:status IS NULL OR status = :status)
GROUP BY status ORDER BY status
```

- `:status` is the value the caller sent (null when not sent); `:caller` is the caller's id and `:role` their role.
- `input` names each value with its datatype, whether it must be sent, and where it is sent (`in`): `"path"` for a name in braces in the path (`/task/{id}/close`), `"query"` for the query string, `"body"` for a JSON body on a POST or PUT route. One input may be a `file`: the body as sent. Electron's own routes are declared the same way (`electron core` shows them).
- The route appears on the API page with what it takes.
- Ids from 1000 are yours. The statement decides what a caller may see, so write that into it.

## A route in code

Write a route in SQL whenever one statement does the job. When it cannot (a call to another system, a remote file, heavy processing, an answer that is a file), write that route in Rust. Your project then has a small program of its own, which starts Electron as a library:

```toml
# Cargo.toml
[dependencies]
electron = { git = "https://github.com/atom36942/electron", tag = "v4.0.0" }
```

```rust
// src/main.rs
use electron::{Answer, Call, Failure};

async fn hello(call: Call) -> Result<Answer, Failure> {
    Ok(Answer::json(format!("hello {}", call.text("name").unwrap_or("you"))))
}

fn main() {
    electron::Project::new().route("hello", hello).start()
}
```

```json
{
  "GET /hello": {
    "id": 1001, "is_active": true, "is_token": false, "role": null, "is_permission": false, "user_check_mode": null,
    "rate_limit": {"limit": 60, "window_sec": 60}, "is_log": true, "cache": null,
    "sql": null, "code": "hello", "is_one_row": null,
    "input": {"name": {"datatype": "text", "is_required": false, "in": "query"}}
  }
}
```

Run it with `cargo run --release` in the project's folder, in place of `electron`. The entry names the function (`code`), so the route is locked, limited, cached and logged like any other; a function no entry names stops the start. Inside it you have the checked inputs, the caller, a Postgres connection of Electron's pool, your own settings (`app_...` keys of `.env`) and the file a caller sent. A project's program can also declare jobs that run every so many seconds. [GUIDE.md](GUIDE.md) has all of it, and the folder [example/](example) is a whole small project with code.

## Static files and pages

Every file in the folder `static/` is sent at `/static/<path>`: a script, a style, an image, a font, a `.json` or `.csv` file. A page is a static file with a short address: `/page/<name>` is `static/<name>.html`, or the `index.html` of a folder `static/<name>/`. A page links its own files like this:

```html
<script src="/static/task/js/app.js"></script>
```

Set `config_root_page` to a page's name to show it at `/`.

Static files are public (no login), read once at start (a change shows after a restart), and limited to 5 MB a file and 64 MB together. A page loads scripts, styles, fonts and images only from the server itself, so put a library's file in `static/` (a link to a CDN is blocked by the browser). Files that users upload are not part of this.

## Users

- `POST /signup` and `POST /login` take `username`, `password` and `role`, and answer an access token (1 hour) and a refresh token (30 days). `POST /token-refresh` renews them.
- The role is sent by the page, not typed by the user: each app page serves one role.
- Everything a logged-in user does with their own data is under `/my`.

## Reading rows

A route that reads a table takes the same keys in its query string: `column`, `filter`, `order`, `limit`, `after`.

```
GET /admin/user-read?column=id,username,role&filter=[["role","in",[2,3]],["username","ilike","%ra%"]]&order=created_at desc&limit=50
```

The answer is `{"rows": [...], "after": "..."}`; send `after` back to get the next page. [GUIDE.md](GUIDE.md) lists every key and every filter operator, and how rows are counted, written, switched off and imported.

A sixth key, `relation`, brings data from another table into each row: a post's author, its last comments, how many likes it has.

```
relation=[{"table":"users","from":"parent_id","to":"id","take":"row"},{"table":"users","from":"id","to":"parent_id","take":"count"}]
```

## The log

A route with `"is_log": true` in `api.json` writes one row per request to the table `log_api`: who called, which route, the answer's code, how long it took and the error if any. Never a body, so no password reaches it. Rows are written in batches every few seconds, and kept 30 days. Every answer carries `x-request-id`, which is also in its log row, so a call someone reports can be found.

## A database in the cloud

Write `sslmode=require` at the end of `config_postgres_url` and the connection is encrypted and the server's certificate checked.

## Test

```bash
cargo test --release
```

The tests start the real server against the database of `.env`, so point that at a throwaway local database, never a real one.

## More

[GUIDE.md](GUIDE.md) (`electron guide`) is the reference for building a project. `AGENTS.md` in this repo is the reference for Electron itself: every rule, every key, and what is not built yet.

## Licence
MIT, see [LICENSE](LICENSE).
