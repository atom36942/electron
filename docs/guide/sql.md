# sql
An entry and one statement in `sql/`.

```json
{
  "GET /task/summary":    {"id": 1000, "role": [2], "rate_limit": {"limit": 60, "window_sec": 60}, "sql": "task_summary", "input": {"status": {"datatype": "smallint"}}},
  "PUT /task/{id}/close": {"id": 1001, "role": [2], "sql": "task_close", "is_one_row": true, "input": {"id": {"datatype": "bigint"}, "note": {"datatype": "text", "is_required": true}}}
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

- `:name` is an `input` value (null when not sent), `:caller` the caller's id, `:role` their role; never `$1`. A `:name` not in `input` stops the start. `:caller` or `:role` need a token (not `is_public`), and `is_per_user: true` if cached.
- `access` (allowed, blocked, owner columns) is only for Electron's routes, which take table and columns from the caller; a project's own route in SQL or code leaves it out (written, it stops the start): its statement is the rule. Login, role, permission and rate limit are still checked from its entry before it runs.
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

## Several rows from one call
A checkout: an order and its lines from one body, stock taken, refused whole when a product is missing or short. One statement, so all or nothing.

```json
{
  "POST /order/place": {"id": 1010, "role": [2], "rate_limit": {"limit": 10, "window_sec": 60}, "sql": "order_place", "is_one_row": true, "input": {"lines": {"datatype": "jsonb", "is_required": true}}}
}
```

```sql
-- sql/order_place.sql; body {"lines": [{"product_id": 1, "quantity": 3}]}
WITH line AS (
  SELECT product_id, sum(quantity) AS quantity
  FROM jsonb_to_recordset(:lines) AS l(product_id bigint, quantity integer)
  GROUP BY product_id
), taken AS (
  UPDATE product p SET stock = p.stock - line.quantity
  FROM line
  WHERE p.id = line.product_id AND line.quantity > 0 AND p.stock >= line.quantity
  RETURNING p.id, p.price, line.quantity
), o AS (
  INSERT INTO "order" (created_by_id) VALUES (:caller) RETURNING id
), l AS (
  INSERT INTO order_line (created_by_id, order_id, product_id, quantity, unit_price)
  SELECT :caller, o.id, taken.id, taken.quantity, taken.price FROM o, taken
  RETURNING id
)
SELECT o.id, (SELECT count(*) FROM l) AS line_count
FROM o
WHERE (SELECT CASE
    WHEN NOT EXISTS (SELECT 1 FROM line) THEN electron_refuse(400, 'send at least one line')
    WHEN (SELECT count(*) FROM taken) < (SELECT count(*) FROM line) THEN electron_refuse(409, 'a product is missing or short of stock')
    ELSE true END)
```

- A `jsonb` input reaches the statement as `jsonb`: `jsonb_to_recordset(:lines) AS l(<column> <type>, ...)` gives its rows; a key missing in an element is null.
- Every part of a `WITH` runs, read or not; a refusal anywhere undoes them all. The stock test sits in the `UPDATE`'s `WHERE`, so two checkouts at once never take more than there is; the final `CASE` refuses when a line was not taken.
- The price comes from `product`, never the body.

## A check on one of Electron's routes
`"check_sql": "<file>"` on an Electron route or a copy (`{"POST /my/object-create/{table}": {"check_sql": "create_check"}}`) runs `sql/<file>.sql` after Electron's own refusals (the input, the table reached, a row missing or not the caller's, a user out of reach, a message to oneself, the row's own rules ...), before the route's work: a caller hears Electron's refusal first, and the check sees only what Electron lets through. Its values: the route's `input` by `:name` (`electron core "<route>"` lists them), `:caller`, `:role`; on a create, update or import, also each column of a row the route takes, by its name (`:assignment_id`), and it is asked of every row sent.

```sql
-- sql/create_check.sql: a user who was reported writes no comment
SELECT CASE
  WHEN :table = 'comment' AND EXISTS (SELECT 1 FROM user_report WHERE user_id = :caller) THEN electron_refuse(403, 'you cannot comment')
  ELSE true END AS is_allowed
```

- It answers one row of one `boolean` column: `true` runs the route; `false` or `null` 403 `not allowed`; `electron_refuse` its own words; several rows 500 (named in the server output); no row 403 on a route in SQL, 500 on the others.
- On a create, update or import: one statement asks it of every row, after the body or file is checked, before anything is written. A row's `:<column>` is its value as sent: a column not sent is null (an update's unsent columns too, not the stored value; an import's columns the file lacks). One row refused writes none: 403 `not allowed`, in a list `obj_list row 2: not allowed`, in a file `line 3: not allowed`. A column of the same name is one datatype in every table the route reaches (else the start stops); `:table` tells the tables apart. The route's input wins a name both have.
- Checked at start as a route's statement: a missing file, a `:name` not in the route's input nor a row's column, or not one boolean column stops it, naming the route. A row check reads rows, never `:file`.
- It guards the route it is written on alone: written on the create, `POST /my/object-import-create/{table}` still writes rows.
- On a /my create, update or import-create it may decide a parent column of an owner path the route takes (a first step, or a later step on its own table) (`electron guide access`, `owner_column`): the start then asks no `parent_owner` or block there.

### Messages between users
Electron's five `/my/message-*` routes, with a `check_sql` on send for who may write to whom: `electron guide messages`.

### A row addressed to another: a hand-in
A student's `submission` names an `assignment` (`parent`), whose `course` has a `teacher_id`; the teacher reads the submissions of their courses by the owner path. The check holds the hand-in to courses the student is enrolled in (`enrolment`: `course_id`, `student_id`).

```json
{
  "GET /my/object-read/{table}":    {"access": {"submission": {"owner_column": ["created_by_id", "assignment_id.course_id.teacher_id"]}}},
  "POST /my/object-create/{table}": {"check_sql": "submission_check", "access": {"submission": {}}}
}
```

```sql
-- sql/submission_check.sql: a submission names an assignment of a course the caller is enrolled in
SELECT :table <> 'submission' OR EXISTS (
  SELECT 1 FROM assignment a JOIN enrolment e ON e.course_id = a.course_id
  WHERE a.id = :assignment_id AND e.student_id = :caller) AS is_allowed
```

- The teacher: `GET /my/object-read/submission?owner=assignment_id.course_id.teacher_id`. Without the check the start stops: the create takes `assignment_id`, the path's first step, unchecked (a student could plant a row in another teacher's list).
