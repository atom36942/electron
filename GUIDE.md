# Building a project on Electron

Read by the agent that builds a project. It is packed in the program, so it is true of the version installed: `electron guide` prints it. `electron core` prints Electron's own tables, routes and access rules, which this guide refers to and does not repeat.

## What a project is
A folder of files and no code. Electron (the program `electron`) is installed apart from it and is never copied into it.

| File | What it holds | Empty |
|---|---|---|
| `.env` | The eight settings, and the constants it tunes | never |
| `schema.json` | The project's tables and what it adds to Electron's tables: everything here becomes SQL | `{"extension": [], "table": {}, "extend": {}, "sql": {}}` |
| `meta.json` | Everything else: the words for the codes its columns hold (`label`) and any key of its own; `GET /info` sends it whole | `{"label": {}}` |
| `api.json` | A route of Electron's it changes; a route of its own | `{}` |
| `access.json` | Which tables each route reaches, and which columns | `{}` |
| `sql/` | One file per route of its own | no folder |
| `static/` | Its pages and every other static file | no folder |
| `AGENTS.md` | "Run `electron guide` and follow it", then the project's own notes | |

## Rules
- Postgres first: the data, its types, rules, filters and sums are Postgres's. A project has no other store and no other server.
- Use what Electron gives before writing anything: login, users, the object routes (read, group, export, create, update, delete, import of any table), messages, the log. A route of the project's own is written only when no route of Electron's does the job.
- One way to do each thing. Every key of every file is written, even when empty (`null`, `false`, `[]`, `{}`); an unknown or missing key stops the start.
- A project never changes what Electron holds: its tables' columns, its guards, a route's work, a route's id. What is needed and not there is asked of Electron and comes with a version. Do not work around it.
- Anything wrong in any file stops the start with a message that names it. Run `electron schema-plan` before a start: it shows what the start would change in the database and changes nothing.
- A change to any file is seen at the next start.
- Names (tables, columns, pages) are lowercase letters, digits and `_`, starting with a letter.
- Users are never deleted, only deactivated. `users` and `log_api` are never written through an object route: `users` has its own routes.
- Never start a project against a real database to try something: use a throwaway local one.

## Settings (`.env`)
One `key=value` per line, no quotes. The eight `config_*` keys are all mandatory; the `constant_*` keys below are optional. With no `.env` file the same keys are read from the process environment (how a host passes them). A key written twice, and a key that is neither, stops the start.

| Key | Value |
|---|---|
| `config_postgres_url` | `postgres://user:password@host:5432/database`; `?sslmode=require` for a database in the cloud |
| `config_token_secret_key` | 32 or more characters; signs the login tokens |
| `config_root_user_password` | 8 or more characters; the password of the user `admin` (id 1, role 1) |
| `config_is_read_only` | `false`; `true` only on a read replica |
| `config_signup_role` | The roles anyone may sign up as (`2`, or `2,3`); `none`. Never 1 |
| `config_is_behind_proxy` | `true` behind a proxy (Azure, nginx), else `false` |
| `config_cors_origin` | `none`, `*`, or a list of origins whose pages may call from a browser |
| `config_root_page` | What `/` shows: `none`, `api`, `pgweb`, `monitor`, or a page of the project |

The port is 3000, or the environment variable `PORT`.

A constant of Electron that a deployer may tune is an optional line. Not written, its default holds. Written, it is a whole number within its range, else the start stops and names it. Write one only when the project needs another value.

| Key | Default | Range | What |
|---|---|---|---|
| `constant_log_retention_day` | 30 | 1 to 3650 | Days a row of `log_api` is kept |
| `constant_access_token_expire_sec` | 3600 | 300 to 86400 | Seconds an access token lasts |
| `constant_refresh_token_expire_sec` | 2592000 | 86400 to 31536000 | Seconds a refresh token lasts |
| `constant_read_limit_default` | 100 | 1 to 10000 | Rows a read answers when it names no `limit`; never above the next |
| `constant_read_limit_max` | 1000 | 1 to 10000 | The most rows a read's `limit` may ask for |
| `constant_export_row_max` | 1000000 | 1 to 10000000 | The most rows of one exported file |
| `constant_object_buffer_flush_sec` | 5 | 1 to 60 | Seconds between two writes of the rows created with `mode=buffer` |
| `constant_static_mb_max` | 64 | 1 to 512 | MB the files of `static/` may hold together |
| `constant_postgres_pool_size_max` | 32 | 32 to 512 | Connections of the pool; more only serve transactions, exports and slow reads |

Every other value of Electron is fixed. The start prints a line for each constant that is not its default.

## Tables (`schema.json`)
At every start the database is made to match the file: what is missing is added, and no table or column is ever removed.

```json
{
  "extension": [],
  "table": {
    "task": {
      "column": [
        {"name": "id", "datatype": "bigint", "is_not_null": true, "default": null, "identity": "always", "old_name": null},
        {"name": "created_at", "datatype": "timestamptz", "is_not_null": true, "default": "now()", "identity": null, "old_name": null},
        {"name": "created_by_id", "datatype": "bigint", "is_not_null": false, "default": null, "identity": null, "old_name": null},
        {"name": "status", "datatype": "smallint", "is_not_null": true, "default": "1", "identity": null, "old_name": null},
        {"name": "title", "datatype": "text", "is_not_null": true, "default": null, "identity": null, "old_name": null}
      ],
      "primary_key": ["id"],
      "unique": [],
      "index": [{"method": "btree", "on": "created_by_id, id"}],
      "check": [{"name": "task_status_known", "sql": "status in (1, 2)"}],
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
      "index": [{"method": "btree", "on": "task_id, id"}],
      "check": [],
      "parent": [{"column": "task_id", "table": "task"}],
      "is_update_disabled": false,
      "is_delete_disabled": false
    }
  },
  "extend": {
    "users": {
      "column": [{"name": "city", "datatype": "text", "is_not_null": false, "default": null, "identity": null, "old_name": null}],
      "unique": [], "index": [], "check": []
    }
  },
  "sql": {}
}
```

- `table`: the project's own tables, each whole. A table of Electron's written here stops the start.
- `extend`: what is added to a table of Electron's (`users`, `message`, `log_api`, `test`): columns, unique rules, indexes, checks, each a list of only what is added.
- `parent`: the rows belong to a row of another table (a comment to its task): the column holds that row's key, a key no row has is refused (400 `no such parent row`), and the rows are removed with the row they belong to. Never write a trigger or a second call to delete children. The column needs a btree index that starts with it, and the other table a one-column primary key of the same datatype.
- `extension`: Postgres extensions the project's own indexes need (`pg_trgm` for a fast "contains" search). Electron needs none. On a hosted database an admin may have to allow one first.
- `sql`: name → a statement run at every start, inside the same transaction, so it must be safe to run again. For what the keys above cannot say.
- Datatypes: `text`, `smallint`, `integer`, `bigint`, `numeric`, `double precision`, `boolean`, `date`, `timestamptz`, `jsonb`, `uuid`, `text[]`, `integer[]`, `bigint[]`.
- Index `method`: `btree`, `gin`, `gist`, `hash`, `brin`; `on` is what SQL writes inside the brackets (`"created_at desc"`).
- `default` is SQL text (`"now()"`, `"1"`) or `null`. `identity` is `"always"`, `"by_default"` or `null`. `old_name` renames a column: write the previous name once.
- Columns no caller ever sends, filled by the database or Electron when the table has them: `id`, `created_at`, `created_by_id`, `updated_at`, `updated_by_id`. Give a table the ones it needs, written as in the example (`updated_at` and `updated_by_id` are a nullable `timestamptz` and `bigint`).
- `deleted_at` and `deleted_by_id` are refused: a delete removes the row.
- A table written through the update or delete routes needs a one-column primary key.
- Refused at the start: a column that exists with another datatype or null rule, and a new `is_not_null` column without a default on a table that has rows.

## Everything else (`meta.json`)
What is not a table (`schema.json`), a route (`api.json`) or who reaches what (`access.json`) is a key of this file, so a project never needs one more file. `GET /info` sends the whole file as `meta`, so a page reads anything written here with no route of the project's own.

```json
{
  "label": {
    "task": {"status": {"1": "To do", "2": "Done"}},
    "users": {"role": {"2": "Member"}}
  },
  "country": ["India", "Japan"],
  "limit": {"title": 100}
}
```

- `label` is Electron's key, always written (`{}` for none): the word for each code a column holds, by table and column. A code is stored as a number (`smallint`), never as its word, and no page writes the words itself. The column must be there and hold whole numbers (`smallint`, `integer`, `bigint`); it may be a column of Electron's (`users.role`), and a code Electron already names (`users.role` 1 is `Admin`) keeps its word.
- Every other key is the project's own, any JSON: a list for a dropdown, a limit, a switch. To give a page something new, add a key here. Electron does not read it. The file is 1 MB at most.
- `GET /info` answers, to anyone, `version`, `signup_role`, `permission` and `meta`: the file as written, its labels laid on Electron's. A page reads `message.meta.label.task.status` and `message.meta.country`. Nothing secret goes in the file.
- An empty project writes `{"label": {}}`. Nothing here changes the database.

## Who reaches what (`access.json`)
A table is reached only by the routes it is written under. A route written here takes the place of Electron's entry for that route, whole (`electron core` shows Electron's; keep the parts still wanted).

```json
{
  "GET /private/object-read/{table}": {"task": {"blocked_column": []}},
  "GET /my/object-read/{table}":      {"task": {"blocked_column": [], "owner_column": ["created_by_id"]}},
  "POST /my/object-create/{table}":   {"task": {"blocked_column": ["status"]}},
  "PUT /my/object-update/{table}":    {"task": {"blocked_column": [], "owner_column": ["created_by_id"]}},
  "DELETE /my/object-delete/{table}": {"task": {"blocked_column": [], "owner_column": ["created_by_id"]}},
  "GET /private/user-read":           {"users": {"allowed_column": ["id", "username", "name", "city"]}}
}
```

- `blocked_column`: never answered on a read, refused when sent on a write. Always written, `[]` for none (a delete takes none).
- `owner_column`: on a `/my` read, group, export, update or delete, the bigint columns that hold whose row it is. Mandatory there, refused elsewhere.
- `users` under a `/public` or `/private` read names `allowed_column` instead: only those are answered, so a column added to `users` is shown to nobody until it is written there. `password` is never readable.
- Deactivated users are not answered there, unless `deactivated_at` is among the `allowed_column`: then every user is answered, and the page leaves the deactivated out with `["deactivated_at", "is null"]` where it wants only the active (a list to pick an assignee from) and keeps them where it shows a name on old work.
- The `/public/object-...` routes are switched off as Electron ships them. Switch one on in `api.json` (`{"is_active": true}`) only when anyone without a login must reach a table, and write that table under it here.
- The four tiers: `/public` (no token), `/private` (any logged-in user), `/my` (the caller's own rows), `/admin` (a user whose `permissions` hold the route's id; `admin` holds them all).

## Routes (`api.json`)
Every route of Electron's is there already (`electron core`). Write one only to change it, with only the keys that change:

```json
{
  "POST /public/object-create/{table}": {"is_active": false},
  "GET /private/object-read/{table}": {"cache": {"ttl_sec": 60, "is_per_user": false}},
  "POST /signup": {"rate_limit": {"limit": 5, "window_sec": 60}}
}
```

| Key | Value |
|---|---|
| `id` | The route's number. Electron's cannot be changed; the project's own are 1000 or more |
| `is_active` | `false`: the route answers 404 |
| `is_token` | `true`: needs `Authorization: Bearer <access token>` |
| `role` | `null`, or the roles that may call it (`[2, 3]`) |
| `is_permission` | `true`: the route's id must be in the user's `permissions` |
| `user_check_mode` | `null` without a token; `"token"` (no read; a change reaches the user at their next token); `"postgres"` (the user's row is read on every call; needed with `is_permission`) |
| `rate_limit` | `null`, or `{"limit": 60, "window_sec": 60}` per caller |
| `is_log` | `true`: each call is one row of `log_api` |
| `cache` | `null`, or `{"ttl_sec": 60, "is_per_user": false}` on a GET; it ends only by its time. `is_per_user` is `true` on a `/my` route |

A route of the project's own is one more entry with every key above and three more, and one statement in `sql/`:

```json
{
  "GET /task/summary": {
    "id": 1000, "is_active": true, "is_token": true, "role": [2], "is_permission": false, "user_check_mode": "token",
    "rate_limit": {"limit": 60, "window_sec": 60}, "is_log": true, "cache": null,
    "sql": "task_summary", "input": {"status": "smallint"}, "is_one_row": false
  }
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

- `sql`: the file's name without `.sql`. `input`: each value a caller may send and its datatype (`{}` for none). `is_one_row`: `true` answers the first row (404 when none), `false` the list.
- In the statement `:name` is a value of `input` (null when not sent), `:caller` the caller's id, `:role` their role. A route that uses either needs `is_token: true`, and `is_per_user: true` if it is cached; the start stops otherwise.
- GET and DELETE read the values from the query string, POST and PUT from a JSON body. A key not in `input` is refused.
- The path has no `{name}` part, is not under `/page/` or `/static/`, and is not one a route of Electron's answers (`/my/object-read/task` is Electron's `/my/object-read/{table}`).
- `access.json` does not apply to it: the statement itself decides what a caller may see (`WHERE created_by_id = :caller`) and bounds its rows (`LIMIT`).
- It is prepared at the start, so a statement Postgres does not take stops the start. What Postgres refuses when it runs (a rule of a table, a `RAISE`) is answered 400 with its words.
- Not there: a file upload, a path value, a job on a timer, a call to another service. Ask Electron.

## Static files and pages (`static/`)
- To add a static file, put it in `static/`: it is sent at `/static/<its path>` to anyone, with no login, so nothing private goes there. `static/logo.png` is `/static/logo.png`; `static/data/city.csv` is `/static/data/city.csv`.
- Kinds served: `html`, `css`, `js`, `mjs`, `json`, `map`, `txt`, `csv`, `svg`, `png`, `jpg`, `jpeg`, `gif`, `webp`, `ico`, `woff2`, `woff`, `ttf`. Another kind stops the start.
- A page is a static file with a short address: `/page/<name>` is `static/<name>.html`, or the `index.html` of a folder `static/<name>/` (the folder's name is the page's). Use the folder form when a page has its own scripts and styles.
- A page links its own files by their `/static/` address, never by a relative link: `<script src="/static/task/app.js"></script>`.
- A page loads code, styles, fonts and images only from the server itself (Electron sends every page a `content-security-policy`): put a library's file in `static/`, a link to a CDN is blocked by the browser. Its calls (`fetch`) may go to any address.
- `config_root_page=<name>` shows it at `/`.
- A page calls the routes on its own address. It keeps the access and refresh tokens, sends the access token as `Authorization: Bearer ...`, and on a 401 renews with `POST /token-refresh`.
- A page reads from `GET /info` the version, the signup roles, the permissions (`permission`: the id of every route that asks for one, with the route) and `meta`: the words for codes (`meta.label`) and the project's own keys.
- What an admin does to a user is one route a job, each with its own permission: `/admin/user-update` (profile), `/admin/user-username-update`, `/admin/user-password-update`, `/admin/user-permission-update` (the whole list of route ids), `/admin/user-role-update`, `/admin/user-deactivate` (with a `reason`), `/admin/user-activate`. A role is which set of users someone belongs to and rarely moves; permissions are what they may do inside it. A user's own are apart the same way: `/my/profile-update`, `/my/username-update`, `/my/password-update`. A project that hands out the logins itself switches `/my/username-update` off in `api.json`.
- A page serves one role and sends it itself at signup and login; the user never types a role.
- Files are read once at the start and kept in memory: at most 5 MB a file, 64 MB and 2000 files together, folders 8 deep. A name Electron has (`api`, `pgweb`, `monitor`) stops the start.

## Calling the routes
- Every answer is `{"status": 1, "message": ...}` when it worked and `{"status": 0, "message": "<why>"}` when not, with the HTTP code (400 a bad request, 401 no valid token, 403 not allowed, 404 not found, 409 already exists, 429 too many calls).
- `POST /signup` and `POST /login` take `username`, `password`, `role` and answer an access token (1 hour) and a refresh token (30 days).
- A read of a table takes `column`, `filter`, `order`, `limit`, `after` in its query string, and answers `{"rows": [...], "after": "..."}`; send `after` back for the next page. `relation` brings rows or counts of another table into each row.

```
GET /my/object-read/task?column=id,title,status&filter=[["status","in",[1,2]],["title","ilike","%pay%"]]&order=id desc&limit=50
```

- A create or update body is one row (`{"title": "Pay"}`; an update also names `id`) or up to 100 (`{"obj_list": [{...}, {...}]}`), all or none.
- `GET /<tier>/object-group/<table>?group=status` counts the rows by a column's values (a dashboard, a filter's choices); `group` takes up to 3 columns. A list column is counted by the values its lists hold: `group=tags` answers every tag in use with how many times.
- A board with one column a status is one read a status, all sent together (`filter=[["status","=",1]]`, each with its own `after`).
- `/page/api` lists every route, the project's too, with what each takes and a runner to try it. Read it before writing a call.

## Upgrading
Install the newer version and start again. The project's files do not change. Run `electron schema-plan` first, then read `electron guide` again: it is the new version's.
