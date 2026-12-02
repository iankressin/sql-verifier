use std::collections::BTreeSet;

use ir::{
    AggOp, AggregateExpression, Catalog, ColumnName, ColumnRef, IrError, Literal, OutputColumn,
    OutputSchema, ProjectionItem, RelationalExpression, ScalarExpression, TableName, UnaryOp,
    validate_plan,
};
use sqlparser::ast::{
    Expr, Function, FunctionArg, FunctionArgExpr, FunctionArgumentList, FunctionArguments,
    ObjectNamePart, SelectItem, SelectItemQualifiedWildcardKind, Spanned,
};

use crate::error::FrontendError;
use crate::span::TextSpan;

use super::expr::{is_min_i64_negation, lower_binary_op, lower_literal, lower_unary_op};
use super::{
    bare_column_alias, lower_compound_column_ref, normalize_ident, single_ident_from_object_name,
    sql_span, unsupported,
};

#[derive(Debug)]
pub(super) struct AggregateInput<'a> {
    pub(super) sql: &'a str,
    pub(super) catalog: &'a Catalog,
    pub(super) pre_agg_plan: RelationalExpression,
    pub(super) group_by: &'a [Expr],
    pub(super) projection: &'a [SelectItem],
    pub(super) select_span: Option<TextSpan>,
}

#[derive(Debug)]
struct GroupedColumns {
    columns: BTreeSet<(Option<TableName>, ColumnName)>,
    output_names: BTreeSet<ColumnName>,
}

#[derive(Debug)]
struct AggregateContext<'a> {
    sql: &'a str,
    pre_agg_schema: &'a OutputSchema,
    grouped_columns: BTreeSet<(Option<TableName>, ColumnName)>,
}

#[derive(Debug)]
struct AggregateState {
    aggregates: Vec<AggregateExpression>,
    used_output_names: BTreeSet<ColumnName>,
    next_synthetic_id: usize,
}

impl AggregateState {
    fn allocate_synthetic_name(&mut self) -> ColumnName {
        loop {
            let id = self.next_synthetic_id;
            self.next_synthetic_id += 1;
            let candidate = ColumnName::new(format!("__agg_{id}"));
            if self.used_output_names.insert(candidate.clone()) {
                return candidate;
            }
        }
    }
}

#[must_use]
pub(super) fn projection_has_aggregate(projection: &[SelectItem]) -> bool {
    projection.iter().any(|item| match item {
        SelectItem::UnnamedExpr(expr)
        | SelectItem::ExprWithAlias { expr, .. }
        | SelectItem::ExprWithAliases { expr, .. } => expr_contains_aggregate(expr),
        SelectItem::Wildcard(_) => false,
        SelectItem::QualifiedWildcard(kind, _) => match kind {
            SelectItemQualifiedWildcardKind::ObjectName(_) => false,
            SelectItemQualifiedWildcardKind::Expr(expr) => expr_contains_aggregate(expr),
        },
    })
}

#[must_use]
fn is_aggregate_function(func: &Function) -> bool {
    if func.over.is_some() {
        return false;
    }
    let [ObjectNamePart::Identifier(ident)] = func.name.0.as_slice() else {
        return false;
    };
    matches!(normalize_ident(ident).as_str(), "count" | "sum")
}

#[must_use]
fn expr_contains_aggregate(expr: &Expr) -> bool {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "sqlparser AST whitelist; reject all unsupported variants"
    )]
    match expr {
        Expr::Function(func) => is_aggregate_function(func),
        Expr::Nested(inner)
        | Expr::UnaryOp { expr: inner, .. }
        | Expr::IsNull(inner)
        | Expr::IsNotNull(inner) => expr_contains_aggregate(inner),
        Expr::BinaryOp { left, right, .. } => {
            expr_contains_aggregate(left) || expr_contains_aggregate(right)
        }
        _ => false,
    }
}

pub(super) fn lower_aggregate_and_projection(
    input: AggregateInput<'_>,
) -> Result<RelationalExpression, FrontendError> {
    let group_by_refs = lower_group_by_exprs(input.sql, input.group_by)?;
    let pre_agg_schema = validate_plan(input.catalog, &input.pre_agg_plan)
        .map_err(|source| FrontendError::SpannedIr { source, span: input.select_span })?;
    let grouped = resolve_group_by_columns(&pre_agg_schema, &group_by_refs)?;

    let ctx = AggregateContext {
        sql: input.sql,
        pre_agg_schema: &pre_agg_schema,
        grouped_columns: grouped.columns,
    };
    let mut state = AggregateState {
        aggregates: Vec::new(),
        used_output_names: grouped.output_names,
        next_synthetic_id: 0,
    };

    let mut items = Vec::with_capacity(input.projection.len());
    for item in input.projection {
        items.push(lower_aggregate_select_item(&ctx, item, &mut state)?);
    }

    let group_by = group_by_refs.into_iter().map(|(col_ref, _)| col_ref).collect();
    let aggregate = RelationalExpression::Aggregate {
        input: Box::new(input.pre_agg_plan),
        group_by,
        aggregates: state.aggregates,
    };
    Ok(RelationalExpression::Project { input: Box::new(aggregate), items })
}

fn lower_group_by_exprs(
    sql: &str,
    group_by: &[Expr],
) -> Result<Vec<(ColumnRef, Option<TextSpan>)>, FrontendError> {
    let mut refs = Vec::with_capacity(group_by.len());
    for expr in group_by {
        let span = sql_span(sql, expr.span());
        #[expect(
            clippy::wildcard_enum_match_arm,
            reason = "sqlparser AST whitelist; reject all unsupported variants"
        )]
        let col_ref = match expr {
            Expr::Identifier(ident) => {
                ColumnRef::unqualified(ColumnName::new(normalize_ident(ident)))
            }
            Expr::CompoundIdentifier(idents) => {
                lower_compound_column_ref(sql, idents, expr.span())?
            }
            _ => {
                return Err(unsupported(
                    "GROUP BY expression (only column references are supported)",
                    span,
                ));
            }
        };
        refs.push((col_ref, span));
    }
    Ok(refs)
}

fn resolve_group_by_columns(
    pre_agg_schema: &OutputSchema,
    group_by: &[(ColumnRef, Option<TextSpan>)],
) -> Result<GroupedColumns, FrontendError> {
    let mut columns = BTreeSet::new();
    let mut output_names = BTreeSet::new();
    for (col_ref, span) in group_by {
        let resolved = resolve_schema_column(pre_agg_schema, col_ref, *span)?;
        if !output_names.insert(resolved.name.clone()) {
            return Err(FrontendError::SpannedIr {
                source: IrError::DuplicateColumnName(resolved.name.clone()),
                span: *span,
            });
        }
        columns.insert((resolved.qualifier.clone(), resolved.name.clone()));
    }
    Ok(GroupedColumns { columns, output_names })
}

fn resolve_schema_column<'a>(
    schema: &'a OutputSchema,
    col_ref: &ColumnRef,
    span: Option<TextSpan>,
) -> Result<&'a OutputColumn, FrontendError> {
    let mut matches = schema.columns.iter().filter(|col| match &col_ref.table {
        Some(table) => col.qualifier.as_ref() == Some(table) && col.name == col_ref.column,
        None => col.name == col_ref.column,
    });
    let Some(first) = matches.next() else {
        return Err(FrontendError::SpannedIr {
            source: IrError::UnknownColumn(col_ref.clone()),
            span,
        });
    };
    if matches.next().is_some() {
        return Err(FrontendError::SpannedIr {
            source: IrError::AmbiguousColumn(col_ref.column.clone()),
            span,
        });
    }
    Ok(first)
}

fn lower_aggregate_select_item(
    ctx: &AggregateContext<'_>,
    item: &SelectItem,
    state: &mut AggregateState,
) -> Result<ProjectionItem, FrontendError> {
    match item {
        SelectItem::UnnamedExpr(expr) => {
            let lowered = lower_agg_expr(ctx, expr, state)?;
            let Some(alias) = bare_column_alias(expr) else {
                return Err(FrontendError::MissingAlias {
                    expr: expr.to_string(),
                    span: sql_span(ctx.sql, expr.span()),
                });
            };
            Ok(ProjectionItem { expr: lowered, alias })
        }
        SelectItem::ExprWithAlias { expr, alias } => {
            let out_alias = ColumnName::new(normalize_ident(alias));
            if let Expr::Function(func) = expr {
                return lower_bare_aliased_aggregate(ctx.sql, func, out_alias, state);
            }
            let lowered = lower_agg_expr(ctx, expr, state)?;
            Ok(ProjectionItem { expr: lowered, alias: out_alias })
        }
        SelectItem::ExprWithAliases { .. } => {
            Err(unsupported("multi-alias projection", sql_span(ctx.sql, item.span())))
        }
        SelectItem::Wildcard(_) | SelectItem::QualifiedWildcard(_, _) => {
            Err(unsupported("wildcard in aggregate query", sql_span(ctx.sql, item.span())))
        }
    }
}

fn lower_bare_aliased_aggregate(
    sql: &str,
    func: &Function,
    out_alias: ColumnName,
    state: &mut AggregateState,
) -> Result<ProjectionItem, FrontendError> {
    let op = lower_agg_function(sql, func)?;
    let agg_alias = if state.used_output_names.insert(out_alias.clone()) {
        out_alias.clone()
    } else {
        state.allocate_synthetic_name()
    };
    state.aggregates.push(AggregateExpression { op, alias: agg_alias.clone() });
    Ok(ProjectionItem {
        expr: ScalarExpression::Column(ColumnRef::unqualified(agg_alias)),
        alias: out_alias,
    })
}

fn lower_agg_expr(
    ctx: &AggregateContext<'_>,
    expr: &Expr,
    state: &mut AggregateState,
) -> Result<ScalarExpression, FrontendError> {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "sqlparser AST whitelist; reject all unsupported variants"
    )]
    match expr {
        Expr::Identifier(ident) => lower_grouped_column(
            ctx,
            ColumnRef::unqualified(ColumnName::new(normalize_ident(ident))),
            sql_span(ctx.sql, ident.span),
        ),
        Expr::CompoundIdentifier(idents) => {
            let col_ref = lower_compound_column_ref(ctx.sql, idents, expr.span())?;
            lower_grouped_column(ctx, col_ref, sql_span(ctx.sql, expr.span()))
        }
        Expr::Value(value) => Ok(ScalarExpression::Literal(lower_literal(ctx.sql, value)?)),
        Expr::Nested(inner) => lower_agg_expr(ctx, inner, state),
        Expr::IsNull(inner) => Ok(ScalarExpression::Unary {
            op: UnaryOp::IsNull,
            expr: Box::new(lower_agg_expr(ctx, inner, state)?),
        }),
        Expr::IsNotNull(inner) => Ok(ScalarExpression::Unary {
            op: UnaryOp::IsNotNull,
            expr: Box::new(lower_agg_expr(ctx, inner, state)?),
        }),
        Expr::UnaryOp { op, expr: inner } => {
            if is_min_i64_negation(*op, inner) {
                return Ok(ScalarExpression::Literal(Literal::Int(i64::MIN)));
            }
            let unary_op = lower_unary_op(ctx.sql, *op, expr.span())?;
            let lowered = Box::new(lower_agg_expr(ctx, inner, state)?);
            Ok(ScalarExpression::Unary { op: unary_op, expr: lowered })
        }
        Expr::BinaryOp { left, op, right } => {
            let binary_op = lower_binary_op(ctx.sql, op, expr.span())?;
            let left = Box::new(lower_agg_expr(ctx, left, state)?);
            let right = Box::new(lower_agg_expr(ctx, right, state)?);
            Ok(ScalarExpression::Binary { op: binary_op, left, right })
        }
        Expr::Function(func) => {
            let op = lower_agg_function(ctx.sql, func)?;
            let alias = state.allocate_synthetic_name();
            state.aggregates.push(AggregateExpression { op, alias: alias.clone() });
            Ok(ScalarExpression::Column(ColumnRef::unqualified(alias)))
        }
        _ => Err(unsupported("unsupported expression", sql_span(ctx.sql, expr.span()))),
    }
}

fn lower_grouped_column(
    ctx: &AggregateContext<'_>,
    col_ref: ColumnRef,
    span: Option<TextSpan>,
) -> Result<ScalarExpression, FrontendError> {
    let resolved = resolve_schema_column(ctx.pre_agg_schema, &col_ref, span)?;
    if !ctx.grouped_columns.contains(&(resolved.qualifier.clone(), resolved.name.clone())) {
        return Err(unsupported(
            format!("ungrouped column `{}` in aggregate query", col_ref.column),
            span,
        ));
    }
    Ok(ScalarExpression::Column(col_ref))
}

fn lower_agg_function(sql: &str, func: &Function) -> Result<AggOp, FrontendError> {
    let func_span = sql_span(sql, func.span());
    reject_function_modifiers(func, func_span)?;
    let name_ident = single_ident_from_object_name(sql, &func.name, "qualified function name")?;
    let fn_name = normalize_ident(name_ident);
    match fn_name.as_str() {
        "count" => {
            let (arg_expr, arg_span) = extract_single_agg_arg(sql, &func.args, func_span)?;
            lower_count_arg(sql, arg_expr, arg_span)
        }
        "sum" => {
            let (arg_expr, arg_span) = extract_single_agg_arg(sql, &func.args, func_span)?;
            lower_sum_arg(sql, arg_expr, arg_span)
        }
        _ => Err(unsupported(
            format!("function `{}` (only COUNT and SUM are supported)", func.name),
            func_span,
        )),
    }
}

fn reject_function_modifiers(
    func: &Function,
    func_span: Option<TextSpan>,
) -> Result<(), FrontendError> {
    let Function {
        name: _,
        uses_odbc_syntax,
        parameters,
        args: _,
        within_group,
        filter,
        null_treatment,
        over,
    } = func;
    let has_parameters = match parameters {
        FunctionArguments::None => false,
        FunctionArguments::Subquery(_) | FunctionArguments::List(_) => true,
    };
    let modifiers = [
        (*uses_odbc_syntax, "ODBC function syntax"),
        (over.is_some(), "window function (OVER)"),
        (filter.is_some(), "aggregate FILTER clause"),
        (!within_group.is_empty(), "WITHIN GROUP clause"),
        (null_treatment.is_some(), "IGNORE/RESPECT NULLS clause"),
        (has_parameters, "parametric function"),
    ];
    for (present, construct) in modifiers {
        if present {
            return Err(unsupported(construct, func_span));
        }
    }
    Ok(())
}

fn extract_single_agg_arg<'a>(
    sql: &str,
    args: &'a FunctionArguments,
    func_span: Option<TextSpan>,
) -> Result<(&'a FunctionArgExpr, Option<TextSpan>), FrontendError> {
    let arg_list = match args {
        FunctionArguments::List(list) => list,
        FunctionArguments::None => {
            return Err(unsupported("aggregate without arguments", func_span));
        }
        FunctionArguments::Subquery(subquery) => {
            return Err(unsupported(
                "subquery in aggregate argument",
                sql_span(sql, subquery.span()).or(func_span),
            ));
        }
    };
    let FunctionArgumentList { duplicate_treatment, args: arg_items, clauses } = arg_list;
    if duplicate_treatment.is_some() {
        return Err(unsupported("aggregate DISTINCT/ALL modifier", func_span));
    }
    if !clauses.is_empty() {
        return Err(unsupported("clause inside aggregate argument list", func_span));
    }
    let [only_arg] = arg_items.as_slice() else {
        return Err(unsupported("aggregate requires exactly one argument", func_span));
    };
    let arg_span = sql_span(sql, only_arg.span()).or(func_span);
    match only_arg {
        FunctionArg::Unnamed(arg_expr) => Ok((arg_expr, arg_span)),
        FunctionArg::Named { .. } | FunctionArg::ExprNamed { .. } => {
            Err(unsupported("named aggregate argument", arg_span))
        }
    }
}

fn lower_count_arg(
    sql: &str,
    arg_expr: &FunctionArgExpr,
    arg_span: Option<TextSpan>,
) -> Result<AggOp, FrontendError> {
    match arg_expr {
        FunctionArgExpr::Wildcard => Ok(AggOp::CountStar),
        FunctionArgExpr::Expr(inner) => {
            let col_ref = extract_agg_column_arg(sql, inner, "COUNT")?;
            Ok(AggOp::CountColumn(col_ref))
        }
        FunctionArgExpr::QualifiedWildcard(_) => {
            Err(unsupported("qualified wildcard in COUNT", arg_span))
        }
        FunctionArgExpr::WildcardWithOptions(_) => {
            Err(unsupported("wildcard modifier in COUNT", arg_span))
        }
    }
}

fn lower_sum_arg(
    sql: &str,
    arg_expr: &FunctionArgExpr,
    arg_span: Option<TextSpan>,
) -> Result<AggOp, FrontendError> {
    match arg_expr {
        FunctionArgExpr::Expr(inner) => {
            let col_ref = extract_agg_column_arg(sql, inner, "SUM")?;
            Ok(AggOp::Sum(col_ref))
        }
        FunctionArgExpr::Wildcard
        | FunctionArgExpr::QualifiedWildcard(_)
        | FunctionArgExpr::WildcardWithOptions(_) => Err(unsupported("wildcard in SUM", arg_span)),
    }
}

fn extract_agg_column_arg(
    sql: &str,
    expr: &Expr,
    fn_name: &str,
) -> Result<ColumnRef, FrontendError> {
    let span = sql_span(sql, expr.span());
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "sqlparser AST whitelist; reject all unsupported variants"
    )]
    match expr {
        Expr::Identifier(ident) => {
            Ok(ColumnRef::unqualified(ColumnName::new(normalize_ident(ident))))
        }
        Expr::CompoundIdentifier(idents) => lower_compound_column_ref(sql, idents, expr.span()),
        Expr::Function(_) => Err(unsupported(format!("nested aggregate inside {fn_name}"), span)),
        _ => Err(unsupported(format!("non-column argument to {fn_name}"), span)),
    }
}
