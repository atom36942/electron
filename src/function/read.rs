// Read engine for every read route: columns, filter, order, keyset page. Table-agnostic: the route names table and readable columns.
// Speed: one trip, JSON written from raw column bytes (`encode.rs`), page by last row's values (index seek), never OFFSET.

mod relation;

use std::collections::HashMap;

use axum::http::StatusCode;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use futures_util::TryStreamExt;
use serde_json::Value;
use sha2::Digest;
use tokio_postgres::types::{ToSql, Type};

use crate::function::encode::{Style, Writer};
use crate::function::owner::Owner;
use crate::constant::{tuned, EXPORT_VALUE_SETTING, OWNER_ANY, MB_BYTES, POSTGRES_NAME_LENGTH_MAX, READ_AFTER_MARK_BYTES, READ_FILTER_MAX, READ_LIST_MAX, READ_RELATION_MAX};
use crate::router::input::Kind;
use crate::router::response::Failure;

// A readable table. `key`, the whole primary key, ends every order so a page is exact (a read route reaches only tables
// that have one: `access` refuses the others at start).
pub struct Table {
    pub name: String,
    pub column: Vec<(String, String)>,
    pub key: Vec<String>,
    // never null (`is_not_null` or key): `after` on it needs no `IS NULL`
    pub not_null: Vec<String>,
    // condition on every row, `{t}` = table name (`{t}."deactivated_at" IS NULL`); None: every row
    pub only: Option<&'static str>,
    // the route's `where` on the table (`access`): ANDed with the caller's filter, here and where a relation brings the table
    pub fixed: Option<Fixed>,
    // owner columns or paths, default first (route access `owner_column`); empty: no owner, read whole where rows are owned
    pub owner: Vec<Owner>,
    // columns an index leads (`schema::is_found_by`); a relation's `to` must be one
    pub found_by: Vec<String>,
}

#[derive(Default)]
pub struct Request {
    pub column: Option<String>,
    pub filter: Option<String>,
    pub order: Option<String>,
    pub limit: Option<String>,
    pub after: Option<String>,
    pub relation: Option<String>,
    // the owner as named (`OWNER_ANY`: any of them) and the caller's id; relations too
    pub owner: Option<(String, i64)>,
    // set by export routes: no `after`, each relation one column (`relation.rs`), `limit` up to file max
    pub is_export: bool,
    // export `label=true`: the table's words by column (`settings.json` `label.<table>`), written for their codes
    pub label: Option<serde_json::Map<String, Value>>,
}

// Every value sent as text, cast by Postgres: never in the SQL.
#[derive(Debug, PartialEq)]
struct Plan {
    // a page: the columns, then each order column as text for `after`; an export: the columns alone, what COPY writes (its
    // values as settings, `Build::is_setting`)
    sql: String,
    values: Vec<String>,
    limit: usize,
    keys: usize,
    // the list an `after` belongs to (`list_mark`)
    mark: String,
}

// A route's `where` on a table (`access`): conditions in the caller filter's form, checked at start against every column of
// the table (a blocked column filters, it is never answered). Not the caller's: no condition of it counts toward theirs.
#[derive(Clone)]
pub struct Fixed {
    filter: Value,
    column: Vec<(String, String)>,
}

impl Fixed {
    pub fn new(filter: &Value, column: Vec<(String, String)>) -> Result<Fixed, String> {
        let fixed = Fixed { filter: filter.clone(), column };
        match filter {
            Value::Array(entries) if !entries.is_empty() => fixed.condition("t", 0).map(|_| fixed),
            _ => Err("a list of one or more conditions, as a read's filter: [[\"status\", \"=\", 1]]".to_string()),
        }
    }

    // both held: this one's conditions, then `other`'s (one table, so one column list)
    pub fn and(&self, other: &Fixed) -> Result<Fixed, String> {
        let entries: Vec<Value> = [&self.filter, &other.filter].into_iter().filter_map(Value::as_array).flatten().cloned().collect();
        Fixed::new(&Value::Array(entries), self.column.clone())
    }

    // every column a condition names, groups included, each once
    pub fn columns(&self) -> Vec<String> {
        fn named(entry: &Value, found: &mut Vec<String>) {
            match entry {
                Value::Object(group) => group.values().filter_map(Value::as_array).flatten().for_each(|entry| named(entry, found)),
                Value::Array(parts) => {
                    if let Some(Value::String(column)) = parts.first().filter(|column| !found.iter().any(|known| Some(known.as_str()) == column.as_str())) {
                        found.push(column.clone());
                    }
                }
                _ => {}
            }
        }
        let mut found = Vec::new();
        self.filter.as_array().into_iter().flatten().for_each(|entry| named(entry, &mut found));
        found
    }

    // for a write's statement, which numbers its own values first: the condition on the table read as `alias`, its values the
    // statement's parameters after its own `before`, each sent as text
    pub fn condition(&self, alias: &str, before: usize) -> Result<(String, Vec<String>), String> {
        let table = Table { name: String::new(), column: self.column.clone(), key: Vec::new(), not_null: Vec::new(), only: None, fixed: None, owner: Vec::new(), found_by: Vec::new() };
        let mut build = Build { before, ..Build::new(&table) };
        let sql = build.fixed(self, alias)?;
        Ok((sql, build.values))
    }
}

pub(super) struct Build<'a> {
    table: &'a Table,
    // the columns a filter names (the table's readable ones; a `where`: every one) and the table's alias in the statement
    column: &'a [(String, String)],
    alias: String,
    values: Vec<String>,
    conditions: usize,
    // parameters the statement numbers before these (a write's own)
    before: usize,
    // export: `COPY` takes no parameter, so each value is a setting of the transaction (`EXPORT_VALUE_SETTING`), never SQL text
    is_setting: bool,
}

impl<'a> Build<'a> {
    pub(super) fn new(table: &'a Table) -> Build<'a> {
        Build { table, column: &table.column, alias: "t".to_string(), values: Vec::new(), conditions: 0, before: 0, is_setting: false }
    }

    pub(super) fn values(self) -> Vec<String> {
        self.values
    }

    pub(super) fn datatype(&self, column: &str) -> Result<&str, String> {
        self.table.column.iter().find(|(name, _)| name == column).map(|(_, datatype)| datatype.as_str()).ok_or_else(|| format!("column '{column}' cannot be read"))
    }

    // where a value sent as text stands: a parameter, or the export's setting
    fn placed(&mut self, text: String) -> String {
        self.values.push(text);
        let number = self.before + self.values.len();
        if self.is_setting { format!("current_setting('{EXPORT_VALUE_SETTING}{number}')") } else { format!("(${number}::text)") }
    }

    pub(super) fn value(&mut self, text: String, datatype: &str) -> String {
        format!("{}::{datatype}", self.placed(text))
    }

    // one compared value, cast by Postgres (which reads `now`, `today` ... on a time column itself)
    fn compared(&mut self, value: &Value, datatype: &str, column: &str) -> Result<String, String> {
        Ok(self.value(scalar(value, column)?, datatype))
    }

    // a route's `where` on a table read as `alias`: against every column, its conditions not counted as the caller's
    pub(super) fn fixed(&mut self, fixed: &Fixed, alias: &str) -> Result<String, String> {
        let Value::Array(entries) = &fixed.filter else { return Err("where is a list of conditions".to_string()) };
        let kept = (std::mem::replace(&mut self.alias, alias.to_string()), std::mem::take(&mut self.conditions));
        let parts: Result<Vec<String>, String> = entries.iter().map(|entry| self.entry(entry, &fixed.column)).collect();
        (self.alias, self.conditions) = kept;
        Ok(format!("({})", parts?.join(" AND ")))
    }

    fn list(&mut self, items: &[Value], datatype: &str, column: &str) -> Result<String, String> {
        if items.is_empty() || items.len() > READ_LIST_MAX {
            return Err(format!("filter on '{column}': a list holds 1 to {READ_LIST_MAX} values"));
        }
        let texts: Vec<Value> = items.iter().map(|item| scalar(item, column).map(Value::String)).collect::<Result<_, _>>()?;
        let place = self.placed(Value::Array(texts).to_string());
        Ok(format!("ARRAY(SELECT jsonb_array_elements_text({place}::jsonb))::{datatype}"))
    }

    // Owners (as named; `OWNER_ANY` every one of the table's) + place of caller's id; a name not among the table's owners is refused.
    pub(super) fn owner(&mut self, owner: &Option<(String, i64)>) -> Result<Option<(Vec<&'a Owner>, String)>, String> {
        let table = self.table;
        let Some((name, id)) = owner else { return Ok(None) };
        let named: Vec<&Owner> = if name == OWNER_ANY { table.owner.iter().collect() } else { table.owner.iter().filter(|known| known.name == *name).collect() };
        if named.is_empty() {
            return Err(format!("table '{}' has no owner column '{name}'", table.name));
        }
        Ok(Some((named, self.value(id.to_string(), "bigint"))))
    }

    // Table's `only`, owner (any of several: ORed), the route's `where`, and every filter entry, ANDed.
    pub(super) fn conditions(&mut self, owner: Option<&(Vec<&Owner>, String)>, filter: Option<&str>) -> Result<Vec<String>, String> {
        let table = self.table;
        let mut conditions: Vec<String> = table.only.iter().map(|only| only.replace("{t}", "t")).collect();
        if let Some((owners, place)) = owner {
            let each: Vec<String> = owners.iter().map(|owner| owner.condition("t", place)).collect();
            conditions.push(if let [one] = each.as_slice() { one.clone() } else { format!("({})", each.join(" OR ")) });
        }
        if let Some(fixed) = &table.fixed {
            conditions.push(self.fixed(fixed, "t")?);
        }
        if let Some(filter) = filter {
            conditions.extend(self.filter(filter)?);
        }
        Ok(conditions)
    }

    fn filter(&mut self, filter: &str) -> Result<Vec<String>, String> {
        let Ok(Value::Array(entries)) = serde_json::from_str::<Value>(filter) else { return Err("filter is a JSON list of entries".to_string()) };
        let column = self.column;
        entries.iter().map(|entry| self.entry(entry, column)).collect()
    }

    // ["column", "operator", value] or {"or": [...]} / {"and": [...]}; `column`: the ones it may name.
    fn entry(&mut self, entry: &Value, columns: &[(String, String)]) -> Result<String, String> {
        if let Value::Object(group) = entry {
            let (word, entries) = match (group.len(), group.get("or"), group.get("and")) {
                (1, Some(Value::Array(entries)), _) => (" OR ", entries),
                (1, _, Some(Value::Array(entries))) => (" AND ", entries),
                _ => return Err(r#"a filter group is {"or": [...]} or {"and": [...]}"#.to_string()),
            };
            if entries.is_empty() {
                return Err("a filter group holds at least one entry".to_string());
            }
            let parts: Vec<String> = entries.iter().map(|entry| self.entry(entry, columns)).collect::<Result<_, _>>()?;
            return Ok(format!("({})", parts.join(word)));
        }
        let Some([Value::String(column), Value::String(operator), rest @ ..]) = entry.as_array().map(Vec::as_slice) else {
            return Err(r#"a filter entry is ["column", "operator", value]"#.to_string());
        };
        self.conditions += 1;
        if self.conditions > READ_FILTER_MAX {
            return Err(format!("a filter holds at most {READ_FILTER_MAX} conditions"));
        }
        let datatype = columns.iter().find(|(name, _)| name == column).map(|(_, datatype)| datatype.clone()).ok_or_else(|| format!("column '{column}' cannot be read"))?;
        let (is_list, is_json) = (Kind::of(&datatype) == Kind::List, Kind::of(&datatype) == Kind::Json);
        let name = format!("{}.\"{column}\"", self.alias);
        let refuse = |why: &str| Err(format!("filter on '{column}': '{operator}' {why}"));
        match (operator.as_str(), rest) {
            ("is null", []) => Ok(format!("{name} IS NULL")),
            ("is not null", []) => Ok(format!("{name} IS NOT NULL")),
            ("is null" | "is not null", _) => refuse("takes no value"),
            (_, [value]) => match (operator.as_str(), value) {
                ("=" | "!=" | ">" | ">=" | "<" | "<=", _) if is_list || is_json => refuse("cannot compare a list or JSON column; use contains"),
                (compare @ ("=" | "!=" | ">" | ">=" | "<" | "<="), value) => {
                    let place = self.compared(value, &datatype, column)?;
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
                    let (from, to) = (self.compared(&items[0], &datatype, column)?, self.compared(&items[1], &datatype, column)?);
                    Ok(format!("{name} BETWEEN {from} AND {to}"))
                }
                ("between", _) => refuse("needs a list of two values"),
                (both @ ("contains" | "overlap"), Value::Array(items)) if is_list => {
                    let list = self.list(items, &datatype, column)?;
                    Ok(format!("{name} {} {list}", if both == "contains" { "@>" } else { "&&" }))
                }
                ("contains", value) if is_json => {
                    let place = self.placed(value.to_string());
                    Ok(format!("{name} @> {place}::jsonb"))
                }
                ("contains" | "overlap", _) => refuse("needs a list column and a list (contains also takes a JSON column)"),
                _ => Err(format!("filter on '{column}': operator '{operator}' is not one of =, !=, >, >=, <, <=, in, not in, between, like, ilike, is null, is not null, contains, overlap")),
            },
            _ => refuse("takes one value"),
        }
    }
}

// `order`: "column [asc|desc], ..."; each a column `datatype_of` knows, not a list or JSON, once. A read's and a relation's.
fn order_of(text: &str, datatype_of: impl Fn(&str) -> Result<String, String>) -> Result<Vec<(String, bool, String)>, String> {
    let mut keys: Vec<(String, bool, String)> = Vec::new();
    for part in text.split(',').map(str::trim).filter(|part| !part.is_empty()) {
        let (column, is_descending) = match part.split_whitespace().collect::<Vec<_>>().as_slice() {
            [column] | [column, "asc"] => (*column, false),
            [column, "desc"] => (*column, true),
            _ => return Err(format!("order '{part}' is a column, then asc or desc")),
        };
        let datatype = datatype_of(column)?;
        if matches!(Kind::of(&datatype), Kind::List | Kind::Json) {
            return Err(format!("order: '{column}' is a list or JSON column"));
        }
        if keys.iter().any(|(name, _, _)| name == column) {
            return Err(format!("order: '{column}' is named twice"));
        }
        keys.push((column.to_string(), is_descending, datatype));
    }
    Ok(keys)
}

// `column`: "a, b", or none or `*` for every readable one; each readable, once (else a row would hold a key twice). A read's and a relation's.
fn columns_of(text: Option<&str>, readable: &[(String, String)], unreadable: impl Fn(&str) -> String) -> Result<Vec<String>, String> {
    let columns: Vec<String> = match text {
        None | Some(COLUMN_ALL) => readable.iter().map(|(name, _)| name.clone()).collect(),
        Some(named) => named.split(',').map(|name| name.trim().to_string()).collect(),
    };
    for (position, column) in columns.iter().enumerate() {
        if !readable.iter().any(|(name, _)| name == column) {
            return Err(unreadable(column));
        }
        if columns[..position].contains(column) {
            return Err(format!("column '{column}' is named twice"));
        }
    }
    Ok(columns)
}

// Quoted into the SQL, so only these characters.
fn is_key_name(name: &str) -> bool {
    name.len() <= POSTGRES_NAME_LENGTH_MAX && name.starts_with(|first: char| first.is_ascii_lowercase()) && name.chars().all(|letter| letter.is_ascii_lowercase() || letter.is_ascii_digit() || letter == '_')
}

// Never of a list, JSON, boolean or uuid (Postgres has no min or max of them); sum/avg only of a number.
pub(super) fn is_aggregated(datatype: &str, take: &str) -> bool {
    match Kind::of(datatype) {
        Kind::List | Kind::Json | Kind::Bool => false,
        Kind::Int | Kind::Number => true,
        Kind::Text => datatype != "uuid" && take != "sum" && take != "avg",
    }
}

// Sent: 1..=max; not sent: default.
pub(super) fn limit_of(text: Option<&str>, default: usize, max: usize) -> Result<usize, String> {
    match text {
        None => Ok(default),
        Some(text) => text.parse::<usize>().ok().filter(|limit| (1..=max).contains(limit)).ok_or_else(|| format!("limit is a number from 1 to {max}")),
    }
}

pub(super) fn where_of(conditions: &[String]) -> String {
    if conditions.is_empty() { String::new() } else { format!(" WHERE {}", conditions.join(" AND ")) }
}

fn scalar(value: &Value, column: &str) -> Result<String, String> {
    match value {
        Value::String(text) => Ok(text.clone()),
        Value::Number(number) => Ok(number.to_string()),
        Value::Bool(flag) => Ok(flag.to_string()),
        Value::Null => Err(format!("filter on '{column}': null is asked with 'is null' or 'is not null'")),
        _ => Err(format!("filter on '{column}': a single value is a text, a number, true or false")),
    }
}

pub const COLUMN_ALL: &str = "*";

fn plan(table: &Table, tables: &Tables, request: &Request) -> Result<Plan, String> {
    let mut build = Build { is_setting: request.is_export, ..Build::new(table) };
    // owner's id place, shared by rows and relations
    let owner = build.owner(&request.owner)?;

    // 1. columns
    let columns = columns_of(request.column.as_deref(), &table.column, |column| format!("column '{column}' cannot be read"))?;
    let mut selected: Vec<String> = columns.iter().map(|column| format!("t.\"{column}\"")).collect();
    // a labeled column's code as its word; a code without one stays the number
    if let Some(label) = &request.label {
        for (column, select) in columns.iter().zip(selected.iter_mut()) {
            if let Some(words) = label.get(column.as_str()).filter(|words| words.as_object().is_some_and(|words| !words.is_empty())) {
                let words = build.value(words.to_string(), "jsonb");
                *select = format!("coalesce({words} ->> t.\"{column}\"::text, t.\"{column}\"::text) AS \"{column}\"");
            }
        }
    }

    // 1b. relations: each key must not clash with a row key (export: each one column of the file)
    if let Some(relations) = request.relation.as_deref() {
        let Ok(Value::Array(entries)) = serde_json::from_str::<Value>(relations) else { return Err("relation is a JSON list of relations".to_string()) };
        if entries.len() > READ_RELATION_MAX {
            return Err(format!("a read holds at most {READ_RELATION_MAX} relations"));
        }
        let mut names = columns.clone();
        for entry in &entries {
            let (name, sql) = relation::relation(&mut build, table, tables, entry, owner.as_ref().map(|(_, place)| place.as_str()), request.is_export)?;
            if names.contains(&name) {
                return Err(format!("relation: the row already has '{name}': name this relation's key with \"as\""));
            }
            selected.push(format!("{sql} AS \"{name}\""));
            names.push(name);
        }
    }

    // 2. rows
    let mut conditions = build.conditions(owner.as_ref(), request.filter.as_deref())?;

    // 3. order, ended by the whole key so no ties
    let mut keys = order_of(request.order.as_deref().unwrap_or_default(), |column| build.datatype(column).map(str::to_string))?;
    let is_descending = keys.last().is_none_or(|(_, is_descending, _)| *is_descending);
    for key in table.key.iter().filter(|key| !keys.iter().any(|(name, _, _)| name == *key)).collect::<Vec<_>>() {
        keys.push((key.clone(), is_descending, build.datatype(key)?.to_string()));
    }
    if keys.is_empty() {
        return Err(format!("table '{}' has no primary key to order by", table.name));
    }
    let mark = list_mark(table, &keys, request);

    // 4. page: rows after the last of the previous page. Nulls last ascending, first descending, as Postgres.
    if let Some(after) = request.after.as_deref() {
        let lost = "after does not belong to this list: start from the first page";
        let cursor: Vec<Option<String>> = URL_SAFE_NO_PAD.decode(after).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).ok_or(lost)?;
        let Some((_, last)) = cursor.split_first().filter(|(cursor_mark, last)| cursor_mark.as_deref() == Some(mark.as_str()) && last.len() == keys.len()) else { return Err(lost.to_string()) };
        // first order column's bound alone so its index starts there: the OR below is unindexable, else a page costs all rows before it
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
            for ((earlier, _, earlier_datatype), value) in keys[..position].iter().zip(last) {
                step.push(match value {
                    Some(value) => format!("t.\"{earlier}\" = {}", build.value(value.clone(), earlier_datatype)),
                    None => format!("t.\"{earlier}\" IS NULL"),
                });
            }
            step.push(match (&last[position], is_descending) {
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

    // 5. limit: one extra row tells whether another page follows
    let (limit_default, limit_max) = if request.is_export { (tuned().export_row_max, tuned().export_row_max) } else { (tuned().read_limit_default, tuned().read_limit_max) };
    let limit = limit_of(request.limit.as_deref(), limit_default, limit_max)?;
    let place = build.value((if request.is_export { limit } else { limit + 1 }).to_string(), "bigint");

    let order: Vec<String> = keys.iter().map(|(column, is_descending, _)| format!("t.\"{column}\"{}", if *is_descending { " DESC" } else { "" })).collect();
    // a page: raw columns, then each order column as text for `after`; JSON built in `encode`, not Postgres
    let key_texts: String = if request.is_export { String::new() } else { keys.iter().map(|(column, _, _)| format!(", t.\"{column}\"::text")).collect() };
    let sql = format!("SELECT {}{key_texts} FROM \"{}\" t{} ORDER BY {} LIMIT {place}", selected.join(", "), table.name, where_of(&conditions), order.join(", "));
    Ok(Plan { sql, values: build.values, limit, keys: if request.is_export { 0 } else { keys.len() }, mark })
}

// What an `after` belongs to: the table, the order, the caller's filter, the owner and the route's where. A page's `after`
// carries it, so one of another list (same number of order columns, castable values) is refused, not answered as a wrong page.
fn list_mark(table: &Table, keys: &[(String, bool, String)], request: &Request) -> String {
    let order: Vec<(&str, bool)> = keys.iter().map(|(column, is_descending, _)| (column.as_str(), *is_descending)).collect();
    let filter = request.filter.as_deref().and_then(|filter| serde_json::from_str::<Value>(filter).ok());
    let listed = serde_json::json!([table.name, order, filter, request.owner, table.fixed.as_ref().map(|fixed| &fixed.filter)]);
    let hashed = sha2::Sha256::digest(listed.to_string().as_bytes());
    URL_SAFE_NO_PAD.encode(&hashed[..READ_AFTER_MARK_BYTES])
}

// COPY takes no parameters: each value is a setting of the export's transaction (`export::csv` sets them), read where it stands.
pub fn export_sql(table: &Table, tables: &Tables, request: &Request) -> Result<(String, Vec<String>), String> {
    let plan = plan(table, tables, request)?;
    Ok((format!("COPY ({}) TO STDOUT WITH (FORMAT csv, HEADER true)", plan.sql), plan.values))
}

// {"rows": [...], "after": "..." | null}; `after` null on the last page. Rows are taken one at a time and written until the
// limit or `limit.read_answer_mb`, whichever comes first: past the bytes the page ends early, with `after` (keyset paging
// allows a short page), and the rows Postgres sends beyond are never held.
// `allowed`: a project's check, asked once the request is read (its refusals first).
pub async fn rows(shared: &std::sync::Arc<crate::postgres::Shared>, tables: &Tables, table: &Table, request: &Request, allowed: &crate::function::statement::Allowed) -> Result<Vec<u8>, Failure> {
    let plan = plan(table, tables, request).map_err(|message| Failure::new(StatusCode::BAD_REQUEST, message))?;
    allowed.ask().await?;
    // all values text; statement kept on the connection (`postgres::kept`)
    let values: Vec<(&(dyn ToSql + Sync), Type)> = plan.values.iter().map(|value| (value as &(dyn ToSql + Sync), Type::TEXT)).collect();
    let unreachable = |error: String| Failure::unreachable("read", error);
    // cast failure: Postgres's message says why
    let refused = |error: tokio_postgres::Error| crate::router::response::refused("read", &error);
    let mut read = shared.read(&plan.sql).await.map_err(unreachable)?;
    let mut asked = crate::postgres::stream(&read, &plan.sql, &values).await;
    // connection closed (restart/failover): a read is safe to retry once on another
    if asked.as_ref().is_err_and(tokio_postgres::Error::is_closed) {
        read = shared.read(&plan.sql).await.map_err(unreachable)?;
        asked = crate::postgres::stream(&read, &plan.sql, &values).await;
    }
    let mut found = std::pin::pin!(asked.map_err(refused)?);

    let bytes_max = tuned().read_answer_mb * MB_BYTES;
    let mut answer = Vec::with_capacity(plan.limit.min(64) * 256 + 64);
    answer.extend_from_slice(b"{\"rows\":[");
    let mut writer: Option<(Writer, Vec<Vec<u8>>)> = None;
    let (mut written, mut last, mut is_more) = (0, None, false);
    while let Some(row) = found.try_next().await.map_err(refused)? {
        // the first row always: a page never comes back empty while rows remain
        if written == plan.limit || answer.len() >= bytes_max {
            is_more = true;
            break;
        }
        if writer.is_none() {
            // selected columns, without the trailing keys
            let columns = &row.columns()[..row.len() - plan.keys];
            let keys = Writer::keys(&columns.iter().map(|column| column.name().to_string()).collect::<Vec<_>>());
            let made = Writer::new(columns, Style::Api).ok_or_else(|| {
                eprintln!("electron: read: a column of '{}' has a type that cannot be written", table.name);
                Failure::internal()
            })?;
            writer = Some((made, keys));
        }
        let Some((writer, keys)) = &writer else { unreachable!("made above") };
        if written > 0 {
            answer.push(b',');
        }
        let before = answer.len();
        writer.row_keyed(&mut answer, &row, keys);
        if written == 0 {
            Writer::reserve_rest(&mut answer, before, plan.limit - 1, bytes_max);
        }
        written += 1;
        last = Some(row);
    }
    answer.extend_from_slice(b"],\"after\":");
    match last.filter(|_| is_more) {
        Some(last) => {
            let cursor: Vec<Option<String>> = std::iter::once(Some(plan.mark.clone())).chain((last.len() - plan.keys..last.len()).map(|position| last.get(position))).collect();
            let after = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&cursor).expect("texts are written as JSON"));
            answer.extend_from_slice(format!("\"{after}\"").as_bytes());
        }
        None => answer.extend_from_slice(b"null"),
    }
    answer.push(b'}');
    Ok(answer)
}

pub type Tables = HashMap<String, Table>;

#[cfg(test)]
pub(super) mod tests;
