# upgrade
Project files change only when a major version says so; a major version may also change what a program uses. There is no command that changes them: the version's `CHANGELOG.md` entry lists every change a project makes.

Files only:
1. `cargo install --git https://github.com/atom36942/electron --tag vX.Y.Z electron` (replaces the installed one; the same tag again is skipped unless `--force`).
2. Read that version's `CHANGELOG.md` entry.
3. Edit the files as it says.
4. `electron schema-plan`: names anything not yet changed, and what the start will change in the database.
5. `electron test`.
6. `electron`; `GET /info` answers the new `version`. Deploy: change the tag in the `Dockerfile` (`--tag vX.Y.Z`, `electron guide deploy`) and push.

With code: change `tag` of `electron` in `Cargo.toml`, `cargo update -p electron`, then 2 to 6 with `cargo run --release -- <command>` (the code too, as the entry says).

Two versions on one machine (a project pinned to an older one): `cargo install --git https://github.com/atom36942/electron --tag <old> --root <dir> electron`, then run `<dir>/bin/electron` in that project's folder.

From 4.x to 5.0.0 no project file changes, except:
- `is_token` set to `false` on `POST /my/message-send`, `PUT /my/message-mark-read` or `DELETE /my/message-thread-delete` stops the start (they use `:caller`): switch the route off (`is_active`) instead.
- With `server.is_read_only` `true`: start a writing server on 5.0.0 first; it creates `electron_refuse`, which a read-only start checks for.
- Callers of routes in SQL: values are now checked against their datatype before the statement runs, in Electron's words (`electron guide inputs`): `"amount": "5"` in a body, and `05`, `NaN`, `yes` in a query string, are refused; a list holds no null.

Nothing a program used changed. What callers of Electron's routes see differently, and earlier versions: `CHANGELOG.md` (https://github.com/atom36942/electron/blob/main/CHANGELOG.md).
