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

| Read | For |
|---|---|
| [GUIDE.md](GUIDE.md) | Building a project: every file, key, route and rule of this version |
| [CHANGELOG.md](CHANGELOG.md) | Every version: what is new and what a project changes |
| [AGENTS.md](AGENTS.md) | Working on Electron itself |

## Start a project

A project is a folder of its own that holds your settings, your tables, your routes and your pages, and no code unless a route needs it. Electron's own tables (`users`, `log_api`, `message`, and `test` to try things on), routes and access rules are inside the program, and every project inherits them.

You need Rust (to install the program once) and a Postgres database.

1. Install Electron at a version:

```bash
cargo install --git https://github.com/atom36942/electron --tag v5.0.1 electron
```

2. Make a folder with these files, each starting as the one line of its row (the same empty project is this repo's [tests/project/](tests/project)):

| File | To start | What you write in it |
|---|---|---|
| `.env` | The eight settings | One `key=value` per line: the database, two secrets and five choices, all mandatory ([GUIDE.md](GUIDE.md), Settings) |
| `schema.json` | `{"extension": [], "table": {}, "extend": {}, "sql": {}}` | Your tables, and what you add to Electron's |
| `meta.json` | `{"label": {}}` | The words for your codes, and any key of your own; `GET /info` sends it whole |
| `api.json` | `{}` | A route of Electron's you change, or a route of your own |
| `access.json` | `{}` | Which of your tables each route reaches, and which of their columns |
| `static/`, `sql/` | No folder | Your pages and static files; the statements of your own routes |
| `AGENTS.md` | One line | See Build it with an AI agent |

3. In the project's folder, see what a start would change in the database, then start:

```bash
electron schema-plan
electron
```

It listens on port 3000 (set `PORT` for another). Anything wrong in any file stops the start with a message that names the problem.

## Build it with an AI agent

The rules for building a project are [GUIDE.md](GUIDE.md). They are also inside the program, so they always match the version you installed. Put one line in your project's `AGENTS.md` and your agent reads them before it writes anything:

```
Run `electron guide` and follow it.
```

`electron core` prints the tables, routes, access rules and statements every project inherits.

## What you get

| Open | What it is |
|---|---|
| `http://localhost:3000/page/api` | Every route, yours too, with a runner to try it. Log in as `admin`, role `1`, with the root password |
| `http://localhost:3000/page/monitor` | Users, the API log, the database, memory and the server, each on its tab |
| `http://localhost:3000/page/pgweb` | A database tool for developers: tables, rows, editing, SQL, downloads. It works on the machine the server runs on |
| `http://localhost:3000/health` | Whether the server reaches Postgres |
| `http://localhost:3000/info` | The version, who may sign up, the name of each permission, and your `meta.json` whole |

What a project is made of, each with its section of [GUIDE.md](GUIDE.md):

| You want | You write | Section |
|---|---|---|
| Tables, with their rules and indexes | `schema.json` | Tables |
| Words for codes, lists for your pages | `meta.json` | Everything else |
| To say which tables and columns a route reaches | `access.json` | Who reaches what |
| To switch a route on or off, limit it, cache it, log it | `api.json` | Routes |
| A route of your own in SQL | An entry and a file of `sql/` | A route in SQL |
| A route, a job or a setting in Rust | A small program that starts Electron as a library ([example/](example)) | A project with code |
| Pages and static files | `static/` | Static files and pages |
| Login, tokens, users | Nothing: `POST /signup`, `POST /login`, the `/my` and `/admin` routes | Calling the routes |
| To read, filter, join, count and write rows | Nothing: the object routes | Reading rows, Relation, Group, Writing rows |
| To check a project before its first user | | Security checklist |

A route of your own is one entry of `api.json` and one statement:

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

`:status` is the value the caller sent, `:caller` the caller's id. The route is checked like every route before it runs, and appears on the API page with what it takes.

## Upgrade

Install the newer version with the same command and start again; a project with code changes the `tag` in its `Cargo.toml` and builds. Your files change only when a major version says so, and `electron schema-plan` shows what the start would change in the database first. [CHANGELOG.md](CHANGELOG.md) says what each version changes, and [GUIDE.md](GUIDE.md), Upgrading, the steps to this one.

## Test

To work on Electron itself, clone this repo. It is laid out as a project is: the four files, `sql/` and `static/` at its root are Electron's own, the ones every project inherits, so a start in the root stops and says so. The empty project to run it in is `tests/project/`: write a `.env` there (the eight settings, pointing at a throwaway local database), then run the server in that folder, and the tests from the root.

```bash
cd tests/project && cargo run --release
```

```bash
cargo test --release
```

The tests start the real server against the database of `tests/project/.env`. `example/` is a project with code, run the same way in its folder with a `.env` of its own.

## Licence
MIT, see [LICENSE](LICENSE).
