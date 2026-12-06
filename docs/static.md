# static
- `static/<path>` is served at `/static/<path>`.
- You decide: everything in `static/` is public, to anyone without login: never private data.
- Kinds: `html`, `css`, `js`, `mjs`, `json`, `map`, `txt`, `csv`, `svg`, `png`, `jpg`, `jpeg`, `gif`, `webp`, `ico`, `woff2`, `woff`, `ttf`; any other stops the start.
- `/page/<name>` is `static/<name>.html` or `static/<name>/index.html` (the folder form for a page with its own scripts and styles). Names: lowercase letters, digits, `-`, `_`. `config_root_page` may name one.
- Pages link files by `/static/` address, never relatively (`<script src="/static/task/app.js"></script>`), and load code, styles, fonts and images only from the server (`content-security-policy` blocks a CDN: copy the library into `static/`). `fetch` may go anywhere.
- A page reads `GET /info` first, calls routes on its own address, keeps the access and refresh tokens, sends `Authorization: Bearer ...`, renews on 401 with `POST /token-refresh`, and logs out with `POST /my/logout`, then forgets the tokens whatever the answer (`electron guide users`).
- Files are read once at start into memory: 5 MB per file, 64 MB (`constant_static_mb_max`) and 2000 files in all, 8 folders deep. Stops the start: a page named `api`, `pgweb` or `monitor` (Electron's: the route list and runner, the server's monitor for role 1, `electron guide pgweb`); a page both file and folder; a link instead of a file.
