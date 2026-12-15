// `schema.json` shapes and check; `apply.rs` makes the database match.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::constant::{ELECTRON_COLUMN, LOG_CHANGE_KEY_DATATYPE, LOG_CHANGE_TABLE, OBJECT_LIST_KEY, POSTGRES_COLUMN_FORBIDDEN, POSTGRES_DATATYPE, POSTGRES_DATATYPE_IDENTITY, POSTGRES_INDEX_METHOD, POSTGRES_LOOKUP_INDEX_METHOD, POSTGRES_NAME_LENGTH_MAX};

// Project's `schema.json` laid on Electron's (`core::schema`): every key becomes SQL (labels apart, `core::label`).
// A missing key means nothing (null, false, [], {}; one written so is refused, `core::schema`); an unknown key stops startup.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Schema {
    // Postgres extensions the project needs
    #[serde(default)]
    pub extension: Vec<String>,
    #[serde(default)]
    pub table: BTreeMap<String, Table>,
    #[serde(default)]
    pub sql: BTreeMap<String, String>,
    // the words a rule's refusal answers, by constraint name: any rule, made by schema.json or in `sql` (`response::refused`)
    #[serde(default)]
    pub message: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Table {
    pub column: Vec<Column>,
    #[serde(default)]
    pub primary_key: Vec<String>,
    #[serde(default)]
    pub unique: Vec<Unique>,
    #[serde(default)]
    pub index: Vec<Index>,
    #[serde(default)]
    pub check: Vec<Check>,
    #[serde(default)]
    pub parent: Vec<Parent>,
    #[serde(default)]
    pub is_update_disabled: bool,
    #[serde(default)]
    pub is_delete_disabled: bool,
    // no object route writes it (create, update, deactivate, activate, delete, import); reads follow `access`, the project's own routes and jobs write it
    #[serde(default)]
    pub is_system: bool,
    // Electron's trigger writes a row's earlier values to `log_change` on every update that changes it and every delete
    #[serde(default)]
    pub is_log_change: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Column {
    pub name: String,
    pub datatype: String,
    #[serde(default)]
    pub is_not_null: bool,
    #[serde(default)]
    pub default: Option<String>,
    #[serde(default)]
    pub identity: Option<Identity>,
    #[serde(default)]
    pub old_name: Option<String>,
    // no object route takes it, as Electron's own filled columns; the project's own routes and jobs write it
    #[serde(default)]
    pub is_system: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Identity {
    Always,
    ByDefault,
}

// `where`: null, or the condition of a partial unique index (one open booking a slot, `"status = 1"`).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Unique {
    pub column: Vec<String>,
    #[serde(rename = "where", default)]
    pub only: Option<String>,
}

// `on`: inside the brackets ("email", "created_at desc", "title gin_trgm_ops"). `where`: null or a partial index condition.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Index {
    pub method: String,
    pub on: String,
    #[serde(rename = "where", default)]
    pub only: Option<String>,
}

// `name`: Postgres's constraint name, shown when it refuses a row.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub name: String,
    pub sql: String,
}

// `column` holds the parent's key (or null); Postgres refuses unknown keys and cascades deletes (a task's comments).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Parent {
    pub column: String,
    pub table: String,
}

// Shape first, then values; every problem at once.
pub fn read(text: &str) -> Result<Schema, Vec<String>> {
    let mut schema = parse(text)?;
    let errors = check(&schema);
    if !errors.is_empty() {
        return Err(errors);
    }
    // after the checks, so a problem quotes the file's own words; checked again, as two entries may now be one index
    for table in schema.table.values_mut() {
        for index in table.index.iter_mut().filter(|index| index.method == POSTGRES_LOOKUP_INDEX_METHOD) {
            end_with_key(index, &table.primary_key);
        }
    }
    let errors = check(&schema);
    if errors.is_empty() { Ok(schema) } else { Err(errors) }
}

// Each table and column read alone, so a wrong one is named.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct SchemaFile {
    #[serde(default)]
    extension: Vec<String>,
    #[serde(default)]
    table: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    sql: BTreeMap<String, String>,
    #[serde(default)]
    message: BTreeMap<String, String>,
}

fn parse(text: &str) -> Result<Schema, Vec<String>> {
    let file: SchemaFile = serde_json::from_str(text).map_err(|error| vec![format!("not a valid schema: {error}")])?;
    let mut errors = Vec::new();
    let mut table = BTreeMap::new();
    for (table_name, mut value) in file.table {
        // an unreadable column is named, then set aside so the rest is read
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
    if errors.is_empty() { Ok(Schema { extension: file.extension, table, sql: file.sql, message: file.message }) } else { Err(errors) }
}

fn check(schema: &Schema) -> Vec<String> {
    const NAME_RULE: &str = "must be lowercase letters, digits and _, starting with a letter";
    let mut errors = Vec::new();
    for (position, extension) in schema.extension.iter().enumerate() {
        if !name_is_valid(extension) {
            errors.push(format!("extension '{extension}' {NAME_RULE}"));
        }
        if schema.extension[..position].contains(extension) {
            errors.push(format!("'extension' lists '{extension}' twice"));
        }
    }
    // index names derive from table and coverage: two equal names would be one index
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
            if column_name == OBJECT_LIST_KEY {
                errors.push(format!("{at} is not allowed: a body of the one key '{OBJECT_LIST_KEY}' is a list of rows"));
            }
            if ELECTRON_COLUMN.contains(&column_name.as_str()) {
                errors.push(format!("{at} is not allowed: Electron adds a column of that name to a write's rows"));
            }
            if table.column[..position].iter().any(|earlier| &earlier.name == column_name) {
                errors.push(format!("{at} is listed twice"));
            }
            if !POSTGRES_DATATYPE.contains(&own.datatype.as_str()) {
                errors.push(format!("{at} datatype '{}' must be one of {}", own.datatype, POSTGRES_DATATYPE.join(", ")));
            }
            if own.default.as_deref().is_some_and(|default| default.trim().is_empty()) {
                errors.push(format!("{at} default is empty: write the SQL value, or leave the key out"));
            }
            if own.identity.is_some() {
                if !POSTGRES_DATATYPE_IDENTITY.contains(&own.datatype.as_str()) {
                    errors.push(format!("{at} identity needs datatype {}", POSTGRES_DATATYPE_IDENTITY.join(", ")));
                }
                if own.default.is_some() || !own.is_not_null {
                    errors.push(format!("{at} identity needs no default and is_not_null true"));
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
        // written inside brackets Electron writes: must stay inside them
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
            // the other table's one-column primary key, same datatype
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
            // deleting a parent looks children up by this column: without a leading index each delete reads the whole table
            if !is_found_by(table, name) {
                errors.push(format!("table '{table_name}' parent column '{name}' needs a btree index that starts with it (\"on\": \"{name}\", no \"where\")"));
            }
        }

        // a logged row is named by one bigint key; Electron's log is never logged into itself
        if table.is_log_change {
            if table_name == LOG_CHANGE_TABLE {
                errors.push(format!("table '{table_name}' is the change log: it is never logged into itself"));
            }
            if !matches!(table.primary_key.as_slice(), [key] if column(key).is_some_and(|key| key.datatype == LOG_CHANGE_KEY_DATATYPE)) {
                errors.push(format!("table '{table_name}' is_log_change needs a primary key of one bigint column, which names the row in '{LOG_CHANGE_TABLE}'"));
            }
            if table.is_update_disabled && table.is_delete_disabled {
                errors.push(format!("table '{table_name}' is_log_change, but it is never updated or deleted from: nothing would be logged"));
            }
        }

        // Electron's guard sets it on every update
        if column(COLUMN_UPDATED_AT).is_some_and(|column| column.datatype != COLUMN_UPDATED_AT_DATATYPE) {
            errors.push(format!("table '{table_name}' column '{COLUMN_UPDATED_AT}' needs datatype {COLUMN_UPDATED_AT_DATATYPE}: Electron sets it on every update"));
        }
    }
    for (position, name) in index_names.iter().enumerate() {
        if index_names[..position].contains(name) {
            errors.push(format!("two unique or index entries get the same index name '{name}': write one of them differently"));
        }
    }
    // any constraint name: Postgres alone knows the rules `sql` makes, so a name schema.json does not make is taken too
    for (name, message) in &schema.message {
        if !name_is_valid(name) {
            errors.push(format!("message name '{name}' {NAME_RULE}, at most {POSTGRES_NAME_LENGTH_MAX} characters"));
        }
        if message.trim().is_empty() {
            errors.push(format!("message '{name}' is empty: write the words its refusal answers"));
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

// Written into SQL as is, so only these characters.
fn name_is_valid(name: &str) -> bool {
    let mut characters = name.chars();
    let first_is_letter = characters.next().is_some_and(|first| first.is_ascii_lowercase());
    first_is_letter && name.len() <= POSTGRES_NAME_LENGTH_MAX && characters.all(|character| character.is_ascii_lowercase() || character.is_ascii_digit() || character == '_')
}

pub const COLUMN_UPDATED_AT: &str = "updated_at";
const COLUMN_UPDATED_AT_DATATYPE: &str = "timestamptz";
pub const TABLE_USERS: &str = "users";

// SQL Electron wraps (`(<on>)`, `WHERE (<where>)`) must stay wrapped: closes only what it opened, leaves none open; brackets in '...' or "..." ignored.
// Meaning is checked by Postgres on an empty trial table before applying.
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

// A btree index ends with the primary key, as every read's order does (`read.rs` 3.), in its last column's direction: on
// `created_at` alone, `ORDER BY created_at DESC, id DESC LIMIT 20` sorts every row of the newest `created_at` (one
// transaction's inserts share it); on `created_at, id` it reads 20 entries. Also `WHERE status = 1 ORDER BY id DESC`.
// An `on` naming a key column already is kept as written.
fn end_with_key(index: &mut Index, key: &[String]) {
    let parts: Vec<String> = index.on.split(',').map(|part| part.trim().to_ascii_lowercase()).collect();
    let named = |column: &str| parts.iter().any(|part| part.split_whitespace().next().is_some_and(|first| first.trim_matches('"') == column));
    if key.is_empty() || key.iter().any(|column| named(column)) {
        return;
    }
    let direction = if parts.last().is_some_and(|last| last.split_whitespace().any(|word| word == "desc")) { " desc" } else { "" };
    index.on = format!("{}, {}", index.on, key.iter().map(|column| format!("{column}{direction}")).collect::<Vec<_>>().join(", "));
}

// Lowercase letters and digits, runs of anything else one `_`.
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

impl Table {
    // what a write answers of a row: the columns the file lists but `hidden`, in its order, by name, so a column left in the
    // database after its removal from the file is never answered
    pub fn answered(&self, hidden: &[String]) -> crate::function::encode::Answered {
        crate::function::encode::Answered::new(self.column.iter().map(|column| column.name.clone()).filter(|name| !hidden.contains(name)).collect())
    }
}

// The names of the rules the file makes, a `message` key's possible names: unique rules, checks, parents.
pub fn rule_names(schema: &Schema) -> Vec<(String, String)> {
    let mut names = Vec::new();
    for (table_name, table) in &schema.table {
        names.extend(table.unique.iter().map(|unique| (table_name.clone(), unique_name(table_name, &unique.column, unique.only.as_deref()))));
        names.extend(table.check.iter().map(|check| (table_name.clone(), check.name.clone())));
        names.extend(table.parent.iter().map(|parent| (table_name.clone(), parent_name(table_name, &parent.column))));
    }
    names
}

// A full (non-partial) btree index, unique rule or PK leads with `column`. For parent columns and relation lookups (`read::Table.found_by`).
pub fn is_found_by(table: &Table, column: &str) -> bool {
    let starts = |on: &str| on.split(',').next().is_some_and(|first| first.trim().trim_matches('"') == column);
    table.index.iter().any(|index| index.method == POSTGRES_LOOKUP_INDEX_METHOD && index.only.is_none() && starts(&index.on))
        || table.unique.iter().any(|unique| unique.only.is_none() && unique.column.first().is_some_and(|first| first == column))
        || table.primary_key.first().is_some_and(|key| key == column)
}

// From table and coverage, so an entry always finds its index again. Written SQL (an `on` other than column names, a `where`)
// adds a hash of it: another operator or condition is another name, so the old index is removed and the new one built. A
// unique rule's name is a `message` key: `<table>_<columns>_unique`, with a `where` `..._unique_<hash>` (no words of the
// condition, so it stays short: `_unique` is cut only past 63 characters of table and columns)
pub fn unique_name(table: &str, columns: &[String], only: Option<&str>) -> String {
    let defined = only.map(|only| format!("_{:08x}", mark(&format!("({}) WHERE ({only})", columns.join(", ")))));
    name_fit(&format!("{table}_{}_unique{}", columns.join("_"), defined.unwrap_or_default()))
}

pub fn index_name(table: &str, index: &Index) -> String {
    let is_columns = index.on.split(',').all(|part| name_is_valid(part.trim()));
    let defined = (!is_columns || index.only.is_some()).then(|| format!("_{:08x}", mark(&format!("USING {} ({}) WHERE ({})", index.method, index.on, index.only.as_deref().unwrap_or_default()))));
    name_fit(&format!("{table}_{}{}_{}{}", slug(&index.on), index.only.as_deref().map(|only| format!("_where_{}", slug(only))).unwrap_or_default(), index.method, defined.unwrap_or_default()))
}

// Postgres reports it when refusing a row.
pub fn parent_name(table: &str, column: &str) -> String {
    name_fit(&format!("{table}_{column}_parent"))
}

// Postgres truncates at 63 bytes: a longer name keeps its start (whole characters) and ends with a hash of the whole.
fn name_fit(name: &str) -> String {
    const MARK_LENGTH: usize = 8;
    if name.len() <= POSTGRES_NAME_LENGTH_MAX {
        return name.to_string();
    }
    format!("{}_{:08x}", &name[..name.floor_char_boundary(POSTGRES_NAME_LENGTH_MAX - MARK_LENGTH - 1)], mark(name))
}

// FNV-1a, cut to 32 bits: the same text always the same mark
fn mark(text: &str) -> u32 {
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3));
    hash as u32
}

// For tests here and in `access.rs`.
#[cfg(test)]
pub(crate) mod text {
    pub(crate) fn column(name: &str, datatype: &str, is_not_null: bool) -> String {
        format!(r#"{{"name": "{name}", "datatype": "{datatype}", "is_not_null": {is_not_null}}}"#)
    }

    // Only the PK (`key`, quoted names) and the two switches.
    pub(crate) fn table(columns: &[String], key: &str, is_update_disabled: bool, is_delete_disabled: bool) -> String {
        format!(r#"{{"column": [{}], "primary_key": [{key}], "is_update_disabled": {is_update_disabled}, "is_delete_disabled": {is_delete_disabled}}}"#, columns.join(", "))
    }
}

#[cfg(test)]
mod tests;
