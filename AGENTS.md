# Electron agent guide
A minimal Postgres-first server in Rust: Postgres and one server, nothing else. Read by agents: dense on purpose. It holds only what exists; a step is done when its test passes and this file matches.

## Rules
- Explicit over implicit: nothing happens that is not written. No hidden default, no guessed value.
- One way to do each thing. If a rule needs an exception, change the rule.
- Postgres owns the data (types, checks, uniqueness, filter, sort, page). Rust owns the request (token, role, rate limit, cache, hashing). A trigger is only ever a guard; no business logic in the database.
- Fail at startup, not at run time: anything wrong stops the server with a message naming the problem; all problems of a step are listed at once.
- No bare value in logic: every number and fixed value is a named constant with its unit (`_SEC`, `_KB`, `_MAX`). A message is written where it is raised.
- A rule that code can check is checked (a test or startup), not left as a sentence.
- No leftovers: no unused code, commented-out code, compatibility code or "for later" hook.
- A feature is added only when a real project needs it, and it arrives with its test.
- A library is added only when writing it ourselves would be worse.
- Each file reads top to bottom in the order things happen. Comments say why, never what.
- A route is one word when one word says it (`/health`); so is a file name (`load.rs`, `schema.json`).
- A file holds one major job and does it fully (`middleware.rs`: check every request against its entry). A new file is created when a new job appears, never to make a file shorter; it is split only past about 500 lines, along a real seam. `src/` is flat; only PgWeb, a tool of its own, has a folder.
- A setting has one name everywhere: `.env`, `config.rs`, the code and every message (`config_postgres_url`).

## Settings
The single source of truth is `src/config.rs`: the `Config` struct holds exactly the settings needed to start the project, each field named as its `.env` key, and nothing else. Anything derived from them (the loaded schema, its shape) is internal and lives in the code that uses it. `src/load.rs` reads and checks them; a test fails when a key is not a field of `Config`. The code reads a setting only as `config.<key>` (`config.config_is_read_only`).

This project has 6 settings, all mandatory, all in `.env`:
| Key | Value |
|---|---|
| `config_postgres_url` | The one Postgres database |
| `config_token_secret_key` | Signs the login tokens; 32+ characters |
| `config_root_user_password` | Password of the admin user; 8+ characters |
| `config_is_read_only` | `false`: the main database. `true`: a read replica |
| `config_postgres_schema_path` | Path of the JSON file that lists the tables (`schema.json`) |
| `config_api_path` | Path of the JSON file with one entry per route (`api.json`) |

- `.env`: one `key=value` per line, no quotes. A missing, empty, repeated or unknown key stops startup. There is no `.env.example`; this table and `src/config.rs` are the list.
- A value that fits on one line is written in `.env`; a value with structure is a JSON file at the top level and `.env` holds its path (`config_<what>_path`).
- A key is added only when a deployer must consciously choose it, and in `src/config.rs`, `src/load.rs` and this table together. Everything else is a standard in `src/constant.rs`, which nothing outside overrides except `PORT` (the host sets it).
- Source: `.env` in the folder Electron is started from; only when that file does not exist, the process environment (how a host passes settings). Never both.
- `config_is_read_only=true` is one fact every writing part asks: the schema is skipped and every connection is opened read-only, so Postgres refuses any write. `false` on a read-only database stops startup.

## Schema (`schema.json`)
A list of tables: `{"name", "column": [{"name", "datatype", "null"}]}`; every key is mandatory, an unknown key stops startup.
- Names: lowercase letters, digits and `_`, starting with a letter. Datatypes: `POSTGRES_DATATYPE` in `constant.rs`.
- Every table also gets the base columns (`POSTGRES_COLUMN_BASE`: `id`, `created_at`, `created_by_id`, `updated_at`, `updated_by_id`); a schema file never lists them.
- Startup only adds: a missing table or column is created; a column that exists with another datatype or null rule stops startup; anything else in the database is left alone. One transaction under an advisory lock.

## API registry (`api.json`, `src/middleware.rs`)
One entry per route, keyed `"METHOD /path"` exactly as `router.rs` lists it. Every entry has the same keys, all mandatory (a key that does not apply is written `null` or `false`); an unknown or missing key stops startup and names the route.
| Key | Value | Meaning |
|---|---|---|
| `id` | A unique number, 1 or more | The route's id |
| `is_active` | `true` / `false` | `false`: the route answers 404 |
| `rate_limit` | `null` or `{"limit", "window_sec"}` | Calls one address may make per window; over it 429 with `Retry-After` |

- The closed loop, checked at startup (`src/load.rs`): every route has an entry and every entry has a route; ids are unique. A test fails when the repo's `api.json` and the routes differ.
- One middleware (`middleware::check`) runs before every route, in this order: 1 the entry (`HEAD` uses the `GET` entry), 2 the rate limit, 3 the route. Nothing else decides whether a request may proceed. A path or method no route has never reaches it.
- State is in memory, one process: rate limit windows start at a caller's first call; ended ones are removed on a timer.
- A key is added to `Entry` and to every entry of `api.json` in the step that builds its feature. Decided and still to come: `is_token`, `role` (`null` or a list), `is_permission`, `user_check_mode` (`null`, `token`, `memory`, `postgres`) with login; `cache` (`ttl_sec`, `is_per_user`) with the cache; `is_log` with the log.

## Startup (`src/main.rs`, only startup, in this order)
1. Read and check the settings and the files they point to, and that `api.json` matches the routes (`src/load.rs`).
2. Open the Postgres pool and run one query (`src/postgres.rs`); stop if it does not answer.
3. Apply the schema, unless read-only.
4. Serve.

## Routes (`src/router.rs`)
Every route is listed there once (`.add(Method::GET, "/health", health)`), with its function below the list, in sections in this order: index, page, pgweb. The same list gives the server its routes and `api.json` its keys. A route function is thin: it reads the request, calls one function of the subject's file and returns its answer. The logic lives in the subject's file (`postgres.rs`, `pgweb.rs`), which knows nothing about routes.
| Route | Answer |
|---|---|
| `GET /` | The server is running; touches nothing else. |
| `GET /health` | Postgres answers: 200, else 503. |
| `GET /page/{name}` | A page packed inside the program: `pgweb`. |
| `POST /pgweb` | One PgWeb action, named in the body (see PgWeb). |

Every answer has one shape (`src/response.rs`): `{"status": 1, "message": ...}` when it worked, `{"status": 0, "message": ...}` when it did not, with the HTTP code saying why. An unknown path is 404 `route not found`; a wrong method is 405 `method not allowed`. A route returns `Answer`: `Ok(ok(...))` or `Err(Failure(code, message))`.

## PgWeb (`src/pgweb.rs`, `src/pgweb/`)
A database tool beside Electron, separate from Electron's own database: it connects to any Postgres URL typed in its page. It is the one part with its own folder.
| File | Its one job |
|---|---|
| `src/pgweb.rs` | The connection, the request check, the action list, the lists of what the database holds (`schema`, `info`, `catalog`, `detail`), and what the others share |
| `src/pgweb/grid.rs` | The table grid: `rows`, `row`, `update_cell`, `insert_row`, `delete_row` |
| `src/pgweb/console.rs` | The SQL console: `query`, `cancel`, `stream` (download), and the guards on typed SQL |
| `src/pgweb/health.rs` | The two monitoring screens: `health`, `server` |
| `src/pgweb/encode.rs` | Writes Postgres values, as the server sent them, straight into JSON bytes |
| `src/pgweb/pgweb.html` | Atom's `static/pgweb.html`, copied unchanged: never edit it here; a change is made in Atom and copied again. A test fails when the served page differs from the file |
| `src/pgweb/sql.json` | Atom's catalog and detail queries (`PGWEB_CATALOG_SQL`, `PGWEB_DETAIL_SQL` of its `function/pgweb_catalog.py`), taken as they are: never edit it here |

- One route, `POST /pgweb`: the page sends `{"action": ..., ...}`; the answer is the one shape, a failure is 400 with the raw message (`not_connected` when nothing is connected). A download (`stream`) is sent as a file. The page sends yes/no as `1`/`0`: read them with `flag`, never `as_bool`.
- It has no setting. It answers only this machine (loopback address, `localhost` host, no proxy header), its own page (origin) and `Content-Type: application/json`, so on a deployed server, where requests arrive through a proxy, it always refuses. To switch it off anywhere, set `"is_active": false` on `POST /pgweb` in `api.json`. Open it as `http://localhost:<port>/page/pgweb`.
- One connection at a time, shared by everyone using the page; connecting again replaces it. Its shown URL has the password hidden. Two pools: one read and write, one whose every connection is read-only (read-only mode needs no transaction).
- Only the `public` schema. A name is always quoted (`ident`), a value always a parameter sent as text and cast in SQL (`($1::text)::<type>`).
- Speed, by design: rows go from the server's bytes to JSON in one pass (`encode.rs`), with no value built in between; a type `encode.rs` does not know is cast to text in SQL (`readable`), so any result can be shown; PgWeb's own statements are kept on their connection (`readable`, `query_kept`: one trip to the database, not two) while typed SQL is never kept (`readable_once`); a typed SELECT runs in one trip (`query_typed`); queries that do not depend on each other are sent together (`tokio::try_join!`); a download is passed on from Postgres's own COPY in chunks.
- Values are written as the page expects: whole numbers as numbers (as text beyond 2^53), `numeric` as text, dates and timestamps in ISO form, `json`/`jsonb` as their text, arrays as lists.
- Where it differs from Atom's PgWeb: a type the writer does not know (interval, range, geometry) shows as Postgres writes it; a script of several statements answers the rows of its last statement (as text) or `OK: N statements`; a statement without rows answers its status rebuilt from its first words (`UPDATE 3`); `users.password` accepts only an existing argon2 hash until Electron has password hashing (with login).

## Run and test
- Run: `cargo run --release` (port 3000, or `PORT`).
- Test: `cargo test --release`. `tests/api.rs` starts the real server against the database of `.env`, which must be a throwaway local one, never a real one; its tables are named `electron_test_*`.
- Never print `.env` values (key names only). Commit and push only when asked.

## Not yet
TLS to Postgres (the pool is `NoTls`, for Electron's database and for PgWeb's); the rate limit counts by the connecting address, so behind a proxy every caller shares one count; a panic inside a route closes the connection without an answer; in read-only mode nothing checks that the schema's tables exist.
