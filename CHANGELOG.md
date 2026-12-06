# Changelog

Every version of Electron, the newest first: what is new, what a project must change, and what a caller sees differently. `GUIDE.md` and `docs/guide/` (`electron guide`) and `README.md` describe only the present version.

## 8.1.0 (2026-12-06)
A job run has a time limit: a job is one pass that ends.

**New**
- A run still going after 1 hour is stopped and recorded as an error, `ran past 3600 sec: a job must end; continuous work belongs in a service of its own`; the job runs again at its next time. Before, such a run held its job forever: every later time skipped, `POST /admin/job-run` 409.

## 8.0.0 (2026-12-06)
`settings.json` is nested: six groups, each setting named by its path `<group>.<key>`. Electron's cleanup job is two, one per table, each with its own retention.

**What a project must change**
- Rewrite `settings.json` as groups (`electron guide settings`; `electron format` does not convert a 7.0.0 file, the start names each wrong key):
  - `server`: `is_behind_proxy`, `cors_origin`, `is_read_only`, `root_page`, `timezone` (was `job_timezone`), `postgres_pool_size_max`, `object_buffer_flush_sec`.
  - `user`: `signup_role`, `access_token_expire_sec`, `refresh_token_expire_sec`.
  - `limit`: `read_limit_default`, `read_limit_max`, `export_row_max`, `static_mb_max`, `route_file_mb_max`.
  - `retention_day`: `log_api` (was `log_retention_day`), `job_run` (new, 90).
  - `schedule`: `log_api_cleanup` and `job_run_cleanup` (both were `job_log_cleanup`), and `<name>` for each job of the project (was `job_<name>`).
  - `app`: `<name>` for each non-secret `app_<name>` (was `app_<name>` at the top). A secret stays `app_<name>` in `.env`.
- Values are JSON: `cors_origin` a list (`[]` none, `["*"]` any, else origins), `signup_role` a list (`[]` none, `[2]`), `root_page` `null` for none or a page name.
- A project's job may not be named `log_api_cleanup` or `job_run_cleanup`.

**New**
- `retention_day.job_run`: days a finished `job_run` row is kept, by the job `job_run_cleanup`.

**What a caller sees differently**
- 403 `nothing is written here (server.is_read_only)`; `origin not allowed (server.cors_origin)`.
- `GET /admin/monitor` `config` names settings by path (`server.is_read_only`, `user.signup_role` as a list, `server.is_behind_proxy`, `server.cors_origin` as a list).
- `GET /admin/job-read` lists the two cleanup jobs in place of `log_cleanup`.

## 7.0.0 (2026-12-06)
`.env` holds only secrets; every other setting is the new committed `settings.json`, each value under one name. Jobs run on schedules, one run at a time on any number of servers, each recorded in the new table `job_run`.

**What a project must change**
- Create `settings.json` in the project's folder (`electron format` writes every missing key of Electron's at its default, then edit): `is_behind_proxy`, `cors_origin`, `is_read_only`, `signup_role`, `root_page` (the values of `.env` before, as JSON: `true`/`false`, the others text), the ten limits, `job_timezone`, `job_log_cleanup`, and `job_<name>` for each job of the project. Keep it in Git; add it to a `Dockerfile`'s `COPY` (`COPY schema.json meta.json api.json settings.json ./`).
- `.env` and the host's settings keep only `config_postgres_url`, `config_token_secret_key`, `config_root_user_password` and the project's secret `app_*` keys. Delete the five others (`config_is_read_only`, `config_signup_role`, `config_is_behind_proxy`, `config_cors_origin`, `config_root_page`) from `.env` and from the host (Azure app settings): one left in either stops the start, named. On a host, deploy the new image, then delete them (the old version needs them until then).
- A limit set before as `constant_<name>` in `.env` is now `<name>` in `settings.json` (`constant_read_limit_max=500` is `"read_limit_max": 500`).
- A non-secret `app_*` setting may move to `settings.json` (a key in both stops the start).
- With code: `.job(name, every_sec, function)` is `.job(name, function)`, and a job returns `Result<String, String>` (`Ok`: what it did, kept on its run's row). Its schedule is `job_<name>` in `settings.json`: `"off"`, `"every 15m"`, `"every 6h"`, `"daily 02:00"`, `"weekly mon,thu 02:00"`, `"monthly 1 02:00"`, in `job_timezone`.
- A project's job may not be named `log_cleanup`.

**New**
- Jobs: schedules at times of day in a zone; never two runs of a job at once, and a scheduled minute is run by one server of several. Every run is a `job_run` row (`started_by`, `status`, `message`, `server`, times). `POST /admin/job-run` `{"job"}` runs one now (409 while it runs); `GET /admin/job-read` shows each job's schedule and last runs.
- Electron's own job `log_cleanup` deletes `log_api` rows past `log_retention_day` and old `job_run` rows, as `job_log_cleanup` schedules it (before: a hidden timer every day).
- `GET /info` answers `limit`: what a page checks before a call, the values this server holds. `password_length_min`, `password_length_max`, `read_limit_default`, `read_limit_max`, `export_row_max`, `request_body_bytes_max`, `import_row_max`, `import_body_bytes_max`, `route_file_bytes_max`.
- `electron new` writes `settings.json`; `electron format` lays it out and adds a missing key of Electron's.

**What a caller sees differently**
- `GET /info` `meta.label` holds `job_run`'s codes.

**What changes otherwise**
- `docs/` has two folders by reader: `guide/` (the topics `electron guide` prints) and `internal/` (Electron's internals, listed by `AGENTS.md`).

## 6.0.0 (2026-12-06)
`access.json` is gone: what a route reaches is the key `access` of its `api.json` entry.

**What a project must change**
- Move each route's rules of `access.json` into that route's entry in `api.json` as `"access"` (beside the keys written, or `{"access": ...}` for a route not written); add `"access": null` to every route of the project's own; delete `access.json` and drop it from a `Dockerfile`'s `COPY` (it is no longer read). There is no command for it.
- Electron's table `test` ships only under the `/admin` object routes: the `/public`, `/private` and `/my` object routes reach no table until a project writes their `access` (400 `table 'test' cannot be read` there). A project that used `test` through /my or /private writes it in that route's access.
- `access` is the 14th key of every `api.json` entry: an object on the routes that took an entry in `access.json` (object routes, user reads, `GET /my/profile`, the two `users` updates), `null` on every other. A project's own routes (SQL or code) add `"access": null`; a missing one stops the start, saying what to write. Written on one of Electron's routes, it replaces Electron's whole, as before.

**New**
- `electron new <folder>`: a ready files-only project (`.env` with generated secrets, the three JSON files, `tests.json`, `AGENTS.md`, `.gitignore`, `Dockerfile`).
- `electron test`: runs `tests.json` (users, then steps of calls with the status and answer expected, values kept between steps) against a database it creates and drops; never the `.env` one, and only on a local Postgres. Exit 0 passed, 1 failed, 2 could not run.
- `--json` on a start, `schema-plan`, `format`, `test` and `new`: one JSON object on stdout; a problem is `{"file", "key", "message", "topic"}`.
- `electron core routes` (one line per route), `electron core "<route>"` (its entry, access and statement), `electron core <table>` (the table and the routes reaching it).
- Every table under a route's `access` may name `allowed_column` (only these columns are answered or taken; a column added later is closed until listed) in place of `blocked_column` (all but these). Each table names exactly one of the two; both or neither stops the start. `users` keeps its rule: `allowed_column` where others see it or it is changed, `blocked_column` elsewhere. A delete, deactivate or activate names `blocked_column: []`.

**Fixes**
- A unix socket URL (`postgres://%2Ftmp/database`) connects: it stopped the start with `error performing TLS handshake`, whatever its `sslmode`. `sslmode=require` with a socket, which Postgres never encrypts, stops the start, named.

**What changes otherwise**
- Every command but `guide` (a start, `schema-plan`, `core`, `format`, `test`, `new`) first prints `electron <version>: this project's rules are in 'electron guide'` on stderr, with `--json` too (stdout stays the JSON object alone).
- The guide is `GUIDE.md` (what `electron guide` prints: the index) and one file per topic in `docs/` (`docs/<topic>.md`, what `electron guide <topic>` prints); `electron guide all` prints the index, then every topic. The texts are unchanged, but each topic starts `# <topic>` and its subheadings are one level up. Electron's internals moved from `AGENTS.md` to `docs/` too, listed by `AGENTS.md`.
- Problems of an `access` are named `'api.json': '<route>': 'access': ...` (with `--json`, topic `access`). `electron core "<route>"` shows the entry with its `access`; `electron core <table>` the routes whose `access` reaches it. `electron new` writes no `access.json`.

## 5.1.0 (2026-12-06)
Security fixes, docs and code for AI readers, and three additions.

**Security**
- A relation whose `to` column starts no index of the other table is refused (400, naming the index to add): it was looked up once per row, and a few calls could hold every connection.
- `GET /health` asks Postgres on a connection of its own: a busy pool no longer answers 503.
- An admin other than the root user gives only permissions it holds, and changes (update, password, username, permissions, role, deactivate, activate, logout) only a user who is not role 1 and holds no permission it lacks (403). Before, the permission to set permissions could give itself all of them.
- On `user_check_mode: "token"` routes, an access token made before this server ended its user's tokens (logout, deactivation, a password, role or permission change) is refused (401 `token ended: renew it`). Per server process; a restart or another instance falls back to the token's life.
- One export at a time per caller (429); an export whose caller stops reading for 20 seconds is ended.
- `pin-project-lite` 0.2.18 (yanked) to 0.2.19.

**New**
- `electron guide` prints an index; `electron guide <topic>` one topic, `electron guide all` everything. Refusals name the topic to read.
- `electron format` lays out the four JSON files one item per line; `electron format --check` names the files not in layout. Nothing is checked at start.
- A relation takes `"as"`, the key its answer is written under: two relations to one table are told apart.
- Electron's repo starts as the empty project at its root, `.env` there (`tests/project/` is gone).

**Changes a 5.0 project must make**

| Where | Change |
|---|---|
| A page reading a relation whose `to` has no index | Add the index the 400 names to `schema.json` |
| Two relations to one table in one read | Name one with `"as"` (the second was refused) |
| The four JSON files | None needed; run `electron format` to keep them in layout |

**What a caller sees differently**

| Where | Change |
|---|---|
| `take: "row"` of a relation | The newest row found (by the other table's key); it was whichever Postgres found first |
| A cached answer | The same bytes; one copy is kept (gzip), so about three times more answers fit |
| Token routes after logout or a change | 401 `token ended: renew it` at once; pages renew on any 401 |
| A second export at once | 429 |

## 5.0.2 (2026-12-06)
- Two servers that start on a new database at the same moment both start: the one that writes the root user second finds it there and goes on. Before, it stopped with `root user cannot be set: ... users_pkey`.
- No change for a project.

## 5.0.1 (2026-12-06)
- Electron's repo is laid out as a project is: its own four files, `sql/` and `static/` are at the root (they were under `src/core/`), and the empty project to run it in is `tests/project/`. A start in a folder whose `schema.json` is Electron's own stops and says so.
- No change for a project.

## 5.0.0 (2026-12-05)
A route in SQL can do what a route in code does: refuse in its own words, and take only values of their datatype. Electron's own routes now use it.

**New**
- **A statement refuses with a status and a message**: `electron_refuse(404, 'task not found')`, a function Electron makes in every database beside its guards. The caller is answered that status with the message, in the one answer shape. The code is 400, 403, 404 or 409; any other is the statement's mistake (500, printed). Written `WHERE ... AND (SELECT CASE WHEN <what is wrong> THEN electron_refuse(...) ELSE true END)`, it is decided once and in order, whatever rows the statement finds. A statement of a route in code refuses the same way through `Failure::postgres`.
- **A route in SQL checks its inputs exactly**, as a route in code does: each value is checked against its datatype before the statement runs, in the same words. What reaches Postgres is still what the caller wrote: a `numeric` keeps every digit, from a body too (it was read as a float there), and `jsonb` arrives as it was sent.
- **Electron's own routes in SQL**: `POST /my/message-send`, `PUT /my/message-mark-read` and `DELETE /my/message-thread-delete` are each one statement packed in the program, run the way a project's route in SQL is. `electron core` prints them. Their answers and refusals are unchanged.

**Changes a 4.x project must make**

| File | Change |
|---|---|
| The four files, `sql/`, code | None |
| `api.json`, only where it set `is_token` to `false` on one of the three message routes above | The start stops (the statement uses `:caller`): switch the route off with `is_active` instead |
| A read-only server (`config_is_read_only=true`) | A server that writes must have started on 5.0.0 first: it makes `electron_refuse`, and the read-only start checks that it is there (`function 'electron_refuse(integer, text)' is not in the database`) |

**What a caller sees differently**

| Where | Change |
|---|---|
| A route in SQL, a value that is not its datatype | Refused before the statement runs, in Electron's words: `'status' must be a whole number`, `'status' must be a whole number (smallint)`, `'amount' must be a number`, `'is_done' must be true or false`, `'tags' must be a list`, `'day' must be text` (they were Postgres's words, or `'tags' must be a JSON list of values (["a", "b"])`) |
| A route in SQL, a number sent as a text in a JSON body | `"amount": "5"` is refused (`'amount' must be a number`); it was cast. Send `5` |
| A route in SQL, a value of the query string or the path | Written as JSON writes it: `5`, `1.50`, `true`, `false`. `05`, `+5`, `NaN`, `yes` and `t`, which Postgres read, are refused. A `text`, a `date`, a `timestamptz` and a `uuid` are taken as before |
| A route in SQL, a list | Every value is a text (`text[]`) or a whole number (`integer[]`, `bigint[]`): a null in it is refused (`'tags' must be a list (text[])`) |
| A route in SQL, a `numeric` or `jsonb` in a JSON body | Every digit reaches Postgres (a long number was rounded to a float) |
| The three message routes | Nothing |

## 4.0.0 (2026-12-05)
One mechanism for every route, Electron's own and a project's.

**New**
- **Electron's own routes are declared as a project's route in code is.** Each entry of Electron's `api.json` names its function (`code`) and what it takes (`input`); the server's routes are built from the entries, and `electron core` shows each route's `code` and `input`.
- **`in` on every input**: each value of `input` says where it is sent, `"path"`, `"query"` or `"body"`. A POST or PUT route may take some values in its query string and others in its body.
- **An open body**: on a route in code, the input `*` (`{"datatype": "jsonb", "is_required": false, "in": "body"}`) says the JSON body may hold other keys than the ones named, and the function reads them with `Call::rest()`.
- **One reader and one wording**: one function reads what a caller sent, for every route, and names every problem at once, joined by `; `.
- **PgWeb says it is a local developer tool** wherever it is not opened on the machine that runs the server.

**Changes a 3.x project must make**

| File | Change |
|---|---|
| `api.json` | Every value of the `input` of a route of the project's own gets the key `in`: `"path"` for a name in braces in the route's path, `"body"` for a `file` and for what a POST or PUT route took in its JSON body, `"query"` for every other. The start stops and names each value still written without it |
| Code | `Call::rest()` is new. Nothing a program used is changed |

**What a caller sees differently**

| Where | Change |
|---|---|
| A route of the project's own | It refuses a text in a JSON body that is empty or only spaces (`'<name>' cannot be empty or only spaces`) and a body that holds `\u0000`, as Electron's routes do |
| Every route | One wording. A project's route says `'<name>' is not accepted` (it said `unknown key '<name>': only ... are accepted`), `'<name>' is sent twice` (`key '<name>' is sent twice`), and every problem at once. A route in code says `'<name>' must be text` for a value of another kind (it said `'<name>' must be text (text)`); the datatype is named only for a value of the kind that does not fit it |
| Electron's routes | Each value is checked as its datatype: a `role` past 32767 answers `'role' must be a whole number (smallint)`, a `permissions` list that holds something else than whole numbers `'permissions' must be a list (integer[])`, a `limit` that is no number `'limit' must be a whole number` |
| Electron's routes | They take only what their `input` names. `GET /info` and `GET /openapi.json` refuse a query string (`GET /health` ignores one, for uptime probes; a page, a static file and `/` leave theirs to the page), an export refuses `after` and `relation` as any key it does not take, and a route that takes no body value (`POST /my/logout`, `POST /token-refresh`) refuses a JSON body that holds a key. A body not sent is `{}`: `POST /login` without one answers `'username' is required; ...` |
| `POST /pgweb` | It reads its body as every route does: `'action' is required`, and a body that is not a JSON object answers `the body must be a JSON object` |
| PgWeb | It is a developer tool for the machine that runs the server. Anywhere else (a server behind a proxy, a request through one, from another address or under another host name) it answers 403 with one message, `PgWeb is a developer tool: it works only on your own machine. Open it at http://localhost:<port>/page/pgweb on the machine that runs the server.`, with the server's port, and its page shows that line alone |

## 3.1.1 (2026-12-05)
- The monitor's login page says the role as its number with its word from `/info` (`For role 1 (Admin) accounts`), and each of its four cards has a short line.
- No change for a project.

## 3.1.0 (2026-12-05)
- `GET /public/object-group/{table}` and `GET /private/object-group/{table}` ship kept for 10 seconds (`cache`): a group reads every matching row and every caller of the tier is answered alike. A project that needs live counts writes `"cache": null` on the route.
- The install command names the package, since the repo also holds the example: `cargo install --git https://github.com/atom36942/electron --tag v3.1.0 electron`
- The README says what Electron is and why: Postgres first, gone deep into.

## 3.0.0 (2026-12-05)
Electron is now a framework a project can extend fully: routes in SQL, routes and jobs in code, and its own settings, while Electron's own code stays closed and an upgrade stays a version number.

**New**
- **Routes and jobs in code.** Electron is a library as well as a program: a project adds functions in Rust (`Project`, `Call`, `Answer`, `Job`) for what Postgres cannot do, beside its SQL routes. `example/` is a working project, built and run by the tests.
- **One shape for every entry of `api.json`**: thirteen keys, whether the route is Electron's, in SQL or in code. Every route has one entry and is checked by it (token, role, permission, rate limit, cache, log) before its work runs.
- **Inputs**: path values (`/task/{id}/close`), required values, lists and JSON, and one file in the body.
- **A project's own settings**: `app_` keys, declared and checked at startup. **Tunable constants**: nine of Electron's values may be set with `constant_` keys.
- **Rows switched off and on in bulk**: `object-deactivate` and `object-activate`. **Sessions ended**: `/my/logout`, `/admin/user-logout`.
- **`meta.json`** is sent whole by `GET /info`; an index and a unique rule may have a condition (`where`).
- **Safer defaults**: `users` is an allow list wherever it is shown to others or changed; what Postgres refuses is answered clearly (409, 400), never as a 500.
- `GUIDE.md` (what `electron guide` prints) explains reads, filters, relations, groups, writes, who may see a row, and a security checklist.

**Changes a 2.5.0 project must make**

| File | Change |
|---|---|
| `api.json` | Every route of the project's own writes all thirteen keys: it gets the key `code` (`null`), and each value of its `input` is written `{"datatype": "...", "is_required": false}` in place of the datatype alone |
| `schema.json` | Every index gets the key `where` (`null`): `{"method": "btree", "on": "status, id", "where": null}`. A unique rule is an object: `["code", "type"]` becomes `{"column": ["code", "type"], "where": null}`. The start stops and names each table still written the old way |
| `schema.json` | `sql` now runs after the unique rules and indexes, in a transaction of its own |
| `access.json` | `users` names `allowed_column` under `PUT /my/profile-update`, `PUT /admin/user-update` and `GET /my/object-read/{table}`, where it named `blocked_column`. A project that did not write these entries changes nothing, and a column it added to `users` is no longer taken by the two updates until it is written there |

**What a caller sees differently**
- A list sent in a query string is a JSON list (`tags=["a","b"]`).
- A route in SQL answers a rule of a table as Electron's routes do (`already exists: <rule>`, 409), not in Postgres's words.
- A delete past 100 ids says `'id' holds 1 to 100 values`.

## 2.5.0 (2026-12-05)
- **`meta.json`** replaces `project.json`: the fourth file, for everything that is not a table (`schema.json`), a route (`api.json`) or an access rule (`access.json`).
  - `label` (always written, `{}` for none): the words for the codes a column holds.
  - Any other key is the project's own, any JSON.
  - `GET /info` sends the whole file as `meta`, so a page reads `meta.label` and `meta.<key>` with no route of the project's own.

**Changes a 2.4.0 project must make**: rename `project.json` to `meta.json` and lift the keys of `info` to the top level; pages read `/info`'s `meta.label` instead of `label`.

## 2.4.0 (2026-12-05)
- **`project.json`**: a fourth file for everything that is not a table (`schema.json`), a route (`api.json`) or an access rule (`access.json`), so a project never needs one more file. Two keys, both written:
  - `label`: the words for the codes a column holds. It leaves `schema.json`, where every key now becomes SQL.
  - `info`: the project's own keys of `GET /info`, any JSON, sent as written. A project extends that answer by adding a key.

**Changes a 2.3.0 project must make**: move `label` out of `schema.json` into a new `project.json` (`{"label": {...}, "info": {}}`).

## 2.3.0 (2026-12-05)
- **Static files**: a project's folder is `static/` (was `page/`). Every file in it is sent at `/static/<path>`: scripts, styles, images, fonts, `.json`, `.csv`. A page is a static file with a short address: `/page/<name>` is `static/<name>.html`, or the `index.html` of `static/<name>/`. Electron's own pages follow the same rule.
- **The public object routes ship switched off**: nothing is open to a caller without a token until a project switches the route on in `api.json` and writes its table under it.
- **Safer project routes**: a statement that uses `:caller` or `:role` needs a token, and a cache per user where it is cached; a path one of Electron's routes already answers is refused. All checked at startup.
- A refactor pass over the code and the reference.

**Changes a 2.2.0 project must make**: rename its `page/` folder to `static/`; switch on a `/public/object-...` route it uses.

## 2.2.0 (2026-12-05)
One route, one job, so each has its own permission, rate limit and line in the log.

- **Permissions and role are apart**: `PUT /admin/user-permission-update` and `PUT /admin/user-role-update` replace `/admin/user-access-update`.
- **The login name is apart from the profile**: `PUT /my/username-update` and `PUT /admin/user-username-update`. The profile routes no longer take `username`. A project that hands out the logins switches `/my/username-update` off in `api.json`.
- **`GET /info` names the permissions** (`permission`): the id of every route that asks for one, with the route.

**Changes a 2.1.0 project must make**: call the new routes; a project that writes its own `access.json` entry for `PUT /my/profile-update` or `PUT /admin/user-update` adds `username` to its `blocked_column`.

## 2.1.0 (2026-12-05)
- **A table's parent** (`parent` in `schema.json`): its rows belong to a row of another table. Postgres refuses a key no row has and removes the rows with the row they belong to. Every table writes the key, `[]` for none.
- **A list column's values counted**: `GET /<tier>/object-group/<table>?group=tags` answers every value in use with how many times.
- **Deactivated users by filter**: a user-read entry that allows `deactivated_at` answers deactivated users too, and the caller leaves them out with a filter.

**Change a 2.0.0 project must make**: add `"parent": []` to each of its own tables.

## 2.0.0 (2026-12-05)
Electron is now a framework a project is built on, with files only and no Rust.

- **A project is its own folder**: `.env`, `schema.json`, `api.json`, `access.json`, `sql/`, `page/`. Electron's tables, routes and access rules are inside the program and every project inherits them. An upgrade never touches a project's files.
- **Own tables, and columns added to Electron's tables** (`extend`), in `schema.json`.
- **Own routes**: an `api.json` entry and one SQL file, checked like every route (token, role, rate limit, log, cache).
- **Own pages**: `page/<name>.html` or a folder with `index.html`, files at `/static/<path>`.
- **`GET /info`**: the version, who may sign up, and the words for the codes columns hold (`label`).
- **`electron guide`**: the rules for building a project, for the AI agent that builds it. **`electron core`**: what every project inherits.
- Electron's own tables need no Postgres extension.
- Faster on a remote database: three shared connection lanes, cold statements in one trip.

**Changes a 1.x deployment must make**: the three root files now hold only what is the project's own (see README, "Start a project").

## 1.0.1 (2026-12-05)
The source is organised into four folders: `src/router`, `src/function`, `src/postgres` and `src/page`. Files are only moved; nothing a caller sees changes.

## 1.0.0 (2026-12-04)
The first release: a minimal, Postgres-first server in Rust.

- Four tiers of routes (public, private, my, admin) over your own tables, set in `schema.json`, `api.json` and `access.json`.
- Users, tokens, messages, CSV export and import, a monitor and a database page.
- Built for a database that is not beside the server: many requests share one connection, and a call is one trip wherever it can be.

Start with `README.md`; `AGENTS.md` is the full reference.
