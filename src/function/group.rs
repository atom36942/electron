// `GET /<tier>/object-group/{table}`: counts by column values, using the read engine's columns and filter (`read.rs`). Table-agnostic.

use axum::http::StatusCode;
use deadpool_postgres::Pool;
use tokio_postgres::types::{ToSql, Type};

use crate::constant::{tuned, GROUP_COLUMN_MAX, GROUP_CONCURRENT_MAX, POSTGRES_POOL_WAIT_TIMEOUT_SEC, GROUP_STEP, GROUP_STEP_DATE, GROUP_STEP_MARK, GROUP_TIMEOUT_SEC, POSTGRES_NAME_LENGTH_MAX};
use crate::function::read::{is_aggregated, limit_of, where_of, Build, Table};
use crate::router::input::Kind;
use crate::router::response::Failure;

const GROUP_COUNT: &str = "count";

// Each group holds a pool connection up to GROUP_TIMEOUT_SEC: capped so groups never take the connections exports, imports and
// transactions need; past the cap a group waits for a turn, then is refused.
static GROUPING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(GROUP_CONCURRENT_MAX);

async fn turn() -> Result<tokio::sync::SemaphorePermit<'static>, Failure> {
    let full = || Failure::new(StatusCode::SERVICE_UNAVAILABLE, format!("{GROUP_CONCURRENT_MAX} groups are running, the most at once: try again shortly"));
    tokio::time::timeout(std::time::Duration::from_secs(POSTGRES_POOL_WAIT_TIMEOUT_SEC), GROUPING.acquire()).await.map_err(|_| full())?.map_err(|_| full())
}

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
// Also how a column's distinct values are listed; a list column groups by the values its lists hold (an empty or null list is
// in no group); a time column written `created_at:day` by its step (`GROUP_STEP`, date_trunc in UTC, a week from Monday),
// answered under the name as written. Every name a row has is at most Postgres's length, which would cut it.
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
    for (position, written) in groups.iter().enumerate() {
        let (column, step) = match written.split_once(GROUP_STEP_MARK) {
            Some((column, step)) => (column, Some(step)),
            None => (*written, None),
        };
        let datatype = build.datatype(column)?;
        if Kind::of(datatype) == Kind::Json {
            return Err(format!("group: '{column}' is a JSON column"));
        }
        if written.len() > POSTGRES_NAME_LENGTH_MAX {
            return Err(format!("group: '{written}' is over {POSTGRES_NAME_LENGTH_MAX} characters, the longest name a row's key may have"));
        }
        if groups[..position].contains(written) {
            return Err(format!("group: '{written}' is named twice"));
        }
        if *written == GROUP_COUNT {
            return Err(format!("group: the row already has '{GROUP_COUNT}', how many rows the group holds, so a column of that name cannot be grouped by"));
        }
        if let Some(step) = step {
            let steps = if datatype == "date" { &GROUP_STEP_DATE[..] } else { &GROUP_STEP[..] };
            if datatype != "timestamptz" && datatype != "date" {
                return Err(format!("group: '{column}' is a {datatype} column: only a timestamptz or date column is grouped by a time step"));
            }
            if !steps.contains(&step) {
                return Err(format!("group: '{written}': the step of a {datatype} column is one of {}", steps.join(", ")));
            }
            // a date stays a date; a timestamptz is the step's start, UTC
            let cast = if datatype == "date" { "::date" } else { "" };
            by.push(format!("date_trunc('{step}', t.\"{column}\"){cast}"));
        } else if Kind::of(datatype) == Kind::List {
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
        if name.len() > POSTGRES_NAME_LENGTH_MAX {
            return Err(format!("'{take}' of '{column}' would be '{name}', over {POSTGRES_NAME_LENGTH_MAX} characters, the longest name a row's key may have"));
        }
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
// `allowed`: a project's check, asked once the request is read (its refusals first).
pub async fn groups(pool: &Pool, table: &Table, request: &Request, allowed: &crate::function::statement::Allowed) -> Result<Vec<u8>, Failure> {
    let plan = plan(table, request).map_err(Failure::bad_request)?;
    allowed.ask().await?;
    let _turn = turn().await?;
    let client = pool.get().await.map_err(|error| Failure::unreachable("read", error))?;
    let values: Vec<(&(dyn ToSql + Sync), Type)> = plan.values.iter().map(|value| (value as &(dyn ToSql + Sync), Type::TEXT)).collect();
    // reads every matching row: bounded by Postgres itself, in a transaction of its own (no cancel that could reach the
    // connection's next statement). Begin, the statement (kept per shape) and the end sent together before any answer is
    // read: one trip, and the end is on its way even if the request is dropped while waiting
    let setup = format!("BEGIN READ ONLY; SET LOCAL statement_timeout = '{GROUP_TIMEOUT_SEC}s'");
    let (begun, found, ended) = tokio::join!(client.batch_execute(&setup), crate::postgres::rows(&client, &plan.sql, &values), client.batch_execute("ROLLBACK"));
    ended.map_err(|error| Failure::unreachable("read", error))?;
    begun.map_err(|error| crate::router::response::refused("read", &error))?;
    let found = found.map_err(|error| match error.code() {
        Some(code) if code == &tokio_postgres::error::SqlState::QUERY_CANCELED => Failure::new(StatusCode::GATEWAY_TIMEOUT, format!("the read was stopped after {GROUP_TIMEOUT_SEC} seconds: narrow it with a filter")),
        _ => crate::router::response::refused("read", &error),
    })?;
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

    // Past GROUP_CONCURRENT_MAX running, a group waits POSTGRES_POOL_WAIT_TIMEOUT_SEC for a turn, then is refused: groups never hold every connection.
    #[tokio::test(start_paused = true)]
    async fn groups_past_the_cap_wait_then_are_refused() {
        let running: Vec<_> = futures_util::future::join_all((0..GROUP_CONCURRENT_MAX).map(|_| turn())).await.into_iter().map(|turn| turn.ok().expect("a turn is free")).collect();
        let started = tokio::time::Instant::now();
        let Err(refused) = turn().await else { panic!("a turn past the cap") };
        assert_eq!((refused.0, refused.1.as_str(), started.elapsed().as_secs()), (StatusCode::SERVICE_UNAVAILABLE, "2 groups are running, the most at once: try again shortly", POSTGRES_POOL_WAIT_TIMEOUT_SEC));
        drop(running);
        assert!(turn().await.is_ok());
    }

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
        // Postgres has no min or max of a boolean or uuid
        let marked = Table { column: vec![("id".to_string(), "bigint".to_string()), ("is_done".to_string(), "boolean".to_string()), ("code".to_string(), "uuid".to_string())], ..table() };
        for (min, max) in [(text("is_done"), None), (None, text("is_done")), (text("code"), None), (None, text("code"))] {
            let column = min.clone().or(max.clone()).unwrap();
            let take = if min.is_some() { "min" } else { "max" };
            let datatype = if column == "code" { "uuid" } else { "boolean" };
            assert_eq!(plan(&marked, &Request { group: text("id"), min, max, ..Request::default() }).unwrap_err(), format!("'{take}' cannot be taken of '{column}', a {datatype} column"));
        }
        assert_eq!(refused(Request { group: text("role"), limit: text("0"), ..Request::default() }), "limit is a number from 1 to 1000");
        assert_eq!(refused(Request { group: text("role"), owner: Some(("user_id".to_string(), 7)), ..Request::default() }), "table 'item' has no owner column 'user_id'");
        // `owner=any`: rows any owner column gives the caller
        let shared = Table { owner: vec![crate::function::read::tests::owned("created_by_id"), crate::function::read::tests::owned("assigned_to_id")], ..table() };
        let counted = plan(&shared, &Request { group: text("role"), owner: Some((crate::constant::OWNER_ANY.to_string(), 7)), ..Request::default() }).unwrap();
        assert!(counted.sql.contains(r#"WHERE (t."created_by_id" = ($1::text)::bigint OR t."assigned_to_id" = ($1::text)::bigint) GROUP BY"#), "{}", counted.sql);
        // a time column by a step, named as written; a date stays a date
        let dated = Table { column: vec![("id".to_string(), "bigint".to_string()), ("created_at".to_string(), "timestamptz".to_string()), ("due_on".to_string(), "date".to_string()), ("name".to_string(), "text".to_string())], ..table() };
        let stepped = |group: &str| plan(&dated, &Request { group: text(group), ..Request::default() });
        assert_eq!(stepped("created_at:day, due_on:month, created_at:hour").unwrap().sql, r#"SELECT row_to_json(r)::text FROM (SELECT date_trunc('day', t."created_at") AS "created_at:day", date_trunc('month', t."due_on")::date AS "due_on:month", date_trunc('hour', t."created_at") AS "created_at:hour", count(*) AS "count" FROM "item" t GROUP BY date_trunc('day', t."created_at"), date_trunc('month', t."due_on")::date, date_trunc('hour', t."created_at") ORDER BY count(*) DESC, date_trunc('day', t."created_at"), date_trunc('month', t."due_on")::date, date_trunc('hour', t."created_at") LIMIT ($1::text)::bigint) r"#);
        assert_eq!(stepped("created_at:year").unwrap_err(), "group: 'created_at:year': the step of a timestamptz column is one of hour, day, week, month");
        assert_eq!(stepped("due_on:hour").unwrap_err(), "group: 'due_on:hour': the step of a date column is one of day, week, month");
        assert_eq!(stepped("name:day").unwrap_err(), "group: 'name' is a text column: only a timestamptz or date column is grouped by a time step");
        assert_eq!(stepped("created_at:day,created_at:day").unwrap_err(), "group: 'created_at:day' is named twice");
        assert_eq!(stepped("secret:day").unwrap_err(), "column 'secret' cannot be read");
        // no duplicate key in a row: not a column named `count`, nor a taken value named like a grouped column
        let clash = [("id", "bigint"), ("count", "integer"), ("rating", "integer"), ("rating_sum", "integer")];
        let clashing = Table { column: clash.iter().map(|(name, datatype)| (name.to_string(), datatype.to_string())).collect(), ..table() };
        let refused = |request: Request| plan(&clashing, &request).unwrap_err();
        assert_eq!(refused(Request { group: text("rating,count"), ..Request::default() }), "group: the row already has 'count', how many rows the group holds, so a column of that name cannot be grouped by");
        assert_eq!(refused(Request { group: text("rating_sum"), sum: text("rating"), ..Request::default() }), "'sum' of 'rating' would be 'rating_sum', and the row already has 'rating_sum'");
        assert!(plan(&clashing, &Request { group: text("rating"), sum: text("count"), max: text("rating_sum"), ..Request::default() }).is_ok());
        // a name Postgres would cut is refused
        let long = "r".repeat(POSTGRES_NAME_LENGTH_MAX - 2);
        let wide = Table { column: vec![("id".to_string(), "bigint".to_string()), (long.clone(), "integer".to_string()), (format!("{long}_a"), "timestamptz".to_string())], ..table() };
        assert_eq!(plan(&wide, &Request { group: text("id"), sum: text(&long), ..Request::default() }).unwrap_err(), format!("'sum' of '{long}' would be '{long}_sum', over {POSTGRES_NAME_LENGTH_MAX} characters, the longest name a row's key may have"));
        assert_eq!(plan(&wide, &Request { group: Some(format!("{long}_a:day")), ..Request::default() }).unwrap_err(), format!("group: '{long}_a:day' is over {POSTGRES_NAME_LENGTH_MAX} characters, the longest name a row's key may have"));
    }
}
