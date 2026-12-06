# startup

## Startup (`src/start.rs`, only startup, in this order)
`Project::start` builds the runtime and runs it; `electron` and a project's program start the same way. The steps are functions that answer their problems (`read`: 1; `connect`: 2; `prepare`: 3 to 5 and the shared state; `serve_until`: 6), so `electron test` runs the same start; only `run` ends the process on a problem.
1. Check what the program declared (`Project::problems`; Electron's jobs listed first). Read and check `.env` and `settings.json` (secrets, server settings, limits, schedules, declared project settings), then `schema.json`, `meta.json`, `api.json`, each laid on Electron's (`load.rs`, `core.rs`, `postgres/schema.rs`, `function/access.rs`); `api.json` against the routes and code registered, its entries' `access` against the schema; the static files (`function/page.rs`) with `server.root_page` one of the pages. The other commands: `docs/internal/commands.md`.
2. Open the Postgres pool and run one query (`postgres/mod.rs`); stop if it does not answer. Then (`prepare`) `server.timezone` is checked as a zone Postgres knows.
3. Apply the schema (`postgres/apply.rs`); read-only: only check it. `electron schema-plan` (`COMMAND_SCHEMA_PLAN`) stops here instead: prints what a start would change and its SQL (`apply::preview`), then lists the `sql` entries without trying them, applies nothing and ends. What the plan would refuse is printed as the error; an index or `sql` entry Postgres would refuse is found only by a start.
4. Set the root user (`function/users.rs`), when `is_root_user_set` and not read-only.
5. Make each route ready (`route::prepare`): statements read and prepared (`statement::prepare`), functions taken.
6. Serve, with the rate-limit and log timers and the job scheduler (not read-only). On stop: no new job runs, requests finish, a running job has what is left of the time, waiting log lines are written.
