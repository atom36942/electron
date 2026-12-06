# middleware

## Middleware (`src/router/middleware.rs`)
- `middleware::check` runs before every route, in order: 1 the entry (`HEAD` uses `GET`'s), 2 token, user, role, permission, 3 rate limit, 4 cache (a kept answer is sent, the route does not run), 5 the route, 6 the log (a crash answers 500 `something went wrong`, printed with file and line). Project routes are added to the same router before the layer (`router::create`). No user id skips a check; the root user passes by role 1 and its permissions. A path or method no route has never reaches it.
- `user_check_mode`: `token` reads nothing, but refuses (401 `token ended: renew it`) a token made before this server ended its user's tokens (`AppState.ended`, `token::Ended`); `postgres` reads the `users` row each request: deactivation applies at once (403), and a token older than the last password change or logout is refused (401).
- Rate limit: 429 with `Retry-After`; the caller is the user on a token route, the address otherwise (IPv6 by its first 64 bits). In memory, one process; windows start at a caller's first call; ended ones removed on a timer. On a token route the token is checked first, so a call without a valid one is 401 and not counted; guessing is limited on `/login` and `/signup`, by address.
- CORS (`middleware::cors`, `Cors`), a layer around the whole router: `none` answers nothing (only Electron's own pages can call from a browser); a list answers a preflight 204 for a listed origin (methods, `authorization, content-type`, `CORS_MAX_AGE_SEC`) and 403 otherwise, and names the origin on every answer to it; `*` the same for any. No cookies, so credentials are never allowed.

## Cache (`src/function/cache.rs`, the middleware)
What a project writes: `electron guide cache`.
- Every entry ships `null` except `GET /public/object-group/{table}` and `GET /private/object-group/{table}`: `{"ttl_sec": 10, "is_per_user": false}` (the costliest read; a project wanting live counts writes `null`).
- Kept: a 200 `GET` answer, keyed by route id, path with query string as sent, and user when `is_per_user`. Not kept (`middleware::is_kept`): an answer the route compressed itself, one over `CACHE_ANSWER_BYTES_MAX` (1 MB), a download (`content-disposition`): only body and type are kept. So a cached export runs every call.
- Startup refuses `is_per_user: true` without a token and `false` on a `/my` route.
- Ends only by time (1 to `CACHE_TTL_SEC_MAX`); a write does not clear it; no caller can skip it. `/my/profile` writes `last_active_at` and must not be cached.
- Made once (`Store::making`): concurrent askers for a missing answer wait for the first.
- Kept once (`cache::Stored`): gzip when JSON that compresses (most answers), else as made; a caller not reading gzip gets it decompressed. `CACHE_ANSWER_BYTES_MAX` (1 MB) is the size as made, before gzip; `CACHE_BYTES_MAX` (64 MB) counts what is kept (body, key, `CACHE_ITEM_BYTES`). A 1.9 KB answer: 2.4 KB before (both copies), 0.5 KB now, plus key and `CACHE_ITEM_BYTES`.
- In memory: least recently used go first; ended ones dropped each minute; per server; emptied by a restart.
- Step 4, after token, role, permission and rate limit: a user who loses access gets no kept answer. Hits carry `x-cache: hit` and are logged.
