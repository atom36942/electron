# pgweb
A page to browse and edit tables, run SQL, download results (CSV, SQL dump, JSON Lines) and judge a database's health, connecting to any Postgres URL typed in it (not Electron's own database).

- Local only: 403 `PgWeb is a developer tool: it works only on your own machine.` when `server.is_behind_proxy` is `true`, a proxy header is present, the caller is not this machine, or the host is not `localhost`, `127.0.0.1` or `[::1]`. Also 403 `pgweb only accepts requests from its own page` (another origin) and 415 `pgweb requires Content-Type: application/json`.
- Switch it off anywhere: `{"POST /pgweb": {"is_active": false}}` in `api.json`.
- You decide: behind any proxy set `server.is_behind_proxy` `true`: a proxy that adds no forwarding header makes every caller look local.
- `users.password` in its grid: with "hash" on, the text is hashed as login expects; off, only an argon2 hash is accepted.
