// PgWeb's downloads: every row of one query sent as a file, as the rows arrive, never held in
// memory: CSV, a SQL dump (COPY or INSERT) another Postgres loads, or JSON Lines.

use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::{Body, Bytes};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use futures_util::{stream, StreamExt, TryStreamExt};
use serde_json::Value;
use tokio::sync::mpsc;
use tokio_postgres::types::ToSql;
use tokio_postgres::SimpleQueryMessage;

use crate::function::encode::{self, Raw};
use super::console::{is_wrap_error, query_error_text, select_body, write_check};
use super::{flag, flag_or, ident, pool_error, query_error, text, timed, Connection};
use crate::constant::{PGWEB_CHUNK_BYTES, PGWEB_STREAM_QUEUE_CHUNKS, PGWEB_INSERT_ROWS, PGWEB_STREAM_TIMEOUT_SEC};

const BPCHAR_OID: u32 = 1042;
const NO_PARAMETERS: [&(dyn ToSql + Sync); 0] = [];
// file format -> (media type, file extension)
const STREAM_FORMAT: [(&str, &str, &str); 4] = [("csv", "text/csv", "csv"), ("copy", "application/sql", "sql"), ("insert", "application/sql", "sql"), ("jsonl", "application/x-ndjson", "jsonl")];

// Sends every row of one query as a file, without holding the result in memory; an error found
// before the first rows is answered as an error, not as a broken download.
// csv: SQL that reads rows goes through COPY, written by Postgres itself; other row-returning SQL
// (SHOW, EXPLAIN) is read as text. copy, insert, jsonl: files another Postgres loads (SQL that
// reads rows only).
pub async fn stream(connection: &Connection, body: &Value) -> Result<Response, String> {
    let (sql, is_read_only) = (text(body, "sql").to_string(), flag(body, "is_read_only"));
    write_check(&sql, flag(body, "is_confirmed"), is_read_only)?;
    let file_format = Some(text(body, "file_format")).filter(|format| !format.is_empty()).unwrap_or("csv").to_string();
    let Some((_, media_type, extension)) = STREAM_FORMAT.iter().find(|(name, _, _)| *name == file_format) else { return Err(format!("unknown file format: {file_format}")) };
    let select = select_body(&sql).map(str::to_string);
    if file_format != "csv" && select.is_none() {
        return Err("SQL dumps and JSON Lines need SQL that reads rows (SELECT, WITH, VALUES or TABLE)".to_string());
    }
    let table_name = text(body, "table_name").to_string();
    let is_create = flag_or(body, "is_create", true);
    let client = if is_read_only { &connection.pool_read } else { &connection.pool }.get().await.map_err(pool_error)?;

    // The rows are written by a task that owns the connection; a small queue keeps a slow download from buffering the result.
    let (sender, mut receiver) = mpsc::channel::<Result<Bytes, String>>(PGWEB_STREAM_QUEUE_CHUNKS);
    tokio::spawn(async move {
        let cancel = client.cancel_token();
        let work = async {
            match (file_format.as_str(), select) {
                ("csv", select) => csv_send(&client, &sql, select.as_deref(), &sender).await,
                ("jsonl", Some(select)) => jsonl_send(&client, &select, &sender).await,
                (_, Some(select)) => dump_send(&client, &select, &file_format, &table_name, is_create, &sender).await,
                (_, None) => Ok(()),
            }
        };
        if let Err(error) = timed(cancel, PGWEB_STREAM_TIMEOUT_SEC, work).await {
            let _ = sender.send(Err(error)).await;
        }
    });
    let first = match receiver.recv().await {
        Some(Err(error)) => return Err(error),
        first => first,
    };
    let chunks = stream::iter(first).chain(stream::unfold(receiver, |mut receiver| async move { receiver.recv().await.map(|chunk| (chunk, receiver)) }));
    let headers = [
        (header::CONTENT_TYPE, format!("{media_type}; charset=utf-8")),
        (header::CONTENT_DISPOSITION, format!("attachment; filename=\"query-result-all.{extension}\"")),
        (header::CACHE_CONTROL, "no-store".to_string()),
    ];
    Ok((headers, Body::from_stream(chunks)).into_response())
}

type Sender = mpsc::Sender<Result<Bytes, String>>;

async fn send(sender: &Sender, chunk: impl Into<Bytes>) -> Result<(), String> {
    sender.send(Ok(chunk.into())).await.map_err(|_| "the download was closed".to_string())
}

// COPY's own output, written by Postgres. It arrives one row at a time; the rows are passed on in
// chunks of about PGWEB_CHUNK_BYTES, so a large download is a few thousand sends, not millions.
async fn copy_send(client: &tokio_postgres::Client, copy_sql: &str, sender: &Sender) -> Result<(), tokio_postgres::Error> {
    let mut rows = std::pin::pin!(client.copy_out(copy_sql).await?);
    let mut chunk = Vec::with_capacity(PGWEB_CHUNK_BYTES + 4096);
    while let Some(row) = rows.try_next().await? {
        chunk.extend_from_slice(&row);
        if chunk.len() >= PGWEB_CHUNK_BYTES && sender.send(Ok(std::mem::replace(&mut chunk, Vec::with_capacity(PGWEB_CHUNK_BYTES + 4096)).into())).await.is_err() {
            return Ok(());
        }
    }
    let _ = sender.send(Ok(chunk.into())).await;
    Ok(())
}

async fn csv_send(client: &tokio_postgres::Client, sql: &str, select: Option<&str>, sender: &Sender) -> Result<(), String> {
    // SQL that reads rows, then any other statement COPY accepts (INSERT ... RETURNING)
    let typed = sql.trim().trim_end_matches(|character: char| character == ';' || character.is_whitespace());
    for body in select.into_iter().chain([typed]) {
        match copy_send(client, &format!("COPY ({body}\n) TO STDOUT WITH (FORMAT csv, HEADER true)"), sender).await {
            Ok(()) => return Ok(()),
            Err(error) if is_wrap_error(&error) => continue,
            Err(error) => return Err(query_error(error)),
        }
    }
    // SHOW, EXPLAIN: read as text and written as CSV here
    let messages = client.simple_query(sql).await.map_err(|error| if query_error_text(&error).contains("multiple commands") { "stream supports one row-returning statement".to_string() } else { query_error(error) })?;
    let mut out = String::new();
    let mut has_header = false;
    for message in &messages {
        let SimpleQueryMessage::Row(row) = message else { continue };
        if !has_header {
            csv_line(&mut out, row.columns().iter().map(|column| Some(column.name())));
            has_header = true;
        }
        csv_line(&mut out, (0..row.len()).map(|index| row.get(index)));
        if out.len() >= PGWEB_CHUNK_BYTES {
            send(sender, std::mem::take(&mut out)).await?;
        }
    }
    if !has_header {
        return Err("query returned no downloadable rows".to_string());
    }
    send(sender, out).await
}

fn csv_line<'a>(out: &mut String, values: impl Iterator<Item = Option<&'a str>>) {
    for (index, value) in values.enumerate() {
        if index > 0 {
            out.push(',');
        }
        let value = value.unwrap_or_default();
        if value.contains([',', '"', '\n', '\r']) {
            out.push('"');
            out.push_str(&value.replace('"', "\"\""));
            out.push('"');
        } else {
            out.push_str(value);
        }
    }
    out.push_str("\r\n");
}

// One JSON object a line, built by Postgres (row_to_json).
async fn jsonl_send(client: &tokio_postgres::Client, select: &str, sender: &Sender) -> Result<(), String> {
    let rows = client.query_raw(&format!("SELECT row_to_json(pgweb_query)::text FROM ({select}\n) AS pgweb_query"), NO_PARAMETERS).await.map_err(query_error)?;
    let mut rows = std::pin::pin!(rows);
    let mut out = Vec::new();
    while let Some(row) = rows.try_next().await.map_err(query_error)? {
        out.extend_from_slice(row.get::<_, Raw>(0).0.unwrap_or_default());
        out.push(b'\n');
        if out.len() >= PGWEB_CHUNK_BYTES {
            send(sender, std::mem::take(&mut out)).await?;
        }
    }
    send(sender, out).await
}

// The table a SQL dump loads into, quoted: schema.table when typed so (plain names on both sides),
// else one name; query_result when empty.
fn dump_target(table_name: &str) -> Result<String, String> {
    let name = Some(table_name.trim()).filter(|name| !name.is_empty()).unwrap_or("query_result");
    let is_plain = |part: &str| !part.is_empty() && part.chars().all(|character| character.is_ascii_alphanumeric() || character == '_') && !part.starts_with(|first: char| first.is_ascii_digit());
    match name.split_once('.') {
        Some((schema, table)) if is_plain(schema) && is_plain(table) => Ok(format!("{}.{}", ident(schema)?, ident(table)?)),
        _ => ident(name),
    }
}

// A query's rows as a file another Postgres loads. copy: a psql script as pg_dump writes it
// (optional CREATE TABLE, COPY ... FROM stdin, the rows in COPY's text format, \.). insert: the
// same with multi-row INSERT statements, which any SQL client runs. Columns keep the query's
// names (a repeated name gets _2, _3) and types, without length, so every value fits.
async fn dump_send(client: &tokio_postgres::Client, select: &str, file_format: &str, table_name: &str, is_create: bool, sender: &Sender) -> Result<(), String> {
    let statement = client.prepare(&format!("SELECT * FROM ({select}\n) AS pgweb_query")).await.map_err(query_error)?;
    if statement.columns().is_empty() {
        return Err("query returned no columns".to_string());
    }
    let mut names: Vec<String> = Vec::new();
    for column in statement.columns() {
        let base = Some(column.name()).filter(|name| !name.is_empty()).unwrap_or("column");
        let mut name = base.to_string();
        let mut number = 1;
        while names.contains(&name) {
            number += 1;
            name = format!("{base}_{number}");
        }
        names.push(name);
    }
    let oids: Vec<u32> = statement.columns().iter().map(|column| column.type_().oid()).collect();
    // no length on char(n) / bit(n) means 1: unbounded instead; unknown and record as text
    let type_rows = client
        .query(
            "SELECT CASE o WHEN 1042 THEN 'bpchar' WHEN 1014 THEN 'bpchar[]' WHEN 1560 THEN 'bit varying' WHEN 1561 THEN 'bit varying[]' WHEN 705 THEN 'text' WHEN 2249 THEN 'text'
             ELSE format_type(o, NULL) END FROM unnest($1::oid[]) WITH ORDINALITY AS u(o, n) ORDER BY n",
            &[&oids],
        )
        .await
        .map_err(query_error)?;
    let target = dump_target(table_name)?;
    let quoted: Vec<String> = names.iter().map(|name| ident(name)).collect::<Result<_, _>>()?;
    let columns = quoted.join(", ");
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs() as i64);
    let mut head = format!("-- PostgreSQL data from pgweb, {} UTC\n-- Load it with: psql -d <database> -f <this file>\nSET client_encoding = 'UTF8';\nSET standard_conforming_strings = on;\n\n", encode::utc_text(now));
    if is_create {
        let definitions: Vec<String> = quoted.iter().zip(&type_rows).map(|(name, row)| format!("    {name} {}", row.get::<_, String>(0))).collect();
        head += &format!("CREATE TABLE {target} (\n{}\n);\n\n", definitions.join(",\n"));
    }
    if file_format == "copy" {
        send(sender, format!("{head}COPY {target} ({columns}) FROM stdin;\n")).await?;
        copy_send(client, &format!("COPY ({select}\n) TO STDOUT"), sender).await.map_err(query_error)?;
        return send(sender, "\\.\n").await;
    }
    send(sender, head).await?;
    // every value as Postgres writes it as text, by position; char(n) keeps its padding (::text trims it)
    let aliases: Vec<String> = (0..names.len()).map(|index| format!("\"c{index}\"")).collect();
    let values: Vec<String> = aliases.iter().zip(&oids).map(|(alias, oid)| if *oid == BPCHAR_OID { format!("CASE WHEN {alias} IS NULL THEN NULL ELSE concat({alias}) END") } else { format!("{alias}::text") }).collect();
    let rows = client.query_raw(&format!("SELECT {} FROM ({select}\n) AS pgweb_query({})", values.join(", "), aliases.join(", ")), NO_PARAMETERS).await.map_err(query_error)?;
    let mut rows = std::pin::pin!(rows);
    let statement_head = format!("INSERT INTO {target} ({columns}) VALUES\n");
    let mut out = String::new();
    let mut batch_rows = 0;
    while let Some(row) = rows.try_next().await.map_err(query_error)? {
        out.push_str(if batch_rows == 0 { &statement_head } else { ",\n" });
        out.push('(');
        for index in 0..names.len() {
            if index > 0 {
                out.push_str(", ");
            }
            match row.get::<_, Option<&str>>(index) {
                Some(value) => {
                    out.push('\'');
                    out.push_str(&value.replace('\'', "''"));
                    out.push('\'');
                }
                None => out.push_str("NULL"),
            }
        }
        out.push(')');
        batch_rows += 1;
        if batch_rows == PGWEB_INSERT_ROWS {
            out.push_str(";\n");
            batch_rows = 0;
            if out.len() >= PGWEB_CHUNK_BYTES {
                send(sender, std::mem::take(&mut out)).await?;
            }
        }
    }
    if batch_rows > 0 {
        out.push_str(";\n");
    }
    send(sender, out).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_values_are_quoted_when_needed() {
        let mut out = String::new();
        csv_line(&mut out, [Some("a"), None, Some("b,c"), Some("say \"hi\"")].into_iter());
        assert_eq!(out, "a,,\"b,c\",\"say \"\"hi\"\"\"\r\n");
    }

    #[test]
    fn dump_target_is_quoted() {
        assert_eq!(dump_target(""), Ok("\"query_result\"".to_string()));
        assert_eq!(dump_target("public.jobs"), Ok("\"public\".\"jobs\"".to_string()));
        assert_eq!(dump_target("my table"), Ok("\"my table\"".to_string()));
    }
}
