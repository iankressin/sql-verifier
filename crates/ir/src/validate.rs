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
enum ExpressionType {
    Typed(SqlType),
    UntypedNull,
}

impl ExpressionType {
    fn as_sql_type(self) -> Option<SqlType> {
        match self {
            Self::Typed(ty) => Some(ty),
            Self::UntypedNull => None,
        }
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
struct TypedExpression {
    ty: ExpressionType,
    nullable: bool,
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
            let input_schema = validate_plan(catalog, input)?;
            validate_project(&input_schema, items)
        }
        RelationalExpression::Join { kind, left, right, on } => {
            let left_schema = validate_plan(catalog, left)?;
            let right_schema = validate_plan(catalog, right)?;
            validate_join(*kind, left_schema, right_schema, on)
        }
        RelationalExpression::Aggregate { input, group_by, aggregates } => {
            let input_schema = validate_plan(catalog, input)?;
            validate_aggregate(&input_schema, group_by, aggregates)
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
    let qualifier = alias.cloned().unwrap_or_else(|| table.clone());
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
    left_schema: OutputSchema,
    right_schema: OutputSchema,
    on: &ScalarExpression,
) -> Result<OutputSchema, IrError> {
    let left_qualifiers: BTreeSet<&TableName> =
        left_schema.columns.iter().filter_map(|col| col.qualifier.as_ref()).collect();
    for col in &right_schema.columns {
        if let Some(qualifier) = &col.qualifier
            && left_qualifiers.contains(qualifier)
        {
            return Err(IrError::DuplicateTableScope(qualifier.clone()));
        }
    }
    // LEFT JOIN emits NULL-padded right columns when no right row satisfies the ON predicate.
    let right_always_nullable = match kind {
        JoinKind::Inner => false,
        JoinKind::Left => true,
    };
    let mut columns = left_schema.columns;
    for mut col in right_schema.columns {
        if right_always_nullable {
            col.nullable = true;
        }
        columns.push(col);
    }
    let combined = OutputSchema { columns };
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
    let mut columns = Vec::with_capacity(items.len());
    for item in items {
        if !seen_aliases.insert(&item.alias) {
            return Err(IrError::DuplicateColumnName(item.alias.clone()));
        }
        let typed = typecheck_expression(input, &item.expr)?;
        let ty = match typed.ty {
            ExpressionType::Typed(sql_type) => sql_type,
            // Bare untyped NULL in a projection defaults to nullable TEXT.
            ExpressionType::UntypedNull => SqlType::Text,
        };
        columns.push(OutputColumn {
            qualifier: None,
            name: item.alias.clone(),
            ty,
            nullable: typed.nullable,
        });
    }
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
    let mut seen_names = BTreeSet::new();
    let mut columns = Vec::with_capacity(group_by.len() + aggregates.len());
    for col_ref in group_by {
        let resolved = resolve_column(input, col_ref)?;
        if !seen_names.insert(resolved.name.clone()) {
            return Err(IrError::DuplicateColumnName(resolved.name.clone()));
        }
        columns.push(resolved.clone());
    }
    for agg in aggregates {
        let (ty, nullable) = validate_agg_op(input, &agg.op)?;
        if !seen_names.insert(agg.alias.clone()) {
            return Err(IrError::DuplicateColumnName(agg.alias.clone()));
        }
        columns.push(OutputColumn { qualifier: None, name: agg.alias.clone(), ty, nullable });
    }
    Ok(OutputSchema { columns })
}

fn validate_agg_op(input: &OutputSchema, op: &AggOp) -> Result<(SqlType, bool), IrError> {
    match op {
        AggOp::CountStar => Ok((SqlType::Int, false)),
        AggOp::CountColumn(col_ref) => {
            resolve_column(input, col_ref)?;
            Ok((SqlType::Int, false))
        }
        AggOp::Sum(col_ref) => {
            let col = resolve_column(input, col_ref)?;
            if col.ty != SqlType::Int {
                return Err(IrError::TypeMismatch {
                    expected: SqlType::Int,
                    actual: col.ty,
                    context: String::from("SUM argument"),
                });
            }
            // SQL SUM over zero non-NULL rows returns NULL, whereas COUNT returns 0.
            Ok((SqlType::Int, true))
        }
    }
}

fn validate_predicate(schema: &OutputSchema, expr: &ScalarExpression) -> Result<(), IrError> {
    let typed = typecheck_expression(schema, expr)?;
    match typed.ty {
        ExpressionType::Typed(SqlType::Bool) | ExpressionType::UntypedNull => Ok(()),
        ExpressionType::Typed(actual @ (SqlType::Int | SqlType::Text)) => {
            Err(IrError::PredicateNotBool { actual })
        }
    }
}

fn typecheck_expression(
    schema: &OutputSchema,
    expr: &ScalarExpression,
) -> Result<TypedExpression, IrError> {
    match expr {
        ScalarExpression::Column(col_ref) => {
            let col = resolve_column(schema, col_ref)?;
            Ok(TypedExpression { ty: ExpressionType::Typed(col.ty), nullable: col.nullable })
        }
        ScalarExpression::Literal(lit) => Ok(typecheck_literal(lit)),
        ScalarExpression::Unary { op, expr } => {
            let inner = typecheck_expression(schema, expr)?;
            typecheck_unary(*op, inner)
        }
        ScalarExpression::Binary { op, left, right } => {
            let left_typed = typecheck_expression(schema, left)?;
            let right_typed = typecheck_expression(schema, right)?;
            typecheck_binary(*op, left_typed, right_typed)
        }
    }
}

fn typecheck_literal(lit: &Literal) -> TypedExpression {
    match lit {
        Literal::Null => TypedExpression { ty: ExpressionType::UntypedNull, nullable: true },
        Literal::Int(_) => {
            TypedExpression { ty: ExpressionType::Typed(SqlType::Int), nullable: false }
        }
        Literal::Bool(_) => {
            TypedExpression { ty: ExpressionType::Typed(SqlType::Bool), nullable: false }
        }
        Literal::Text(_) => {
            TypedExpression { ty: ExpressionType::Typed(SqlType::Text), nullable: false }
        }
    }
}

fn typecheck_unary(op: UnaryOp, inner: TypedExpression) -> Result<TypedExpression, IrError> {
    match op {
        UnaryOp::Not => {
            expect_type(inner.ty, SqlType::Bool, "NOT operand")?;
            Ok(TypedExpression {
                ty: ExpressionType::Typed(SqlType::Bool),
                nullable: inner.nullable,
            })
        }
        UnaryOp::Neg => {
            expect_type(inner.ty, SqlType::Int, "unary negation operand")?;
            Ok(TypedExpression {
                ty: ExpressionType::Typed(SqlType::Int),
                nullable: inner.nullable,
            })
        }
        UnaryOp::IsNull | UnaryOp::IsNotNull => {
            // SQL IS NULL and IS NOT NULL always evaluate to TRUE or FALSE, never NULL.
            Ok(TypedExpression { ty: ExpressionType::Typed(SqlType::Bool), nullable: false })
        }
    }
}

fn typecheck_binary(
    op: BinaryOp,
    left: TypedExpression,
    right: TypedExpression,
) -> Result<TypedExpression, IrError> {
    let nullable = left.nullable || right.nullable;
    match op {
        BinaryOp::Eq | BinaryOp::Neq => validate_equality(left, right),
        BinaryOp::Lt | BinaryOp::Lte | BinaryOp::Gt | BinaryOp::Gte => {
            expect_type(left.ty, SqlType::Int, "ordering comparison")?;
            expect_type(right.ty, SqlType::Int, "ordering comparison")?;
            Ok(TypedExpression { ty: ExpressionType::Typed(SqlType::Bool), nullable })
        }
        BinaryOp::Add | BinaryOp::Sub => {
            expect_type(left.ty, SqlType::Int, "arithmetic operand")?;
            expect_type(right.ty, SqlType::Int, "arithmetic operand")?;
            Ok(TypedExpression { ty: ExpressionType::Typed(SqlType::Int), nullable })
        }
        BinaryOp::And | BinaryOp::Or => {
            expect_type(left.ty, SqlType::Bool, "logical operand")?;
            expect_type(right.ty, SqlType::Bool, "logical operand")?;
            Ok(TypedExpression { ty: ExpressionType::Typed(SqlType::Bool), nullable })
        }
    }
}

fn validate_equality(
    left: TypedExpression,
    right: TypedExpression,
) -> Result<TypedExpression, IrError> {
    if let (Some(left_ty), Some(right_ty)) = (left.ty.as_sql_type(), right.ty.as_sql_type())
        && left_ty != right_ty
    {
        return Err(IrError::TypeMismatch {
            expected: left_ty,
            actual: right_ty,
            context: String::from("equality comparison"),
        });
    }
    // SQL 3-valued logic: comparing with NULL yields UNKNOWN (nullable BOOL).
    Ok(TypedExpression {
        ty: ExpressionType::Typed(SqlType::Bool),
        nullable: left.nullable || right.nullable,
    })
}

fn expect_type(actual: ExpressionType, expected: SqlType, context: &str) -> Result<(), IrError> {
    if let Some(ty) = actual.as_sql_type()
        && ty != expected
    {
        return Err(IrError::TypeMismatch { expected, actual: ty, context: context.to_owned() });
    }
    Ok(())
}

fn resolve_column<'a>(
    schema: &'a OutputSchema,
    col_ref: &ColumnRef,
) -> Result<&'a OutputColumn, IrError> {
    let mut matches = schema.columns.iter().filter(|col| match &col_ref.table {
        Some(table) => col.qualifier.as_ref() == Some(table) && col.name == col_ref.column,
        None => col.name == col_ref.column,
    });
    let Some(first) = matches.next() else {
        return Err(IrError::UnknownColumn(col_ref.clone()));
    };
    if matches.next().is_some() {
        return Err(IrError::AmbiguousColumn(col_ref.column.clone()));
    }
    Ok(first)
}

fn validate_table_columns(table: &TableSchema) -> Result<(), IrError> {
    let mut seen = BTreeSet::new();
    for col in &table.columns {
        if !seen.insert(&col.name) {
            return Err(IrError::DuplicateColumnName(col.name.clone()));
        }
    }
    Ok(())
}

fn validate_unique_column_list(columns: &[ColumnName]) -> Result<(), IrError> {
    if columns.is_empty() {
        return Err(IrError::EmptyUniqueColumns);
    }
    let mut seen = BTreeSet::new();
    for col in columns {
        if !seen.insert(col) {
            return Err(IrError::DuplicateColumnName(col.clone()));
        }
    }
    Ok(())
}

fn lookup_table<'a>(catalog: &'a Catalog, table: &TableName) -> Result<&'a TableSchema, IrError> {
    catalog.table(table).ok_or_else(|| IrError::UnknownTable(table.clone()))
}

fn lookup_table_column<'a>(
    table_schema: &'a TableSchema,
    table: &TableName,
    column: &ColumnName,
) -> Result<&'a ColumnDef, IrError> {
    table_schema
        .column(column)
        .ok_or_else(|| IrError::UnknownColumn(ColumnRef::qualified(table.clone(), column.clone())))
}

fn validate_axiom(catalog: &Catalog, axiom: &Axiom) -> Result<(), IrError> {
    match axiom {
        Axiom::Unique { table, columns, nulls_distinct: _ } => {
            let table_schema = lookup_table(catalog, table)?;
            validate_unique_column_list(columns)?;
            for column in columns {
                lookup_table_column(table_schema, table, column)?;
            }
            Ok(())
        }
        Axiom::NotNull { table, column } => {
            let table_schema = lookup_table(catalog, table)?;
            lookup_table_column(table_schema, table, column)?;
            Ok(())
        }
        Axiom::ForeignKey { child_table, child_column, parent_table, parent_column } => {
            let child_schema = lookup_table(catalog, child_table)?;
            let child_col = lookup_table_column(child_schema, child_table, child_column)?;
            let parent_schema = lookup_table(catalog, parent_table)?;
            let parent_col = lookup_table_column(parent_schema, parent_table, parent_column)?;
            if child_col.ty != parent_col.ty {
                return Err(IrError::ForeignKeyTypeMismatch {
                    child: child_col.ty,
                    parent: parent_col.ty,
                });
            }
            Ok(())
        }
    }
}

fn validate_law(catalog: &Catalog, output: &OutputSchema, law: &Law) -> Result<(), IrError> {
    match law {
        Law::Unique { columns, nulls_distinct: _ } => {
            validate_unique_column_list(columns)?;
            for column in columns {
                resolve_column(output, &ColumnRef::unqualified(column.clone()))?;
            }
            Ok(())
        }
        Law::NotNull { column } => {
            resolve_column(output, &ColumnRef::unqualified(column.clone()))?;
            Ok(())
        }
        Law::PreservesSum { input_table, input_column, output_column } => {
            let table_schema = lookup_table(catalog, input_table)?;
            let input_col = lookup_table_column(table_schema, input_table, input_column)?;
            if input_col.ty != SqlType::Int {
                return Err(IrError::TypeMismatch {
                    expected: SqlType::Int,
                    actual: input_col.ty,
                    context: String::from("PreservesSum input column"),
                });
            }
            let out_col = resolve_column(output, &ColumnRef::unqualified(output_column.clone()))?;
            if out_col.ty != SqlType::Int {
                return Err(IrError::TypeMismatch {
                    expected: SqlType::Int,
                    actual: out_col.ty,
                    context: String::from("PreservesSum output column"),
                });
            }
            Ok(())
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
