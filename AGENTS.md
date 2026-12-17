# Electron agent guide
For an agent changing Electron itself: a minimal Postgres-first server in Rust. What a project may write and what a caller sees is the guide (`electron guide <topic>`); Electron's internals are `docs/internal/` (index below; `docs/guide/` is the guide): read the ones your change touches. A step is done when its test passes and the docs match.

## Rules
- Explicit over implicit: nothing happens that is not written; no hidden default, no guessed value.
- One way to do each thing. A rule that needs an exception is changed instead.
- Postgres owns the data (types, checks, uniqueness, filter, sort, page). Rust owns the request (token, role, rate limit, cache, hashing). A trigger is only a guard (the `electron_*` ones); no business logic in the database.
- Fail at startup, not at run time: anything wrong stops the server, named; all problems of a step are listed at once.
- No bare value in logic: every number and fixed value is a named constant with its unit (`_SEC`, `_KB`, `_MAX`). A message is written where it is raised.
- A rule code can check is checked (a test or startup), not left as a sentence.
- Every route (Electron's, a project's in SQL or in code) has exactly one `api.json` entry (keys `middleware::ENTRY_KEY`, written only where they say something), and the one middleware checks the request against it before the work runs. One mechanism for all: an entry names its work (`sql`, or `code`: a function registered by name) and its `input`; the router is built from the entries; one function reads what a caller sent. Electron adds its own routes the same way. No route without an entry, no registered function without one; nothing public registers a route that skips this.
- No leftovers: no unused, commented-out or compatibility code, no "for later" hook.
- A feature is added only when a real project needs it, with its test. A library only when writing it ourselves would be worse.
- Each file reads top to bottom in the order things happen. Comments: only what code and names can't say (why, invariant, trap, where a rule is held), terse.
- A route or file name is one word when one word says it (`/health`, `load.rs`).
- A file holds one major job, done fully (`middleware.rs`: check every request against its entry). A new file for a new job, never to shorten one; at most 600 lines (`core::tests::no_file_is_over_the_line_cap`), else split along a real seam (tests: `foo/tests.rs`).
- One name per value: file, code, messages, docs (`read_limit_max`). `.env` only secrets, `settings.json` the rest; `constant.rs` internal.
- Code: no `unsafe` (forbidden in `Cargo.toml`); no standard lint may warn (`[lints]`; CI runs `cargo clippy --release --all-targets`).
- Never print `.env` values (key names only). Commit and push only when asked.

## Layout
The repo is laid out as a project on Electron is: Electron's own files at the root, Rust only in `src/` (`core::tests::src_holds_only_rust`): SQL only code reads is a `const` in Rust.

| Place | Holds |
|---|---|
| Root: `schema.json`, `api.json`, `settings.json` (every setting at its default: the defaults' source), `sql/`, `static/` (Electron's labels are `core::LABEL`) | What every project inherits, packed by `include_str!`. No Rust. A start here runs as the empty project (`docs/internal/core.md`) |
| `static/` | Electron's pages (`api.html`, `monitor.html`: `docs/internal/builtin.md`; `pgweb.html`: `electron pgweb` only) |
| `src/` | `lib.rs` (library root), `main.rs` (the program `electron`), `command.rs` (the program's words; `--json` answers), `start.rs`, `redis.rs`, `test.rs` (`electron test`), `project.rs` (the public surface), `config.rs`, `constant.rs`, `load.rs` (+`load/`), `core.rs` (packs Electron's files, lays a project's on them), `guide.rs` (`electron guide`: `GUIDE.md` and its topics), `format.rs` (`electron format`), `new.rs` (`electron new`), `pgweb.rs` (+`pgweb/`, `electron pgweb`), `release.rs` (tests: one version everywhere) |
| `src/router/` | `mod.rs` (Electron's route functions, registered by name; the router built from entries), `middleware.rs`, `input.rs` (what a route takes; the one reader of what a caller sent), `response.rs`, `openapi.rs` |
| `src/function/` | The work behind routes, one file per subject (`read.rs`, `object.rs`, ...); folders: `access/`, `object/`, `read/` |
| `src/postgres/` | `mod.rs` (connections), `schema.rs`, `apply.rs` (the database made to match `schema.json`) |
| `.env` (root) | The secrets of development and the tests (never in Git; a throwaway local database) |
| `example/` | A project with code (`electron guide code`) |
| `docs/` | Two folders by reader: `guide/`, one file per guide topic (listed by `GUIDE.md`, packed); `internal/`, one file per subject of Electron's internals (listed below, never packed) |

## Docs
A fact is written in one file and pointed to from the others; written for an AI reader: terse, present tense, only what exists.

| File | Holds |
|---|---|
| `README.md` | The entry point: what Electron is, the three ways to use it, where each rule lives. No history; nothing the guide says in full |
| `GUIDE.md` | What `electron guide` prints: what Electron is, a project's files, how to read a topic, the index (`Topics:`, one line `<name> — <line>` per topic; under `GUIDE_INDEX_BYTES_MAX`, about 625 tokens) |
| `docs/guide/<topic>.md` | One guide topic, starting `# <topic>`; packed only when the index lists it (`guide::TOPIC`, an explicit list held to the index). `electron guide <topic>` prints it, `electron guide all` `GUIDE.md` then every topic; an unknown word stops with the list. Refusal messages point to a topic (`see 'electron guide code'`). Changed in the step that changes what a project may write |
| `docs/internal/<name>.md` | One subject of Electron's internals, starting `# <name>`, listed in the index below (a name no topic has) |
| `CHANGELOG.md` | Every version's changes, newest first (`docs/internal/release.md`); the release notes are its entry |
| `AGENTS.md` | This file: rules, layout, run, release and the index; under `AGENTS_WORDS_MAX` words (`guide::tests`) |

Tests (`guide::tests`): every file of `docs/` is listed by exactly one of `GUIDE.md` and this index, and every line has its file; every index line parses; every `electron guide <word>` in `docs/`, `GUIDE.md`, `AGENTS.md`, `README.md`, `src/` and `tests/` names a topic. More tests of the guide's text: `docs/internal/commands.md`.

## Index of `docs/` (internals)
docs/internal/core.md — a project's three files laid on Electron's; static files; upgrading
docs/internal/entries.md — routes as `api.json` entries: keys, the closed loop, inputs and the one reader
docs/internal/statements.md — routes in SQL: `:name` values, `electron_refuse`, `check_sql`, jobs in SQL
docs/internal/library.md — a project with code: the public surface, `Call`, jobs and their scheduler, `example/`
docs/internal/config.md — `.env` secrets, `settings.json`, limits
docs/internal/postgres.md — the schema applied; the pool, shared lanes and trips
docs/internal/middleware.md — the checks before every route: token, role, rate limit, CORS; the cache; Redis
docs/internal/answers.md — every answer's headers and shape; what Postgres refuses; limits that protect the server
docs/internal/access-rules.md — `access`: the routes that take one, allow and block lists, `users`
docs/internal/writes.md — object create, update, switch, delete, buffer, import
docs/internal/read-engine.md — the read engine, relations, paging; group, export, query
docs/internal/accounts.md — users, passwords, tokens, logout, an admin's reach
docs/internal/startup.md — the start, step by step
docs/internal/commands.md — `core`, `guide`, `format`, `new`, `pgweb`, `--json`; `electron test`
docs/internal/builtin.md — Electron's routes; messages, monitor, API log, change log, jobs, API page
docs/internal/release.md — the version, its places and their test; the steps; the CI job that tags and publishes
docs/internal/benchmark.md — measured speed, trips per route, re-run
docs/internal/tests.md — how `cargo test` runs the server and its databases; CI
docs/internal/gaps.md — what projects needed that Electron lacks, ranked: the source for what to build next

## Run and test
- Run: `cargo run --release` in the root (port 3000 or `PORT`), as the empty project; `cargo run --release -- <command>` the same. `example/` runs the same in its folder with its own `.env`.
- Test: `cargo test --release` from the root, with a local Postgres (root `.env`) and Redis; `cargo clippy --release --all-targets --locked` (root and `example/`); `electron format --check` (root and `example/`). How the tests run and CI: `docs/internal/tests.md`.

## Release
Only when the user says, and only by CI: `docs/internal/release.md`.

## Not yet
No foreign key but `parent` (`parent_id`, `created_by_id` are plain numbers). Not in `schema.json` until a feature needs them: generated columns (with search), more datatypes. No file store: routes get sent files. A route in SQL answers JSON only. The public surface cannot add a middleware, a WebSocket or a streamed answer. Encrypted connections not yet run against a real hosted database.
