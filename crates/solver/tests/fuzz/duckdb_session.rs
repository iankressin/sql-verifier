use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use duckdb::types::{Decimal, Value};
use duckdb::{Config, Connection, Row as DuckDbRow, Statement, params_from_iter};
use ir::{Catalog, CellValue, ColumnName, Row, SqlType, TableInstance, TableName, TableSchema};

use crate::oracle::OracleError;

pub(crate) struct DuckDbSession {
    inner: RefCell<SessionState>,
}

impl std::fmt::Debug for DuckDbSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DuckDbSession").finish_non_exhaustive()
    }
}

type TableDdlShape = Vec<(ColumnName, SqlType)>;

struct SessionState {
    conn: Connection,
    active_shapes: BTreeMap<TableName, TableDdlShape>,
    loaded_rows: BTreeMap<TableName, Vec<Row>>,
}

struct PreparedTable<'conn> {
    name: TableName,
    schema: TableSchema,
    delete_stmt: Statement<'conn>,
    insert_stmt: Statement<'conn>,
}

impl DuckDbSession {
    pub(crate) fn open() -> Result<Self, OracleError> {
        let config = Config::default().threads(1)?.with("preserve_insertion_order", "false")?;
        let conn = Connection::open_in_memory_with_flags(config)?;
        conn.execute_batch("PRAGMA disable_optimizer; PRAGMA disable_progress_bar;")?;
        Ok(Self {
            inner: RefCell::new(SessionState {
                conn,
                active_shapes: BTreeMap::new(),
                loaded_rows: BTreeMap::new(),
            }),
        })
    }

    pub(crate) fn execute_batch(
        &self,
        sql: &str,
        catalog: &Catalog,
        datasets: &[BTreeMap<TableName, TableInstance>],
    ) -> Result<Vec<TableInstance>, OracleError> {
        let mut state = self.inner.borrow_mut();
        state.prepare_catalog(catalog)?;
        state.run_prepared_batch(sql, catalog, datasets)
    }
}

impl SessionState {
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
        if catalog.tables.is_empty() {
            return Ok(());
        }
        let create_ddl = catalog
            .tables
            .iter()
            .map(|(table_name, schema)| build_create_table_ddl(table_name, schema))
            .collect::<Vec<_>>()
            .join("\n");
        self.conn.execute_batch(&create_ddl)?;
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
        let order = dataset_execution_order(datasets);
        let mut outputs = vec![TableInstance::default(); datasets.len()];
        for idx in order {
            let Some(dataset) = datasets.get(idx) else {
                continue;
            };
            validate_input_tables(catalog, dataset)?;
            load_dataset_into_tables(&mut tables, &mut self.loaded_rows, dataset)?;
            let actual = execute_prepared_query(&mut query_stmt)?;
            if let Some(slot) = outputs.get_mut(idx) {
                *slot = actual;
            }
        }
        Ok(outputs)
    }
}

fn dataset_execution_order(datasets: &[BTreeMap<TableName, TableInstance>]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..datasets.len()).collect();
    if order.len() <= 2 {
        return order;
    }
    if let Some(rest) = order.get_mut(1..) {
        rest.sort_by(|left, right| datasets.get(*left).cmp(&datasets.get(*right)));
    }
    order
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
            schema: schema.clone(),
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
    for table in tables {
        let desired_rows: &[Row] =
            inputs.get(&table.name).map_or(&[], |instance| instance.rows.as_slice());
        if loaded_rows.get(&table.name).is_some_and(|rows| rows.as_slice() == desired_rows) {
            continue;
        }
        let needs_delete =
            loaded_rows.remove(&table.name).is_none_or(|previous| !previous.is_empty());
        if needs_delete {
            table.delete_stmt.execute([])?;
        }
        for (row_index, row) in desired_rows.iter().enumerate() {
            let mut params = Vec::with_capacity(table.schema.columns.len());
            push_row_params(&table.name, &table.schema, row, row_index, &mut params)?;
            table.insert_stmt.execute(params_from_iter(params))?;
        }
        loaded_rows.insert(table.name.clone(), desired_rows.to_vec());
    }
    Ok(())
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

fn validate_input_tables(
    catalog: &Catalog,
    inputs: &BTreeMap<TableName, TableInstance>,
) -> Result<(), OracleError> {
    for (table_name, instance) in inputs {
        let Some(schema) = catalog.table(table_name) else {
            return Err(OracleError::UnknownInputTable(table_name.clone()));
        };
        let expected: Vec<ColumnName> = schema.columns.iter().map(|col| col.name.clone()).collect();
        if instance.columns != expected {
            return Err(OracleError::ColumnMismatch {
                table: table_name.clone(),
                expected,
                actual: instance.columns.clone(),
            });
        }
    }
    Ok(())
}

fn build_create_table_ddl(table_name: &TableName, schema: &TableSchema) -> String {
    let columns = schema
        .columns
        .iter()
        .map(|col| format!("{} {}", quote_ident(col.name.as_str()), sql_type_name(col.ty)))
        .collect::<Vec<_>>()
        .join(", ");
    format!("CREATE TABLE {} ({columns});", quote_ident(table_name.as_str()))
}

fn build_insert_sql(table_name: &TableName, schema: &TableSchema) -> String {
    let column_list = schema
        .columns
        .iter()
        .map(|col| quote_ident(col.name.as_str()))
        .collect::<Vec<_>>()
        .join(", ");
    let placeholders = vec!["?"; schema.columns.len()].join(", ");
    format!(
        "INSERT INTO {} ({column_list}) VALUES ({placeholders})",
        quote_ident(table_name.as_str())
    )
}

fn push_row_params(
    table_name: &TableName,
    schema: &TableSchema,
    row: &Row,
    row_index: usize,
    params: &mut Vec<Value>,
) -> Result<(), OracleError> {
    if row.cells.len() != schema.columns.len() {
        return Err(OracleError::RowShapeMismatch { table: table_name.clone(), row_index });
    }
    for column in &schema.columns {
        let Some(cell) = row.cells.get(&column.name) else {
            return Err(OracleError::RowShapeMismatch { table: table_name.clone(), row_index });
        };
        if !cell_matches_type(cell, column.ty) {
            return Err(OracleError::CellTypeMismatch {
                table: table_name.clone(),
                column: column.name.clone(),
                expected: column.ty,
                actual: cell.clone(),
            });
        }
        params.push(cell_to_duckdb_value(cell));
    }
    Ok(())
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
    let mut cells = BTreeMap::new();
    for (index, column) in columns.iter().enumerate() {
        let value: Value = db_row.get(index)?;
        cells.insert(column.clone(), value_to_cell(value)?);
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

fn cell_matches_type(cell: &CellValue, expected: SqlType) -> bool {
    match (expected, cell) {
        (SqlType::Int | SqlType::Bool | SqlType::Text, CellValue::Null)
        | (SqlType::Int, CellValue::Int(_))
        | (SqlType::Bool, CellValue::Bool(_))
        | (SqlType::Text, CellValue::Text(_)) => true,
        (SqlType::Int, CellValue::Bool(_) | CellValue::Text(_))
        | (SqlType::Bool, CellValue::Int(_) | CellValue::Text(_))
        | (SqlType::Text, CellValue::Int(_) | CellValue::Bool(_)) => false,
    }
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

fn quote_ident(ident: &str) -> String {
    format!("\"{}\"", ident.replace('"', "\"\""))
}
