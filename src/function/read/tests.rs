use super::*;
use crate::constant::READ_RELATION_ROWS_MAX;

// a plain owner column of `item` or `note`
pub(in crate::function) fn owned(column: &str) -> Owner {
    let text = format!(r#"{{"table": {{"item": {{"column": [{{"name": "id", "datatype": "bigint", "is_not_null": true}}, {{"name": "{column}", "datatype": "bigint"}}], "primary_key": ["id"]}}}}}}"#);
    crate::function::owner::resolve(&crate::postgres::schema::read(&text).expect("the schema is accepted"), "item", column).expect("a bigint column owns")
}

// one column of each kind (also used by `group.rs`)
pub(in crate::function) fn table() -> Table {
    let column = [("id", "bigint"), ("name", "text"), ("role", "smallint"), ("created_at", "timestamptz"), ("tags", "text[]"), ("data", "jsonb")];
    Table { name: "item".to_string(), column: column.iter().map(|(name, datatype)| (name.to_string(), datatype.to_string())).collect(), key: vec!["id".to_string()], not_null: vec!["id".to_string()], only: None, fixed: None, owner: vec![owned("created_by_id")], found_by: vec!["id".to_string(), "role".to_string()] }
}

// `note` rows belong to an `item`
fn tables() -> Tables {
    let note = [("id", "bigint"), ("item_id", "bigint"), ("text", "text"), ("score", "integer"), ("data", "jsonb")];
    let mut tables = Tables::new();
    tables.insert("item".to_string(), table());
    tables.insert("note".to_string(), Table { name: "note".to_string(), column: note.iter().map(|(name, datatype)| (name.to_string(), datatype.to_string())).collect(), key: vec!["id".to_string()], not_null: vec!["id".to_string()], only: None, fixed: None, owner: vec![owned("created_by_id")], found_by: vec!["id".to_string(), "item_id".to_string()] });
    tables
}

fn request(column: Option<&str>, filter: Option<&str>, order: Option<&str>, limit: Option<&str>, after: Option<&str>) -> Request {
    let text = |value: Option<&str>| value.map(str::to_string);
    Request { column: text(column), filter: text(filter), order: text(order), limit: text(limit), after: text(after), relation: None, owner: None, is_export: false, label: None }
}

fn refused(request: Request) -> String {
    plan(&table(), &tables(), &request).expect_err("the read is refused")
}

// Owned rows: rows and relation rows are the caller's; one value serves both.
#[test]
fn a_read_of_owned_rows_takes_the_owners_only() {
    let owned = Request { owner: Some(("created_by_id".to_string(), 7)), relation: Some(r#"[{"table": "note", "from": "id", "to": "item_id", "take": "count"}]"#.to_string()), column: Some("id".to_string()), ..Request::default() };
    let plan = plan(&table(), &tables(), &owned).unwrap();
    assert_eq!(plan.sql, r#"SELECT t."id", (SELECT count(*) FROM "note" o WHERE o."item_id" = t."id" AND o."created_by_id" = ($1::text)::bigint) AS "note_count", t."id"::text FROM "item" t WHERE t."created_by_id" = ($1::text)::bigint ORDER BY t."id" DESC LIMIT ($2::text)::bigint"#);
    assert_eq!(plan.values, ["7", "101"]);
    let other = Request { owner: Some(("user_id".to_string(), 7)), ..Request::default() };
    assert_eq!(super::plan(&table(), &tables(), &other).unwrap_err(), "table 'item' has no owner column 'user_id'");
}

// `owner=any`: the caller's by any owner column, one value for all; its pages are its own list.
#[test]
fn a_read_of_any_owner_takes_rows_any_owner_column_holds() {
    let shared = Table { owner: vec![owned("created_by_id"), owned("assigned_to_id")], ..table() };
    let any = Request { owner: Some((OWNER_ANY.to_string(), 7)), column: Some("id".to_string()), ..Request::default() };
    let plan_any = plan(&shared, &tables(), &any).unwrap();
    assert_eq!(plan_any.sql, r#"SELECT t."id", t."id"::text FROM "item" t WHERE (t."created_by_id" = ($1::text)::bigint OR t."assigned_to_id" = ($1::text)::bigint) ORDER BY t."id" DESC LIMIT ($2::text)::bigint"#);
    assert_eq!(plan_any.values, ["7", "101"]);
    // one owner: the comparison alone
    assert!(plan(&table(), &tables(), &any).unwrap().sql.contains(r#"WHERE t."created_by_id" = ($1::text)::bigint ORDER BY"#));
    let first = Request { owner: Some(("created_by_id".to_string(), 7)), ..any };
    assert_ne!(plan(&shared, &tables(), &first).unwrap().mark, plan_any.mark);
}

// Export: plain columns in one COPY; each value a setting of its transaction, never SQL text.
#[test]
fn an_export_is_the_read_copied_out_with_its_values_apart() {
    let export = |filter: &str, more: Request| export_sql(&table(), &tables(), &Request { filter: Some(filter.to_string()), column: Some("id,name".to_string()), is_export: true, ..more });
    let (sql, values) = export(r#"[["name","=","O'Neil \\ x"],["role","in",[2,3]]]"#, Request { owner: Some(("created_by_id".to_string(), 7)), limit: Some("500".to_string()), ..Request::default() }).unwrap();
    assert_eq!(
        sql,
        r#"COPY (SELECT t."id", t."name" FROM "item" t WHERE t."created_by_id" = current_setting('electron.export_value_1')::bigint AND t."name" = current_setting('electron.export_value_2')::text AND t."role" = ANY(ARRAY(SELECT jsonb_array_elements_text(current_setting('electron.export_value_3')::jsonb))::smallint[]) ORDER BY t."id" DESC LIMIT current_setting('electron.export_value_4')::bigint) TO STDOUT WITH (FORMAT csv, HEADER true)"#
    );
    assert_eq!(values, ["7", r"O'Neil \ x", r#"["2","3"]"#, "500"]);
    // no page, no relation; limit = file max
    assert_eq!(export("[]", Request::default()).unwrap().1, [tuned().export_row_max.to_string()]);
    assert_eq!(export("[]", Request { limit: Some((tuned().export_row_max + 1).to_string()), ..Request::default() }).unwrap_err(), format!("limit is a number from 1 to {}", tuned().export_row_max));
}

// A route's `where`: ANDed before the caller's filter, against every column (a blocked one too), not counted as the caller's;
// on a related table too; "now" a value as any other, which Postgres reads on a time column.
#[test]
fn a_routes_where_holds_beside_the_callers_filter() {
    let every = [("id", "bigint"), ("name", "text"), ("role", "smallint"), ("created_at", "timestamptz"), ("secret", "text")].iter().map(|(name, datatype)| (name.to_string(), datatype.to_string())).collect::<Vec<_>>();
    let fixed = |filter: serde_json::Value| Fixed::new(&filter, every.clone());
    let item = Table { fixed: Some(fixed(serde_json::json!([["role", "=", 1], ["secret", "is null"], ["created_at", "<", "now"]])).unwrap()), ..table() };
    let read = Request { column: Some("id".to_string()), filter: Some(format!("[{}]", vec![r#"["role", "=", 2]"#; READ_FILTER_MAX].join(","))), ..Request::default() };
    let sql = plan(&item, &tables(), &read).unwrap().sql;
    assert!(sql.starts_with(r#"SELECT t."id", t."id"::text FROM "item" t WHERE (t."role" = ($1::text)::smallint AND t."secret" IS NULL AND t."created_at" < ($2::text)::timestamptz) AND t."role" = ($3::text)::smallint"#), "{sql}");
    // a relation to a table with a where brings only its rows
    let mut related = tables();
    related.get_mut("note").unwrap().fixed = Some(Fixed::new(&serde_json::json!([["score", ">", 0]]), vec![("score".to_string(), "integer".to_string())]).unwrap());
    let sql = plan(&table(), &related, &Request { column: Some("id".to_string()), relation: Some(r#"[{"table": "note", "from": "id", "to": "item_id", "take": "count"}]"#.to_string()), ..Request::default() }).unwrap().sql;
    assert!(sql.contains(r#"(SELECT count(*) FROM "note" o WHERE o."item_id" = t."id" AND (o."score" > ($1::text)::integer)) AS "note_count""#), "{sql}");
    // for a write's statement: parameters numbered after the statement's own
    let (sql, values) = fixed(serde_json::json!([["name", "=", "O'Neil"], {"or": [["role", "in", [1, 2]], ["created_at", "between", ["2026-01-01", "now"]]]}])).unwrap().condition("c", 3).unwrap();
    assert_eq!(sql, r#"(c."name" = ($4::text)::text AND (c."role" = ANY(ARRAY(SELECT jsonb_array_elements_text(($5::text)::jsonb))::smallint[]) OR c."created_at" BETWEEN ($6::text)::timestamptz AND ($7::text)::timestamptz))"#);
    assert_eq!(values, ["O'Neil", r#"["1","2"]"#, "2026-01-01", "now"]);
    assert_eq!(fixed(serde_json::json!([])).err().unwrap(), r#"a list of one or more conditions, as a read's filter: [["status", "=", 1]]"#);
    assert_eq!(fixed(serde_json::json!([["nothing", "=", 1]])).err().unwrap(), "column 'nothing' cannot be read");
    assert_eq!(fixed(serde_json::json!([["role", "like", "x"]])).err().unwrap(), "filter on 'role': 'like' needs a text column and a text pattern");
}

// A relation's row or rows in an order of the read's form (the key ends it), its joined column first for the index.
#[test]
fn a_relation_takes_its_rows_in_the_order_named() {
    let with = |relation: &str| plan(&table(), &tables(), &Request { column: Some("id".to_string()), relation: Some(relation.to_string()), ..Request::default() });
    let sql = with(r#"[{"table": "note", "from": "id", "to": "item_id", "take": "row", "order": "score desc, text"}]"#).unwrap().sql;
    assert!(sql.contains(r#"FROM "note" o WHERE o."item_id" = t."id" ORDER BY o."item_id" DESC, o."score" DESC, o."text", o."id" DESC LIMIT 1"#), "{sql}");
    let sql = with(r#"[{"table": "note", "from": "id", "to": "item_id", "take": "rows", "order": "id", "limit": 2}]"#).unwrap().sql;
    assert!(sql.contains(r#"ORDER BY o."item_id" DESC, o."id" LIMIT 2"#), "{sql}");
    let refused = |relation: &str| with(relation).expect_err("the relation is refused");
    assert_eq!(refused(r#"[{"table": "note", "from": "id", "to": "item_id", "take": "count", "order": "id"}]"#), "relation: 'order' is not for take 'count'");
    assert_eq!(refused(r#"[{"table": "note", "from": "id", "to": "item_id", "take": "row", "order": "data"}]"#), "relation: order: 'data' is a list or JSON column");
    assert_eq!(refused(r#"[{"table": "note", "from": "id", "to": "item_id", "take": "row", "order": "score, score desc"}]"#), "relation: order: 'score' is named twice");
    assert_eq!(refused(r#"[{"table": "note", "from": "id", "to": "item_id", "take": "row", "order": "score up"}]"#), "relation: order 'score up' is a column, then asc or desc");
    assert_eq!(refused(r#"[{"table": "note", "from": "id", "to": "item_id", "take": "row", "order": "secret"}]"#), "relation: column 'secret' of 'note' cannot be read");
}

#[test]
fn a_plain_read_takes_every_column_newest_first() {
    let plan = plan(&table(), &tables(), &Request::default()).unwrap();
    assert_eq!(plan.sql, r#"SELECT t."id", t."name", t."role", t."created_at", t."tags", t."data", t."id"::text FROM "item" t ORDER BY t."id" DESC LIMIT ($1::text)::bigint"#);
    assert_eq!((plan.values, plan.limit, plan.keys), (vec![(tuned().read_limit_default + 1).to_string()], tuned().read_limit_default, 1));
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
    // a cursor as a page gives it: its list's mark, then the last row's order values
    let after = |order: &str, last: &[Option<&str>]| {
        let mark = plan(&table(), &tables(), &request(Some("id"), None, Some(order), None, None)).unwrap().mark;
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(&std::iter::once(Some(mark.as_str())).chain(last.iter().copied()).collect::<Vec<_>>()).unwrap())
    };
    let plan_of = |order: &str, last: &[Option<&str>]| plan(&table(), &tables(), &request(Some("id"), None, Some(order), None, Some(&after(order, last)))).unwrap();
    // descending; key breaks ties; first column's bound in front for the index
    let plan = plan_of("role desc", &[Some("2"), Some("9")]);
    assert!(plan.sql.contains(r#"WHERE t."role" <= ($1::text)::smallint AND ((t."role" < ($2::text)::smallint) OR (t."role" = ($3::text)::smallint AND t."id" < ($4::text)::bigint)) ORDER BY t."role" DESC, t."id" DESC"#), "{}", plan.sql);
    assert_eq!(plan.values[..4], ["2", "2", "2", "9"]);
    // ascending: nulls last, so greater or null; key never null
    let plan = plan_of("name", &[Some("ravi"), Some("9")]);
    assert!(plan.sql.contains(r#"WHERE (((t."name" > ($1::text)::text OR t."name" IS NULL)) OR (t."name" = ($2::text)::text AND t."id" > ($3::text)::bigint))"#), "{}", plan.sql);
    // key alone: one indexable comparison
    let plan = plan_of("id", &[Some("9")]);
    assert!(plan.sql.contains(r#"WHERE ((t."id" > ($1::text)::bigint)) ORDER BY t."id" LIMIT"#), "{}", plan.sql);
    // after null ascending: only its ties remain
    let plan = plan_of("name", &[None, Some("9")]);
    assert!(plan.sql.contains(r#"WHERE ((FALSE) OR (t."name" IS NULL AND t."id" > ($1::text)::bigint))"#), "{}", plan.sql);
    let lost = "after does not belong to this list: start from the first page";
    assert_eq!(refused(request(None, None, Some("role"), None, Some(&after("role", &[Some("1")])))), lost);
    assert_eq!(refused(request(None, None, None, None, Some("not a cursor"))), lost);
    // another list's cursor of the same shape: another order, filter or owner
    assert_eq!(refused(request(None, None, Some("created_at"), None, Some(&after("role", &[Some("1"), Some("9")])))), lost);
    assert_eq!(refused(request(None, Some(r#"[["role", "=", 1]]"#), Some("role"), None, Some(&after("role", &[Some("1"), Some("9")])))), lost);
    let owned = Request { owner: Some(("created_by_id".to_string(), 7)), ..request(None, None, Some("role"), None, Some(&after("role", &[Some("1"), Some("9")]))) };
    assert_eq!(super::plan(&table(), &tables(), &owned).unwrap_err(), lost);
    // the filter as JSON, not as spaced: the same filter written otherwise keeps its pages
    let spaced = after("role", &[Some("1"), Some("9")]);
    let mark = |filter: &str| super::plan(&table(), &tables(), &request(None, Some(filter), Some("role"), None, None)).unwrap().mark;
    assert_eq!(mark(r#"[["role","=",1]]"#), mark(r#"[ ["role", "=", 1] ]"#));
    assert!(super::plan(&table(), &tables(), &request(Some("id,name"), None, Some("role"), Some("5"), Some(&spaced))).is_ok());
}

// A composite primary key ends the order whole, so rows tied on its first column are never skipped across a page.
#[test]
fn a_composite_key_ends_the_order_whole() {
    let pair = Table { name: "pair".to_string(), column: vec![("a".to_string(), "bigint".to_string()), ("b".to_string(), "bigint".to_string())], key: vec!["a".to_string(), "b".to_string()], not_null: vec!["a".to_string(), "b".to_string()], ..table() };
    let first = plan(&pair, &tables(), &Request::default()).unwrap();
    assert!(first.sql.ends_with(r#"t."a"::text, t."b"::text FROM "pair" t ORDER BY t."a" DESC, t."b" DESC LIMIT ($1::text)::bigint"#), "{}", first.sql);
    let after = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&[Some(first.mark.as_str()), Some("5"), Some("3")]).unwrap());
    let next = plan(&pair, &tables(), &Request { after: Some(after), ..Request::default() }).unwrap();
    assert!(next.sql.contains(r#"WHERE t."a" <= ($1::text)::bigint AND ((t."a" < ($2::text)::bigint) OR (t."a" = ($3::text)::bigint AND t."b" < ($4::text)::bigint))"#), "{}", next.sql);
    let keyless = Table { key: Vec::new(), ..pair };
    assert_eq!(plan(&keyless, &tables(), &Request::default()).unwrap_err(), "table 'pair' has no primary key to order by");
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
}

// A key is read only by the takes that use it; one that would do nothing is refused. A relation's columns are a read's:
// `*` is every one, none twice. A made key over Postgres's name length asks for `as`. No min or max of a boolean or uuid.
#[test]
fn a_relation_takes_only_the_keys_of_its_take() {
    let mut related = tables();
    related.get_mut("note").unwrap().column.extend([("is_done".to_string(), "boolean".to_string()), ("code".to_string(), "uuid".to_string())]);
    let long = "n".repeat(POSTGRES_NAME_LENGTH_MAX - 2);
    related.insert(long.clone(), Table { name: long.clone(), ..tables().remove("note").unwrap() });
    let with = |relation: &str| plan(&table(), &related, &Request { column: Some("id".to_string()), relation: Some(relation.to_string()), ..Request::default() });
    let refused = |relation: &str| with(relation).expect_err("the relation is refused");
    let base = r#""table": "note", "from": "id", "to": "item_id""#;
    for (take, key) in [(r#""take": "count""#, r#""column": "id""#), (r#""take": "count""#, r#""limit": 2"#), (r#""take": "count""#, r#""of": "id""#), (r#""take": "sum", "of": "score""#, r#""column": "id""#), (r#""take": "row""#, r#""limit": 2"#), (r#""take": "row""#, r#""of": "id""#), (r#""take": "rows""#, r#""of": "id""#)] {
        let name = key.split('"').nth(1).unwrap();
        let shown = take.split('"').nth(3).unwrap();
        assert_eq!(refused(&format!("[{{{base}, {take}, {key}}}]")), format!("relation: '{name}' is not for take '{shown}'"));
    }
    assert_eq!(refused(&format!(r#"[{{{base}, "take": "rows", "column": "id, id"}}]"#)), "relation: column 'id' is named twice");
    let every = with(&format!(r#"[{{{base}, "take": "row", "column": "*"}}]"#)).unwrap().sql;
    assert!(every.contains(r#"(SELECT o."id", o."item_id", o."text", o."score", o."data", o."is_done", o."code" FROM "note" o"#), "{every}");
    for (take, of) in [("min", "is_done"), ("max", "is_done"), ("min", "code"), ("max", "code"), ("sum", "is_done")] {
        let datatype = if of == "code" { "uuid" } else { "boolean" };
        assert_eq!(refused(&format!(r#"[{{{base}, "take": "{take}", "of": "{of}"}}]"#)), format!("relation: '{take}' cannot be taken of '{of}', a {datatype} column"));
    }
    let made = format!("{long}_count");
    assert_eq!(refused(&format!(r#"[{{"table": "{long}", "from": "id", "to": "item_id", "take": "count"}}]"#)), format!("relation: its key '{made}' is over {POSTGRES_NAME_LENGTH_MAX} characters, which Postgres cuts: name it with \"as\""));
    assert!(with(&format!(r#"[{{"table": "{long}", "from": "id", "to": "item_id", "take": "count", "as": "counted"}}, {{"table": "{long}", "from": "id", "to": "item_id", "take": "row", "column": "id"}}]"#)).is_ok());
}

#[test]
fn a_relation_adds_a_key_to_every_row() {
    let with = |relation: &str| plan(&table(), &tables(), &Request { column: Some("id".to_string()), relation: Some(relation.to_string()), ..Request::default() });
    let sql = with(r#"[{"table": "item", "from": "role", "to": "role", "take": "row", "column": "id,name"}, {"table": "note", "from": "id", "to": "item_id", "take": "rows", "limit": 3}, {"table": "note", "from": "id", "to": "item_id", "take": "count"}, {"table": "note", "from": "id", "to": "item_id", "take": "sum", "of": "score"}, {"table": "note", "from": "id", "to": "item_id", "take": "max", "of": "text"}]"#).unwrap().sql;
    assert_eq!(
        sql,
        concat!(
            r#"SELECT t."id", "#,
            r#"(SELECT row_to_json(x) FROM (SELECT o."id", o."name" FROM "item" o WHERE o."role" = t."role" ORDER BY o."role" DESC, o."id" DESC LIMIT 1) x) AS "item", "#,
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
    // `to` not leading an index: refused for every take
    for take in [r#""take": "row""#, r#""take": "rows""#, r#""take": "count""#, r#""take": "max", "of": "id""#] {
        assert_eq!(refused(&format!(r#"[{{"table": "note", "from": "name", "to": "text", {take}}}]"#)), r#"relation: 'note.text' has no index that starts with it, and a relation looks it up once per row: add one to 'note' in schema.json ("index": [{"method": "btree", "on": "text"}])"#);
    }
    assert_eq!(refused(r#"[{"table": "note", "from": "id", "to": "item_id", "take": "sum"}]"#), r#"relation: 'sum' needs "of", the column it is taken of"#);
    assert_eq!(refused(r#"[{"table": "note", "from": "id", "to": "item_id", "take": "avg", "of": "text"}]"#), "relation: 'avg' cannot be taken of 'text', a text column");
    assert_eq!(refused(r#"[{"table": "note", "from": "id", "to": "item_id", "take": "rows", "limit": 0}]"#), format!("relation: limit is a number from 1 to {READ_RELATION_ROWS_MAX}"));
    assert_eq!(refused(r#"[{"table": "note", "from": "id", "to": "item_id", "take": "all"}]"#), "relation: take 'all' is not one of row, rows, count, sum, avg, min, max");
    assert_eq!(refused(r#"[{"table": "note", "from": "id", "to": "item_id", "take": "count"}, {"table": "note", "from": "id", "to": "item_id", "take": "count"}]"#), r#"relation: the row already has 'note_count': name this relation's key with "as""#);
    let named = with(r#"[{"table": "item", "from": "id", "to": "id", "take": "row", "column": "name", "as": "same"}, {"table": "note", "from": "id", "to": "item_id", "take": "count", "as": "notes"}, {"table": "note", "from": "id", "to": "item_id", "take": "count"}]"#).unwrap().sql;
    assert!(named.contains(r#"(SELECT row_to_json(x) FROM (SELECT o."name" FROM "item" o WHERE o."id" = t."id" ORDER BY o."id" DESC LIMIT 1) x) AS "same", "#) && named.contains(r#" AS "notes", "#) && named.contains(r#" AS "note_count", "#), "{named}");
    for name in [r#""Note""#, r#""1st""#, r#""a\"b""#, "5", &format!(r#""{}""#, "a".repeat(POSTGRES_NAME_LENGTH_MAX + 1))] {
        assert_eq!(refused(&format!(r#"[{{"table": "note", "from": "id", "to": "item_id", "take": "count", "as": {name}}}]"#)), format!("relation: 'as' is a key name: lowercase letters, digits and _, starting with a letter, {POSTGRES_NAME_LENGTH_MAX} at most"));
    }
    assert_eq!(refused(r#"[{"table": "note", "from": "id", "to": "item_id", "take": "count", "as": "id"}]"#), r#"relation: the row already has 'id': name this relation's key with "as""#);
    assert!(refused(r#"[{"table": "note", "from": "id", "to": "item_id", "take": "count", "where": "x"}]"#).starts_with("relation: 'where' is not accepted"));
    assert_eq!(refused(&format!("[{}]", [r#"{"table": "note", "from": "id", "to": "item_id", "take": "count"}"#; READ_RELATION_MAX + 1].join(","))), format!("a read holds at most {READ_RELATION_MAX} relations"));
}
