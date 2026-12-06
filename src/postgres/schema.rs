// `schema.json`: its shapes and its check. `migrate.rs` makes the database match it.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::constant::{POSTGRES_COLUMN_FORBIDDEN, POSTGRES_DATATYPE, POSTGRES_DATATYPE_IDENTITY, POSTGRES_INDEX_METHOD, POSTGRES_LOOKUP_INDEX_METHOD, POSTGRES_NAME_LENGTH_MAX};
use crate::load::written;

// The whole schema, a project's `schema.json` laid on Electron's own (`core::schema`): every key
// becomes SQL, and nothing else is in it (the labels are read apart, `core::label`). Every key is
// mandatory; a key that does not apply is written `null`, `false` or `[]`. An unknown key stops startup.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Schema {
    pub control: Control,
    pub table: BTreeMap<String, Table>,
    pub sql: BTreeMap<String, String>,
}

// What holds for the whole database.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Control {
    pub extension: Vec<String>,
    pub is_updated_at_set: bool,
    pub is_truncate_disabled: bool,
    pub is_root_user_set: bool,
}

// A table as SQL writes it: its columns, then its rules.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Table {
    pub column: Vec<Column>,
    pub primary_key: Vec<String>,
    pub unique: Vec<Unique>,
    pub index: Vec<Index>,
    pub check: Vec<Check>,
    pub parent: Vec<Parent>,
    pub is_update_disabled: bool,
    pub is_delete_disabled: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Column {
    pub name: String,
    pub datatype: String,
    pub is_not_null: bool,
    #[serde(deserialize_with = "written")]
    pub default: Option<String>,
    #[serde(deserialize_with = "written")]
    pub identity: Option<Identity>,
    #[serde(deserialize_with = "written")]
    pub old_name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Identity {
    Always,
    ByDefault,
}

// No two rows hold the same values in `column`. `where` is null, or the SQL condition of the rows
// the rule holds among (a partial unique index: one open booking a slot, `"status = 1"`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Unique {
    pub column: Vec<String>,
    #[serde(rename = "where", deserialize_with = "written")]
    pub only: Option<String>,
}

// `on` is what SQL writes inside the brackets: "email", "created_at desc", "title gin_trgm_ops".
// `where` is null, or the SQL condition of the rows the index holds (a partial index).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Index {
    pub method: String,
    pub on: String,
    #[serde(rename = "where", deserialize_with = "written")]
    pub only: Option<String>,
}

// `name` is the constraint's name in Postgres, which names it when it refuses a row.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub name: String,
    pub sql: String,
}

// A row belongs to a row of another table: `column` holds that row's key (or nothing), Postgres
// refuses a key no row has, and removes the row with the one it belongs to (a task's comments).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Parent {
    pub column: String,
    pub table: String,
}

// Reads the file's text: every key present, then every value sensible. All problems at once.
pub fn read(text: &str) -> Result<Schema, Vec<String>> {
    let schema = parse(text)?;
    let errors = check(&schema);
    if errors.is_empty() { Ok(schema) } else { Err(errors) }
}

// The file's three parts. Each table, and each of its columns, is read alone, so a wrong one is
// named.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SchemaFile {
    control: serde_json::Value,
    table: BTreeMap<String, serde_json::Value>,
    sql: BTreeMap<String, String>,
}

fn parse(text: &str) -> Result<Schema, Vec<String>> {
    let file: SchemaFile = serde_json::from_str(text).map_err(|error| vec![format!("not a valid schema: {error}")])?;
    let mut errors = Vec::new();
    let control = serde_json::from_value(file.control).map_err(|error| errors.push(format!("control: {error}"))).ok();
    let mut table = BTreeMap::new();
    for (table_name, mut value) in file.table {
        // a column that cannot be read is named, then set aside so the rest of the table is read
        if let Some(columns) = value.get_mut("column").and_then(serde_json::Value::as_array_mut) {
            columns.retain(|column| match serde_json::from_value::<Column>(column.clone()) {
                Ok(_) => true,
                Err(error) => {
                    let column_name = column.get("name").and_then(serde_json::Value::as_str).unwrap_or("?");
                    errors.push(format!("table '{table_name}' column '{column_name}': {error}"));
                    false
                }
            });
        }
        match serde_json::from_value::<Table>(value) {
            Ok(read) => drop(table.insert(table_name, read)),
            Err(error) => errors.push(format!("table '{table_name}': {error}")),
        }
    }
    match control {
        Some(control) if errors.is_empty() => Ok(Schema { control, table, sql: file.sql }),
        _ => Err(errors),
    }
}

fn check(schema: &Schema) -> Vec<String> {
    const NAME_RULE: &str = "must be lowercase letters, digits and _, starting with a letter";
    let mut errors = Vec::new();
    for extension in &schema.control.extension {
        if !name_is_valid(extension) {
            errors.push(format!("control extension '{extension}' {NAME_RULE}"));
        }
    }
    // an index name is made from its table and what it covers; two that come out the same would be one index
    let mut index_names: Vec<String> = Vec::new();
    for (table_name, table) in &schema.table {
        if !name_is_valid(table_name) {
            errors.push(format!("table name '{table_name}' {NAME_RULE}, at most {POSTGRES_NAME_LENGTH_MAX} characters"));
        }
        if table.column.is_empty() {
            errors.push(format!("table '{table_name}' has no column"));
        }
        let column = |name: &str| table.column.iter().find(|column| column.name == name);

        for (position, own) in table.column.iter().enumerate() {
            let column_name = &own.name;
            let at = format!("table '{table_name}' column '{column_name}'");
            if !name_is_valid(column_name) {
                errors.push(format!("table '{table_name}' column name '{column_name}' {NAME_RULE}, at most {POSTGRES_NAME_LENGTH_MAX} characters"));
            }
            if POSTGRES_COLUMN_FORBIDDEN.contains(&column_name.as_str()) {
                errors.push(format!("{at} is not allowed: a delete removes the row; to keep a row and switch it off, use deactivated_at and deactivated_by_id"));
            }
            if table.column[..position].iter().any(|earlier| &earlier.name == column_name) {
                errors.push(format!("{at} is listed twice"));
            }
            if !POSTGRES_DATATYPE.contains(&own.datatype.as_str()) {
                errors.push(format!("{at} datatype '{}' must be one of {}", own.datatype, POSTGRES_DATATYPE.join(", ")));
            }
            if own.default.as_deref().is_some_and(|default| default.trim().is_empty()) {
                errors.push(format!("{at} default is empty: write the SQL value, or null"));
            }
            if own.identity.is_some() {
                if !POSTGRES_DATATYPE_IDENTITY.contains(&own.datatype.as_str()) {
                    errors.push(format!("{at} identity needs datatype {}", POSTGRES_DATATYPE_IDENTITY.join(", ")));
                }
                if own.default.is_some() || !own.is_not_null {
                    errors.push(format!("{at} identity needs default null and is_not_null true"));
                }
            }
            if let Some(old_name) = &own.old_name {
                if !name_is_valid(old_name) {
                    errors.push(format!("{at} old_name '{old_name}' {NAME_RULE}"));
                }
                if column(old_name).is_some() {
                    errors.push(format!("{at} old_name '{old_name}' is a column of the table"));
                }
            }
        }

        let listed = |what: &str, names: &[String], errors: &mut Vec<String>| {
            for (position, name) in names.iter().enumerate() {
                if column(name).is_none() {
                    errors.push(format!("table '{table_name}' {what} column '{name}' is not a column of the table"));
                }
                if names[..position].contains(name) {
                    errors.push(format!("table '{table_name}' {what} column '{name}' is listed twice"));
                }
            }
        };
        listed("primary_key", &table.primary_key, &mut errors);
        for name in &table.primary_key {
            if column(name).is_some_and(|column| !column.is_not_null) {
                errors.push(format!("table '{table_name}' primary_key column '{name}' needs is_not_null true"));
            }
        }
        // what is written goes into SQL between brackets Electron writes: it must stay inside them
        let enclosed = |what: &str, key: &str, sql: &str, errors: &mut Vec<String>| {
            if sql.trim().is_empty() {
                errors.push(format!("table '{table_name}' {what} has an empty {key}{}", if key == "where" { ": write the condition, or null" } else { "" }));
            } else if !brackets_close(sql) {
                errors.push(format!("table '{table_name}' {what} {key} '{sql}' closes a bracket it did not open, or leaves one open: it is only what stands inside the brackets Electron writes around it (the rows a partial index holds are written under 'where')"));
            }
        };
        for unique in &table.unique {
            if unique.column.is_empty() {
                errors.push(format!("table '{table_name}' unique has an empty column list"));
            }
            listed("unique", &unique.column, &mut errors);
            if let Some(only) = &unique.only {
                enclosed("unique", "where", only, &mut errors);
            }
            index_names.push(unique_name(table_name, &unique.column, unique.only.as_deref()));
        }
        for index in &table.index {
            if !POSTGRES_INDEX_METHOD.contains(&index.method.as_str()) {
                errors.push(format!("table '{table_name}' index method '{}' must be one of {}", index.method, POSTGRES_INDEX_METHOD.join(", ")));
            }
            enclosed("index", "on", &index.on, &mut errors);
            if let Some(only) = &index.only {
                enclosed("index", "where", only, &mut errors);
            }
            index_names.push(index_name(table_name, index));
        }
        for (position, check) in table.check.iter().enumerate() {
            if !name_is_valid(&check.name) {
                errors.push(format!("table '{table_name}' check name '{}' {NAME_RULE}, at most {POSTGRES_NAME_LENGTH_MAX} characters", check.name));
            }
            if table.check[..position].iter().any(|earlier| earlier.name == check.name) {
                errors.push(format!("table '{table_name}' check '{}' is listed twice", check.name));
            }
            if check.sql.trim().is_empty() {
                errors.push(format!("table '{table_name}' check '{}' has an empty sql", check.name));
            }
        }
        for (position, parent) in table.parent.iter().enumerate() {
            let Parent { column: name, table: other } = parent;
            if table.parent[..position].iter().any(|earlier| &earlier.column == name) {
                errors.push(format!("table '{table_name}' parent column '{name}' is listed twice"));
            }
            let Some(own) = column(name) else {
                errors.push(format!("table '{table_name}' parent column '{name}' is not a column of the table"));
                continue;
            };
            // the key the column holds: the other table's one-column primary key, of the same datatype
            match schema.table.get(other).map(|other| (other, other.primary_key.as_slice())) {
                None => errors.push(format!("table '{table_name}' parent table '{other}' is not a table of the schema")),
                Some((found, [key])) => {
                    if found.column.iter().find(|column| &column.name == key).is_some_and(|key| key.datatype != own.datatype) {
                        errors.push(format!("table '{table_name}' parent column '{name}' is {}, the key of '{other}' is not", own.datatype));
                    }
                }
                Some(_) => errors.push(format!("table '{table_name}' parent table '{other}' needs a primary key of one column")),
            }
            if table.is_delete_disabled {
                errors.push(format!("table '{table_name}' is never deleted from (is_delete_disabled), so its rows cannot go with a parent's"));
            }
            // removing a parent row looks its children up by this column: without an index that
            // starts with it, every delete would read the whole table
            if !is_found_by(table, name) {
                errors.push(format!("table '{table_name}' parent column '{name}' needs a btree index that starts with it (\"on\": \"{name}\", \"where\": null)"));
            }
        }

        if schema.control.is_updated_at_set && column(COLUMN_UPDATED_AT).is_some_and(|column| column.datatype != "timestamptz") {
            errors.push(format!("table '{table_name}' column '{COLUMN_UPDATED_AT}' needs datatype timestamptz while control is_updated_at_set is true"));
        }
    }
    // the root user is written into these columns
    if schema.control.is_root_user_set {
        for (name, datatype) in ROOT_USER_COLUMN {
            let found = schema.table.get(TABLE_USERS).and_then(|table| table.column.iter().find(|column| column.name == name));
            if found.is_none_or(|column| column.datatype != datatype) {
                errors.push(format!("control is_root_user_set is true, so table '{TABLE_USERS}' needs column '{name}' with datatype {datatype}"));
            }
        }
    }
    for (position, name) in index_names.iter().enumerate() {
        if index_names[..position].contains(name) {
            errors.push(format!("two unique or index entries get the same index name '{name}': write one of them differently"));
        }
    }
    for (name, statement) in &schema.sql {
        if !name_is_valid(name) {
            errors.push(format!("sql name '{name}' {NAME_RULE}"));
        }
        if statement.trim().is_empty() {
            errors.push(format!("sql '{name}' is empty"));
        }
    }
    errors
}

// A name goes into SQL as written, so only these characters are accepted.
fn name_is_valid(name: &str) -> bool {
    let mut characters = name.chars();
    let first_is_letter = characters.next().is_some_and(|first| first.is_ascii_lowercase());
    first_is_letter && name.len() <= POSTGRES_NAME_LENGTH_MAX && characters.all(|character| character.is_ascii_lowercase() || character.is_ascii_digit() || character == '_')
}

// What a control switch acts on.
pub const COLUMN_UPDATED_AT: &str = "updated_at";
pub const TABLE_USERS: &str = "users";
const ROOT_USER_COLUMN: [(&str, &str); 5] = [("id", "bigint"), ("username", "text"), ("password", "text"), ("role", "smallint"), ("permissions", "integer[]")];

// SQL written in a key that Electron puts between brackets (`(<on>)`, `WHERE (<where>)`) stays
// between them: every bracket it closes it opened, and it leaves none open. Brackets inside a
// text ('...') or a quoted name ("...") are not counted. Nothing else of the SQL is read: what
// it means is Postgres's to say, asked on an empty trial table before anything is applied.
fn brackets_close(sql: &str) -> bool {
    let (mut depth, mut quote) = (0usize, None);
    for character in sql.chars() {
        match (quote, character) {
            (Some(open), _) if character == open => quote = None,
            (Some(_), _) => {}
            (None, '\'' | '"') => quote = Some(character),
            (None, '(') => depth += 1,
            (None, ')') if depth == 0 => return false,
            (None, ')') => depth -= 1,
            (None, _) => {}
        }
    }
    depth == 0 && quote.is_none()
}

// SQL as a part of a name: its letters and digits in lowercase, everything between them one `_`.
fn slug(sql: &str) -> String {
    let mut slug = String::new();
    for character in sql.chars() {
        if character.is_ascii_alphanumeric() {
            slug.push(character.to_ascii_lowercase());
        } else if !slug.ends_with('_') && !slug.is_empty() {
            slug.push('_');
        }
    }
    slug.trim_end_matches('_').to_string()
}

// Whether rows of the table are found by a value of `column` without reading the whole table: a
// btree index, a unique rule or the primary key starts with it, and holds every row (a partial
// one does not find the rows it leaves out). Asked of a parent's column, and of the column a
// relation looks rows up by (`read::Table.found_by`).
pub fn is_found_by(table: &Table, column: &str) -> bool {
    let starts = |on: &str| on.split(',').next().is_some_and(|first| first.trim().trim_matches('"') == column);
    table.index.iter().any(|index| index.method == POSTGRES_LOOKUP_INDEX_METHOD && index.only.is_none() && starts(&index.on))
        || table.unique.iter().any(|unique| unique.only.is_none() && unique.column.first().is_some_and(|first| first == column))
        || table.primary_key.first().is_some_and(|key| key == column)
}

// The name of the index behind a `unique` entry, and of an `index` entry: made from what it
// covers and, for a partial one, its condition, so the same entry always finds its own index
// again and one whose condition changed is another index (the old one is removed, the new built).
pub fn unique_name(table: &str, columns: &[String], only: Option<&str>) -> String {
    name_fit(&format!("{table}_{}{}_unique", columns.join("_"), only.map(|only| format!("_where_{}", slug(only))).unwrap_or_default()))
}

pub fn index_name(table: &str, index: &Index) -> String {
    name_fit(&format!("{table}_{}{}_{}", slug(&index.on), index.only.as_deref().map(|only| format!("_where_{}", slug(only))).unwrap_or_default(), index.method))
}

// The name of the rule that ties a row to its parent, which Postgres gives when it refuses a row.
pub fn parent_name(table: &str, column: &str) -> String {
    name_fit(&format!("{table}_{column}_parent"))
}

// Postgres cuts a name at 63 bytes; a longer one keeps its start and ends with a mark of the whole.
fn name_fit(name: &str) -> String {
    const MARK_LENGTH: usize = 8;
    if name.len() <= POSTGRES_NAME_LENGTH_MAX {
        return name.to_string();
    }
    let mark = name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3));
    format!("{}_{:08x}", &name[..POSTGRES_NAME_LENGTH_MAX - MARK_LENGTH - 1], mark as u32)
}

// JSON text of a schema's parts, for the tests here and in `access.rs`.
#[cfg(test)]
pub(crate) mod text {
    pub(crate) fn column(name: &str, datatype: &str, is_not_null: bool) -> String {
        format!(r#"{{"name": "{name}", "datatype": "{datatype}", "is_not_null": {is_not_null}, "default": null, "identity": null, "old_name": null}}"#)
    }

    // A table with no rules but its primary key (`key`, its column names quoted) and the two switches.
    pub(crate) fn table(columns: &[String], key: &str, is_update_disabled: bool, is_delete_disabled: bool) -> String {
        format!(r#"{{"column": [{}], "primary_key": [{key}], "unique": [], "index": [], "check": [], "parent": [], "is_update_disabled": {is_update_disabled}, "is_delete_disabled": {is_delete_disabled}}}"#, columns.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A schema of one table `a`, given its columns and its rules as JSON text.
    fn schema_text(columns: &str, rules: &str) -> String {
        format!(r#"{{"control": {{"extension": [], "is_updated_at_set": true, "is_truncate_disabled": true, "is_root_user_set": false}}, "table": {{"a": {{"column": [{columns}], {rules}}}}}, "sql": {{}}}}"#)
    }

    const RULES_NONE: &str = r#""primary_key": [], "unique": [], "index": [], "check": [], "parent": [], "is_update_disabled": false, "is_delete_disabled": false"#;

    fn column_text(name: &str, datatype: &str) -> String {
        text::column(name, datatype, false)
    }

    fn schema(text: &str) -> Vec<String> {
        read(text).err().unwrap_or_default()
    }

    // The schema.json of this repo is accepted.
    #[test]
    fn the_repo_schema_file_passes() {
        assert_eq!(schema(&crate::core::repo_schema()), Vec::<String>::new());
    }

    #[test]
    fn good_schema_passes() {
        let columns = r#"{"name": "id", "datatype": "bigint", "is_not_null": true, "default": null, "identity": "always", "old_name": null}, {"name": "title", "datatype": "text", "is_not_null": true, "default": "'none'", "identity": null, "old_name": "name"}"#;
        let rules = r#""primary_key": ["id"], "unique": [{"column": ["title"], "where": null}, {"column": ["title"], "where": "id > 0"}], "index": [{"method": "btree", "on": "lower(title)", "where": null}, {"method": "btree", "on": "lower(title)", "where": "title <> ')'"}], "check": [{"name": "title_short", "sql": "length(title) <= 100"}], "parent": [], "is_update_disabled": false, "is_delete_disabled": false"#;
        assert_eq!(schema(&schema_text(columns, rules)), Vec::<String>::new());
    }

    #[test]
    fn schema_key_missing_or_unknown_stops_and_is_named() {
        assert_eq!(schema(r#"{"control": {}, "table": {}}"#), ["not a valid schema: missing field `sql` at line 1 column 28"]);
        let column = r#"{"name": "b", "datatype": "text", "is_not_null": false, "default": null, "identity": null}"#;
        assert_eq!(schema(&schema_text(column, RULES_NONE)), ["table 'a' column 'b': missing field `old_name`"]);
        let column = r#"{"name": "b", "datatype": "text", "is_not_null": false, "default": null, "identity": "sometimes", "old_name": null}"#;
        assert_eq!(schema(&schema_text(column, RULES_NONE)), ["table 'a' column 'b': unknown variant `sometimes`, expected `always` or `by_default`"]);
        assert_eq!(schema(&schema_text(&column_text("b", "text"), &RULES_NONE.replace(r#", "is_delete_disabled": false"#, ""))), ["table 'a': missing field `is_delete_disabled`"]);
        assert_eq!(schema(&schema_text(&column_text("b", "text"), &format!(r#"{RULES_NONE}, "tier": []"#)))[0].split(',').next(), Some("table 'a': unknown field `tier`"));
        let text = schema_text(&column_text("b", "text"), RULES_NONE).replace(r#""extension": [], "#, "");
        assert_eq!(schema(&text), ["control: missing field `extension`"]);
    }

    #[test]
    fn the_root_user_needs_its_columns() {
        let text = schema_text(&column_text("b", "text"), RULES_NONE).replace(r#""is_root_user_set": false"#, r#""is_root_user_set": true"#);
        assert_eq!(schema(&text), ["id bigint", "username text", "password text", "role smallint", "permissions integer[]"].map(|column| {
            let (name, datatype) = column.split_once(' ').unwrap();
            format!("control is_root_user_set is true, so table 'users' needs column '{name}' with datatype {datatype}")
        }));
    }

    #[test]
    fn schema_problems_are_all_reported() {
        let columns = [
            r#"{"name": "id", "datatype": "text", "is_not_null": false, "default": "1", "identity": "always", "old_name": null}"#.to_string(),
            column_text("x", "varchar"),
            column_text("x", "text"),
            column_text("y; drop", "text"),
            column_text("deleted_at", "timestamptz"),
            column_text("updated_at", "date"),
            r#"{"name": "z", "datatype": "text", "is_not_null": false, "default": " ", "identity": null, "old_name": "x"}"#.to_string(),
        ]
        .join(", ");
        let rules = r#""primary_key": ["x", "missing"], "unique": [{"column": [], "where": null}, {"column": ["x", "x"], "where": " "}], "index": [{"method": "fast", "on": "", "where": null}, {"method": "btree", "on": "x", "where": null}, {"method": "btree", "on": "x", "where": null}, {"method": "btree", "on": "x, z) WHERE (z = '1'", "where": null}, {"method": "btree", "on": "lower(x", "where": "z = 1) OR (true"}], "check": [{"name": "Bad", "sql": ""}, {"name": "ok", "sql": "x <> ''"}, {"name": "ok", "sql": "x <> ''"}], "parent": [], "is_update_disabled": false, "is_delete_disabled": true"#;
        let text = schema_text(&columns, rules).replace(r#""extension": []"#, r#""extension": ["pg trgm"]"#).replace(r#""sql": {}"#, r#""sql": {"a b": "", "ok": "SELECT 1"}"#);
        assert_eq!(schema(&text), [
            "control extension 'pg trgm' must be lowercase letters, digits and _, starting with a letter",
            "table 'a' column 'id' identity needs datatype smallint, integer, bigint",
            "table 'a' column 'id' identity needs default null and is_not_null true",
            "table 'a' column 'x' datatype 'varchar' must be one of text, smallint, integer, bigint, numeric, double precision, boolean, date, timestamptz, jsonb, uuid, text[], integer[], bigint[]",
            "table 'a' column 'x' is listed twice",
            "table 'a' column name 'y; drop' must be lowercase letters, digits and _, starting with a letter, at most 63 characters",
            "table 'a' column 'deleted_at' is not allowed: a delete removes the row; to keep a row and switch it off, use deactivated_at and deactivated_by_id",
            "table 'a' column 'z' default is empty: write the SQL value, or null",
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
            "table 'a' column 'updated_at' needs datatype timestamptz while control is_updated_at_set is true",
            "two unique or index entries get the same index name 'a_x_btree': write one of them differently",
            "sql name 'a b' must be lowercase letters, digits and _, starting with a letter",
            "sql 'a b' is empty",
        ]);
    }

    #[test]
    fn a_long_name_is_cut_and_stays_distinct() {
        let index = |on: &str| Index { method: "btree".to_string(), on: on.to_string(), only: None };
        assert_eq!(index_name("users", &index("lower(email), role")), "users_lower_email_role_btree");
        assert_eq!(unique_name("users", &["username".to_string(), "role".to_string()], None), "users_username_role_unique");
        // a partial one is named with its condition, so another condition is another index
        assert_eq!(index_name("slot", &Index { method: "btree".to_string(), on: "resource_id, start_at".to_string(), only: Some("status = 1".to_string()) }), "slot_resource_id_start_at_where_status_1_btree");
        assert_eq!(unique_name("slot", &["resource_id".to_string()], Some("deactivated_at IS NULL")), "slot_resource_id_where_deactivated_at_is_null_unique");
        let long = "a".repeat(80);
        let (first, second) = (index_name("users", &index(&long)), index_name("users", &index(&format!("{long}b"))));
        assert_eq!(first.len(), POSTGRES_NAME_LENGTH_MAX);
        assert_ne!(first, second);
    }

    // A row tied to a parent: the column, the other table and its key must fit, and the column
    // must lead an index. Each problem is named.
    #[test]
    fn a_parent_must_fit_its_column() {
        let schema = |parent: &str, index: &str, is_delete_disabled: bool| {
            let column = |name: &str, datatype: &str| text::column(name, datatype, true);
            let table = |columns: String, key: &str, index: &str, parent: &str, is_delete_disabled: bool| format!(r#"{{"column": [{columns}], "primary_key": [{key}], "unique": [], "index": [{index}], "check": [], "parent": [{parent}], "is_update_disabled": false, "is_delete_disabled": {is_delete_disabled}}}"#);
            let post = table(column("id", "bigint"), r#""id""#, "", "", false);
            let pair = table(format!("{}, {}", column("a", "bigint"), column("b", "bigint")), r#""a", "b""#, "", "", false);
            let note = table(format!("{}, {}, {}", column("id", "bigint"), column("post_id", "bigint"), column("code", "text")), r#""id""#, index, parent, is_delete_disabled);
            read(&format!(r#"{{"control": {{"extension": [], "is_updated_at_set": true, "is_truncate_disabled": true, "is_root_user_set": false}}, "table": {{"post": {post}, "pair": {pair}, "note": {note}}}, "sql": {{}}}}"#))
        };
        const INDEX: &str = r#"{"method": "btree", "on": "post_id, id", "where": null}"#;
        let good = schema(r#"{"column": "post_id", "table": "post"}"#, INDEX, false).expect("a parent that fits is accepted");
        assert_eq!(parent_name("note", &good.table["note"].parent[0].column), "note_post_id_parent");
        let refused = |parent: &str, index: &str, is_delete_disabled: bool| schema(parent, index, is_delete_disabled).unwrap_err();
        assert_eq!(refused(r#"{"column": "post_id", "table": "post"}"#, "", false), ["table 'note' parent column 'post_id' needs a btree index that starts with it (\"on\": \"post_id\", \"where\": null)"]);
        // a partial index leaves rows out, so it does not serve
        assert_eq!(refused(r#"{"column": "post_id", "table": "post"}"#, r#"{"method": "btree", "on": "post_id", "where": "id > 5"}"#, false), ["table 'note' parent column 'post_id' needs a btree index that starts with it (\"on\": \"post_id\", \"where\": null)"]);
        assert_eq!(refused(r#"{"column": "post_id", "table": "post"}"#, INDEX, true), ["table 'note' is never deleted from (is_delete_disabled), so its rows cannot go with a parent's"]);
        assert_eq!(refused(r#"{"column": "post_id", "table": "nothing"}"#, INDEX, false), ["table 'note' parent table 'nothing' is not a table of the schema"]);
        assert_eq!(refused(r#"{"column": "post_id", "table": "pair"}"#, INDEX, false), ["table 'note' parent table 'pair' needs a primary key of one column"]);
        assert_eq!(refused(r#"{"column": "missing", "table": "post"}"#, INDEX, false), ["table 'note' parent column 'missing' is not a column of the table"]);
        assert_eq!(refused(r#"{"column": "code", "table": "post"}"#, r#"{"method": "btree", "on": "code", "where": null}"#, false), ["table 'note' parent column 'code' is text, the key of 'post' is not"]);
        assert_eq!(refused(r#"{"column": "post_id", "table": "post"}, {"column": "post_id", "table": "post"}"#, INDEX, false), ["table 'note' parent column 'post_id' is listed twice"]);
    }
}
