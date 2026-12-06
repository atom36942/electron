# security
| Risk | Do |
|---|---|
| `POST /my/object-create/{table}` takes rows from every logged-in user | List only tables any user may add to (own task, comment). Shared tables (catalog, settings) are created by `/admin/object-create` or a project route |
| A foreign column sent by a user (`project_id`, `assigned_to_id`) is not checked: `parent` only says the row exists | Block it on create and update and set it in a project route that checks, or accept it |
| An owner may change every column of their row the update route leaves open | Block on `PUT /my/object-update/{table}` what they must not move: a status others set, a price, other owner columns |
| `GET /private/object-read/{table}` answers every row to every logged-in user | For rows some may see (tenant, team) use `/my` or a project route, and leave the table out there |
| `GET /private/user-read` shows every active user; `POST /my/message-send` reaches anyone by id | Where users must not see or reach each other, switch them off with the other `/my/message-...` routes |
| A column added to `users` | List under `PUT /my/profile-update` only if users may set it themselves; never what decides access |
| `config_signup_role` | Only the ordinary role; staff roles come from an admin (`/admin/user-create`, `/admin/user-role-update`) |
| Ended tokens are refused on `token` routes at once only by the server that ended them, elsewhere at expiry (`electron guide users`) | `"user_check_mode": "postgres"` where it must hold at once everywhere (one read per call), or shorten `constant_access_token_expire_sec` |
| A project route decides its own rows | `:caller` in the `WHERE` of every statement on user data, and a `LIMIT` |
| `/public` routes, `static/`, `meta.json` are open to anyone | A `rate_limit` on each `/public` route; nothing private in files or `meta.json` |
| Behind any reverse proxy, even on the same host, every request looks local unless `config_is_behind_proxy=true`: rate limits count the proxy, and PgWeb (which connects to any address the host reaches) opens to callers | `config_is_behind_proxy=true` behind every proxy |
| `POST /signup` answers 409 `username already exists` for a taken name: who has an account can be learned, at its rate limit (by design) | Keep the `rate_limit` on `/signup`; `config_signup_role` `none` where accounts are private |
| `GET /my/message-inbox` shows each conversation partner's `name` | Nothing private in `users.name`, or switch the message routes off |
| Electron's table `test` is under its `/admin` object routes wherever the project does not write that route's `access` | In production write each `/admin` object route's `access` with only the project's tables |
| Electron caps no open connections and gives a body up to 330 seconds to arrive | Run behind a proxy that limits connections and slow requests |
