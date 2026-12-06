// `GET /<tier>/object-group/{table}`: counts by column values, using the read engine's columns and filter (`read.rs`). Table-agnostic.

use axum::http::StatusCode;
use deadpool_postgres::Pool;
use tokio_postgres::types::{ToSql, Type};

use crate::constant::{tuned, GROUP_COLUMN_MAX, GROUP_TIMEOUT_SEC};
use crate::function::read::{is_aggregated, limit_of, where_of, Build, Table};
use crate::router::input::Kind;
use crate::router::response::Failure;

const GROUP_COUNT: &str = "count";

// Every value sent as text.
#[derive(Debug, PartialEq)]
struct Plan {
    sql: String,
    values: Vec<String>,
    limit: usize,
}

// Each as its query-string text.
#[derive(Default)]
pub struct Request {
    pub group: Option<String>,
    pub sum: Option<String>,
    pub avg: Option<String>,
    pub min: Option<String>,
    pub max: Option<String>,
    pub filter: Option<String>,
    pub limit: Option<String>,
    // set by /my routes: only the caller's own rows
    pub owner: Option<(String, i64)>,
}

// One to `GROUP_COLUMN_MAX` columns: a row per combination with `count`, largest first; `sum`/`avg`/`min`/`max` add `<column>_<take>` (`rating_sum`).
// Also how a column's distinct values are listed; a list column groups by the values its lists hold.
fn plan(table: &Table, request: &Request) -> Result<Plan, String> {
    let mut build = Build::new(table);
    let Some(named) = request.group.as_deref().filter(|named| !named.trim().is_empty()) else { return Err("'group' is required: the columns to count the rows by".to_string()) };
    let groups: Vec<&str> = named.split(',').map(str::trim).collect();
    if groups.len() > GROUP_COLUMN_MAX {
        return Err(format!("group holds at most {GROUP_COLUMN_MAX} columns"));
    }
    // list column: unnested, one row per value (tags in use), before counting
    let mut spread = String::new();
    let mut by: Vec<String> = Vec::new();
    for (position, column) in groups.iter().enumerate() {
        let datatype = build.datatype(column)?;
        if Kind::of(datatype) == Kind::Json {
            return Err(format!("group: '{column}' is a JSON column"));
        }
        if groups[..position].contains(column) {
            return Err(format!("group: '{column}' is named twice"));
        }
        if *column == GROUP_COUNT {
            return Err(format!("group: the row already has '{GROUP_COUNT}', how many rows the group holds, so a column of that name cannot be grouped by"));
        }
        if Kind::of(datatype) == Kind::List {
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
        if !is_aggregated(datatype, take) {
            return Err(format!("'{take}' cannot be taken of '{column}', a {datatype} column"));
        }
        let name = format!("{column}_{take}");
        if names.contains(&name) {
            return Err(format!("'{take}' of '{column}' would be '{name}', and the row already has '{name}'"));
        }
        selected.push(format!("{take}(t.\"{column}\") AS \"{name}\""));
        names.push(name);
    }

    // table's `only`, caller's own on /my, filter
    let owner = build.owner(&request.owner)?;
    let conditions = build.conditions(owner.as_ref(), request.filter.as_deref())?;
    let limit = limit_of(request.limit.as_deref(), tuned().read_limit_default, tuned().read_limit_max)?;
    // one extra group tells whether some were left out
    let place = build.value((limit + 1).to_string(), "bigint");
    let filter = where_of(&conditions);
    let sql = format!("SELECT row_to_json(r)::text FROM (SELECT {} FROM \"{}\" t{spread}{filter} GROUP BY {} ORDER BY count(*) DESC, {} LIMIT {place}) r", selected.join(", "), table.name, by.join(", "), by.join(", "));
    Ok(Plan { sql, values: build.values(), limit })
}

// {"rows": [...], "is_more": bool}; `is_more`: more than `limit` groups, the smallest left out.
pub async fn groups(pool: &Pool, table: &Table, request: &Request) -> Result<Vec<u8>, Failure> {
    let plan = plan(table, request).map_err(Failure::bad_request)?;
    let client = pool.get().await.map_err(|error| Failure::unreachable("read", error))?;
    let values: Vec<(&(dyn ToSql + Sync), Type)> = plan.values.iter().map(|value| (value as &(dyn ToSql + Sync), Type::TEXT)).collect();
    // reads every matching row: time-bounded, cancelled on the server past it
    let cancel = client.cancel_token();
    let found = match tokio::time::timeout(std::time::Duration::from_secs(GROUP_TIMEOUT_SEC), crate::postgres::rows(&client, &plan.sql, &values)).await {
        Ok(found) => found.map_err(|error| crate::router::response::refused("read", &error))?,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::function::read::tests::table;

    #[test]
    fn rows_are_counted_by_the_values_of_columns() {
        let group = |request: Request| plan(&table(), &request);
        let text = |value: &str| Some(value.to_string());
        let counted = group(Request { group: text("role, name"), sum: text("id"), max: text("created_at"), filter: text(r#"[["role",">",1]]"#), owner: Some(("created_by_id".to_string(), 7)), limit: text("50"), ..Request::default() }).unwrap();
        assert_eq!(counted.sql, r#"SELECT row_to_json(r)::text FROM (SELECT t."role", t."name", count(*) AS "count", sum(t."id") AS "id_sum", max(t."created_at") AS "created_at_max" FROM "item" t WHERE t."created_by_id" = ($1::text)::bigint AND t."role" > ($2::text)::smallint GROUP BY t."role", t."name" ORDER BY count(*) DESC, t."role", t."name" LIMIT ($3::text)::bigint) r"#);
        assert_eq!((counted.values, counted.limit), (vec!["7".to_string(), "1".to_string(), "51".to_string()], 50));
        let refused = |request: Request| group(request).unwrap_err();
        assert_eq!(refused(Request::default()), "'group' is required: the columns to count the rows by");
        assert_eq!(refused(Request { group: text("role,name,id,created_at"), ..Request::default() }), "group holds at most 3 columns");
        assert_eq!(refused(Request { group: text("role,role"), ..Request::default() }), "group: 'role' is named twice");
        assert_eq!(refused(Request { group: text("data"), ..Request::default() }), "group: 'data' is a JSON column");
        // list column: by the values its lists hold
        let counted = group(Request { group: text("role,tags"), ..Request::default() }).unwrap();
        assert_eq!(counted.sql, r#"SELECT row_to_json(r)::text FROM (SELECT t."role", "v1".v AS "tags", count(*) AS "count" FROM "item" t CROSS JOIN LATERAL unnest(t."tags") AS "v1"(v) GROUP BY t."role", "v1".v ORDER BY count(*) DESC, t."role", "v1".v LIMIT ($1::text)::bigint) r"#);
        assert_eq!(refused(Request { group: text("password"), ..Request::default() }), "column 'password' cannot be read");
        assert_eq!(refused(Request { group: text("role"), sum: text("name"), ..Request::default() }), "'sum' cannot be taken of 'name', a text column");
        assert_eq!(refused(Request { group: text("role"), min: text("data"), ..Request::default() }), "'min' cannot be taken of 'data', a jsonb column");
        assert_eq!(refused(Request { group: text("role"), limit: text("0"), ..Request::default() }), "limit is a number from 1 to 1000");
        assert_eq!(refused(Request { group: text("role"), owner: Some(("user_id".to_string(), 7)), ..Request::default() }), "table 'item' has no owner column 'user_id'");
        // no duplicate key in a row: not a column named `count`, nor a taken value named like a grouped column
        let clash = [("id", "bigint"), ("count", "integer"), ("rating", "integer"), ("rating_sum", "integer")];
        let clashing = Table { column: clash.iter().map(|(name, datatype)| (name.to_string(), datatype.to_string())).collect(), ..table() };
        let refused = |request: Request| plan(&clashing, &request).unwrap_err();
        assert_eq!(refused(Request { group: text("rating,count"), ..Request::default() }), "group: the row already has 'count', how many rows the group holds, so a column of that name cannot be grouped by");
        assert_eq!(refused(Request { group: text("rating_sum"), sum: text("rating"), ..Request::default() }), "'sum' of 'rating' would be 'rating_sum', and the row already has 'rating_sum'");
        assert!(plan(&clashing, &Request { group: text("rating"), sum: text("count"), max: text("rating_sum"), ..Request::default() }).is_ok());
    }
}
