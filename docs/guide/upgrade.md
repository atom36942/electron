# upgrade
A version's `CHANGELOG.md` entry (https://github.com/atom36942/electron/blob/main/CHANGELOG.md) lists every change a project makes to move to it: its files, and with code what the program uses. No command makes them.

Files only:
1. `cargo install --locked --git https://github.com/atom36942/electron --tag vX.Y.Z electron` (replaces the installed one; the same tag again is skipped unless `--force`).
2. Read that version's `CHANGELOG.md` entry, and every entry between it and the version left.
3. Edit the files as it says.
4. `electron schema-plan`: names anything not yet changed, and what the start will change in the database.
5. `electron test`.
6. `electron`; `GET /info` answers the new `version`. Deploy: change the tag in the `Dockerfile` (`--tag vX.Y.Z`, `electron guide deploy`) and push.

With code: change `tag` of `electron` in `Cargo.toml`, `cargo update -p electron`, then 2 to 6 with `cargo run --release -- <command>` (the code too, as the entry says).

Two versions on one machine (a project pinned to an older one): `cargo install --locked --git https://github.com/atom36942/electron --tag <old> --root <dir> electron`, then run `<dir>/bin/electron` in that project's folder.
