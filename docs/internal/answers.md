# answers

## Every answer (`middleware::outer`, around everything)
Outermost and the router's one layer (CORS inside it, `middleware::check` called by each route's handler, not layered), so it covers answers for no route and no method and a request is wrapped once.
- `SECURITY_HEADER` on every answer: `x-content-type-options: nosniff`, `x-frame-options: DENY`, `referrer-policy: no-referrer`. Pages (`text/html`) add `PAGE_CONTENT_POLICY`: code and style of its own server (inline too), own images, calls anywhere (the API runner), no framing.
- JSON of `COMPRESS_BYTES_MIN` (1024) bytes or more is gzipped for callers that accept it (`vary: accept-encoding`), here or, for a kept answer, by the cache (which keeps the gzip). Exports pass as they are; pages and the API list are compressed once at startup (`response::Kept`).
- Written once: a read writes its rows into one buffer sized after the first row (`Writer::reserve_rest`: the rest at its size and an eighth more), and `response::ok_raw` sends `{"status":1,"message":`, that buffer and `}` as three parts of one body (`response::Parts`, its length known: `content-length`), never joined; gzip reads the parts one after another (`response::compressed_parts`; miniz, fast level, its compressor kept per thread and reset per answer).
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

A unique, exclusion, check or parent refusal whose constraint `schema.json`'s top `message` map names answers those words instead, the code kept: the one map by constraint name (any rule: schema.json's or one made in `sql`), set once at start (`response::rule_message_set`).

`/admin/query-read` is outside it: every refusal there is answered in Postgres's words.

## Limits that protect the server (constants, no setting)
- Connections (`start::serve`): HTTP/1.1. Idle or slow-to-send past `CONNECTION_IDLE_SEC` (75): closed. On stop no new connections, requests finish, what is still open after `SHUTDOWN_WAIT_SEC` (30) is closed, and log lines are written.
- A request: `REQUEST_TIMEOUT_SEC` (330) including its body (504: the server ran out of time, not the caller); body at most `REQUEST_BODY_BYTES_MAX` (imports `IMPORT_BODY_BYTES_MAX`; project file routes `limit.route_file_mb_max`; a project's JSON-body route its `body_mb`, up to `ROUTE_BODY_MB_MAX`).
- Every pool connection (`postgres::pool_create`): statement `POSTGRES_STATEMENT_TIMEOUT_SEC` (30; 504), lock wait `POSTGRES_LOCK_TIMEOUT_SEC` (10; 503), idle transaction `POSTGRES_IDLE_TRANSACTION_TIMEOUT_SEC` (60) (`response::stopped`). Long work sets its own: export, import (`IMPORT_TIMEOUT_SEC`), schema (`docs/internal/postgres.md`), a job in SQL (`JOB_RUN_SEC_MAX`, in its transaction). A job in code holds a pool connection: each statement 30 s unless it sets its own in a transaction.
- Exports and imports take a turn (`export::Turns`; `EXPORT_CONCURRENT_MAX`, `EXPORT_ADMIN_KEPT`, `EXPORT_CALLER_MAX`; `IMPORT_CONCURRENT_MAX`, `IMPORT_ADMIN_KEPT`, `IMPORT_CALLER_MAX`), each holding a connection: past the server's turns 503, past the caller's (`middleware::counted`: the user, else the address as the rate limit sees it) 429, freed when the work ends. An export's stall and rate limits: `docs/internal/read-engine.md`; a caller leaving cancels the statement. A file the task did not mark complete ends in an error (the body stream's last item), so a cut export is never a clean 200; the task queues its reason only where the queue has room (`try_send`), so a caller that stops reading never holds it. An import's whole run: `IMPORT_TIMEOUT_SEC` (504). Values: `electron guide read`, `electron guide write`.
- A read's answer: `limit.read_answer_mb`; the page ends there with `after` (`read::rows`).
- Password hashing: `PASSWORD_HASH_CONCURRENT_MAX` at once; no connection is held while waiting.
