use sqlparser::ast::{
    CastKind, DataType, Expr, ObjectName, ObjectNamePart, Spanned, TypedString, ValueWithSpan,
};
use sqlparser::tokenizer::Span;
use sqlws_ir::{ColumnRef, Literal, ScalarExpression, SqlType};

use super::cast_type::{CastTarget, CastType, ExplicitCast, TemporalTarget};
use super::compare::{single_quoted, single_quoted_value};
use super::expr::{ExprCx, unwrap_nested};
use super::range::RangeType;
use super::temporal::TemporalValue;
use super::{Lowerer, Result, normalize_ident};
use crate::error::FrontendError;

#[derive(Clone, Copy, Debug)]
pub(super) struct TypedConstant<'e> {
    pub(super) data_type: &'e DataType,
    pub(super) operand: ConstantOperand<'e>,
    pub(super) span: Span,
}

#[derive(Clone, Copy, Debug)]
pub(super) enum ConstantOperand<'e> {
    Text(&'e ValueWithSpan),
    Expr(&'e Expr),
}

impl Lowerer<'_> {
    pub(super) fn typed_constant<'e>(&self, expr: &'e Expr) -> Result<Option<TypedConstant<'e>>> {
        let span = expr.span();
        #[expect(clippy::wildcard_enum_match_arm, reason = "sqlparser AST whitelist")]
        let constant = match expr {
            Expr::Cast { kind, expr: operand, data_type, format } => {
                let clauses = [
                    (format.is_some().then_some(span), "CAST ... FORMAT"),
                    (is_fallible_cast(kind).then_some(span), "TRY_CAST/SAFE_CAST"),
                ];
                self.reject_clauses(span, clauses)?;
                TypedConstant { data_type, operand: ConstantOperand::Expr(operand), span }
            }
            Expr::TypedString(TypedString { data_type, value, uses_odbc_syntax }) => {
                if *uses_odbc_syntax {
                    return Err(self.unsupported("ODBC literal syntax", span));
                }
                TypedConstant { data_type, operand: ConstantOperand::Text(value), span }
            }
            _ => return Ok(None),
        };
        Ok(Some(constant))
    }

    pub(super) fn lower_typed_constant(
        &self,
        expr: &Expr,
        cx: &mut ExprCx<'_>,
    ) -> Result<ScalarExpression> {
        let Some(constant) = self.typed_constant(expr)? else {
            return Err(self.unsupported("unsupported expression", expr.span()));
        };
        if range_type_of(constant.data_type).is_some() {
            return Err(self.unsupported("range value outside `<@`/`@>`", constant.span));
        }
        let Some(target) = CastTarget::from_data_type(constant.data_type) else {
            let construct = format!("cast to {}", constant.data_type);
            return Err(self.unsupported(construct, constant.span));
        };
        match constant.operand {
            ConstantOperand::Text(value) => {
                let Some(text) = single_quoted_value(value) else {
                    return Err(self.unsupported("typed literal without a string", value.span));
                };
                self.text_constant(target, text, value.span, constant.span)
            }
            ConstantOperand::Expr(operand) => self.lower_cast(operand, target, constant.span, cx),
        }
    }

    fn lower_cast(
        &self,
        operand: &Expr,
        target: CastTarget,
        span: Span,
        cx: &mut ExprCx<'_>,
    ) -> Result<ScalarExpression> {
        let operand = unwrap_nested(operand);
        if let Some((text, text_span)) = single_quoted(operand) {
            return self.text_constant(target, text, text_span, span);
        }
        if let Some(col_ref) = self.column_ref(operand)? {
            return self.cast_column(&col_ref, operand, target, cx);
        }
        let lowered = self.lower_expr(operand, cx)?;
        let ScalarExpression::Literal(literal) = lowered else {
            let construct = format!("cast of a non-constant expression to {}", target.ty);
            return Err(self.unsupported(construct, operand.span()));
        };
        self.cast_literal(&literal, target, span)
    }

    fn cast_column(
        &self,
        col_ref: &ColumnRef,
        operand: &Expr,
        target: CastTarget,
        cx: &mut ExprCx<'_>,
    ) -> Result<ScalarExpression> {
        let resolved = cx
            .from_scope
            .resolve_ref(col_ref.clone())
            .map_err(|source| self.ir_error(source, operand.span()))?;
        let source_type = cx.scope.resolve(&resolved).ok().map(|column| column.ty);
        let is_noop = target.temporal().is_some()
            && target.rounding.is_none()
            && source_type.is_none_or(|ty| ty == target.ty.sql_type());
        if !is_noop {
            let construct = format!("cast of column `{col_ref}` to {}", target.ty);
            return Err(self.unsupported(construct, operand.span()));
        }
        self.lower_expr(operand, cx)
    }

    fn cast_literal(
        &self,
        literal: &Literal,
        target: CastTarget,
        span: Span,
    ) -> Result<ScalarExpression> {
        if literal.is_null() {
            return self.cast_null(literal.sql_type(), target.ty, span);
        }
        let value = TemporalValue::from_literal(literal).zip(target.temporal());
        let Some((value, temporal_target)) = value else {
            let source = literal.sql_type().map_or_else(String::new, |ty| format!(" {ty}"));
            let construct = format!("cast of{source} literal to {}", target.ty);
            return Err(self.unsupported(construct, span));
        };
        self.convert(value, temporal_target, span)
            .map(|value| ScalarExpression::Literal(value.literal()))
    }

    // SQL: a cast of NULL is a NULL of the target type, but PostgreSQL resolves the cast from the
    // source type when it parses the query, so a source/target pair without a cast is an error
    // even though no value is converted.
    fn cast_null(
        &self,
        source: Option<SqlType>,
        target: CastType,
        span: Span,
    ) -> Result<ScalarExpression> {
        let typed_null = ScalarExpression::Literal(Literal::TypedNull(target.sql_type()));
        let Some(source) = source else {
            return Ok(typed_null);
        };
        match target.explicit_cast_from(source) {
            ExplicitCast::Exists => Ok(typed_null),
            ExplicitCast::Missing => {
                Err(FrontendError::InvalidCast { from: source, to: target, span: self.span(span) })
            }
            ExplicitCast::DependsOnIntegerWidth => {
                let construct = format!(
                    "cast of {source} to {target} (PostgreSQL casts only a 4-byte integer to \
                     boolean, and sqlws INT does not keep the width)"
                );
                Err(self.unsupported(construct, span))
            }
        }
    }

    fn text_constant(
        &self,
        target: CastTarget,
        text: &str,
        text_span: Span,
        span: Span,
    ) -> Result<ScalarExpression> {
        let Some(temporal_target) = target.temporal() else {
            let construct = format!("cast of a string literal to {}", target.ty);
            return Err(self.unsupported(construct, span));
        };
        let value = self.parse_temporal(temporal_target.ty, text, text_span)?;
        self.convert(value, temporal_target, span)
            .map(|value| ScalarExpression::Literal(value.literal()))
    }

    fn convert(
        &self,
        value: TemporalValue,
        target: TemporalTarget,
        span: Span,
    ) -> Result<TemporalValue> {
        let converted = value.cast(target.ty, self.session).and_then(|converted| {
            target.rounding.map_or(Ok(converted), |digits| converted.round_to_precision(digits))
        });
        converted.map_err(|source| self.temporal_error(source, span))
    }
}

pub(super) fn range_type_of(data_type: &DataType) -> Option<RangeType> {
    let DataType::Custom(name, modifiers) = data_type else {
        return None;
    };
    if !modifiers.is_empty() {
        return None;
    }
    range_type_named(name)
}

pub(super) fn range_type_named(name: &ObjectName) -> Option<RangeType> {
    let [ObjectNamePart::Identifier(ident)] = name.0.as_slice() else {
        return None;
    };
    RangeType::from_name(&normalize_ident(ident))
}

const fn is_fallible_cast(kind: &CastKind) -> bool {
    match kind {
        CastKind::Cast | CastKind::DoubleColon => false,
        CastKind::TryCast | CastKind::SafeCast => true,
    }
}
