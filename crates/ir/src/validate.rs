use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::error::IrError;
use crate::expression::{AggOp, AggregateExpression, BinaryOp, Literal, ScalarExpression, UnaryOp};
use crate::law::{Law, VerificationSpec};
use crate::names::{ColumnName, ColumnRef, TableName};
use crate::relational::{JoinKind, ProjectionItem, RelationalExpression};
use crate::schema::{Axiom, Catalog, ColumnDef, SqlType, TableSchema};

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct OutputColumn {
    pub qualifier: Option<TableName>,
    pub name: ColumnName,
    pub ty: SqlType,
    pub nullable: bool,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct OutputSchema {
    pub columns: Vec<OutputColumn>,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
struct Typed {
    ty: Option<SqlType>,
    nullable: bool,
}

impl Typed {
    const UNTYPED_NULL: Self = Self { ty: None, nullable: true };

    fn known(ty: SqlType, nullable: bool) -> Self {
        Self { ty: Some(ty), nullable }
    }
}

/// # Errors
/// Returns [`IrError`] if the plan fails scope, uniqueness, arity, or type validation.
pub fn validate_plan(
    catalog: &Catalog,
    plan: &RelationalExpression,
) -> Result<OutputSchema, IrError> {
    match plan {
        RelationalExpression::Scan { table, alias } => {
            validate_scan(catalog, table, alias.as_ref())
        }
        RelationalExpression::Filter { input, predicate } => {
            let input_schema = validate_plan(catalog, input)?;
            validate_predicate(&input_schema, predicate)?;
            Ok(input_schema)
        }
        RelationalExpression::Project { input, items } => {
            validate_project(&validate_plan(catalog, input)?, items)
        }
        RelationalExpression::Join { kind, left, right, on } => {
            let left_schema = validate_plan(catalog, left)?;
            let right_schema = validate_plan(catalog, right)?;
            validate_join(*kind, left_schema, right_schema, on)
        }
        RelationalExpression::Aggregate { input, group_by, aggregates } => {
            validate_aggregate(&validate_plan(catalog, input)?, group_by, aggregates)
        }
        RelationalExpression::Distinct { input } => validate_plan(catalog, input),
    }
}

/// # Errors
/// Returns [`IrError`] if `max_bound == 0` or any catalog table, axiom, or law is invalid.
pub fn validate_spec(spec: &VerificationSpec, output: &OutputSchema) -> Result<(), IrError> {
    if spec.max_bound == 0 {
        return Err(IrError::InvalidBound { max_bound: 0 });
    }
    for table_schema in spec.catalog.tables.values() {
        validate_table_columns(table_schema)?;
    }
    for axiom in &spec.axioms {
        validate_axiom(&spec.catalog, axiom)?;
    }
    for law in &spec.laws {
        validate_law(&spec.catalog, output, law)?;
    }
    Ok(())
}

fn validate_scan(
    catalog: &Catalog,
    table: &TableName,
    alias: Option<&TableName>,
) -> Result<OutputSchema, IrError> {
    let table_schema = lookup_table(catalog, table)?;
    validate_table_columns(table_schema)?;
    let qualifier = alias.unwrap_or(table);
    let columns = table_schema
        .columns
        .iter()
        .map(|col| OutputColumn {
            qualifier: Some(qualifier.clone()),
            name: col.name.clone(),
            ty: col.ty,
            nullable: col.nullable,
        })
        .collect();
    Ok(OutputSchema { columns })
}

fn validate_join(
    kind: JoinKind,
    left: OutputSchema,
    right: OutputSchema,
    on: &ScalarExpression,
) -> Result<OutputSchema, IrError> {
    let left_qualifiers: BTreeSet<&TableName> =
        left.columns.iter().filter_map(|col| col.qualifier.as_ref()).collect();
    let mut right_qualifiers = right.columns.iter().filter_map(|col| col.qualifier.as_ref());
    if let Some(shared) = right_qualifiers.find(|qualifier| left_qualifiers.contains(qualifier)) {
        return Err(IrError::DuplicateTableScope(shared.clone()));
    }
    // LEFT JOIN emits NULL-padded right columns when no right row satisfies the ON predicate.
    let right_null_padded = match kind {
        JoinKind::Inner => false,
        JoinKind::Left => true,
    };
    let right_columns = right
        .columns
        .into_iter()
        .map(|col| OutputColumn { nullable: col.nullable || right_null_padded, ..col });
    let combined =
        OutputSchema { columns: left.columns.into_iter().chain(right_columns).collect() };
    validate_predicate(&combined, on)?;
    Ok(combined)
}

fn validate_project(
    input: &OutputSchema,
    items: &[ProjectionItem],
) -> Result<OutputSchema, IrError> {
    if items.is_empty() {
        return Err(IrError::EmptyProjection);
    }
    let mut seen_aliases = BTreeSet::new();
    let columns = items
        .iter()
        .map(|item| {
            claim_unique_name(&mut seen_aliases, &item.alias)?;
            let typed = typecheck_expression(input, &item.expr)?;
            Ok(OutputColumn {
                qualifier: None,
                name: item.alias.clone(),
                // Bare untyped NULL in a projection defaults to nullable TEXT.
                ty: typed.ty.unwrap_or(SqlType::Text),
                nullable: typed.nullable,
            })
        })
        .collect::<Result<_, IrError>>()?;
    Ok(OutputSchema { columns })
}

fn validate_aggregate(
    input: &OutputSchema,
    group_by: &[ColumnRef],
    aggregates: &[AggregateExpression],
) -> Result<OutputSchema, IrError> {
    if group_by.is_empty() && aggregates.is_empty() {
        return Err(IrError::EmptyAggregate);
    }
    let group_columns = group_by.iter().map(|col_ref| resolve_column(input, col_ref).cloned());
    let aggregate_columns = aggregates.iter().map(|agg| aggregate_column(input, agg));
    let mut seen_names = BTreeSet::new();
    let columns = group_columns
        .chain(aggregate_columns)
        .map(|column| {
            let column = column?;
            claim_unique_name(&mut seen_names, &column.name)?;
            Ok(column)
        })
        .collect::<Result<_, IrError>>()?;
    Ok(OutputSchema { columns })
}

fn aggregate_column(
    input: &OutputSchema,
    agg: &AggregateExpression,
) -> Result<OutputColumn, IrError> {
    let nullable = match &agg.op {
        AggOp::CountStar => false,
        AggOp::CountColumn(col_ref) => {
            resolve_column(input, col_ref)?;
            false
        }
        AggOp::Sum(col_ref) => {
            require_type(resolve_column(input, col_ref)?.ty, SqlType::Int, "SUM argument")?;
            // SQL SUM over zero non-NULL rows returns NULL, whereas COUNT returns 0.
            true
        }
    };
    Ok(OutputColumn { qualifier: None, name: agg.alias.clone(), ty: SqlType::Int, nullable })
}

fn validate_predicate(schema: &OutputSchema, expr: &ScalarExpression) -> Result<(), IrError> {
    match typecheck_expression(schema, expr)?.ty {
        Some(SqlType::Bool) | None => Ok(()),
        Some(actual @ (SqlType::Int | SqlType::Text)) => Err(IrError::PredicateNotBool { actual }),
    }
}

fn typecheck_expression(schema: &OutputSchema, expr: &ScalarExpression) -> Result<Typed, IrError> {
    match expr {
        ScalarExpression::Column(col_ref) => {
            let col = resolve_column(schema, col_ref)?;
            Ok(Typed::known(col.ty, col.nullable))
        }
        ScalarExpression::Literal(lit) => Ok(typecheck_literal(lit)),
        ScalarExpression::Unary { op, expr } => {
            typecheck_unary(*op, typecheck_expression(schema, expr)?)
        }
        ScalarExpression::Binary { op, left, right } => {
            let left_typed = typecheck_expression(schema, left)?;
            let right_typed = typecheck_expression(schema, right)?;
            typecheck_binary(*op, left_typed, right_typed)
        }
    }
}

fn typecheck_literal(lit: &Literal) -> Typed {
    let ty = match lit {
        Literal::Null => return Typed::UNTYPED_NULL,
        Literal::Int(_) => SqlType::Int,
        Literal::Bool(_) => SqlType::Bool,
        Literal::Text(_) => SqlType::Text,
    };
    Typed::known(ty, false)
}

fn typecheck_unary(op: UnaryOp, operand: Typed) -> Result<Typed, IrError> {
    let (ty, context) = match op {
        UnaryOp::Not => (SqlType::Bool, "NOT operand"),
        UnaryOp::Neg => (SqlType::Int, "unary negation operand"),
        // SQL IS NULL and IS NOT NULL always evaluate to TRUE or FALSE, never NULL.
        UnaryOp::IsNull | UnaryOp::IsNotNull => return Ok(Typed::known(SqlType::Bool, false)),
    };
    require_operand_type(operand, Some(ty), context)?;
    Ok(Typed::known(ty, operand.nullable))
}

fn typecheck_binary(op: BinaryOp, left: Typed, right: Typed) -> Result<Typed, IrError> {
    let (operand_ty, result_ty, context) = match op {
        BinaryOp::Eq | BinaryOp::Neq => (left.ty, SqlType::Bool, "equality comparison"),
        BinaryOp::Lt | BinaryOp::Lte | BinaryOp::Gt | BinaryOp::Gte => {
            (Some(SqlType::Int), SqlType::Bool, "ordering comparison")
        }
        BinaryOp::Add | BinaryOp::Sub => (Some(SqlType::Int), SqlType::Int, "arithmetic operand"),
        BinaryOp::And | BinaryOp::Or => (Some(SqlType::Bool), SqlType::Bool, "logical operand"),
    };
    require_operand_type(left, operand_ty, context)?;
    require_operand_type(right, operand_ty, context)?;
    // SQL 3-valued logic: a NULL operand yields NULL (UNKNOWN for comparisons and logic).
    Ok(Typed::known(result_ty, left.nullable || right.nullable))
}

fn require_operand_type(
    operand: Typed,
    expected: Option<SqlType>,
    context: &str,
) -> Result<(), IrError> {
    match (operand.ty, expected) {
        (Some(actual), Some(expected)) => require_type(actual, expected, context),
        (None, _) | (_, None) => Ok(()),
    }
}

fn require_type(actual: SqlType, expected: SqlType, context: &str) -> Result<(), IrError> {
    if actual == expected {
        return Ok(());
    }
    Err(IrError::TypeMismatch { expected, actual, context: context.to_owned() })
}

fn resolve_column<'a>(
    schema: &'a OutputSchema,
    col_ref: &ColumnRef,
) -> Result<&'a OutputColumn, IrError> {
    let mut matches = schema.columns.iter().filter(|col| {
        col.name == col_ref.column
            && col_ref.table.as_ref().is_none_or(|table| col.qualifier.as_ref() == Some(table))
    });
    let Some(first) = matches.next() else {
        return Err(IrError::UnknownColumn(col_ref.clone()));
    };
    if matches.next().is_some() {
        return Err(IrError::AmbiguousColumn(col_ref.column.clone()));
    }
    Ok(first)
}

fn resolve_output_column<'a>(
    output: &'a OutputSchema,
    column: &ColumnName,
) -> Result<&'a OutputColumn, IrError> {
    resolve_column(output, &ColumnRef::unqualified(column.clone()))
}

fn lookup_table<'a>(catalog: &'a Catalog, table: &TableName) -> Result<&'a TableSchema, IrError> {
    catalog.table(table).ok_or_else(|| IrError::UnknownTable(table.clone()))
}

fn lookup_column<'a>(
    catalog: &'a Catalog,
    table: &TableName,
    column: &ColumnName,
) -> Result<&'a ColumnDef, IrError> {
    lookup_table(catalog, table)?
        .column(column)
        .ok_or_else(|| IrError::UnknownColumn(ColumnRef::qualified(table.clone(), column.clone())))
}

fn claim_unique_name(seen: &mut BTreeSet<ColumnName>, name: &ColumnName) -> Result<(), IrError> {
    if seen.insert(name.clone()) {
        return Ok(());
    }
    Err(IrError::DuplicateColumnName(name.clone()))
}

fn validate_table_columns(table: &TableSchema) -> Result<(), IrError> {
    let mut seen = BTreeSet::new();
    table.columns.iter().try_for_each(|col| claim_unique_name(&mut seen, &col.name))
}

fn validate_unique_columns<T>(
    columns: &[ColumnName],
    lookup: impl Fn(&ColumnName) -> Result<T, IrError>,
) -> Result<(), IrError> {
    if columns.is_empty() {
        return Err(IrError::EmptyUniqueColumns);
    }
    let mut seen = BTreeSet::new();
    columns.iter().try_for_each(|column| claim_unique_name(&mut seen, column))?;
    for column in columns {
        lookup(column)?;
    }
    Ok(())
}

fn validate_axiom(catalog: &Catalog, axiom: &Axiom) -> Result<(), IrError> {
    match axiom {
        Axiom::Unique { table, columns, nulls_distinct: _ } => {
            lookup_table(catalog, table)?;
            validate_unique_columns(columns, |column| lookup_column(catalog, table, column))
        }
        Axiom::NotNull { table, column } => {
            lookup_column(catalog, table, column)?;
            Ok(())
        }
        Axiom::ForeignKey { child_table, child_column, parent_table, parent_column } => {
            let child = lookup_column(catalog, child_table, child_column)?.ty;
            let parent = lookup_column(catalog, parent_table, parent_column)?.ty;
            if child != parent {
                return Err(IrError::ForeignKeyTypeMismatch { child, parent });
            }
            Ok(())
        }
    }
}

fn validate_law(catalog: &Catalog, output: &OutputSchema, law: &Law) -> Result<(), IrError> {
    match law {
        Law::Unique { columns, nulls_distinct: _ } => {
            validate_unique_columns(columns, |column| resolve_output_column(output, column))
        }
        Law::NotNull { column } => {
            resolve_output_column(output, column)?;
            Ok(())
        }
        Law::PreservesSum { input_table, input_column, output_column } => {
            let input_ty = lookup_column(catalog, input_table, input_column)?.ty;
            require_type(input_ty, SqlType::Int, "PreservesSum input column")?;
            let output_ty = resolve_output_column(output, output_column)?.ty;
            require_type(output_ty, SqlType::Int, "PreservesSum output column")
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use crate::error::IrError;
    use crate::expression::{
        AggOp, AggregateExpression, BinaryOp, Literal, ScalarExpression, UnaryOp,
    };
    use crate::law::{Law, VerificationSpec};
    use crate::names::{ColumnName, ColumnRef, TableName};
    use crate::relational::{JoinKind, ProjectionItem, RelationalExpression};
    use crate::schema::{Axiom, Catalog, ColumnDef, SqlType, TableSchema};
    use crate::validate::{OutputColumn, OutputSchema, validate_plan, validate_spec};

    fn col_def(name: &str, ty: SqlType, nullable: bool) -> ColumnDef {
        ColumnDef { name: ColumnName::new(name), ty, nullable }
    }

    fn out_col(qualifier: Option<&str>, name: &str, ty: SqlType, nullable: bool) -> OutputColumn {
        OutputColumn {
            qualifier: qualifier.map(TableName::new),
            name: ColumnName::new(name),
            ty,
            nullable,
        }
    }

    fn sample_catalog() -> Catalog {
        let orders = TableSchema {
            name: TableName::new("orders"),
            columns: vec![
                col_def("id", SqlType::Int, false),
                col_def("customer_id", SqlType::Int, false),
                col_def("amount", SqlType::Int, false),
                col_def("discount", SqlType::Int, true),
                col_def("active", SqlType::Bool, true),
                col_def("note", SqlType::Text, true),
            ],
        };
        let customers = TableSchema {
            name: TableName::new("customers"),
            columns: vec![
                col_def("id", SqlType::Int, false),
                col_def("name", SqlType::Text, false),
                col_def("tier", SqlType::Text, true),
            ],
        };
        let mut tables = BTreeMap::new();
        tables.insert(orders.name.clone(), orders);
        tables.insert(customers.name.clone(), customers);
        Catalog { tables }
    }

    fn scan(table: &str, alias: Option<&str>) -> RelationalExpression {
        RelationalExpression::Scan {
            table: TableName::new(table),
            alias: alias.map(TableName::new),
        }
    }

    fn col_ref(table: Option<&str>, column: &str) -> ColumnRef {
        match table {
            Some(tbl) => ColumnRef::qualified(TableName::new(tbl), ColumnName::new(column)),
            None => ColumnRef::unqualified(ColumnName::new(column)),
        }
    }

    fn col_expr(table: Option<&str>, column: &str) -> ScalarExpression {
        ScalarExpression::Column(col_ref(table, column))
    }

    fn bin(op: BinaryOp, left: ScalarExpression, right: ScalarExpression) -> ScalarExpression {
        ScalarExpression::Binary { op, left: Box::new(left), right: Box::new(right) }
    }

    fn un(op: UnaryOp, expr: ScalarExpression) -> ScalarExpression {
        ScalarExpression::Unary { op, expr: Box::new(expr) }
    }

    fn proj(expr: ScalarExpression, alias: &str) -> ProjectionItem {
        ProjectionItem { expr, alias: ColumnName::new(alias) }
    }

    #[test]
    fn valid_full_plan_computes_exact_output_schema_and_nullability() {
        let catalog = sample_catalog();
        let join = RelationalExpression::Join {
            kind: JoinKind::Left,
            left: Box::new(scan("orders", Some("o"))),
            right: Box::new(scan("customers", Some("c"))),
            on: bin(BinaryOp::Eq, col_expr(Some("o"), "customer_id"), col_expr(Some("c"), "id")),
        };
        let filter = RelationalExpression::Filter {
            input: Box::new(join),
            predicate: bin(
                BinaryOp::Gt,
                col_expr(Some("o"), "amount"),
                ScalarExpression::Literal(Literal::Int(0)),
            ),
        };
        let agg = RelationalExpression::Aggregate {
            input: Box::new(filter),
            group_by: vec![col_ref(Some("o"), "customer_id"), col_ref(Some("c"), "name")],
            aggregates: vec![
                AggregateExpression {
                    op: AggOp::Sum(col_ref(Some("o"), "amount")),
                    alias: ColumnName::new("total_amount"),
                },
                AggregateExpression { op: AggOp::CountStar, alias: ColumnName::new("order_count") },
            ],
        };
        let project = RelationalExpression::Project {
            input: Box::new(agg),
            items: vec![
                proj(col_expr(Some("o"), "customer_id"), "customer_id"),
                proj(col_expr(Some("c"), "name"), "customer_name"),
                proj(col_expr(None, "total_amount"), "total_amount"),
                proj(col_expr(None, "order_count"), "order_count"),
            ],
        };
        let plan = RelationalExpression::Distinct { input: Box::new(project) };

        assert_eq!(
            validate_plan(&catalog, &plan),
            Ok(OutputSchema {
                columns: vec![
                    out_col(None, "customer_id", SqlType::Int, false),
                    out_col(None, "customer_name", SqlType::Text, true),
                    out_col(None, "total_amount", SqlType::Int, true),
                    out_col(None, "order_count", SqlType::Int, false),
                ],
            })
        );
    }

    #[test]
    fn left_join_forces_right_columns_nullable_and_inner_join_preserves_nullability() {
        let catalog = sample_catalog();
        let on = bin(
            BinaryOp::Eq,
            col_expr(Some("orders"), "customer_id"),
            col_expr(Some("customers"), "id"),
        );
        let left_join = RelationalExpression::Join {
            kind: JoinKind::Left,
            left: Box::new(scan("orders", None)),
            right: Box::new(scan("customers", None)),
            on: on.clone(),
        };
        let inner_join = RelationalExpression::Join {
            kind: JoinKind::Inner,
            left: Box::new(scan("orders", None)),
            right: Box::new(scan("customers", None)),
            on,
        };

        assert_eq!(
            validate_plan(&catalog, &left_join).map(|s| s.columns[6..].to_vec()),
            Ok(vec![
                out_col(Some("customers"), "id", SqlType::Int, true),
                out_col(Some("customers"), "name", SqlType::Text, true),
                out_col(Some("customers"), "tier", SqlType::Text, true),
            ])
        );
        assert_eq!(
            validate_plan(&catalog, &inner_join).map(|s| s.columns[6..].to_vec()),
            Ok(vec![
                out_col(Some("customers"), "id", SqlType::Int, false),
                out_col(Some("customers"), "name", SqlType::Text, false),
                out_col(Some("customers"), "tier", SqlType::Text, true),
            ])
        );
    }

    #[test]
    fn self_join_requires_distinct_aliases() {
        let catalog = sample_catalog();
        let aliased = RelationalExpression::Join {
            kind: JoinKind::Inner,
            left: Box::new(scan("orders", Some("o1"))),
            right: Box::new(scan("orders", Some("o2"))),
            on: bin(BinaryOp::Eq, col_expr(Some("o1"), "id"), col_expr(Some("o2"), "id")),
        };
        assert_eq!(
            validate_plan(&catalog, &aliased)
                .map(|s| (s.columns[0].qualifier.clone(), s.columns[6].qualifier.clone())),
            Ok((Some(TableName::new("o1")), Some(TableName::new("o2"))))
        );

        let unaliased = RelationalExpression::Join {
            kind: JoinKind::Inner,
            left: Box::new(scan("orders", None)),
            right: Box::new(scan("orders", None)),
            on: ScalarExpression::Literal(Literal::Bool(true)),
        };
        assert_eq!(
            validate_plan(&catalog, &unaliased),
            Err(IrError::DuplicateTableScope(TableName::new("orders")))
        );
    }

    #[test]
    fn ambiguous_unqualified_column_fails_and_qualified_reference_succeeds() {
        let catalog = sample_catalog();
        let join = RelationalExpression::Join {
            kind: JoinKind::Inner,
            left: Box::new(scan("orders", None)),
            right: Box::new(scan("customers", None)),
            on: bin(
                BinaryOp::Eq,
                col_expr(Some("orders"), "customer_id"),
                col_expr(Some("customers"), "id"),
            ),
        };
        let ambiguous = RelationalExpression::Filter {
            input: Box::new(join.clone()),
            predicate: bin(
                BinaryOp::Eq,
                col_expr(None, "id"),
                ScalarExpression::Literal(Literal::Int(1)),
            ),
        };
        assert_eq!(
            validate_plan(&catalog, &ambiguous),
            Err(IrError::AmbiguousColumn(ColumnName::new("id")))
        );

        let qualified = RelationalExpression::Filter {
            input: Box::new(join),
            predicate: bin(
                BinaryOp::Eq,
                col_expr(Some("orders"), "id"),
                ScalarExpression::Literal(Literal::Int(1)),
            ),
        };
        assert!(validate_plan(&catalog, &qualified).is_ok());
    }

    #[test]
    fn aggregate_typing_and_nullability_for_sum_and_count() {
        let catalog = sample_catalog();
        let sum_text = RelationalExpression::Aggregate {
            input: Box::new(scan("orders", None)),
            group_by: vec![],
            aggregates: vec![AggregateExpression {
                op: AggOp::Sum(col_ref(None, "note")),
                alias: ColumnName::new("bad_sum"),
            }],
        };
        assert_eq!(
            validate_plan(&catalog, &sum_text),
            Err(IrError::TypeMismatch {
                expected: SqlType::Int,
                actual: SqlType::Text,
                context: String::from("SUM argument"),
            })
        );

        let valid_agg = RelationalExpression::Aggregate {
            input: Box::new(scan("orders", None)),
            group_by: vec![],
            aggregates: vec![
                AggregateExpression {
                    op: AggOp::Sum(col_ref(None, "amount")),
                    alias: ColumnName::new("sum_amount"),
                },
                AggregateExpression { op: AggOp::CountStar, alias: ColumnName::new("cnt_star") },
                AggregateExpression {
                    op: AggOp::CountColumn(col_ref(None, "note")),
                    alias: ColumnName::new("cnt_note"),
                },
            ],
        };
        assert_eq!(
            validate_plan(&catalog, &valid_agg),
            Ok(OutputSchema {
                columns: vec![
                    out_col(None, "sum_amount", SqlType::Int, true),
                    out_col(None, "cnt_star", SqlType::Int, false),
                    out_col(None, "cnt_note", SqlType::Int, false),
                ],
            })
        );
    }

    #[test]
    fn non_boolean_predicates_fail_and_untyped_null_predicate_succeeds() {
        let catalog = sample_catalog();
        let int_where = RelationalExpression::Filter {
            input: Box::new(scan("orders", None)),
            predicate: ScalarExpression::Literal(Literal::Int(1)),
        };
        assert_eq!(
            validate_plan(&catalog, &int_where),
            Err(IrError::PredicateNotBool { actual: SqlType::Int })
        );

        let text_on = RelationalExpression::Join {
            kind: JoinKind::Inner,
            left: Box::new(scan("orders", None)),
            right: Box::new(scan("customers", None)),
            on: col_expr(Some("customers"), "name"),
        };
        assert_eq!(
            validate_plan(&catalog, &text_on),
            Err(IrError::PredicateNotBool { actual: SqlType::Text })
        );

        let null_where = RelationalExpression::Filter {
            input: Box::new(scan("orders", None)),
            predicate: ScalarExpression::Literal(Literal::Null),
        };
        assert!(validate_plan(&catalog, &null_where).is_ok());

        let null_on = RelationalExpression::Join {
            kind: JoinKind::Left,
            left: Box::new(scan("orders", None)),
            right: Box::new(scan("customers", None)),
            on: ScalarExpression::Literal(Literal::Null),
        };
        assert!(validate_plan(&catalog, &null_on).is_ok());
    }

    #[test]
    fn is_null_and_is_not_null_always_yield_non_nullable_bool() {
        let catalog = sample_catalog();
        let plan = RelationalExpression::Project {
            input: Box::new(scan("orders", None)),
            items: vec![
                proj(un(UnaryOp::IsNull, col_expr(None, "note")), "note_is_null"),
                proj(un(UnaryOp::IsNotNull, col_expr(None, "discount")), "discount_present"),
                proj(un(UnaryOp::IsNull, ScalarExpression::Literal(Literal::Null)), "null_is_null"),
            ],
        };
        assert_eq!(
            validate_plan(&catalog, &plan),
            Ok(OutputSchema {
                columns: vec![
                    out_col(None, "note_is_null", SqlType::Bool, false),
                    out_col(None, "discount_present", SqlType::Bool, false),
                    out_col(None, "null_is_null", SqlType::Bool, false),
                ],
            })
        );
    }

    #[test]
    fn validate_spec_rejects_invalid_bound_and_foreign_key_mismatch() {
        let catalog = sample_catalog();
        let output = OutputSchema { columns: vec![out_col(None, "amount", SqlType::Int, false)] };

        let zero_bound = VerificationSpec {
            catalog: catalog.clone(),
            axioms: vec![],
            laws: vec![],
            max_bound: 0,
        };
        assert_eq!(
            validate_spec(&zero_bound, &output),
            Err(IrError::InvalidBound { max_bound: 0 })
        );

        let fk_mismatch = VerificationSpec {
            catalog,
            axioms: vec![Axiom::ForeignKey {
                child_table: TableName::new("orders"),
                child_column: ColumnName::new("customer_id"),
                parent_table: TableName::new("customers"),
                parent_column: ColumnName::new("name"),
            }],
            laws: vec![],
            max_bound: 3,
        };
        assert_eq!(
            validate_spec(&fk_mismatch, &output),
            Err(IrError::ForeignKeyTypeMismatch { child: SqlType::Int, parent: SqlType::Text })
        );
    }

    #[test]
    fn validate_spec_rejects_preserves_sum_on_text_columns() {
        let catalog = sample_catalog();
        let output = OutputSchema {
            columns: vec![
                out_col(None, "total", SqlType::Int, true),
                out_col(None, "label", SqlType::Text, false),
            ],
        };

        let text_input = VerificationSpec {
            catalog: catalog.clone(),
            axioms: vec![],
            laws: vec![Law::PreservesSum {
                input_table: TableName::new("orders"),
                input_column: ColumnName::new("note"),
                output_column: ColumnName::new("total"),
            }],
            max_bound: 2,
        };
        assert_eq!(
            validate_spec(&text_input, &output),
            Err(IrError::TypeMismatch {
                expected: SqlType::Int,
                actual: SqlType::Text,
                context: String::from("PreservesSum input column"),
            })
        );

        let text_output = VerificationSpec {
            catalog,
            axioms: vec![],
            laws: vec![Law::PreservesSum {
                input_table: TableName::new("orders"),
                input_column: ColumnName::new("amount"),
                output_column: ColumnName::new("label"),
            }],
            max_bound: 2,
        };
        assert_eq!(
            validate_spec(&text_output, &output),
            Err(IrError::TypeMismatch {
                expected: SqlType::Int,
                actual: SqlType::Text,
                context: String::from("PreservesSum output column"),
            })
        );
    }

    #[test]
    fn validate_spec_rejects_empty_unique_missing_and_ambiguous_laws() {
        let catalog = sample_catalog();
        let output = OutputSchema {
            columns: vec![
                out_col(Some("orders"), "id", SqlType::Int, false),
                out_col(Some("customers"), "id", SqlType::Int, false),
            ],
        };

        let empty_unique = VerificationSpec {
            catalog: catalog.clone(),
            axioms: vec![],
            laws: vec![Law::Unique { columns: vec![], nulls_distinct: false }],
            max_bound: 2,
        };
        assert_eq!(validate_spec(&empty_unique, &output), Err(IrError::EmptyUniqueColumns));

        let missing_not_null = VerificationSpec {
            catalog: catalog.clone(),
            axioms: vec![],
            laws: vec![Law::NotNull { column: ColumnName::new("missing") }],
            max_bound: 2,
        };
        assert_eq!(
            validate_spec(&missing_not_null, &output),
            Err(IrError::UnknownColumn(ColumnRef::unqualified(ColumnName::new("missing"))))
        );

        let ambiguous_not_null = VerificationSpec {
            catalog,
            axioms: vec![],
            laws: vec![Law::NotNull { column: ColumnName::new("id") }],
            max_bound: 2,
        };
        assert_eq!(
            validate_spec(&ambiguous_not_null, &output),
            Err(IrError::AmbiguousColumn(ColumnName::new("id")))
        );
    }

    #[test]
    fn validate_spec_accepts_valid_spec_and_empty_catalog() {
        let catalog = sample_catalog();
        let output = OutputSchema {
            columns: vec![
                out_col(None, "customer_id", SqlType::Int, false),
                out_col(None, "total_amount", SqlType::Int, true),
            ],
        };
        let valid = VerificationSpec {
            catalog,
            axioms: vec![
                Axiom::Unique {
                    table: TableName::new("customers"),
                    columns: vec![ColumnName::new("id")],
                    nulls_distinct: false,
                },
                Axiom::NotNull {
                    table: TableName::new("orders"),
                    column: ColumnName::new("amount"),
                },
                Axiom::ForeignKey {
                    child_table: TableName::new("orders"),
                    child_column: ColumnName::new("customer_id"),
                    parent_table: TableName::new("customers"),
                    parent_column: ColumnName::new("id"),
                },
            ],
            laws: vec![
                Law::Unique {
                    columns: vec![ColumnName::new("customer_id")],
                    nulls_distinct: false,
                },
                Law::NotNull { column: ColumnName::new("customer_id") },
                Law::PreservesSum {
                    input_table: TableName::new("orders"),
                    input_column: ColumnName::new("amount"),
                    output_column: ColumnName::new("total_amount"),
                },
            ],
            max_bound: 4,
        };
        assert_eq!(validate_spec(&valid, &output), Ok(()));

        let empty = VerificationSpec {
            catalog: Catalog::default(),
            axioms: vec![],
            laws: vec![],
            max_bound: 1,
        };
        assert_eq!(validate_spec(&empty, &OutputSchema::default()), Ok(()));
    }

    #[test]
    fn project_edge_cases_empty_duplicate_aliases_and_bare_null() {
        let catalog = sample_catalog();
        let empty =
            RelationalExpression::Project { input: Box::new(scan("orders", None)), items: vec![] };
        assert_eq!(validate_plan(&catalog, &empty), Err(IrError::EmptyProjection));

        let dup = RelationalExpression::Project {
            input: Box::new(scan("orders", None)),
            items: vec![proj(col_expr(None, "id"), "x"), proj(col_expr(None, "amount"), "x")],
        };
        assert_eq!(
            validate_plan(&catalog, &dup),
            Err(IrError::DuplicateColumnName(ColumnName::new("x")))
        );

        let bare_null = RelationalExpression::Project {
            input: Box::new(scan("orders", None)),
            items: vec![proj(ScalarExpression::Literal(Literal::Null), "nothing")],
        };
        assert_eq!(
            validate_plan(&catalog, &bare_null),
            Ok(OutputSchema { columns: vec![out_col(None, "nothing", SqlType::Text, true)] })
        );
    }

    #[test]
    fn aggregate_rejects_empty_and_duplicate_output_names() {
        let catalog = sample_catalog();
        let empty = RelationalExpression::Aggregate {
            input: Box::new(scan("orders", None)),
            group_by: vec![],
            aggregates: vec![],
        };
        assert_eq!(validate_plan(&catalog, &empty), Err(IrError::EmptyAggregate));

        let dup = RelationalExpression::Aggregate {
            input: Box::new(scan("orders", None)),
            group_by: vec![col_ref(None, "customer_id")],
            aggregates: vec![AggregateExpression {
                op: AggOp::CountStar,
                alias: ColumnName::new("customer_id"),
            }],
        };
        assert_eq!(
            validate_plan(&catalog, &dup),
            Err(IrError::DuplicateColumnName(ColumnName::new("customer_id")))
        );
    }

    #[test]
    fn null_comparisons_arithmetic_and_unary_ops_propagate_nullability() {
        let catalog = sample_catalog();
        let plan = RelationalExpression::Project {
            input: Box::new(scan("orders", None)),
            items: vec![
                proj(
                    bin(
                        BinaryOp::Eq,
                        col_expr(None, "amount"),
                        ScalarExpression::Literal(Literal::Null),
                    ),
                    "eq_null",
                ),
                proj(
                    bin(
                        BinaryOp::Add,
                        col_expr(None, "amount"),
                        ScalarExpression::Literal(Literal::Null),
                    ),
                    "add_null",
                ),
                proj(
                    bin(BinaryOp::Sub, col_expr(None, "amount"), col_expr(None, "discount")),
                    "sub_nullable",
                ),
                proj(
                    bin(
                        BinaryOp::Add,
                        col_expr(None, "amount"),
                        ScalarExpression::Literal(Literal::Int(1)),
                    ),
                    "add_non_null",
                ),
                proj(un(UnaryOp::Neg, col_expr(None, "discount")), "neg_nullable"),
                proj(un(UnaryOp::Not, col_expr(None, "active")), "not_nullable"),
            ],
        };
        assert_eq!(
            validate_plan(&catalog, &plan),
            Ok(OutputSchema {
                columns: vec![
                    out_col(None, "eq_null", SqlType::Bool, true),
                    out_col(None, "add_null", SqlType::Int, true),
                    out_col(None, "sub_nullable", SqlType::Int, true),
                    out_col(None, "add_non_null", SqlType::Int, false),
                    out_col(None, "neg_nullable", SqlType::Int, true),
                    out_col(None, "not_nullable", SqlType::Bool, true),
                ],
            })
        );
    }

    #[test]
    fn duplicate_columns_in_catalog_table_and_unknown_table_rejected() {
        let bad_table = TableSchema {
            name: TableName::new("dup_tbl"),
            columns: vec![col_def("id", SqlType::Int, false), col_def("id", SqlType::Text, true)],
        };
        let mut tables = BTreeMap::new();
        tables.insert(bad_table.name.clone(), bad_table);
        let catalog = Catalog { tables };

        assert_eq!(
            validate_plan(&catalog, &scan("dup_tbl", None)),
            Err(IrError::DuplicateColumnName(ColumnName::new("id")))
        );
        assert_eq!(
            validate_plan(&catalog, &scan("missing", None)),
            Err(IrError::UnknownTable(TableName::new("missing")))
        );

        let spec = VerificationSpec { catalog, axioms: vec![], laws: vec![], max_bound: 2 };
        assert_eq!(
            validate_spec(&spec, &OutputSchema::default()),
            Err(IrError::DuplicateColumnName(ColumnName::new("id")))
        );
    }

    #[test]
    fn equality_type_mismatch_and_duplicate_axiom_unique_columns_rejected() {
        let catalog = sample_catalog();
        let bad_eq = RelationalExpression::Filter {
            input: Box::new(scan("orders", None)),
            predicate: bin(BinaryOp::Eq, col_expr(None, "amount"), col_expr(None, "note")),
        };
        assert_eq!(
            validate_plan(&catalog, &bad_eq),
            Err(IrError::TypeMismatch {
                expected: SqlType::Int,
                actual: SqlType::Text,
                context: String::from("equality comparison"),
            })
        );

        let dup_axiom = VerificationSpec {
            catalog,
            axioms: vec![Axiom::Unique {
                table: TableName::new("orders"),
                columns: vec![ColumnName::new("id"), ColumnName::new("id")],
                nulls_distinct: false,
            }],
            laws: vec![],
            max_bound: 2,
        };
        assert_eq!(
            validate_spec(&dup_axiom, &OutputSchema::default()),
            Err(IrError::DuplicateColumnName(ColumnName::new("id")))
        );
    }
}
