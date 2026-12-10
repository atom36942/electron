# tests

## `cargo test --release` (root)
- Unit tests sit beside the code (`foo/tests.rs` when split); integration tests are `tests/api.rs`.
- `tests/api.rs` starts the real server in the root and in folders it makes, against the root `.env`'s database, tables `electron_test_*`; tests that hold transactions, stop connections, change Electron's tables or grant own routes use databases beside it, made if missing (`postgres_url_apart`: `_export`, `_copy`, ...). Each server takes an unused port (`free_port`), ready at its `--json` line. A local Redis at `REDIS_URL` (`tests/api.rs`).
- One test builds and starts `example/` (a minute after Electron changes), its tables `example_*` dropped after.
- Release build (`[profile.release]`: one piece, stripped): about 4 MB; idle about 4 MB, plus 19 MB per password hashed.

## CI (`.github/workflows/test.yml`)
Every push and pull request: writes test settings to the root's `.env` against a throwaway Postgres and Redis, runs clippy (root and `example/`, `--locked`), builds, builds `example/`, runs every test; then, on a push to `main`, the job `release` (`docs/internal/release.md`).
