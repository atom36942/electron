# test
`electron test` (with code: `cargo run --release -- test`) proves the project works without a script: it calls the routes as `tests.json` writes and checks each answer.

Safety: it never touches the database `.env` names. It makes one of its own on the same server (`electron_test_<database>_<16 hex>`, from the server's `postgres` database), starts the project there in its own process on a free port of 127.0.0.1, runs the tests and drops that database at the end, also when the start is refused, a test panics or Ctrl+C stops it. Only on a local Postgres: every host of `config_postgres_url` must be `localhost`, `127.0.0.1`, `::1` or a unix socket (`postgres://%2Ftmp/shop`), else it stops before anything is tried (exit 2), even where the user could create databases: it must never make and drop them on a hosted (production) server. Point `.env` at a local Postgres. The tests' database is written whatever `config_is_read_only` says; jobs do not run.

```json
{
  "user": {
    "ravi": {"role": 2, "permissions": []}
  },
  "test": {
    "a task is closed once": [
      {"as": "ravi", "call": "POST /my/object-create/task", "query": {}, "body": {"title": "Call back"}, "status": 200, "answer": {"status": 1}, "keep": {"task_id": "message.id"}},
      {"as": "ravi", "call": "PUT /task/{task_id}/close", "query": {}, "body": {"note": "done"}, "status": 200, "answer": {"message": {"id": "{task_id}", "status": 2}}, "keep": {}},
      {"as": "ravi", "call": "PUT /task/{task_id}/close", "query": {}, "body": {"note": "again"}, "status": 409, "answer": {"message": "the task is already closed"}, "keep": {}},
      {"as": "ravi", "call": "GET /task/summary", "query": {"status": 2}, "body": null, "status": 200, "answer": {"message": [{"status": 2, "count": 1}]}, "keep": {}}
    ],
    "no summary without a token": [
      {"as": null, "call": "GET /task/summary", "query": {}, "body": null, "status": 401, "answer": {"message": "token missing"}, "keep": {}}
    ]
  }
}
```

| Key | Value |
|---|---|
| `user` | Users made before the tests, by name (the username; not `admin`): `role` 2 to 32767, `permissions` the keys of `is_permission` routes. `{}` for none |
| `test` | Tests by name, run in file order on one database (a test sees what earlier ones wrote); each a list of steps, run in order until one fails |
| `as` | `null` (no token), `"admin"` (the root user) or a user's name: the step sends an access token made as a login now would (role and permissions as stored) |
| `call` | `METHOD /path` of a route of `api.json` (Electron's or the project's); a route taking a file is not callable |
| `query` | Query string values (texts, numbers, booleans); `{}` for none |
| `body` | The JSON body; `null` for none (always on GET and DELETE) |
| `status` | The HTTP code expected |
| `answer` | The whole answer (`{"status", "message"}`) expected, or `null` not to check: an object holds at least its keys written, a list exactly as many items, each as written; anything else equal |
| `keep` | Names to paths in the answer (`"message.id"`, `"message.0.id"`): later steps of the test use them as `{task_id}` in `call`, `query`, `body`, `answer`. A text that is only `{name}` is the kept value as it is (a number stays one); inside a text, its text. `{}` for none |

- Every key is written; checked before anything runs, all problems at once (unknown or missing key, a user named twice, a call that is no route, a `{name}` no earlier step keeps): exit 2.
- Rate limits hold as served: all calls come from one address.
- Output: one line per failed test (`FAIL '<test>' step 2 PUT /task/7/close: status expected 200, got 409; answer {...}`; `at` is `status`, `answer.<path>`, `keep.<name>`, `as` or `call`), then `tests: 4 passed, 1 failed`. With `--json`: `{"ok": false, "passed": 4, "failed": 1, "failures": [{"test", "step", "call", "at", "expected", "got", "answer"}]}`; a run that could not start, as `electron guide errors`.
- Exit code: 0 all passed, 1 any failed, 2 could not run.
- `electron format` lays out `tests.json` too: one line per user and per step.
