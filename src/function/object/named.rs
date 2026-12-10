// Writes naming rows by key alone: delete (keys in the query string) and switch (deactivate, activate; keys in the body). All or
// nothing: one key missing, not the caller's on /my, outside the route's where, or already as wanted changes none.

use tokio_postgres::types::Type;

use super::{caller_noted, client, not_found, owned_by, owner_column, refused, with_within, within, writable};
use crate::constant::{DEACTIVATED_AT_COLUMN, DEACTIVATED_BY_COLUMN, OBJECT_ID_KEY, OBJECT_ID_MAX, UPDATER_COLUMN};
use crate::function::access::{Route, Tier, Work};
use crate::function::statement::Allowed;
use crate::router::input::Kind;
use crate::router::response::Failure;
use crate::AppState;

// `ids` comma separated, at most `OBJECT_ID_MAX`; all or nothing: one missing or (/my) not the caller's removes none
pub async fn delete(app: &AppState, route: &Route, table: &str, ids: &str, caller: i64, owner: Option<&str>, allowed: &Allowed) -> Result<usize, Failure> {
    let writable = writable(app, route, table, "deleted from")?;
    let key = writable.key.as_deref().ok_or_else(|| Failure::bad_request(format!("table '{table}' cannot be deleted from")))?;
    let owner = owner_column(route, writable, owner)?;
    let keys = keys_sent(ids, Kind::of(&writable.key_datatype) == Kind::Int)?;
    let ([within_c, within_t], fixed) = within(writable, ["c", "t"], 3)?;
    let found = |alias: &str| format!("{alias}.\"{key}\" = ANY(($1::text[])::{}[]){}{}", writable.key_datatype, owned_by(owner, alias, "$3::bigint"), if alias == "c" { &within_c } else { &within_t });
    // counted as locked: a row removed concurrently makes the count short, so nothing is removed
    let statement = format!("DELETE FROM \"{table}\" AS t WHERE {} AND (SELECT count(*) FROM (SELECT 1 FROM \"{table}\" c WHERE {} FOR UPDATE) locked) = $2::bigint{} RETURNING 1", found("t"), found("c"), caller_noted(writable, "$3::bigint"));
    let named = i64::try_from(keys.len()).unwrap_or(i64::MAX);
    let client = client(app).await?;
    let values = with_within(&[(&keys, Type::TEXT_ARRAY), (&named, Type::INT8), (&caller, Type::INT8)], &fixed);
    let there = format!("SELECT count(*) FROM \"{table}\" c WHERE {}", found("c"));
    named_allowed(&client, allowed, &there, &values, named, "", "deleted").await?;
    let removed = crate::postgres::rows(&client, &statement, &values).await.map_err(refused)?.len();
    if removed != keys.len() {
        return Err(not_found(&client, &there, &values, named, keys.len() > 1, "", "deleted").await);
    }
    Ok(removed)
}

// The query string's keys, named as sent (`id`), as a deactivate says its own; a whole number as its value (`05` is 5), so one
// named twice is told
fn keys_sent(ids: &str, is_number: bool) -> Result<Vec<String>, Failure> {
    let sent: Vec<&str> = ids.split(',').map(str::trim).collect();
    if sent.len() > OBJECT_ID_MAX {
        return Err(Failure::bad_request(format!("'{OBJECT_ID_KEY}' holds 1 to {OBJECT_ID_MAX} values")));
    }
    let mut keys: Vec<String> = Vec::with_capacity(sent.len());
    for value in sent {
        let key = match value.parse::<i64>() {
            _ if value.is_empty() => None,
            Ok(number) if is_number => Some(number.to_string()),
            Err(_) if is_number => None,
            _ => Some(value.to_string()),
        };
        let Some(key) = key else {
            return Err(Failure::bad_request(format!("'{OBJECT_ID_KEY}' is {}, comma separated", if is_number { "whole numbers" } else { "values" })));
        };
        if keys.contains(&key) {
            return Err(Failure::bad_request(format!("'{OBJECT_ID_KEY}' names {key} twice")));
        }
        keys.push(key);
    }
    Ok(keys)
}

// With a project's check (`Allowed`), the rows are counted first (`there`, the write's own condition), so a row missing, not the
// caller's or outside the route's where is refused before the check is asked; the write still counts under its lock.
async fn named_allowed(client: &deadpool_postgres::Object, allowed: &Allowed, there: &str, values: &[(&(dyn tokio_postgres::types::ToSql + Sync), Type)], named: i64, state: &str, done: &str) -> Result<(), Failure> {
    if !allowed.is_written() {
        return Ok(());
    }
    let found = crate::postgres::rows(client, there, values).await.map_err(refused)?.first().map_or(0, |row| row.get::<_, i64>(0));
    if found != named {
        return Err(not_found(client, there, values, named, named > 1, state, done).await);
    }
    allowed.ask().await
}

#[derive(Clone, Copy, PartialEq)]
pub enum Switch {
    Off,
    On,
}

// as text for Postgres to cast; 1 to `OBJECT_ID_MAX`, each of the key's kind, each once
fn keys_given(ids: &[serde_json::Value], is_number: bool) -> Result<Vec<String>, Failure> {
    if ids.is_empty() || ids.len() > OBJECT_ID_MAX {
        return Err(Failure::bad_request(format!("'{OBJECT_ID_KEY}' holds 1 to {OBJECT_ID_MAX} values")));
    }
    let mut keys: Vec<String> = Vec::with_capacity(ids.len());
    for value in ids {
        let key = match value {
            serde_json::Value::Number(number) if number.is_i64() || number.is_u64() => number.to_string(),
            serde_json::Value::String(text) if !is_number && !text.trim().is_empty() => text.clone(),
            _ => return Err(Failure::bad_request(format!("'{OBJECT_ID_KEY}' is a list of {}", if is_number { "whole numbers" } else { "values" }))),
        };
        if keys.contains(&key) {
            return Err(Failure::bad_request(format!("'{OBJECT_ID_KEY}' names {key} twice")));
        }
        keys.push(key);
    }
    Ok(keys)
}

// off: `deactivated_at` now, `deactivated_by_id` caller where present; on: both cleared, on /my only rows the caller deactivated;
// `updated_by_id` = caller. All or nothing: one missing, not the caller's on /my, outside the route's where, or already as wanted changes none
pub async fn switch(app: &AppState, route: &Route, table: &str, ids: &[serde_json::Value], caller: i64, owner: Option<&str>, allowed: &Allowed) -> Result<usize, Failure> {
    let Work::Switch(to) = route.work else { unreachable!("'{}' switches no rows", route.key) };
    let (action, already) = match to {
        Switch::Off => ("deactivated", "already deactivated"),
        Switch::On => ("activated", "not deactivated"),
    };
    let writable = writable(app, route, table, action)?;
    let key = writable.key.as_deref().ok_or_else(|| Failure::bad_request(format!("table '{table}' cannot be {action}")))?;
    let owner = owner_column(route, writable, owner)?;
    let keys = keys_given(ids, Kind::of(&writable.key_datatype) == Kind::Int)?;
    let (now, by, state) = match to {
        Switch::Off => ("now()", "$3::bigint", "IS NULL"),
        Switch::On => ("NULL", "NULL", "IS NOT NULL"),
    };
    let mut sets = vec![format!("\"{DEACTIVATED_AT_COLUMN}\" = {now}")];
    if writable.is_deactivator_set {
        sets.push(format!("\"{DEACTIVATED_BY_COLUMN}\" = {by}"));
    }
    if writable.is_updater_set {
        sets.push(format!("\"{UPDATER_COLUMN}\" = $3::bigint"));
    }
    // a /my activate: the caller's own deactivation only (start requires the column there)
    let by_caller = |alias: &str| if route.tier == Tier::My && to == Switch::On { format!(" AND {alias}.\"{DEACTIVATED_BY_COLUMN}\" = $3::bigint") } else { String::new() };
    let ([within_c, within_t], fixed) = within(writable, ["c", "t"], 3)?;
    let found = |alias: &str| format!("{alias}.\"{key}\" = ANY(($1::text[])::{}[]) AND {alias}.\"{DEACTIVATED_AT_COLUMN}\" {state}{}{}{}", writable.key_datatype, owned_by(owner, alias, "$3::bigint"), by_caller(alias), if alias == "c" { &within_c } else { &within_t });
    // counted as locked: a row changed concurrently makes the count short, so nothing changes
    let statement = format!("UPDATE \"{table}\" AS t SET {} WHERE {} AND (SELECT count(*) FROM (SELECT 1 FROM \"{table}\" c WHERE {} FOR UPDATE) locked) = $2::bigint{} RETURNING 1", sets.join(", "), found("t"), found("c"), caller_noted(writable, "$3::bigint"));
    let named = i64::try_from(keys.len()).unwrap_or(i64::MAX);
    let client = client(app).await?;
    let values = with_within(&[(&keys, Type::TEXT_ARRAY), (&named, Type::INT8), (&caller, Type::INT8)], &fixed);
    let there = format!("SELECT count(*) FROM \"{table}\" c WHERE {}", found("c"));
    let state = format!(" or {already}");
    named_allowed(&client, allowed, &there, &values, named, &state, "changed").await?;
    let changed = crate::postgres::rows(&client, &statement, &values).await.map_err(refused)?.len();
    if changed != keys.len() {
        return Err(not_found(&client, &there, &values, named, keys.len() > 1, &state, "changed").await);
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keys_a_switch_names_are_checked() {
        let given = |ids: serde_json::Value, is_number: bool| keys_given(ids.as_array().expect("a list"), is_number).map_err(|failure| failure.1);
        assert_eq!(given(serde_json::json!([5, 6, 7]), true), Ok(vec!["5".to_string(), "6".to_string(), "7".to_string()]));
        assert_eq!(given(serde_json::json!(["a-1", 2]), false), Ok(vec!["a-1".to_string(), "2".to_string()]));
        let most = format!("'id' holds 1 to {OBJECT_ID_MAX} values");
        assert_eq!(given(serde_json::json!([]), true), Err(most.clone()));
        assert_eq!(given(serde_json::Value::Array((0..=OBJECT_ID_MAX).map(serde_json::Value::from).collect()), true), Err(most));
        assert!(given(serde_json::Value::Array((1..=OBJECT_ID_MAX).map(serde_json::Value::from).collect()), true).is_ok());
        for wrong in [serde_json::json!(["5"]), serde_json::json!([5.5]), serde_json::json!([null]), serde_json::json!([[5]])] {
            assert_eq!(given(wrong, true), Err("'id' is a list of whole numbers".to_string()));
        }
        assert_eq!(given(serde_json::json!([" "]), false), Err("'id' is a list of values".to_string()));
        assert_eq!(given(serde_json::json!([5, 6, 5]), true), Err("'id' names 5 twice".to_string()));
    }

    // A delete's keys: a whole number named twice in two spellings is told as such (before, `5,05` passed and answered 404).
    #[test]
    fn the_keys_a_delete_names_are_checked() {
        let sent = |ids: &str, is_number: bool| keys_sent(ids, is_number).map_err(|failure| failure.1);
        assert_eq!(sent("5, 06,+7", true), Ok(vec!["5".to_string(), "6".to_string(), "7".to_string()]));
        assert_eq!(sent("a-1,05", false), Ok(vec!["a-1".to_string(), "05".to_string()]));
        for twice in ["5,05", "5,+5", "5, 5"] {
            assert_eq!(sent(twice, true), Err("'id' names 5 twice".to_string()), "{twice}");
        }
        assert_eq!(sent("5,x", true), Err("'id' is whole numbers, comma separated".to_string()));
        assert_eq!(sent("a,", false), Err("'id' is values, comma separated".to_string()));
        assert_eq!(sent(&vec!["1"; OBJECT_ID_MAX + 1].join(","), true), Err(format!("'id' holds 1 to {OBJECT_ID_MAX} values")));
    }
}
