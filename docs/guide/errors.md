# errors
Every answer is `{"status": 1, "message": ...}`, or `{"status": 0, "message": "<why>"}` with the HTTP code. Every route answers Postgres's refusals the same way (in code through `Failure::postgres`); a refusal caused by the caller or the schema is never a 500.

| Code | Message | When |
|---|---|---|
| 400 | `'<name>' is required`, `... is not accepted`, `... is sent twice`, `... must be a whole number`, `... cannot be empty or only spaces` | Input problems, all named (`electron guide inputs`) |
| 400 | `check failed: <check>` | A table `check` |
| 400 | `'<column>' cannot be null` | `is_not_null` column empty |
| 400 | `no such parent row: <table>_<column>_parent` | Missing parent row |
| 400 | Postgres's words | Value not of its column's datatype; a `RAISE` |
| 400, 403, 404, 409 | The statement's words | `electron_refuse` (`electron guide sql`) |
| 401 | `token missing`, `token invalid`, `token expired`, `token ended: renew it` | Renew with `POST /token-refresh`, or log in |
| 403 | `role not allowed`, `permission missing`, `account deactivated`, `nothing is written here (server.is_read_only)` | |
| 404 | `row not found`, `route is switched off`, `route not found` | Another user's row looks missing |
| 405 | `method not allowed` | |
| 408 | `the request took longer than 330 seconds` | |
| 409 | `already exists: <unique rule>`, `username already exists` | `unique` |
| 409 | `conflicts with another row: <rule>` | Exclusion rule from `sql` |
| 409 | `rows of another table still belong to it: <rule>` | A delete a foreign key not made by `parent` blocks |
| 409 | `another change was made at the same moment: try again` | Two writes collided |
| 413, 429 | | Body too large; too many calls (`electron guide rate-limit`) or a second export |
| 503 | `postgres cannot be reached`, `the rows are locked by another change: try again` | Postgres out of reach; rows locked past 10 seconds; 4 exports running; 100,000 buffered rows waiting |
| 504 | `the database took too long and the statement was stopped: narrow the request` | A statement past 30 seconds (a group past 5) |
| 500 | `something went wrong` | Server or schema fault; the server output has Postgres's code, words, detail, rule |

Every command but `guide` first prints one line on stderr, `--json` too: `electron <version>: this project's rules are in 'electron guide'`. On the command line a refused command prints `electron: <problem>` lines on stderr and exits 1. With `--json` (anywhere among the words; a start, `schema-plan`, `format`, `test`, `new`) stdout is one JSON object, exit codes the same:

| Case | stdout |
|---|---|
| Refused | `{"ok": false, "problems": [{"file": "api.json", "key": "GET /x", "message": "...", "topic": "routes"}]}`: the file and key the line starts with, the topic it points to (else the file's); `null` where none |
| A start that listens | `{"ok": true, "port": 3000}`; its other lines on stderr |
| `schema-plan` | `{"ok": true, "changes": ["table task"], "statements": ["CREATE TABLE ..."], "sql": [{"name": "seed", "statement": "..."}]}` |
| `format` | `{"ok": true, "laid_out": ["api.json"]}`; with `--check` each file not in layout is a problem, `laid_out` empty when none |
| `test` | `electron guide test` |
| `new` | `{"ok": true, "folder": "shop", "files": [".env", "schema.json", ...]}` |
