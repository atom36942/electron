// PgWeb's table grid: one page of a table's rows with paging and filters, one whole row, and the
// three edits (change a cell, add a row, delete a row). Only tables of the public schema; every
// name is quoted and every value is sent as a parameter.

use std::time::Instant;

use serde_json::{json, Value};
use tokio_postgres::types::{ToSql, Type};
use deadpool_postgres::GenericClient;
use tokio_postgres::Row;

use crate::function::encode::{self, Raw};
use super::{flag, flag_or, ident, is_latest_first, lock, pool_error, query_error, query_kept, readable, regclass, text, timed, value_text, Connection, Readable, Table};
use crate::constant::{PGWEB_CUT_BYTES, PGWEB_CUT_PREVIEW_CHARS, PGWEB_FILTER_MAX, PGWEB_FILTER_OPERATOR, PGWEB_PAGE_ROWS, PGWEB_PAGE_ROWS_MAX, PGWEB_QUERY_TIMEOUT_SEC};

const UNDEFINED_COLUMN: &str = "42703";

// One page of a table: {"cols", "rows", "after", "ms"[, "cut"][, "meta"]}, ordered by the
// single-column primary key and paged after a cursor, never OFFSET. `is_meta` adds the grid's
// metadata (columns, key, size); a table opened before reads it and its rows at the same time.
pub async fn rows(connection: &Connection, body: &Value) -> Result<Vec<u8>, String> {
    let table = text(body, "table");
    if table.is_empty() {
        return Err("table is required".to_string());
    }
    let asked_pk = Some(text(body, "pk")).filter(|pk| !pk.is_empty());
    let is_desc = flag(body, "is_desc");
    if !flag(body, "is_meta") {
        let mut out = page(connection, body, table, asked_pk, is_desc).await?;
        out.push(b'}');
        return Ok(out);
    }
    // The key and direction of the first page: a table keyed by a whole-number id opens newest first.
    let plan = |known: &Table| (asked_pk.map(str::to_string).or_else(|| known.pk.clone()), if known.is_latest_first && asked_pk.is_none() { true } else { is_desc });
    let known = lock(&connection.tables).get(table).cloned();
    let guess = known.as_ref().map(plan);
    let (meta, guessed_page) = match &guess {
        Some((pk, is_desc)) => {
            let (meta, guessed_page) = tokio::join!(meta_read(connection, table), page(connection, body, table, pk.as_deref(), *is_desc));
            (meta?, Some(guessed_page))
        }
        None => (meta_read(connection, table).await?, None),
    };
    let actual = Table { pk: meta.pk.clone(), is_latest_first: meta.is_latest_first, types: Some(meta.types.clone()) };
    lock(&connection.tables).insert(table.to_string(), actual.clone());
    let mut out = match guessed_page {
        Some(Ok(out)) if guess == Some(plan(&actual)) => out,
        // the remembered key was out of date (or the table is new here): read the page with the real one
        _ => {
            let (pk, is_desc) = plan(&actual);
            page(connection, body, table, pk.as_deref(), is_desc).await?
        }
    };
    out.extend_from_slice(b",\"meta\":");
    out.extend_from_slice(meta.json.to_string().as_bytes());
    out.push(b'}');
    Ok(out)
}

struct Meta {
    json: Value,
    pk: Option<String>,
    is_latest_first: bool,
    types: Vec<(String, String)>,
}

async fn meta_read(connection: &Connection, table: &str) -> Result<Meta, String> {
    let client = connection.pool.get().await.map_err(pool_error)?;
    let rows = query_kept(
            &client,
            "SELECT a.attnum AS position, a.attname::text AS name, format_type(a.atttypid, a.atttypmod) AS type,
                    NOT a.attnotnull AS nullable,
                    pg_get_expr(d.adbin, d.adrelid) AS default_value,
                    (SELECT string_agg(k.label, ', ' ORDER BY k.rank)
                     FROM (SELECT DISTINCT
                                  CASE con.contype WHEN 'p' THEN 'Primary' WHEN 'f' THEN 'Foreign' WHEN 'u' THEN 'Unique' END AS label,
                                  CASE con.contype WHEN 'p' THEN 1 WHEN 'f' THEN 2 WHEN 'u' THEN 3 END AS rank
                           FROM pg_constraint con
                           WHERE con.conrelid = c.oid AND a.attnum = ANY(con.conkey) AND con.contype IN ('p','f','u')) k) AS key_type,
                    CASE a.attidentity WHEN 'a' THEN 'Identity always' WHEN 'd' THEN 'Identity by default'
                      ELSE CASE WHEN a.attgenerated <> '' THEN pg_get_expr(d.adbin, d.adrelid) END END AS generated,
                    (SELECT pa.attname::text FROM pg_index i JOIN pg_attribute pa ON pa.attrelid = i.indrelid AND pa.attnum = ANY(i.indkey)
                     WHERE i.indrelid = a.attrelid AND i.indisprimary AND i.indnkeyatts = 1
                     ORDER BY array_position(i.indkey::smallint[], pa.attnum) LIMIT 1) AS pk,
                    to_char((c.relpages::bigint * 8192)/1048576.0, CASE WHEN (c.relpages::bigint * 8192) < 10485760 THEN 'FM999,999,990.00' ELSE 'FM999,999,990.0' END) || ' MB' AS total_size, c.reltuples::bigint AS estimated_rows,
                    (SELECT array_agg(t.tgname::text ORDER BY t.tgname) FROM pg_trigger t
                     WHERE t.tgrelid = c.oid AND NOT t.tgisinternal AND t.tgenabled <> 'D' AND (t.tgtype & 4) <> 0) AS insert_triggers
             FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid
             LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum
             WHERE a.attrelid = $1::text::regclass AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum",
            &[&regclass(table)?],
        )
        .await
        .map_err(query_error)?;
    let columns: Vec<Value> = rows
        .iter()
        .map(|row| json!({"position": row.get::<_, i16>(0), "name": row.get::<_, String>(1), "type": row.get::<_, String>(2), "key_type": row.get::<_, Option<String>>(5), "nullable": row.get::<_, bool>(3), "default_value": row.get::<_, Option<String>>(4), "generated": row.get::<_, Option<String>>(6)}))
        .collect();
    let types: Vec<(String, String)> = rows.iter().map(|row| (row.get(1), row.get(2))).collect();
    let pk: Option<String> = rows.first().and_then(|row| row.get(7));
    let pk_type = types.iter().find(|(name, _)| Some(name) == pk.as_ref()).map(|(_, kind)| kind.as_str()).unwrap_or_default();
    let is_latest_first = is_latest_first(pk.as_deref(), pk_type);
    // Postgres's own estimate of the rows (kept by VACUUM and ANALYZE): instant at any size; null before the table was first analyzed
    let estimated_rows = rows.first().map(|row| row.get::<_, i64>(9)).filter(|count| *count >= 0);
    let json = json!({
        "columns": columns, "pk": pk, "latest_first": is_latest_first,
        "stats": {"total_size": rows.first().map_or("0 bytes".to_string(), |row| row.get(8)), "estimated_rows": estimated_rows},
        "insert_triggers": rows.first().and_then(|row| row.get::<_, Option<Vec<String>>>(10)).unwrap_or_default(),
    });
    Ok(Meta { json, pk, is_latest_first, types })
}

// The full type of a table's column ("numeric(10,2)"), or None when the table has no such column.
async fn column_type<C: GenericClient>(client: &C, known: Option<&Vec<(String, String)>>, table: &str, column: &str) -> Result<Option<String>, String> {
    if let Some(types) = known {
        return Ok(types.iter().find(|(name, _)| name == column).map(|(_, kind)| kind.clone()));
    }
    let rows = query_kept(client, "SELECT format_type(atttypid, atttypmod) FROM pg_attribute WHERE attrelid = $1::text::regclass AND attname = $2::text AND attnum > 0 AND NOT attisdropped", &[&regclass(table)?, &column])
        .await
        .map_err(query_error)?;
    Ok(rows.first().map(|row| row.get(0)))
}

// One page, as JSON without its closing brace so the caller can add to it.
async fn page(connection: &Connection, body: &Value, table: &str, pk: Option<&str>, is_desc: bool) -> Result<Vec<u8>, String> {
    let limit = body.get("limit").and_then(Value::as_i64).filter(|limit| *limit != 0).unwrap_or(PGWEB_PAGE_ROWS).clamp(1, PGWEB_PAGE_ROWS_MAX) as usize;
    let client = connection.pool.get().await.map_err(pool_error)?;
    let types = lock(&connection.tables).get(table).and_then(|known| known.types.clone());
    let query = page_query(&client, body, table, pk, is_desc, types.as_ref(), limit).await?;
    let started = Instant::now();
    let (readable, rows, cuttable) = page_read(connection, &client, table, query).await?;
    let ms = (started.elapsed().as_secs_f64() * 10_000.0).round() / 10.0;
    page_pack(readable, &rows, &cuttable, pk, limit, ms)
}

// A page's statement before it runs: the columns read, from where (cursor, filters, order,
// limit), its values, and which columns come as a preview measured in SQL (`cuttable`: the
// column's place, its name, how it is measured).
struct PageQuery {
    select_sql: String,
    from_sql: String,
    arguments: Vec<String>,
    cuttable: Vec<(usize, String, &'static str)>,
}

async fn page_query(client: &deadpool_postgres::Object, body: &Value, table: &str, pk: Option<&str>, is_desc: bool, types: Option<&Vec<(String, String)>>, limit: usize) -> Result<PageQuery, String> {
    let mut arguments: Vec<String> = Vec::new();
    let mut clauses: Vec<String> = Vec::new();

    // the key and the cursor
    let pk_type = match pk {
        Some(pk) => Some(column_type(client, types, table, pk).await?.ok_or_else(|| format!("unknown primary key column: {pk}"))?),
        None => None,
    };
    if let Some(cursor) = after_read(body.get("after"))? {
        let (Some(pk), Some(pk_type)) = (pk, &pk_type) else { return Err("paging needs a single-column primary key".to_string()) };
        arguments.push(cursor);
        clauses.push(format!("{} {} (${}::text)::{pk_type}", ident(pk)?, if is_desc { "<" } else { ">" }, arguments.len()));
    }

    // the filters: all of them (and) or any of them (or)
    if let Some(filters) = body.get("filters").filter(|filters| !filters.is_null()) {
        let filters = filters.as_array().filter(|filters| filters.len() <= PGWEB_FILTER_MAX).ok_or_else(|| format!("filters: a list of at most {PGWEB_FILTER_MAX} conditions"))?;
        let join = Some(text(body, "filter_join").to_lowercase()).filter(|join| !join.is_empty()).unwrap_or_else(|| "and".to_string());
        if join != "and" && join != "or" {
            return Err("filter_join must be and or or".to_string());
        }
        let mut conditions = Vec::new();
        for filter in filters {
            let column = text(filter, "col");
            let operator = Some(text(filter, "op").to_uppercase()).filter(|operator| !operator.is_empty()).unwrap_or_else(|| "=".to_string());
            if !PGWEB_FILTER_OPERATOR.contains(&operator.as_str()) {
                return Err("invalid filter operator".to_string());
            }
            let filter_type = if column.is_empty() { None } else { column_type(client, types, table, column).await? };
            let filter_type = filter_type.ok_or_else(|| format!("unknown filter column: {column}"))?;
            let column_sql = ident(column)?;
            if operator.starts_with("IS ") {
                conditions.push(format!("{column_sql} {operator}"));
                continue;
            }
            arguments.push(filter.get("value").map(value_text).unwrap_or_default());
            let number = arguments.len();
            // LIKE compares any column as text (uuid, json, arrays, enums, dates)
            conditions.push(if operator.ends_with("LIKE") {
                format!("{column_sql}{} {operator} ${number}::text", if is_text_type(&filter_type) { "" } else { "::text" })
            } else {
                format!("{column_sql} {operator} (${number}::text)::{filter_type}")
            });
        }
        if !conditions.is_empty() {
            clauses.push(format!("({})", conditions.join(&format!(" {} ", join.to_uppercase()))));
        }
    }
    let where_sql = if clauses.is_empty() { String::new() } else { format!(" WHERE {}", clauses.join(" AND ")) };
    let order_sql = match pk {
        Some(pk) => format!(" ORDER BY {} {}", ident(pk)?, if is_desc { "DESC" } else { "ASC" }),
        None => String::new(),
    };
    let from_sql = format!(" FROM {}{where_sql}{order_sql} LIMIT {}", regclass(table)?, limit + 1);

    // With a key and known column types, a value over PGWEB_CUT_BYTES comes as a preview measured
    // in SQL, so a page of large json or text stays small; the page reads the whole row when needed.
    let cuttable: Vec<(usize, String, &str)> = match (types, pk) {
        (Some(types), Some(pk)) => types.iter().enumerate().filter(|(_, (name, _))| name != pk).filter_map(|(index, (name, kind))| cut_measure(kind).map(|measure| (index, name.clone(), measure))).collect(),
        _ => Vec::new(),
    };
    let select_sql = match types {
        Some(types) if !cuttable.is_empty() => {
            let mut selected = Vec::new();
            for (name, _) in types {
                let column_sql = ident(name)?;
                selected.push(match cuttable.iter().find(|(_, cut_name, _)| cut_name == name) {
                    Some((_, _, measure)) => format!("CASE WHEN {measure}({column_sql}) > {PGWEB_CUT_BYTES} THEN NULL ELSE {column_sql} END AS {column_sql}"),
                    None => column_sql,
                });
            }
            for (index, name, measure) in &cuttable {
                let column_sql = ident(name)?;
                selected.push(format!("CASE WHEN {measure}({column_sql}) > {PGWEB_CUT_BYTES} THEN left({column_sql}::text, {PGWEB_CUT_PREVIEW_CHARS}) END AS \"__pgweb_cut_{index}\""));
            }
            selected.join(", ")
        }
        _ => "*".to_string(),
    };
    Ok(PageQuery { select_sql, from_sql, arguments, cuttable })
}

// The page's rows, stopped past PGWEB_QUERY_TIMEOUT_SEC; a table whose columns changed since its
// types were read is read whole once, and its long values cut after reading.
async fn page_read(connection: &Connection, client: &deadpool_postgres::Object, table: &str, query: PageQuery) -> Result<(Readable, Vec<Row>, Vec<(usize, String, &'static str)>), String> {
    let PageQuery { select_sql, from_sql, arguments, cuttable } = query;
    let parameters: Vec<&(dyn ToSql + Sync)> = arguments.iter().map(|argument| argument as &(dyn ToSql + Sync)).collect();
    let read = |select_sql: String| {
        let (parameters, from_sql) = (&parameters, &from_sql);
        async move {
            let readable = readable(client, &format!("SELECT {select_sql}{from_sql}")).await?;
            let rows = client.query(&readable.statement, parameters).await?;
            Ok::<_, tokio_postgres::Error>((readable, rows))
        }
    };
    let cancel = client.cancel_token();
    timed(cancel, PGWEB_QUERY_TIMEOUT_SEC, async {
        match read(select_sql.clone()).await {
            Ok((readable, rows)) => Ok((readable, rows, cuttable)),
            // a column changed since the types were read: read every column and cut after reading
            Err(error) if select_sql != "*" && error.code().map(|code| code.code()) == Some(UNDEFINED_COLUMN) => {
                if let Some(known) = lock(&connection.tables).get_mut(table) {
                    known.types = None;
                }
                read("*".to_string()).await.map(|(readable, rows)| (readable, rows, Vec::new())).map_err(query_error)
            }
            Err(error) => Err(query_error(error)),
        }
    })
    .await
}

// The page as JSON for the grid: its columns, its rows (a long value as a preview, named in
// `cut`), the cursor of the next page and how long the read took.
fn page_pack(readable: Readable, rows: &[Row], cuttable: &[(usize, String, &'static str)], pk: Option<&str>, limit: usize, ms: f64) -> Result<Vec<u8>, String> {
    let Readable { statement, writer, names } = readable;
    let shown = &rows[..rows.len().min(limit)];
    let column_count = names.len() - cuttable.len();
    let mut out = b"{\"cols\":".to_vec();
    out.extend_from_slice(json!(names[..column_count]).to_string().as_bytes());
    out.extend_from_slice(b",\"rows\":[");
    let mut cut: Vec<[usize; 2]> = Vec::new();
    for (row_index, row) in shown.iter().enumerate() {
        if row_index > 0 {
            out.push(b',');
        }
        out.push(b'[');
        for column_index in 0..column_count {
            if column_index > 0 {
                out.push(b',');
            }
            // the preview read in SQL, or (before the types are known) a long value cut here
            let preview_column = cuttable.iter().position(|(index, _, _)| *index == column_index).map(|position| column_count + position);
            let preview = match preview_column {
                Some(preview_column) => row.get::<_, Raw>(preview_column).0.map(|raw| raw.to_vec()),
                None if pk.is_some() && cuttable.is_empty() => long_text(row, column_index, statement.columns()[column_index].type_()),
                None => None,
            };
            match preview {
                Some(preview) => {
                    encode::string(&mut out, &preview);
                    cut.push([row_index, column_index]);
                }
                None => writer.cell(&mut out, row, column_index),
            }
        }
        out.push(b']');
    }
    out.push(b']');
    if !cut.is_empty() {
        out.extend_from_slice(b",\"cut\":");
        out.extend_from_slice(json!(cut).to_string().as_bytes());
    }
    // The cursor of the next page: the key of this page's last row, when one more row was read.
    let after = match (pk, rows.len() > limit) {
        (Some(pk), true) => {
            let pk_index = names.iter().position(|name| name == pk).ok_or_else(|| format!("unknown primary key column: {pk}"))?;
            let mut cell = Vec::new();
            writer.cell(&mut cell, &rows[limit - 1], pk_index);
            let key: Value = serde_json::from_slice(&cell).map_err(|error| format!("the key could not be read: {error}"))?;
            json!(json!([value_text(&key)]).to_string())
        }
        _ => Value::Null,
    };
    out.extend_from_slice(format!(",\"after\":{after},\"ms\":{ms}").as_bytes());
    Ok(out)
}

// The cursor the page sent back: the JSON text of a one-item list, or that list itself.
fn after_read(after: Option<&Value>) -> Result<Option<String>, String> {
    let invalid = || "after does not belong to this list: start from the first page".to_string();
    let list = match after {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(text)) if text.is_empty() => return Ok(None),
        Some(Value::String(text)) => serde_json::from_str::<Value>(text).map_err(|_| invalid())?,
        Some(other) => other.clone(),
    };
    match list.as_array().map(Vec::as_slice) {
        Some([Value::Null]) => Ok(None),
        Some([key @ (Value::String(_) | Value::Number(_))]) => Ok(Some(value_text(key))),
        _ => Err(invalid()),
    }
}

// text, citext, character and character varying compare with LIKE as they are.
fn is_text_type(kind: &str) -> bool {
    let base = match kind.rsplit_once('(') {
        Some((base, length)) if length.strip_suffix(')').is_some_and(|digits| !digits.is_empty() && digits.chars().all(|digit| digit.is_ascii_digit())) => base,
        _ => kind,
    };
    ["text", "citext", "character", "character varying"].contains(&base)
}

// How a column's size is measured without reading the value; None for a column that is never cut.
fn cut_measure(kind: &str) -> Option<&'static str> {
    let kind = kind.to_lowercase();
    if kind == "text" || kind.starts_with("character varying") {
        Some("octet_length")
    } else if ["json", "jsonb", "xml"].contains(&kind.as_str()) {
        Some("pg_column_size")
    } else {
        None
    }
}

// The preview of a text or json value too long for the grid, or None when it fits.
fn long_text(row: &Row, index: usize, type_: &Type) -> Option<Vec<u8>> {
    if ![Type::TEXT, Type::VARCHAR, Type::JSON, Type::JSONB, Type::XML].contains(type_) {
        return None;
    }
    let raw = row.get::<_, Raw>(index).0.filter(|raw| raw.len() > PGWEB_CUT_BYTES)?;
    let text = String::from_utf8_lossy(if *type_ == Type::JSONB { &raw[1..] } else { raw });
    Some(text.chars().take(PGWEB_CUT_PREVIEW_CHARS).collect::<String>().into_bytes())
}

// {"cols", "rows"} of rows already read.
fn pack(readable: &Readable, rows: &[Row]) -> Vec<u8> {
    let mut out = b"{\"cols\":".to_vec();
    out.extend_from_slice(json!(readable.names).to_string().as_bytes());
    out.extend_from_slice(b",\"rows\":[");
    for (index, row) in rows.iter().enumerate() {
        if index > 0 {
            out.push(b',');
        }
        readable.writer.row_array(&mut out, row, readable.names.len());
    }
    out.extend_from_slice(b"]}");
    out
}

// The key of the row an edit is about: a number or text, never empty.
fn pk_value_read(body: &Value) -> Result<String, String> {
    match body.get("pk_value") {
        Some(value @ (Value::String(_) | Value::Number(_))) if !value_text(value).is_empty() => Ok(value_text(value)),
        _ => Err("primary key value is required".to_string()),
    }
}

// One whole row, found by its key: the grid's row when some of its values came as a preview.
pub async fn row(connection: &Connection, body: &Value) -> Result<Vec<u8>, String> {
    let (table, pk) = (text(body, "table"), text(body, "pk"));
    if table.is_empty() || pk.is_empty() {
        return Err("table and pk are required".to_string());
    }
    let pk_value = pk_value_read(body)?;
    let client = connection.pool.get().await.map_err(pool_error)?;
    let types = lock(&connection.tables).get(table).and_then(|known| known.types.clone());
    let pk_type = column_type(&client, types.as_ref(), table, pk).await?.ok_or_else(|| format!("unknown primary key column: {pk}"))?;
    let readable = readable(&client, &format!("SELECT * FROM {} WHERE {} = ($1::text)::{pk_type}", regclass(table)?, ident(pk)?)).await.map_err(query_error)?;
    let rows = client.query(&readable.statement, &[&pk_value]).await.map_err(query_error)?;
    Ok(pack(&readable, &rows))
}

// What an edit needs to know about its table and column, after the checks every edit shares.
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
            "SELECT c.relkind::text, k.pk::text, k.pk_type, format_type(a.atttypid, a.atttypmod), a.attidentity::text, a.attgenerated::text
             FROM pg_class c
             LEFT JOIN LATERAL (SELECT pa.attname AS pk, format_type(pa.atttypid, pa.atttypmod) AS pk_type
                                FROM pg_index i JOIN pg_attribute pa ON pa.attrelid = i.indrelid AND pa.attnum = i.indkey[0]
                                WHERE i.indrelid = c.oid AND i.indisprimary AND i.indnkeyatts = 1) k ON true
             LEFT JOIN pg_attribute a ON a.attrelid = c.oid AND a.attname = $2::text AND a.attnum > 0 AND NOT a.attisdropped
             WHERE c.oid = $1::text::regclass",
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

// users.password as it is stored: with "hash" on (the page's default) the text typed is the
// password and is hashed as login expects it; with it off the text must already be a hash, for
// moving a user between databases. A plain password is never stored. `None`: store the value as it is.
fn password_stored(table: &str, column: &str, value: Option<&Value>, is_hash: bool) -> Result<Option<String>, String> {
    let text = value.map(value_text).unwrap_or_default();
    if table != "users" || column != "password" || text.is_empty() {
        return Ok(None);
    }
    if is_hash {
        return crate::function::users::password_hash(&text).map(Some);
    }
    if !text.starts_with("$argon2") {
        return Err("with hashing off, paste an existing argon2 hash ($argon2…); a plain password is never stored".to_string());
    }
    Ok(None)
}

// A value as the page received it against what the page sent back: numbers by value, a whole
// number beyond the browser's limit by its text.
fn is_same(loaded: &Value, original: &Value) -> bool {
    match (loaded, original) {
        _ if loaded == original => true,
        (Value::Number(loaded), Value::String(original)) => &loaded.to_string() == original,
        (Value::Number(loaded), Value::Number(original)) => loaded.as_f64() == original.as_f64(),
        _ => false,
    }
}

// The row as the page would have received it: {column: value}.
fn row_loaded(readable: &Readable, row: &Row) -> Result<Value, String> {
    let mut out = Vec::new();
    readable.writer.row_object(&mut out, row, &readable.names);
    serde_json::from_slice(&out).map_err(|error| format!("the row could not be read: {error}"))
}

// Changes one cell and returns the updated row. The value is text that Postgres converts to the
// column's type; is_null sets NULL, is_default the column's default. The row is locked and the
// cell compared with the value the page loaded, so a change made meanwhile is never overwritten.
pub async fn cell_update(connection: &Connection, body: &Value) -> Result<Vec<u8>, String> {
    let (table, column) = (text(body, "table"), text(body, "column"));
    let pk_value = pk_value_read(body)?;
    let (is_null, is_default) = (flag(body, "is_null"), flag(body, "is_default"));
    let hashed = if is_null || is_default { None } else { password_stored(table, column, body.get("value"), flag_or(body, "is_hash", true))? };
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
        let value = hashed.unwrap_or_else(|| body.get("value").map(value_text).unwrap_or_default());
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

// Adds one row and returns it. `values` is {column: text or null}: Postgres converts each text to
// the column's type, null is NULL, and a column left out gets its default.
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
            "SELECT c.relkind::text, a.attname::text, format_type(a.atttypid, a.atttypmod), a.attidentity::text, a.attgenerated::text
             FROM pg_class c LEFT JOIN pg_attribute a ON a.attrelid = c.oid AND a.attnum > 0 AND NOT a.attisdropped
             WHERE c.oid = $1::text::regclass",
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
        let hashed = password_stored(table, column, Some(value), flag_or(body, "is_hash", true))?;
        names.push(ident(column)?);
        arguments.push(if value.is_null() { None } else { Some(hashed.unwrap_or_else(|| value_text(value))) });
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

// Deletes one row, found by its key, only if it still matches the row the page showed
// (`original`: {column: value}). The row is locked first; a row changed meanwhile is refused.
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

    #[test]
    fn cursor_is_one_key() {
        assert_eq!(after_read(None), Ok(None));
        assert_eq!(after_read(Some(&json!(""))), Ok(None));
        assert_eq!(after_read(Some(&json!("[\"41\"]"))), Ok(Some("41".to_string())));
        assert_eq!(after_read(Some(&json!([41]))), Ok(Some("41".to_string())));
        assert!(after_read(Some(&json!("[1, 2]"))).is_err());
        assert!(after_read(Some(&json!("not json"))).is_err());
        assert!(after_read(Some(&json!([true]))).is_err());
    }

    #[test]
    fn text_types_and_cut_measures() {
        assert!(is_text_type("text") && is_text_type("character varying(50)") && is_text_type("character(3)") && is_text_type("citext"));
        assert!(!is_text_type("uuid") && !is_text_type("numeric(10,2)") && !is_text_type("text[]"));
        assert_eq!(cut_measure("text"), Some("octet_length"));
        assert_eq!(cut_measure("character varying(20)"), Some("octet_length"));
        assert_eq!(cut_measure("jsonb"), Some("pg_column_size"));
        assert_eq!(cut_measure("bigint"), None);
    }

    #[test]
    fn values_compare_as_the_page_saw_them() {
        assert!(is_same(&json!("a"), &json!("a")));
        assert!(is_same(&json!(5), &json!(5.0)));
        assert!(is_same(&json!(5), &json!("5")));
        assert!(is_same(&Value::Null, &Value::Null));
        assert!(!is_same(&json!("5"), &json!(5)));
        assert!(!is_same(&json!(true), &json!(1)));
        assert!(!is_same(&json!("a"), &Value::Null));
    }

    #[test]
    fn a_plain_password_is_never_stored() {
        // another table, another column: stored as typed
        assert_eq!(password_stored("jobseeker", "password", Some(&json!("secret")), true), Ok(None));
        assert_eq!(password_stored("users", "name", Some(&json!("secret")), true), Ok(None));
        // users.password with hashing on: the hash of what was typed, which login accepts
        let hash = password_stored("users", "password", Some(&json!("secret-password")), true).unwrap().expect("a hash");
        assert!(hash.starts_with("$argon2id$") && crate::function::users::password_is("secret-password", &hash));
        // with hashing off: only a value that already is a hash
        assert!(password_stored("users", "password", Some(&json!("secret")), false).is_err());
        assert_eq!(password_stored("users", "password", Some(&json!("$argon2id$v=19$abc")), false), Ok(None));
    }
}
