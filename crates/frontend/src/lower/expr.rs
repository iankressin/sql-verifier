use ir::{BinaryOp, ColumnName, ColumnRef, Literal, ScalarExpression, UnaryOp};
use sqlparser::ast::{BinaryOperator, Expr, Spanned, UnaryOperator, Value, ValueWithSpan};
use sqlparser::tokenizer::Span;

use crate::error::FrontendError;
use crate::span::TextSpan;

use super::{lower_compound_column_ref, normalize_ident, sql_span, unsupported};

pub(super) fn lower_scalar_expr(sql: &str, expr: &Expr) -> Result<ScalarExpression, FrontendError> {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "sqlparser AST whitelist; reject all unsupported variants"
    )]
    match expr {
        Expr::Identifier(ident) => Ok(ScalarExpression::Column(ColumnRef::unqualified(
            ColumnName::new(normalize_ident(ident)),
        ))),
        Expr::CompoundIdentifier(idents) => {
            Ok(ScalarExpression::Column(lower_compound_column_ref(sql, idents, expr.span())?))
        }
        Expr::Value(value) => Ok(ScalarExpression::Literal(lower_literal(sql, value)?)),
        Expr::Nested(inner) => lower_scalar_expr(sql, inner),
        Expr::IsNull(inner) => Ok(ScalarExpression::Unary {
            op: UnaryOp::IsNull,
            expr: Box::new(lower_scalar_expr(sql, inner)?),
        }),
        Expr::IsNotNull(inner) => Ok(ScalarExpression::Unary {
            op: UnaryOp::IsNotNull,
            expr: Box::new(lower_scalar_expr(sql, inner)?),
        }),
        Expr::UnaryOp { op, expr: inner } => {
            if is_min_i64_negation(*op, inner) {
                return Ok(ScalarExpression::Literal(Literal::Int(i64::MIN)));
            }
            let unary_op = lower_unary_op(sql, *op, expr.span())?;
            let lowered = Box::new(lower_scalar_expr(sql, inner)?);
            Ok(ScalarExpression::Unary { op: unary_op, expr: lowered })
        }
        Expr::BinaryOp { left, op, right } => {
            let binary_op = lower_binary_op(sql, op, expr.span())?;
            let left = Box::new(lower_scalar_expr(sql, left)?);
            let right = Box::new(lower_scalar_expr(sql, right)?);
            Ok(ScalarExpression::Binary { op: binary_op, left, right })
        }
        Expr::Function(func) => {
            let span = sql_span(sql, expr.span());
            if func.over.is_some() {
                return Err(unsupported("window function (OVER)", span));
            }
            Err(unsupported(format!("function `{}` outside aggregate SELECT", func.name), span))
        }
        _ => Err(unsupported("unsupported expression", sql_span(sql, expr.span()))),
    }
}

// SQL parses -9223372036854775808 as unary minus on a positive literal exceeding i64::MAX.
#[must_use]
pub(super) fn is_min_i64_negation(op: UnaryOperator, inner: &Expr) -> bool {
    if op != UnaryOperator::Minus {
        return false;
    }
    let Expr::Value(ValueWithSpan { value: Value::Number(raw, false), .. }) = inner else {
        return false;
    };
    raw == "9223372036854775808"
}

pub(super) fn lower_literal(
    sql: &str,
    value_with_span: &ValueWithSpan,
) -> Result<Literal, FrontendError> {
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

pub(super) fn lower_unary_op(
    sql: &str,
    op: UnaryOperator,
    expr_span: Span,
) -> Result<UnaryOp, FrontendError> {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "sqlparser AST whitelist; reject all unsupported variants"
    )]
    match op {
        UnaryOperator::Not => Ok(UnaryOp::Not),
        UnaryOperator::Minus => Ok(UnaryOp::Neg),
        _ => Err(unsupported(format!("unary operator `{op}`"), sql_span(sql, expr_span))),
    }
}

pub(super) fn lower_binary_op(
    sql: &str,
    op: &BinaryOperator,
    expr_span: Span,
) -> Result<BinaryOp, FrontendError> {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "sqlparser AST whitelist; reject all unsupported variants"
    )]
    match op {
        BinaryOperator::Eq => Ok(BinaryOp::Eq),
        BinaryOperator::NotEq => Ok(BinaryOp::Neq),
        BinaryOperator::Lt => Ok(BinaryOp::Lt),
        BinaryOperator::LtEq => Ok(BinaryOp::Lte),
        BinaryOperator::Gt => Ok(BinaryOp::Gt),
        BinaryOperator::GtEq => Ok(BinaryOp::Gte),
        BinaryOperator::And => Ok(BinaryOp::And),
        BinaryOperator::Or => Ok(BinaryOp::Or),
        BinaryOperator::Plus => Ok(BinaryOp::Add),
        BinaryOperator::Minus => Ok(BinaryOp::Sub),
        _ => Err(unsupported(format!("binary operator `{op}`"), sql_span(sql, expr_span))),
    }
}
