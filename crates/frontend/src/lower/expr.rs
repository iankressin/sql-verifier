use sqlparser::ast::{
    BinaryOperator, Expr, Function, Spanned, UnaryOperator, Value, ValueWithSpan,
};
use sqlparser::tokenizer::Span;
use sqlws_ir::{BinaryOp, ColumnName, ColumnRef, Literal, ScalarExpression, TableName, UnaryOp};

use crate::error::FrontendError;

use super::aggregate::SelectAggregates;
use super::{Lowerer, Result, normalize_ident};

enum ExprTarget<'a> {
    Row,
    Select(&'a mut SelectAggregates),
}

impl Lowerer<'_> {
    pub(super) fn lower_row_expr(&self, expr: &Expr) -> Result<ScalarExpression> {
        self.lower_expr(expr, &mut ExprTarget::Row)
    }

    pub(super) fn lower_select_expr(
        &self,
        expr: &Expr,
        aggs: &mut SelectAggregates,
    ) -> Result<ScalarExpression> {
        self.lower_expr(expr, &mut ExprTarget::Select(aggs))
    }

    fn lower_expr(&self, expr: &Expr, target: &mut ExprTarget<'_>) -> Result<ScalarExpression> {
        if let Some(col_ref) = self.column_ref(expr)? {
            if let ExprTarget::Select(aggs) = target {
                aggs.record_column(col_ref.clone(), expr.span());
            }
            return Ok(ScalarExpression::Column(col_ref));
        }
        #[expect(clippy::wildcard_enum_match_arm, reason = "sqlparser AST whitelist")]
        match expr {
            Expr::Value(value) => Ok(ScalarExpression::Literal(self.lower_literal(value)?)),
            Expr::Nested(inner) => self.lower_expr(inner, target),
            Expr::IsNull(inner) => Ok(unary(UnaryOp::IsNull, self.lower_expr(inner, target)?)),
            Expr::IsNotNull(inner) => {
                Ok(unary(UnaryOp::IsNotNull, self.lower_expr(inner, target)?))
            }
            Expr::UnaryOp { op, expr: inner } => {
                if is_min_i64_negation(*op, inner) {
                    return Ok(ScalarExpression::Literal(Literal::Int(i64::MIN)));
                }
                let op = self.lower_unary_op(*op, expr.span())?;
                Ok(unary(op, self.lower_expr(inner, target)?))
            }
            Expr::BinaryOp { left, op, right } => {
                let op = self.lower_binary_op(op, expr.span())?;
                let left = Box::new(self.lower_expr(left, target)?);
                let right = Box::new(self.lower_expr(right, target)?);
                Ok(ScalarExpression::Binary { op, left, right })
            }
            Expr::Function(func) => self.lower_function_expr(func, expr.span(), target),
            _ => Err(self.unsupported("unsupported expression", expr.span())),
        }
    }

    fn lower_function_expr(
        &self,
        func: &Function,
        span: Span,
        target: &mut ExprTarget<'_>,
    ) -> Result<ScalarExpression> {
        match target {
            ExprTarget::Select(aggs) => aggs.aggregate(self, func, None),
            ExprTarget::Row if func.over.is_some() => {
                Err(self.unsupported("window function (OVER)", span))
            }
            ExprTarget::Row => {
                Err(self.unsupported(format!("function `{}` outside SELECT", func.name), span))
            }
        }
    }

    pub(super) fn column_ref(&self, expr: &Expr) -> Result<Option<ColumnRef>> {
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
            _ => {
                Err(self.unsupported("multi-part identifier with more than two parts", expr.span()))
            }
        }
    }

    fn lower_literal(&self, value: &ValueWithSpan) -> Result<Literal> {
        #[expect(clippy::wildcard_enum_match_arm, reason = "sqlparser AST whitelist")]
        match &value.value {
            Value::Null => Ok(Literal::Null),
            Value::Boolean(value) => Ok(Literal::Bool(*value)),
            Value::SingleQuotedString(text) => Ok(Literal::Text(text.clone())),
            Value::Number(_, true) => {
                Err(self.unsupported("long integer literal suffix", value.span))
            }
            Value::Number(raw, false) => self.lower_integer_literal(raw, value.span),
            _ => Err(self.unsupported("unsupported literal", value.span)),
        }
    }

    fn lower_integer_literal(&self, raw: &str, span: Span) -> Result<Literal> {
        if ["0x", "0X", "0b", "0B", "0o", "0O"].iter().any(|prefix| raw.starts_with(prefix)) {
            return Err(self.unsupported("non-decimal integer literal", span));
        }
        if raw.contains(['.', 'e', 'E']) {
            return Err(self.unsupported("floating-point or decimal literal", span));
        }
        raw.parse::<i64>().map(Literal::Int).map_err(|_| FrontendError::InvalidIntegerLiteral {
            raw: raw.to_owned(),
            span: self.span(span),
        })
    }

    fn lower_unary_op(&self, op: UnaryOperator, span: Span) -> Result<UnaryOp> {
        #[expect(clippy::wildcard_enum_match_arm, reason = "sqlparser AST whitelist")]
        match op {
            UnaryOperator::Not => Ok(UnaryOp::Not),
            UnaryOperator::Minus => Ok(UnaryOp::Neg),
            _ => Err(self.unsupported(format!("unary operator `{op}`"), span)),
        }
    }

    fn lower_binary_op(&self, op: &BinaryOperator, span: Span) -> Result<BinaryOp> {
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
            _ => return Err(self.unsupported(format!("binary operator `{op}`"), span)),
        };
        Ok(lowered)
    }
}

pub(super) fn unwrap_nested(mut expr: &Expr) -> &Expr {
    while let Expr::Nested(inner) = expr {
        expr = inner;
    }
    expr
}

fn unary(op: UnaryOp, expr: ScalarExpression) -> ScalarExpression {
    ScalarExpression::Unary { op, expr: Box::new(expr) }
}

// SQL parses -9223372036854775808 as unary minus on a positive literal exceeding i64::MAX.
fn is_min_i64_negation(op: UnaryOperator, inner: &Expr) -> bool {
    let Expr::Value(ValueWithSpan { value: Value::Number(raw, false), .. }) = inner else {
        return false;
    };
    op == UnaryOperator::Minus && raw == "9223372036854775808"
}
