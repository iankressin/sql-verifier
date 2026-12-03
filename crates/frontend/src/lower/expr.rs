use std::collections::BTreeSet;

use sqlparser::ast::{
    BinaryOperator, Expr, Function, FunctionArg, FunctionArgExpr, FunctionArgumentList,
    FunctionArguments, ObjectNamePart, SelectItem, SelectItemQualifiedWildcardKind, Spanned,
    UnaryOperator, Value, ValueWithSpan,
};
use sqlws_ir::{
    AggOp, AggregateExpression, BinaryOp, Catalog, ColumnName, ColumnRef, IrError, Literal,
    OutputColumn, OutputSchema, RelationalExpression, ScalarExpression, TableName, UnaryOp,
    validate_plan,
};

use crate::error::FrontendError;
use crate::span::{TextSpan, from_sqlparser_span};

use super::{
    ClauseSpan, Result, ir_error, normalize_ident, reject_first_present,
    single_ident_from_object_name, unsupported,
};

/// What an expression is evaluated over: input rows (`WHERE`, `JOIN ... ON`, plain `SELECT`) or
/// the groups of an aggregate `SELECT`.
#[derive(Debug)]
pub(super) enum Scope<'a> {
    Rows,
    Groups(GroupScope<'a>),
}

impl Scope<'_> {
    fn function(
        &mut self,
        func: &Function,
        span: Option<TextSpan>,
        alias: Option<&ColumnName>,
    ) -> Result<ScalarExpression> {
        match self {
            Self::Groups(groups) => groups.aggregate(func, span, alias),
            Self::Rows if func.over.is_some() => Err(unsupported("window function (OVER)", span)),
            Self::Rows => {
                Err(unsupported(format!("function `{}` outside aggregate SELECT", func.name), span))
            }
        }
    }
}

pub(super) fn lower_expr(sql: &str, expr: &Expr, scope: &mut Scope) -> Result<ScalarExpression> {
    let span = from_sqlparser_span(sql, expr.span());
    if let Some(col_ref) = column_ref(sql, expr)? {
        return match scope {
            Scope::Rows => Ok(ScalarExpression::Column(col_ref)),
            Scope::Groups(groups) => groups.column(col_ref, span),
        };
    }
    #[expect(clippy::wildcard_enum_match_arm, reason = "sqlparser AST whitelist")]
    match expr {
        Expr::Value(value) => Ok(ScalarExpression::Literal(lower_literal(sql, value)?)),
        Expr::Nested(inner) => lower_expr(sql, inner, scope),
        Expr::IsNull(inner) => Ok(unary(UnaryOp::IsNull, lower_expr(sql, inner, scope)?)),
        Expr::IsNotNull(inner) => Ok(unary(UnaryOp::IsNotNull, lower_expr(sql, inner, scope)?)),
        Expr::UnaryOp { op, expr: inner } => {
            if is_min_i64_negation(*op, inner) {
                return Ok(ScalarExpression::Literal(Literal::Int(i64::MIN)));
            }
            let op = lower_unary_op(*op, span)?;
            Ok(unary(op, lower_expr(sql, inner, scope)?))
        }
        Expr::BinaryOp { left, op, right } => {
            let op = lower_binary_op(op, span)?;
            let left = Box::new(lower_expr(sql, left, scope)?);
            let right = Box::new(lower_expr(sql, right, scope)?);
            Ok(ScalarExpression::Binary { op, left, right })
        }
        Expr::Function(func) => scope.function(func, span, None),
        _ => Err(unsupported("unsupported expression", span)),
    }
}

/// A function call that is an entire aliased `SELECT` item gives its aggregate output that alias.
pub(super) fn lower_aliased_expr(
    sql: &str,
    expr: &Expr,
    alias: &ColumnName,
    scope: &mut Scope,
) -> Result<ScalarExpression> {
    if let Expr::Function(func) = expr {
        return scope.function(func, from_sqlparser_span(sql, expr.span()), Some(alias));
    }
    lower_expr(sql, expr, scope)
}

fn unary(op: UnaryOp, expr: ScalarExpression) -> ScalarExpression {
    ScalarExpression::Unary { op, expr: Box::new(expr) }
}

pub(super) fn column_ref(sql: &str, expr: &Expr) -> Result<Option<ColumnRef>> {
    #[expect(clippy::wildcard_enum_match_arm, reason = "sqlparser AST whitelist")]
    let idents = match expr {
        Expr::Identifier(ident) => std::slice::from_ref(ident),
        Expr::CompoundIdentifier(idents) => idents.as_slice(),
        _ => return Ok(None),
    };
    match idents {
        [column] => Ok(Some(ColumnRef::unqualified(ColumnName::new(normalize_ident(column))))),
        [table, column] => Ok(Some(ColumnRef::qualified(
            TableName::new(normalize_ident(table)),
            ColumnName::new(normalize_ident(column)),
        ))),
        _ => Err(unsupported(
            "multi-part identifier with more than two parts",
            from_sqlparser_span(sql, expr.span()),
        )),
    }
}

// SQL parses -9223372036854775808 as unary minus on a positive literal exceeding i64::MAX.
fn is_min_i64_negation(op: UnaryOperator, inner: &Expr) -> bool {
    let Expr::Value(ValueWithSpan { value: Value::Number(raw, false), .. }) = inner else {
        return false;
    };
    op == UnaryOperator::Minus && raw == "9223372036854775808"
}

fn lower_literal(sql: &str, value: &ValueWithSpan) -> Result<Literal> {
    let span = from_sqlparser_span(sql, value.span);
    #[expect(clippy::wildcard_enum_match_arm, reason = "sqlparser AST whitelist")]
    match &value.value {
        Value::Null => Ok(Literal::Null),
        Value::Boolean(value) => Ok(Literal::Bool(*value)),
        Value::SingleQuotedString(text) => Ok(Literal::Text(text.clone())),
        Value::Number(_, true) => Err(unsupported("long integer literal suffix", span)),
        Value::Number(raw, false) => lower_integer_literal(raw, span),
        _ => Err(unsupported("unsupported literal", span)),
    }
}

fn lower_integer_literal(raw: &str, span: Option<TextSpan>) -> Result<Literal> {
    if ["0x", "0X", "0b", "0B", "0o", "0O"].iter().any(|prefix| raw.starts_with(prefix)) {
        return Err(unsupported("non-decimal integer literal", span));
    }
    if raw.contains(['.', 'e', 'E']) {
        return Err(unsupported("floating-point or decimal literal", span));
    }
    raw.parse::<i64>()
        .map(Literal::Int)
        .map_err(|_| FrontendError::InvalidIntegerLiteral { raw: raw.to_owned(), span })
}

fn lower_unary_op(op: UnaryOperator, span: Option<TextSpan>) -> Result<UnaryOp> {
    #[expect(clippy::wildcard_enum_match_arm, reason = "sqlparser AST whitelist")]
    match op {
        UnaryOperator::Not => Ok(UnaryOp::Not),
        UnaryOperator::Minus => Ok(UnaryOp::Neg),
        _ => Err(unsupported(format!("unary operator `{op}`"), span)),
    }
}

fn lower_binary_op(op: &BinaryOperator, span: Option<TextSpan>) -> Result<BinaryOp> {
    #[expect(clippy::wildcard_enum_match_arm, reason = "sqlparser AST whitelist")]
    let lowered = match op {
        BinaryOperator::Eq => BinaryOp::Eq,
        BinaryOperator::NotEq => BinaryOp::Neq,
        BinaryOperator::Lt => BinaryOp::Lt,
        BinaryOperator::LtEq => BinaryOp::Lte,
        BinaryOperator::Gt => BinaryOp::Gt,
        BinaryOperator::GtEq => BinaryOp::Gte,
        BinaryOperator::And => BinaryOp::And,
        BinaryOperator::Or => BinaryOp::Or,
        BinaryOperator::Plus => BinaryOp::Add,
        BinaryOperator::Minus => BinaryOp::Sub,
        _ => return Err(unsupported(format!("binary operator `{op}`"), span)),
    };
    Ok(lowered)
}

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
    #[expect(clippy::wildcard_enum_match_arm, reason = "sqlparser AST whitelist")]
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

/// Bare columns must be `GROUP BY` columns; each COUNT/SUM call becomes an aggregate output.
#[derive(Debug)]
pub(super) struct GroupScope<'a> {
    sql: &'a str,
    pre_agg_schema: OutputSchema,
    group_by: Vec<ColumnRef>,
    grouped_columns: BTreeSet<OutputColumn>,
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
    ) -> Result<Self> {
        let group_by: Vec<_> =
            group_by.iter().map(|expr| group_by_column(sql, expr)).collect::<Result<_>>()?;
        let pre_agg_schema =
            validate_plan(catalog, input).map_err(|source| ir_error(source, select_span))?;
        let mut grouped_columns = BTreeSet::new();
        let mut used_output_names = BTreeSet::new();
        for (col_ref, span) in &group_by {
            let resolved = resolve_column(&pre_agg_schema, col_ref, *span)?;
            if !used_output_names.insert(resolved.name.clone()) {
                return Err(ir_error(IrError::DuplicateColumnName(resolved.name.clone()), *span));
            }
            grouped_columns.insert(resolved.clone());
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

    fn column(&self, col_ref: ColumnRef, span: Option<TextSpan>) -> Result<ScalarExpression> {
        let resolved = resolve_column(&self.pre_agg_schema, &col_ref, span)?;
        if !self.grouped_columns.contains(resolved) {
            let construct = format!("ungrouped column `{}` in aggregate query", col_ref.column);
            return Err(unsupported(construct, span));
        }
        Ok(ScalarExpression::Column(col_ref))
    }

    /// The aggregate output takes `alias` when given and still unused, else a synthetic name.
    fn aggregate(
        &mut self,
        func: &Function,
        span: Option<TextSpan>,
        alias: Option<&ColumnName>,
    ) -> Result<ScalarExpression> {
        let op = lower_aggregate_call(self.sql, func, span)?;
        let output_name = match alias {
            Some(alias) if self.used_output_names.insert(alias.clone()) => alias.clone(),
            Some(_) | None => self.synthetic_name(),
        };
        self.aggregates.push(AggregateExpression { op, alias: output_name.clone() });
        Ok(ScalarExpression::Column(ColumnRef::unqualified(output_name)))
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

fn group_by_column(sql: &str, expr: &Expr) -> Result<(ColumnRef, Option<TextSpan>)> {
    let span = from_sqlparser_span(sql, expr.span());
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
) -> Result<&'s OutputColumn> {
    let mut matches = schema.columns.iter().filter(|col| {
        col.name == col_ref.column
            && col_ref.table.as_ref().is_none_or(|table| col.qualifier.as_ref() == Some(table))
    });
    let Some(first) = matches.next() else {
        return Err(ir_error(IrError::UnknownColumn(col_ref.clone()), span));
    };
    if matches.next().is_some() {
        return Err(ir_error(IrError::AmbiguousColumn(col_ref.column.clone()), span));
    }
    Ok(first)
}

fn lower_aggregate_call(sql: &str, func: &Function, func_span: Option<TextSpan>) -> Result<AggOp> {
    let Function {
        name,
        uses_odbc_syntax,
        parameters,
        args,
        within_group,
        filter,
        null_treatment,
        over,
    } = func;
    let has_parameters = match parameters {
        FunctionArguments::None => false,
        FunctionArguments::Subquery(_) | FunctionArguments::List(_) => true,
    };
    let clauses = [
        (ClauseSpan::enclosing_if(*uses_odbc_syntax), "ODBC function syntax"),
        (ClauseSpan::enclosing_if(over.is_some()), "window function (OVER)"),
        (ClauseSpan::enclosing_if(filter.is_some()), "aggregate FILTER clause"),
        (ClauseSpan::enclosing_if(!within_group.is_empty()), "WITHIN GROUP clause"),
        (ClauseSpan::enclosing_if(null_treatment.is_some()), "IGNORE/RESPECT NULLS clause"),
        (ClauseSpan::enclosing_if(has_parameters), "parametric function"),
    ];
    reject_first_present(sql, func_span, clauses)?;
    let ident = single_ident_from_object_name(sql, name, "qualified function name")?;
    let lower_argument = match normalize_ident(ident).as_str() {
        "count" => lower_count_arg,
        "sum" => lower_sum_arg,
        _ => {
            let construct = format!("function `{name}` (only COUNT and SUM are supported)");
            return Err(unsupported(construct, func_span));
        }
    };
    let (argument, argument_span) = single_argument(sql, args, func_span)?;
    lower_argument(sql, argument, argument_span)
}

fn single_argument<'f>(
    sql: &str,
    args: &'f FunctionArguments,
    func_span: Option<TextSpan>,
) -> Result<(&'f FunctionArgExpr, Option<TextSpan>)> {
    let FunctionArgumentList { duplicate_treatment, args, clauses } = match args {
        FunctionArguments::List(list) => list,
        FunctionArguments::None => {
            return Err(unsupported("aggregate without arguments", func_span));
        }
        FunctionArguments::Subquery(subquery) => {
            let span = from_sqlparser_span(sql, subquery.span()).or(func_span);
            return Err(unsupported("subquery in aggregate argument", span));
        }
    };
    let clauses = [
        (
            ClauseSpan::enclosing_if(duplicate_treatment.is_some()),
            "aggregate DISTINCT/ALL modifier",
        ),
        (ClauseSpan::enclosing_if(!clauses.is_empty()), "clause inside aggregate argument list"),
    ];
    reject_first_present(sql, func_span, clauses)?;
    let [argument] = args.as_slice() else {
        return Err(unsupported("aggregate requires exactly one argument", func_span));
    };
    let argument_span = from_sqlparser_span(sql, argument.span()).or(func_span);
    match argument {
        FunctionArg::Unnamed(argument) => Ok((argument, argument_span)),
        FunctionArg::Named { .. } | FunctionArg::ExprNamed { .. } => {
            Err(unsupported("named aggregate argument", argument_span))
        }
    }
}

fn lower_count_arg(sql: &str, arg: &FunctionArgExpr, span: Option<TextSpan>) -> Result<AggOp> {
    match arg {
        FunctionArgExpr::Wildcard => Ok(AggOp::CountStar),
        FunctionArgExpr::Expr(expr) => Ok(AggOp::CountColumn(argument_column(sql, expr, "COUNT")?)),
        FunctionArgExpr::QualifiedWildcard(_) => {
            Err(unsupported("qualified wildcard in COUNT", span))
        }
        FunctionArgExpr::WildcardWithOptions(_) => {
            Err(unsupported("wildcard modifier in COUNT", span))
        }
    }
}

fn lower_sum_arg(sql: &str, arg: &FunctionArgExpr, span: Option<TextSpan>) -> Result<AggOp> {
    match arg {
        FunctionArgExpr::Expr(expr) => Ok(AggOp::Sum(argument_column(sql, expr, "SUM")?)),
        FunctionArgExpr::Wildcard
        | FunctionArgExpr::QualifiedWildcard(_)
        | FunctionArgExpr::WildcardWithOptions(_) => Err(unsupported("wildcard in SUM", span)),
    }
}

fn argument_column(sql: &str, expr: &Expr, fn_name: &str) -> Result<ColumnRef> {
    if let Some(col_ref) = column_ref(sql, expr)? {
        return Ok(col_ref);
    }
    let problem = if let Expr::Function(_) = expr {
        "nested aggregate inside"
    } else {
        "non-column argument to"
    };
    Err(unsupported(format!("{problem} {fn_name}"), from_sqlparser_span(sql, expr.span())))
}
