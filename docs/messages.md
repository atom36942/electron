# messages
| Route | Takes | Answer |
|---|---|---|
| `POST /my/message-send` | `user_id`, `description` (at most 5000 characters) | The message: `id`, `created_at`, `created_by_id`, `received_by_id`, `description`, `read_at` |
| `GET /my/message-inbox` | `limit`, `after` | One row per conversation, newest first: `user_id`, `name`, last message `id`, `description`, `created_at`, `is_mine`, `unread_count` |
| `GET /my/message-thread` | `user_id`, `limit`, `after` | The messages with that user, newest first |
| `PUT /my/message-mark-read` | `user_id` | `{"marked": 2}`: that user's messages to the caller read |
| `DELETE /my/message-thread-delete` | `user_id` | `{"deleted": 3}`: hidden for the caller; removed once both sides deleted |

- `user_id` is always the other user. Inbox and thread answer `{"rows", "after"}`; send the last message id as `after` for the next page.
- Send refuses, in order: to oneself 400; caller deactivated 403 `account deactivated`; other user missing or deactivated 404 `user not found`.
- They use `:caller`: `is_token: false` on them stops the start; switch them off with `is_active` instead. Writing `message` under object routes bypasses these checks.
- You decide: any user may message any active user by id; where users must not reach each other, switch the five off.
