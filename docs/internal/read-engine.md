# read-engine

## Read (`src/function/read.rs`)
One engine for every row read; it knows no table. A route says which table and columns may be read (`read::Table`, made at startup); the caller says the rest (`electron guide read`, `relation`). Limits: `READ_LIMIT_DEFAULT`, `READ_LIMIT_MAX`, `READ_FILTER_MAX`, `READ_LIST_MAX`, `READ_RELATION_MAX`, `READ_RELATION_ROWS_DEFAULT`, `READ_RELATION_ROWS_MAX`.
- Relations (`read::Tables`) are read in the same statement, as part of each row's JSON: one trip. `to` must be in the other table's `found_by` (`schema::is_found_by`, the parent rule: a btree index, unique rule or primary key starting with it, no `where`), made at startup, else 400: a `to` read whole once per row let 40 reads of 1,000 rows hold the whole pool. `row` and `rows` take the newest by the other table's key, the order led by `to` so its index finds them. The key added is `as` (`read::is_key_name`, since it is written into the statement) or the table's name; one key twice is refused.
- Keyset pages: the order always ends with the key, so no row is skipped or repeated; empty values sort last ascending, first descending. The page condition puts the first order column alone in front (`t."created_at" <= $1 AND (...)`), without `IS NULL` for a never-empty column, so its index starts at the page (1,000,000 rows, 600,000 deep: 352 ms before, 0.5 ms after). An ascending order on a nullable column has no such start.
- Encoding (`src/function/encode.rs`, `Style::Api`): Postgres sends raw column bytes and Electron writes JSON in one pass (about 40% less database work per read). Output equals `row_to_json` (a test holds it for every datatype): numbers with every digit, json as is, times in UTC (connections are UTC).
- Values are sent as text, cast in SQL, typed up front; statements are kept per connection (`postgres::kept`). One extra row is read to know whether a page follows. Measured on 100,000 users: 100 rows in 0.2 ms; with parent and child count in about 1 ms.
- `owner` of a `/my` read is the engine's own (`read::Request.owner`), so no filter reaches another's row; a relation under `/my` brings only the caller's rows of the other table; `users` comes by its `allowed_column`, never deactivated (`USERS_ACTIVE_ONLY`).
- 400 with what is wrong: unreadable column (also in filter or order), unknown query key, operator unfit for the column, a value Postgres cannot cast (its words), an `after` of another list.

## Group (`function/group.rs`)
`electron guide group` (`GROUP_COLUMN_MAX`). A column named `count`, or a taken value named like a grouped column or the count, is refused (400, the clash named). A list column counts a row once per value; an empty list is in no group. Each tier has its own `access`, in its `object-read` shape. Stopped past `GROUP_TIMEOUT_SEC` (504), on the server too. Measured: about 200,000 rows in 0.015 s.

## Export (`src/function/export.rs`, `read::export_sql`)
- Four tiers, each its own `access` in its `object-read` shape (a table can be read but not exported); in a read-only transaction. Query keys: a read's minus `after` and `relation` (refused); `limit` defaults to `EXPORT_ROW_MAX`.
- `COPY (SELECT ...) TO STDOUT WITH (FORMAT csv, HEADER true)`: `COPY` takes no parameters, so values are inlined as `E'...'` texts (`read::inlined`) in one pass, never re-read (a value like `($2::text)` stays text; tested). Chunks pass through (`EXPORT_CHUNK_BYTES`, `EXPORT_QUEUE_CHUNKS`): no row held, a slow caller slows Postgres.
- Refusals come before the first row, as JSON. Stopped past `EXPORT_TIMEOUT_SEC`. `text/csv`, named after the table, `no-store`, never cached. Measured: 193,853 rows (13 MB) in 0.06 s.

## Query (`src/function/query.rs`)
`POST /admin/query-read` (rows, at most `READ_LIMIT_MAX`) and `POST /admin/query-export` (CSV `query.csv`, at most `EXPORT_ROW_MAX`), body `{"query": "SELECT ..."}`. No `access` applies (password hashes too), so both ship `role: [1]` with a permission.
- Postgres prepares the statement alone first (one whole statement, so it cannot break out of the wrapper); nothing is decided by reading the text. A trailing `;` is taken; `$1` refused.
- Runs as `SELECT * FROM (<query>) LIMIT n` in a read-only transaction, always rolled back. Refusals 400 in Postgres's words. Stopped past `QUERY_TIMEOUT_SEC` (504), a file past `EXPORT_TIMEOUT_SEC`.
