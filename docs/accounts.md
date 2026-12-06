# accounts

## Users (`src/function/users.rs`, `src/function/token.rs`)
What a caller sees: `electron guide users`, `access`, `security`.
- One `username` per `role`. Passwords 8 to 200 characters, Argon2id (`PASSWORD_HASH_*`) off the request threads; each hash holds `PASSWORD_HASH_MEMORY_KB` (19 MB), so `PASSWORD_HASH_CONCURRENT_MAX` (4) at once.
- `/signup` only for `config_signup_role` (403 otherwise). Value formats are only `schema.json` checks (`users_email_format`, `users_mobile_format`, lengths), which the API page also checks; no route has its own format rule. `parent_id` is a plain number, unchecked.
- `/login`: 401 `wrong username or password` for unknown user and wrong password alike, after the same work; deactivated 403.
- Tokens: JWT HS256 with `config_token_secret_key`, nothing stored; `{access_token, refresh_token, access_token_expires_at, refresh_token_expires_at}`; claims `id`, `type`, `role`, `permissions`, `iat`, `exp`. The short access token bounds how long `token` mode trusts stale claims.
- `/token-refresh` (`is_token: false`; checks the refresh token itself) re-reads the user: deactivated 403; made before `password_changed_at` 401 `password changed: log in again`, before `session_ended_at` 401 `logged out: log in again` (`token::ended`).
- Logout (`users::logout`) writes `session_ended_at`; `postgres` routes refuse older tokens at once (`middleware::user_check`), `token` routes at expiry, or at once on the server that ended them: `token::Ended` (user id to the second it ended their tokens; a token made in that second passes, so a new password's pair does) is set by logout, deactivation, a password change and a change of `USERS_TOKEN_COLUMN` (`role`, `permissions`); dropped by the cleanup timer once older than `ACCESS_TOKEN_EXPIRE_SEC`. Per process: another instance does not hear of it and a restart forgets it, bounded by the token's life. `/token-refresh` reads role and permissions from the row, so a renewed token carries the change. `TOKEN_CLOCK_TOLERANCE_SEC` covers server/database clock difference. The root user can be logged out.
- Own-row writes (`/my/profile-update`, `-username-update`, `-password-update`) carry `deactivated_at IS NULL` in the `UPDATE`, so a deactivated user is stopped in the same trip and these need only `token` mode.
- `/my/profile` is the one place `last_active_at` is written, at most once per `USERS_LAST_ACTIVE_SEC`, in the read's trip (read-only: only reads). `/my/password-update` answers a new pair; the root user is refused.
- Own and admin updates share code (`users::update`, `users::password_update`, `Changer`); their open body's columns are made at startup (`access::Users`, `users_update_taken`) and checked with `input::check`; Postgres casts values (`jsonb_populate_record`). Each set of columns sent is its own kept statement.
- An admin's reach (`users::reach`, `out_of_reach`, `grant_check`): a caller other than the root user (`ROOT_USER_ID`) changes (`/admin/user-update`, `-password-update`, `-username-update`, `-permission-update`, `-role-update`, `-deactivate`, `-activate`, `-logout`) only a user not of `ROOT_USER_ROLE` whose `permissions` are within its own, said in the `UPDATE` (`u.permissions <@ $n`) so it is decided in the same trip, and gives only permissions it holds; 403 naming the permissions it lacks. A sub-admin holding only `-permission-update` gave itself every permission, then set others' passwords.
- Each admin action on a user is its own route (own permission, rate limit, log line). `/admin/user-permission-update` writes the whole list: whole numbers, each once, each an `is_permission` route id, `[]` for none. `/admin/user-create` takes `username`, `password`, `role` only.
- Deactivation writes `deactivated_at`, `deactivated_by_id`, `deactivated_reason`; activation clears them; already in that state 409. Unknown `id` 404 `user not found`.
- The root user (id 1) keeps its login name, role and state, and its password comes only from `.env`; role 1 is given to nobody else; an admin-given role is 1 to 32767.
- Every `/admin` route ships `"role": null, "is_permission": true`, `user_check_mode: postgres`; the root user holds all permissions, given at each start.

| Tier | Token | Touches |
|---|---|---|
| index (`/login`, `/signup`, `/token-refresh`) | None; takes a credential, answers tokens | |
| `/my` | Always | The caller's own data |
| `/admin` | Always, by permission, `postgres` check | Anyone's, named by `id` |
| `/public` | None | What anyone may read |
| `/private` | Any logged-in user | What every logged-in user may read |
