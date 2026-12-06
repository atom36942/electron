# answers

## Every answer (`middleware::outer`, around everything)
Outermost, so it covers answers for no route and no method.
- `SECURITY_HEADER` on every answer: `x-content-type-options: nosniff`, `x-frame-options: DENY`, `referrer-policy: no-referrer`. Pages (`text/html`) add `PAGE_CONTENT_POLICY`: code and style of its own server (inline too), own images, calls anywhere (the API runner), no framing.
- JSON of `COMPRESS_BYTES_MIN` (1024) bytes or more is gzipped for callers that accept it (`vary: accept-encoding`), here or, for a kept answer, by the cache (which keeps the gzip). Exports pass as they are; pages and the API list are compressed once at startup (`response::Kept`).
- `x-request-id` (`middleware::request_id`: server start, process, request number) on every routed answer and its `log_api` row; exposed to other origins (`CORS_EXPOSE_HEADER`); the monitor shows it beside failed requests.
- One shape (`response.rs`): `{"status": 1|0, "message": ...}`. Unknown path 404 `route not found`; inactive 404 `route is switched off`; wrong method 405 `method not allowed`.

## What Postgres refuses (`response::refused`)
One mapping for every route that reads or writes rows, including a project's statement and `Failure::postgres`; a refusal caused by the caller or the schema is never a 500.
| SQLSTATE | Answer |
|---|---|
| `23505` unique | 409 `already exists: <rule>` (`users`' own: `username already exists`) |
| `23P01` exclusion | 409 `conflicts with another row: <rule>` |
| `23503` foreign key | Missing parent: 400 `no such parent row: <rule>`. A parent removed while rows of a non-`parent` key still belong to it: 409 `rows of another table still belong to it: <rule>` |
| `23514` check | 400 `check failed: <rule>` |
| `23502` not null | 400 `'<column>' cannot be null` |
| Classes `22`, `23`, `P0`, `44`, `54` otherwise (`REFUSED_CLASS`) | 400 with Postgres's words |
| Class `40` | 409 `another change was made at the same moment: try again` |
| `EL400`, `EL403`, `EL404`, `EL409` | That status with the statement's words (`electron_refuse`, `response::chosen`). Any other `EL` state (`EL000` for a bad code or null message, or one a statement raised) falls to 500: a statement cannot forge another status |
| `25006` read-only | 403 `nothing is written here (server.is_read_only)` (`response::read_only`) |
| `57014`, `55P03` | 504, 503 (`response::stopped`) |
| A connection lost | 503 `postgres cannot be reached` |
| Anything else | 500 `something went wrong`; the server prints all of it (`postgres::described`) |

`/admin/query-read` is outside it: every refusal there is answered in Postgres's words.

## Limits that protect the server (constants, no setting)
- Connections (`start::serve`): HTTP/1.1. Idle or slow-to-send past `CONNECTION_IDLE_SEC` (75): closed. On stop no new connections, requests finish, what is still open after `SHUTDOWN_WAIT_SEC` (30) is closed, and log lines are written.
- A request: `REQUEST_TIMEOUT_SEC` (330) including its body (408); body at most `REQUEST_BODY_BYTES_MAX` (imports `IMPORT_BODY_BYTES_MAX`; project file routes `ROUTE_FILE_MB_MAX`).
- Every pool connection (`postgres::pool_create`): statement `POSTGRES_STATEMENT_TIMEOUT_SEC` (30; 504), lock wait `POSTGRES_LOCK_TIMEOUT_SEC` (10; 503), idle transaction `POSTGRES_IDLE_TRANSACTION_TIMEOUT_SEC` (60) (`response::stopped`). Long work sets its own: export, import (`IMPORT_TIMEOUT_SEC`), schema, log cleanup. PgWeb's pool times its own work.
- Exports: `EXPORT_CONCURRENT_MAX` (4) at once (each holds a connection); one more is 503; `EXPORT_CALLER_MAX` (1) per caller (`middleware::counted`: the user, else the address as the rate limit sees it), one more 429, freed when the file is whole; a caller leaving, or not reading for `EXPORT_STALLED_SEC` (20; the queue stays full), cancels the statement. One user's 4 unread exports held every turn.
- Password hashing: `PASSWORD_HASH_CONCURRENT_MAX` at once; no connection is held while waiting.
