# routes
Every route has exactly one entry with every key; Electron checks each request against it (active, token, role, permission, rate limit, cache, log) before the work runs. No route without an entry, no entry without its work.

| Need | Write |
|---|---|
| Electron has the route (login, users, object read/group/export/create/update/deactivate/activate/delete/import, messages, log) | Only the keys to change, in `api.json` |
| One statement does it (a project's statement is always fixed text) | A route in SQL (`electron guide sql`) |
| What SQL cannot: outside services, files on disk, a file answer, several steps with logic between them, work on a timer | Code (`electron guide code`) |

- SQL: the tasks of a project for its members (a join on `:caller`); close a task unless already closed (`electron_refuse`); totals per status for a dashboard.
- Code: send an email or call a payment service; import a file then write rows by what each line says; answer a generated PDF or a file from disk.

Electron's routes are already there (`electron core`), each naming its work and `input`. `electron core` prints all it holds; narrower: `electron core routes`, one line per route (`GET /my/profile 9 token code`: key, id, who calls (`public`, `token`, `role:2,3`, `permission`, `role:1+permission`), work (`sql`, `code`), `off` when switched off); `electron core users`, a table and each route's `access` naming it.

Writing `api.json` (flat, one level: route, then its keys in the table's order; both checked at start):
- A route of the project's own (SQL or code): all 14 keys, a value or `null`.
- One of Electron's: only the keys changed; a key written replaces Electron's (copying the whole entry freezes Electron's values and misses its fixes on upgrade). The whole entry of any route: `electron core "<route>"`.

```json
{
  "POST /public/object-create/{table}": {"is_active": false},
  "GET /private/object-read/{table}":   {"cache": {"ttl_sec": 60, "is_per_user": false}},
  "POST /signup":                       {"rate_limit": {"limit": 5, "window_sec": 60}}
}
```

| Group | Key | Value |
|---|---|---|
| Which route | `id` | Unique. Electron's are fixed; the project's 1000 to 32767 |
| | `is_active` | `false`: 404 `route is switched off` |
| Who may call | `is_token` | `true`: needs `Authorization: Bearer <access token>`. `false`: `role` and `user_check_mode` `null`, `is_permission` `false` |
| | `role` | `null` or the roles allowed (`[2, 3]`), never `[]` |
| | `is_permission` | `true`: the route's id must be in the user's `permissions` |
| | `user_check_mode` | `null` without token; `"token"` or `"postgres"` (table below) |
| How it is served | `rate_limit` | `null` or `{"limit": 60, "window_sec": 60}`, each 1 or more (`electron guide rate-limit`) |
| | `is_log` | `true`: each call is a `log_api` row (never a body or query string), seen on `/page/monitor` and `GET /my/api-usage` |
| | `cache` | `null` or, on a GET, `{"ttl_sec": 60, "is_per_user": false}` (`electron guide cache`) |
| Its work | `sql` | A file of `sql/` without `.sql`. `null` in code |
| | `code` | The function's registered name. `null` in SQL |
| | `is_one_row` | In SQL: `true` answers the first row (404 `not found` if none), `false` the list. `null` in code |
| | `input` | What a caller may send, and where (`electron guide inputs`); `{}` for none |
| What data it reaches | `access` | An object on Electron's routes that reach tables through it (`electron guide access`); `null` on every other route, a project's own always |

| `user_check_mode` | Reads | A deactivation, logout or changed password, role or permissions | Use |
|---|---|---|---|
| `"token"` | Nothing | Refused at once on the server that made it (401 `token ended: renew it`); elsewhere when the token ends | Most routes |
| `"postgres"` | The user row, every call | Refused at once everywhere: deactivated 403, a token older than the last password change or logout 401 | Required with `is_permission`; wherever it must hold at once |

- `sql`, `code`, `input`, `is_one_row` are the route's work: never written on a route of Electron's. A project route has exactly one of `sql` and `code`.
- Key: `METHOD /path` (GET, POST, PUT, DELETE). Path parts: lowercase letters, digits, `-`, `_`, or a value name in braces (`/task/{id}/close`).
- Refused paths: under `/page/` or `/static/`; one an Electron route could answer (`/my/object-read/task`; `/my/{thing}` could be `/my/profile`); two differing only in value names (`/task/{id}` and `/task/{task}`: write it one way).
