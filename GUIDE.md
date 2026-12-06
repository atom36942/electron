# Electron guide
Electron is a Postgres-first HTTP server in Rust: one database and one server are the whole backend. Built in: users, tokens, roles, permissions; read, group, export, write, import on any table; messages; an API log; pages `/page/api`, `/page/monitor`, `/page/pgweb`. A project is JSON and SQL files, plus Rust only where Postgres cannot. `electron core` prints Electron's own tables, routes, access rules and statements.

| File | Holds (topic) |
|---|---|
| `.env` | Secrets only (`settings`) |
| `settings.json` | Every other setting (`settings`) |
| `schema.json` | Tables (`schema`) |
| `meta.json` | Words for codes, own keys (`meta`) |
| `api.json` | Every route's entry; `access` in it says what a route reaches (`routes`) |
| `sql/` | Routes in SQL, optional (`sql`) |
| `static/` | Pages, optional (`static`) |
| `Cargo.toml`, `src/` | Only with code (`code`) |
| `tests.json` | Tests, optional (`test`) |

`electron guide <topic>` prints one topic, `electron guide all` everything. Start with `start`. In Electron's repo: `docs/guide/` these topics, `docs/internal/` Electron's own.

Topics:
start — what a project is, the three ways, first steps, rules
settings — `.env` secrets, `settings.json`, limits, job schedules
schema — `schema.json`: tables, rules, indexes, parents, own SQL
meta — `meta.json`: words for codes, the project's own keys
access — `access` in `api.json`: what each route reaches; the four tiers
routes — `api.json`: the entry's keys; which kind of route to write
sql — routes in SQL, their `:name` values, `electron_refuse`
code — a program: routes in code, jobs, own settings
inputs — `input`: what a route takes and how it is checked
read — reading rows: columns, filters, order, paging; export
relation — another table's rows, count or sum in each row read
group — rows counted and summed by column values
write — create, update, deactivate, delete, import, buffer
users — login, tokens, logout, roles, permissions, admin limits
messages — the five `/my/message-*` routes between users
cache — answers kept in memory for GET routes
rate-limit — calls per caller per window, and who a caller is
static — `static/`: pages and files, served to anyone
pgweb — the database tool at `/page/pgweb`, local only
security — the checklist before the first user
deploy — a server image, files only or with code
upgrade — moving a project to a new version
test — `tests.json`: routes called as written, on a database of their own
errors — the answer's shape; what is refused, by status code
