use sqlws_ir::{BinaryOp, Literal, ScalarExpression, SqlType, UnaryOp};
use z3::ast::{Bool, Int};

use crate::error::{Result, SolverError};
use crate::sym::{Nullable, SymBool, SymColMeta, SymInt, SymVal, resolve_in_schema};
use crate::text_domain::TextDomain;

pub(crate) fn infer_expr_type(
    expr: &ScalarExpression,
    schema: &[SymColMeta],
) -> Result<Option<SqlType>> {
    match expr {
        ScalarExpression::Column(col_ref) => {
            let idx = resolve_in_schema(schema, col_ref)?;
            let meta = schema.get(idx).ok_or_else(|| {
                SolverError::invariant(format!("column index {idx} out of bounds"))
            })?;
            Ok(Some(meta.ty))
        }
        ScalarExpression::Literal(lit) => Ok(literal_type(lit)),
        ScalarExpression::Unary { op, .. } => Ok(Some(match op {
            UnaryOp::IsNull | UnaryOp::IsNotNull | UnaryOp::Not => SqlType::Bool,
            UnaryOp::Neg => SqlType::Int,
        })),
        ScalarExpression::Binary { op, .. } => Ok(Some(match op {
            BinaryOp::And
            | BinaryOp::Or
            | BinaryOp::Eq
            | BinaryOp::Neq
            | BinaryOp::Lt
            | BinaryOp::Lte
            | BinaryOp::Gt
            | BinaryOp::Gte => SqlType::Bool,
            BinaryOp::Add | BinaryOp::Sub => SqlType::Int,
        })),
    }
}

const fn literal_type(lit: &Literal) -> Option<SqlType> {
    match lit {
        Literal::Null => None,
        Literal::Int(_) => Some(SqlType::Int),
        Literal::Bool(_) => Some(SqlType::Bool),
        Literal::Text(_) => Some(SqlType::Text),
        Literal::Date(_) => Some(SqlType::Date),
        Literal::Timestamp(_) => Some(SqlType::Timestamp),
        Literal::TimestampTz(_) => Some(SqlType::TimestampTz),
    }
}

pub(crate) fn eval_scalar(
    expr: &ScalarExpression,
    schema: &[SymColMeta],
    vals: &[SymVal],
    text_domain: &TextDomain,
) -> Result<Option<SymVal>> {
    match expr {
        ScalarExpression::Column(col_ref) => {
            let idx = resolve_in_schema(schema, col_ref)?;
            let val = vals.get(idx).ok_or_else(|| {
                SolverError::invariant(format!(
                    "column index {idx} out of bounds for row with {} columns",
                    vals.len()
                ))
            })?;
            Ok(Some(val.clone()))
        }
        ScalarExpression::Literal(lit) => eval_literal(lit, text_domain),
        ScalarExpression::Unary { op, expr: inner } => {
            eval_unary(*op, eval_scalar(inner, schema, vals, text_domain)?)
        }
        ScalarExpression::Binary { op, left, right } => {
            let left_val = eval_scalar(left, schema, vals, text_domain)?;
            let right_val = eval_scalar(right, schema, vals, text_domain)?;
            eval_binary(*op, left_val.as_ref(), right_val.as_ref())
        }
    }
}

// SQL 3-valued logic: WHERE and JOIN ON treat UNKNOWN (NULL) as FALSE and filter out the row.
pub(crate) fn eval_predicate(
    expr: &ScalarExpression,
    schema: &[SymColMeta],
    vals: &[SymVal],
    text_domain: &TextDomain,
) -> Result<Bool> {
    let Some(val) = eval_scalar(expr, schema, vals, text_domain)? else {
        return Ok(Bool::from_bool(false));
    };
    Ok(val.as_bool()?.is_true())
}

fn eval_literal(lit: &Literal, text_domain: &TextDomain) -> Result<Option<SymVal>> {
    Ok(match lit {
        Literal::Null => None,
        Literal::Int(value) => Some(SymVal::Int(SymInt::non_null(Int::from_i64(*value)))),
        Literal::Bool(value) => Some(SymVal::Bool(SymBool::non_null(Bool::from_bool(*value)))),
        Literal::Text(text) => {
            let id = text_domain.id_for_literal(text).ok_or_else(|| {
                SolverError::invariant(format!("text literal '{text}' is missing from text domain"))
            })?;
            Some(SymVal::Text(SymInt::non_null(Int::from_i64(id))))
        }
        Literal::Date(date) => Some(SymVal::Date(int_literal(date.days().into()))),
        Literal::Timestamp(timestamp) => Some(SymVal::Timestamp(int_literal(timestamp.micros()))),
        Literal::TimestampTz(timestamp) => {
            Some(SymVal::TimestampTz(int_literal(timestamp.micros())))
        }
    })
}

fn int_literal(value: i64) -> SymInt {
    SymInt::non_null(Int::from_i64(value))
}

fn eval_unary(op: UnaryOp, val: Option<SymVal>) -> Result<Option<SymVal>> {
    Ok(Some(match op {
        // SQL IS NULL and IS NOT NULL always evaluate to 2-valued TRUE or FALSE, never NULL.
        UnaryOp::IsNull => {
            let is_null =
                val.as_ref().map_or_else(|| Bool::from_bool(true), |v| v.is_null().clone());
            SymVal::Bool(SymBool::non_null(is_null))
        }
        UnaryOp::IsNotNull => {
            let is_null =
                val.as_ref().map_or_else(|| Bool::from_bool(true), |v| v.is_null().clone());
            SymVal::Bool(SymBool::non_null(is_null.not()))
        }
        UnaryOp::Not => SymVal::Bool(coerce_bool(val.as_ref())?.kleene_not()),
        UnaryOp::Neg => {
            let sym_int = match val {
                Some(v) => v.as_int()?.clone(),
                None => SymInt::null(),
            };
            SymVal::Int(SymInt { is_null: sym_int.is_null, val: sym_int.val.unary_minus() })
        }
    }))
}

fn eval_binary(op: BinaryOp, l: Option<&SymVal>, r: Option<&SymVal>) -> Result<Option<SymVal>> {
    Ok(Some(match op {
        BinaryOp::And => SymVal::Bool(coerce_bool(l)?.kleene_and(&coerce_bool(r)?)),
        BinaryOp::Or => SymVal::Bool(coerce_bool(l)?.kleene_or(&coerce_bool(r)?)),
        BinaryOp::Eq => SymVal::Bool(eval_eq(l, r)?),
        BinaryOp::Neq => SymVal::Bool(eval_eq(l, r)?.kleene_not()),
        BinaryOp::Lt => SymVal::Bool(eval_ordering(l, r, |a, b| a.lt(b))?),
        BinaryOp::Lte => SymVal::Bool(eval_ordering(l, r, |a, b| a.le(b))?),
        BinaryOp::Gt => SymVal::Bool(eval_ordering(l, r, |a, b| a.gt(b))?),
        BinaryOp::Gte => SymVal::Bool(eval_ordering(l, r, |a, b| a.ge(b))?),
        BinaryOp::Add => SymVal::Int(eval_arithmetic(l, r, |a, b| a + b)?),
        BinaryOp::Sub => SymVal::Int(eval_arithmetic(l, r, |a, b| a - b)?),
    }))
}

fn eval_ordering(
    left: Option<&SymVal>,
    right: Option<&SymVal>,
    op: impl FnOnce(&Int, &Int) -> Bool,
) -> Result<SymBool> {
    if let (Some(left), Some(right)) = (left, right) {
        left.require_same_type(right)?;
    }
    eval_int_binary(left, right, SymVal::as_orderable, SymBool::null, op)
}

fn eval_arithmetic(
    left: Option<&SymVal>,
    right: Option<&SymVal>,
    op: impl FnOnce(&Int, &Int) -> Int,
) -> Result<SymInt> {
    eval_int_binary(left, right, SymVal::as_int, SymInt::null, op)
}

fn eval_eq(left: Option<&SymVal>, right: Option<&SymVal>) -> Result<SymBool> {
    let (Some(left), Some(right)) = (left, right) else {
        return Ok(SymBool::null());
    };
    left.sql_eq(right)
}

// SQL ordering comparisons and arithmetic evaluate to NULL (UNKNOWN) when an operand is NULL.
fn eval_int_binary<T>(
    left: Option<&SymVal>,
    right: Option<&SymVal>,
    operand: fn(&SymVal) -> Result<&SymInt>,
    null: fn() -> Nullable<T>,
    op: impl FnOnce(&Int, &Int) -> T,
) -> Result<Nullable<T>> {
    let left_int = left.map(operand).transpose()?;
    let right_int = right.map(operand).transpose()?;
    let (Some(left_int), Some(right_int)) = (left_int, right_int) else {
        return Ok(null());
    };
    let val = op(&left_int.val, &right_int.val);
    Ok(Nullable { is_null: Bool::or(&[&left_int.is_null, &right_int.is_null]), val })
}

fn coerce_bool(val: Option<&SymVal>) -> Result<SymBool> {
    match val {
        Some(v) => Ok(v.as_bool()?.clone()),
        None => Ok(SymBool::null()),
    }
}

#[cfg(test)]
mod tests;
