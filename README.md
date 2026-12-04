# Electron

A small, fast server for a Postgres database, written in Rust. One server and one database, nothing else: no Redis, no queue, no cloud service.

It gives you users with login, routes you can lock by token, role and permission, a database that is built from one file, and three tools in the browser.

## Start

You need Rust and a Postgres database.

1. Create `.env` in this folder with these eight keys, one `key=value` per line, no quotes:

| Key | Value |
|---|---|
| `config_postgres_url` | `postgres://user:password@host:5432/database` |
| `config_token_secret_key` | Any text of 32 or more characters; it signs the login tokens |
| `config_root_user_password` | 8 or more characters; the password of the user `admin` |
| `config_is_read_only` | `false`; `true` only on a read replica |
| `config_signup_role` | The roles anyone may sign up as (`2`, or `2,3`); `none` for no signup |
| `config_is_behind_proxy` | `false` when the server is reached directly; `true` behind a proxy such as Azure or nginx |
| `config_cors_origin` | Which web pages on another address may call from a browser: `none`, `*` (any), or their origins (`https://app.example.com,http://localhost:5173`) |
| `config_root_page` | What the address `/` shows: `none`, or one of the built-in pages (`api`, `pgweb`, `monitor`) |

2. Run it:

```bash
cargo run --release
```

To see what a start would change in the database, without changing anything:

```bash
cargo run --release -- schema-plan
```

It listens on port 3000 (set `PORT` for another). Every setting is mandatory, and anything wrong stops the start with a message that names the problem.

## What you get

| Open | What it is |
|---|---|
| `http://localhost:3000/page/api` | Every route, with a runner to try it. Log in as `admin`, role `1`, with the root password |
| `http://localhost:3000/page/monitor` | Users, the API log, the database, memory and the server, each on its tab. Log in as `admin` with the root password |
| `http://localhost:3000/page/pgweb` | A database tool: tables, rows, editing, SQL, downloads. It answers only on the machine the server runs on |
| `http://localhost:3000/health` | Whether the server reaches Postgres |

## The three files

| File | What it holds |
|---|---|
| `schema.json` | The tables, their columns and their rules. At every start the database is made to match it: what is missing is added, and nothing that holds data is ever removed |
| `api.json` | One entry per route: whether it is on, whether it needs a token, which roles may call it, its rate limit, whether its requests are logged, and whether its answer is kept in memory for a while |
| `access.json` | Which columns a route does not read or write, per table: for example, block a column you added to `users` from the user's own profile update |

Change a file and start again; that is the whole workflow.

## Users

- `POST /signup` and `POST /login` take `username`, `password` and `role`, and answer an access token (1 hour) and a refresh token (30 days). `POST /token-refresh` renews them.
- The role is sent by the page, not typed by the user: each app page serves one role.
- Everything a logged-in user does with their own data is under `/my`.

## Reading rows

A route that reads a table takes the same keys in its query string: `column`, `filter`, `order`, `limit`, `after`.

```
GET /admin/user-read?column=id,username,role&filter=[["role","in",[2,3]],["username","ilike","%ra%"]]&order=created_at desc&limit=50
```

The answer is `{"rows": [...], "after": "..."}`; send `after` back to get the next page.

A sixth key, `relation`, brings data from another table into each row: a post's author, its last comments, how many likes it has.

```
relation=[{"table":"users","from":"parent_id","to":"id","take":"row"},{"table":"users","from":"id","to":"parent_id","take":"count"}]
```

## The log

A route with `"is_log": true` in `api.json` writes one row per request to the table `log_api`: who called, which route, the answer's code, how long it took and the error if any. Never a body, so no password reaches it. Rows are written in batches every few seconds, and kept 30 days. Every answer carries `x-request-id`, which is also in its log row, so a call someone reports can be found.

## A database in the cloud

Write `sslmode=require` at the end of `config_postgres_url` and the connection is encrypted and the server's certificate checked.

## Test

```bash
cargo test --release
```

The tests start the real server against the database of `.env`, so point that at a throwaway local database, never a real one.

## More

`AGENTS.md` is the full reference: every rule, every key, and what is not built yet.

## Licence
MIT, see [LICENSE](LICENSE).
