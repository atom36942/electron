# deploy
Files only: install the program, copy the files.

```dockerfile
FROM rust:1 AS build
RUN cargo install --locked --git https://github.com/atom36942/electron --tag v1.0.0 --root /out electron

FROM debian:stable-slim
COPY --from=build /out/bin/electron /usr/local/bin/electron
WORKDIR /app
COPY . ./
CMD ["electron"]
```

With code: build the project's program (here `myproject`).

```dockerfile
FROM rust:1 AS build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked

FROM debian:stable-slim
COPY --from=build /src/target/release/myproject /usr/local/bin/myproject
WORKDIR /app
COPY . ./
CMD ["myproject"]
```

- The image holds the project's folder but what `.dockerignore` names (`electron new` writes `.env` and `.git` there; with code add `target`): `sql/`, `static/` and a folder code reads at run time come as they are added. No `.env` in the image: the host passes the secrets (`config_*`, the declared `app_<name>`) and `PORT` as environment variables; every other setting is the committed `settings.json`. Code calling HTTPS may need `ca-certificates`; Electron needs nothing else.
- Several servers on one database work when they run the same files: schema changes apply one after the other, jobs take turns; ended tokens are each server's own, and so are caches and rate limits unless their entry says `"mode": "redis"` (`electron guide cache`): then one for all, kept in the Redis of `config_redis_url`. Each server opens up to `server.postgres_pool_size_max` + 1 Postgres connections (a running job takes two of the pool's): the servers together must fit the database's `max_connections`.
- Never two versions of `schema.json` or `api.json` at once: each start makes the database match its own files, so an older server starting (a rolling deploy, a restart, a scale-out) removes the newer one's indexes, rules and guards, takes users' permissions of routes it lacks, and re-adds a renamed column empty. Stop every old server before the new one starts.
- Secrets: three required (`config_postgres_url`, `config_token_secret_key`, `config_root_user_password`); `config_redis_url` optional, only when a route says `"mode": "redis"` (Azure Cache for Redis: `rediss://:<access key>@<name>.redis.cache.windows.net:6380`).
