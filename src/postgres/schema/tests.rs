use super::*;

fn schema_text(columns: &str, rules: &str) -> String {
    format!(r#"{{"table": {{"a": {{"column": [{columns}], {rules}}}}}}}"#)
}

const RULES_NONE: &str = r#""unique": [{"column": ["b"]}]"#;

fn column_text(name: &str, datatype: &str) -> String {
    text::column(name, datatype, false)
}

fn schema(text: &str) -> Vec<String> {
    read(text).err().unwrap_or_default()
}

// every key a project may write has its row in the guide's key table (`| \`<key>\` |`): the fields as serde knows them
#[test]
fn every_key_is_in_the_guides_table() {
    fn fields<T: serde::de::DeserializeOwned>() -> Vec<String> {
        let error = serde_json::from_str::<T>(r#"{"?": 0}"#).err().map(|error| error.to_string()).unwrap_or_default();
        error.split("expected one of ").nth(1).unwrap_or_default().split(" at line").next().unwrap_or_default().split(", ").map(|field| field.trim_matches('`').to_string()).collect()
    }
    let guide = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/guide/schema.md")).unwrap();
    let keys: Vec<String> = crate::core::SCHEMA_KEY.iter().map(|key| key.to_string()).chain(fields::<Table>()).chain(fields::<Column>()).chain(fields::<Unique>()).chain(fields::<Index>()).chain(fields::<Check>()).chain(fields::<Parent>()).collect();
    assert!(keys.len() > 20, "{keys:?}");
    let missing: Vec<&String> = keys.iter().filter(|key| !guide.contains(&format!("| `{key}` |")) && !guide.contains(&format!("`{key}`"))).collect();
    assert!(missing.is_empty(), "keys not in docs/guide/schema.md: {missing:?}");
    for key in crate::core::SCHEMA_KEY.iter().map(|key| key.to_string()).chain(fields::<Table>()).chain(fields::<Column>()) {
        assert!(guide.contains(&format!("| `{key}` |")), "no row for `{key}` in docs/guide/schema.md");
    }
}

// a logged table is named by one bigint key and changes; the log itself is never logged
#[test]
fn a_logged_table_has_one_bigint_key() {
    let logged = |columns: &str, rules: &str| schema(&schema_text(columns, &format!(r#"{rules}, "is_log_change": true"#)));
    let id = r#"{"name": "id", "datatype": "bigint", "is_not_null": true}, {"name": "b", "datatype": "text"}"#;
    assert_eq!(logged(id, r#""primary_key": ["id"]"#), Vec::<String>::new());
    let wanted = "table 'a' is_log_change needs a primary key of one bigint column, which names the row in 'log_change'";
    assert_eq!(logged(r#"{"name": "id", "datatype": "bigint", "is_not_null": true}, {"name": "c", "datatype": "bigint", "is_not_null": true}"#, r#""primary_key": ["id", "c"]"#), [wanted]);
    assert_eq!(logged(r#"{"name": "b", "datatype": "text", "is_not_null": true}"#, r#""primary_key": ["b"]"#), [wanted]);
    assert_eq!(logged(id, r#""primary_key": ["id"], "is_update_disabled": true, "is_delete_disabled": true"#), ["table 'a' is_log_change, but it is never updated or deleted from: nothing would be logged"]);
    let log = crate::core::repo_schema().replace(r#""is_update_disabled":true,"is_system":true"#, r#""is_update_disabled":true,"is_system":true,"is_log_change":true"#);
    assert!(schema(&log).contains(&"table 'log_change' is the change log: it is never logged into itself".to_string()), "{log}");
}

#[test]
fn the_repo_schema_file_passes() {
    assert_eq!(schema(&crate::core::repo_schema()), Vec::<String>::new());
}

#[test]
fn good_schema_passes() {
    let columns = r#"{"name": "id", "datatype": "bigint", "is_not_null": true, "identity": "always"}, {"name": "title", "datatype": "text", "is_not_null": true, "default": "'none'", "old_name": "name"}"#;
    let rules = r#""primary_key": ["id"], "unique": [{"column": ["title"]}, {"column": ["title"], "where": "id > 0"}], "index": [{"method": "btree", "on": "lower(title)"}, {"method": "btree", "on": "lower(title)", "where": "title <> ')'"}], "check": [{"name": "title_short", "sql": "length(title) <= 100"}], "is_delete_disabled": false"#;
    assert_eq!(schema(&schema_text(columns, rules)), Vec::<String>::new());
}

#[test]
fn schema_key_missing_is_nothing_and_unknown_stops_named() {
    // a missing key means nothing: no table, no column rule
    assert_eq!(schema("{}"), Vec::<String>::new());
    assert_eq!(schema(&schema_text(r#"{"name": "b", "datatype": "text"}"#, RULES_NONE)), Vec::<String>::new());
    let column = r#"{"name": "b", "datatype": "text", "identity": "sometimes"}"#;
    assert_eq!(schema(&schema_text(column, RULES_NONE)), ["table 'a' column 'b': unknown variant `sometimes`, expected `always` or `by_default`"]);
    assert_eq!(schema(&schema_text(r#"{"name": "b"}"#, RULES_NONE)), ["table 'a' column 'b': missing field `datatype`"]);
    assert_eq!(schema(&schema_text(&column_text("b", "text"), &format!(r#"{RULES_NONE}, "tier": []"#)))[0].split(',').next(), Some("table 'a': unknown field `tier`"));
    assert_eq!(schema(r#"{"table": {"a": {"primary_key": ["b"]}}}"#), ["table 'a': missing field `column`"]);
}

// one map by constraint name for every rule's words: a name schema.json makes, or one made in `sql`; empty or not a name refused
#[test]
fn a_rule_answers_in_the_projects_words() {
    let rules = r#""unique": [{"column": ["b"]}], "check": [{"name": "a_b_short", "sql": "length(b) < 9"}]"#;
    let text = |message: &str| schema_text(&column_text("b", "text"), rules).replacen(r#"{"table": {"#, &format!(r#"{{"message": {message}, "table": {{"#), 1);
    let read = read(&text(r#"{"a_b_unique": "taken", "a_b_short": "too long", "a_no_overlap": "the slot is held"}"#)).expect("the messages are accepted");
    assert_eq!(read.message.len(), 3);
    assert_eq!(schema(&text(r#"{"Bad": " ", "a_b_unique": ""}"#)), [
        "message name 'Bad' must be lowercase letters, digits and _, starting with a letter, at most 63 characters",
        "message 'Bad' is empty: write the words its refusal answers",
        "message 'a_b_unique' is empty: write the words its refusal answers",
    ]);
    // a unique rule or a check object written with its own message is refused: the map holds it
    assert!(schema(&schema_text(&column_text("b", "text"), r#""unique": [{"column": ["b"], "message": "taken"}]"#))[0].contains("unknown field `message`"));
}

#[test]
fn schema_problems_are_all_reported() {
    let columns = [
        r#"{"name": "id", "datatype": "text", "default": "1", "identity": "always"}"#.to_string(),
        column_text("x", "varchar"),
        column_text("x", "text"),
        column_text("y; drop", "text"),
        column_text("deleted_at", "timestamptz"),
        column_text("obj_list", "jsonb"),
        column_text("electron_line", "bigint"),
        column_text("updated_at", "date"),
        r#"{"name": "z", "datatype": "text", "default": " ", "old_name": "x"}"#.to_string(),
    ]
    .join(", ");
    let rules = r#""primary_key": ["x", "missing"], "unique": [{"column": []}, {"column": ["x", "x"], "where": " "}], "index": [{"method": "fast", "on": ""}, {"method": "btree", "on": "x"}, {"method": "btree", "on": "x"}, {"method": "btree", "on": "x, z) WHERE (z = '1'"}, {"method": "btree", "on": "lower(x", "where": "z = 1) OR (true"}], "check": [{"name": "Bad", "sql": ""}, {"name": "ok", "sql": "x <> ''"}, {"name": "ok", "sql": "x <> ''"}], "is_delete_disabled": true"#;
    let text = schema_text(&columns, rules).replacen(r#"{"table": {"#, r#"{"sql": {"a b": "", "ok": "SELECT 1"}, "extension": ["pg trgm"], "table": {"#, 1);
    assert_eq!(schema(&text), [
        "extension 'pg trgm' must be lowercase letters, digits and _, starting with a letter",
        "table 'a' column 'id' identity needs datatype smallint, integer, bigint",
        "table 'a' column 'id' identity needs no default and is_not_null true",
        "table 'a' column 'x' datatype 'varchar' must be one of text, smallint, integer, bigint, numeric, double precision, boolean, date, timestamptz, jsonb, uuid, text[], integer[], bigint[]",
        "table 'a' column 'x' is listed twice",
        "table 'a' column name 'y; drop' must be lowercase letters, digits and _, starting with a letter, at most 63 characters",
        "table 'a' column 'deleted_at' is not allowed: a delete removes the row; to keep a row and switch it off, use deactivated_at and deactivated_by_id",
        "table 'a' column 'obj_list' is not allowed: a body of the one key 'obj_list' is a list of rows",
        "table 'a' column 'electron_line' is not allowed: Electron adds a column of that name to a write's rows",
        "table 'a' column 'z' default is empty: write the SQL value, or leave the key out",
        "table 'a' column 'z' old_name 'x' is a column of the table",
        "table 'a' primary_key column 'missing' is not a column of the table",
        "table 'a' primary_key column 'x' needs is_not_null true",
        "table 'a' unique has an empty column list",
        "table 'a' unique column 'x' is listed twice",
        "table 'a' unique has an empty where: write the condition, or null",
        "table 'a' index method 'fast' must be one of btree, gin, gist, hash, brin",
        "table 'a' index has an empty on",
        "table 'a' index on 'x, z) WHERE (z = '1'' closes a bracket it did not open, or leaves one open: it is only what stands inside the brackets Electron writes around it (the rows a partial index holds are written under 'where')",
        "table 'a' index on 'lower(x' closes a bracket it did not open, or leaves one open: it is only what stands inside the brackets Electron writes around it (the rows a partial index holds are written under 'where')",
        "table 'a' index where 'z = 1) OR (true' closes a bracket it did not open, or leaves one open: it is only what stands inside the brackets Electron writes around it (the rows a partial index holds are written under 'where')",
        "table 'a' check name 'Bad' must be lowercase letters, digits and _, starting with a letter, at most 63 characters",
        "table 'a' check 'Bad' has an empty sql",
        "table 'a' check 'ok' is listed twice",
        "table 'a' column 'updated_at' needs datatype timestamptz: Electron sets it on every update",
        "two unique or index entries get the same index name 'a_x_btree': write one of them differently",
        "sql name 'a b' must be lowercase letters, digits and _, starting with a letter",
        "sql 'a b' is empty",
    ]);
}

#[test]
fn a_long_name_is_cut_and_stays_distinct() {
    let index = |on: &str, only: Option<&str>| Index { method: "btree".to_string(), on: on.to_string(), only: only.map(str::to_string) };
    // column names alone: the name says it all
    assert_eq!(index_name("users", &index("email, role", None)), "users_email_role_btree");
    assert_eq!(unique_name("users", &["username".to_string(), "role".to_string()], None), "users_username_role_unique");
    // written SQL adds a hash of it: another operator or condition is another name, so the index is built again
    let hashed = |name: &str, start: &str| name.starts_with(start) && name.len() == start.len() + 9 && name[start.len()..].starts_with('_') && name[start.len() + 1..].chars().all(|letter| letter.is_ascii_hexdigit());
    assert!(hashed(&index_name("users", &index("lower(email), role", None)), "users_lower_email_role_btree"));
    let partial = |condition: &str| index_name("slot", &index("resource_id, start_at", Some(condition)));
    assert!(hashed(&partial("status = 1"), "slot_resource_id_start_at_where_status_1_btree"));
    let conditions = ["status = 1", "status <> 1", "status > 1", "status >= 1"];
    for (position, condition) in conditions.iter().enumerate() {
        assert!(conditions[..position].iter().all(|earlier| partial(earlier) != partial(condition)), "{condition}");
    }
    assert_ne!(index_name("a", &index("x + y", None)), index_name("a", &index("x - y", None)));
    let unique = |condition: &str| unique_name("slot", &["resource_id".to_string()], Some(condition));
    assert!(hashed(&unique("deactivated_at IS NULL"), "slot_resource_id_unique"));
    // a long condition keeps the name short: a message key that reads as the rule
    assert!(hashed(&unique_name("company", &["created_by_id".to_string(), "name".to_string()], Some("deactivated_at IS NULL AND kind = 1")), "company_created_by_id_name_unique"));
    assert_ne!(unique("score > 1"), unique("score < 1"));
    // a long name of other letters (still refused, but named first) is cut between characters, not inside one (before: a panic)
    let wide = index_name(&format!("a{}", "з".repeat(40)), &index("id", None));
    assert!(wide.len() <= POSTGRES_NAME_LENGTH_MAX && wide.starts_with("aзз"), "{wide}");
    let long = "a".repeat(80);
    let (first, second) = (index_name("users", &index(&long, None)), index_name("users", &index(&format!("{long}b"), None)));
    assert_eq!(first.len(), POSTGRES_NAME_LENGTH_MAX);
    assert_ne!(first, second);
}

// Column, other table and its key must fit; the column must lead an index. Each problem named.
#[test]
fn a_parent_must_fit_its_column() {
    let schema = |parent: &str, index: &str, is_delete_disabled: bool| {
        let column = |name: &str, datatype: &str| text::column(name, datatype, true);
        let table = |columns: String, key: &str, index: &str, parent: &str, is_delete_disabled: bool| format!(r#"{{"column": [{columns}], "primary_key": [{key}], "index": [{index}], "parent": [{parent}], "is_delete_disabled": {is_delete_disabled}}}"#);
        let post = table(column("id", "bigint"), r#""id""#, "", "", false);
        let pair = table(format!("{}, {}", column("a", "bigint"), column("b", "bigint")), r#""a", "b""#, "", "", false);
        let note = table(format!("{}, {}, {}", column("id", "bigint"), column("post_id", "bigint"), column("code", "text")), r#""id""#, index, parent, is_delete_disabled);
        read(&format!(r#"{{"table": {{"post": {post}, "pair": {pair}, "note": {note}}}}}"#))
    };
    const INDEX: &str = r#"{"method": "btree", "on": "post_id, id"}"#;
    let good = schema(r#"{"column": "post_id", "table": "post"}"#, INDEX, false).expect("a parent that fits is accepted");
    assert_eq!(parent_name("note", &good.table["note"].parent[0].column), "note_post_id_parent");
    let refused = |parent: &str, index: &str, is_delete_disabled: bool| schema(parent, index, is_delete_disabled).unwrap_err();
    assert_eq!(refused(r#"{"column": "post_id", "table": "post"}"#, "", false), ["table 'note' parent column 'post_id' needs a btree index that starts with it (\"on\": \"post_id\", no \"where\")"]);
    // a partial index leaves rows out: does not serve
    assert_eq!(refused(r#"{"column": "post_id", "table": "post"}"#, r#"{"method": "btree", "on": "post_id", "where": "id > 5"}"#, false), ["table 'note' parent column 'post_id' needs a btree index that starts with it (\"on\": \"post_id\", no \"where\")"]);
    assert_eq!(refused(r#"{"column": "post_id", "table": "post"}"#, INDEX, true), ["table 'note' is never deleted from (is_delete_disabled), so its rows cannot go with a parent's"]);
    assert_eq!(refused(r#"{"column": "post_id", "table": "nothing"}"#, INDEX, false), ["table 'note' parent table 'nothing' is not a table of the schema"]);
    assert_eq!(refused(r#"{"column": "post_id", "table": "pair"}"#, INDEX, false), ["table 'note' parent table 'pair' needs a primary key of one column"]);
    assert_eq!(refused(r#"{"column": "missing", "table": "post"}"#, INDEX, false), ["table 'note' parent column 'missing' is not a column of the table"]);
    assert_eq!(refused(r#"{"column": "code", "table": "post"}"#, r#"{"method": "btree", "on": "code"}"#, false), ["table 'note' parent column 'code' is text, the key of 'post' is not"]);
    assert_eq!(refused(r#"{"column": "post_id", "table": "post"}, {"column": "post_id", "table": "post"}"#, INDEX, false), ["table 'note' parent column 'post_id' is listed twice"]);
}

// a btree index ends with the primary key, in its last column's direction, as every read's order; others as written
#[test]
fn a_btree_index_ends_with_the_primary_key() {
    let columns = ["id", "created_at", "status", "title"].map(|name| text::column(name, if name == "title" { "text" } else { "bigint" }, name == "id")).join(", ");
    let indexes = r#""primary_key": ["id"], "index": [{"method": "btree", "on": "created_at"}, {"method": "btree", "on": "status desc"}, {"method": "btree", "on": "id", "where": "status = 1"}, {"method": "btree", "on": "lower(title)"}, {"method": "btree", "on": "\"id\", title"}, {"method": "gin", "on": "title gin_trgm_ops"}]"#;
    let read = read(&schema_text(&columns, indexes)).unwrap();
    let on: Vec<&str> = read.table["a"].index.iter().map(|index| index.on.as_str()).collect();
    assert_eq!(on, ["created_at, id", "status desc, id desc", "id", "lower(title), id", "\"id\", title", "title gin_trgm_ops"]);
    // written both ways: one index, said so
    let twice = r#""primary_key": ["id"], "index": [{"method": "btree", "on": "created_at"}, {"method": "btree", "on": "created_at, id"}]"#;
    assert_eq!(schema(&schema_text(&columns, twice)), ["two unique or index entries get the same index name 'a_created_at_id_btree': write one of them differently"]);
}
