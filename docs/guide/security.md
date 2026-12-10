# security
| Risk | Do |
|---|---|
| `POST /my/object-create/{table}` takes rows from every logged-in user | List only tables any user may add to (own task, comment). Shared tables (catalog, settings) are created by `/admin/object-create` or a project route |
| A foreign column sent by a user (`project_id`, `assigned_to_id`) is not checked: `parent` only says the row exists | Block it on create and update and set it in a project route that checks, or accept it |
| An owner may change every column of their row the update route leaves open | Block on `PUT /my/object-update/{table}` what they must not move: a status others set, a price, other owner columns |
| An owner column other than `created_by_id` (`assigned_to_id`) is taken by `/my` create and update: a user may hand a row to another. Each parent column of an owner path a /my write takes needs `parent_owner` (the start says so) | Block the column on those routes where no one may move it |
| A stolen access token (an hour) | Password, username and account deactivation need `password_current`; a logout or password change ends the user's refresh tokens for good and their access tokens on `postgres` routes at once (on `token` routes: below) |
| `GET /private/object-read/{table}` answers every row to every logged-in user | For rows some may see (tenant, team) use `/my` or a project route, and leave the table out there |
| `GET /private/user-read`, switched on, shows every user (`id`, `created_at`, `username`, `name`, `role`, `permissions`, `last_active_at`, `deactivated_at`), deactivated ones too; `POST /my/message-send`, switched on, reaches any active user by id | Both ship off: switch them on (`"is_off": false`) only where any user may see and reach any other, or write who may reach whom (`electron guide messages`) |
| Electron's table `test` is under its `/admin` object routes wherever the project does not write that route's `access` | In production write each `/admin` object route's `access` with only the project's tables, or `"test": null` |
| A column added to `users` | List under `PUT /my/profile-update` only if users may set it themselves; never what decides access |
| `user.signup_role`; a staff role | Only the ordinary role at signup. A staff role is reached by `/admin/user-create` (any role, with a password its holder chooses: an account for itself) and `/admin/user-role-update` (its holder's own role too): give these two only to whom may hold every role from 2 |
| Ended tokens are refused on `token` routes at once only by the server that ended them, elsewhere at expiry (`user_check_mode`: `electron guide routes`) | `"user_check_mode": "postgres"` where it must hold at once everywhere (one read per call), or shorten `user.access_token_expire_sec` |
| A project route decides its own rows | `:caller` in the `WHERE` of every statement on user data, and a `LIMIT` |
| `/public` routes, `static/`, `settings.json`'s `limit`, `label`, `public` (`GET /info`) are open to anyone | A `rate_limit` on each `/public` route; nothing private in files or in those groups |
| Behind any reverse proxy, even on the same host, every caller is the proxy unless `server.is_behind_proxy` `true`: rate limits count the proxy | `server.is_behind_proxy` `true` behind every proxy |
| `POST /signup` answers 409 `username already exists` for a taken name: who has an account can be learned, at its rate limit (by design) | Keep the `rate_limit` on `/signup`; `user.signup_role` `[]` where accounts are private |
| Electron caps no open connections and gives a body up to 330 seconds to arrive | Run behind a proxy that limits connections and slow requests |
| `POST /admin/query-read`, `POST /admin/query-export` run any SQL in a read-only transaction: every row and column of the database, `users.password` hashes too | Root only (`"role": [1]`, as the `/admin` routes listed in `electron guide users`); keep the root password in `.env` alone, or switch both off (`"is_off": true`) |
