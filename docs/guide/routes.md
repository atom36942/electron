# routes
Every route has exactly one entry; Electron checks each request against it (active, token, role, permission, rate limit, cache, log) before the work runs. No route without an entry, no entry without its work.

| Need | Write |
|---|---|
| Electron has the route (login, users, object read/group/export/create/update/deactivate/activate/delete/import, messages, log) | Only the keys to change, in `api.json` |
| One of Electron's object routes or user reads, for other callers on other tables (staff reaching part of the tables, listing colleagues) | A copy: a route of the project's own with `core` (`electron guide access`) |
| One statement does it (a project's statement is always fixed text) | A route in SQL (`electron guide sql`) |
| What SQL cannot: outside services, files on disk, a file answer, several steps with logic between them, work on a timer | Code (`electron guide code`) |

- SQL: the tasks of a project for its members (a join on `:caller`); close a task unless already closed (`electron_refuse`); totals per status for a dashboard.
- Code: send an email or call a payment service; import a file then write rows by what each line says; answer a generated PDF or a file from disk.

Electron's routes are already there (`electron core`), each naming its work and `input`. `electron core` prints all it holds; narrower: `electron core routes`, one line per route (`GET /my/profile 9 token code`: key, id, who calls (`public`, `token`, `role:2,3`, `permission`, `role:1+permission`), work (`sql`, `code`), `off` when switched off); `electron core "<route>"`, its entry and, for one in SQL, its statement; `electron core users`, a table and each route's `access` naming it.

Writing `api.json` (flat, one level: route, then its keys in the table's order; both checked at start):
- A route of the project's own (SQL or code): only keys that say something. A key left out means nothing (`false`, none); written as `null`, `false`, `[]` or `{}` it stops the start, named (`electron format` leaves them out). The least entry: `{"id": 1000, "is_public": true, "sql": "health_check"}`.
- One of Electron's: only the keys changed; a key written replaces Electron's value, `false` and `null` too (`{"is_off": false}` switches on a route Electron ships off; `false` or `null` where Electron's entry has no such key says nothing and is refused). Copying the whole entry freezes Electron's values and misses its fixes on upgrade. The whole entry of any route: `electron core "<route>"`.

```json
{
  "GET /private/object-read/{table}": {"cache": {"ttl_sec": 60, "is_per_user": false}},
  "POST /signup":                     {"rate_limit": {"limit": 3, "window_sec": 60}}
}
```

Every key, and what leaving it out means:

| Group | Key | Value | Left out |
|---|---|---|---|
| Which route | `id` | Unique. Electron's are fixed; the project's 1000 to 32767 | (required) |
| | `is_off` | `true`: 404 `route is switched off` | served |
| Who may call | `is_public` | `true`: anyone, no token; then `role`, `is_permission`, `user_check_mode` are left out; refused on a `/private`, `/my`, `/admin` path | a token is needed: `Authorization: Bearer <access token>` |
| | `role` | The roles allowed: `[2, 3]` | any role |
| | `is_permission` | `true`: the route's id must be in the user's `permissions`; an `/admin` route has it or `"role": [1]` | no permission asked |
| | `user_check_mode` | `"postgres"` (table below); left out: `"token"` (`"token"` written is refused) | (`is_public` only) |
| How it is served | `rate_limit` | `{"limit": 60, "window_sec": 60}`, each 1 or more; `"mode": "redis"` to count in Redis (`electron guide rate-limit`) | no limit |
| | `is_unlogged` | `true`: no `log_api` row | each call is a `log_api` row (never a body or query string), seen on `/page/monitor` and `GET /my/api-usage` |
| | `cache` | On a GET, `{"ttl_sec": 60, "is_per_user": false}`; `"mode": "redis"` to keep in Redis (`electron guide cache`) | not kept |
| | `body_mb` | A project's own POST or PUT route with a JSON body: its body cap in MB, 3 to 50 (2 or less says nothing; a file route's cap is `limit.route_file_mb_max`); refused on Electron's routes | 2 MB, then 413 |
| Its work | `sql` | A file of `sql/` without `.sql` | (one of `sql`, `code`) |
| | `code` | The function's registered name | (one of `sql`, `code`) |
| | `is_one_row` | In SQL: `true` answers the first row (404 `not found` if none) | in SQL, the list |
| | `input` | What a caller may send, and where (`electron guide inputs`) | nothing may be sent |
| | `check_sql` | On one of Electron's routes or a copy: a file of `sql/` without `.sql`, run after Electron's own refusals, before the route's work (a create, update or import: on each row, its values by name); it answers one boolean, `false` 403 `not allowed` (`electron guide sql`); refused on the project's own routes | no check |
| | `core` | A project's own route doing the work of one of Electron's object routes or user reads, named by its key (`"GET /admin/object-read/{table}"`): its work and input, with this entry's path, id, `access`, who may call, limits and `check_sql`. Same method, the path's values that route's in its order; no `sql`, `code`, `input`, `is_one_row`, `body_mb`. A copy of a `/private` or `/my` route needs a token, of an `/admin` one `is_permission` or `role` (`electron guide access`) | not a copy |
| What data it reaches | `access` | Only on Electron's routes that reach tables through it and on copies, there required: the tables; `{}` is that route's default reach, which differs by route (`electron guide access`, its first table); a copy's reaches no table, so it names them | (every other route) |

| `user_check_mode` | Reads | A deactivation, logout or changed password, role or permissions | Use |
|---|---|---|---|
| `"token"` | Nothing | Refused at once on the server that made it (401 `token ended: renew it`); elsewhere when the token ends | Most routes |
| `"postgres"` | The user row, every call (beside the read on Electron's uncached reads the token allows: no wait added) | Refused at once everywhere: deactivated 403, a token older than the last password change or logout 401 | Required with `is_permission`; wherever it must hold at once |

- `sql`, `code`, `input`, `is_one_row` are the route's work: never written on a route of Electron's or a copy. `check_sql` is written only there: a project's own route checks in its own statement or code. A project route has exactly one of `sql` and `code` (a copy neither); `is_one_row` only with `sql`.
- Key: `METHOD /path` (GET, POST, PUT, DELETE). Path parts: lowercase letters, digits, `-`, `_`, or a value name in braces (`/task/{id}/close`).
- Refused paths: under `/page/` or `/static/`; one an Electron route could answer (`/my/object-read/task`; `/my/{thing}` could be `/my/profile`); two differing only in value names (`/task/{id}` and `/task/{task}`: write it one way).

Electron's routes beside the object and user routes (`electron core routes` lists all):

| Route | Answers |
|---|---|
| `GET /` | The page `server.root_page` names (default: the API page), or `ok` when it is `null` |
| `GET /health` | 200 `ok`; 503 while Postgres (or Redis, when a route uses it) cannot be reached, or Redis is full. Answered from one check a second, never waiting on a database: it describes the state at most 3 seconds ago. Takes any query string (a probe's), unlogged |
| `GET /info` | What a page reads first (`electron guide settings`) |
| `GET /openapi.json` | Every route with its inputs (OpenAPI 3); each entry's keys as `x-<key>` (`x-id`, `x-is-off`, `x-role`, `x-core`, ...), the tables reached as `x-tables` |
| `GET /page/{name}`, `GET /static/{*path}` | Pages and files (`electron guide static`) |
| `GET /my/api-usage` | The caller's calls by route over `day` days (`log_api`) |
| `GET /admin/monitor` | The server and database state behind `/page/monitor` (root only: `electron guide users`) |
| `POST /admin/query-read`, `POST /admin/query-export` | `{"query": "SELECT ..."}`: any SQL in a read-only transaction, as JSON rows or a CSV file (root only: `electron guide users`; `electron guide security`) |
| `POST /admin/job-run`, `GET /admin/job-read` | A job run now; each job's schedule and last runs (root only: `electron guide users`; `electron guide settings`) |
