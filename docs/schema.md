# schema
Each start adds what the database lacks; no table or column is ever removed. Top keys: `extension`, `table`, `extend`, `sql`.

```json
{
  "extension": [],
  "table": {
    "task": {
      "column": [
        {"name": "id", "datatype": "bigint", "is_not_null": true, "default": null, "identity": "always", "old_name": null},
        {"name": "created_at", "datatype": "timestamptz", "is_not_null": true, "default": "now()", "identity": null, "old_name": null},
        {"name": "created_by_id", "datatype": "bigint", "is_not_null": false, "default": null, "identity": null, "old_name": null},
        {"name": "deactivated_at", "datatype": "timestamptz", "is_not_null": false, "default": null, "identity": null, "old_name": null},
        {"name": "deactivated_by_id", "datatype": "bigint", "is_not_null": false, "default": null, "identity": null, "old_name": null},
        {"name": "status", "datatype": "smallint", "is_not_null": true, "default": "1", "identity": null, "old_name": null},
        {"name": "title", "datatype": "text", "is_not_null": true, "default": null, "identity": null, "old_name": null}
      ],
      "primary_key": ["id"],
      "unique": [
        {"column": ["created_by_id", "title"], "where": "deactivated_at IS NULL"}
      ],
      "index": [
        {"method": "btree", "on": "created_by_id, id", "where": null}
      ],
      "check": [
        {"name": "task_status_known", "sql": "status in (1, 2)"}
      ],
      "parent": [],
      "is_update_disabled": false,
      "is_delete_disabled": false
    },
    "task_comment": {
      "column": [
        {"name": "id", "datatype": "bigint", "is_not_null": true, "default": null, "identity": "always", "old_name": null},
        {"name": "created_by_id", "datatype": "bigint", "is_not_null": false, "default": null, "identity": null, "old_name": null},
        {"name": "task_id", "datatype": "bigint", "is_not_null": true, "default": null, "identity": null, "old_name": null},
        {"name": "description", "datatype": "text", "is_not_null": true, "default": null, "identity": null, "old_name": null}
      ],
      "primary_key": ["id"],
      "unique": [],
      "index": [
        {"method": "btree", "on": "task_id, id", "where": null}
      ],
      "check": [],
      "parent": [
        {"column": "task_id", "table": "task"}
      ],
      "is_update_disabled": false,
      "is_delete_disabled": false
    }
  },
  "extend": {
    "users": {
      "column": [
        {"name": "city", "datatype": "text", "is_not_null": false, "default": null, "identity": null, "old_name": null}
      ],
      "unique": [],
      "index": [],
      "check": []
    }
  },
  "sql": {}
}
```

- `table`: the project's tables, each whole; one of Electron's here stops the start.
- `extend`: additions (columns, unique rules, indexes, checks) to Electron's tables `users`, `message`, `log_api`, `test`; re-writing a column Electron has stops the start.
- `extension`: Postgres extensions the project needs (`pg_trgm` for fast "contains", `btree_gist` for exclusion rules). A hosted database may need an admin to allow one.
- Datatypes: `text`, `smallint`, `integer`, `bigint`, `numeric`, `double precision`, `boolean`, `date`, `timestamptz`, `jsonb`, `uuid`, `text[]`, `integer[]`, `bigint[]`.
- `default`: SQL text (`"now()"`, `"1"`) or `null`. `identity`: `"always"`, `"by_default"`, `null`; an identity column is `smallint`/`integer`/`bigint`, `is_not_null: true`, `default: null`. `old_name`: the previous name, to rename.
- Filled by the database or Electron, never sent by a caller: `id`, `created_at`, `created_by_id`, `updated_at` (nullable `timestamptz`), `updated_by_id` (nullable `bigint`). Add the ones a table needs.
- `deactivated_at` (`timestamptz`), plus `deactivated_by_id` (`bigint`) to keep who: rows switched off and on, written only by the deactivate and activate routes. `deleted_at`, `deleted_by_id` are refused: a delete removes the row.
- `primary_key` columns are `is_not_null: true`. Update, deactivate, activate, delete and update/delete imports need a one-column primary key.
- `is_update_disabled` / `is_delete_disabled`: Postgres refuses every update / delete (a log). Such a table is not under a route doing that; a never-deleted table has no `parent`.

| Rule | Written | Effect |
|---|---|---|
| `unique` | `{"column": ["code"], "where": null}` | 409 `already exists: <table>_<columns>_unique`. `where` (SQL) limits it to matching rows: above, one title per user among active tasks |
| `index` | `{"method": "btree", "on": "created_at desc", "where": null}` | `method`: `btree`, `gin`, `gist`, `hash`, `brin`. `on`: only what goes inside the index's brackets (`"lower(email), role"`, `"title gin_trgm_ops"`). `where`: `null` or a partial index's condition (`"status = 1"`) |
| `check` | `{"name": "task_status_known", "sql": "status in (1, 2)"}` | 400 `check failed: <name>` |
| `parent` | `{"column": "task_id", "table": "task"}` | Unknown key: 400 `no such parent row: <table>_<column>_parent`; rows are removed with their parent (never a trigger or a second delete). Needs a btree index starting with the column (`where` null), and the other table a one-column primary key of the same datatype |

Refused at the start: an existing column with another datatype, null rule or identity; a different primary key; a new `is_not_null` column without default on a table with rows; two identical unique rules or indexes; a `default`, `on` or `where` Postgres rejects; a unique rule, check or parent that existing rows break; a foreign key named like a parent (`<table>_<column>_parent`) not made by Electron.

## `sql`: what the keys cannot say
A name mapped to SQL for what no key expresses (exclusion rule, range, generated column, view). This forbids overlapping bookings of a room (`booking` itself is under `table`):

```json
{
  "extension": ["btree_gist"],
  "table": {},
  "extend": {},
  "sql": {
    "booking_no_overlap": "DO $$ BEGIN IF NOT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = 'booking_no_overlap') THEN ALTER TABLE booking ADD CONSTRAINT booking_no_overlap EXCLUDE USING gist (room_id WITH =, tstzrange(start_at, end_at) WITH &&) WHERE (status = 1); END IF; END $$"
  }
}
```

- Runs at every start, last, after tables, columns, checks, parents, unique rules and indexes: every entry in name order, in one transaction. So an entry may rely on anything the file makes (`ON CONFLICT (code) DO NOTHING` for seed rows).
- Must be safe to rerun: `CREATE OR REPLACE`, `IF NOT EXISTS`, `ON CONFLICT DO NOTHING`, or the `DO $$` form above.
- An entry Postgres refuses stops the start, named, in Postgres's words; then no entry is applied (tables and indexes are). `schema-plan` lists entries without trying them.
- Removing an entry does not undo it: drop it in another entry.
- Object routes neither read nor write a column the keys cannot describe (a range, a generated column): use a project route. Rules made here still guard every write: exclusion 409 `conflicts with another row: <name>`, a trigger's `RAISE` 400 with its words.
- A trigger only guards. Side effects of a write (a second row, a running sum) belong in a project route, in one statement.
