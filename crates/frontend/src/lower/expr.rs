use ir::{BinaryOp, ColumnName, ColumnRef, Literal, ScalarExpression, TableName, UnaryOp};
use sqlparser::ast::{
    BinaryOperator, Expr, Function, Spanned, UnaryOperator, Value, ValueWithSpan,
};

use crate::error::FrontendError;
use crate::span::TextSpan;

use super::aggregate::GroupScope;
use super::{Result, normalize_ident, sql_span, unsupported};

/// What an expression is evaluated over; decides how column references and function calls lower.
#[derive(Debug)]
pub(super) enum Scope<'a> {
    /// Input rows (`WHERE`, `JOIN ... ON`, plain `SELECT`): no function calls are supported.
    Rows,
    /// Groups of an aggregate `SELECT`: columns must be grouped; COUNT/SUM become aggregates.
    Groups(GroupScope<'a>),
}

impl Scope<'_> {
    fn column(&mut self, col_ref: ColumnRef, span: Option<TextSpan>) -> Result<ScalarExpression> {
        match self {
            Self::Rows => Ok(ScalarExpression::Column(col_ref)),
            Self::Groups(groups) => groups.column(col_ref, span),
        }
    }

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
    let span = sql_span(sql, expr.span());
    if let Some(col_ref) = column_ref(sql, expr)? {
        return scope.column(col_ref, span);
    }
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "sqlparser AST whitelist; reject all unsupported variants"
    )]
    match expr {
        Expr::Value(value) => Ok(ScalarExpression::Literal(lower_literal(sql, value)?)),
        Expr::Nested(inner) => lower_expr(sql, inner, scope),
        Expr::IsNull(inner) => lower_unary(sql, UnaryOp::IsNull, inner, scope),
        Expr::IsNotNull(inner) => lower_unary(sql, UnaryOp::IsNotNull, inner, scope),
        Expr::UnaryOp { op, expr: inner } => {
            if is_min_i64_negation(*op, inner) {
                return Ok(ScalarExpression::Literal(Literal::Int(i64::MIN)));
            }
            lower_unary(sql, lower_unary_op(*op, span)?, inner, scope)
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
        return scope.function(func, sql_span(sql, expr.span()), Some(alias));
    }
    lower_expr(sql, expr, scope)
}

fn lower_unary(
    sql: &str,
    op: UnaryOp,
    inner: &Expr,
    scope: &mut Scope,
) -> Result<ScalarExpression> {
    Ok(ScalarExpression::Unary { op, expr: Box::new(lower_expr(sql, inner, scope)?) })
}

/// Returns `Ok(None)` when `expr` is not a (possibly table-qualified) column reference.
pub(super) fn column_ref(sql: &str, expr: &Expr) -> Result<Option<ColumnRef>> {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "sqlparser AST whitelist; reject all unsupported variants"
    )]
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
            sql_span(sql, expr.span()),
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
    let span = sql_span(sql, value.span);
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "sqlparser AST whitelist; reject all unsupported variants"
    )]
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
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "sqlparser AST whitelist; reject all unsupported variants"
    )]
    match op {
        UnaryOperator::Not => Ok(UnaryOp::Not),
        UnaryOperator::Minus => Ok(UnaryOp::Neg),
        _ => Err(unsupported(format!("unary operator `{op}`"), span)),
    }
}

fn lower_binary_op(op: &BinaryOperator, span: Option<TextSpan>) -> Result<BinaryOp> {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "sqlparser AST whitelist; reject all unsupported variants"
    )]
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
