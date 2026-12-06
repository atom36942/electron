# deploy
Files only: install the program, copy the files.

```dockerfile
FROM rust:1 AS build
RUN cargo install --locked --git https://github.com/atom36942/electron --tag v8.1.0 --root /out electron

FROM debian:stable-slim
COPY --from=build /out/bin/electron /usr/local/bin/electron
WORKDIR /app
COPY schema.json meta.json api.json settings.json ./
COPY sql ./sql
COPY static ./static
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
COPY schema.json meta.json api.json settings.json ./
COPY sql ./sql
COPY static ./static
CMD ["myproject"]
```

- Drop the `COPY` of a missing folder; add one for a folder code reads at run time (`COPY data ./data`), unless packed. No `.env` in the image: the host passes the secrets (`config_*`, secret `app_*`) and `PORT` as environment variables; every other setting is the committed `settings.json`. Code calling HTTPS may need `ca-certificates`; Electron needs nothing else.
- Several servers on one database work: schema changes apply one after the other, jobs take turns; caches, rate limits and ended tokens are each server's own.
