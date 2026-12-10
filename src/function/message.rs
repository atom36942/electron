// Messages between two users. Table `message` (Electron's, `is_system`: only these routes write it): `created_by_id` the
// sender, `receiver_id`, `body`, `read_at`. A conversation = the caller and one other user (`user_id`).
// Here: the two reads (page limits are read settings a statement can't see) and the delete (two statements). Send and mark
// read are single statements, so SQL routes (`sql/my_message_*.sql`).
// Delete hides per side (`is_creator_deleted`, `is_receiver_deleted`); a row is removed when both have.
// A route's own refusals (`limit`, `other`) are its function's, before a project's check_sql (`router/mod.rs`).
// Both answer the message's own columns (`COLUMNS`), never a user's: a page names users through the routes that show them.

use tokio_postgres::types::{ToSql, Type};

use crate::constant::{tuned, MESSAGE_TABLE};
use crate::function::encode::{Style, Writer};
use crate::router::response::Failure;
use crate::AppState;

// what a message read answers, `id` first: the page's key
const COLUMNS: &str = "m.id, m.created_at, m.created_by_id, m.receiver_id, m.body, m.read_at";

// sent value within read limits, else read default
pub fn limit(given: Option<i64>) -> Result<i64, Failure> {
    let max = i64::try_from(tuned().read_limit_max).unwrap_or(i64::MAX);
    match given {
        None => Ok(i64::try_from(tuned().read_limit_default).unwrap_or(max)),
        Some(limit) if (1..=max).contains(&limit) => Ok(limit),
        Some(_) => Err(Failure::bad_request(format!("limit is a number from 1 to {}", tuned().read_limit_max))),
    }
}

// never the caller
pub fn other(user: i64, caller: i64) -> Result<i64, Failure> {
    if user == caller { Err(Failure::bad_request("'user_id' is another user, not the caller")) } else { Ok(user) }
}

// {"rows": [...], "after": <id> or null}: one extra row read to know if a next page exists; `after` the last id shown.
async fn page(app: &AppState, sql: &str, values: &[&(dyn ToSql + Sync)], limit: i64) -> Result<Vec<u8>, Failure> {
    let client = app.shared.read(sql).await.map_err(|error| Failure::unreachable("message", error))?;
    // all bigint, typed up front so a new statement is one trip (`postgres::rows`)
    let values: Vec<(&(dyn ToSql + Sync), Type)> = values.iter().map(|value| (*value, Type::INT8)).collect();
    let found = crate::postgres::rows(&client, sql, &values).await.map_err(|error| crate::router::response::refused("message", &error))?;
    let shown = &found[..found.len().min(usize::try_from(limit).unwrap_or(usize::MAX))];
    // sized by the first row (`reserve_rest`)
    let mut answer = Vec::new();
    answer.extend_from_slice(b"{\"rows\":[");
    if let Some(first) = shown.first() {
        let keys = Writer::keys(&first.columns().iter().map(|column| column.name().to_string()).collect::<Vec<_>>());
        let writer = Writer::new(first.columns(), Style::Api).ok_or_else(|| {
            eprintln!("electron: message: a column has a type that cannot be written");
            Failure::internal()
        })?;
        for (position, row) in shown.iter().enumerate() {
            if position > 0 {
                answer.push(b',');
            }
            let before = answer.len();
            writer.row_keyed(&mut answer, row, &keys);
            if position == 0 {
                Writer::reserve_rest(&mut answer, before, shown.len() - 1, usize::MAX);
            }
        }
    }
    answer.extend_from_slice(b"],\"after\":");
    match shown.last().filter(|_| found.len() > shown.len()) {
        Some(last) => answer.extend_from_slice(last.get::<_, i64>(0).to_string().as_bytes()),
        None => answer.extend_from_slice(b"null"),
    }
    answer.push(b'}');
    Ok(answer)
}

// The caller's conversations, newest first: each its latest message the caller has not deleted.
pub async fn inbox(app: &AppState, caller: i64, limit: i64, after: Option<i64>) -> Result<Vec<u8>, Failure> {
    // Recursive skip-scan over both indexes for the other users, each one's latest message from an index end: cost follows
    // conversations, not messages.
    let sql = format!(
        "WITH RECURSIVE sent AS ((SELECT receiver_id AS user_id FROM {MESSAGE_TABLE} WHERE created_by_id = $1 ORDER BY receiver_id LIMIT 1) \
         UNION ALL SELECT (SELECT m.receiver_id FROM {MESSAGE_TABLE} m WHERE m.created_by_id = $1 AND m.receiver_id > s.user_id ORDER BY m.receiver_id LIMIT 1) FROM sent s WHERE s.user_id IS NOT NULL), \
         got AS ((SELECT created_by_id AS user_id FROM {MESSAGE_TABLE} WHERE receiver_id = $1 ORDER BY created_by_id LIMIT 1) \
         UNION ALL SELECT (SELECT m.created_by_id FROM {MESSAGE_TABLE} m WHERE m.receiver_id = $1 AND m.created_by_id > g.user_id ORDER BY m.created_by_id LIMIT 1) FROM got g WHERE g.user_id IS NOT NULL), \
         other AS (SELECT user_id FROM sent WHERE user_id IS NOT NULL UNION SELECT user_id FROM got WHERE user_id IS NOT NULL), \
         latest AS (SELECT greatest((SELECT max(m.id) FROM {MESSAGE_TABLE} m WHERE m.created_by_id = $1 AND m.receiver_id = o.user_id AND NOT m.is_creator_deleted), \
         (SELECT max(m.id) FROM {MESSAGE_TABLE} m WHERE m.created_by_id = o.user_id AND m.receiver_id = $1 AND NOT m.is_receiver_deleted)) AS id FROM other o) \
         SELECT {COLUMNS} FROM latest l JOIN {MESSAGE_TABLE} m ON m.id = l.id WHERE ($2::bigint IS NULL OR l.id < $2) ORDER BY l.id DESC LIMIT $3"
    );
    page(app, &sql, &[&caller, &after, &(limit + 1)], limit).await
}

// One conversation, newest first. Reading marks nothing read (its own route).
pub async fn thread(app: &AppState, caller: i64, user: i64, limit: i64, after: Option<i64>) -> Result<Vec<u8>, Failure> {
    // each direction from its own index, newest first, only as far as the page, then merged: an OR condition would read the whole conversation per page
    let page_sql = format!("m.id < coalesce($3::bigint, {}) ORDER BY m.id DESC LIMIT $4", i64::MAX);
    let sql = format!(
        "SELECT * FROM ((SELECT {COLUMNS} FROM {MESSAGE_TABLE} m WHERE m.created_by_id = $1 AND m.receiver_id = $2 AND NOT m.is_creator_deleted AND {page_sql}) \
         UNION ALL (SELECT {COLUMNS} FROM {MESSAGE_TABLE} m WHERE m.created_by_id = $2 AND m.receiver_id = $1 AND NOT m.is_receiver_deleted AND {page_sql})) both_ways ORDER BY id DESC LIMIT $4"
    );
    page(app, &sql, &[&caller, &user, &after, &(limit + 1)], limit).await
}

// The conversation is gone for the caller, kept for the other user. Each side sets only its own flag, so two deleting at once
// never undo each other; then the rows both have deleted are removed, a statement of its own that reads the flags as they
// now are. Answers how many messages the caller no longer sees.
pub async fn thread_delete(app: &AppState, caller: i64, user: i64) -> Result<i64, Failure> {
    let client = app.shared.get(crate::postgres::Lane::Write).await.map_err(|error| Failure::unreachable("message", error))?;
    let refused = |error: tokio_postgres::Error| crate::router::response::refused("message", &error);
    let values: [(&(dyn ToSql + Sync), Type); 2] = [(&caller, Type::INT8), (&user, Type::INT8)];
    let hidden = format!(
        "WITH sent AS (UPDATE {MESSAGE_TABLE} SET is_creator_deleted = true WHERE created_by_id = $1 AND receiver_id = $2 AND NOT is_creator_deleted RETURNING 1), \
         got AS (UPDATE {MESSAGE_TABLE} SET is_receiver_deleted = true WHERE created_by_id = $2 AND receiver_id = $1 AND NOT is_receiver_deleted RETURNING 1) \
         SELECT (SELECT count(*) FROM sent) + (SELECT count(*) FROM got)"
    );
    let deleted: i64 = crate::postgres::rows(&client, &hidden, &values).await.map_err(refused)?.first().map_or(0, |row| row.get(0));
    let removed = format!("DELETE FROM {MESSAGE_TABLE} WHERE ((created_by_id = $1 AND receiver_id = $2) OR (created_by_id = $2 AND receiver_id = $1)) AND is_creator_deleted AND is_receiver_deleted");
    crate::postgres::rows(&client, &removed, &values).await.map_err(refused)?;
    Ok(deleted)
}
