# write
| Action | Route | Sent | Answer |
|---|---|---|---|
| Create | `POST /my/object-create/<table>` (also `/public`, `/admin`) | One row: `{"title": "Pay"}` | The row |
| Update | `PUT /my/object-update/<table>` (also `/admin`) | Key and changes: `{"id": 5, "title": "Paid"}` | The row now |
| Deactivate | `PUT /my/object-deactivate/<table>` (also `/admin`) | `{"id": [5, 6, 7]}` | `{"deactivated": 3}` |
| Activate | `PUT /my/object-activate/<table>` (also `/admin`) | `{"id": [5, 6, 7]}` | `{"activated": 3}` |
| Delete | `DELETE /my/object-delete/<table>?id=5,6,7` (also `/admin`) | Nothing: ids in the query string | `{"deleted": 3}` |
| Import | `POST /my/object-import-create/<table>`, `POST /admin/object-import-create/<table>`, `PUT /admin/object-import-update/<table>`, `POST /admin/object-import-delete/<table>` | CSV body (any content type), first line the columns | `{"created": 900}`; with `on_conflict=skip` `{"created": 890, "skipped": 10}` |

- A body takes the table's columns except `id`, `created_at`, `created_by_id`, `updated_at`, `updated_by_id`, the two deactivation columns, and `blocked_column`. Not sent: default on create, unchanged on update; `null` writes null; text never empty or only spaces. An empty body: 400 `send at least one column` (update: `send at least one column to change`).
- You decide: a caller sets every column the route's `access` leaves open: block (or leave unlisted) what callers must not set, a status others set, a price, another owner column.
- `{"obj_list": [{...}, {...}]}` on create or update: 1 to 100 rows naming the same columns, all or none; answers the list in the order sent; a refusal names its first refused row (`obj_list row 2: check failed: ...`). A table never has a column named `obj_list` (`electron guide schema`).
- Create and update answer the row as the tier's `object-read` entry shows it (the same JSON a read gives: keys in the file's column order); if the table is not under that read route, only `{"id": 5}`; a copy (`electron guide access`) answers the key and the columns it takes. Every answer holds only columns of `schema.json`: one removed from the file stays in the database, never answered.
- `created_by_id`: the caller on `/my` and `/admin`, empty on `/public`. `updated_by_id`: whoever changed it.
- On `/my`, update, deactivate, activate and delete reach only the caller's rows (`owner=` picks the column, never `any`: that is a read's); another's row is 404 `row not found`. `/my` activate reaches only rows the caller deactivated (`deactivated_by_id`).
- A `where` on the table in the route's `access` (`electron guide access`): a row outside it is not reached (404, as a missing one).
- `/my` import creates rows as `/my` create does: `created_by_id` the caller, the columns its `access` leaves open.
- Ids: 1 to 100, each once, all or none: if one is missing, not the caller's, or (deactivate/activate) already in that state, nothing changes (404 `1 of 3 rows not found: nothing is deleted`, `1 of 3 rows not found or already deactivated: nothing is changed`).
- Deactivate writes `deactivated_at` (and `deactivated_by_id` if present); activate clears both.
- Import create, `on_conflict` (query): `refuse` (the default) answers a row a `unique` or exclusion rule refuses with 409 and writes none; `skip` leaves such rows out (a row already stored, or one repeated in the file), writes the rest and counts them (`ON CONFLICT DO NOTHING`). Any other refusal still writes none. Re-sending a file whose rows have a unique key adds only the new ones.
- Import: all or none, 100,000 rows and 50 MB at most, one at a time per caller (429 `1 import of yours is running, ...`), 2 imports at once on a server (503 past it; one of the 2 only for `/admin`, so an admin's always runs), the whole import within 300 seconds (504). The first line is read as CSV (a name may be quoted). Create: one row per line. Update: each line names its row by key and sets the other columns. Delete: the key alone. Text never empty or only spaces, as a body's. The first bad line is named, for a value and for a table rule alike (400 `line 3: check failed: ...`, 409 `line 3: already exists: ...`); the header is line 1, and a quoted line break inside a value does not start a line.
- Import refusals, 400 unless said: `the file is empty: its first line names the columns`, `the file holds no row`, `the file holds 100001 rows: at most 100000 in one call`, `'<column>' is named twice`, `'<key>' is required: it names the row` (update, delete), `the file names no column to change` (update), `a delete takes '<key>' alone, not '<column>'`, `'<key>' names 1 rows in 2 lines: each line names one row, once`, 404 `N of M rows not found: nothing is updated` (`deleted`).
- Refused, 400: `table 'x' cannot be created in` (not under the route), a column not accepted, and what Postgres refuses (`electron guide errors`).

## Buffered create
For many low-value rows (events, readings): `POST /<tier>/object-create/<table>?mode=buffer` answers `"buffered"` at once (no row, no id); rows are written together shortly after. `mode=now` (the default) writes at once.

- Only where the table's entry under that create route has `buffer_rows` (`{"event": {"buffer_rows": 500}}`), else 400. One row or `obj_list`.
- Written when `buffer_rows` rows wait, and every 5 seconds (`server.object_buffer_flush_sec`). `created_at` is the write time.
- Refused on arrival like any create: a column not taken, a wrong kind, a missing or `null` `is_not_null` column without default (400 `'title' cannot be null`).
- Refused at write time for its content (a `check`, `unique`, missing `parent`, unreadable value, a trigger's refusal): that row alone is dropped, said in the server output and, where the create route logs (not `is_unlogged`), in a `log_api` row for the sending call: its user, the create route's id, `POST`, the code and words that call would have had (400, 409), `response_time_ms` 0, no `ip_address`, `error` `buffer: a row of 'event' was left out: check failed: event_value_range`, the call's `request_id`. The caller is never told: do not buffer rows whose refusal the caller must hear of.
- Refused for the database's state (out of reach, read-only, shutting down, too busy, a timeout or a lock): the rows wait and are tried again, never dropped.
- At most 100,000 rows and 256 MB wait, those being written included; beyond (database out of reach) a create answers 503. A buffered create takes no connection unless its route has a `check_sql`: it is buffered while the database is out of reach. On stop waiting rows are written; a killed server loses at most the last 5 seconds.
