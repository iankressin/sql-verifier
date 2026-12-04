use sqlparser::ast::{
    CastKind, DataType, Expr, ObjectName, ObjectNamePart, Spanned, TimezoneInfo, TypedString,
    ValueWithSpan,
};
use sqlparser::tokenizer::Span;
use sqlws_ir::{Literal, ScalarExpression};

use super::compare::{literal_type, single_quoted, single_quoted_value};
use super::expr::{ExprCx, unwrap_nested};
use super::range::RangeType;
use super::temporal::{TemporalType, TemporalValue, rounding_precision};
use super::{Lowerer, Result, normalize_ident};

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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct TemporalTarget {
    ty: TemporalType,
    rounding: Option<u8>,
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
        let target = self.temporal_target(constant.data_type, constant.span)?;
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

    fn temporal_target(&self, data_type: &DataType, span: Span) -> Result<TemporalTarget> {
        #[expect(clippy::wildcard_enum_match_arm, reason = "sqlparser AST whitelist")]
        match data_type {
            DataType::Date => Ok(TemporalTarget { ty: TemporalType::Date, rounding: None }),
            DataType::Timestamp(precision, time_zone) => Ok(TemporalTarget {
                ty: timestamp_type(*time_zone),
                rounding: rounding_precision(*precision),
            }),
            _ => Err(self.unsupported(format!("cast to {data_type}"), span)),
        }
    }

    fn lower_cast(
        &self,
        operand: &Expr,
        target: TemporalTarget,
        span: Span,
        cx: &mut ExprCx<'_>,
    ) -> Result<ScalarExpression> {
        let operand = unwrap_nested(operand);
        if let Some((text, text_span)) = single_quoted(operand) {
            return self.text_constant(target, text, text_span, span);
        }
        if let Some(col_ref) = self.column_ref(operand)? {
            let source_type = cx.scope.resolve(&col_ref).ok().map(|column| column.ty);
            if target.rounding.is_some() || source_type.is_some_and(|ty| ty != target.ty.sql_type())
            {
                let construct = format!("cast of column `{col_ref}` to {}", target.ty.sql_type());
                return Err(self.unsupported(construct, operand.span()));
            }
            return self.lower_expr(operand, cx);
        }
        let lowered = self.lower_expr(operand, cx)?;
        let ScalarExpression::Literal(literal) = lowered else {
            let construct =
                format!("cast of a non-constant expression to {}", target.ty.sql_type());
            return Err(self.unsupported(construct, operand.span()));
        };
        self.cast_literal(&literal, target, span)
    }

    fn cast_literal(
        &self,
        literal: &Literal,
        target: TemporalTarget,
        span: Span,
    ) -> Result<ScalarExpression> {
        if *literal == Literal::Null {
            return Ok(ScalarExpression::Literal(Literal::Null));
        }
        let Some(value) = TemporalValue::from_literal(literal) else {
            let source = literal_type(literal).map_or_else(String::new, |ty| format!(" {ty}"));
            let construct = format!("cast of{source} literal to {}", target.ty.sql_type());
            return Err(self.unsupported(construct, span));
        };
        self.convert(value, target, span).map(|value| ScalarExpression::Literal(value.literal()))
    }

    fn text_constant(
        &self,
        target: TemporalTarget,
        text: &str,
        text_span: Span,
        span: Span,
    ) -> Result<ScalarExpression> {
        let value = self.parse_temporal(target.ty, text, text_span)?;
        self.convert(value, target, span).map(|value| ScalarExpression::Literal(value.literal()))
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

const fn timestamp_type(time_zone: TimezoneInfo) -> TemporalType {
    match time_zone {
        TimezoneInfo::None | TimezoneInfo::WithoutTimeZone => TemporalType::Timestamp,
        TimezoneInfo::WithTimeZone | TimezoneInfo::Tz => TemporalType::TimestampTz,
    }
}

const fn is_fallible_cast(kind: &CastKind) -> bool {
    match kind {
        CastKind::Cast | CastKind::DoubleColon => false,
        CastKind::TryCast | CastKind::SafeCast => true,
    }
}
