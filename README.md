# Electron

[![test](https://github.com/atom36942/electron/actions/workflows/test.yml/badge.svg)](https://github.com/atom36942/electron/actions/workflows/test.yml) [![release](https://img.shields.io/github/v/release/atom36942/electron)](https://github.com/atom36942/electron/releases/latest) [![license: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE) ![Rust](https://img.shields.io/badge/Rust-Postgres-orange)

A Postgres-first server in Rust: one Postgres database and one server are the whole backend. Built in: users, tokens, roles and permissions; read, filter, relate, group, export, create, update, delete and import on any table; messages between users; an API log; two pages (`/page/api`, `/page/monitor`); `electron pgweb`, a database tool on the developer's machine. A project adds its tables, access rules and routes as JSON and SQL files, and code only where Postgres cannot do the work.

## Three ways to use Electron

1. Try it, or use only its built-ins: clone this repo; its root runs as the empty project (`cargo run --release`).
2. A project of files only: `cargo install --locked --git https://github.com/atom36942/electron --tag v1.0.1 electron`, then `electron new <folder>`.
3. A project with code: Electron as a library in the project's own `Cargo.toml` ([example/](example)).

How each is set up, run and logged into: `electron guide start`.

## Where each rule lives

| File | Holds |
|---|---|
| [GUIDE.md](GUIDE.md) and `docs/guide/<topic>.md` | Building a project on this version: every file, key, route and rule, one topic each (`GUIDE.md` is the index); packed in the program, printed by `electron guide`, `electron guide <topic>`, `electron guide all` |
| [CHANGELOG.md](CHANGELOG.md) | Every version: what is new, what a project must change, what a caller sees differently |
| [AGENTS.md](AGENTS.md) | Changing Electron itself: rules, layout, tests, and the index of the internals in `docs/internal/` |

## Licence
MIT, see [LICENSE](LICENSE).
