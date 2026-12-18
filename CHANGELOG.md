# Changelog

Every version of Electron, the newest first: what is new, what a project must change, and what a caller sees differently. `GUIDE.md` and `docs/guide/` (`electron guide`) and `README.md` describe only the present version.

## 2.0.0 (2026-12-18)

**Changed**
- PgWeb is removed: the command `electron pgweb [--port]`, the page `/page/pgweb` and the setting `server.is_pgweb` are gone, with the guide topic `pgweb`. The database tool is now its own project, pgquark (https://github.com/atom36942/pgquark), which needs no Electron. `/openapi.json` lists only `api`, `monitor` and the project's pages; `electron pgweb` is refused as an unknown command.

**What a project must change**
- A `settings.json` that sets `server.is_pgweb` drops the key: the start now stops on it as an unknown setting. A project that used PgWeb uses pgquark instead.

## 1.3.0 (2026-12-16)

**New**
- Export `relation`: each relation adds one column at the end of the CSV: `take` `row` with one `column` (`users.username` for `assigned_to_id`, `"as": "assigned_to"`), or `count`, `sum`, `avg`, `min`, `max`; `rows` and a `row` of several columns are refused (400). A `/public`, `/private` or `/my` export now also takes `users` from its tier's read, with the read's `allowed_column`, for relations only: `users` itself is still never exported.

**What a project must change**
- Nothing. An export that wants usernames lists `users` (`allowed_column`, e.g. `["id", "username"]`) under its tier's `object-read` and sends the relations.

## 1.2.0 (2026-12-16)

**New**
- Export `label=true` (`GET /<tier>/object-export/<table>`): a column with words in `settings.json` `label` is written as the word of its code (`status` 2 → `In Progress`), so a CSV for people needs no lookup. A code without a word stays the number, an empty value stays empty; `filter` and `order` still take codes. Off by default: the file is as before.

**What a project must change**
- Nothing. A page that wants words adds `label=true` to its export URL.

## 1.1.0 (2026-12-15)

**Changed**
- A btree index ends with the table's primary key, in its last column's direction, unless its `on` names a key column (`created_at` → `created_at, id`; `status desc` → `status desc, id desc`). Every read's order ends with the primary key, so an index on `created_at` alone made `order=created_at desc` sort every row sharing the newest `created_at` (one transaction's inserts share it): 73,000 rows for a 20-row page in a benchmark. Now the page reads 20 index entries. A filter with the default order (`status = 1`, newest first) is served by the index the same way. Electron's own tables' indexes get it too.
- Index names follow `on` with the key (`task_created_at_id_btree`); a problem with an index quotes `on` as built.

**What a project must change**
- Nothing in its files. The first start on this version builds each btree index again under its new name (without blocking writes; the start waits for it) and removes the old one. A file listing both `x` and `x, id` stops the start: they are now one index.

## 1.0.1 (2026-12-12)

**Changed**
- Rust edition 2024 (was 2021); newer libraries: `argon2` 0.6, `base64` 0.23, `deadpool-postgres` 0.15, `tokio-postgres-rustls` 0.14, and every other library at its latest compatible release. Random values (salts, tokens, secrets) come from the system through `getrandom`.

**What a project must change**
- Nothing. Passwords stored before still log in (same Argon2id format). A project with code builds with Rust 1.85 or newer (edition 2024).

## 1.0.0 (2026-12-10)
The first release. Electron is a Postgres-first HTTP server in Rust: one Postgres database and one server are a project's whole backend. A project is files, read at start; anything wrong stops the start, every problem named. Its rules: `electron guide` (index), `electron guide <topic>`.

**Install**
- Files only: `cargo install --locked --git https://github.com/atom36942/electron --tag v1.0.0 electron`, then `electron new <folder>`.
- With code: Electron as a library in the project's `Cargo.toml` (`electron guide code`).

**A project's files**
- `.env`: secrets only (`config_postgres_url`, `config_token_secret_key`, `config_root_user_password`; optional `config_redis_url`, `app_<name>` secrets).
- `settings.json`: every other setting, only where it differs from Electron's default (`server`, `user`, `limit`, `label`, `job`, `public`, the project's own groups); `GET /info` sends `limit`, `label`, `public`.
- `/` shows the API page (`server.root_page`: another page, or `null` to answer `ok`). PgWeb, the database tool for any Postgres URL, is `electron pgweb` and `/page/pgweb` of a server for callers on this machine only (`server.is_pgweb`; never behind a proxy).
- `schema.json`: tables, columns, unique rules, checks, indexes, `parent` links, `is_log_change`, extensions and own SQL; the database is made to match at start (`electron schema-plan` shows the changes first).
- `api.json`: one entry per route, Electron's and the project's: `id`, `is_public`, `is_off`, `role`, `is_permission`, `user_check_mode`, `rate_limit`, `is_unlogged`, `cache`, `body_mb`, `sql`, `code`, `input`, `is_one_row`, `check_sql`, `core`, `access`; a key written only where it says something.
- `sql/`: routes and jobs in SQL (`:name` values, `:caller`, `:role`, `electron_refuse`); `static/`: pages and files; `tests.json`: tests run by `electron test`; `Cargo.toml`, `src/`: routes, jobs and settings in Rust, only where Postgres cannot.

**Built in**
- Users: signup, login, access and refresh tokens (JWT), logout, roles, permissions by route id, password and username changes, deactivation; the root user (`admin`, role 1) from `.env`.
- Object routes on any table, four tiers (`/public`, `/private`, `/my` by owner column or owner path, `/admin`): read (columns, filters, order, keyset pages, relations), group, CSV export, create, update, deactivate, activate, delete, CSV import, buffered create; what each reaches is its `access`.
- Messages between users (`/my/message-*`, off as shipped); an API log, a change log, jobs on schedules (SQL or Rust) with their runs; rate limits and an answer cache in memory or Redis; `GET /health`, `GET /info`, `GET /openapi.json`.
- Pages: `/page/api` (every route, a runner), `/page/monitor` (users, API log, database, memory).
- Commands: `schema-plan`, `guide`, `core` (Electron's own tables, routes, access, jobs), `format` (`--check`), `test`, `new`, `pgweb` (the database in the browser, this machine only); `--json` for machine-read answers.

**Versions from here**
- Major: a project must change its files, or the public Rust surface changes. Minor: something new. Patch: a fix.
- Each release's entry here says what a project must change. Upgrading: `electron guide upgrade`.

**What a project must change**
- Nothing: the first version.
