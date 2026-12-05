// Reading rows of a table: which columns, which rows (filters), in what order, a page at a time.
// One engine for every read route: a route says which table and which of its columns may be
// read, the caller says the rest. Nothing here knows about a particular table.
//
// It is built for speed: Postgres sends each row's columns as they are and the JSON is written
// from those bytes in one pass (`encode.rs`); a read is one trip; a page is found by the values of
// the last row (the index goes straight there), never by counting rows to skip.

use std::collections::HashMap;

use axum::http::StatusCode;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use deadpool_postgres::Pool;
use serde_json::Value;
use tokio_postgres::types::{ToSql, Type};

use crate::function::encode::{Style, Writer};
use crate::constant::{tuned, GROUP_COLUMN_MAX, GROUP_TIMEOUT_SEC, READ_FILTER_MAX, READ_LIST_MAX, READ_RELATION_MAX, READ_RELATION_ROWS_DEFAULT, READ_RELATION_ROWS_MAX};
use crate::router::response::Failure;

// A table as a route lets it be read: its name, the columns that may be read with their
// datatype, and the column that tells two rows apart (it ends every order, so a page is exact).
pub struct Table {
    pub name: String,
    pub column: Vec<(String, String)>,
    pub key: Option<String>,
    // the columns that are never empty (`is_not_null`, or the key): a page after one of them needs no `IS NULL`
    pub not_null: Vec<String>,
    // a condition every row read must meet, whatever the caller asks, written with `{t}` where the
    // table's name in the statement goes (`{t}."deactivated_at" IS NULL`); none: every row
    pub only: Option<&'static str>,
    // the columns that say whose row it is, the one used by default first (the table's
    // `owner_column` in access.json); none: the table has no owner, and is read whole where rows are owned
    pub owner: Vec<String>,
}

// What the caller sent, each as its text in the query string.
#[derive(Default)]
pub struct Request {
    pub column: Option<String>,
    pub filter: Option<String>,
    pub order: Option<String>,
    pub limit: Option<String>,
    pub after: Option<String>,
    pub relation: Option<String>,
    // not from the query string, set by a /my route: only the rows where this column is this
    // user are read, and of a relation only the rows that user owns
    pub owner: Option<(String, i64)>,
    // not from the query string, set by an export route: every row found is sent as a file, so
    // there is no page (`after`), no relation, and `limit` may be as large as a file may be
    pub is_export: bool,
}

impl Request {
    // The query string as declared: a key that is not one of the six is refused.
    pub fn read(pairs: Vec<(String, String)>) -> Result<Request, String> {
        let mut request = Request::default();
        for (key, value) in pairs {
            let place = match key.as_str() {
                "column" => &mut request.column,
                "filter" => &mut request.filter,
                "order" => &mut request.order,
                "limit" => &mut request.limit,
                "after" => &mut request.after,
                "relation" => &mut request.relation,
                _ => return Err(format!("'{key}' is not accepted")),
            };
            if place.replace(value).is_some() {
                return Err(format!("'{key}' is sent twice"));
            }
        }
        Ok(request)
    }
}

// The statement of a read and what it is run with. Every value is sent as text and turned into
// its column's type by Postgres, so no value is ever part of the SQL.
#[derive(Debug, PartialEq)]
struct Plan {
    sql: String,
    // the same read as plain columns, not one JSON value a row: what an export copies out
    flat: String,
    values: Vec<String>,
    limit: usize,
    keys: usize,
}

struct Build<'a> {
    table: &'a Table,
    values: Vec<String>,
    conditions: usize,
}

impl Build<'_> {
    fn datatype(&self, column: &str) -> Result<&str, String> {
        self.table.column.iter().find(|(name, _)| name == column).map(|(_, datatype)| datatype.as_str()).ok_or_else(|| format!("column '{column}' cannot be read"))
    }

    // The next value's place in the SQL, as its column's type.
    fn value(&mut self, text: String, datatype: &str) -> String {
        self.values.push(text);
        format!("(${}::text)::{datatype}", self.values.len())
    }

    // A list sent as one value: Postgres opens it into an array of the column's type.
    fn list(&mut self, items: &[Value], datatype: &str, column: &str) -> Result<String, String> {
        if items.is_empty() || items.len() > READ_LIST_MAX {
            return Err(format!("filter on '{column}': a list holds 1 to {READ_LIST_MAX} values"));
        }
        let texts: Vec<Value> = items.iter().map(|item| scalar(item, column).map(Value::String)).collect::<Result<_, _>>()?;
        self.values.push(Value::Array(texts).to_string());
        Ok(format!("ARRAY(SELECT jsonb_array_elements_text((${}::text)::jsonb))::{datatype}", self.values.len()))
    }

    // `filter` as sent: a JSON list of entries, each a condition that must hold.
    fn filter(&mut self, filter: &str) -> Result<Vec<String>, String> {
        let Ok(Value::Array(entries)) = serde_json::from_str::<Value>(filter) else { return Err("filter is a JSON list of entries".to_string()) };
        entries.iter().map(|entry| self.entry(entry)).collect()
    }

    // One entry of the filter: a condition ["column", "operator", value], or a group
    // {"or": [...]} / {"and": [...]} of entries.
    fn entry(&mut self, entry: &Value) -> Result<String, String> {
        if let Value::Object(group) = entry {
            let (word, entries) = match (group.len(), group.get("or"), group.get("and")) {
                (1, Some(Value::Array(entries)), _) => (" OR ", entries),
                (1, _, Some(Value::Array(entries))) => (" AND ", entries),
                _ => return Err(r#"a filter group is {"or": [...]} or {"and": [...]}"#.to_string()),
            };
            if entries.is_empty() {
                return Err("a filter group holds at least one entry".to_string());
            }
            let parts: Vec<String> = entries.iter().map(|entry| self.entry(entry)).collect::<Result<_, _>>()?;
            return Ok(format!("({})", parts.join(word)));
        }
        let Some([Value::String(column), Value::String(operator), rest @ ..]) = entry.as_array().map(Vec::as_slice) else {
            return Err(r#"a filter entry is ["column", "operator", value]"#.to_string());
        };
        self.conditions += 1;
        if self.conditions > READ_FILTER_MAX {
            return Err(format!("a filter holds at most {READ_FILTER_MAX} conditions"));
        }
        let datatype = self.datatype(column)?.to_string();
        let (is_list, is_json) = (datatype.ends_with("[]"), datatype == "jsonb");
        let name = format!("t.\"{column}\"");
        let refuse = |why: &str| Err(format!("filter on '{column}': '{operator}' {why}"));
        match (operator.as_str(), rest) {
            ("is null", []) => Ok(format!("{name} IS NULL")),
            ("is not null", []) => Ok(format!("{name} IS NOT NULL")),
            ("is null" | "is not null", _) => refuse("takes no value"),
            (_, [value]) => match (operator.as_str(), value) {
                ("=" | "!=" | ">" | ">=" | "<" | "<=", _) if is_list || is_json => refuse("cannot compare a list or JSON column; use contains"),
                (compare @ ("=" | "!=" | ">" | ">=" | "<" | "<="), value) => {
                    let place = self.value(scalar(value, column)?, &datatype);
                    Ok(format!("{name} {} {place}", if compare == "!=" { "<>" } else { compare }))
                }
                (like @ ("like" | "ilike"), Value::String(pattern)) if datatype == "text" => {
                    let place = self.value(pattern.clone(), "text");
                    Ok(format!("{name} {} {place}", like.to_uppercase()))
                }
                ("like" | "ilike", _) => refuse("needs a text column and a text pattern"),
                (within @ ("in" | "not in"), Value::Array(items)) if !is_list && !is_json => {
                    let list = self.list(items, &format!("{datatype}[]"), column)?;
                    Ok(if within == "in" { format!("{name} = ANY({list})") } else { format!("{name} <> ALL({list})") })
                }
                ("in" | "not in", _) => refuse("needs a list, on a column that is not a list or JSON"),
                ("between", Value::Array(items)) if items.len() == 2 && !is_list && !is_json => {
                    let (from, to) = (self.value(scalar(&items[0], column)?, &datatype), self.value(scalar(&items[1], column)?, &datatype));
                    Ok(format!("{name} BETWEEN {from} AND {to}"))
                }
                ("between", _) => refuse("needs a list of two values"),
                (both @ ("contains" | "overlap"), Value::Array(items)) if is_list => {
                    let list = self.list(items, &datatype, column)?;
                    Ok(format!("{name} {} {list}", if both == "contains" { "@>" } else { "&&" }))
                }
                ("contains", value) if is_json => {
                    self.values.push(value.to_string());
                    Ok(format!("{name} @> (${}::text)::jsonb", self.values.len()))
                }
                ("contains" | "overlap", _) => refuse("needs a list column and a list (contains also takes a JSON column)"),
                _ => Err(format!("filter on '{column}': operator '{operator}' is not one of =, !=, >, >=, <, <=, in, not in, between, like, ilike, is null, is not null, contains, overlap")),
            },
            _ => refuse("takes one value"),
        }
    }
}

// One relation: what each row gets from another table, joined on a column of each. It becomes a
// part of the row's own JSON, read by Postgres in the same statement, so a page with relations is
// still one trip. `to` should be indexed in the other table: it is looked up once per row.
//   {"table": "users", "from": "created_by_id", "to": "id", "take": "row"}            -> "users": {...} or null
//   {"table": "comment", "from": "id", "to": "post_id", "take": "rows", "limit": 5}  -> "comment": [...]
//   {"table": "like", "from": "id", "to": "post_id", "take": "count"}                 -> "like_count": 12
//   {"table": "order", "from": "id", "to": "user_id", "take": "sum", "of": "amount"} -> "order_sum": 99.5
fn relation(table: &Table, tables: &Tables, entry: &Value, owner_place: Option<&str>) -> Result<(String, String), String> {
    const FORM: &str = r#"a relation is {"table", "from", "to", "take"}, with "of" for sum, avg, min and max, and "limit" and "column" for rows"#;
    let Value::Object(given) = entry else { return Err(FORM.to_string()) };
    if let Some(key) = given.keys().find(|key| !["table", "from", "to", "take", "of", "limit", "column"].contains(&key.as_str())) {
        return Err(format!("relation: '{key}' is not accepted; {FORM}"));
    }
    let text = |key: &str| given.get(key).and_then(Value::as_str);
    let (Some(other_name), Some(from), Some(to), Some(take)) = (text("table"), text("from"), text("to"), text("take")) else { return Err(FORM.to_string()) };
    let other = tables.get(other_name).ok_or_else(|| format!("relation: table '{other_name}' cannot be read"))?;
    let datatype_of = |table: &Table, column: &str| table.column.iter().find(|(name, _)| name == column).map(|(_, datatype)| datatype.clone()).ok_or_else(|| format!("relation: column '{column}' of '{}' cannot be read", table.name));
    if datatype_of(table, from)? != datatype_of(other, to)? {
        return Err(format!("relation: '{from}' and '{other_name}.{to}' are not of the same datatype"));
    }
    let mut only = other.only.map(|only| format!(" AND {}", only.replace("{t}", "o"))).unwrap_or_default();
    // where rows are owned, a relation brings only the caller's own rows of the other table
    if let (Some(place), Some(column)) = (owner_place, other.owner.first()) {
        only.push_str(&format!(" AND o.\"{column}\" = {place}"));
    }
    let joined = format!("FROM \"{other_name}\" o WHERE o.\"{to}\" = t.\"{from}\"{only}");
    let columns = || -> Result<String, String> {
        let names: Vec<&str> = match text("column") {
            Some(named) => named.split(',').map(str::trim).collect(),
            None => other.column.iter().map(|(name, _)| name.as_str()).collect(),
        };
        for name in &names {
            datatype_of(other, name)?;
        }
        Ok(names.iter().map(|name| format!("o.\"{name}\"")).collect::<Vec<_>>().join(", "))
    };
    match take {
        "row" => Ok((other_name.to_string(), format!("(SELECT row_to_json(x) FROM (SELECT {} {joined} LIMIT 1) x)", columns()?))),
        "rows" => {
            let limit = match given.get("limit") {
                None => READ_RELATION_ROWS_DEFAULT,
                Some(limit) => limit.as_u64().and_then(|limit| usize::try_from(limit).ok()).filter(|limit| (1..=READ_RELATION_ROWS_MAX).contains(limit)).ok_or_else(|| format!("relation: limit is a number from 1 to {READ_RELATION_ROWS_MAX}"))?,
            };
            // the newest first, when the other table has a key to tell. The joined column leads the
            // order though every row found has the same value in it: Postgres then looks the rows
            // up by that column's index and sorts the few it finds, where ordering by the key
            // alone makes it walk the whole table backwards looking for them.
            let order = other.key.as_ref().map(|key| format!(" ORDER BY o.\"{to}\" DESC, o.\"{key}\" DESC")).unwrap_or_default();
            Ok((other_name.to_string(), format!("(SELECT coalesce(json_agg(x), '[]'::json) FROM (SELECT {} {joined}{order} LIMIT {limit}) x)", columns()?)))
        }
        "count" => Ok((format!("{other_name}_count"), format!("(SELECT count(*) {joined})"))),
        "sum" | "avg" | "min" | "max" => {
            let of = text("of").ok_or_else(|| format!("relation: '{take}' needs \"of\", the column it is taken of"))?;
            let datatype = datatype_of(other, of)?;
            if datatype.ends_with("[]") || datatype == "jsonb" || (!is_number(&datatype) && (take == "sum" || take == "avg")) {
                return Err(format!("relation: '{take}' cannot be taken of '{of}', a {datatype} column"));
            }
            Ok((format!("{other_name}_{take}"), format!("(SELECT {take}(o.\"{of}\") {joined})")))
        }
        _ => Err(format!("relation: take '{take}' is not one of row, rows, count, sum, avg, min, max")),
    }
}

// The datatypes `sum` and `avg` are taken of.
fn is_number(datatype: &str) -> bool {
    ["smallint", "integer", "bigint", "numeric", "double precision"].contains(&datatype)
}

// A single value as the text Postgres reads: a text, a number, true or false.
fn scalar(value: &Value, column: &str) -> Result<String, String> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Number(number) => Ok(number.to_string()),
        Value::Bool(flag) => Ok(flag.to_string()),
        Value::Null => Err(format!("filter on '{column}': null is asked with 'is null' or 'is not null'")),
        _ => Err(format!("filter on '{column}': a single value is a text, a number, true or false")),
    }
}

// `column=*`: every column that may be read, the same as not sending `column`.
pub const COLUMN_ALL: &str = "*";
// the key of a group's row that says how many rows it stands for
const GROUP_COUNT: &str = "count";
// The order of a read that names none, as the API page shows it: the newest first. It is the
// table's key, which is `id` in every table Electron ships.
pub const ORDER_DEFAULT: &str = "id desc";

fn plan(table: &Table, tables: &Tables, request: &Request) -> Result<Plan, String> {
    let mut build = Build { table, values: Vec::new(), conditions: 0 };
    // whose rows: the place of the owner's id in the SQL, used by the rows and by every relation
    let owner = match &request.owner {
        None => None,
        Some((column, _)) if !table.owner.contains(column) => return Err(format!("table '{}' has no owner column '{column}'", table.name)),
        Some((column, id)) => Some((column.as_str(), build.value(id.to_string(), "bigint"))),
    };

    // 1. the columns: the ones named, or every one that may be read
    let columns: Vec<&str> = match request.column.as_deref() {
        None | Some(COLUMN_ALL) => table.column.iter().map(|(name, _)| name.as_str()).collect(),
        Some(named) => named.split(',').map(str::trim).collect(),
    };
    for (position, column) in columns.iter().enumerate() {
        build.datatype(column)?;
        if columns[..position].contains(column) {
            return Err(format!("column '{column}' is named twice"));
        }
    }
    let mut selected: Vec<String> = columns.iter().map(|column| format!("t.\"{column}\"")).collect();

    // 1b. the relations: each adds one key to every row, which must not be a key the row has
    if request.is_export && (request.relation.is_some() || request.after.is_some()) {
        return Err(format!("'{}' is not accepted: an export sends every row found, as plain columns", if request.relation.is_some() { "relation" } else { "after" }));
    }
    if let Some(relations) = request.relation.as_deref() {
        let Ok(Value::Array(entries)) = serde_json::from_str::<Value>(relations) else { return Err("relation is a JSON list of relations".to_string()) };
        if entries.len() > READ_RELATION_MAX {
            return Err(format!("a read holds at most {READ_RELATION_MAX} relations"));
        }
        let mut names: Vec<String> = columns.iter().map(|column| column.to_string()).collect();
        for entry in &entries {
            let (name, sql) = relation(table, tables, entry, owner.as_ref().map(|(_, place)| place.as_str()))?;
            if names.contains(&name) {
                return Err(format!("relation: the row already has '{name}'"));
            }
            selected.push(format!("{sql} AS \"{name}\""));
            names.push(name);
        }
    }

    // 2. the rows: the table's own condition, and every entry of the filter, must hold
    let mut conditions: Vec<String> = table.only.iter().map(|only| only.replace("{t}", "t")).collect();
    if let Some((column, place)) = &owner {
        conditions.push(format!("t.\"{column}\" = {place}"));
    }
    if let Some(filter) = request.filter.as_deref() {
        conditions.extend(build.filter(filter)?);
    }

    // 3. the order, always ended by the table's key so that no two rows are equal in it
    let mut keys: Vec<(String, bool, String)> = Vec::new();
    for part in request.order.as_deref().unwrap_or_default().split(',').map(str::trim).filter(|part| !part.is_empty()) {
        let (column, is_descending) = match part.split_whitespace().collect::<Vec<_>>().as_slice() {
            [column] | [column, "asc"] => (*column, false),
            [column, "desc"] => (*column, true),
            _ => return Err(format!("order '{part}' is a column, then asc or desc")),
        };
        let datatype = build.datatype(column)?.to_string();
        if datatype.ends_with("[]") || datatype == "jsonb" {
            return Err(format!("order: '{column}' is a list or JSON column"));
        }
        if keys.iter().any(|(name, _, _)| name == column) {
            return Err(format!("order: '{column}' is named twice"));
        }
        keys.push((column.to_string(), is_descending, datatype));
    }
    match &table.key {
        Some(key) if !keys.iter().any(|(name, _, _)| name == key) => {
            let is_descending = keys.last().is_none_or(|(_, is_descending, _)| *is_descending);
            keys.push((key.clone(), is_descending, build.datatype(key)?.to_string()));
        }
        None if keys.is_empty() => return Err("order is required: the table has no key to order by".to_string()),
        _ => {}
    }

    // 4. the page: the rows that come after the last row of the page before. Postgres puts an
    // empty value last when ascending and first when descending, and so does this.
    if let Some(after) = request.after.as_deref() {
        let lost = "after does not belong to this list: start from the first page";
        let last: Vec<Option<String>> = URL_SAFE_NO_PAD.decode(after).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).filter(|last: &Vec<Option<String>>| last.len() == keys.len()).ok_or(lost)?;
        // where the page begins in the first column of the order, said alone so an index on that
        // column starts there: the rest of the condition is an OR, which no index starts from, and
        // without this a page costs as many rows as came before it
        if let ((column, is_descending, datatype), Some(value), true) = (&keys[0], &last[0], keys.len() > 1) {
            if *is_descending {
                conditions.push(format!("t.\"{column}\" <= {}", build.value(value.clone(), datatype)));
            } else if table.not_null.contains(column) {
                conditions.push(format!("t.\"{column}\" >= {}", build.value(value.clone(), datatype)));
            }
        }
        let mut steps = Vec::new();
        for (position, (column, is_descending, datatype)) in keys.iter().enumerate() {
            let mut step = Vec::new();
            for ((earlier, _, earlier_datatype), value) in keys[..position].iter().zip(&last) {
                step.push(match value {
                    Some(value) => format!("t.\"{earlier}\" = {}", build.value(value.clone(), earlier_datatype)),
                    None => format!("t.\"{earlier}\" IS NULL"),
                });
            }
            step.push(match (&last[position], is_descending) {
                // (a column that is never empty has no empty values to come last)
                (Some(value), false) if table.not_null.contains(column) => format!("t.\"{column}\" > {}", build.value(value.clone(), datatype)),
                (Some(value), false) => format!("(t.\"{column}\" > {} OR t.\"{column}\" IS NULL)", build.value(value.clone(), datatype)),
                (Some(value), true) => format!("t.\"{column}\" < {}", build.value(value.clone(), datatype)),
                (None, false) => "FALSE".to_string(),
                (None, true) => format!("t.\"{column}\" IS NOT NULL"),
            });
            steps.push(format!("({})", step.join(" AND ")));
        }
        conditions.push(format!("({})", steps.join(" OR ")));
    }

    // 5. the limit: one row more is read, to know whether another page follows
    let (limit_default, limit_max) = if request.is_export { (tuned().export_row_max, tuned().export_row_max) } else { (tuned().read_limit_default, tuned().read_limit_max) };
    let limit = match request.limit.as_deref() {
        None => limit_default,
        Some(text) => text.parse::<usize>().ok().filter(|limit| (1..=limit_max).contains(limit)).ok_or_else(|| format!("limit is a number from 1 to {limit_max}"))?,
    };
    let place = build.value((if request.is_export { limit } else { limit + 1 }).to_string(), "bigint");

    let order: Vec<String> = keys.iter().map(|(column, is_descending, _)| format!("t.\"{column}\"{}", if *is_descending { " DESC" } else { "" })).collect();
    let key_texts: String = keys.iter().map(|(column, _, _)| format!(", t.\"{column}\"::text")).collect();
    let filter = if conditions.is_empty() { String::new() } else { format!(" WHERE {}", conditions.join(" AND ")) };
    let flat = format!("SELECT {} FROM \"{}\" t{filter} ORDER BY {} LIMIT {place}", selected.join(", "), table.name, order.join(", "));
    // the columns as they are, then each key as text for `after`: the rows become JSON here (`encode`), not in Postgres
    let sql = format!("SELECT {}{key_texts} FROM \"{}\" t{filter} ORDER BY {} LIMIT {place}", selected.join(", "), table.name, order.join(", "));
    Ok(Plan { sql, flat, values: build.values, limit, keys: keys.len() })
}

// The statement that copies a read out as CSV, its first line the columns' names. `COPY` takes no
// values beside it, so each is written into the statement as a quoted text, which Postgres then
// turns into its column's type exactly as it does for a read.
pub fn export_sql(table: &Table, tables: &Tables, request: &Request) -> Result<String, String> {
    let plan = plan(table, tables, request)?;
    Ok(format!("COPY ({}) TO STDOUT WITH (FORMAT csv, HEADER true)", inlined(&plan.flat, &plan.values)?))
}

// The statement with each value's place (`($3::text)`) replaced by the value as a quoted text.
// One pass over the statement as the engine wrote it: what a value holds is written out and never
// read again, so a value that looks like a place is only text.
fn inlined(sql: &str, values: &[String]) -> Result<String, String> {
    if values.iter().any(|value| value.contains('\0')) {
        return Err("a value holds a character that cannot be stored (\\u0000)".to_string());
    }
    let mut out = String::with_capacity(sql.len() + values.iter().map(|value| value.len() + 8).sum::<usize>());
    let mut rest = sql;
    while let Some(start) = rest.find("($") {
        let after = &rest[start + 2..];
        let digits = after.bytes().take_while(u8::is_ascii_digit).count();
        let value = after[digits..].strip_prefix("::text)").and_then(|_| after[..digits].parse::<usize>().ok()).and_then(|number| values.get(number.checked_sub(1)?));
        match value {
            Some(value) => {
                out.push_str(&rest[..start]);
                // E'...': a backslash and a quote are both written twice, whatever the server's settings
                out.push_str("(E'");
                out.push_str(&value.replace('\\', "\\\\").replace('\'', "''"));
                out.push_str("'::text)");
                rest = &after[digits + "::text)".len()..];
            }
            // not a place: passed on as it is
            None => {
                out.push_str(&rest[..start + 2]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    Ok(out)
}

// What a group route was sent, each as its text in the query string.
#[derive(Default)]
pub struct GroupRequest {
    pub group: Option<String>,
    pub sum: Option<String>,
    pub avg: Option<String>,
    pub min: Option<String>,
    pub max: Option<String>,
    pub filter: Option<String>,
    pub limit: Option<String>,
    // not from the query string, set by a /my route: only the caller's own rows are counted
    pub owner: Option<(String, i64)>,
}

impl GroupRequest {
    pub fn read(pairs: Vec<(String, String)>) -> Result<GroupRequest, String> {
        let mut request = GroupRequest::default();
        for (key, value) in pairs {
            let place = match key.as_str() {
                "group" => &mut request.group,
                "sum" => &mut request.sum,
                "avg" => &mut request.avg,
                "min" => &mut request.min,
                "max" => &mut request.max,
                "filter" => &mut request.filter,
                "limit" => &mut request.limit,
                _ => return Err(format!("'{key}' is not accepted")),
            };
            if place.replace(value).is_some() {
                return Err(format!("'{key}' is sent twice"));
            }
        }
        Ok(request)
    }
}

// Rows counted by the values of one to `GROUP_COLUMN_MAX` columns: one row of the answer for each
// combination found, with how many rows have it (`count`), the largest first. `sum`, `avg`, `min`
// and `max` each add what they are of one column (`rating_sum`). The different values of a column
// are its groups, so this is also how they are listed; a list column's groups are the values its
// lists hold.
fn group_plan(table: &Table, request: &GroupRequest) -> Result<Plan, String> {
    let mut build = Build { table, values: Vec::new(), conditions: 0 };
    let is_plain = |datatype: &str| !datatype.ends_with("[]") && datatype != "jsonb";
    let Some(named) = request.group.as_deref().filter(|named| !named.trim().is_empty()) else { return Err("'group' is required: the columns to count the rows by".to_string()) };
    let groups: Vec<&str> = named.split(',').map(str::trim).collect();
    if groups.len() > GROUP_COLUMN_MAX {
        return Err(format!("group holds at most {GROUP_COLUMN_MAX} columns"));
    }
    // a list column is counted by its values: every value a row's list holds is a group (the tags
    // in use), so the row is spread into one row a value before the counting
    let mut spread = String::new();
    let mut by: Vec<String> = Vec::new();
    for (position, column) in groups.iter().enumerate() {
        let datatype = build.datatype(column)?;
        if datatype == "jsonb" {
            return Err(format!("group: '{column}' is a JSON column"));
        }
        if groups[..position].contains(column) {
            return Err(format!("group: '{column}' is named twice"));
        }
        // every row of the answer says how many rows it stands for, under this name
        if *column == GROUP_COUNT {
            return Err(format!("group: the row already has '{GROUP_COUNT}', how many rows the group holds, so a column of that name cannot be grouped by"));
        }
        if datatype.ends_with("[]") {
            spread.push_str(&format!(" CROSS JOIN LATERAL unnest(t.\"{column}\") AS \"v{position}\"(v)"));
            by.push(format!("\"v{position}\".v"));
        } else {
            by.push(format!("t.\"{column}\""));
        }
    }
    let mut selected: Vec<String> = groups.iter().zip(&by).map(|(column, value)| if value.starts_with("t.") { value.clone() } else { format!("{value} AS \"{column}\"") }).collect();
    let mut names: Vec<String> = groups.iter().map(|column| column.to_string()).collect();
    selected.push(format!("count(*) AS \"{GROUP_COUNT}\""));
    names.push(GROUP_COUNT.to_string());
    for (take, of) in [("sum", &request.sum), ("avg", &request.avg), ("min", &request.min), ("max", &request.max)] {
        let Some(column) = of.as_deref().map(str::trim) else { continue };
        let datatype = build.datatype(column)?;
        if !is_plain(datatype) || (!is_number(datatype) && (take == "sum" || take == "avg")) {
            return Err(format!("'{take}' cannot be taken of '{column}', a {datatype} column"));
        }
        let name = format!("{column}_{take}");
        // a column grouped by, the count, or what was taken before it
        if names.contains(&name) {
            return Err(format!("'{take}' of '{column}' would be '{name}', and the row already has '{name}'"));
        }
        selected.push(format!("{take}(t.\"{column}\") AS \"{name}\""));
        names.push(name);
    }

    // the rows counted: the table's own condition, the caller's own on /my, and the filter
    let mut conditions: Vec<String> = table.only.iter().map(|only| only.replace("{t}", "t")).collect();
    if let Some((column, id)) = &request.owner {
        if !table.owner.contains(column) {
            return Err(format!("table '{}' has no owner column '{column}'", table.name));
        }
        let place = build.value(id.to_string(), "bigint");
        conditions.push(format!("t.\"{column}\" = {place}"));
    }
    if let Some(filter) = request.filter.as_deref() {
        conditions.extend(build.filter(filter)?);
    }
    let limit = match request.limit.as_deref() {
        None => tuned().read_limit_default,
        Some(text) => text.parse::<usize>().ok().filter(|limit| (1..=tuned().read_limit_max).contains(limit)).ok_or_else(|| format!("limit is a number from 1 to {}", tuned().read_limit_max))?,
    };
    // one group more is read, to know whether some were left out
    let place = build.value((limit + 1).to_string(), "bigint");
    let filter = if conditions.is_empty() { String::new() } else { format!(" WHERE {}", conditions.join(" AND ")) };
    let sql = format!("SELECT row_to_json(r)::text FROM (SELECT {} FROM \"{}\" t{spread}{filter} GROUP BY {} ORDER BY count(*) DESC, {} LIMIT {place}) r", selected.join(", "), table.name, by.join(", "), by.join(", "));
    Ok(Plan { sql, flat: String::new(), values: build.values, limit, keys: 0 })
}

// The groups asked for, as the JSON the route answers: {"rows": [...], "is_more": false}.
// `is_more`: there are more groups than `limit`, and the smallest were left out.
pub async fn groups(pool: &Pool, table: &Table, request: &GroupRequest) -> Result<Vec<u8>, Failure> {
    let plan = group_plan(table, request).map_err(|message| Failure::new(StatusCode::BAD_REQUEST, message))?;
    let client = pool.get().await.map_err(|error| {
        eprintln!("electron: read: {error}");
        Failure::new(StatusCode::SERVICE_UNAVAILABLE, "postgres cannot be reached")
    })?;
    let values: Vec<(&(dyn ToSql + Sync), Type)> = plan.values.iter().map(|value| (value as &(dyn ToSql + Sync), Type::TEXT)).collect();
    // every matching row is read, so the call is bounded by time: past it, it is stopped on the server too
    let cancel = client.cancel_token();
    let found = match tokio::time::timeout(std::time::Duration::from_secs(GROUP_TIMEOUT_SEC), crate::postgres::rows(&client, &plan.sql, &values)).await {
        Ok(found) => found.map_err(|error| match error.as_db_error() {
            Some(database) if database.code().code().starts_with("22") => Failure::new(StatusCode::BAD_REQUEST, database.message().to_string()),
            _ => {
                eprintln!("electron: read: {error}");
                Failure::new(StatusCode::INTERNAL_SERVER_ERROR, "something went wrong")
            }
        })?,
        Err(_) => {
            let _ = cancel.cancel_query(crate::postgres::tls()).await;
            return Err(Failure::new(StatusCode::GATEWAY_TIMEOUT, format!("the read was stopped after {GROUP_TIMEOUT_SEC} seconds: narrow it with a filter")));
        }
    };
    let shown = &found[..found.len().min(plan.limit)];
    let mut answer = Vec::with_capacity(shown.iter().map(|row| row.get::<_, &str>(0).len() + 1).sum::<usize>() + 48);
    answer.extend_from_slice(b"{\"rows\":[");
    for (position, row) in shown.iter().enumerate() {
        if position > 0 {
            answer.push(b',');
        }
        answer.extend_from_slice(row.get::<_, &str>(0).as_bytes());
    }
    answer.extend_from_slice(if found.len() > plan.limit { b"],\"is_more\":true}" } else { b"],\"is_more\":false}" });
    Ok(answer)
}

// The rows asked for, as the JSON the route answers: {"rows": [...], "after": "..." or null}.
// `after` is what the caller sends back to get the next page; null on the last one.
pub async fn rows(shared: &std::sync::Arc<crate::postgres::Shared>, tables: &Tables, table: &Table, request: &Request) -> Result<Vec<u8>, Failure> {
    let plan = plan(table, tables, request).map_err(|message| Failure::new(StatusCode::BAD_REQUEST, message))?;
    // every value is text, said so up front; the statement is kept on the connection (`postgres::kept`)
    let values: Vec<(&(dyn ToSql + Sync), Type)> = plan.values.iter().map(|value| (value as &(dyn ToSql + Sync), Type::TEXT)).collect();
    let unreachable = |error: String| {
        eprintln!("electron: read: {error}");
        Failure::new(StatusCode::SERVICE_UNAVAILABLE, "postgres cannot be reached")
    };
    let mut asked = crate::postgres::rows(&*shared.read(&plan.sql).await.map_err(unreachable)?, &plan.sql, &values).await;
    // the connection went away under the read (the database restarted, or changed over to its
    // standby): a read changes nothing, so it is asked once more, on another connection
    if asked.as_ref().is_err_and(tokio_postgres::Error::is_closed) {
        asked = crate::postgres::rows(&*shared.read(&plan.sql).await.map_err(unreachable)?, &plan.sql, &values).await;
    }
    let found = asked.map_err(|error| match error.as_db_error() {
        // a value Postgres cannot turn into the column's type: its own words say which and why
        Some(database) if database.code().code().starts_with("22") => Failure::new(StatusCode::BAD_REQUEST, database.message().to_string()),
        _ if error.is_closed() => unreachable(error.to_string()),
        _ => crate::router::response::stopped(&error).unwrap_or_else(|| {
            eprintln!("electron: read: {error}");
            Failure::new(StatusCode::INTERNAL_SERVER_ERROR, "something went wrong")
        }),
    })?;

    let page = &found[..found.len().min(plan.limit)];
    let mut answer = Vec::with_capacity(page.len() * 256 + 64);
    answer.extend_from_slice(b"{\"rows\":[");
    if let Some(first) = page.first() {
        // what the read selected, without the keys that follow it
        let columns = &first.columns()[..first.len() - plan.keys];
        let keys = Writer::keys(&columns.iter().map(|column| column.name().to_string()).collect::<Vec<_>>());
        let writer = Writer::new(columns, Style::Api).ok_or_else(|| {
            eprintln!("electron: read: a column of '{}' has a type that cannot be written", table.name);
            Failure::new(StatusCode::INTERNAL_SERVER_ERROR, "something went wrong")
        })?;
        for (position, row) in page.iter().enumerate() {
            if position > 0 {
                answer.push(b',');
            }
            writer.row_keyed(&mut answer, row, &keys);
        }
    }
    answer.extend_from_slice(b"],\"after\":");
    match page.last().filter(|_| found.len() > plan.limit) {
        Some(last) => {
            let key: Vec<Option<String>> = (last.len() - plan.keys..last.len()).map(|position| last.get(position)).collect();
            let after = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&key).expect("texts are written as JSON"));
            answer.extend_from_slice(format!("\"{after}\"").as_bytes());
        }
        None => answer.extend_from_slice(b"null"),
    }
    answer.push(b'}');
    Ok(answer)
}

// The tables that may be read, by name, each made once at startup.
pub type Tables = HashMap<&'static str, Table>;

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> Table {
        let column = [("id", "bigint"), ("name", "text"), ("role", "smallint"), ("created_at", "timestamptz"), ("tags", "text[]"), ("data", "jsonb")];
        Table { name: "item".to_string(), column: column.iter().map(|(name, datatype)| (name.to_string(), datatype.to_string())).collect(), key: Some("id".to_string()), not_null: vec!["id".to_string()], only: None, owner: vec!["created_by_id".to_string()] }
    }

    // the tables a relation may reach: `item` itself, and `note`, whose rows belong to an item
    fn tables() -> Tables {
        let note = [("id", "bigint"), ("item_id", "bigint"), ("text", "text"), ("score", "integer"), ("data", "jsonb")];
        let mut tables = Tables::new();
        tables.insert("item", table());
        tables.insert("note", Table { name: "note".to_string(), column: note.iter().map(|(name, datatype)| (name.to_string(), datatype.to_string())).collect(), key: Some("id".to_string()), not_null: vec!["id".to_string()], only: None, owner: vec!["created_by_id".to_string()] });
        tables
    }

    fn request(column: Option<&str>, filter: Option<&str>, order: Option<&str>, limit: Option<&str>, after: Option<&str>) -> Request {
        let text = |value: Option<&str>| value.map(str::to_string);
        Request { column: text(column), filter: text(filter), order: text(order), limit: text(limit), after: text(after), relation: None, owner: None, is_export: false }
    }

    fn refused(request: Request) -> String {
        plan(&table(), &tables(), &request).expect_err("the read is refused")
    }

    // Where rows are owned: the rows, and the rows a relation brings, are the caller's only; the
    // owner's id is one value, used by both.
    #[test]
    fn a_read_of_owned_rows_takes_the_owners_only() {
        let owned = Request { owner: Some(("created_by_id".to_string(), 7)), relation: Some(r#"[{"table": "note", "from": "id", "to": "item_id", "take": "count"}]"#.to_string()), column: Some("id".to_string()), ..Request::default() };
        let plan = plan(&table(), &tables(), &owned).unwrap();
        assert_eq!(plan.sql, r#"SELECT t."id", (SELECT count(*) FROM "note" o WHERE o."item_id" = t."id" AND o."created_by_id" = ($1::text)::bigint) AS "note_count", t."id"::text FROM "item" t WHERE t."created_by_id" = ($1::text)::bigint ORDER BY t."id" DESC LIMIT ($2::text)::bigint"#);
        assert_eq!(plan.values, ["7", "101"]);
        let other = Request { owner: Some(("user_id".to_string(), 7)), ..Request::default() };
        assert_eq!(super::plan(&table(), &tables(), &other).unwrap_err(), "table 'item' has no owner column 'user_id'");
    }

    // An export is the same read as plain columns in one COPY, its values written into it as
    // quoted texts: a quote or a backslash in one stays inside its text.
    #[test]
    fn an_export_is_the_read_copied_out_with_its_values_quoted() {
        let export = |filter: &str, more: Request| export_sql(&table(), &tables(), &Request { filter: Some(filter.to_string()), column: Some("id,name".to_string()), is_export: true, ..more });
        assert_eq!(
            export(r#"[["name","=","O'Neil \\ x"],["role","in",[2,3]]]"#, Request { owner: Some(("created_by_id".to_string(), 7)), limit: Some("500".to_string()), ..Request::default() }).unwrap(),
            r#"COPY (SELECT t."id", t."name" FROM "item" t WHERE t."created_by_id" = (E'7'::text)::bigint AND t."name" = (E'O''Neil \\ x'::text)::text AND t."role" = ANY(ARRAY(SELECT jsonb_array_elements_text((E'["2","3"]'::text)::jsonb))::smallint[]) ORDER BY t."id" DESC LIMIT (E'500'::text)::bigint) TO STDOUT WITH (FORMAT csv, HEADER true)"#
        );
        // every row found, up to what a file may hold; no page and no relation
        assert!(export("[]", Request::default()).unwrap().contains(&format!("LIMIT (E'{}'::text)::bigint", tuned().export_row_max)));
        assert_eq!(export("[]", Request { limit: Some((tuned().export_row_max + 1).to_string()), ..Request::default() }).unwrap_err(), format!("limit is a number from 1 to {}", tuned().export_row_max));
        assert_eq!(export("[]", Request { after: Some("x".to_string()), ..Request::default() }).unwrap_err(), "'after' is not accepted: an export sends every row found, as plain columns");
        assert_eq!(export("[]", Request { relation: Some("[]".to_string()), ..Request::default() }).unwrap_err(), "'relation' is not accepted: an export sends every row found, as plain columns");
        // a value 1 and a value 10 each go to their own place
        let many = format!("[{}]", (1..=11).map(|number| format!(r#"["id","!=",{number}]"#)).collect::<Vec<_>>().join(","));
        let sql = export(&many, Request::default()).unwrap();
        assert!(sql.contains(r#"t."id" <> (E'1'::text)::bigint AND t."id" <> (E'2'::text)::bigint"#) && sql.contains(r#"t."id" <> (E'10'::text)::bigint AND t."id" <> (E'11'::text)::bigint"#) && !sql.contains('$'), "{sql}");
    }

    // Rows counted by the values of columns: one statement, the largest group first.
    #[test]
    fn rows_are_counted_by_the_values_of_columns() {
        let group = |request: GroupRequest| group_plan(&table(), &request);
        let text = |value: &str| Some(value.to_string());
        let plan = group(GroupRequest { group: text("role, name"), sum: text("id"), max: text("created_at"), filter: text(r#"[["role",">",1]]"#), owner: Some(("created_by_id".to_string(), 7)), limit: text("50"), ..GroupRequest::default() }).unwrap();
        assert_eq!(plan.sql, r#"SELECT row_to_json(r)::text FROM (SELECT t."role", t."name", count(*) AS "count", sum(t."id") AS "id_sum", max(t."created_at") AS "created_at_max" FROM "item" t WHERE t."created_by_id" = ($1::text)::bigint AND t."role" > ($2::text)::smallint GROUP BY t."role", t."name" ORDER BY count(*) DESC, t."role", t."name" LIMIT ($3::text)::bigint) r"#);
        assert_eq!((plan.values, plan.limit), (vec!["7".to_string(), "1".to_string(), "51".to_string()], 50));
        let refused = |request: GroupRequest| group(request).unwrap_err();
        assert_eq!(refused(GroupRequest::default()), "'group' is required: the columns to count the rows by");
        assert_eq!(refused(GroupRequest { group: text("role,name,id,created_at"), ..GroupRequest::default() }), "group holds at most 3 columns");
        assert_eq!(refused(GroupRequest { group: text("role,role"), ..GroupRequest::default() }), "group: 'role' is named twice");
        assert_eq!(refused(GroupRequest { group: text("data"), ..GroupRequest::default() }), "group: 'data' is a JSON column");
        // a list column is counted by the values its lists hold
        let plan = group(GroupRequest { group: text("role,tags"), ..GroupRequest::default() }).unwrap();
        assert_eq!(plan.sql, r#"SELECT row_to_json(r)::text FROM (SELECT t."role", "v1".v AS "tags", count(*) AS "count" FROM "item" t CROSS JOIN LATERAL unnest(t."tags") AS "v1"(v) GROUP BY t."role", "v1".v ORDER BY count(*) DESC, t."role", "v1".v LIMIT ($1::text)::bigint) r"#);
        assert_eq!(refused(GroupRequest { group: text("password"), ..GroupRequest::default() }), "column 'password' cannot be read");
        assert_eq!(refused(GroupRequest { group: text("role"), sum: text("name"), ..GroupRequest::default() }), "'sum' cannot be taken of 'name', a text column");
        assert_eq!(refused(GroupRequest { group: text("role"), min: text("data"), ..GroupRequest::default() }), "'min' cannot be taken of 'data', a jsonb column");
        assert_eq!(refused(GroupRequest { group: text("role"), limit: text("0"), ..GroupRequest::default() }), "limit is a number from 1 to 1000");
        assert_eq!(refused(GroupRequest { group: text("role"), owner: Some(("user_id".to_string(), 7)), ..GroupRequest::default() }), "table 'item' has no owner column 'user_id'");
        // a row never has a key twice: not a column named as the count is, nor what is taken named as a column grouped by
        let clash = [("id", "bigint"), ("count", "integer"), ("rating", "integer"), ("rating_sum", "integer")];
        let clashing = Table { column: clash.iter().map(|(name, datatype)| (name.to_string(), datatype.to_string())).collect(), ..table() };
        let refused = |request: GroupRequest| group_plan(&clashing, &request).unwrap_err();
        assert_eq!(refused(GroupRequest { group: text("rating,count"), ..GroupRequest::default() }), "group: the row already has 'count', how many rows the group holds, so a column of that name cannot be grouped by");
        assert_eq!(refused(GroupRequest { group: text("rating_sum"), sum: text("rating"), ..GroupRequest::default() }), "'sum' of 'rating' would be 'rating_sum', and the row already has 'rating_sum'");
        assert!(group_plan(&clashing, &GroupRequest { group: text("rating"), sum: text("count"), max: text("rating_sum"), ..GroupRequest::default() }).is_ok());
        assert_eq!(GroupRequest::read(vec![("order".to_string(), "x".to_string())]).err().unwrap(), "'order' is not accepted");
        assert_eq!(GroupRequest::read(vec![("group".to_string(), "a".to_string()), ("group".to_string(), "b".to_string())]).err().unwrap(), "'group' is sent twice");
    }

    #[test]
    fn a_plain_read_takes_every_column_newest_first() {
        let plan = plan(&table(), &tables(), &Request::default()).unwrap();
        assert_eq!(plan.sql, r#"SELECT t."id", t."name", t."role", t."created_at", t."tags", t."data", t."id"::text FROM "item" t ORDER BY t."id" DESC LIMIT ($1::text)::bigint"#);
        assert_eq!((plan.values, plan.limit, plan.keys), (vec![(tuned().read_limit_default + 1).to_string()], tuned().read_limit_default, 1));
    }

    #[test]
    fn a_value_that_looks_like_a_place_stays_text() {
        // each place is filled once, from the statement as written: what a value holds is never read as a place
        let values = ["7".to_string(), "x'; DROP TABLE t; --".to_string(), "($2::text)".to_string(), "($1::text) \\ ($9::text)".to_string()];
        assert_eq!(
            inlined("a = ($1::text)::bigint AND b <> ($2::text) AND c <> ($3::text) AND d = ($4::text) LIMIT ($1::text) ($ ($x::text) ($12::text)", &values).unwrap(),
            "a = (E'7'::text)::bigint AND b <> (E'x''; DROP TABLE t; --'::text) AND c <> (E'($2::text)'::text) AND d = (E'($1::text) \\\\ ($9::text)'::text) LIMIT (E'7'::text) ($ ($x::text) ($12::text)"
        );
        assert!(inlined("($1::text)", &["a\0b".to_string()]).is_err());
    }

    #[test]
    fn every_operator_becomes_sql_with_its_values_apart() {
        let filter = r#"[["role", "=", 2], ["name", "ilike", "%ra%"], ["id", "in", [1, 2]], ["created_at", "between", ["2026-01-01", "2026-02-01"]], ["name", "is not null"], ["tags", "contains", ["a"]], ["data", "contains", {"x": 1}], {"or": [["role", "!=", 3], {"and": [["id", ">", 5], ["tags", "overlap", ["b", "c"]]]}]}]"#;
        let plan = plan(&table(), &tables(), &request(Some("id, name"), Some(filter), Some("role, created_at desc"), Some("10"), None)).unwrap();
        assert_eq!(
            plan.sql,
            concat!(
                r#"SELECT t."id", t."name", t."role"::text, t."created_at"::text, t."id"::text FROM "item" t WHERE "#,
                r#"t."role" = ($1::text)::smallint AND t."name" ILIKE ($2::text)::text AND t."id" = ANY(ARRAY(SELECT jsonb_array_elements_text(($3::text)::jsonb))::bigint[]) AND "#,
                r#"t."created_at" BETWEEN ($4::text)::timestamptz AND ($5::text)::timestamptz AND t."name" IS NOT NULL AND t."tags" @> ARRAY(SELECT jsonb_array_elements_text(($6::text)::jsonb))::text[] AND "#,
                r#"t."data" @> ($7::text)::jsonb AND (t."role" <> ($8::text)::smallint OR (t."id" > ($9::text)::bigint AND t."tags" && ARRAY(SELECT jsonb_array_elements_text(($10::text)::jsonb))::text[])) "#,
                r#"ORDER BY t."role", t."created_at" DESC, t."id" DESC LIMIT ($11::text)::bigint"#
            )
        );
        assert_eq!(plan.values, ["2", "%ra%", r#"["1","2"]"#, "2026-01-01", "2026-02-01", r#"["a"]"#, r#"{"x":1}"#, "3", "5", r#"["b","c"]"#, "11"]);
    }

    #[test]
    fn the_next_page_starts_after_the_last_row() {
        let after = |last: &[Option<&str>]| URL_SAFE_NO_PAD.encode(serde_json::to_vec(last).unwrap());
        let plan_of = |order: &str, last: &[Option<&str>]| plan(&table(), &tables(), &request(Some("id"), None, Some(order), None, Some(&after(last)))).unwrap();
        // descending: the rows before the last one; the key breaks a tie. Where the page begins in
        // the first column is said alone, in front, so an index on it starts there
        let plan = plan_of("role desc", &[Some("2"), Some("9")]);
        assert!(plan.sql.contains(r#"WHERE t."role" <= ($1::text)::smallint AND ((t."role" < ($2::text)::smallint) OR (t."role" = ($3::text)::smallint AND t."id" < ($4::text)::bigint)) ORDER BY t."role" DESC, t."id" DESC"#), "{}", plan.sql);
        assert_eq!(plan.values[..4], ["2", "2", "2", "9"]);
        // ascending: an empty value comes last, so after a value come the greater ones and the
        // empty ones; the key is never empty, so nothing is said of that
        let plan = plan_of("name", &[Some("ravi"), Some("9")]);
        assert!(plan.sql.contains(r#"WHERE (((t."name" > ($1::text)::text OR t."name" IS NULL)) OR (t."name" = ($2::text)::text AND t."id" > ($3::text)::bigint))"#), "{}", plan.sql);
        // the key alone, ascending: one comparison an index starts from
        let plan = plan_of("id", &[Some("9")]);
        assert!(plan.sql.contains(r#"WHERE ((t."id" > ($1::text)::bigint)) ORDER BY t."id" LIMIT"#), "{}", plan.sql);
        // after an empty value, ascending, only its ties are left
        let plan = plan_of("name", &[None, Some("9")]);
        assert!(plan.sql.contains(r#"WHERE ((FALSE) OR (t."name" IS NULL AND t."id" > ($1::text)::bigint))"#), "{}", plan.sql);
        // a cursor of another list, or not a cursor at all
        assert_eq!(refused(request(None, None, Some("role"), None, Some(&after(&[Some("1")])))), "after does not belong to this list: start from the first page");
        assert_eq!(refused(request(None, None, None, None, Some("not a cursor"))), "after does not belong to this list: start from the first page");
    }

    #[test]
    fn what_is_not_allowed_is_named() {
        let filter = |text: &str| refused(request(None, Some(text), None, None, None));
        assert_eq!(refused(request(Some("id,password"), None, None, None, None)), "column 'password' cannot be read");
        assert_eq!(plan(&table(), &tables(), &request(Some("*"), None, Some("id desc"), None, None)).unwrap().sql, plan(&table(), &tables(), &Request::default()).unwrap().sql);
        assert_eq!(refused(request(Some("*,id"), None, None, None, None)), "column '*' cannot be read");
        assert_eq!(refused(request(Some("id,id"), None, None, None, None)), "column 'id' is named twice");
        assert_eq!(filter("role = 2"), "filter is a JSON list of entries");
        assert_eq!(filter(r#"[["role", "=", 2, 3]]"#), "filter on 'role': '=' takes one value");
        assert_eq!(filter(r#"[["password", "=", "x"]]"#), "column 'password' cannot be read");
        assert_eq!(filter(r#"[["role", "=", null]]"#), "filter on 'role': null is asked with 'is null' or 'is not null'");
        assert_eq!(filter(r#"[["role", "is null", 1]]"#), "filter on 'role': 'is null' takes no value");
        assert_eq!(filter(r#"[["role", "like", "x"]]"#), "filter on 'role': 'like' needs a text column and a text pattern");
        assert_eq!(filter(r#"[["tags", "=", "a"]]"#), "filter on 'tags': '=' cannot compare a list or JSON column; use contains");
        assert_eq!(filter(r#"[["id", "in", []]]"#), format!("filter on 'id': a list holds 1 to {READ_LIST_MAX} values"));
        assert_eq!(filter(r#"[["id", "between", [1]]]"#), "filter on 'id': 'between' needs a list of two values");
        assert!(filter(r#"[["id", "~", 1]]"#).starts_with("filter on 'id': operator '~' is not one of"));
        assert_eq!(filter(r#"[{"or": []}]"#), "a filter group holds at least one entry");
        assert_eq!(filter(r#"[{"any": [["id", "=", 1]]}]"#), r#"a filter group is {"or": [...]} or {"and": [...]}"#);
        assert_eq!(filter(&format!("[{}]", vec![r#"["id", "=", 1]"#; READ_FILTER_MAX + 1].join(","))), format!("a filter holds at most {READ_FILTER_MAX} conditions"));
        assert_eq!(refused(request(None, None, Some("tags"), None, None)), "order: 'tags' is a list or JSON column");
        assert_eq!(refused(request(None, None, Some("role sideways"), None, None)), "order 'role sideways' is a column, then asc or desc");
        assert_eq!(refused(request(None, None, Some("role, role desc"), None, None)), "order: 'role' is named twice");
        assert_eq!(refused(request(None, None, None, Some("0"), None)), format!("limit is a number from 1 to {}", tuned().read_limit_max));
        assert_eq!(Request::read(vec![("page".to_string(), "2".to_string())]).err(), Some("'page' is not accepted".to_string()));
        assert_eq!(Request::read(vec![("limit".to_string(), "2".to_string()), ("limit".to_string(), "3".to_string())]).err(), Some("'limit' is sent twice".to_string()));
    }

    #[test]
    fn a_relation_adds_a_key_to_every_row() {
        let with = |relation: &str| plan(&table(), &tables(), &Request { column: Some("id".to_string()), relation: Some(relation.to_string()), ..Request::default() });
        let sql = with(r#"[{"table": "item", "from": "role", "to": "role", "take": "row", "column": "id,name"}, {"table": "note", "from": "id", "to": "item_id", "take": "rows", "limit": 3}, {"table": "note", "from": "id", "to": "item_id", "take": "count"}, {"table": "note", "from": "id", "to": "item_id", "take": "sum", "of": "score"}, {"table": "note", "from": "id", "to": "item_id", "take": "max", "of": "text"}]"#).unwrap().sql;
        assert_eq!(
            sql,
            concat!(
                r#"SELECT t."id", "#,
                r#"(SELECT row_to_json(x) FROM (SELECT o."id", o."name" FROM "item" o WHERE o."role" = t."role" LIMIT 1) x) AS "item", "#,
                r#"(SELECT coalesce(json_agg(x), '[]'::json) FROM (SELECT o."id", o."item_id", o."text", o."score", o."data" FROM "note" o WHERE o."item_id" = t."id" ORDER BY o."item_id" DESC, o."id" DESC LIMIT 3) x) AS "note", "#,
                r#"(SELECT count(*) FROM "note" o WHERE o."item_id" = t."id") AS "note_count", "#,
                r#"(SELECT sum(o."score") FROM "note" o WHERE o."item_id" = t."id") AS "note_sum", "#,
                r#"(SELECT max(o."text") FROM "note" o WHERE o."item_id" = t."id") AS "note_max", t."id"::text FROM "item" t ORDER BY t."id" DESC LIMIT ($1::text)::bigint"#
            )
        );
        let refused = |relation: &str| with(relation).expect_err("the relation is refused");
        assert_eq!(refused(r#"[{"table": "secret", "from": "id", "to": "id", "take": "row"}]"#), "relation: table 'secret' cannot be read");
        assert_eq!(refused(r#"[{"table": "note", "from": "id", "to": "password", "take": "count"}]"#), "relation: column 'password' of 'note' cannot be read");
        assert_eq!(refused(r#"[{"table": "note", "from": "name", "to": "item_id", "take": "count"}]"#), "relation: 'name' and 'note.item_id' are not of the same datatype");
        assert_eq!(refused(r#"[{"table": "note", "from": "id", "to": "item_id", "take": "sum"}]"#), r#"relation: 'sum' needs "of", the column it is taken of"#);
        assert_eq!(refused(r#"[{"table": "note", "from": "id", "to": "item_id", "take": "avg", "of": "text"}]"#), "relation: 'avg' cannot be taken of 'text', a text column");
        assert_eq!(refused(r#"[{"table": "note", "from": "id", "to": "item_id", "take": "rows", "limit": 0}]"#), format!("relation: limit is a number from 1 to {READ_RELATION_ROWS_MAX}"));
        assert_eq!(refused(r#"[{"table": "note", "from": "id", "to": "item_id", "take": "all"}]"#), "relation: take 'all' is not one of row, rows, count, sum, avg, min, max");
        assert_eq!(refused(r#"[{"table": "note", "from": "id", "to": "item_id", "take": "count"}, {"table": "note", "from": "id", "to": "item_id", "take": "count"}]"#), "relation: the row already has 'note_count'");
        assert!(refused(r#"[{"table": "note", "from": "id", "to": "item_id", "take": "count", "where": "x"}]"#).starts_with("relation: 'where' is not accepted"));
        assert_eq!(refused(&format!("[{}]", [r#"{"table": "note", "from": "id", "to": "item_id", "take": "count"}"#; READ_RELATION_MAX + 1].join(","))), format!("a read holds at most {READ_RELATION_MAX} relations"));
    }
}
