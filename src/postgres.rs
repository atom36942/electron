// The one Postgres database: its connection pool, the check that it answers, and the schema.

use std::collections::HashMap;
use std::time::Duration;

use deadpool_postgres::{Manager, ManagerConfig, Pool, RecyclingMethod, Runtime};
use tokio_postgres::NoTls;

use crate::constant::{POSTGRES_COLUMN_BASE, POSTGRES_CONNECT_TIMEOUT_SEC, POSTGRES_DATATYPE, POSTGRES_POOL_SIZE_MAX, POSTGRES_POOL_WAIT_TIMEOUT_SEC, POSTGRES_READ_ONLY_OPTION, POSTGRES_SCHEMA_LOCK_ID};

// The schema file: a list of tables. Every key is mandatory; an unknown key stops startup.
#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Table {
    pub name: String,
    pub column: Vec<Column>,
}

#[derive(Debug, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Column {
    pub name: String,
    pub datatype: String,
    pub null: bool,
}

// In read-only mode every connection is opened read-only, so Postgres itself refuses any write.
pub fn pool_create(postgres_url: &str, is_read_only: bool) -> Result<Pool, String> {
    let mut config: tokio_postgres::Config = postgres_url.parse().map_err(|error| format!("'config_postgres_url' is not a valid Postgres URL: {error}"))?;
    config.connect_timeout(Duration::from_secs(POSTGRES_CONNECT_TIMEOUT_SEC));
    if is_read_only {
        let options = match config.get_options() {
            Some(options) => format!("{options} {POSTGRES_READ_ONLY_OPTION}"),
            None => POSTGRES_READ_ONLY_OPTION.to_string(),
        };
        config.options(&options);
    }
    let manager = Manager::from_config(config, NoTls, ManagerConfig { recycling_method: RecyclingMethod::Fast });
    Pool::builder(manager)
        .max_size(POSTGRES_POOL_SIZE_MAX)
        .wait_timeout(Some(Duration::from_secs(POSTGRES_POOL_WAIT_TIMEOUT_SEC)))
        .create_timeout(Some(Duration::from_secs(POSTGRES_CONNECT_TIMEOUT_SEC)))
        .runtime(Runtime::Tokio1)
        .build()
        .map_err(|error| format!("postgres pool cannot be created: {error}"))
}

// Takes a connection and runs one query: true only when Postgres really answers.
pub async fn ping(pool: &Pool) -> Result<(), String> {
    let client = pool.get().await.map_err(|error| format!("postgres cannot be reached: {error}"))?;
    client.query_one("SELECT 1", &[]).await.map_err(|error| format!("postgres cannot be reached: {error}"))?;
    Ok(())
}

// Makes the database hold every table and column of the schema. It only adds: a missing table or
// column is created; one that exists with another datatype or null rule stops startup; anything
// else in the database is left alone. One transaction: all of it is applied, or none.
// Returns what was added.
pub async fn schema_apply(pool: &Pool, schema: &[Table]) -> Result<Vec<String>, Vec<String>> {
    let failed = |error: tokio_postgres::Error| vec![format!("postgres schema cannot be applied: {error}")];
    let mut client = pool.get().await.map_err(|error| vec![format!("postgres cannot be reached: {error}")])?;
    let transaction = client.transaction().await.map_err(failed)?;

    // Two servers starting together apply one after the other.
    transaction.query("SELECT pg_advisory_xact_lock($1)", &[&POSTGRES_SCHEMA_LOCK_ID]).await.map_err(failed)?;
    let is_database_read_only: bool = transaction.query_one("SELECT pg_is_in_recovery() OR current_setting('transaction_read_only')::boolean", &[]).await.map_err(failed)?.get(0);
    if is_database_read_only {
        return Err(vec!["'config_is_read_only' is false but the database is read-only (a replica or a read-only login): set it to true".to_string()]);
    }

    // The name Postgres itself uses for each datatype (timestamptz is 'timestamp with time zone').
    let datatype_rows = transaction.query("SELECT datatype, to_regtype(datatype)::text FROM unnest($1::text[]) AS list(datatype)", &[&POSTGRES_DATATYPE.to_vec()]).await.map_err(failed)?;
    let datatype_postgres: HashMap<String, String> = datatype_rows.iter().map(|row| (row.get(0), row.get(1))).collect();

    // What the database holds now for the tables of the schema: (table, column) -> (datatype, null).
    let table_names: Vec<&str> = schema.iter().map(|table| table.name.as_str()).collect();
    let existing_rows = transaction
        .query(
            "SELECT c.relname::text, a.attname::text, format_type(a.atttypid, NULL), NOT a.attnotnull
             FROM pg_attribute a JOIN pg_class c ON c.oid = a.attrelid
             WHERE c.relnamespace = current_schema()::text::regnamespace AND c.relkind = 'r' AND c.relname::text = ANY($1) AND a.attnum > 0 AND NOT a.attisdropped",
            &[&table_names],
        )
        .await
        .map_err(failed)?;
    let existing: HashMap<(String, String), (String, bool)> = existing_rows.iter().map(|row| ((row.get(0), row.get(1)), (row.get(2), row.get(3)))).collect();

    let mut statements = Vec::new();
    let mut added = Vec::new();
    let mut errors = Vec::new();
    for table in schema {
        let table_name = &table.name;
        let own_columns = table.column.iter().map(|column| (column.name.clone(), format!("{}{}", column.datatype, if column.null { "" } else { " NOT NULL" })));
        let base_columns = POSTGRES_COLUMN_BASE.iter().map(|(name, definition)| (name.to_string(), definition.to_string()));
        let columns: Vec<(String, String)> = base_columns.chain(own_columns).collect();
        if !existing.keys().any(|(existing_table, _)| existing_table == table_name) {
            let definitions: Vec<String> = columns.iter().map(|(name, definition)| format!("\"{name}\" {definition}")).collect();
            statements.push(format!("CREATE TABLE \"{table_name}\" ({})", definitions.join(", ")));
            added.push(format!("table {table_name}"));
            continue;
        }
        for (name, definition) in &columns {
            if !existing.contains_key(&(table_name.clone(), name.clone())) {
                statements.push(format!("ALTER TABLE \"{table_name}\" ADD COLUMN \"{name}\" {definition}"));
                added.push(format!("column {table_name}.{name}"));
            }
        }
        for column in &table.column {
            if let Some((existing_datatype, existing_null)) = existing.get(&(table_name.clone(), column.name.clone())) {
                if existing_datatype != &datatype_postgres[&column.datatype] || existing_null != &column.null {
                    let null_text = |null: bool| if null { "null: true" } else { "null: false" };
                    errors.push(format!(
                        "table '{table_name}' column '{}' is ({existing_datatype}, {}) in the database but ({}, {}) in the schema: Electron never changes a column",
                        column.name, null_text(*existing_null), column.datatype, null_text(column.null)
                    ));
                }
            }
        }
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    for statement in &statements {
        transaction.batch_execute(statement).await.map_err(|error| vec![format!("postgres schema cannot be applied: {statement}: {error}")])?;
    }
    transaction.commit().await.map_err(failed)?;
    Ok(added)
}
