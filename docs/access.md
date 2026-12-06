# access
`access` is a key of every `api.json` entry: an object on Electron's routes that take table and columns from the caller (object routes, user reads, `GET /my/profile`, the two `users` updates), `null` on every other route. A table is reached only by the routes whose `access` writes it. Electron's entry of each has one (`electron core "GET /my/profile"`); written, it replaces Electron's whole (keep what is still wanted). A project's own route writes `"access": null` (anything else stops the start): its statement or code is the rule (`electron guide sql`).

```json
{
  "GET /private/object-read/{table}":   {"access": {"task": {"allowed_column": ["id", "title", "status"]}, "task_comment": {"blocked_column": []}, "users": {"allowed_column": ["id", "name"]}}},
  "GET /my/object-read/{table}":        {"access": {"task": {"blocked_column": [], "owner_column": ["created_by_id"]}}},
  "POST /my/object-create/{table}":     {"access": {"task": {"blocked_column": ["status"]}}},
  "PUT /my/object-update/{table}":      {"access": {"task": {"blocked_column": [], "owner_column": ["created_by_id"]}}},
  "PUT /my/object-deactivate/{table}":  {"access": {"task": {"blocked_column": [], "owner_column": ["created_by_id"]}}},
  "PUT /admin/object-activate/{table}": {"access": {"task": {"blocked_column": []}}},
  "DELETE /my/object-delete/{table}":   {"access": {"task": {"blocked_column": [], "owner_column": ["created_by_id"]}}},
  "GET /private/user-read":             {"access": {"users": {"allowed_column": ["id", "username", "name", "city"]}}},
  "PUT /my/profile-update":             {"access": {"users": {"allowed_column": ["name", "email", "mobile", "city"]}}}
}
```

| Key | Where | Meaning |
|---|---|---|
| `allowed_column` | Each table names exactly one of the two (`users`: the one the table below says) | The only columns answered or taken; a column added later is closed until listed |
| `blocked_column` | | Every column but these (`[]` for none); a column added later is open. Delete, deactivate, activate: `[]` |
| `owner_column` | Mandatory (1 or more) for each table under a `/my` read, group, export, update, deactivate, delete; refused elsewhere | `bigint` columns saying whose row it is (`["created_by_id", "assigned_to_id"]`). The row is the caller's when the column used (first, or `owner=`) holds their id |
| `buffer_rows` | Optional, under a create route | Allows `mode=buffer` (`electron guide write`); this many waiting rows are written at once (1 to 10000) |

A column not open is never answered, asked for, filtered, ordered, grouped or reached by a relation (400 `column '<column>' cannot be read`), and refused on a write (400 `'<column>' is not accepted`). Both keys or neither on a table stops the start. Rule of thumb:
- shared or public reads showing a few columns: `allowed_column` (safe as columns are added);
- own rows (`/my`) and admin: `blocked_column`.

`users` is written both ways:

| `users` under | Names | Meaning |
|---|---|---|
| `GET /public/user-read`, `GET /private/user-read` | `allowed_column` | What others see. Shipped: public off; private `id`, `username`, `name` |
| `GET /public/object-read/{table}`, `GET /private/object-read/{table}`, `GET /my/object-read/{table}` | `allowed_column` | What a `relation` shows of another user; not written: no relation reaches `users` |
| `PUT /my/profile-update`, `PUT /admin/user-update` | `allowed_column` | Columns taken. Shipped: `name`, `email`, `mobile`, plus `parent_id` for admin. Never `username`, `password`, `role`, `permissions`, `deactivated_at`, `deactivated_by_id`, `deactivated_reason` (own routes) or a column Electron fills (`id`, `created_at`, `created_by_id`, `updated_at`, `updated_by_id`, `password_changed_at`, `session_ended_at`, `last_active_at`) |
| `GET /my/profile`, `GET /admin/user-read`, `GET /admin/object-read/{table}` | `blocked_column` | Own row and admin reads: all but the blocked; `password` always blocked |

- A column added to `users` is seen and changed by nobody, the user included, until listed. List it under `PUT /my/profile-update` only if a user may set it themselves (a company, plan, level: no).
- Deactivated users are hidden from others, unless `deactivated_at` is in a user read's `allowed_column`: then all are answered, and the page filters `["deactivated_at", "is null"]` where it wants active ones (assignee list) and keeps them to show names on old work.
- `users` is never under an object write, group or export route; `log_api` never under an object write.
- Refused: an unknown key; a table or column missing from `schema.json`; a column listed twice; a table other than `users` under `GET /my/profile` or a `users` update. `users` is always written under `GET /private/user-read`, `GET /admin/user-read`, `GET /my/profile` and the two updates.
- What ships: Electron's table `test` under every `/admin` object route (so they can be tried); the `/public`, `/private` and `/my` object routes reach no table (`"access": {}`, answering 400 `table '<table>' cannot be read`) until the project writes theirs.
- `/public/object-...` routes ship off; switch one on (`{"is_active": true}` in `api.json`) only when anyone without login must reach a table, and write the table under it.
- No `/my/object-activate`: only an admin reactivates a row, as for a user.

| Tier | Who may call (`api.json`) | Which rows |
|---|---|---|
| `/public` | Anyone, no token | All |
| `/private` | Any logged-in user | All |
| `/my` | Any logged-in user | The caller's: owner column holds their id |
| `/admin` | A user whose `permissions` hold the route's id (`admin` holds all; `electron guide users`) | All |

- Role and permission are per route, so they hold for every table under it; never per table.
- Generic routes know three row scopes: everyone's, my own, all. A rule depending on another table (project member, same company, maker's manager) is a project route (`electron guide sql`):

```sql
-- sql/project_task.sql: the tasks of a project, for its members alone
SELECT t.id, t.title, t.status FROM task t
WHERE t.project_id = :project_id AND EXISTS (SELECT 1 FROM project_member m WHERE m.project_id = t.project_id AND m.user_id = :caller)
ORDER BY t.id DESC LIMIT 100
```

- Then keep that table out of generic routes that answer more (`GET /private/object-read/{table}` would show every project's tasks to every user); keep only `/my` and `/admin` entries, if any.
