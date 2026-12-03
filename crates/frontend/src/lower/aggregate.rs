use std::collections::BTreeSet;

use ir::{
    AggOp, AggregateExpression, Catalog, ColumnName, ColumnRef, IrError, OutputColumn,
    OutputSchema, RelationalExpression, ScalarExpression, TableName, validate_plan,
};
use sqlparser::ast::{
    Expr, Function, FunctionArg, FunctionArgExpr, FunctionArgumentList, FunctionArguments,
    ObjectNamePart, SelectItem, SelectItemQualifiedWildcardKind, Spanned,
};

use crate::error::FrontendError;
use crate::span::TextSpan;

use super::expr::{ExprScope, column_ref};
use super::{
    normalize_ident, reject_first_present, single_ident_from_object_name, sql_span, unspanned,
    unsupported,
};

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

fn is_aggregate_function(func: &Function) -> bool {
    let [ObjectNamePart::Identifier(ident)] = func.name.0.as_slice() else {
        return false;
    };
    func.over.is_none() && matches!(normalize_ident(ident).as_str(), "count" | "sum")
}

/// Expression scope after `GROUP BY`: bare columns must be grouped, and each aggregate call
/// becomes an output column of the `Aggregate` node.
#[derive(Debug)]
pub(super) struct GroupScope<'a> {
    sql: &'a str,
    pre_agg_schema: OutputSchema,
    group_by: Vec<ColumnRef>,
    grouped_columns: BTreeSet<(Option<TableName>, ColumnName)>,
    aggregates: Vec<AggregateExpression>,
    used_output_names: BTreeSet<ColumnName>,
    next_synthetic_id: usize,
}

impl<'a> GroupScope<'a> {
    pub(super) fn new(
        sql: &'a str,
        catalog: &Catalog,
        input: &RelationalExpression,
        group_by: &[Expr],
        select_span: Option<TextSpan>,
    ) -> Result<Self, FrontendError> {
        let group_by: Vec<_> =
            group_by.iter().map(|expr| group_by_column(sql, expr)).collect::<Result<_, _>>()?;
        let pre_agg_schema = validate_plan(catalog, input)
            .map_err(|source| FrontendError::SpannedIr { source, span: select_span })?;
        let mut grouped_columns = BTreeSet::new();
        let mut used_output_names = BTreeSet::new();
        for (col_ref, span) in &group_by {
            let resolved = resolve_column(&pre_agg_schema, col_ref, *span)?;
            if !used_output_names.insert(resolved.name.clone()) {
                return Err(FrontendError::SpannedIr {
                    source: IrError::DuplicateColumnName(resolved.name.clone()),
                    span: *span,
                });
            }
            grouped_columns.insert((resolved.qualifier.clone(), resolved.name.clone()));
        }
        Ok(Self {
            sql,
            pre_agg_schema,
            group_by: group_by.into_iter().map(|(col_ref, _)| col_ref).collect(),
            grouped_columns,
            aggregates: Vec::new(),
            used_output_names,
            next_synthetic_id: 0,
        })
    }

    pub(super) fn into_aggregate(self, input: RelationalExpression) -> RelationalExpression {
        RelationalExpression::Aggregate {
            input: Box::new(input),
            group_by: self.group_by,
            aggregates: self.aggregates,
        }
    }

    fn synthetic_name(&mut self) -> ColumnName {
        loop {
            let candidate = ColumnName::new(format!("__agg_{}", self.next_synthetic_id));
            self.next_synthetic_id += 1;
            if self.used_output_names.insert(candidate.clone()) {
                return candidate;
            }
        }
    }
}

impl ExprScope for GroupScope<'_> {
    fn column(
        &mut self,
        col_ref: ColumnRef,
        span: Option<TextSpan>,
    ) -> Result<ScalarExpression, FrontendError> {
        let resolved = resolve_column(&self.pre_agg_schema, &col_ref, span)?;
        if !self.grouped_columns.contains(&(resolved.qualifier.clone(), resolved.name.clone())) {
            return Err(unsupported(
                format!("ungrouped column `{}` in aggregate query", col_ref.column),
                span,
            ));
        }
        Ok(ScalarExpression::Column(col_ref))
    }

    fn function(
        &mut self,
        func: &Function,
        span: Option<TextSpan>,
        alias: Option<&ColumnName>,
    ) -> Result<ScalarExpression, FrontendError> {
        let op = lower_aggregate_call(self.sql, func, span)?;
        let output_name = match alias {
            Some(alias) if self.used_output_names.insert(alias.clone()) => alias.clone(),
            Some(_) | None => self.synthetic_name(),
        };
        self.aggregates.push(AggregateExpression { op, alias: output_name.clone() });
        Ok(ScalarExpression::Column(ColumnRef::unqualified(output_name)))
    }
}

fn group_by_column(sql: &str, expr: &Expr) -> Result<(ColumnRef, Option<TextSpan>), FrontendError> {
    let span = sql_span(sql, expr.span());
    match column_ref(sql, expr)? {
        Some(col_ref) => Ok((col_ref, span)),
        None => {
            Err(unsupported("GROUP BY expression (only column references are supported)", span))
        }
    }
}

fn resolve_column<'s>(
    schema: &'s OutputSchema,
    col_ref: &ColumnRef,
    span: Option<TextSpan>,
) -> Result<&'s OutputColumn, FrontendError> {
    let mut matches = schema.columns.iter().filter(|col| {
        col.name == col_ref.column
            && col_ref.table.as_ref().is_none_or(|table| col.qualifier.as_ref() == Some(table))
    });
    let spanned = |source| FrontendError::SpannedIr { source, span };
    let Some(first) = matches.next() else {
        return Err(spanned(IrError::UnknownColumn(col_ref.clone())));
    };
    if matches.next().is_some() {
        return Err(spanned(IrError::AmbiguousColumn(col_ref.column.clone())));
    }
    Ok(first)
}

fn lower_aggregate_call(
    sql: &str,
    func: &Function,
    func_span: Option<TextSpan>,
) -> Result<AggOp, FrontendError> {
    reject_function_modifiers(sql, func, func_span)?;
    let name = single_ident_from_object_name(sql, &func.name, "qualified function name")?;
    let lower_argument = match normalize_ident(name).as_str() {
        "count" => lower_count_argument,
        "sum" => lower_sum_argument,
        _ => {
            return Err(unsupported(
                format!("function `{}` (only COUNT and SUM are supported)", func.name),
                func_span,
            ));
        }
    };
    let (argument, argument_span) = single_argument(sql, &func.args, func_span)?;
    lower_argument(sql, argument, argument_span)
}

fn reject_function_modifiers(
    sql: &str,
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
        (unspanned(*uses_odbc_syntax), "ODBC function syntax"),
        (unspanned(over.is_some()), "window function (OVER)"),
        (unspanned(filter.is_some()), "aggregate FILTER clause"),
        (unspanned(!within_group.is_empty()), "WITHIN GROUP clause"),
        (unspanned(null_treatment.is_some()), "IGNORE/RESPECT NULLS clause"),
        (unspanned(has_parameters), "parametric function"),
    ];
    reject_first_present(sql, func_span, modifiers)
}

fn single_argument<'f>(
    sql: &str,
    args: &'f FunctionArguments,
    func_span: Option<TextSpan>,
) -> Result<(&'f FunctionArgExpr, Option<TextSpan>), FrontendError> {
    let FunctionArgumentList { duplicate_treatment, args, clauses } = match args {
        FunctionArguments::List(list) => list,
        FunctionArguments::None => {
            return Err(unsupported("aggregate without arguments", func_span));
        }
        FunctionArguments::Subquery(subquery) => {
            let span = sql_span(sql, subquery.span()).or(func_span);
            return Err(unsupported("subquery in aggregate argument", span));
        }
    };
    let modifiers = [
        (unspanned(duplicate_treatment.is_some()), "aggregate DISTINCT/ALL modifier"),
        (unspanned(!clauses.is_empty()), "clause inside aggregate argument list"),
    ];
    reject_first_present(sql, func_span, modifiers)?;
    let [argument] = args.as_slice() else {
        return Err(unsupported("aggregate requires exactly one argument", func_span));
    };
    let argument_span = sql_span(sql, argument.span()).or(func_span);
    match argument {
        FunctionArg::Unnamed(argument) => Ok((argument, argument_span)),
        FunctionArg::Named { .. } | FunctionArg::ExprNamed { .. } => {
            Err(unsupported("named aggregate argument", argument_span))
        }
    }
}

fn lower_count_argument(
    sql: &str,
    argument: &FunctionArgExpr,
    argument_span: Option<TextSpan>,
) -> Result<AggOp, FrontendError> {
    match argument {
        FunctionArgExpr::Wildcard => Ok(AggOp::CountStar),
        FunctionArgExpr::Expr(expr) => Ok(AggOp::CountColumn(argument_column(sql, expr, "COUNT")?)),
        FunctionArgExpr::QualifiedWildcard(_) => {
            Err(unsupported("qualified wildcard in COUNT", argument_span))
        }
        FunctionArgExpr::WildcardWithOptions(_) => {
            Err(unsupported("wildcard modifier in COUNT", argument_span))
        }
    }
}

fn lower_sum_argument(
    sql: &str,
    argument: &FunctionArgExpr,
    argument_span: Option<TextSpan>,
) -> Result<AggOp, FrontendError> {
    match argument {
        FunctionArgExpr::Expr(expr) => Ok(AggOp::Sum(argument_column(sql, expr, "SUM")?)),
        FunctionArgExpr::Wildcard
        | FunctionArgExpr::QualifiedWildcard(_)
        | FunctionArgExpr::WildcardWithOptions(_) => {
            Err(unsupported("wildcard in SUM", argument_span))
        }
    }
}

fn argument_column(sql: &str, expr: &Expr, fn_name: &str) -> Result<ColumnRef, FrontendError> {
    if let Some(col_ref) = column_ref(sql, expr)? {
        return Ok(col_ref);
    }
    let problem = if let Expr::Function(_) = expr {
        "nested aggregate inside"
    } else {
        "non-column argument to"
    };
    Err(unsupported(format!("{problem} {fn_name}"), sql_span(sql, expr.span())))
}
