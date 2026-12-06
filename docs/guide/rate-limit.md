# rate-limit
`"rate_limit": {"limit": 60, "window_sec": 60}` lets each caller `limit` calls per `window_sec` on that route; one more is 429 `rate limit reached: try again in N seconds` with `Retry-After`. Electron's routes ship with one (`electron core`).

| Route | Counted by |
|---|---|
| `is_token: true` | The user of the token, wherever they call from. The token is checked first: a call without a valid one is 401 and not counted |
| `is_token: false` | The address: IPv4 whole, IPv6 by its first 64 bits (one home or server network) |
| Behind a proxy | The address is the last `X-Forwarded-For` entry (the one the proxy added) only with `server.is_behind_proxy` `true`; otherwise the proxy's own, so every caller shares one count |

- You decide: a route with `"rate_limit": null` is unlimited; set one on every route anyone can call and on every costly one (table below).
- A fixed window per route and caller, starting at the caller's first call; the count starts again when it ends.
- In memory, per server: each instance counts alone, a restart forgets. About 100 bytes per counter (route and caller with a window open); ended ones are removed every minute.
- `/login` and `/signup` are limited by address (shipped 10 and 5 per minute): what limits password guessing.

| Route | Set |
|---|---|
| `/public`, `/login`, `/signup`, `/token-refresh` | Always: anyone can call them |
| Costly (export, import, group, a heavy project route) | Low (5 to 30 per minute) |
| Reads and writes a page makes often | Room for a busy user (60 to 120 per minute) |
