# cache
`"cache": {"ttl_sec": 10, "is_per_user": false}` on a GET entry keeps its 200 answers in memory: a kept answer is sent without running the route (`x-cache: hit`, still logged). Only the `/public` and `/private` `object-group` routes ship with one (10 seconds). `"mode": "redis"` in it keeps them in Redis instead (below).

| The answer | Write |
|---|---|
| Is the same for every caller | `"is_per_user": false` |
| Depends on the caller (`/my`, `:caller`, `:role`, `call.user()`) | `"is_per_user": true`, never on an `is_public` route |
| Must show a write at once | `"cache": null` |
| Is costly and read often (a group, a summary) | `ttl_sec` 5 to 60 on data users change; longer only on data that rarely moves |

- You decide: `is_per_user: true` wherever the answer depends on the caller. The start catches `/my` routes and routes in SQL using `:caller` or `:role`, not a route in code reading `call.user()`.
- Writes never clear the cache: an answer stays stale up to `ttl_sec` (1 to 86400) and ends only by time; no caller can skip it.
- Keyed by route, path with query string as sent, and user when `is_per_user`.
- Sent after token, rate limit, role and permission, so a user who loses access gets no kept answer.
- One request of a server makes a missing answer; others asking that server for it meanwhile wait and get it (or, when it was not kept, each run the route at once).
- Not kept: an answer over 1 MB, a download, one a route compressed itself.
- In memory: 64 MB per server in 16 parts of 4 MB (by key), the least recently used of a part dropped first; each server keeps its own; a restart empties it.
- Refused at the start: `cache` on a route not GET; `ttl_sec` out of range; `is_per_user: true` on an `is_public` route; `false` on a `/my` route, a copy of one, or a route in SQL using `:caller` or `:role`; `cache` on an export (a download is never kept), on `GET /my/profile` (it writes `last_active_at`), or with `check_sql` (a kept answer would skip the check).

## Redis
`"cache": {"ttl_sec": 60, "is_per_user": false, "mode": "redis"}`: one cache for every server on one Redis, kept across restarts. On any GET route, Electron's or the project's.

- Needs `config_redis_url` in `.env` (`electron guide settings`); without it the start stops, naming each route that says redis. `"mode": "memory"` is refused (memory is what leaving it out says; `electron format` drops it); any other word is refused.
- Every rule above holds (what is kept, the key, the checks before it); Redis ends an answer at `ttl_sec`. Its size is Redis's own `maxmemory` (set its policy to `allkeys-lru` or `volatile-lru`), not 64 MB.
- Keys start with a short hash of the Postgres server (hosts, ports) and database, so apps and environments can share one Redis: `<prefix>:cache:<route id>:<user id, or 0 when not per user>:<path?query>`. Every key has its time to live, set in the same command.
- Several servers may each make a missing answer once at the same time; one server makes it once.
- Redis unreachable or failing (bounded: 3 seconds a command): the route answers 503 `redis cannot be reached` without running; never from memory. A connection dropped while Redis is reachable fails no call (sent again on a new one). A made answer Redis fails to keep (Redis full: `maxmemory` with no eviction) is still sent. `GET /health` answers 503 too (`redis cannot be reached`, `redis is full`) while any route uses Redis, within 3 seconds; the start stops when Redis cannot be reached.
