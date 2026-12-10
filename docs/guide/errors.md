# errors
Every answer is `{"status": 1, "message": ...}`, or `{"status": 0, "message": "<why>"}` with the HTTP code. Every route answers Postgres's refusals the same way (in code through `Failure::postgres`); a refusal caused by the caller or the schema is never a 500. A rule named in `schema.json`'s `message` map (`electron guide schema`) answers its words in place of the `<rule>` line below, the code kept.

| Code | Message | When |
|---|---|---|
| 400 | `'<name>' is required`, `... is not accepted`, `... is sent twice`, `... must be a whole number`, `... cannot be empty or only spaces`, `the body must be a JSON object` | Input problems, all named (`electron guide inputs`) |
| 400 | `check failed: <check>` | A table `check` |
| 400 | `'<column>' cannot be null` | `is_not_null` column empty |
| 400 | `no such parent row: <table>_<column>_parent` | Missing parent row |
| 400 | Postgres's words | Value not of its column's datatype; a `RAISE` |
| 400, 403, 404, 409 | The statement's words | `electron_refuse` (`electron guide sql`) |
| 401 | `token missing`, `token invalid`, `token expired`, `token ended: renew it`, `session ended: log in again`, `wrong username or password` | Renew with `POST /token-refresh`, or log in; a session ended (logout, password change, deactivation) or a failed login: log in again |
| 403 | `role not allowed`, `permission missing`, `account deactivated`, `nothing is written here (server.is_read_only)` | |
| 403 | `not allowed` | A route's `check_sql` answered `false` or `null` (`electron guide sql`) |
| 403 | `origin not allowed (server.cors_origin)` | A browser's preflight from an origin not listed (`electron guide settings`) |
| 404 | `row not found`, `route is switched off`, `route not found` | Another user's row looks missing |
| 404 | `not found`, `page not found`, `file not found` | An `is_one_row` route found no row; no such page in `static/`, no such file |
| 405 | `method not allowed` | |
| 409 | `already exists: <unique rule>`, `username already exists` | `unique` |
| 409 | `conflicts with another row: <rule>` | Exclusion rule from `sql` |
| 409 | `rows of another table still belong to it: <rule>` | A delete a foreign key not made by `parent` blocks |
| 409 | `another change was made at the same moment: try again` | Two writes collided |
| 413 | `the body is larger than <N> bytes` | Body too large (2 MB, a route's `body_mb`, a file route `limit.route_file_mb_max`, an import's: `electron guide write`) |
| 429 | `rate limit reached: try again in <N> seconds` (with `Retry-After`), `1 export of yours is running, the most at once: try again when it ends`, `1 import of yours is running, ...` | Too many calls (`electron guide rate-limit`); a second export or import of one caller |
| 503 | `postgres cannot be reached`, `redis cannot be reached`, `redis is full`, `the health check has not ended for 5 seconds`, `the rows are locked by another change: try again`, `<N> exports are running, ...`, `<N> imports are running, ...`, `<N> groups are running, ...`, `... wait to be written, the most that may: try again shortly`, `262144 callers are counted, ...`, `the server is stopping: no job run starts` | Postgres out of reach, or every connection taken for 5 seconds; Redis out of reach, or full (refusing writes), on a route keeping its cache or rate limit there or on `/health`; `/health`'s check stopped; rows locked past 10 seconds; exports, imports, groups at their most at once (`electron guide read`, `write`, `group`); 100,000 buffered rows or 256 MB waiting; the memory rate limit counting its most callers; `POST /admin/job-run` while the server stops. |
| 504 | `the database took too long and the statement was stopped: narrow the request`, `the request took longer than 330 seconds` | A statement past 30 seconds (a group, an export, an import, a query: their own words and limits); a whole request past 330 seconds |
| 500 | `something went wrong` | Server or schema fault; the server output has Postgres's code, words, detail, rule |

Every command but `guide` first prints one line on stderr, `--json` too: `electron <version>: this project's rules are in 'electron guide'`. On the command line a refused command prints `electron: <problem>` lines on stderr and exits 1. With `--json` (anywhere among the words; a start, `schema-plan`, `format`, `test`, `new`) stdout is one JSON object, exit codes the same:

| Case | stdout |
|---|---|
| Refused | `{"ok": false, "problems": [{"file": "api.json", "key": "GET /x", "message": "...", "topic": "routes"}]}`: the file and key the line starts with, the topic it points to (else the file's); `null` where none |
| A start that listens | `{"ok": true, "port": 3000}`; its other lines on stderr |
| `schema-plan` | `{"ok": true, "changes": ["table task"], "statements": ["CREATE TABLE ..."], "sql": [{"name": "seed", "statement": "..."}]}`; read-only: `{"ok": true, "is_read_only": true, "changes": []}` |
| `format` | `{"ok": true, "laid_out": ["api.json"]}`; with `--check` each file not in layout is a problem, `laid_out` empty when none |
| `test` | `electron guide test` |
| `new` | `{"ok": true, "folder": "shop", "files": [".env", "schema.json", ...]}` |
