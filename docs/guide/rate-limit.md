# rate-limit
`"rate_limit": {"limit": 60, "window_sec": 60}` lets each caller `limit` calls per `window_sec` on that route; one more is 429 `rate limit reached: try again in N seconds` with `Retry-After` (the window's time left, rounded up to whole seconds, 1 to `window_sec`). Electron's routes ship with one (`electron core`), but `GET /`, `/health`, `/info`, `/openapi.json`, `/page/{name}`, `/static/{*path}` and `GET /my/profile` (fixed answers, files, a page's first reads).

| Route | Counted by |
|---|---|
| A token (not `is_public`) | The user of the token, wherever they call from. The token is read first: a call without a valid one is 401 and not counted; one then refused (role, permission, ended session) is counted |
| `is_public: true` | The address: IPv4 whole, IPv6 by its first 64 bits (one home or server network) |
| Behind a proxy | The address is the last `X-Forwarded-For` entry (the one the proxy added) only with `server.is_behind_proxy` `true`; otherwise the proxy's own, so every caller shares one count |

- You decide: a route with `"rate_limit": null` is unlimited; set one on every route anyone can call and on every costly one (table below).
- A fixed window per route and caller, starting at the caller's first call; the count starts again when it ends. `window_sec` is at most 2678400 (31 days): `{"limit": 20, "window_sec": 86400}` is 20 a day.
- In memory, per server: each instance counts alone, a restart forgets. About 100 bytes per counter (route and caller with a window open); ended ones are removed every minute. At most 262,144 counters (in 16 parts of 16,384): a part full of open windows (callers from very many addresses) answers a new caller 503 `262144 callers are counted, the most at once: try again shortly` until windows there end; callers counted already go on. Long windows on `is_public` routes fill it soonest; Redis has no such cap.
- `"mode": "redis"` (`{"limit": 10, "window_sec": 60, "mode": "redis"}`): one count for every server on one Redis, kept across restarts; same window, 429 and `Retry-After`. Needs `config_redis_url` (`electron guide settings`), else the start stops naming the route; `"mode": "memory"` is refused (`electron format` drops it). Key `<prefix>:rate:<route id>:<user id or address>` (prefix as `electron guide cache`), its time to live set in the same step. Redis unreachable or failing (3 seconds at most): 503 `redis cannot be reached` (`redis is full` when it refuses writes for memory), the call never let through; a connection dropped while Redis is reachable is sent again once (the call may count twice); more in `electron guide cache`. Use it when several servers serve one app and the limit guards something real (`/login`, `/signup`, a costly route).
- `/login` and `/signup` are limited by address (shipped 10 and 5 per minute): what limits password guessing.

| Route | Set |
|---|---|
| `/public`, `/login`, `/signup`, `/token-refresh` | Always: anyone can call them |
| Costly (export, import, group, a heavy project route) | Low (5 to 30 per minute) |
| Reads and writes a page makes often | Room for a busy user (60 to 120 per minute) |
