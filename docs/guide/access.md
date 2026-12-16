# access
`access` is a key of every `api.json` entry: an object on Electron's routes that take table and columns from the caller (object routes, user reads, `GET /my/profile`, the two `users` updates, `POST /signup`) and on their copies (below); left out on every other route. Electron's entry of each has one (`electron core "GET /my/profile"`); written, it replaces Electron's whole (keep what is still wanted). A project's own route leaves it out (written, it stops the start): its statement or code is the rule (`electron guide sql`).

| Routes | `{}`, as shipped: the default reach | A table written |
|---|---|---|
| `/public`, `/private`, `/my` object read, create, update, deactivate, activate, delete, import | No table (`{}`, 400 `table '<table>' cannot be read`) | The tables reached, each `{}` (every column) or a limit |
| `/public`, `/private`, `/my` object group and export | The tables of the same tier's object read, by its rule (owner too) | Its own rule on a table (the read's `where` still holds, ANDed with its own), or `null` to close one; a table written as the read writes it is refused |
| `PUT /admin/object-import-update/{table}` | The tables of `PUT /admin/object-update/{table}`, by its rule (its `null` closings too) | Its own rule on a table (`{}` opens every column where the update limits or closes it; the update's `where` still holds, ANDed with its own), or `null` to close one; a table written as the update writes it is refused |
| Other `/admin` object routes | Every table of the project's own and Electron's `test` the route can serve (deactivate and activate: those with `deactivated_at`; update and delete: one key column, not disabled; writes: not `is_system`; reads and exports: a primary key), every column; `log_api`, `job_run`, `log_change` (it holds whole earlier rows, so it would show what a route blocks), `message` (between two users) only where written (and never by a write: `is_system`); `users` only by the read's relation, showing the columns `GET /admin/user-read` shows | A limit on a table, or `null` to close it |

```json
{
  "GET /private/object-read/{table}":  {"access": {"task": {"allowed_column": ["id", "title", "status"]}, "task_comment": {}, "users": {"allowed_column": ["id", "name"]}}},
  "GET /my/object-read/{table}":       {"access": {"task": {}}},
  "POST /my/object-create/{table}":    {"access": {"task": {"blocked_column": ["status"]}}},
  "PUT /my/object-update/{table}":     {"access": {"task": {"allowed_column": ["title"]}}},
  "GET /public/object-read/{table}":   {"access": {"task": {"allowed_column": ["id", "title"], "where": [["status", "=", 2], ["deactivated_at", "is null"]]}}},
  "PUT /my/object-deactivate/{table}": {"access": {"task": {}}},
  "DELETE /my/object-delete/{table}":  {"access": {"task": {}}},
  "PUT /admin/object-update/{table}":  {"access": {"task": {"blocked_column": ["title"]}, "task_comment": null}},
  "GET /private/user-read":            {"access": {"users": {"allowed_column": ["id", "username", "name", "city"]}}},
  "PUT /my/profile-update":            {"access": {"users": {"allowed_column": ["name", "email", "mobile", "city"]}}}
}
```

| Key | Where | Meaning |
|---|---|---|
| `allowed_column` | At most one of the two on a table (`users`: `allowed_column` where the table below says) | The only columns answered or taken; a column added later is closed until listed. On a write never a column Electron fills (`id`, `created_at`, `created_by_id`, `updated_at`, `updated_by_id`: an update names its row by the key without it) nor `deactivated_at`, `deactivated_by_id` (their own routes): the start stops |
| `blocked_column` | | Every column but these; a column added later is open. Neither: every column (`{}`); `[]` written is refused. One list for every caller: rights that differ by owner are the project's own route (`electron guide sql`) |
| `owner_column` | Under a `/my` read, group, export, update, deactivate, activate, delete; refused elsewhere | Whose row it is (`["created_by_id", "assigned_to_id"]`): a `bigint` column, or a path through `parent` links (`schema.json`), up to 3 parents: `"assignment_id.course_id.teacher_id"` is the row's assignment's course's `teacher_id`. Each step but the last a parent column of the table reached, the last a `bigint` column there; checked at start, the step that fails named. Left out: `["created_by_id"]` where the table has it (written so, refused), else required. The row is the caller's when the owner used (first, or `owner=`, which takes a path as written) holds their id; a read, group or export with `owner=any` takes rows any of them gives the caller (so no column or path is named `any`). A plain owner column other than `created_by_id` is taken by /my create and update like any column (a task board assigning a task to another user): block it there to forbid that. Each parent column of an owner path, where a /my create, update or import-create takes it (the first step on the table, a later step on the table it is read from: assignment's `course_id` for `assignment_id.course_id.teacher_id`), needs a `parent_owner` with the rest of the path (`{"course_id": "teacher_id"}`), a `check_sql` on the route (it sees the sent row: `electron guide sql`), or a block, else the start stops: a caller could point a row at another's parent, or move a parent and the rows under it |
| `parent_owner` | Optional, under `POST /my/object-create/{table}`, `PUT /my/object-update/{table}`, `POST /my/object-import-create/{table}` | A sent parent column names a parent row the caller owns: `{"course_id": "teacher_id"}` (a path from the parent's table, as `owner_column` writes it). A sent `null` names none and passes. One row failing writes none: 404 `'course_id' names no row of 'course' that is yours` (as another's row). The column a parent column of the table, taken by the route; not with `buffer_rows` |
| `buffer_rows` | Optional, under a create route | Allows `mode=buffer` (`electron guide write`); this many waiting rows are written at once (1 to 10000) |
| `where` | Optional, under a read (users too), group, export, update, deactivate, activate, delete, import update or delete; refused on a create | Conditions every call holds, ANDed with the caller's `filter`, in its form (`electron guide read`): `[["status", "=", 2], ["ends_at", ">", "now"]]`. A row outside it is never answered, counted, brought by a relation or reached by a write (404 `row not found`, as another's). Any column of the table, a blocked one too (it filters, it is never answered); checked at start. An update or import update never takes a column its `where` filters on (the start stops: a write could move a row out of it); block it there. Under `GET /admin/user-read` it limits only what is read, not the other `/admin/user-*` routes |

- A column only its owner sees: block it on `/private`; the owner reads it through `/my`.
- Refused as saying nothing (`electron format` drops them): `"blocked_column": []`; `"where": []`; `owner_column` `["created_by_id"]`; a table `{}` under an `/admin` object route; `users` under `GET /admin/object-read/{table}` with the list `GET /admin/user-read` writes (its default); a group or export table as its read writes it; an import-update table as the update writes it; an entry key at Electron's own value, or `false`/`null` where Electron's entry has none.
- `is_system` tables and columns (`electron guide schema`): a write route's `access` allowing such a column, or naming such a table, stops the start.

A column not open is never answered, asked for, filtered, ordered, grouped or reached by a relation (400 `column '<column>' cannot be read`), and refused on a write (400 `'<column>' is not accepted`). Both keys on a table stop the start. Rule of thumb:
- shared or public reads showing a few columns: `allowed_column` (safe as columns are added);
- own rows (`/my`) and admin: `{}` or `blocked_column`.

`users` is written both ways:

| `users` under | Names | Meaning |
|---|---|---|
| `GET /public/user-read`, `GET /private/user-read` | `allowed_column` | What others see. Shipped off, both; public no column, private `id`, `created_at`, `username`, `name`, `role`, `permissions`, `last_active_at`, `deactivated_at` (any of them filtered, ordered, picked); on: `{"is_off": false}` |
| `GET /public/object-read/{table}`, `GET /private/object-read/{table}`, `GET /my/object-read/{table}` | `allowed_column` | What a `relation` shows of another user, in the read and in its tier's export (a username column of the file); not written: no relation reaches `users` |
| `PUT /my/profile-update`, `PUT /admin/user-update`, `POST /signup` | `allowed_column` | Columns taken (signup: beside `username`, `password`, `role`, in the same insert). Shipped: `name`, `email`, `mobile`, plus `parent_id` for admin; signup none (`{}`). Never `username`, `password`, `role`, `permissions`, `deactivated_at`, `deactivated_by_id`, `deactivated_reason` (own routes) or a column Electron fills (`id`, `created_at`, `created_by_id`, `updated_at`, `updated_by_id`, `password_changed_at`, `session`, `last_active_at`) |
| `GET /my/profile`, `GET /admin/user-read`, `GET /admin/object-read/{table}`, and copies of the two admin reads | Either | Own row and admin reads: the allowed, or all but the blocked; `password` and `session` never (a block list names both: `["password", "session"]`, as shipped; an allow list naming one stops the start). A copy for staff: `allowed_column`, so a column added later stays closed |

- A column added to `users` is seen and changed by nobody, the user included, until listed. List it under `PUT /my/profile-update` only if a user may set it themselves (a company, plan, level: no).
- Deactivated users are hidden from others, unless `deactivated_at` is in a user read's `allowed_column` (shipped so on `GET /private/user-read`, which ships off): then all are answered, and the page filters `["deactivated_at", "is null"]` where it wants active ones (assignee list) and keeps them to show names on old work.
- `users` is never under an object write, group or export route; `log_api` never under an object write.
- Refused: an unknown key; a table or column missing from `schema.json`; a column listed twice; a table other than `users` under `GET /my/profile`, a `users` update or `POST /signup`. `users` is always written under `GET /private/user-read`, `GET /admin/user-read`, `GET /my/profile` and the two updates.
- `/public/object-...` routes ship on, reaching no table: write a table under one only when anyone without login must reach it (`allowed_column` for what they see). `GET /public/user-read` and `GET /private/user-read` ship off.
- `PUT /my/object-activate/{table}` switches on only rows the caller switched off (`deactivated_by_id` the caller; a table without that column there stops the start); a row an admin switched off stays off.

| Tier | Who may call (`api.json`) | Which rows |
|---|---|---|
| `/public` | Anyone, no token | All |
| `/private` | Any logged-in user | All |
| `/my` | Any logged-in user | The caller's: owner column holds their id |
| `/admin` | A user whose `permissions` hold the route's id (`admin` holds all; `electron guide users`), or with `"role": [1]` the root user alone | All |

- Refused at start: `is_public` on a `/private`, `/my` or `/admin` path; an `/admin` route with neither `is_permission` nor `"role": [1]`.

- Role and permission are per route, so they hold for every table under it; never per table.
- Roles to tiers, a helpdesk for example: customers role 2 (`user.signup_role` `[2]`) on `/my` routes, their own tickets and comments; staff role 3 (made by an admin) on `/private` reads written `"role": [3]` (every ticket; a `/private` read without `role` is every user's); a staff lead role 3 with `permissions` naming the `/admin` routes it runs. A change only staff make is a project route with `"role": [3]` (`electron guide sql`).
- Generic routes know three row scopes: everyone's, my own (by a column or a parent's, `owner_column`), all. A rule depending on another table (project member, same company, maker's manager) is a project route (`electron guide sql`):

```sql
-- sql/project_task.sql: the tasks of a project, for its members alone
SELECT t.id, t.title, t.status FROM task t
WHERE t.project_id = :project_id AND EXISTS (SELECT 1 FROM project_member m WHERE m.project_id = t.project_id AND m.user_id = :caller)
ORDER BY t.id DESC LIMIT 100
```

- Then keep that table out of generic routes that answer more (`GET /private/object-read/{table}` would show every project's tasks to every user); keep only `/my` and `/admin` entries, if any.

## A copy: one of Electron's routes for other callers
Permissions are per route, and an `/admin` object route reaches every table. Staff reaching part of the tables take a copy: a route of the project's own whose `core` names one of Electron's object routes (read, group, export, create, update, deactivate, activate, delete, import, of any tier) or user reads (`GET /public/user-read`, `GET /private/user-read`, `GET /admin/user-read`). It does that route's work with its input; its own entry gives the path (same method and path values), the id, who may call, limits, `check_sql` and `access`. A stock clerk (role 3, made by an admin) reads and restocks products and lists colleagues (active staff, id and name only); a support agent (any role, holding the copy's permission) reads tickets with their maker's name and moves them along:

```json
{
  "GET /stock/object-read/{table}":     {"id": 1010, "role": [3], "user_check_mode": "postgres", "core": "GET /admin/object-read/{table}", "access": {"product": {}}},
  "PUT /stock/object-update/{table}":   {"id": 1011, "role": [3], "user_check_mode": "postgres", "core": "PUT /admin/object-update/{table}", "access": {"product": {"allowed_column": ["stock"]}}},
  "GET /stock/user-read":               {"id": 1014, "role": [3], "user_check_mode": "postgres", "core": "GET /admin/user-read", "access": {"users": {"allowed_column": ["id", "name"], "where": [["role", "=", 3], ["deactivated_at", "is null"]]}}},
  "GET /support/object-read/{table}":   {"id": 1012, "is_permission": true, "user_check_mode": "postgres", "core": "GET /admin/object-read/{table}", "access": {"ticket": {}, "users": {"allowed_column": ["id", "name"]}}},
  "PUT /support/object-update/{table}": {"id": 1013, "is_permission": true, "user_check_mode": "postgres", "core": "PUT /admin/object-update/{table}", "access": {"ticket": {"allowed_column": ["status", "assigned_to_id"]}}}
}
```

- `access` is required and reaches only the tables written: no default reach (an `/admin` copy reaches no other table, `{}` stops the start), nothing taken from a read (a copy of a group or export names its own), no `null`. Each table's rule is the copied route's kind: `owner_column` on a `/my` copy, `where`, `blocked_column`; `users` and `is_system` as there (a copy of a user read names `users`; of an `/admin` read it answers deactivated users too, so `where` `["deactivated_at", "is null"]` hides them; `users` reached by a `relation` only where written).
- Who may call: a copy of a `/private` or `/my` route needs a token; of an `/admin` route `is_permission` (the copy's own id, given by an admin: `electron guide users`) or `role`, and always `"user_check_mode": "postgres"` (a role or permission taken away stops at once, on every server). The copied route stays as it is: the clerk calling `GET /admin/object-read/product` gets 403.
- A copy's write answers the key and the columns the copy takes, nothing more (`electron guide write`). `GET /openapi.json` shows `x-core`.
