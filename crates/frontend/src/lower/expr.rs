use ir::{BinaryOp, ColumnName, ColumnRef, Literal, ScalarExpression, TableName, UnaryOp};
use sqlparser::ast::{
    BinaryOperator, Expr, Function, Spanned, UnaryOperator, Value, ValueWithSpan,
};

use crate::error::FrontendError;
use crate::span::TextSpan;

use super::{normalize_ident, sql_span, unsupported};

/// Decides what column references and function calls lower to: plain row expressions, or
/// grouped columns and aggregate outputs inside an aggregate `SELECT`.
pub(super) trait ExprScope {
    fn column(
        &mut self,
        col_ref: ColumnRef,
        span: Option<TextSpan>,
    ) -> Result<ScalarExpression, FrontendError>;

    /// `alias` is set when the call is an entire `SELECT` item with an explicit alias.
    fn function(
        &mut self,
        func: &Function,
        span: Option<TextSpan>,
        alias: Option<&ColumnName>,
    ) -> Result<ScalarExpression, FrontendError>;
}

#[derive(Debug)]
pub(super) struct RowScope;

impl ExprScope for RowScope {
    fn column(
        &mut self,
        col_ref: ColumnRef,
        _span: Option<TextSpan>,
    ) -> Result<ScalarExpression, FrontendError> {
        Ok(ScalarExpression::Column(col_ref))
    }

    fn function(
        &mut self,
        func: &Function,
        span: Option<TextSpan>,
        _alias: Option<&ColumnName>,
    ) -> Result<ScalarExpression, FrontendError> {
        if func.over.is_some() {
            return Err(unsupported("window function (OVER)", span));
        }
        Err(unsupported(format!("function `{}` outside aggregate SELECT", func.name), span))
    }
}

pub(super) fn lower_expr(
    sql: &str,
    expr: &Expr,
    scope: &mut impl ExprScope,
) -> Result<ScalarExpression, FrontendError> {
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

fn lower_unary(
    sql: &str,
    op: UnaryOp,
    inner: &Expr,
    scope: &mut impl ExprScope,
) -> Result<ScalarExpression, FrontendError> {
    Ok(ScalarExpression::Unary { op, expr: Box::new(lower_expr(sql, inner, scope)?) })
}

/// Returns `Ok(None)` when `expr` is not a (possibly table-qualified) column reference.
pub(super) fn column_ref(sql: &str, expr: &Expr) -> Result<Option<ColumnRef>, FrontendError> {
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
    if op != UnaryOperator::Minus {
        return false;
    }
    let Expr::Value(ValueWithSpan { value: Value::Number(raw, false), .. }) = inner else {
        return false;
    };
    raw == "9223372036854775808"
}

fn lower_literal(sql: &str, value_with_span: &ValueWithSpan) -> Result<Literal, FrontendError> {
    let span = sql_span(sql, value_with_span.span);
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "sqlparser AST whitelist; reject all unsupported variants"
    )]
    match &value_with_span.value {
        Value::Null => Ok(Literal::Null),
        Value::Boolean(value) => Ok(Literal::Bool(*value)),
        Value::SingleQuotedString(text) => Ok(Literal::Text(text.clone())),
        Value::Number(raw, is_long) => lower_number_literal(raw, *is_long, span),
        _ => Err(unsupported("unsupported literal", span)),
    }
}

fn lower_number_literal(
    raw: &str,
    is_long: bool,
    span: Option<TextSpan>,
) -> Result<Literal, FrontendError> {
    if is_long {
        return Err(unsupported("long integer literal suffix", span));
    }
    let has_radix_prefix =
        ["0x", "0X", "0b", "0B", "0o", "0O"].iter().any(|prefix| raw.starts_with(prefix));
    if has_radix_prefix {
        return Err(unsupported("non-decimal integer literal", span));
    }
    if raw.contains(['.', 'e', 'E']) {
        return Err(unsupported("floating-point or decimal literal", span));
    }
    raw.parse::<i64>()
        .map(Literal::Int)
        .map_err(|_| FrontendError::InvalidIntegerLiteral { raw: raw.to_owned(), span })
}

fn lower_unary_op(op: UnaryOperator, span: Option<TextSpan>) -> Result<UnaryOp, FrontendError> {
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

fn lower_binary_op(op: &BinaryOperator, span: Option<TextSpan>) -> Result<BinaryOp, FrontendError> {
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
