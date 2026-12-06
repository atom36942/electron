# read
`GET /<tier>/object-read/<table>` and the user reads take these query keys; answer `{"rows": [...], "after": "..." or null}`. What a route reaches: `electron guide access`.

```
GET /my/object-read/task?column=id,title,status&filter=[["status","in",[1,2]],["title","ilike","%pay%"]]&order=status,id desc&limit=50
```

| Key | Value | Not sent |
|---|---|---|
| `column` | Comma separated | Every readable column |
| `filter` | JSON list of conditions, all must hold | All rows |
| `order` | `column` or `column desc`, comma separated; not a list or JSON column | The key, descending (newest first) |
| `limit` | 1 to 1000 | 100 |
| `after` | The previous answer's `after`, unchanged | First page |
| `relation` | JSON list, 5 at most (`electron guide relation`) | None |
| `owner` | `/my` only: one of the table's `owner_column` | The first |

- Paging: send `after` back; `null` on the last page. No page number or total; page 500 costs what page 1 does. Start the order with an indexed column.
- Condition: `["column", "operator", value]`, value as JSON. Groups `{"or": [...]}`, `{"and": [...]}` nest: `[["status","=",1],{"or":[["title","ilike","%pay%"],["tags","contains",["urgent"]]]}]`. At most 20 conditions, 1000 values per list.

| Operator | Value | Columns |
|---|---|---|
| `=`, `!=`, `>`, `>=`, `<`, `<=` | One value: `["status", "=", 1]`, `["created_at", ">=", "2026-01-01"]` | Any but list or JSON |
| `in`, `not in` | A list: `["id", "in", [1, 2, 3]]` | Same |
| `between` | Two values, both included: `["created_at", "between", ["2026-01-01", "2026-02-01"]]` | Same |
| `like`, `ilike` | Pattern with `%`: `["title", "ilike", "%pay%"]` (`ilike` ignores case) | `text` |
| `is null`, `is not null` | None: `["deactivated_at", "is null"]` | Any |
| `contains` | List column holds all of: `["tags", "contains", ["a", "b"]]`; `jsonb`: `["metadata", "contains", {"plan": "pro"}]` | List, `jsonb` |
| `overlap` | List column holds one of: `["tags", "overlap", ["a", "b"]]` | List |

- Deactivated rows are answered too: filter `["deactivated_at", "is null"]`.
- A board with a column per status: one read per status, sent together, each with its own `after`.
- Refused, 400: an unreadable column, answered, filtered or ordered by (`column 'email' cannot be read`); an unknown key; an operator unfit for the column; a value Postgres cannot cast (its words); an `after` of another list.

## Export
`GET /<tier>/object-export/<table>` answers a CSV file (`text/csv`, named after the table) of every row found. Keys: a read's `column`, `filter`, `order`, `limit` (default and most `constant_export_row_max`); `after` and `relation` refused. Each tier has its own `access`, so a table can be read but not exported; the private export ships on, reaching only `test`.
- One at a time per caller (the user, or the address without a token; 429 `1 export of yours is running, ...`), 4 at once on a server (503 past it), also counting `POST /admin/query-export`; one whose caller stops reading for 20 seconds is ended. Never cached.
