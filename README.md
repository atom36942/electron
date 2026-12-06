# Electron

A Postgres-first server in Rust: one Postgres database and one server are the whole backend. Built in: users, tokens, roles and permissions; read, filter, relate, group, export, create, update, delete and import on any table; messages; an API log; three pages (`/page/api`, `/page/monitor`, `/page/pgweb`). A project adds its tables, access rules and routes as JSON and SQL files, and code only where Postgres cannot do the work.

## Three ways to use Electron

| Way | Get it | A project is | Run |
|---|---|---|---|
| 1. Try it, or use only its built-ins | `git clone https://github.com/atom36942/electron` | This repo: its root runs as the empty project. A `.env` at the root (the three secrets; `settings.json` is committed: `electron guide settings`) | `cargo run --release` in the root |
| 2. A project of files only | `cargo install --git https://github.com/atom36942/electron --tag v7.0.0 electron` | A folder of its own, made by `electron new <folder>`: `.env`, `settings.json`, `schema.json`, `api.json`, `meta.json`; `sql/` and `static/` when needed | `electron schema-plan`, then `electron`, in that folder |
| 3. A project with code | Electron as a library in the project's own `Cargo.toml`, at a tag | Way 2's files, plus `src/` with its routes, jobs and settings (`app_`) in Rust ([example/](example)) | `cargo run --release` in that folder |

Port 3000 (`PORT` for another). Log in on `/page/api` as `admin`, role `1`, with `config_root_user_password`. A project's `AGENTS.md` (written by `electron new`) holds one line: "Run `electron guide` and read the topics you need. After editing a JSON file run `electron format`, then `electron test`."

## Where each rule lives

| File | Holds |
|---|---|
| [GUIDE.md](GUIDE.md) and `docs/guide/<topic>.md` | Building a project on this version: every file, key, route and rule, one topic each (`GUIDE.md` is the index); packed in the program. `electron guide` prints `GUIDE.md`, `electron guide <topic>` one topic (`cache`, `rate-limit`, ...), `electron guide all` everything. `electron core` prints what every project inherits; `electron format` lays out the three JSON files (`--check` only fails); `electron test` runs a project's `tests.json` on a database of its own; `electron new <folder>` makes a ready project |
| [CHANGELOG.md](CHANGELOG.md) | Every version: what is new, what a project must change, what a caller sees differently |
| [AGENTS.md](AGENTS.md) | Changing Electron itself: rules, layout, tests (`cargo test --release` in the root, against the root's `.env`, a throwaway database), and the index of the internals in `docs/` |

## Licence
MIT, see [LICENSE](LICENSE).
