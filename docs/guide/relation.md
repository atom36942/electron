# relation
Added in the same call:

```
GET /private/object-read/task?relation=[{"table":"users","from":"created_by_id","to":"id","take":"row","column":"id,name"},{"table":"task_comment","from":"id","to":"task_id","take":"rows","limit":3},{"table":"task_comment","from":"id","to":"task_id","take":"count"}]
```

answers rows like `{"id": 5, "title": "Pay", "users": {"id": 7, "name": "Asha"}, "task_comment": [{...}, {...}], "task_comment_count": 12}`.

A relation is `{"table", "from", "to", "take"}`: the other table, this table's column, the other's matching column (same datatype), what is taken. `as` names the key added instead (lowercase letters, digits, `_`; 63 at most); a made key over 63 characters asks for `as` (Postgres would cut it); two relations giving one key are refused (400 `relation: the row already has 'users': name this relation's key with "as"`), so two relations to one table need it: `{"table":"users","from":"assignee_id","to":"id","take":"row","as":"assignee"}`.

| `take` | Also | Key added | Value |
|---|---|---|---|
| `row` | `column`, `order` | `<table>` | The newest row found (by the other table's primary key), or the first in `order`; `null` if none |
| `rows` | `column`, `order`; `limit` (10, at most 100) | `<table>` | A list, newest first (by the other table's key), or in `order` |
| `count` | | `<table>_count` | How many |
| `sum`, `avg`, `min`, `max` | `of`, the column (a number for `sum`, `avg`; never a list, JSON, boolean or uuid) | `<table>_sum`, ... | That value |

A key outside its take's (`limit` on `row`, `of` on `count`) is refused (400 `relation: 'limit' is not for take 'row'`). `column` is a read's: comma separated, each once, `*` every readable column.

- `order`: as a read's (`"read_at desc"`, `"starts_at, id"`), readable columns not a list or JSON; the other table's primary key ends it. The latest reading of each sensor: `{"table":"reading","from":"id","to":"sensor_id","take":"row","order":"read_at desc"}`.
- The other table must be in the same route's `access`; only its readable columns are reached, else 400 `relation: table 'x' cannot be read`. Its `where` there holds on the rows brought.
- Under `/my`, only the other table's rows its first `owner_column` gives the caller. A path there reaches others' rows on the caller's own: `task_comment` with `"owner_column": ["task_id.created_by_id"]` brings every comment on the caller's task. Each `/my` route writes its own list: keep the path off the table's `/my` update and delete (left out, `created_by_id`), or the task's owner changes others' comments too.
- `users` here gives only its allowed columns, never a deactivated user except to an admin.
- `to` is looked up once per row, so it must start a btree index (`"on": "task_id, id"`, no `where`), a unique rule or the primary key of the other table; else 400 `relation: 'task_comment.task_id' has no index that starts with it, ...`, naming the index to add in `schema.json`.
