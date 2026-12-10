# benchmark

Electron's measured performance, 2026-12-08. Re-run before quoting numbers for a changed build.

## Machine
| | |
|---|---|
| Host | Apple M5, 10 cores, 24 GB, macOS; load generator oha 1.16.0 on the same host over loopback (`accept-encoding: gzip`) |
| Postgres | local 18.3, default settings; remote: hosted Postgres 16 over TLS, round trip ≈ 47 ms |
| Redis | remote hosted Redis 7.4 over TLS, ≈ 45 ms |
| Server | release build, defaults (`postgres_pool_size_max` 32), 1 process |

## Method
- Bench project: tables `item` (11M rows, 15 columns, 6 indexes incl. GIN `tags`, trigram `title`), `comment` (1M, `parent` item), `category` (1,000), `event` (buffered); 1,000 users of role 2 owning 10,000 items each; every route `rate_limit` 1e9/60 s (in-memory limiter in the path), `log_api` on, `read_limit_default` 20; four routes in SQL (one cached in memory).
- Per cell (route × users): 2 s warm-up, then 5 rounds × 5 s (remote 3 × 8 s). Median round's req/s, p50/p99/p99.9; spread = (max − min) / median; RSS peak per cell.
- Users 1/10/100/1000, keep-alive on; off for a small set (only 1 user is valid: the client runs out of ports above). 1000 users: client `connection reset` errors are macOS's listen backlog (128), not answers.
- Exact counts one server at a time: trips through a Postgres-protocol proxy (a trip = a burst sent after Postgres last spoke; 40 sequential calls after 5 warm); allocations by an interposed malloc counter (500 calls on one keep-alive connection, idle timers subtracted).
- Noise: other work < 0.3 core. Reads within ±3 % and writes within ±10 % are noise; `delete` cells answer mostly 404 after the first round (ids used up).

## Headline (local, keep-alive on)
req/s · p50 ms.

| Route | 1 user | 10 | 100 | 1000 |
|---|---|---|---|---|
| `/health` | 29,104 · 0.033 | 117,267 · 0.082 | 188,118 · 0.50 | 191,490 · 4.0 |
| `/info` | 29,494 · 0.032 | 116,335 · 0.082 | 188,466 · 0.50 | 192,844 · 4.1 |
| public read, 20 rows | 14,493 · 0.067 | 52,031 · 0.185 | 75,121 · 1.09 | 75,500 · 13.2 |
| private read, 20 rows | 10,199 · 0.097 | 41,886 · 0.231 | 52,026 · 1.42 | 51,808 · 18.7 |
| own read, 20 rows | 8,286 · 0.119 | 37,005 · 0.262 | 44,673 · 1.66 | 43,985 · 22.2 |
| admin read, 20 rows | 9,884 · 0.099 | 34,210 · 0.277 | 39,288 · 1.39 | 41,218 · 20.9 |
| read + 3 relations | 5,761 · 0.171 | 24,860 · 0.375 | 26,658 · 3.54 | 26,523 · 37.5 |
| route in SQL, 1 row | 16,068 · 0.061 | 58,579 · 0.165 | 94,061 · 0.92 | 98,437 · 10.2 |
| memory cache hit | 29,555 · 0.032 | 116,411 · 0.082 | 185,271 · 0.51 | 186,413 · 3.9 |
| create, 1 row | 3,039 · 0.26 | 20,624 · 0.34 | 21,998 · 3.88 | 24,144 · 41.8 |
| create with `parent_owner` | 7,162 · 0.134 | 29,769 · 0.283 | 32,274 · 2.6 | |
| update, 1 row | 6,703 · 0.144 | 28,902 · 0.302 | 35,098 · 2.60 | 34,661 · 28.0 |
| `/my/object-group` (10k rows) | 353 · 2.8 | 891 · 11.2 | 913 · 111 | |
| read, 1,000 rows | 2,105 · 0.44 | 6,633 · 1.44 | 6,716 · 14.8 | |

RSS under load: 100 users 44–66 MB. Slow plans (inherent): `ilike '%x%'` / `tags @>` ordered by `id` with `LIMIT` scan until 20 matches (8–36 req/s); order by a column whose 1M rows tie.

Remote Postgres (≈ 47 ms), one call at a time, p50: every 1-trip route 45–50 ms; admin read 47.9; `/my/object-group` 49.1; export 10k rows 71; `/health` 0.2. Under load a 1-trip route ≈ users / RTT up to 100 users (≈ 1,800–2,000 req/s at 100). Remote Redis at 10 users: cache hit p50 48 ms. Start with nothing to change: 2.9 s remote, 0.27 s local.

## Against Atom (2026-12-08)
The run at `atom-vs-electron-2026-12-08.md` (outside this repo, 47 ms database) had Electron behind on two cells; reproduced on a local copy (5.2M rows of the same seed, both servers, 47 ms added by a proxy):
- `title ilike '%abc%'`, newest 20: both send one statement and Postgres plans both the same (backward scan of the primary key, ~203k rows filtered; the generic plan after 5 runs the same scan), ~30 ms each; equal at 1/10/100 users (10.4/78/98 vs 10.4/76/69 req/s). Not from Electron's SQL or plan: the remote gap did not reproduce. The scan's time grows with the non-matching rows at the table's newest end (rows written by other cells move it).
- 100-row create: Postgres's time is equal (≈ 0.6–0.9 ms) and with latency alone both are equal (1/10 users ≈ 16/165 req/s each; 100 users Electron 1,120 vs Atom 195). The gap is the answer's bytes: Atom answers ids (≈ 1 KB), Electron the rows (41 KB as `to_jsonb` text before, 14 KB raw since the Unreleased change). On a link that delays each burst (`proxy.py` `delay 23`) Electron is 0.7× at 1/10 users before and after (p50 84 → 82 ms vs 59: still more than one burst), and at 100 users 528 → 1,022 req/s (Atom 195). Electron keeps answering the rows (`electron guide write`).

## Postgres trips per request (exact)
| Route class | Trips | Statements |
|---|---|---|
| `/health` | 0 | answered from one background `SELECT 1` (≈ 1/s, shared) |
| `/info`, static, memory cache hit, buffered create, cached group | 0 | |
| reads (public, private, own, any page, filter, relations, 1,000 rows), `/my/profile`, token refresh, login, route in SQL | 1 | one prepared statement kept per connection |
| create (incl. `parent_owner`: a PK probe per row), update, delete, route in SQL write | 1 | one statement, the all-or-nothing count inside |
| `/admin/*` read (`user_check_mode` postgres) | 2, concurrent | user check sent beside the work: one wait |
| `/my/object-group` uncached | 1 | `BEGIN READ ONLY; SET LOCAL statement_timeout; group; ROLLBACK` pipelined, statement kept per shape |
| `/admin/object-group` | 2, concurrent | user check ∥ the group trip |
| `/my/object-export` | 2 | setup + COPY in one trip, then `ROLLBACK` |
| start, unchanged schema | 56 bursts on 8 connections | |

Allocations per request: `/info` 33, private read 20 rows 184, read 1,000 rows 1,264 allocations / 1.21 MB.

## Open
- One 1.25 GB RSS peak seen once at 1000 users (not reproduced in 5 more 1000-user cells: ≤ 112 MB).

## Re-run
The harness lives outside this repo (a `bench/` folder beside it): `final.py` (the driver over oha), `trips.py` + `proxy.py` (trips), `allocs.py` + a malloc-interposing dylib (allocations), `bugcheck.py`, `latency.py`, a bench project folder, and `scripts/final_{local,counts,remote}.sh`. Secrets and remote addresses are read from local env files there, never committed. Steps:
1. Make the database: start the build once on an empty database (schema), create user 2 via `POST /admin/user-create`, load data with `scripts/load_data.sql` (`-v rows=10000000`), start again (index builds).
2. Put the release build in the harness's `bin/`; run the scripts in order on an otherwise idle machine.
3. Drop the bench databases and `FLUSHDB` the remote Redis at the end.
