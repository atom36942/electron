# core

## A project (`src/core.rs`, `function/page.rs`, `function/route.rs`, `function/statement.rs`)
What a project is and holds: `electron guide start`. Electron's own tables (`users`, `log_api`, `job_run`, `message`, `test`), routes, access rules and statements are packed in the library; the project's three files are laid on them at start. So a new version brings its tables and routes, a project cannot remove anything of Electron's, and Electron's code stays closed.

| File | How a project's is laid on Electron's (`core.rs`) |
|---|---|
| `schema.json` | Its tables are added; an Electron table under `table`, or an Electron column again under `extend`, stops startup. `control` is not a project's |
| `meta.json` | Its labels are added to Electron's (a code Electron names stops startup); other keys kept as written. `label` is the only key Electron reads; nothing here is SQL. `/info` is public and in memory: `META_BYTES_MAX` (1 MB) |
| `api.json` | Keys written replace Electron's for that route, `access` too (whole); its `id` and its work (`ROUTE_KEY`: `sql`, `code`, `input`, `is_one_row`) cannot be written (`core::api`: `'sql' is not written on a route of Electron's`). A key that is no Electron route is the project's own |

- `access` (`ACCESS_KEY`; `docs/internal/access-rules.md`) is the 14th key of every entry: an object on the `access::ROUTE` entries, `null` on every other (Electron's root `api.json` writes it; a project's own route must, its statement or code deciding). `load::api_read` takes it out of every entry before `Entry` is read, refuses it missing, `null` where an object is due and an object where `null` is (each message says what to write), and hands the objects by route to `access::parse`.
- A key written twice in one object of any JSON file, at any depth, stops startup, named with file and place (`core::written`): JSON would keep the last silently.
- Static files (`function/page.rs`; rules: `electron guide static`): one rule for Electron's (root `static/`, packed) and a project's. Kinds: `STATIC_KIND`. A page is also at `/static/<name>.html`, listed (`x-page`), and nameable by `server.root_page`. Limits: `STATIC_FILE_BYTES_MAX`, `STATIC_MB_MAX`, `STATIC_FILES_MAX`, `STATIC_DEPTH_MAX`.
- Upgrading (`electron guide upgrade`): a project's files change only with a major version, whose `CHANGELOG.md` entry says how.
- The root of Electron's repo (`load::Folder::Electron`): a start there runs as the empty project (`core::EMPTY_*`): nothing of the folder is laid on Electron's, since it is Electron's. Known by one file byte for byte a packed one (`core::packed`); then every one must be and `sql/`, `static/` hold nothing else, or the start stops naming what differs (changed only to change Electron, packed by building; a project is a folder of its own).
