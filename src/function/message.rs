// Messages between two users. Table `message`: `created_by_id`, `received_by_id`, text, read time. A conversation =
// caller and one other user (`user_id` on every route).
// Here: the two reads (page limits are read settings a statement can't see). Send, mark read, delete are single
// statements, so SQL routes (`sql/my_message_*.sql`).
// Delete hides per side (`is_creator_deleted`, `is_receiver_deleted`); row removed when both have.
// Fixed statements: prepared once per connection, one trip.

use tokio_postgres::types::ToSql;

use crate::constant::tuned;
use crate::router::response::Failure;
use crate::AppState;

// (`response::refused`)
fn failed(error: tokio_postgres::Error) -> Failure {
    crate::router::response::refused("message", &error)
}

// A whole page, possibly slow: shares a connection only once proven quick (`Shared::read`).
async fn reader<'a>(app: &'a AppState, sql: &str) -> Result<crate::postgres::Read<'a>, Failure> {
    app.shared.read(sql).await.map_err(|error| Failure::unreachable("message", error))
}

// sent value within read limits, else read default
fn limit(given: Option<i64>) -> Result<i64, Failure> {
    let max = i64::try_from(tuned().read_limit_max).unwrap_or(i64::MAX);
    match given {
        None => Ok(i64::try_from(tuned().read_limit_default).unwrap_or(max)),
        Some(limit) if (1..=max).contains(&limit) => Ok(limit),
        Some(_) => Err(Failure::bad_request(format!("limit is a number from 1 to {}", tuned().read_limit_max))),
    }
}

// never the caller
fn other(user: i64, caller: i64) -> Result<i64, Failure> {
    if user == caller { Err(Failure::bad_request("'user_id' is another user, not the caller")) } else { Ok(user) }
}

// {"rows": [...], "after": <id> or null}; one extra row read to know if a next page exists.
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
    // all bigint, typed up front so a new statement is one trip (`postgres::rows`)
    let values: Vec<(&(dyn ToSql + Sync), tokio_postgres::types::Type)> = values.iter().map(|value| (*value, tokio_postgres::types::Type::INT8)).collect();
    Ok(page(&crate::postgres::rows(&client, sql, &values).await.map_err(failed)?, limit))
}

// Caller's conversations, newest first: last message, other user (`user_id`, `name`), whether caller wrote it, unread count from them.
pub async fn inbox(app: &AppState, caller: i64, limit_given: Option<i64>, after: Option<i64>) -> Result<Vec<u8>, Failure> {
    let limit = limit(limit_given)?;
    // Recursive skip-scan over both indexes for other users, last message from index end: cost scales with conversations, not messages.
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

// One conversation, newest first. Reading doesn't mark read (own route).
pub async fn thread(app: &AppState, caller: i64, user: i64, limit_given: Option<i64>, after: Option<i64>) -> Result<Vec<u8>, Failure> {
    let (user, limit) = (other(user, caller)?, limit(limit_given)?);
    // each direction from its own index, newest first, only as far as the page, then merged: an OR condition would read the whole conversation per page
    const COLUMNS: &str = "m.id, m.created_at, m.created_by_id, m.received_by_id, m.description, m.read_at";
    const PAGE: &str = "m.id < coalesce($3::bigint, 9223372036854775807) ORDER BY m.id DESC LIMIT $4";
    let sql = format!(
        "SELECT row_to_json(x)::text, x.id FROM (SELECT * FROM ((SELECT {COLUMNS} FROM message m WHERE m.created_by_id = $1 AND m.received_by_id = $2 AND NOT m.is_creator_deleted AND {PAGE}) \
         UNION ALL (SELECT {COLUMNS} FROM message m WHERE m.created_by_id = $2 AND m.received_by_id = $1 AND NOT m.is_receiver_deleted AND {PAGE})) both_ways ORDER BY id DESC LIMIT $4) x"
    );
    rows(app, &sql, &[&caller, &user, &after, &(limit + 1)], limit).await
}
