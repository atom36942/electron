// A read's relations: each one a subquery in the row's JSON, checked against the tables the route reads.

use serde_json::Value;

use crate::constant::{POSTGRES_NAME_LENGTH_MAX, READ_RELATION_ROWS_DEFAULT, READ_RELATION_ROWS_MAX};
use super::{columns_of, is_aggregated, is_key_name, order_of, Build, Table, Tables};

// Subquery in the row's JSON: still one trip. `to` must lead an index (looked up per row). Key: table name (`_<take>` for numbers) or `as` (needed for two relations to one table).
//   {"table": "users", "from": "created_by_id", "to": "id", "take": "row"}            -> "users": {...} or null
//   {"table": "reading", "from": "id", "to": "sensor_id", "take": "row", "order": "read_at desc"} -> the latest reading
//   {"table": "users", "from": "assignee_id", "to": "id", "take": "row", "as": "assignee"} -> "assignee": {...} or null
//   {"table": "comment", "from": "id", "to": "post_id", "take": "rows", "limit": 5}  -> "comment": [...]
//   {"table": "like", "from": "id", "to": "post_id", "take": "count"}                 -> "like_count": 12
//   {"table": "order", "from": "id", "to": "user_id", "take": "sum", "of": "amount"} -> "order_sum": 99.5
// An export's relation is one CSV column: `row` with one `column` (its value, `users.username` for `assigned_to_id`), or a number; `rows` refused.
pub(super) fn relation(build: &mut Build, table: &Table, tables: &Tables, entry: &Value, owner_place: Option<&str>, is_export: bool) -> Result<(String, String), String> {
    related(build, table, tables, entry, owner_place, is_export).map_err(|error| format!("relation: {error}"))
}

fn related(build: &mut Build, table: &Table, tables: &Tables, entry: &Value, owner_place: Option<&str>, is_export: bool) -> Result<(String, String), String> {
    const FORM: &str = r#"a relation is {"table", "from", "to", "take"}, with "of" for sum, avg, min and max, "limit" for rows, "column" and "order" for row and rows, and "as" to name its key"#;
    let Value::Object(given) = entry else { return Err(FORM.to_string()) };
    if let Some(key) = given.keys().find(|key| !["table", "from", "to", "take", "of", "limit", "column", "order", "as"].contains(&key.as_str())) {
        return Err(format!("'{key}' is not accepted; {FORM}"));
    }
    let text = |key: &str| given.get(key).and_then(Value::as_str);
    let (Some(other_name), Some(from), Some(to), Some(take)) = (text("table"), text("from"), text("to"), text("take")) else { return Err(FORM.to_string()) };
    // each key only where its take reads it: one that would do nothing is refused
    if is_export && take == "rows" {
        return Err("an export's relation is one column of the file: take row (with one column), count, sum, avg, min or max".to_string());
    }
    let fits: &[&str] = match take {
        "row" => &["column", "order", "as"],
        "rows" => &["column", "order", "limit", "as"],
        "count" => &["as"],
        "sum" | "avg" | "min" | "max" => &["of", "as"],
        _ => return Err(format!("take '{take}' is not one of row, rows, count, sum, avg, min, max")),
    };
    if let Some(key) = given.keys().find(|key| !["table", "from", "to", "take"].contains(&key.as_str()) && !fits.contains(&key.as_str())) {
        return Err(format!("'{key}' is not for take '{take}'"));
    }
    let other = tables.get(other_name).ok_or_else(|| format!("table '{other_name}' cannot be read"))?;
    let datatype_of = |table: &Table, column: &str| table.column.iter().find(|(name, _)| name == column).map(|(_, datatype)| datatype.clone()).ok_or_else(|| format!("column '{column}' of '{}' cannot be read", table.name));
    if datatype_of(table, from)? != datatype_of(other, to)? {
        return Err(format!("'{from}' and '{other_name}.{to}' are not of the same datatype"));
    }
    // looked up per row: without an index each page read the other table per row and a few reads held the whole pool
    if !other.found_by.iter().any(|column| column == to) {
        return Err(format!("'{other_name}.{to}' has no index that starts with it, and a relation looks it up once per row: add one to '{other_name}' in schema.json (\"index\": [{{\"method\": \"btree\", \"on\": \"{to}\"}}])"));
    }
    let mut only = other.only.map(|only| format!(" AND {}", only.replace("{t}", "o"))).unwrap_or_default();
    // owned rows: a relation brings only the caller's own
    if let (Some(place), Some(owner)) = (owner_place, other.owner.first()) {
        only.push_str(&format!(" AND {}", owner.condition("o", place)));
    }
    if let Some(fixed) = &other.fixed {
        only.push_str(&format!(" AND {}", build.fixed(fixed, "o")?));
    }
    let joined = format!("FROM \"{other_name}\" o WHERE o.\"{to}\" = t.\"{from}\"{only}");
    // newest first by the key (also for `row`), unless `order` names columns, a read's order (the key ends it). Joined column
    // leads the order though constant: Postgres then uses its index and sorts the few found; key alone walks the whole table backwards.
    if given.get("order").is_some_and(|order| !order.is_string()) {
        return Err("order is text, as a read's: \"created_at desc\"".to_string());
    }
    let ordered = order_of(text("order").unwrap_or_default(), |column| datatype_of(other, column))?;
    let is_ordered = !ordered.is_empty();
    let mut keys: Vec<String> = ordered.iter().map(|(column, is_descending, _)| format!("o.\"{column}\"{}", if *is_descending { " DESC" } else { "" })).collect();
    keys.extend(other.key.iter().filter(|key| !ordered.iter().any(|(column, _, _)| column == *key)).map(|key| format!("o.\"{key}\" DESC")));
    if other.key != [to] || is_ordered {
        keys.insert(0, format!("o.\"{to}\" DESC"));
    }
    let order = if keys.is_empty() { String::new() } else { format!(" ORDER BY {}", keys.join(", ")) };
    let named = |made: String| -> Result<String, String> {
        match given.get("as") {
            // Postgres cuts a longer name: two keys could become one
            None if made.len() > POSTGRES_NAME_LENGTH_MAX => Err(format!("its key '{made}' is over {POSTGRES_NAME_LENGTH_MAX} characters, which Postgres cuts: name it with \"as\"")),
            None => Ok(made),
            Some(Value::String(name)) if is_key_name(name) => Ok(name.clone()),
            Some(_) => Err(format!("'as' is a key name: lowercase letters, digits and _, starting with a letter, {POSTGRES_NAME_LENGTH_MAX} at most")),
        }
    };
    let columns = || -> Result<String, String> {
        let names = columns_of(text("column"), &other.column, |column| format!("column '{column}' of '{other_name}' cannot be read"))?;
        Ok(names.iter().map(|name| format!("o.\"{name}\"")).collect::<Vec<_>>().join(", "))
    };
    match take {
        "row" if is_export => {
            let names = columns_of(text("column"), &other.column, |column| format!("column '{column}' of '{other_name}' cannot be read"))?;
            let [name] = names.as_slice() else { return Err(format!("an export's row relation is one column of the file: name one in \"column\" (\"column\": \"username\"), not {}", names.len())) };
            Ok((named(other_name.to_string())?, format!("(SELECT o.\"{name}\" {joined}{order} LIMIT 1)")))
        }
        "row" => Ok((named(other_name.to_string())?, format!("(SELECT row_to_json(x) FROM (SELECT {} {joined}{order} LIMIT 1) x)", columns()?))),
        "rows" => {
            let limit = match given.get("limit") {
                None => READ_RELATION_ROWS_DEFAULT,
                Some(limit) => limit.as_u64().and_then(|limit| usize::try_from(limit).ok()).filter(|limit| (1..=READ_RELATION_ROWS_MAX).contains(limit)).ok_or_else(|| format!("limit is a number from 1 to {READ_RELATION_ROWS_MAX}"))?,
            };
            Ok((named(other_name.to_string())?, format!("(SELECT coalesce(json_agg(x), '[]'::json) FROM (SELECT {} {joined}{order} LIMIT {limit}) x)", columns()?)))
        }
        "count" => Ok((named(format!("{other_name}_count"))?, format!("(SELECT count(*) {joined})"))),
        _ => {
            let of = text("of").ok_or_else(|| format!("'{take}' needs \"of\", the column it is taken of"))?;
            let datatype = datatype_of(other, of)?;
            if !is_aggregated(&datatype, take) {
                return Err(format!("'{take}' cannot be taken of '{of}', a {datatype} column"));
            }
            Ok((named(format!("{other_name}_{take}"))?, format!("(SELECT {take}(o.\"{of}\") {joined})")))
        }
    }
}
