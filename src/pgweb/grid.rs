// PgWeb table grid: a page, an exact count, a whole row (edits: `edit.rs`). Public schema only; names quoted, values as parameters,
// each cast to its column's type without length (`sql::cast_type`), so the column's own assignment checks it.

use std::time::Instant;

use serde_json::{json, Value};
use tokio_postgres::types::{ToSql, Type};
use deadpool_postgres::GenericClient;
use tokio_postgres::Row;

use crate::function::encode::{self, Raw};
use super::{flag, ident, is_latest_first, lock, pool_error, query_error, query_kept, readable, regclass, sql, text, timed, value_text, Connection, Readable, Table, Typed};
use crate::constant::{PGWEB_CUT_BYTES, PGWEB_CUT_PREVIEW_CHARS, PGWEB_FILTER_MAX, PGWEB_FILTER_OPERATOR, PGWEB_PAGE_ROWS, PGWEB_PAGE_ROWS_MAX, PGWEB_QUERY_TIMEOUT_SEC};

const UNDEFINED_COLUMN: &str = "42703";

// {"cols", "rows", "after", "ms"[, "cut"][, "meta"]}: ordered by the single-column PK or `sort` (the key breaking ties), keyset paged, never OFFSET.
// `is_meta` adds columns, key, size; a known table reads it and the rows concurrently.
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
    // whole-number id key: first page newest first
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
        // remembered key stale (or table new here): read with the real one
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
    types: Vec<Typed>,
}

async fn meta_read(connection: &Connection, table: &str) -> Result<Meta, String> {
    let client = connection.pool.get().await.map_err(pool_error)?;
    let rows = query_kept(
            &client,
            &format!("SELECT a.attnum AS position, a.attname::text AS name, format_type(a.atttypid, a.atttypmod) AS type,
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
                     WHERE t.tgrelid = c.oid AND NOT t.tgisinternal AND t.tgenabled <> 'D' AND (t.tgtype & 4) <> 0) AS insert_triggers,
                    {} AS cast_type,
                    EXISTS (SELECT 1 FROM pg_index i WHERE i.indrelid = c.oid AND i.indkey[0] = a.attnum) AS is_indexed
             FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid
             LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum
             WHERE a.attrelid = $1::text::regclass AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum", sql::cast_type("a.atttypid")),
            &[&regclass(table)?],
        )
        .await
        .map_err(query_error)?;
    // `is_indexed`: an index leads with it, so sorting by it reads pages fast
    let columns: Vec<Value> = rows
        .iter()
        .map(|row| json!({"position": row.get::<_, i16>(0), "name": row.get::<_, String>(1), "type": row.get::<_, String>(2), "key_type": row.get::<_, Option<String>>(5), "nullable": row.get::<_, bool>(3), "default_value": row.get::<_, Option<String>>(4), "generated": row.get::<_, Option<String>>(6), "is_indexed": row.get::<_, bool>(12)}))
        .collect();
    let types: Vec<Typed> = rows.iter().map(|row| Typed { name: row.get(1), cast: row.get(11), is_nullable: row.get(3) }).collect();
    let pk: Option<String> = rows.first().and_then(|row| row.get(7));
    let pk_type = types.iter().find(|typed| Some(&typed.name) == pk.as_ref()).map(|typed| typed.cast.as_str()).unwrap_or_default();
    let is_latest_first = is_latest_first(pk.as_deref(), pk_type);
    // planner estimate (VACUUM/ANALYZE): instant at any size, never count(*); null before first analyze. Exact on demand: `count`
    let estimated_rows = rows.first().map(|row| row.get::<_, i64>(9)).filter(|count| *count >= 0);
    let json = json!({
        "columns": columns, "pk": pk, "latest_first": is_latest_first,
        "stats": {"total_size": rows.first().map_or("0 bytes".to_string(), |row| row.get(8)), "estimated_rows": estimated_rows},
        "insert_triggers": rows.first().and_then(|row| row.get::<_, Option<Vec<String>>>(10)).unwrap_or_default(),
    });
    Ok(Meta { json, pk, is_latest_first, types })
}

// From the remembered columns, else the catalog; None: no such column.
async fn typed<C: GenericClient>(client: &C, known: Option<&Vec<Typed>>, table: &str, column: &str) -> Result<Option<Typed>, String> {
    if let Some(types) = known {
        return Ok(types.iter().find(|typed| typed.name == column).cloned());
    }
    let rows = query_kept(client, &format!("SELECT {}, NOT a.attnotnull FROM pg_attribute a WHERE a.attrelid = $1::text::regclass AND a.attname = $2::text AND a.attnum > 0 AND NOT a.attisdropped", sql::cast_type("a.atttypid")), &[&regclass(table)?, &column])
        .await
        .map_err(query_error)?;
    Ok(rows.first().map(|row| Typed { name: column.to_string(), cast: row.get(0), is_nullable: row.get(1) }))
}

// The rows' order: `column` (the key, or the one the page sorts by), `key` breaking ties when it is another. Pages follow the last row
// (`after`). A nullable sort column is read in two parts, values then NULLs ascending, NULLs then values descending (Postgres's own
// order, which an index on it serves): each part bounded by a row comparison an index can seek to.
struct Order {
    column: Typed,
    key: Option<Typed>,
    is_desc: bool,
}

impl Order {
    // true: the NULLs part
    fn parts(&self) -> Vec<bool> {
        match (self.column.is_nullable && self.key.is_some(), self.is_desc) {
            (false, _) => vec![false],
            (true, false) => vec![false, true],
            (true, true) => vec![true, false],
        }
    }

    // a part's condition and ORDER BY; `after` bounds the part the last row was in. Its values are added to `arguments`
    fn part(&self, is_nulls: bool, after: Option<&Cursor>, arguments: &mut Vec<Option<String>>) -> Result<(Option<String>, String), String> {
        let (direction, compare) = if self.is_desc { ("DESC", "<") } else { ("ASC", ">") };
        let column = ident(&self.column.name)?;
        let mut argument = |value: &str, cast: &str| {
            arguments.push(Some(value.to_string()));
            format!("(${}::text)::{cast}", arguments.len())
        };
        let Some(key) = &self.key else {
            let condition = after.map(|after| format!("{column} {compare} {}", argument(&after.value.clone().unwrap_or_default(), &self.column.cast)));
            return Ok((condition, format!("{column} {direction}")));
        };
        let key_sql = ident(&key.name)?;
        if is_nulls {
            let condition = match after {
                Some(after) => format!("{column} IS NULL AND {key_sql} {compare} {}", argument(&after.key, &key.cast)),
                None => format!("{column} IS NULL"),
            };
            return Ok((Some(condition), format!("{key_sql} {direction}")));
        }
        let condition = match after.and_then(|after| after.value.as_ref().map(|value| (value, &after.key))) {
            // excludes NULLs as well
            Some((value, after_key)) => Some(format!("({column}, {key_sql}) {compare} ({}, {})", argument(value, &self.column.cast), argument(after_key, &key.cast))),
            None if self.column.is_nullable => Some(format!("{column} IS NOT NULL")),
            None => None,
        };
        Ok((condition, format!("{column} {direction}, {key_sql} {direction}")))
    }
}

// the last row's sort value (None: NULL) and key; with no other sort column, the key is the value
struct Cursor {
    value: Option<String>,
    key: String,
}

// Without the closing brace so the caller can append.
async fn page(connection: &Connection, body: &Value, table: &str, pk: Option<&str>, is_desc: bool) -> Result<Vec<u8>, String> {
    let limit = body.get("limit").and_then(Value::as_i64).filter(|limit| *limit != 0).unwrap_or(PGWEB_PAGE_ROWS).clamp(1, PGWEB_PAGE_ROWS_MAX) as usize;
    let client = connection.pool.get().await.map_err(pool_error)?;
    let types = lock(&connection.tables).get(table).and_then(|known| known.types.clone());
    let sort = Some(text(body, "sort")).filter(|sort| !sort.is_empty());
    let mut arguments = Vec::new();
    let filter = filter_sql(&client, body, table, types.as_ref(), &mut arguments).await?;
    let order = match (pk, sort) {
        (Some(pk), sort) => {
            let key = typed(&client, types.as_ref(), table, pk).await?.ok_or_else(|| format!("unknown primary key column: {pk}"))?;
            match sort.filter(|sort| *sort != pk) {
                Some(sort) => Some(Order { column: typed(&client, types.as_ref(), table, sort).await?.ok_or_else(|| format!("unknown sort column: {sort}"))?, key: Some(key), is_desc }),
                None => Some(Order { column: key, key: None, is_desc }),
            }
        }
        // without a key, one page only
        (None, Some(sort)) => Some(Order { column: typed(&client, types.as_ref(), table, sort).await?.ok_or_else(|| format!("unknown sort column: {sort}"))?, key: None, is_desc }),
        (None, None) => None,
    };
    let after = after_read(body.get("after"))?;
    if after.is_some() && pk.is_none() {
        return Err("paging needs a single-column primary key".to_string());
    }
    let after = after.map(|values| cursor(values, order.as_ref())).transpose()?;
    let query = page_query(table, pk, types.as_ref(), PageRead { order, filter, arguments, after, limit })?;
    let started = Instant::now();
    let (readable, rows, cuttable) = page_read(connection, &client, table, &query).await?;
    let ms = (started.elapsed().as_secs_f64() * 10_000.0).round() / 10.0;
    page_pack(readable, &rows, &cuttable, pk, &query.read, ms)
}

// `after` checked against the order it pages: [value, key] with a sort column of its own, else [key]
fn cursor(values: Vec<Option<String>>, order: Option<&Order>) -> Result<Cursor, String> {
    let invalid = || "after does not belong to this list: start from the first page".to_string();
    let order = order.ok_or_else(invalid)?;
    match (values.as_slice(), &order.key) {
        ([Some(key)], None) => Ok(Cursor { value: Some(key.clone()), key: key.clone() }),
        ([value, Some(key)], Some(_)) if value.is_some() || order.column.is_nullable => Ok(Cursor { value: value.clone(), key: key.clone() }),
        _ => Err(invalid()),
    }
}

// the filters, joined by and / or, their values added to `arguments`; None: no filter
async fn filter_sql<C: GenericClient>(client: &C, body: &Value, table: &str, types: Option<&Vec<Typed>>, arguments: &mut Vec<Option<String>>) -> Result<Option<String>, String> {
    let Some(filters) = body.get("filters").filter(|filters| !filters.is_null()) else { return Ok(None) };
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
        let filter_type = if column.is_empty() { None } else { typed(client, types, table, column).await? };
        let filter_type = filter_type.ok_or_else(|| format!("unknown filter column: {column}"))?;
        let column_sql = ident(column)?;
        if operator.starts_with("IS ") {
            conditions.push(format!("{column_sql} {operator}"));
            continue;
        }
        arguments.push(Some(filter.get("value").map(value_text).unwrap_or_default()));
        let number = arguments.len();
        // LIKE compares any column as text (uuid, json, arrays, enums, dates)
        conditions.push(if operator.ends_with("LIKE") {
            format!("{column_sql}{} {operator} ${number}::text", if is_text_type(&filter_type.cast) { "" } else { "::text" })
        } else {
            format!("{column_sql} {operator} (${number}::text)::{}", filter_type.cast)
        });
    }
    Ok((!conditions.is_empty()).then(|| format!("({})", conditions.join(&format!(" {} ", join.to_uppercase())))))
}

// what a page reads: its order, filter (values in `arguments`), where it starts, how many rows
struct PageRead {
    order: Option<Order>,
    filter: Option<String>,
    arguments: Vec<Option<String>>,
    after: Option<Cursor>,
    limit: usize,
}

// `cuttable`: (column index, name, measure) of columns previewed in SQL.
struct PageQuery {
    select_sql: String,
    table_sql: String,
    cuttable: Vec<(usize, String, &'static str)>,
    read: PageRead,
}

fn page_query(table: &str, pk: Option<&str>, types: Option<&Vec<Typed>>, read: PageRead) -> Result<PageQuery, String> {
    let sort = read.order.as_ref().map(|order| order.column.name.as_str());
    // With key and known types, values over PGWEB_CUT_BYTES come as an SQL-measured preview so a page stays small; the page fetches the whole row when needed.
    // Never the key or the sort column: the next page starts from their values.
    let cuttable: Vec<(usize, String, &str)> = match (types, pk) {
        (Some(types), Some(pk)) => types.iter().enumerate().filter(|(_, typed)| typed.name != pk && Some(typed.name.as_str()) != sort).filter_map(|(index, typed)| cut_measure(&typed.cast).map(|measure| (index, typed.name.clone(), measure))).collect(),
        _ => Vec::new(),
    };
    let select_sql = match types {
        Some(types) if !cuttable.is_empty() => {
            let mut selected = Vec::new();
            for typed in types {
                let column_sql = ident(&typed.name)?;
                selected.push(match cuttable.iter().find(|(_, cut_name, _)| *cut_name == typed.name) {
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
    Ok(PageQuery { select_sql, table_sql: regclass(table)?, cuttable, read })
}

// limit + 1 rows (one more says a next page exists), part by part from the one `after` is in. Stopped past PGWEB_QUERY_TIMEOUT_SEC.
// Columns changed since types were read: read whole once, long values cut after reading.
async fn page_read(connection: &Connection, client: &deadpool_postgres::Object, table: &str, query: &PageQuery) -> Result<(Readable, Vec<Row>, Vec<(usize, String, &'static str)>), String> {
    let PageQuery { select_sql, table_sql, cuttable, read: PageRead { order, filter, arguments, after, limit } } = query;
    let (order, filter, after, limit) = (order.as_ref(), filter.as_deref(), after.as_ref(), *limit);
    let read = |select_sql: String| async move {
        let parts = order.map_or_else(|| vec![false], Order::parts);
        // the part the last row was in; NULLs part: its value is NULL
        let start = after.map_or(0, |after| parts.iter().position(|is_nulls| *is_nulls == after.value.is_none()).unwrap_or(0));
        let mut found: Option<(Readable, Vec<Row>)> = None;
        for (index, is_nulls) in parts.iter().enumerate().skip(start) {
            let mut part_arguments = arguments.to_vec();
            let (condition, order_sql) = match order {
                Some(order) => order.part(*is_nulls, after.filter(|_| index == start), &mut part_arguments).map(|(condition, order_sql)| (condition, format!(" ORDER BY {order_sql}")))?,
                None => (None, String::new()),
            };
            let conditions: Vec<&str> = filter.into_iter().chain(condition.as_deref()).collect();
            let where_sql = if conditions.is_empty() { String::new() } else { format!(" WHERE {}", conditions.join(" AND ")) };
            let wanted = limit + 1 - found.as_ref().map_or(0, |(_, rows)| rows.len());
            let readable = readable(client, &format!("SELECT {select_sql} FROM {table_sql}{where_sql}{order_sql} LIMIT {wanted}")).await.map_err(Failed::Postgres)?;
            let parameters: Vec<&(dyn ToSql + Sync)> = part_arguments.iter().map(|argument| argument as &(dyn ToSql + Sync)).collect();
            let rows = client.query(&readable.statement, &parameters).await.map_err(Failed::Postgres)?;
            match &mut found {
                Some((_, kept)) => kept.extend(rows),
                None => found = Some((readable, rows)),
            }
            if found.as_ref().is_some_and(|(_, rows)| rows.len() > limit) {
                break;
            }
        }
        Ok::<_, Failed>(found.expect("at least one part is read"))
    };
    timed(client.cancel_token(), PGWEB_QUERY_TIMEOUT_SEC, async {
        match read(select_sql.clone()).await {
            Ok((readable, rows)) => Ok((readable, rows, cuttable.clone())),
            Err(Failed::Postgres(error)) if select_sql != "*" && error.code().map(|code| code.code()) == Some(UNDEFINED_COLUMN) => {
                if let Some(known) = lock(&connection.tables).get_mut(table) {
                    known.types = None;
                }
                read("*".to_string()).await.map(|(readable, rows)| (readable, rows, Vec::new())).map_err(Failed::text)
            }
            Err(failed) => Err(failed.text()),
        }
    })
    .await
}

// a page's read failing: Postgres's error (a changed column is read again) or a refusal of ours
enum Failed {
    Postgres(tokio_postgres::Error),
    Refused(String),
}

impl From<String> for Failed {
    fn from(message: String) -> Failed {
        Failed::Refused(message)
    }
}

impl Failed {
    fn text(self) -> String {
        match self {
            Failed::Postgres(error) => query_error(error),
            Failed::Refused(message) => message,
        }
    }
}

// Long values previewed and named in `cut`; next cursor; read time.
fn page_pack(readable: Readable, rows: &[Row], cuttable: &[(usize, String, &'static str)], pk: Option<&str>, read: &PageRead, ms: f64) -> Result<Vec<u8>, String> {
    let (order, limit) = (read.order.as_ref(), read.limit);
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
            // SQL preview, or (types unknown) cut here
            let preview_column = cuttable.iter().position(|(index, _, _)| *index == column_index).map(|position| column_count + position);
            let preview = match preview_column {
                Some(preview_column) => row.get::<_, Raw>(preview_column).0.map(|raw| raw.to_vec()),
                // the next page's cursor reads the row itself, never this preview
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
    // the last shown row's sort value and key, when one extra row was read
    let after = match (pk, order, rows.len() > limit) {
        (Some(pk), Some(order), true) => {
            let value_at = |name: &str| -> Result<Value, String> {
                let index = names.iter().position(|column| column == name).ok_or_else(|| format!("unknown column: {name}"))?;
                let mut cell = Vec::new();
                writer.cell(&mut cell, &rows[limit - 1], index);
                let value: Value = serde_json::from_slice(&cell).map_err(|error| format!("the key could not be read: {error}"))?;
                Ok(if value.is_null() { Value::Null } else { json!(value_text(&value)) })
            };
            let cursor = match order.key {
                Some(_) => json!([value_at(&order.column.name)?, value_at(pk)?]),
                None => json!([value_at(pk)?]),
            };
            json!(cursor.to_string())
        }
        _ => Value::Null,
    };
    out.extend_from_slice(format!(",\"after\":{after},\"ms\":{ms}").as_bytes());
    Ok(out)
}

// JSON text of a list of one or two values (a value may be NULL), or the list itself; None: the first page.
fn after_read(after: Option<&Value>) -> Result<Option<Vec<Option<String>>>, String> {
    let invalid = || "after does not belong to this list: start from the first page".to_string();
    let list = match after {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(text)) if text.is_empty() => return Ok(None),
        Some(Value::String(text)) => serde_json::from_str::<Value>(text).map_err(|_| invalid())?,
        Some(other) => other.clone(),
    };
    let values = list.as_array().filter(|values| (1..=2).contains(&values.len())).ok_or_else(invalid)?;
    if values.as_slice() == [Value::Null] {
        return Ok(None);
    }
    values
        .iter()
        .map(|value| match value {
            Value::Null => Ok(None),
            Value::String(_) | Value::Number(_) => Ok(Some(value_text(value))),
            _ => Err(invalid()),
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

// The exact number of rows (with the filters): asked by the page, never read with a page.
pub async fn count(connection: &Connection, body: &Value) -> Result<Vec<u8>, String> {
    let table = text(body, "table");
    if table.is_empty() {
        return Err("table is required".to_string());
    }
    let client = connection.pool.get().await.map_err(pool_error)?;
    let types = lock(&connection.tables).get(table).and_then(|known| known.types.clone());
    let mut arguments = Vec::new();
    let filter = filter_sql(&client, body, table, types.as_ref(), &mut arguments).await?;
    let sql = format!("SELECT count(*) FROM {}{}", regclass(table)?, filter.map(|filter| format!(" WHERE {filter}")).unwrap_or_default());
    let parameters: Vec<&(dyn ToSql + Sync)> = arguments.iter().map(|argument| argument as &(dyn ToSql + Sync)).collect();
    let started = Instant::now();
    let count: i64 = timed(client.cancel_token(), PGWEB_QUERY_TIMEOUT_SEC, async { query_kept(&client, &sql, &parameters).await.map(|rows| rows[0].get(0)).map_err(query_error) }).await?;
    let ms = (started.elapsed().as_secs_f64() * 10_000.0).round() / 10.0;
    Ok(json!({"count": count, "ms": ms}).to_string().into_bytes())
}

// These compare with LIKE as they are (cast types: no length).
fn is_text_type(cast: &str) -> bool {
    ["text", "citext", "bpchar", "character varying"].contains(&cast)
}

// Size measured without reading the value; None: never cut.
fn cut_measure(cast: &str) -> Option<&'static str> {
    if cast == "text" || cast == "character varying" {
        Some("octet_length")
    } else if ["json", "jsonb", "xml"].contains(&cast) {
        Some("pg_column_size")
    } else {
        None
    }
}

// None: fits.
fn long_text(row: &Row, index: usize, type_: &Type) -> Option<Vec<u8>> {
    if ![Type::TEXT, Type::VARCHAR, Type::JSON, Type::JSONB, Type::XML].contains(type_) {
        return None;
    }
    let raw = row.get::<_, Raw>(index).0.filter(|raw| raw.len() > PGWEB_CUT_BYTES)?;
    let text = String::from_utf8_lossy(if *type_ == Type::JSONB { &raw[1..] } else { raw });
    Some(text.chars().take(PGWEB_CUT_PREVIEW_CHARS).collect::<String>().into_bytes())
}

pub(super) fn pack(readable: &Readable, rows: &[Row]) -> Vec<u8> {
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

// Number or text, never empty.
pub(super) fn pk_value_read(body: &Value) -> Result<String, String> {
    match body.get("pk_value") {
        Some(value @ (Value::String(_) | Value::Number(_))) if !value_text(value).is_empty() => Ok(value_text(value)),
        _ => Err("primary key value is required".to_string()),
    }
}

// Fetched when some values came as a preview.
pub async fn row(connection: &Connection, body: &Value) -> Result<Vec<u8>, String> {
    let (table, pk) = (text(body, "table"), text(body, "pk"));
    if table.is_empty() || pk.is_empty() {
        return Err("table and pk are required".to_string());
    }
    let pk_value = pk_value_read(body)?;
    let client = connection.pool.get().await.map_err(pool_error)?;
    let types = lock(&connection.tables).get(table).and_then(|known| known.types.clone());
    let key = typed(&client, types.as_ref(), table, pk).await?.ok_or_else(|| format!("unknown primary key column: {pk}"))?;
    let readable = readable(&client, &format!("SELECT * FROM {} WHERE {} = ($1::text)::{}", regclass(table)?, ident(pk)?, key.cast)).await.map_err(query_error)?;
    let rows = client.query(&readable.statement, &[&pk_value]).await.map_err(query_error)?;
    Ok(pack(&readable, &rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_is_one_key() {
        assert_eq!(after_read(None), Ok(None));
        assert_eq!(after_read(Some(&json!(""))), Ok(None));
        assert_eq!(after_read(Some(&json!("[\"41\"]"))), Ok(Some(vec![Some("41".to_string())])));
        assert_eq!(after_read(Some(&json!([41]))), Ok(Some(vec![Some("41".to_string())])));
        // a sort column's value (NULL too) then the key
        assert_eq!(after_read(Some(&json!("[null, \"7\"]"))), Ok(Some(vec![None, Some("7".to_string())])));
        assert!(after_read(Some(&json!("[1, 2, 3]"))).is_err());
        assert!(after_read(Some(&json!("not json"))).is_err());
        assert!(after_read(Some(&json!([true]))).is_err());
    }

    #[test]
    fn text_types_and_cut_measures() {
        assert!(is_text_type("text") && is_text_type("character varying") && is_text_type("bpchar") && is_text_type("citext"));
        assert!(!is_text_type("uuid") && !is_text_type("numeric") && !is_text_type("text[]"));
        assert_eq!(cut_measure("text"), Some("octet_length"));
        assert_eq!(cut_measure("character varying"), Some("octet_length"));
        assert_eq!(cut_measure("jsonb"), Some("pg_column_size"));
        assert_eq!(cut_measure("bigint"), None);
    }
}
