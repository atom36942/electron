# test
`electron test` (with code: `cargo run --release -- test`) proves the project works without a script: it calls the routes as `tests.json` writes and checks each answer.

Safety: it never touches the database `.env` names. It makes one of its own on the same server (`electron_test_<database>_<16 hex>`, from the server's `postgres` database), starts the project there, in the same process, on a free port of 127.0.0.1, runs the tests and drops that database at the end, also when the start is refused, a test panics or Ctrl+C stops it. Only on a local Postgres: every host of `config_postgres_url` must be `localhost`, `127.0.0.1`, `::1` or a unix socket (`postgres://%2Ftmp/shop`), read as the connection reads it (`host`, `hostaddr` loopback; the database named only in the path, never `?dbname=`), else it stops before anything is tried (exit 2), even where the user could create databases: it must never make and drop them on a hosted (production) server. Point `.env` at a local Postgres. The tests' database is written whatever `server.is_read_only` says; jobs do not run.

```json
{
  "user": {
    "ravi": {"role": 2},
    "asha": {"role": 2}
  },
  "test": {
    "a task is closed once": [
      {"as": "ravi", "call": "POST /my/object-create/task", "body": {"title": "Call back"}, "status": 200, "answer": {"status": 1}, "keep": {"task_id": "message.id"}},
      {"as": "ravi", "call": "PUT /task/{task_id}/close", "body": {"note": "done"}, "status": 200, "answer": {"message": {"id": "{task_id}", "status": 2}}},
      {"as": "ravi", "call": "PUT /task/{task_id}/close", "body": {"note": "again"}, "status": 409, "answer": {"message": "the task is already closed"}},
      {"as": "ravi", "call": "GET /task/summary", "query": {"status": 2}, "status": 200, "answer": {"message": [{"status": 2, "count": 1}]}},
      {"as": "asha", "call": "PUT /task/{task_id}/close", "body": {"note": "mine"}, "status": 404, "answer": {"message": "task not found"}}
    ],
    "no summary without a token": [
      {"call": "GET /task/summary", "status": 401, "answer": {"message": "token missing"}}
    ]
  }
}
```

A key left out means nothing; written as `null`, `false`, `[]` or `{}` it is refused, named (`electron format` leaves it out). Required: `test`, a user's `role`, a step's `call` and `status`.

| Key | Value | Left out |
|---|---|---|
| `user` | Users made before the tests, by name (the username: 3 to 100 characters, lowercase; not `admin`) | no users |
| `role` | 2 to 32767 | (required) |
| `permissions` | Route keys of `is_permission` routes: `["GET /admin/object-read/{table}"]` | none |
| `test` | Tests by name, run in file order on one database (a test sees what earlier ones wrote); each a list of steps, run in order until one fails | (required) |
| `as` | `"admin"` (the root user) or a user's name: the step sends an access token made as a login now would (role and permissions as stored) | no token |
| `call` | `METHOD /path` of a route of `api.json` (Electron's or the project's); a route taking a file (an import, a project's file route) is refused: try it by hand, `curl --data-binary @rows.csv` against `electron` started on a throwaway database | (required) |
| `query` | Query string values: a text, number or boolean as it is; a list or object as its JSON text (`"filter": [["id", "=", "{task_id}"]]`) | no query string |
| `body` | The JSON body; never on GET and DELETE | no body (read as empty) |
| `status` | The HTTP code expected | (required) |
| `answer` | The whole answer (`{"status", "message"}`) expected: an object holds at least its keys written, a list exactly as many items, each as written; anything else equal | not checked |
| `keep` | Names to paths in the answer (`"message.id"`, `"message.0.id"`) | nothing kept |

- Values in `call`, `query`, `body`, `answer`: `{task_id}` is what an earlier step of the test kept; `{asha.id}` is that user's id (`{admin.id}` the root user's). A text that is only `{name}` is the value as it is (a number stays one); inside a text, its text.
- Checked before anything runs, all problems at once (unknown, missing or nothing-saying key, a user named twice, a call that is no route, a `{name}` no earlier step keeps, a `{name.id}` of no user): exit 2.
- Rate limits hold as served: all calls come from one address.
- Output: one line per failed test (`FAIL '<test>' step 2 PUT /task/7/close: status expected 200, got 409; answer {...}`; `at` is `status`, `answer.<path>`, `keep.<name>`, `as` or `call`), then `tests: 4 passed, 1 failed`. With `--json`: `{"ok": false, "passed": 4, "failed": 1, "failures": [{"test", "step", "call", "at", "expected", "got", "answer"}]}`; a run that could not start, as `electron guide errors`.
- Exit code: 0 all passed, 1 any failed, 2 could not run.
- `electron format` lays out `tests.json` too: one line per user and per step.
