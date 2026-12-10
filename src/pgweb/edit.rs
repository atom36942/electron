// PgWeb row edits: cell update, row insert, row delete. Each checks the table and column first (`editable`), locks the row and
// compares it with what the page loaded, so a concurrent change is never overwritten.

use serde_json::Value;
use tokio_postgres::types::ToSql;
use deadpool_postgres::GenericClient;
use tokio_postgres::Row;

use super::{flag, ident, pool_error, query_error, query_kept, readable, regclass, sql, text, timed, value_text, Connection, Readable};
use super::grid::{pack, pk_value_read};
use crate::constant::PGWEB_QUERY_TIMEOUT_SEC;

// Shared edit checks' result.
struct Editable {
    pk: String,
    pk_type: String,
    column_type: Option<String>,
}

async fn editable<C: GenericClient>(client: &C, body: &Value, table: &str, column: Option<&str>) -> Result<Editable, String> {
    if flag(body, "is_read_only") {
        return Err("read-only mode: turn it off to change data".to_string());
    }
    let rows = query_kept(
            client,
            &format!("SELECT c.relkind::text, k.pk::text, k.pk_type, {}, a.attidentity::text, a.attgenerated::text
             FROM pg_class c
             LEFT JOIN LATERAL (SELECT pa.attname AS pk, {} AS pk_type
                                FROM pg_index i JOIN pg_attribute pa ON pa.attrelid = i.indrelid AND pa.attnum = i.indkey[0]
                                WHERE i.indrelid = c.oid AND i.indisprimary AND i.indnkeyatts = 1) k ON true
             LEFT JOIN pg_attribute a ON a.attrelid = c.oid AND a.attname = $2::text AND a.attnum > 0 AND NOT a.attisdropped
             WHERE c.oid = $1::text::regclass", sql::cast_type("a.atttypid"), sql::cast_type("pa.atttypid")),
            &[&regclass(table)?, &column],
        )
        .await
        .map_err(query_error)?;
    let Some(row) = rows.first().filter(|row| ["r", "p"].contains(&row.get::<_, String>(0).as_str())) else { return Err("only tables can be changed here".to_string()) };
    let (Some(pk), Some(pk_type)): (Option<String>, Option<String>) = (row.get(1), row.get(2)) else { return Err("this needs a single-column primary key; use the SQL runner".to_string()) };
    let column_type: Option<String> = row.get(3);
    if let Some(column) = column {
        if column_type.is_none() {
            return Err(format!("unknown column: {column}"));
        }
        if column == pk {
            return Err("the primary key column cannot be edited here".to_string());
        }
        if !row.get::<_, Option<String>>(4).unwrap_or_default().is_empty() || !row.get::<_, Option<String>>(5).unwrap_or_default().is_empty() {
            return Err("generated and identity columns cannot be edited".to_string());
        }
    }
    Ok(Editable { pk, pk_type, column_type })
}

// Whole numbers by text (two bigints past 2^53 differ though their f64 is one), other numbers by value; whole numbers past the browser's precision come as text.
fn is_same(loaded: &Value, original: &Value) -> bool {
    match (loaded, original) {
        _ if loaded == original => true,
        (Value::Number(loaded), Value::String(original)) => &loaded.to_string() == original,
        (Value::Number(loaded), Value::Number(original)) if !loaded.is_f64() && !original.is_f64() => loaded.to_string() == original.to_string(),
        (Value::Number(loaded), Value::Number(original)) => loaded.as_f64() == original.as_f64(),
        _ => false,
    }
}

fn row_loaded(readable: &Readable, row: &Row) -> Result<Value, String> {
    let mut out = Vec::new();
    readable.writer.row_object(&mut out, row, &readable.names);
    serde_json::from_slice(&out).map_err(|error| format!("the row could not be read: {error}"))
}

// Returns the updated row. Text cast by Postgres; is_null NULL, is_default default.
// Row locked and cell compared with what the page loaded: a concurrent change is never overwritten.
pub async fn cell_update(connection: &Connection, body: &Value) -> Result<Vec<u8>, String> {
    let (table, column) = (text(body, "table"), text(body, "column"));
    let pk_value = pk_value_read(body)?;
    let (is_null, is_default) = (flag(body, "is_null"), flag(body, "is_default"));
    let mut client = connection.pool.get().await.map_err(pool_error)?;
    let info = editable(&client, body, table, Some(column)).await?;
    let (table_sql, column_sql, pk_sql) = (regclass(table)?, ident(column)?, ident(&info.pk)?);
    let (pk_type, column_type) = (&info.pk_type, info.column_type.as_deref().unwrap_or_default());
    let cancel = client.cancel_token();
    let transaction = client.transaction().await.map_err(query_error)?;
    let out = timed(cancel, PGWEB_QUERY_TIMEOUT_SEC, async {
        let current = readable(&transaction, &format!("SELECT {column_sql} AS value FROM {table_sql} WHERE {pk_sql} = ($1::text)::{pk_type} FOR UPDATE")).await.map_err(query_error)?;
        let Some(current_row) = transaction.query_opt(&current.statement, &[&pk_value]).await.map_err(query_error)? else {
            return Err("row not found: it was deleted or its key changed; reload the rows".to_string());
        };
        if !is_same(&row_loaded(&current, &current_row)?["value"], body.get("original").unwrap_or(&Value::Null)) {
            return Err("this cell changed since the rows were loaded; reload and try again".to_string());
        }
        let set_sql = if is_null { "NULL".to_string() } else if is_default { "DEFAULT".to_string() } else { format!("($2::text)::{column_type}") };
        let value = body.get("value").map(value_text).unwrap_or_default();
        let parameters: Vec<&(dyn ToSql + Sync)> = if is_null || is_default { vec![&pk_value] } else { vec![&pk_value, &value] };
        let updated = readable(&transaction, &format!("UPDATE {table_sql} SET {column_sql} = {set_sql} WHERE {pk_sql} = ($1::text)::{pk_type} RETURNING *")).await.map_err(query_error)?;
        let rows = transaction.query(&updated.statement, &parameters).await.map_err(query_error)?;
        if rows.len() != 1 {
            return Err(format!("expected to change 1 row, would change {}; nothing was saved", rows.len()));
        }
        Ok(pack(&updated, &rows))
    })
    .await?;
    transaction.commit().await.map_err(query_error)?;
    Ok(out)
}

// Returns the row. `values` {column: text|null}; omitted columns get defaults.
pub async fn row_insert(connection: &Connection, body: &Value) -> Result<Vec<u8>, String> {
    if flag(body, "is_read_only") {
        return Err("read-only mode: turn it off to change data".to_string());
    }
    let table = text(body, "table");
    let empty = serde_json::Map::new();
    let values = match body.get("values") {
        None | Some(Value::Null) => &empty,
        Some(Value::Object(values)) => values,
        Some(_) => return Err("values must be an object of column: value".to_string()),
    };
    let client = connection.pool.get().await.map_err(pool_error)?;
    let catalog = query_kept(
            &client,
            &format!("SELECT c.relkind::text, a.attname::text, {}, a.attidentity::text, a.attgenerated::text
             FROM pg_class c LEFT JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped
             WHERE c.oid = $1::text::regclass", sql::cast_type("a.atttypid")),
            &[&regclass(table)?],
        )
        .await
        .map_err(query_error)?;
    if !catalog.first().is_some_and(|row| ["r", "p"].contains(&row.get::<_, String>(0).as_str())) {
        return Err("rows can be created only in tables".to_string());
    }
    let mut names = Vec::new();
    let mut casts = Vec::new();
    let mut arguments: Vec<Option<String>> = Vec::new();
    for (column, value) in values {
        let Some(row) = catalog.iter().find(|row| row.get::<_, Option<String>>(1).as_deref() == Some(column)) else { return Err(format!("unknown column: {column}")) };
        if !row.get::<_, Option<String>>(4).unwrap_or_default().is_empty() || row.get::<_, Option<String>>(3).as_deref() == Some("a") {
            return Err(format!("{column} is filled by the database and cannot be set"));
        }
        names.push(ident(column)?);
        arguments.push(if value.is_null() { None } else { Some(value_text(value)) });
        casts.push(format!("(${}::text)::{}", arguments.len(), row.get::<_, String>(2)));
    }
    let sql = if names.is_empty() { format!("INSERT INTO {} DEFAULT VALUES RETURNING *", regclass(table)?) } else { format!("INSERT INTO {} ({}) VALUES ({}) RETURNING *", regclass(table)?, names.join(", "), casts.join(", ")) };
    let parameters: Vec<&(dyn ToSql + Sync)> = arguments.iter().map(|argument| argument as &(dyn ToSql + Sync)).collect();
    timed(client.cancel_token(), PGWEB_QUERY_TIMEOUT_SEC, async {
        let inserted = readable(&client, &sql).await.map_err(query_error)?;
        let rows = client.query(&inserted.statement, &parameters).await.map_err(query_error)?;
        Ok(pack(&inserted, &rows))
    })
    .await
}

// Only if it still matches `original` ({column: value}); locked first; changed meanwhile: refused.
pub async fn row_delete(connection: &Connection, body: &Value) -> Result<Vec<u8>, String> {
    let table = text(body, "table");
    let pk_value = pk_value_read(body)?;
    let mut client = connection.pool.get().await.map_err(pool_error)?;
    let info = editable(&client, body, table, None).await?;
    let Some(original) = body.get("original").and_then(Value::as_object).filter(|original| !original.is_empty()) else {
        return Err("the row as shown is required, to check it did not change".to_string());
    };
    let (table_sql, pk_sql, pk_type) = (regclass(table)?, ident(&info.pk)?, &info.pk_type);
    let cancel = client.cancel_token();
    let transaction = client.transaction().await.map_err(query_error)?;
    timed(cancel, PGWEB_QUERY_TIMEOUT_SEC, async {
        let current = readable(&transaction, &format!("SELECT * FROM {table_sql} WHERE {pk_sql} = ($1::text)::{pk_type} FOR UPDATE")).await.map_err(query_error)?;
        let Some(current_row) = transaction.query_opt(&current.statement, &[&pk_value]).await.map_err(query_error)? else {
            return Err("row not found: it was already deleted or its key changed; reload the rows".to_string());
        };
        let loaded = row_loaded(&current, &current_row)?;
        let loaded = loaded.as_object().expect("a row is an object");
        if loaded.len() != original.len() || !loaded.iter().all(|(column, value)| original.get(column).is_some_and(|shown| is_same(value, shown))) {
            return Err("this row changed since it was loaded; reload and try again".to_string());
        }
        let deleted = transaction.execute(&format!("DELETE FROM {table_sql} WHERE {pk_sql} = ($1::text)::{pk_type}"), &[&pk_value]).await.map_err(query_error)?;
        if deleted != 1 {
            return Err(format!("expected to delete 1 row, would delete {deleted}; nothing was deleted"));
        }
        Ok(())
    })
    .await?;
    transaction.commit().await.map_err(query_error)?;
    Ok(b"{\"deleted\":1}".to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn values_compare_as_the_page_saw_them() {
        assert!(is_same(&json!("a"), &json!("a")));
        assert!(is_same(&json!(5), &json!(5.0)));
        assert!(is_same(&json!(5), &json!("5")));
        assert!(is_same(&Value::Null, &Value::Null));
        assert!(!is_same(&json!("5"), &json!(5)));
        assert!(!is_same(&json!(true), &json!(1)));
        assert!(!is_same(&json!("a"), &Value::Null));
        // a bigint changed past 2^53 is a change
        assert!(!is_same(&json!(9007199254740993_i64), &json!(9007199254740992_i64)));
        assert!(is_same(&json!(9007199254740993_i64), &json!(9007199254740993_i64)));
    }
}
