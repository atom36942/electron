# write
| Action | Route | Sent | Answer |
|---|---|---|---|
| Create | `POST /my/object-create/<table>` (also `/public`, `/admin`) | One row: `{"title": "Pay"}` | The row |
| Update | `PUT /my/object-update/<table>` (also `/admin`) | Key and changes: `{"id": 5, "title": "Paid"}` | The row now |
| Deactivate | `PUT /my/object-deactivate/<table>` (also `/admin`) | `{"id": [5, 6, 7]}` | `{"deactivated": 3}` |
| Activate | `PUT /admin/object-activate/<table>` | `{"id": [5, 6, 7]}` | `{"activated": 3}` |
| Delete | `DELETE /my/object-delete/<table>?id=5,6,7` (also `/admin`) | Nothing: ids in the query string | `{"deleted": 3}` |
| Import | `POST /admin/object-import-create/<table>`, `PUT /admin/object-import-update/<table>`, `POST /admin/object-import-delete/<table>` | CSV body (`Content-Type: text/csv`), first line the columns | `{"created": 900}` |

- A body takes the table's columns except `id`, `created_at`, `created_by_id`, `updated_at`, `updated_by_id`, the two deactivation columns, and `blocked_column`. Not sent: default on create, unchanged on update; `null` writes null; text never empty or only spaces. An empty body: 400 `send at least one column` (update: `send at least one column to change`).
- You decide: a caller sets every column the route's `access` leaves open: block (or leave unlisted) what callers must not set, a status others set, a price, another owner column.
- `{"obj_list": [{...}, {...}]}` on create or update: 1 to 100 rows naming the same columns, all or none; answers the list; a refusal names its row (`obj_list row 2: ...`).
- Create and update answer the row as the tier's `object-read` entry shows it; if the table is not under that read route, only `{"id": 5}`.
- `created_by_id`: the caller on `/my` and `/admin`, empty on `/public`. `updated_by_id`: whoever changed it.
- On `/my`, update, deactivate and delete reach only the caller's rows (`owner=` picks the column); another's row is 404 `row not found`.
- Ids: 1 to 100, each once, all or none: if one is missing, not the caller's, or (deactivate/activate) already in that state, nothing changes (404 `1 of 3 rows not found: nothing is deleted`, `1 of 3 rows not found or already deactivated: nothing is changed`).
- Deactivate writes `deactivated_at` (and `deactivated_by_id` if present); activate clears both.
- Import: all or none, 100,000 rows and 50 MB at most. Create: one row per line. Update: each line names its row by key and sets the other columns. Delete: the key alone. A bad line is named (400 `line 3: ...`).
- Refused, 400: `table 'x' cannot be created in` (not under the route), a column not accepted, and what Postgres refuses (`electron guide errors`).

## Buffered create
For many low-value rows (events, readings): `POST /<tier>/object-create/<table>?mode=buffer` answers `"buffered"` at once (no row, no id); rows are written together shortly after. `mode=now` (the default) writes at once.

- Only where the table's entry under that create route has `buffer_rows` (`{"event": {"blocked_column": [], "buffer_rows": 500}}`), else 400. One row or `obj_list`.
- Written when `buffer_rows` rows wait, and every 5 seconds (`constant_object_buffer_flush_sec`). `created_at` is the write time.
- Refused on arrival like any create: a column not taken, a wrong kind, a missing or `null` `is_not_null` column without default (400 `'title' cannot be null`).
- Refused at write time (a `check`, `unique`, missing `parent`, unreadable value): that row alone is dropped, said only in the server output (`electron: buffer: a row of 'event' cannot be written and is left out: ...`). Do not buffer rows whose refusal the caller must hear of.
- At most 100,000 rows wait; beyond (database out of reach) a create answers 503. On stop waiting rows are written; a killed server loses at most the last 5 seconds.
