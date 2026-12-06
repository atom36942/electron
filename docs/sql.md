# sql
An entry and one statement in `sql/`.

```json
{
  "GET /task/summary":    {"id": 1000, "is_active": true, "is_token": true, "role": [2], "is_permission": false, "user_check_mode": "token", "rate_limit": {"limit": 60, "window_sec": 60}, "is_log": true, "cache": null, "sql": "task_summary", "code": null, "is_one_row": false, "input": {"status": {"datatype": "smallint", "is_required": false, "in": "query"}}, "access": null},
  "PUT /task/{id}/close": {"id": 1001, "is_active": true, "is_token": true, "role": [2], "is_permission": false, "user_check_mode": "token", "rate_limit": null, "is_log": true, "cache": null, "sql": "task_close", "code": null, "is_one_row": true, "input": {"id": {"datatype": "bigint", "is_required": true, "in": "path"}, "note": {"datatype": "text", "is_required": true, "in": "body"}}, "access": null}
}
```

```sql
-- sql/task_summary.sql
SELECT status, count(*) AS count
FROM task
WHERE created_by_id = :caller AND (:status IS NULL OR status = :status)
GROUP BY status ORDER BY status
LIMIT 100
```

```sql
-- sql/task_close.sql
UPDATE task SET status = 2, title = title || ' (' || :note || ')'
WHERE id = :id AND created_by_id = :caller
RETURNING id, status, title
```

- `:name` is an `input` value (null when not sent), `:caller` the caller's id, `:role` their role; never `$1`. A `:name` not in `input` stops the start. `:caller` or `:role` need `is_token: true`, and `is_per_user: true` if cached.
- `access` (allowed, blocked, owner columns) is only for Electron's routes, which take table and columns from the caller; a project's own route in SQL or code writes `"access": null` (anything else stops the start): its statement is the rule. Login, role, permission and rate limit are still checked from its entry before it runs.
- You decide: name the columns, never `SELECT *` on a table with private columns (a column added later would be answered); restrict private rows by the caller (`WHERE created_by_id = :caller`); bound lists with `LIMIT`.
- One statement answering rows (`SELECT`, or a write with `RETURNING`), 64 KB at most, prepared at start: one Postgres rejects stops the start, and so does an answered column Electron cannot write as JSON (range, interval): cast it (`::text`, `::jsonb`). Answers JSON rows only; a file answer is a route in code.
- Values are checked against their datatype first (`electron guide inputs`), then reach Postgres as written: a `numeric` keeps every digit.
- A `.sql` file no route names, or a named file missing, stops the start.
- `electron_refuse(code, 'message')` (made by Electron in every database) refuses with code 400, 403, 404 or 409 and `{"status": 0, "message": "<the words>"}`. Without it a statement can only answer no row (`is_one_row`: 404 `not found`).

```sql
-- sql/task_close.sql, saying why it closes nothing
UPDATE task SET status = 2, title = title || ' (' || :note || ')'
WHERE id = :id AND created_by_id = :caller
  AND (SELECT CASE
      WHEN NOT EXISTS (SELECT 1 FROM task WHERE id = :id AND created_by_id = :caller) THEN electron_refuse(404, 'task not found')
      WHEN EXISTS (SELECT 1 FROM task WHERE id = :id AND status = 2) THEN electron_refuse(409, 'the task is already closed')
      ELSE true END)
RETURNING id, status, title
```

- Write it exactly so: `AND (SELECT CASE WHEN <wrong> THEN electron_refuse(...) ... ELSE true END)`. The `CASE` fixes the order (first match refuses); the bracketed `SELECT` is decided once, before any row is read, also when none is found. A bare `WHERE` condition runs in any order and only on rows read.
- Another code or a null message: 500 `something went wrong`, named in the server output. No status above 409.
- The words reach the caller as written: nothing private. A refusal undoes the whole statement. A route in code refuses the same way, through `Failure::postgres`.
