# cache
`"cache": {"ttl_sec": 10, "is_per_user": false}` on a GET entry keeps its 200 answers in memory: a kept answer is sent without running the route (`x-cache: hit`, still logged). Only the `/public` and `/private` `object-group` routes ship with one (10 seconds).

| The answer | Write |
|---|---|
| Is the same for every caller | `"is_per_user": false` |
| Depends on the caller (`/my`, `:caller`, `:role`, `call.user()`) | `"is_per_user": true`, with `is_token: true` |
| Must show a write at once | `"cache": null` |
| Is costly and read often (a group, a summary) | `ttl_sec` 5 to 60 on data users change; longer only on data that rarely moves |

- You decide: `is_per_user: true` wherever the answer depends on the caller. The start catches `/my` routes and routes in SQL using `:caller` or `:role`, not a route in code reading `call.user()`.
- Writes never clear the cache: an answer stays stale up to `ttl_sec` (1 to 86400) and ends only by time; no caller can skip it.
- Keyed by route, path with query string as sent, and user when `is_per_user`.
- Sent after token, role, permission and rate limit, so a user who loses access gets no kept answer.
- One request makes a missing answer; others asking for it meanwhile wait and get it.
- Not kept: an answer over 1 MB, a download or export, one a route compressed itself. `GET /my/profile` writes `last_active_at`: never cache it.
- 64 MB per server, least recently used dropped first; each server keeps its own; a restart empties it.
- Refused at the start: `cache` on a route not GET; `ttl_sec` out of range; `is_per_user: true` without `is_token: true`; `false` on a `/my` route or a route in SQL using `:caller` or `:role`.
