# static
- `static/<path>` is served at `/static/<path>`.
- You decide: everything in `static/` is public, to anyone without login: never private data.
- Kinds: `html`, `css`, `js`, `mjs`, `json`, `map`, `txt`, `csv`, `svg`, `png`, `jpg`, `jpeg`, `gif`, `webp`, `ico`, `woff2`, `woff`, `ttf`; any other stops the start.
- `/page/<name>` is `static/<name>.html` or `static/<name>/index.html` (the folder form for a page with its own scripts and styles). Names: lowercase letters, digits, `-`, `_`. `server.root_page` may name one.
- Pages link files by `/static/` address, never relatively (`<script src="/static/task/app.js"></script>`), and load code, styles, fonts and images only from the server (`content-security-policy` blocks a CDN: copy the library into `static/`). `fetch` may go anywhere.
- A page reads `GET /info` first, calls routes on its own address, keeps the access and refresh tokens, sends `Authorization: Bearer ...`, renews on 401 with `POST /token-refresh`, and logs out with `POST /my/logout`, then forgets the tokens whatever the answer (`electron guide users`). Same address: no CORS (`server.cors_origin` is for pages served elsewhere). The least that does it:

```js
// static/task/app.js: the tokens kept in localStorage (the page's own origin)
const ROLE = 2;
let token = JSON.parse(localStorage.getItem("token") || "null");
const keep = pair => { token = pair; pair ? localStorage.setItem("token", JSON.stringify(pair)) : localStorage.removeItem("token") };
const json = async response => { const answer = await response.json(); if (answer.status !== 1) throw new Error(answer.message); return answer.message };
const login = async (username, password) => keep(await json(await fetch("/login", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ username, password, role: ROLE }) })));
// a JSON answer's message; an expired or ended access token renewed once, then the call sent again
async function call(method, path, body) {
  const send = () => fetch(path, { method, headers: { "Content-Type": "application/json", Authorization: `Bearer ${token?.access_token}` }, body: body && JSON.stringify(body) });
  let response = await send();
  if (response.status === 401 && token) {
    const renewed = await fetch("/token-refresh", { method: "POST", headers: { Authorization: `Bearer ${token.refresh_token}` } });
    if (!renewed.ok) { keep(null); throw new Error("log in again") }
    keep(await json(renewed));
    response = await send();
  }
  return json(response);
}
async function logout() {
  if (token) await fetch("/my/logout", { method: "POST", headers: { Authorization: `Bearer ${token.access_token}` } }).catch(() => {});
  keep(null);
}
```

- A file answer (an export, a download) is read with `response.blob()`, not `json`.
- Files are read once at start into memory: 5 MB per file, 64 MB (`limit.static_mb_max`) and 2000 files in all, 8 folders deep. Stops the start: a page named `api` or `monitor` (Electron's: the route list and runner, the server's monitor for role 1); a page both file and folder; a link instead of a file.
