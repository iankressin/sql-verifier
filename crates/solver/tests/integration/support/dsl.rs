use std::collections::BTreeMap;

use sqlws_ir::{
    AggOp, AggregateExpression, Axiom, BinaryOp, Catalog, CellValue, ColumnDef, ColumnName,
    ColumnRef, Date, Law, Literal, ProjectionItem, RelationName, RelationalExpression, Row,
    ScalarExpression, SqlType, TableInstance, TableName, TableSchema, Timestamp, UnaryOp,
    VerificationBound, VerificationSpec,
};

pub(crate) fn not_null_col(name: &str, ty: SqlType) -> ColumnDef {
    ColumnDef { name: ColumnName::new(name), ty, nullable: false }
}

pub(crate) fn null_col(name: &str, ty: SqlType) -> ColumnDef {
    ColumnDef { name: ColumnName::new(name), ty, nullable: true }
}

pub(crate) fn bound(value: usize) -> VerificationBound {
    VerificationBound::new(value).expect("test bound must be non-zero")
}

pub(crate) fn table_schema(name: &str, columns: Vec<ColumnDef>) -> (TableName, TableSchema) {
    (TableName::public(name), TableSchema { columns })
}

pub(crate) fn catalog(tables: Vec<(TableName, TableSchema)>) -> Catalog {
    Catalog { tables: tables.into_iter().collect() }
}

pub(crate) fn scan(table: &str, alias: Option<&str>) -> RelationalExpression {
    RelationalExpression::Scan {
        table: TableName::public(table),
        alias: alias.map(RelationName::new),
    }
}

pub(crate) fn rename(input: RelationalExpression, alias: &str) -> RelationalExpression {
    RelationalExpression::Rename { input: Box::new(input), alias: RelationName::new(alias) }
}

pub(crate) fn qref(table: &str, column: &str) -> ColumnRef {
    ColumnRef::qualified(RelationName::new(table), ColumnName::new(column))
}

pub(crate) fn uref(column: &str) -> ColumnRef {
    ColumnRef::unqualified(ColumnName::new(column))
}

pub(crate) fn qcol(table: &str, column: &str) -> ScalarExpression {
    ScalarExpression::Column(qref(table, column))
}

pub(crate) fn ucol(column: &str) -> ScalarExpression {
    ScalarExpression::Column(uref(column))
}

pub(crate) fn int_lit(value: i64) -> ScalarExpression {
    ScalarExpression::Literal(Literal::Int(value))
}

pub(crate) fn date_lit(value: Date) -> ScalarExpression {
    ScalarExpression::Literal(Literal::Date(value))
}

pub(crate) fn timestamp_lit(value: Timestamp) -> ScalarExpression {
    ScalarExpression::Literal(Literal::Timestamp(value))
}

pub(crate) fn timestamptz_lit(value: Timestamp) -> ScalarExpression {
    ScalarExpression::Literal(Literal::TimestampTz(value))
}

pub(crate) fn unary(op: UnaryOp, expr: ScalarExpression) -> ScalarExpression {
    ScalarExpression::Unary { op, expr: Box::new(expr) }
}

pub(crate) fn bin(
    op: BinaryOp,
    left: ScalarExpression,
    right: ScalarExpression,
) -> ScalarExpression {
    ScalarExpression::Binary { op, left: Box::new(left), right: Box::new(right) }
}

pub(crate) fn proj_item(expr: ScalarExpression, alias: &str) -> ProjectionItem {
    ProjectionItem { expr, alias: ColumnName::new(alias) }
}

pub(crate) fn agg_item(op: AggOp, alias: &str) -> AggregateExpression {
    AggregateExpression { op, alias: ColumnName::new(alias) }
}

pub(crate) fn unique_axiom(table: &str, columns: &[&str], nulls_distinct: bool) -> Axiom {
    Axiom::Unique {
        table: TableName::public(table),
        columns: columns.iter().copied().map(ColumnName::new).collect(),
        nulls_distinct,
    }
}

pub(crate) fn not_null_axiom(table: &str, column: &str) -> Axiom {
    Axiom::NotNull { table: TableName::public(table), column: ColumnName::new(column) }
}

pub(crate) fn fk_axiom(
    child_table: &str,
    child_column: &str,
    parent_table: &str,
    parent_column: &str,
) -> Axiom {
    Axiom::ForeignKey {
        child_table: TableName::public(child_table),
        child_column: ColumnName::new(child_column),
        parent_table: TableName::public(parent_table),
        parent_column: ColumnName::new(parent_column),
    }
}

pub(crate) fn unique_law(columns: &[&str], nulls_distinct: bool) -> Law {
    Law::Unique { columns: columns.iter().copied().map(ColumnName::new).collect(), nulls_distinct }
}

pub(crate) fn not_null_law(column: &str) -> Law {
    Law::NotNull { column: ColumnName::new(column) }
}

pub(crate) fn preserves_sum_law(input_table: &str, input_column: &str, output_column: &str) -> Law {
    Law::PreservesSum {
        input_table: TableName::public(input_table),
        input_column: ColumnName::new(input_column),
        output_column: ColumnName::new(output_column),
    }
}

pub(crate) fn spec(
    catalog: Catalog,
    axioms: Vec<Axiom>,
    laws: Vec<Law>,
    max_bound: usize,
) -> VerificationSpec {
    VerificationSpec { catalog, axioms, laws, max_bound: bound(max_bound) }
}

pub(crate) fn row<const N: usize>(cells: [CellValue; N]) -> Row {
    Row { cells: cells.into_iter().collect() }
}

pub(crate) fn table_rows(columns: &[&str], rows: Vec<Row>) -> TableInstance {
    TableInstance { columns: columns.iter().copied().map(ColumnName::new).collect(), rows }
}

pub(crate) fn inputs<const N: usize>(
    entries: [(&str, TableInstance); N],
) -> BTreeMap<TableName, TableInstance> {
    entries.into_iter().map(|(name, instance)| (TableName::public(name), instance)).collect()
}

pub(crate) fn cell<'a>(table: &'a TableInstance, row_idx: usize, column: &str) -> &'a CellValue {
    let col_idx = table
        .column_index(&ColumnName::new(column))
        .unwrap_or_else(|| panic!("missing column `{column}`"));
    &table.rows[row_idx].cells[col_idx]
}
