# messages
Five routes between two users, on Electron's table `message`. They ship off: write `{"is_off": false}` on each one used (send alone is not enough: inbox and thread read what it sent). A rule on who may write to whom is a `check_sql` (below).

| Route | Takes | Answer |
|---|---|---|
| `POST /my/message-send` | `receiver_id`, `body` (at most 5000 characters) | The message |
| `GET /my/message-inbox` | `limit`, `after` | One row per conversation, newest first: its latest message the caller has not deleted |
| `GET /my/message-thread` | `user_id`, `limit`, `after` | The messages with that user, newest first |
| `PUT /my/message-mark-read` | `user_id` | `{"marked": 2}`: that user's messages to the caller now read |
| `DELETE /my/message-thread-delete` | `user_id` | `{"deleted": 3}`: hidden for the caller; removed once both sides deleted |

- A message is answered as its own columns: `id`, `created_at`, `created_by_id` (the sender), `receiver_id`, `body`, `read_at`. Never a user's name or anything of `users`: a page names users through a route that shows them (`GET /private/user-read`, a route in SQL).
- `user_id` is the other user. Inbox and thread answer `{"rows": [...], "after": <id> or null}`; send `after` back for the next page; `limit` 1 to `limit.read_limit_max`, default `limit.read_limit_default`.
- Send refuses, in order: to oneself 400 `'receiver_id' is another user, not the caller`; caller deactivated 403 `account deactivated`; receiver missing or deactivated 404 `user not found`; a longer body 400 `check failed: message_body_length`; then a `check_sql`. Thread, mark read and thread delete refuse the caller as `user_id` (400) and a `limit` out of range (400) before a check too.
- `message` is `is_system`: no object route writes it; an `/admin` object read reaches it only where written (`electron guide access`). Each route has its own `rate_limit`. They use `:caller`: `is_public` stops the start. `electron core "POST /my/message-send"` prints an entry and its statement.
- A message names no row. A conversation per row (an offer on a listing) is a table of the project's own with Electron's object routes and a `check_sql` (`electron guide sql`).

## Who may write to whom
Switched on, any user writes to any active user by id. A rule is one `check_sql` (`electron guide sql`): on send it sees `:receiver_id`, `:body`, `:caller`, `:role` and runs after Electron's refusals, in the same statement as the write (refused, nothing is written); on thread (`:user_id`) false refuses that conversation (403 `not allowed`); inbox still lists it. It guards only the route it is on: a check on send leaves the inbox showing the conversations already there. Each recipe is the whole file; the tables are the project's. The five switched on, with the block recipe's two checks (the others write none on thread):

```json
{
  "POST /my/message-send":            {"is_off": false, "check_sql": "message_check"},
  "GET /my/message-inbox":            {"is_off": false},
  "GET /my/message-thread":           {"is_off": false, "check_sql": "message_thread_check"},
  "PUT /my/message-mark-read":        {"is_off": false},
  "DELETE /my/message-thread-delete": {"is_off": false}
}
```

Mutual follow (`follow`: `created_by_id` follows `user_id`):

```sql
-- sql/message_check.sql: both follow each other
SELECT EXISTS (SELECT 1 FROM follow WHERE created_by_id = :caller AND user_id = :receiver_id)
   AND EXISTS (SELECT 1 FROM follow WHERE created_by_id = :receiver_id AND user_id = :caller) AS is_allowed
```

No cold message (a seller, role 3, only answers):

```sql
-- sql/message_check.sql: role 3 writes only to who wrote to them first
SELECT CASE
  WHEN :role = 3 AND NOT EXISTS (SELECT 1 FROM message WHERE created_by_id = :receiver_id AND receiver_id = :caller) THEN electron_refuse(403, 'a seller answers, and writes first to no one')
  ELSE true END AS is_allowed
```

Block (`user_block`: `user_id` blocked `blocked_id`), on send and on thread:

```sql
-- sql/message_check.sql: no message to someone who blocked the caller
SELECT CASE
  WHEN EXISTS (SELECT 1 FROM user_block WHERE user_id = :receiver_id AND blocked_id = :caller) THEN electron_refuse(403, 'this user takes no messages from you')
  ELSE true END AS is_allowed
```

```sql
-- sql/message_thread_check.sql: no conversation between a blocker and the blocked, either way
SELECT NOT EXISTS (SELECT 1 FROM user_block WHERE (user_id = :user_id AND blocked_id = :caller) OR (user_id = :caller AND blocked_id = :user_id)) AS is_allowed
```

- Several rules: one file, each a `WHEN` of one `CASE`, first match refuses.
- Unread counts per sender: a route in SQL, `{"GET /message/unread": {"id": 1000, "sql": "message_unread"}}` with `SELECT created_by_id AS user_id, count(*) AS unread FROM message WHERE receiver_id = :caller AND read_at IS NULL AND NOT is_receiver_deleted GROUP BY created_by_id LIMIT 1000` (an index of Electron's serves it).
