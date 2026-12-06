# postgres

## Schema (`src/postgres/schema.rs`, `src/postgres/apply.rs`)
What a project writes: `electron guide schema`. The schema as Electron reads it after laying the project's on its own:
| Level | Keys |
|---|---|
| Top | `control`, `table`, `sql` |
| `control` | `extension`, `is_updated_at_set`, `is_truncate_disabled`, `is_root_user_set` |
| Table | `column`, `primary_key`, `unique`, `index`, `check`, `parent`, `is_update_disabled`, `is_delete_disabled` |
| Column | `name`, `datatype`, `is_not_null`, `default`, `identity`, `old_name` |

- Every key becomes SQL; who may reach what and error texts belong to routes. Electron adds nothing by itself: a table has exactly its written columns. Lists: `POSTGRES_DATATYPE`, `POSTGRES_INDEX_METHOD`, `POSTGRES_COLUMN_FORBIDDEN`.
- `on` and `where` go between brackets Electron writes (`(<on>) WHERE (<where>)`): one that closes a bracket it did not open, or leaves one open, stops startup when read (`schema::brackets_close`; brackets in texts or quoted names not counted). The rest is asked of Postgres on an empty trial table, before anything is applied.
- Index and unique-rule names are made from table, columns and condition (`users_email_btree`, `users_username_role_unique`, `slot_resource_id_where_status_1_unique`), so a changed condition is a new index: old removed, new built. A check's `name` is its constraint name.
- `parent`: a foreign key `ON DELETE CASCADE`, the one kind Electron writes, known by its comment (`electron: parent <table>`). Startup checks: column and table exist, the table has a one-column primary key of the column's datatype, the table is not `is_delete_disabled`, and a btree index, unique rule or primary key starts with the column. Existing rows naming a missing parent stop the start. Electron's tables have none.
- Guards are triggers `electron_*`: `is_updated_at_set` sets `updated_at` on update where the column exists; `is_truncate_disabled` refuses `TRUNCATE`; `is_update_disabled`/`is_delete_disabled` refuse every update/delete.
- `electron_refuse(code integer, message text)` (`response::refuse_function`) is the one non-guard function, written again at every applying start beside the guards' two functions (it shares its name with the guards' `electron_refuse()` trigger function).
- `is_root_user_set` (`function/users.rs`): at every start the root user exists (`ROOT_USER_ID`, `ROOT_USER_USERNAME`, `ROOT_USER_ROLE`), its password is `config_root_user_password` as an Argon2 hash (`.env` always wins), and its `permissions` are the ids of every `is_permission` route at that start. Otherwise a user like any other. Needs `users` with `id`, `username`, `password`, `role`, `permissions`. `false`: Electron never writes `users`. Skipped read-only. Two servers starting at once on a new database both start (the second finds the root user there).

| What | Rule |
|---|---|
| Added when missing | Extension, table, column, primary key, unique rule, index, check, parent, guard |
| Changed | A column renamed by `old_name`; a differing default set again; a check whose `sql` changed replaced |
| Removed | An index, unique rule, check or parent Electron made that the file no longer lists; a guard switched off |
| Never touched | Tables, columns, indexes and checks Electron did not make (known by comment `electron`, and `electron: <sql>` on a check) |
| Refused, startup stops | `electron guide schema`. A trial-table refusal is answered with Postgres's code and words |

- Three steps (`apply::apply_locked`): 1, tables, columns, checks, parents, guards in one transaction; 2, unique rules and indexes one by one `CONCURRENTLY` (a failed build stops startup and is rebuilt next start); 3, every `sql` entry in name order in one transaction, last so entries can rely on step 2 (`ON CONFLICT` on a unique rule failed at a first start when run earlier). A refused entry stops startup with Postgres's code and words (`'sql' entry 'seed' is refused by Postgres: ERROR 42P01: ...`); steps 1 and 2 stay.
- Postgres's words about the schema are printed whole (`postgres::described`: code, words, detail, hint, rule, table, column).
- Two starting servers apply one after the other (an advisory lock, retried, never awaited inside a query).
- Read-only: applies nothing; a missing or differing table or column stops startup, and so does a database without `electron_refuse(integer, text)` (`function 'electron_refuse(integer, text)' is not in the database`).
- Shipped tables (root `schema.json`): `users` (19 columns; unique `username` + `role`; never deleted), `log_api` (never updated), `message`, `test`.

## Postgres connections (`src/postgres/mod.rs`)
One pool of `POSTGRES_POOL_SIZE_MAX` connections, used two ways (and `POSTGRES_HEALTH_POOL_SIZE` more of its own for `GET /health`):
- **Shared** (`postgres::Shared`): a standalone statement (a read, one write, a login) is pipelined on a connection other requests use too, so a request never waits for a free connection. Measured 48 ms from the database: 20 unshared connections capped at 400 requests/s; shared, 200 callers got 3,400. Beside the database it costs about nothing.
- **Alone** (`Pool::get`): transactions (import, monitor, query routes), copies (export), group reads, log writes, the schema.
- Sharing's price is waiting behind earlier statements; three rules keep it small, each measured:
  - Lanes (`Lane`): `POSTGRES_SHARED_KEYED_MAX` for key lookups (user check, login, profile), `POSTGRES_SHARED_WRITE_MAX` for row writes (each waits for its commit; a lookup behind one waited too), `POSTGRES_SHARED_READ_MAX` for table reads.
  - A read earns its place (`Shared::read`): reads are timed by text; a new one, or one usually slower than `POSTGRES_SHARED_READ_TIMES` x a keyed statement plus `POSTGRES_SHARED_READ_MICROS`, runs alone, and returns to sharing when quick (an index added). With 40 slow reads running, quick reads kept 3,000/s at 0.3 ms (before: 16/s, 2.5 s).
  - Each request takes its lane's connection with fewest statements in flight, skipping one silent for `POSTGRES_SHARED_SILENT_TIMES` the usual time.
- A new route: key lookup `shared.get(Lane::Keyed)`; row write `shared.get(Lane::Write)`; caller-shaped read `shared.read(sql)`; transaction, copy or cancel `pool.get()`. Never `SET` or cancel on a shared connection.
- Warm and alive: `POSTGRES_POOL_WARM` shared connections open before the first request, `POSTGRES_POOL_WARM_ALONE` more rest for work alone; the pool hands out the last used; resting connections are probed (`POSTGRES_KEEPALIVE_*`) and closed when unacknowledged (`POSTGRES_UNANSWERED_TIMEOUT_SEC`); a dead one is replaced when next looked at, and a read whose connection died is retried once elsewhere. Every connection is UTC with the statement, lock and idle limits.
- Trips once warm: every route one (two the first time a statement is used on a connection: prepare, then kept), monitor one, export two, import eight; an `/admin` route adds one for its user check.
- One trip per call wherever possible: statements prepared once per connection and kept (`postgres::kept`, at most `POSTGRES_STATEMENT_KEPT_MAX`), a new statement asked in the same trip that prepares it (`postgres::rows`: value types said up front), writes answer with `RETURNING`, checks ride inside the statement.
