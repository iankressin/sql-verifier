use std::collections::{BTreeMap, BTreeSet};

use duckdb::types::{Decimal, Value};
use duckdb::{Config, Connection, Row as DuckDbRow, Statement, params_from_iter};
use sqlws_ir::{
    Catalog, CellValue, ColumnName, Row, SqlType, TableInstance, TableName, TableSchema,
};

use super::error::OracleError;
use super::eval::{NullabilityPolicy, validate_input_tables};

type TableDdlShape = Vec<(ColumnName, SqlType)>;

pub(crate) struct DuckDbSession {
    conn: Connection,
    active_shapes: BTreeMap<TableName, TableDdlShape>,
    loaded_rows: BTreeMap<TableName, Vec<Row>>,
}

impl std::fmt::Debug for DuckDbSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DuckDbSession").finish_non_exhaustive()
    }
}

struct PreparedTable<'conn> {
    name: TableName,
    delete_stmt: Statement<'conn>,
    insert_stmt: Statement<'conn>,
}

struct StagedTableLoad<'a> {
    table_idx: usize,
    desired_rows: &'a [Row],
    encoded_rows: Vec<Vec<Value>>,
}

impl DuckDbSession {
    pub(crate) fn open() -> Result<Self, OracleError> {
        let config = Config::default().threads(1)?.with("preserve_insertion_order", "false")?;
        let conn = Connection::open_in_memory_with_flags(config)?;
        conn.execute_batch("PRAGMA disable_optimizer; PRAGMA disable_progress_bar;")?;
        Ok(Self { conn, active_shapes: BTreeMap::new(), loaded_rows: BTreeMap::new() })
    }

    pub(crate) fn execute_one(
        &mut self,
        sql: &str,
        catalog: &Catalog,
        inputs: &BTreeMap<TableName, TableInstance>,
    ) -> Result<TableInstance, OracleError> {
        let mut results = self.execute_batch(sql, catalog, std::slice::from_ref(inputs))?;
        results.pop().ok_or_else(|| {
            OracleError::DuckDb(String::from("single-dataset execution returned no result"))
        })
    }

    pub(crate) fn execute_batch(
        &mut self,
        sql: &str,
        catalog: &Catalog,
        datasets: &[BTreeMap<TableName, TableInstance>],
    ) -> Result<Vec<TableInstance>, OracleError> {
        self.prepare_catalog(catalog)?;
        self.run_prepared_batch(sql, catalog, datasets)
    }

    pub(crate) fn query_current(&mut self, sql: &str) -> Result<TableInstance, OracleError> {
        let mut stmt = self.conn.prepare(sql)?;
        execute_prepared_query(&mut stmt)
    }

    fn prepare_catalog(&mut self, catalog: &Catalog) -> Result<(), OracleError> {
        let desired_shapes = catalog_ddl_shapes(catalog);
        if self.active_shapes == desired_shapes {
            return Ok(());
        }
        let mut to_drop: BTreeSet<TableName> = self.active_shapes.keys().cloned().collect();
        for table_name in desired_shapes.keys() {
            to_drop.insert(table_name.clone());
        }
        self.active_shapes.clear();
        self.loaded_rows.clear();
        if !to_drop.is_empty() {
            let drop_ddl = to_drop
                .iter()
                .map(|table_name| {
                    format!("DROP TABLE IF EXISTS {};", quote_ident(table_name.as_str()))
                })
                .collect::<Vec<_>>()
                .join("\n");
            self.conn.execute_batch(&drop_ddl)?;
        }
        create_catalog_tables(&self.conn, catalog)?;
        for table_name in desired_shapes.keys() {
            self.loaded_rows.insert(table_name.clone(), Vec::new());
        }
        self.active_shapes = desired_shapes;
        Ok(())
    }

    fn run_prepared_batch(
        &mut self,
        sql: &str,
        catalog: &Catalog,
        datasets: &[BTreeMap<TableName, TableInstance>],
    ) -> Result<Vec<TableInstance>, OracleError> {
        let mut tables = prepare_tables(&self.conn, catalog)?;
        let mut query_stmt = self.conn.prepare(sql)?;
        let mut outputs = Vec::with_capacity(datasets.len());
        for dataset in datasets {
            validate_input_tables(catalog, dataset, NullabilityPolicy::AllowNulls)?;
            load_dataset_into_tables(&mut tables, &mut self.loaded_rows, dataset)?;
            outputs.push(execute_prepared_query(&mut query_stmt)?);
        }
        Ok(outputs)
    }
}

pub(crate) fn execute_in_duckdb(
    sql: &str,
    catalog: &Catalog,
    inputs: &BTreeMap<TableName, TableInstance>,
) -> Result<TableInstance, OracleError> {
    DuckDbSession::open()?.execute_one(sql, catalog, inputs)
}

pub(crate) fn quote_ident(ident: &str) -> String {
    format!("\"{}\"", ident.replace('"', "\"\""))
}

fn catalog_ddl_shapes(catalog: &Catalog) -> BTreeMap<TableName, TableDdlShape> {
    catalog
        .tables
        .iter()
        .map(|(name, schema)| {
            let shape = schema.columns.iter().map(|col| (col.name.clone(), col.ty)).collect();
            (name.clone(), shape)
        })
        .collect()
}

fn prepare_tables<'conn>(
    conn: &'conn Connection,
    catalog: &Catalog,
) -> Result<Vec<PreparedTable<'conn>>, OracleError> {
    let mut prepared = Vec::with_capacity(catalog.tables.len());
    for (table_name, schema) in &catalog.tables {
        let delete_sql = format!("DELETE FROM {}", quote_ident(table_name.as_str()));
        let insert_sql = build_insert_sql(table_name, schema);
        prepared.push(PreparedTable {
            name: table_name.clone(),
            delete_stmt: conn.prepare(&delete_sql)?,
            insert_stmt: conn.prepare(&insert_sql)?,
        });
    }
    Ok(prepared)
}

fn load_dataset_into_tables(
    tables: &mut [PreparedTable<'_>],
    loaded_rows: &mut BTreeMap<TableName, Vec<Row>>,
    inputs: &BTreeMap<TableName, TableInstance>,
) -> Result<(), OracleError> {
    let staged = stage_table_loads(tables, loaded_rows, inputs);
    for load in staged {
        let Some(table) = tables.get_mut(load.table_idx) else {
            continue;
        };
        let needs_delete =
            loaded_rows.remove(&table.name).is_none_or(|previous| !previous.is_empty());
        if needs_delete {
            table.delete_stmt.execute([])?;
        }
        for params in load.encoded_rows {
            table.insert_stmt.execute(params_from_iter(params))?;
        }
        loaded_rows.insert(table.name.clone(), load.desired_rows.to_vec());
    }
    Ok(())
}

fn stage_table_loads<'a>(
    tables: &[PreparedTable<'_>],
    loaded_rows: &BTreeMap<TableName, Vec<Row>>,
    inputs: &'a BTreeMap<TableName, TableInstance>,
) -> Vec<StagedTableLoad<'a>> {
    let mut staged = Vec::new();
    for (table_idx, table) in tables.iter().enumerate() {
        let desired_rows: &[Row] =
            inputs.get(&table.name).map_or(&[], |instance| instance.rows.as_slice());
        if loaded_rows.get(&table.name).is_some_and(|rows| rows.as_slice() == desired_rows) {
            continue;
        }
        let encoded_rows = desired_rows
            .iter()
            .map(|row| row.cells.iter().map(cell_to_duckdb_value).collect())
            .collect();
        staged.push(StagedTableLoad { table_idx, desired_rows, encoded_rows });
    }
    staged
}

fn create_catalog_tables(conn: &Connection, catalog: &Catalog) -> Result<(), OracleError> {
    if catalog.tables.is_empty() {
        return Ok(());
    }
    let ddl = catalog
        .tables
        .iter()
        .map(|(table_name, schema)| build_unconstrained_create_table_ddl(table_name, schema))
        .collect::<Vec<_>>()
        .join("\n");
    conn.execute_batch(&ddl)?;
    Ok(())
}

fn build_unconstrained_create_table_ddl(table_name: &TableName, schema: &TableSchema) -> String {
    let columns = schema
        .columns
        .iter()
        .map(|col| format!("{} {}", quote_ident(col.name.as_str()), sql_type_name(col.ty)))
        .collect::<Vec<_>>()
        .join(", ");
    let quoted_table = quote_ident(table_name.as_str());
    format!("CREATE TABLE {quoted_table} ({columns});")
}

fn build_insert_sql(table_name: &TableName, schema: &TableSchema) -> String {
    let column_list = schema
        .columns
        .iter()
        .map(|col| quote_ident(col.name.as_str()))
        .collect::<Vec<_>>()
        .join(", ");
    let placeholders = vec!["?"; schema.columns.len()].join(", ");
    let quoted_table = quote_ident(table_name.as_str());
    format!("INSERT INTO {quoted_table} ({column_list}) VALUES ({placeholders})")
}

fn execute_prepared_query(stmt: &mut Statement<'_>) -> Result<TableInstance, OracleError> {
    let mut rows = stmt.query([])?;
    let Some(stmt_ref) = rows.as_ref() else {
        return Err(OracleError::DuckDb(String::from(
            "executed query did not expose a statement handle",
        )));
    };
    let columns: Vec<ColumnName> =
        stmt_ref.column_names().into_iter().map(ColumnName::new).collect();
    validate_unique_output_columns(&columns)?;
    let mut output_rows = Vec::new();
    while let Some(db_row) = rows.next()? {
        output_rows.push(decode_row(db_row, &columns)?);
    }
    Ok(TableInstance { columns, rows: output_rows })
}

fn validate_unique_output_columns(columns: &[ColumnName]) -> Result<(), OracleError> {
    let mut seen = BTreeSet::new();
    for column in columns {
        if !seen.insert(column) {
            return Err(OracleError::DuckDb(format!(
                "query returned duplicate output column `{column}`"
            )));
        }
    }
    Ok(())
}

fn decode_row(db_row: &DuckDbRow<'_>, columns: &[ColumnName]) -> Result<Row, OracleError> {
    let mut cells = Vec::with_capacity(columns.len());
    for index in 0..columns.len() {
        let value: Value = db_row.get(index)?;
        cells.push(value_to_cell(value)?);
    }
    Ok(Row { cells })
}

fn value_to_cell(value: Value) -> Result<CellValue, OracleError> {
    match value {
        Value::Null => Ok(CellValue::Null),
        Value::Boolean(flag) => Ok(CellValue::Bool(flag)),
        Value::TinyInt(number) => Ok(CellValue::Int(i128::from(number))),
        Value::SmallInt(number) => Ok(CellValue::Int(i128::from(number))),
        Value::Int(number) => Ok(CellValue::Int(i128::from(number))),
        Value::BigInt(number) => Ok(CellValue::Int(i128::from(number))),
        Value::HugeInt(number) => Ok(CellValue::Int(number)),
        Value::Text(text) => Ok(CellValue::Text(text)),
        Value::Decimal(decimal) => decimal_to_cell(decimal),
        Value::UHugeInt(_)
        | Value::UTinyInt(_)
        | Value::USmallInt(_)
        | Value::UInt(_)
        | Value::UBigInt(_)
        | Value::Float(_)
        | Value::Double(_)
        | Value::Timestamp(_, _)
        | Value::Blob(_)
        | Value::Geometry(_)
        | Value::Date32(_)
        | Value::Time64(_, _)
        | Value::Interval { .. }
        | Value::List(_)
        | Value::Enum(_)
        | Value::Struct(_)
        | Value::Array(_)
        | Value::Map(_)
        | Value::Union(_) => Err(OracleError::UnsupportedDuckDbValue(format!("{value:?}"))),
        _ => Err(OracleError::UnsupportedDuckDbValue(format!(
            "unrecognized DuckDB value: {value:?}"
        ))),
    }
}

fn decimal_to_cell(decimal: Decimal) -> Result<CellValue, OracleError> {
    // DuckDB returns SUM over HUGEINT as DECIMAL(38, 0); scale-0 decimals represent exact integers.
    if decimal.scale() == 0 {
        return Ok(CellValue::Int(decimal.value()));
    }
    Err(OracleError::UnsupportedDuckDbValue(format!(
        "DECIMAL({}, {})",
        decimal.width(),
        decimal.scale()
    )))
}

fn cell_to_duckdb_value(cell: &CellValue) -> Value {
    match cell {
        CellValue::Null => Value::Null,
        CellValue::Int(number) => Value::HugeInt(*number),
        CellValue::Bool(flag) => Value::Boolean(*flag),
        CellValue::Text(text) => Value::Text(text.clone()),
    }
}

fn sql_type_name(ty: SqlType) -> &'static str {
    match ty {
        SqlType::Int => "HUGEINT",
        SqlType::Bool => "BOOLEAN",
        SqlType::Text => "VARCHAR",
    }
}
