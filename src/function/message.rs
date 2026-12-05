// Messages between two users: send one, the conversations (inbox), one conversation (thread),
// mark it read, delete it. Table `message`: who sent it (`created_by_id`), who it is for
// (`received_by_id`), its text, when it was read. A conversation is all the messages between the
// caller and one other user, named `user_id` on every route.
//
// Deleting is for the caller alone: each side hides a conversation for itself
// (`is_creator_deleted`, `is_receiver_deleted`), and a message is removed for good only when both
// have. Every statement is fixed, so each is prepared once on a connection and is one trip.

use axum::http::StatusCode;
use serde_json::Value;
use tokio_postgres::types::ToSql;

use crate::constant::{READ_LIMIT_DEFAULT, READ_LIMIT_MAX};
use crate::router::response::Failure;
use crate::AppState;

fn refuse(message: impl Into<String>) -> Failure {
    Failure::new(StatusCode::BAD_REQUEST, message.into())
}

fn failed(error: tokio_postgres::Error) -> Failure {
    match error.as_db_error() {
        Some(database) if database.code() == &tokio_postgres::error::SqlState::CHECK_VIOLATION => refuse(format!("check failed: {}", database.constraint().unwrap_or("unknown"))),
        _ => crate::router::response::stopped(&error).unwrap_or_else(|| {
            eprintln!("electron: message: {error}");
            Failure::new(StatusCode::INTERNAL_SERVER_ERROR, "something went wrong")
        }),
    }
}

// Every statement here stands alone: it goes on a connection shared with other requests
// (`postgres::Shared`). A message sent is one row written, found by its keys.
async fn client(app: &AppState) -> Result<crate::postgres::Lent<'_>, Failure> {
    app.shared.get(crate::postgres::Lane::Write).await.map_err(unreachable)
}

// The rest read or change a whole conversation, as long as that is: each shares a connection
// only while its statement shows itself quick (`Shared::read`).
async fn reader<'a>(app: &'a AppState, sql: &str) -> Result<crate::postgres::Read<'a>, Failure> {
    app.shared.read(sql).await.map_err(unreachable)
}

fn unreachable(error: String) -> Failure {
    eprintln!("electron: message: {error}");
    Failure::new(StatusCode::SERVICE_UNAVAILABLE, "postgres cannot be reached")
}

fn writable(app: &AppState) -> Result<(), Failure> {
    if app.config.config_is_read_only { Err(Failure::new(StatusCode::FORBIDDEN, "nothing is written here (config_is_read_only)")) } else { Ok(()) }
}

// What a route takes in its query string: each key once, none that is not named.
pub struct Query(Vec<(String, String)>);

impl Query {
    pub fn read(pairs: Vec<(String, String)>, accepted: &[&str]) -> Result<Query, Failure> {
        for (position, (key, _)) in pairs.iter().enumerate() {
            if !accepted.contains(&key.as_str()) {
                return Err(refuse(format!("'{key}' is not accepted")));
            }
            if pairs[..position].iter().any(|(earlier, _)| earlier == key) {
                return Err(refuse(format!("'{key}' is sent twice")));
            }
        }
        Ok(Query(pairs))
    }

    pub fn text(&self, key: &str) -> Option<&str> {
        self.0.iter().find(|(name, _)| name == key).map(|(_, text)| text.as_str())
    }

    pub fn number(&self, key: &str) -> Result<Option<i64>, Failure> {
        match self.0.iter().find(|(name, _)| name == key) {
            None => Ok(None),
            Some((_, text)) => text.parse::<i64>().map(Some).map_err(|_| refuse(format!("'{key}' must be a whole number"))),
        }
    }

    // The other user of the conversation: required, and never the caller.
    pub fn user(&self, caller: i64) -> Result<i64, Failure> {
        other(self.number("user_id")?.ok_or_else(|| refuse("'user_id' is required"))?, caller)
    }

    fn limit(&self) -> Result<i64, Failure> {
        let max = i64::try_from(READ_LIMIT_MAX).unwrap_or(i64::MAX);
        match self.number("limit")? {
            None => Ok(i64::try_from(READ_LIMIT_DEFAULT).unwrap_or(max)),
            Some(limit) if (1..=max).contains(&limit) => Ok(limit),
            Some(_) => Err(refuse(format!("limit is a number from 1 to {READ_LIMIT_MAX}"))),
        }
    }
}

pub fn other(user: i64, caller: i64) -> Result<i64, Failure> {
    if user == caller { Err(refuse("'user_id' is another user, not the caller")) } else { Ok(user) }
}

// A page of rows as the JSON a read answers: {"rows": [...], "after": <id> or null}. Each row
// comes with its message's id; one more than asked for was read, to know whether a page follows.
fn page(found: &[tokio_postgres::Row], limit: i64) -> Vec<u8> {
    let shown = &found[..found.len().min(usize::try_from(limit).unwrap_or(usize::MAX))];
    let mut answer = Vec::with_capacity(shown.iter().map(|row| row.get::<_, &str>(0).len() + 1).sum::<usize>() + 48);
    answer.extend_from_slice(b"{\"rows\":[");
    for (position, row) in shown.iter().enumerate() {
        if position > 0 {
            answer.push(b',');
        }
        answer.extend_from_slice(row.get::<_, &str>(0).as_bytes());
    }
    answer.extend_from_slice(b"],\"after\":");
    match shown.last().filter(|_| found.len() > shown.len()) {
        Some(last) => answer.extend_from_slice(last.get::<_, i64>(1).to_string().as_bytes()),
        None => answer.extend_from_slice(b"null"),
    }
    answer.push(b'}');
    answer
}

async fn rows(app: &AppState, sql: &str, values: &[&(dyn ToSql + Sync)], limit: i64) -> Result<Vec<u8>, Failure> {
    let client = reader(app, sql).await?;
    // every value of these reads is a bigint, said up front, so one new to its connection takes one trip (`postgres::rows`)
    let values: Vec<(&(dyn ToSql + Sync), tokio_postgres::types::Type)> = values.iter().map(|value| (*value, tokio_postgres::types::Type::INT8)).collect();
    Ok(page(&crate::postgres::rows(&client, sql, &values).await.map_err(failed)?, limit))
}

// `POST /my/message-send`: a message from the caller to another user. Both must be there and
// active, checked in the same statement; answers the message.
pub async fn send(app: &AppState, caller: i64, user: i64, description: &str) -> Result<Vec<u8>, Failure> {
    writable(app)?;
    let user = other(user, caller)?;
    const SQL: &str = "INSERT INTO message AS m (created_by_id, received_by_id, description) SELECT s.id, r.id, $3 FROM users s, users r WHERE s.id = $1 AND s.deactivated_at IS NULL AND r.id = $2 AND r.deactivated_at IS NULL RETURNING (SELECT row_to_json(x) FROM (SELECT m.id, m.created_at, m.created_by_id, m.received_by_id, m.description, m.read_at) x)::text";
    let client = client(app).await?;
    let statement = crate::postgres::kept(&client, SQL, &[]).await.map_err(failed)?;
    if let Some(row) = client.query_opt(&statement, &[&caller, &user, &description]).await.map_err(failed)? {
        return Ok(row.get::<_, String>(0).into_bytes());
    }
    // nothing was written: the caller is deactivated, or the other user is not there or is
    let is_active = client.query_opt("SELECT 1 FROM users WHERE id = $1 AND deactivated_at IS NULL", &[&caller]).await.map_err(failed)?.is_some();
    Err(if is_active { Failure::new(StatusCode::NOT_FOUND, "user not found") } else { Failure::new(StatusCode::FORBIDDEN, "account deactivated") })
}

// `GET /my/message-inbox`: the caller's conversations, the one with the newest message
// first. Each is its last message, the other user (`user_id`, `name`), whether the caller wrote
// it, and how many messages from that user the caller has not read.
pub async fn inbox(app: &AppState, caller: i64, query: &Query) -> Result<Vec<u8>, Failure> {
    let (limit, after) = (query.limit()?, query.number("after")?);
    // The other users are found by stepping through the two indexes from one to the next, and each
    // conversation's last message by the end of its index: the cost follows the number of
    // conversations, not the number of messages.
    const SQL: &str = "WITH RECURSIVE sent AS ((SELECT received_by_id AS user_id FROM message WHERE created_by_id = $1 ORDER BY received_by_id LIMIT 1) \
         UNION ALL SELECT (SELECT m.received_by_id FROM message m WHERE m.created_by_id = $1 AND m.received_by_id > s.user_id ORDER BY m.received_by_id LIMIT 1) FROM sent s WHERE s.user_id IS NOT NULL), \
         got AS ((SELECT created_by_id AS user_id FROM message WHERE received_by_id = $1 ORDER BY created_by_id LIMIT 1) \
         UNION ALL SELECT (SELECT m.created_by_id FROM message m WHERE m.received_by_id = $1 AND m.created_by_id > g.user_id ORDER BY m.created_by_id LIMIT 1) FROM got g WHERE g.user_id IS NOT NULL), \
         other AS (SELECT user_id FROM sent WHERE user_id IS NOT NULL UNION SELECT user_id FROM got WHERE user_id IS NOT NULL), \
         last AS (SELECT o.user_id, greatest((SELECT max(m.id) FROM message m WHERE m.created_by_id = $1 AND m.received_by_id = o.user_id AND NOT m.is_creator_deleted), \
         (SELECT max(m.id) FROM message m WHERE m.created_by_id = o.user_id AND m.received_by_id = $1 AND NOT m.is_receiver_deleted)) AS id FROM other o) \
         SELECT row_to_json(x)::text, x.id FROM (SELECT l.user_id, u.name, m.id, m.description, m.created_at, (m.created_by_id = $1) AS is_mine, \
         (SELECT count(*) FROM message n WHERE n.created_by_id = l.user_id AND n.received_by_id = $1 AND n.read_at IS NULL AND NOT n.is_receiver_deleted) AS unread_count \
         FROM last l JOIN message m ON m.id = l.id LEFT JOIN users u ON u.id = l.user_id WHERE ($2::bigint IS NULL OR l.id < $2) ORDER BY l.id DESC LIMIT $3) x";
    rows(app, SQL, &[&caller, &after, &(limit + 1)], limit).await
}

// The messages between the caller ($1) and the other user ($2), as the caller still sees them.
const THREAD: &str = "((m.created_by_id = $1 AND m.received_by_id = $2 AND NOT m.is_creator_deleted) OR (m.created_by_id = $2 AND m.received_by_id = $1 AND NOT m.is_receiver_deleted))";

// `GET /my/message-thread`: one conversation, the newest message first. Reading does not
// mark it read: that is its own route.
pub async fn thread(app: &AppState, caller: i64, query: &Query) -> Result<Vec<u8>, Failure> {
    let (user, limit, after) = (query.user(caller)?, query.limit()?, query.number("after")?);
    // each direction is read from its own index, newest first, only as far as the page goes, and
    // the two are joined: asked as one condition with an OR, Postgres would read the whole
    // conversation for every page of it
    const COLUMNS: &str = "m.id, m.created_at, m.created_by_id, m.received_by_id, m.description, m.read_at";
    const PAGE: &str = "m.id < coalesce($3::bigint, 9223372036854775807) ORDER BY m.id DESC LIMIT $4";
    let sql = format!(
        "SELECT row_to_json(x)::text, x.id FROM (SELECT * FROM ((SELECT {COLUMNS} FROM message m WHERE m.created_by_id = $1 AND m.received_by_id = $2 AND NOT m.is_creator_deleted AND {PAGE}) \
         UNION ALL (SELECT {COLUMNS} FROM message m WHERE m.created_by_id = $2 AND m.received_by_id = $1 AND NOT m.is_receiver_deleted AND {PAGE})) both_ways ORDER BY id DESC LIMIT $4) x"
    );
    rows(app, &sql, &[&caller, &user, &after, &(limit + 1)], limit).await
}

// `PUT /my/message-mark-read`: every message of the other user to the caller that is not read
// yet is read now. Answers how many were.
pub async fn mark_read(app: &AppState, caller: i64, user: i64) -> Result<Value, Failure> {
    writable(app)?;
    let user = other(user, caller)?;
    const SQL: &str = "UPDATE message SET read_at = now(), updated_by_id = $1 WHERE created_by_id = $2 AND received_by_id = $1 AND read_at IS NULL AND NOT is_receiver_deleted";
    let client = reader(app, SQL).await?;
    let statement = crate::postgres::kept(&client, SQL, &[]).await.map_err(failed)?;
    Ok(serde_json::json!({"marked": client.execute(&statement, &[&caller, &user]).await.map_err(failed)?}))
}

// `DELETE /my/message-thread-delete`: the conversation is gone for the caller; the other user
// keeps theirs. A message the other user had already deleted is removed for good, the rest are
// only hidden from the caller. One statement; answers how many messages it was.
pub async fn thread_delete(app: &AppState, caller: i64, user: i64) -> Result<Value, Failure> {
    writable(app)?;
    let user = other(user, caller)?;
    let gone_by_other = "((m.created_by_id = $1 AND m.is_receiver_deleted) OR (m.received_by_id = $1 AND m.is_creator_deleted))";
    let sql = format!(
        "WITH removed AS (DELETE FROM message m WHERE {THREAD} AND {gone_by_other} RETURNING 1), \
         hidden AS (UPDATE message m SET is_creator_deleted = m.is_creator_deleted OR m.created_by_id = $1, is_receiver_deleted = m.is_receiver_deleted OR m.received_by_id = $1, updated_by_id = $1 WHERE {THREAD} AND NOT {gone_by_other} RETURNING 1) \
         SELECT (SELECT count(*) FROM removed) + (SELECT count(*) FROM hidden)"
    );
    let client = reader(app, &sql).await?;
    let statement = crate::postgres::kept(&client, &sql, &[]).await.map_err(failed)?;
    Ok(serde_json::json!({"deleted": client.query_one(&statement, &[&caller, &user]).await.map_err(failed)?.get::<_, i64>(0)}))
}
