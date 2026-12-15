# schema
Each start makes the database match the file; no table or column is ever removed (below: what a removed one keeps). Top keys, in this order: `extension`, `table`, `sql`, `message`.

- A top key is written in full or empty (`[]` for `extension`, `{}` for the others), meaning none; left out means the same. `electron format` keeps an empty one and adds a missing one, so the file shows all four, as `electron new` writes it. `null` or `false` there stops the start.
- Below the top, a key holding `null`, `false`, `[]` or `{}` is refused at the start, named (`electron format` leaves it out): a missing key means nothing, so every key there says something. A column or table writes only what differs from what leaving a key out means (the table below).

```json
{
  "extension": [],
  "table": {
    "task": {
      "column": [
        "id",
        "created_at",
        {"name": "created_by_id", "datatype": "bigint"},
        "deactivated_at",
        "deactivated_by_id",
        {"name": "status", "datatype": "smallint", "is_not_null": true, "default": "1"},
        {"name": "title", "datatype": "text", "is_not_null": true}
      ],
      "unique": [
        {"column": ["created_by_id", "title"], "where": "deactivated_at IS NULL"}
      ],
      "index": [
        {"method": "btree", "on": "created_by_id, id"}
      ],
      "check": {
        "task_status_known": "status in (1, 2)"
      }
    },
    "task_comment": {
      "column": [
        "id",
        "created_by_id",
        {"name": "task_id", "datatype": "bigint", "is_not_null": true},
        {"name": "description", "datatype": "text", "is_not_null": true}
      ],
      "index": [
        {"method": "btree", "on": "task_id, id"}
      ],
      "parent": [
        {"column": "task_id", "table": "task"}
      ]
    },
    "users": {
      "column": [
        {"name": "city", "datatype": "text"}
      ]
    }
  },
  "sql": {},
  "message": {}
}
```

Every key, where it goes, and what leaving it out means:

| Key | In | Value | Left out |
|---|---|---|---|
| `extension` | top | Postgres extensions the project needs, each once: `["pg_trgm"]` (fast "contains"), `["btree_gist"]` (exclusion rules). A hosted database may need an admin to allow one | none (`[]`) |
| `table` | top | Tables by name: the project's whole; one of Electron's (`users`, `log_api`, `job_run`, `log_change`, `message`, `test`: names a project's own table never takes) only what is added to it, `column`, `unique`, `index`, `check` (`users` above); re-writing a column Electron's table has stops the start | no table (`{}`) |
| `sql` | top | Names mapped to SQL the keys cannot say (below) | none (`{}`) |
| `message` | top | The words a rule's refusal answers in place of Electron's, its code kept, by constraint name: `{"task_code_unique": "that code is taken", "task_status_known": "pick a known status", "booking_no_overlap": "the room is booked then"}`. Any rule, by the name the database holds: a `unique` (`<table>_<columns>_unique`; with `where`, `<table>_<columns>_unique_<hash>`, the hash of columns and condition), a `check` (its name), a `parent` (`<table>_<column>_parent`), one made in `sql` (an exclusion rule, by its name). A name past 63 characters is cut and ends with a hash. A key naming no rule of the file or the database stops the start, listing the table's rules (`electron schema-plan` prints a new rule's name; psql `\d <table>` every one). A name is lowercase letters, digits and `_`; never empty | Electron's words (`{}`) |
| `column` | table | The columns, in order; at least one. Each a bare name of Electron's (below) or an object of its own | (required) |
| `primary_key` | table | Column names: `["code"]`. Each `is_not_null` `true`. Update, deactivate, activate, delete and update/delete imports need a one-column key; a read or export any key (its pages end on it) | a bare `"id"`: `["id"]`; else no primary key |
| `unique` | table | Rules `{"column": ["code"]}`, `where` (SQL) to limit one to matching rows: `{"column": ["created_by_id", "title"], "where": "deactivated_at IS NULL"}`. A broken one answers 409 `already exists: <name>` (`message`) | none |
| `index` | table | `{"method": "btree", "on": "created_at desc"}`. `method`: `btree`, `gin`, `gist`, `hash`, `brin`. `on`: only what goes inside the index's brackets (`"lower(email), role"`, `"title gin_trgm_ops"`). `where`: a partial index's condition (`"status = 1"`). A btree index ends with the primary key, as every read's order does, in its last column's direction (`created_at` → `created_at, id`; `status desc` → `status desc, id desc`), unless `on` names a key column: so `order=created_at desc` and `filter status = 1` with the default order read only their page. Named from table and columns (`task_created_by_id_id_btree`); an expression or `where` adds a hash of it, so a changed one is a new index: the old removed, the new built | none |
| `check` | table | Names and their SQL: `{"task_status_known": "status in (1, 2)"}`; a broken one answers 400 `check failed: <name>` | none |
| `parent` | table | `{"column": "task_id", "table": "task"}`: a row needs its parent (400 `no such parent row: <table>_<column>_parent`) and is removed with it. Needs a btree index starting with the column (no `where`), and the other table a one-column primary key of the same datatype | none |
| `is_update_disabled` | table | `true`: Postgres refuses every update (a log); no route that updates may reach the table | updates allowed |
| `is_system` | table | `true`: no object route writes it, `/admin` included (`electron guide access`); reads follow `access`; the project's own SQL or code routes and jobs write it | written by the routes `access` opens |
| `is_delete_disabled` | table | `true`: Postgres refuses every delete; no route that deletes may reach it, and it has no `parent` | deletes allowed |
| `is_log_change` | table | `true`: every update that changes the row and every delete writes its earlier values to Electron's `log_change` (below). Needs a one-column `bigint` primary key; not on Electron's tables | not logged |
| `name` | column | Lowercase letters, digits and `_` | (required) |
| `datatype` | column | `text`, `smallint`, `integer`, `bigint`, `numeric`, `double precision`, `boolean`, `date`, `timestamptz`, `jsonb`, `uuid`, `text[]`, `integer[]`, `bigint[]` | (required) |
| `is_not_null` | column | `true`: a row must hold a value (400 `'<column>' cannot be null`). Changed on an existing column, the start sets it: to `false` always; to `true` only when no row holds null (else it stops in Postgres's words: fill them first, in a `sql` entry of an earlier start or with psql) | null allowed |
| `default` | column | SQL text: `"now()"`, `"1"`, `"'{}'"` | no default |
| `identity` | column | `"always"` or `"by_default"`: numbered by Postgres. `smallint`/`integer`/`bigint`, `is_not_null` `true`, no `default` | not numbered |
| `is_system` | column | `true`: no object route takes the column, `/admin` included; the project's own routes and jobs fill it | taken where `access` opens it |
| `old_name` | column | The column's previous name: renamed at the next start. Remove the key once every database has the new name | no rename |

Columns with a meaning to Electron (add the ones a table needs), each written as its bare name, which holds its shape:

| Bare name | Shape | What |
|---|---|---|
| `"id"` | `bigint`, `is_not_null`, `identity` `always`; the primary key unless `primary_key` names another | Numbered by Postgres |
| `"created_at"` | `timestamptz`, `is_not_null`, `default` `now()` | Filled by the database |
| `"created_by_id"` | `bigint`, `is_not_null` | The caller who made the row. A table rows reach with no caller (`/public/object-create`, a job) writes it whole, `{"name": "created_by_id", "datatype": "bigint"}` (`task` above) |
| `"updated_at"`, `"updated_by_id"` | `timestamptz`; `bigint` | Filled by the database and Electron on each update |
| `"deactivated_at"`, `"deactivated_by_id"` | `timestamptz`; `bigint` | Rows switched off and on, written only by the deactivate and activate routes; `deactivated_by_id` keeps who |

- A column `updated_at` is `timestamptz` (another datatype is refused): Postgres sets it on every update. Every table refuses `TRUNCATE`.
- None is ever sent by a caller. One written whole exactly as its shape says nothing and stops the start (`electron format` writes the bare name); written whole otherwise, it is that shape.
- `deleted_at`, `deleted_by_id` are refused: a delete removes the row. So are `obj_list` (a body of that one key is a list of rows), `electron_line` and `electron_position` (Electron adds them to a write's rows).

Refused at the start: an existing column with another datatype or identity; a different primary key; a new `is_not_null` column without default on a table with rows; two identical unique rules or indexes; a `default`, `on` or `where` Postgres rejects; a unique rule, check or parent that existing rows break; a check or a foreign key of the name the file gives (`<table>_<column>_parent`) not made by Electron.

- A unique rule the rows break stops every start (its build fails) until they are fixed from outside: the server does not start and `sql` runs only after the indexes, so remove the duplicates with psql, then start.
- A new check or parent checks every existing row while holding its table: on a big table, add it at a quiet time.
- A new index is built without blocking writes, but its build waits for every transaction on its table, then for every transaction older than it on any table (a long job, an export, an idle psql session): the start waits with it, and says which index it builds.
- Removed from the file: an index, unique rule, check, parent or guard Electron made is removed. A column is kept with its data; one `is_not_null` with no default allows null from then on, so creates work without it. This holds for every column of a listed table the file does not name, one added by hand too. A table is kept whole, with its indexes, checks, guards, change-log trigger and parent ties (their cascade still deletes its rows with a parent's): drop it in a `sql` entry (`DROP TABLE IF EXISTS old_note`), then remove the entry.
- One version of the file runs at a time: a server with an older file undoes the newer one's indexes, rules and guards at its start (`electron guide deploy`).

## `log_change`: a row's earlier values
Electron's table, written by its trigger (`electron_log_change`, after each row updated or deleted) on every table `is_log_change`; removing the key removes the trigger, never the rows.

| Column | Holds |
|---|---|
| `id`, `created_at` | Numbered; when |
| `created_by_id` | The caller of the object write that changed it (`/my`, `/admin` update, deactivate, activate, delete, import); null for a project's own route or job |
| `table_name`, `row_id` | The row (its key) |
| `action` | 1 update, 2 delete |
| `old` | The row before, as JSON |

- An update changing nothing but `updated_at` and `updated_by_id` is not logged. A cascaded delete (a parent's) logs each logged child.
- Updates refused (`is_update_disabled`), no object route writes it (`is_system`); an admin read reaches it only where written (`"log_change": {}` in its `access`: `old` holds whole rows, so it shows what the route blocks on their tables), then `GET /admin/object-read/log_change?filter=[["table_name","=","task"],["row_id","=",7]]`. Kept until deleted: a job in SQL cleans it (`electron guide settings`).

## `sql`: what the keys cannot say
A name mapped to SQL for what no key expresses (exclusion rule, range, generated column, view). This forbids overlapping bookings of a room (its table `booking` goes under `table`, shown empty here):

```json
{
  "extension": ["btree_gist"],
  "table": {},
  "sql": {
    "booking_no_overlap": "DO $$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'booking_no_overlap') THEN ALTER TABLE booking ADD CONSTRAINT booking_no_overlap EXCLUDE USING gist (room_id WITH =, tstzrange(start_at, end_at) WITH &&) WHERE (status = 1); END IF; END $$"
  },
  "message": {}
}
```

- Runs at every start, last, after tables, columns, checks, parents, unique rules and indexes: every entry in name order, in one transaction. So an entry may rely on anything the file makes (`ON CONFLICT (code) DO NOTHING` for seed rows).
- Must be safe to rerun: `CREATE OR REPLACE`, `IF NOT EXISTS`, `ON CONFLICT DO NOTHING`, or the `DO $$` form above.
- An entry Postgres refuses stops the start, named, in Postgres's words; then no entry is applied (tables and indexes are). `schema-plan` lists entries without trying them.
- Removing an entry does not undo it: drop it in another entry.
- Object routes neither read nor write a column the keys cannot describe (a range, a generated column): use a project route. Rules made here still guard every write: exclusion 409 `conflicts with another row: <name>`, a trigger's `RAISE` 400 with its words, its `electron_refuse` its own code and words (`electron guide sql`).

## Triggers: what every write keeps
A trigger made in `sql` holds for every write of its table: Electron's object routes, imports, the project's own routes and jobs. Three uses, nothing else: refuse a write (`electron_refuse`), fill a column of the row written, add a row to a table of the project's own that a job reads (an outbox). Any other effect of a write (a running sum in another table, a call out) is a project route or a job. One entry each, rerun safely: `CREATE OR REPLACE FUNCTION ...; CREATE OR REPLACE TRIGGER ...`.

### Allowed status transitions
`ticket.status`: 1 open, 2 doing, 3 done, 4 dropped. Open moves to doing or dropped, doing to done or dropped; done and dropped stay.

```json
{
  "extension": [],
  "table": {
    "ticket": {
      "column": [
        "id",
        "created_by_id",
        {"name": "title", "datatype": "text", "is_not_null": true},
        {"name": "status", "datatype": "smallint", "is_not_null": true, "default": "1"}
      ],
      "check": {
        "ticket_status_known": "status in (1, 2, 3, 4)"
      }
    }
  },
  "sql": {
    "ticket_status_move": "CREATE OR REPLACE FUNCTION ticket_status_move() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.status <> OLD.status AND (OLD.status, NEW.status) NOT IN ((1, 2), (1, 4), (2, 3), (2, 4)) THEN PERFORM electron_refuse(409, format('status %s cannot become %s', OLD.status, NEW.status)); END IF; RETURN NEW; END $$; CREATE OR REPLACE TRIGGER ticket_status_move BEFORE UPDATE OF status ON ticket FOR EACH ROW EXECUTE FUNCTION ticket_status_move()"
  },
  "message": {}
}
```

- `PUT /my/object-update/ticket` `{"id": 7, "status": 3}` on an open ticket: 409 `status 1 cannot become 3`; an import update stops at that line. A `check` sees one value; a move needs the old one too.
- Who moves it is `access`: block `status` where callers must not set it, and give staff a copy whose access allows it (`electron guide access`).

### Computed values
`order_line.total` is `quantity * unit_price`, filled on every insert and update; `is_system`, so no route takes it, and reads answer it like any column.

```json
{
  "extension": [],
  "table": {
    "order_line": {
      "column": [
        "id",
        "created_by_id",
        {"name": "quantity", "datatype": "integer", "is_not_null": true},
        {"name": "unit_price", "datatype": "numeric", "is_not_null": true},
        {"name": "total", "datatype": "numeric", "is_system": true}
      ]
    }
  },
  "sql": {
    "order_line_total": "CREATE OR REPLACE FUNCTION order_line_total() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN NEW.total := NEW.quantity * NEW.unit_price; RETURN NEW; END $$; CREATE OR REPLACE TRIGGER order_line_total BEFORE INSERT OR UPDATE ON order_line FOR EACH ROW EXECUTE FUNCTION order_line_total()"
  },
  "message": {}
}
```

- The price from the product, not the caller (a caller sets every open column: `electron guide write`): `product_id` a `parent` column, `unit_price` `{"datatype": "numeric", "is_system": true}` (no `is_not_null`: a buffered create checks it before the trigger runs), and the function first sets `IF TG_OP = 'INSERT' OR NEW.product_id IS DISTINCT FROM OLD.product_id THEN NEW.unit_price := (SELECT price FROM product WHERE id = NEW.product_id); END IF;`.
- Rows written before the trigger keep `null` until written again: fill them once in the same entry (`UPDATE order_line SET total = quantity * unit_price WHERE total IS NULL`).
- Not stored, computed when read: a route in SQL (`SELECT id, quantity * unit_price AS total FROM order_line WHERE created_by_id = :caller ...`, `electron guide sql`). A sum over rows: `sum=` of a group (`electron guide group`).

### Outbox: notifications that are not lost
The write adds a row to `outbox` in its own transaction: no write without its notice, no notice of an undone write. A job in code sends unsent rows (a webhook, an email, a push) and marks each sent (`electron guide code`, `### Outbox`).

```json
{
  "extension": [],
  "table": {
    "outbox": {
      "column": [
        "id",
        "created_at",
        {"name": "topic", "datatype": "text", "is_not_null": true},
        {"name": "payload", "datatype": "jsonb", "is_not_null": true},
        {"name": "tries", "datatype": "smallint", "is_not_null": true, "default": "0"},
        {"name": "error", "datatype": "text"},
        {"name": "sent_at", "datatype": "timestamptz"}
      ],
      "index": [
        {"method": "btree", "on": "id", "where": "sent_at IS NULL"}
      ],
      "is_system": true
    }
  },
  "sql": {
    "ticket_outbox": "CREATE OR REPLACE FUNCTION ticket_outbox() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF TG_OP = 'UPDATE' AND NEW.status = OLD.status THEN RETURN NULL; END IF; INSERT INTO outbox (topic, payload) VALUES (CASE TG_OP WHEN 'INSERT' THEN 'ticket_new' ELSE 'ticket_status' END, jsonb_build_object('id', NEW.id, 'status', NEW.status, 'created_by_id', NEW.created_by_id)); RETURN NULL; END $$; CREATE OR REPLACE TRIGGER ticket_outbox AFTER INSERT OR UPDATE OF status ON ticket FOR EACH ROW EXECUTE FUNCTION ticket_outbox()"
  },
  "message": {}
}
```

- A row per new ticket and per status move. `is_system`: only the trigger and the job write it; an admin reads it (`GET /admin/object-read/outbox?filter=[["sent_at","is null"]]`).
- Sent rows pile up: a job in SQL deletes old ones (`DELETE FROM outbox WHERE sent_at < now() - interval '30 days'`, `electron guide settings`).
