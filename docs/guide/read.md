# read
`GET /<tier>/object-read/<table>` and the user reads take these query keys; answer `{"rows": [...], "after": "..." or null}`. What a route reaches: `electron guide access`.

```
GET /my/object-read/task?column=id,title,status&filter=[["status","in",[1,2]],["title","ilike","%pay%"]]&order=status,id desc&limit=50
```

| Key | Value | Not sent |
|---|---|---|
| `column` | Comma separated, each once; `*` is every readable column | Every readable column |
| `filter` | JSON list of conditions, all must hold | All rows |
| `order` | `column` or `column desc`, comma separated; not a list or JSON column; the primary key (every column of it) ends it | The primary key, descending (newest first) |
| `limit` | 1 to `limit.read_limit_max` (1000) | `limit.read_limit_default` (100) |
| `after` | The previous answer's `after`, unchanged | First page |
| `relation` | JSON list, 5 at most (`electron guide relation`) | None |
| `owner` | `/my` only: one of the table's `owner_column`, or `any`: rows any of them gives the caller (sent or received, made or assigned: one list) | The first |

- Paging: send `after` back with the same `order`, `filter` and `owner`; `null` on the last page. No page number or total; page 500 costs what page 1 does. Start the order with an indexed column (a btree index ends with the primary key, so its ties cost nothing: `electron guide schema`). A page holds fewer rows than `limit` when its answer reaches `limit.read_answer_mb` (16 MB): `after` then gives the rest. Only tables with a primary key are read (`electron guide access`).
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

- A value is cast by Postgres to the column's type, so its special values work on a time column: `"now"` is the statement's time (`["ends_at", ">", "now"]`), `"today"`, `"tomorrow"`, `"yesterday"` the day's start, `"infinity"`; all in UTC (`"today"` and `"now"` on a `date` column are the UTC date). On a text column they are text.
- A route's `access` may hold a `where` of its own (`electron guide access`): its conditions hold on every call, whatever `filter` says.
- Deactivated rows are answered too: filter `["deactivated_at", "is null"]`.
- A board with a column per status: one read per status, sent together, each with its own `after`.
- Refused, 400: an unreadable column, answered, filtered or ordered by (`column 'email' cannot be read`); an unknown key; an operator unfit for the column; a value Postgres cannot cast (its words); an `after` of another list.

## Export
`GET /<tier>/object-export/<table>` answers a CSV file (`text/csv`, named after the table) of every row found. Keys: a read's `column`, `filter`, `order`, `owner` (`/my`), `limit` (default and most `limit.export_row_max`), and `label=true`: a column with words in `settings.json` `label` is written as the word of its code (`status` 2 → `In Progress`; a code without a word stays the number; `filter` and `order` still take codes), and `relation`, each one column added at the end of the file: `take` `row` with one `column` (a user id as its username: `[{"table":"users","from":"assigned_to_id","to":"id","take":"row","column":"username","as":"assigned_to"}]`; empty when none), `count`, `sum`, `avg`, `min`, `max`; `rows` refused. The tables a relation reaches are the export's own; a `/public`, `/private` or `/my` export takes its tier's read's, `users` included (its `allowed_column`, never exported itself). `after` refused. Each tier has its own `access`, so a table can be read but not exported; the private export ships on, reaching the tables of `GET /private/object-read/{table}` (none as shipped) unless its own `access` writes them.
- One at a time per caller (the user, or the address without a token; 429 `1 export of yours is running, ...`), 4 at once on a server (503 past it), also counting `POST /admin/query-export`; 3 of the 4 at most from routes outside `/admin`, so an admin's always runs. One whose caller stops reading for 20 seconds, or reads slower than 16 KB a second on average once 20 seconds have passed, is ended: the file then ends in an error (the connection closes before the last chunk), never cut short as if whole. Never cached: `cache` on an export route stops the start.
