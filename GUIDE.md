# Electron guide
Electron is a Postgres-first HTTP server in Rust: one database and one server are the whole backend. Built in: users, tokens, roles, permissions; read, group, export, write, import on any table; messages; an API log; pages `/page/api`, `/page/monitor`. A project is three JSON files (`settings.json`, `schema.json`, `api.json`) and SQL files, plus Rust only where Postgres cannot. `electron core` prints Electron's own tables, routes, access and jobs.

| File | Holds (topic) |
|---|---|
| `.env` | Secrets only (`settings`) |
| `settings.json` | Every other setting (`settings`) |
| `schema.json` | Tables (`schema`) |
| `api.json` | Every route's entry, what it reaches (`access`) too (`routes`) |
| `sql/` | Routes in SQL, optional (`sql`) |
| `static/` | Pages, optional (`static`) |
| `Cargo.toml`, `src/` | Only with code (`code`) |
| `tests.json` | Tests, optional (`test`) |

`electron guide <topic>` prints one topic, `electron guide all` all. Start with `start`.

Topics:
start — what a project is, the three ways, first steps, rules
settings — `.env` secrets; `settings.json`: limits, labels, jobs, public values, `GET /info`
schema — `schema.json`: tables, rules, words, indexes, parents, `log_change`, own SQL, triggers
access — `access` in `api.json`: what each route reaches; the four tiers
routes — `api.json`: the entry's keys; which kind of route to write; Electron's other routes
sql — routes in SQL, their `:name` values, `electron_refuse`; `check_sql`
code — a program: routes, jobs, settings, clients (S3, mail), outbox, presigned uploads
inputs — `input`: what a route takes and how it is checked
read — reading rows: columns, filters, order, paging; export
relation — another table's rows, count or sum in each row read
group — rows counted and summed by column values or time steps
write — create, update, deactivate, activate, delete, import, buffer
users — login, tokens, logout, roles, permissions, admin limits
messages — `/my/message-*` between users (shipped off); who writes to whom
cache — GET answers kept in memory or Redis
rate-limit — calls per caller per window, and who a caller is
static — `static/`: pages and files, served to anyone
security — the checklist before the first user
deploy — a server image, files only or with code
upgrade — moving a project to a new version
test — `tests.json`: routes called as written, on a database of their own
pgweb — the database in the browser, on this machine only
errors — the answer's shape, refusals by status code, `--json` output
