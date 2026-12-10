# start
A project is a folder of files (the table of `electron guide`), started by the program `electron` in it; with code (routes in Rust, jobs, settings of its own), the same files started by the project's own program.

| Way | Get it | A project is | Run |
|---|---|---|---|
| 1. Try it, or use only its built-ins | `git clone https://github.com/atom36942/electron` | The repo: its root runs as the empty project, with a `.env` there | `cargo run --release` in the root |
| 2. Files only | `cargo install --locked --git https://github.com/atom36942/electron --tag <version> electron` | A folder of its own, made by `electron new <folder>`: `.env`, the three JSON files; `sql/`, `static/` when needed | `electron schema-plan`, then `electron`, in that folder |
| 3. With code | Electron as a library in the project's `Cargo.toml` (`electron guide code`) | Way 2's files plus `src/` | `cargo run --release` in that folder |

First steps:
1. `electron new <folder> [--postgres-url <url>]` (Electron is installed apart, never copied in): a new folder holding a ready project. `.env` with the three secrets, two of them generated, `config_postgres_url` the local database named after the folder (`postgresql://localhost/<folder>`) or the URL of `--postgres-url <url>` ; `settings.json` `{}`, every setting at Electron's default (`settings`; `/` shows the API page); `schema.json` and `api.json` empty; `tests.json` with one test (`test`); `AGENTS.md` with the line "Run `electron guide` and read the topics you need. After editing a JSON file run `electron format`, then `electron test`."; `.gitignore` (`.env`); the files-only `Dockerfile` at this version, copying the folder (`sql/`, `static/` too once added) but what `.dockerignore` names (`.env`, `.git`) (`deploy`). It refuses a folder that holds anything, and prints the files and the next commands, never a secret.
2. `createdb <folder>` (the local database; a throwaway one, never a real one), `electron schema-plan`, then `electron`: it serves on port 3000. Check `/health`; on `/page/api` (every route with its inputs and a runner) log in as `admin`, role `1`, with `config_root_user_password` of `.env`.
3. Then edit: `schema.json` the tables (`schema`), `settings.json` words for coded columns (`label`) and values pages need (`public`) (`settings`), `api.json` changes to Electron's routes and the project's own (`routes`), and what each object route reaches (`access`); `sql/` one file per route in SQL (`sql`), code only when Postgres cannot (`code`); `static/` pages (`static`). After each change: `electron format`, `electron schema-plan`, `electron`, `electron test`. Before the first user: `electron guide security`.

Rules:
- Postgres first: data, types, rules, filters, sums. No other store, no other server.
- Electron's routes first, then a route in SQL, then code (`electron guide routes`).
- `schema.json`, `tests.json` and each `api.json` entry of the project's own: a missing key means nothing (`null`, `false`, `[]`, `{}`), and a key written so is refused (`electron format` leaves them out); except `schema.json`'s four top keys, shown empty when none (`electron guide schema`). `settings.json`: a missing key of Electron's holds its default, and one written at it is refused. An unknown or repeated key (at any depth) stops the start. The three JSON files always exist.
- Never change what Electron holds (its tables' columns, guards, a route's work or id); what is missing is asked of Electron and comes with a version. `electron core` output is read, never copied: a `schema.json` that is Electron's own stops the start.
- Anything wrong stops the start, named, all problems at once. Files are read only at start. Commands: `schema-plan`, `guide`, `core`, `format`, `test`, `new`, `pgweb`; any other word stops. `--json`: `electron guide errors`.
- The JSON files are always in `electron format` layout (one route, column, index, label table per line, as the examples here): run it after editing; `electron format --check` changes nothing and fails naming the files not in it. Values and key order are kept; a file that is not JSON is refused. Never checked at start.
- Names (tables, columns, checks, `sql` entries and files, inputs, `code`, settings, jobs): lowercase letters, digits, `_`, starting with a letter; tables, columns, checks 63 characters at most.
- Users are deactivated, never deleted. `users` is never written through an object route, nor are `log_api`, `job_run`, `log_change` and `message` (`is_system`).
- Try things on a throwaway local database, never a real one.
- The folder may hold other folders and files of its own (`docs/`, `data/`): a start reads only `.env`, the three JSON files, `sql/` and `static/`, and ignores the rest; `tests.json` is read only by `electron test`.
- Files at run time: a route in SQL cannot read one (it runs in Postgres). Without code, data needed at run time goes into a table (a CSV through `POST /admin/object-import-create/{table}`, `electron guide write`), public files into `static/`; private files need code (`electron guide code`).
