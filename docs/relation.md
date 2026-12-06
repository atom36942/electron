# relation
Added in the same call:

```
GET /private/object-read/task?relation=[{"table":"users","from":"created_by_id","to":"id","take":"row","column":"id,name"},{"table":"task_comment","from":"id","to":"task_id","take":"rows","limit":3},{"table":"task_comment","from":"id","to":"task_id","take":"count"}]
```

answers rows like `{"id": 5, "title": "Pay", "users": {"id": 7, "name": "Asha"}, "task_comment": [{...}, {...}], "task_comment_count": 12}`.

A relation is `{"table", "from", "to", "take"}`: the other table, this table's column, the other's matching column (same datatype), what is taken. `as` names the key added instead (lowercase letters, digits, `_`; 63 at most); two relations giving one key are refused (400 `relation: the row already has 'users': name this relation's key with "as"`), so two relations to one table need it: `{"table":"users","from":"assignee_id","to":"id","take":"row","as":"assignee"}`.

| `take` | Also | Key added | Value |
|---|---|---|---|
| `row` | `column` | `<table>` | The newest row found (by the other table's key), or `null` |
| `rows` | `column`; `limit` (10, at most 100) | `<table>` | A list, newest first (by the other table's key) |
| `count` | | `<table>_count` | How many |
| `sum`, `avg`, `min`, `max` | `of`, the column (a number for `sum`, `avg`) | `<table>_sum`, ... | That value |

- The other table must be in the same route's `access`; only its readable columns are reached, else 400 `relation: table 'x' cannot be read`.
- Under `/my`, only the caller's own rows of the other table (its first `owner_column`): others' comments on the caller's task need the `/private` read or a project route.
- `users` here gives only its allowed columns, never a deactivated user except to an admin.
- `to` is looked up once per row, so it must start a btree index (`"on": "task_id, id"`, `where` null), a unique rule or the primary key of the other table; else 400 `relation: 'task_comment.task_id' has no index that starts with it, ...`, naming the index to add in `schema.json`.
