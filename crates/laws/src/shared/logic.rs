//! Two-valued predicates over SQL's three-valued comparisons.

use sqlws_ir::{BinaryOp, Literal, ScalarExpression, UnaryOp};

/// A condition that is never `NULL`: the only kind of condition a filter or a join takes.
///
/// A comparison such as [`eq`] is three-valued, so it reaches a
/// [`Relation`](crate::Relation) builder only through [`is_true`] or [`is_false`]:
///
/// ```
/// use sqlws_ir::{ColumnName, IrError};
/// use sqlws_laws::Relation;
/// use sqlws_laws::shared::logic::*;
///
/// fn keep_equal(relation: Relation<'_>) -> Result<Relation<'_>, IrError> {
///     let a = relation.col(&ColumnName::new("a"))?;
///     let b = relation.col(&ColumnName::new("b"))?;
///     relation.filter(is_true(eq(a, b)))
/// }
/// ```
///
/// A bare comparison does not compile:
///
/// ```compile_fail,E0308
/// use sqlws_ir::{ColumnName, IrError};
/// use sqlws_laws::Relation;
/// use sqlws_laws::shared::logic::*;
///
/// fn keep_equal(relation: Relation<'_>) -> Result<Relation<'_>, IrError> {
///     let a = relation.col(&ColumnName::new("a"))?;
///     let b = relation.col(&ColumnName::new("b"))?;
///     relation.filter(eq(a, b))
/// }
/// ```
#[derive(Debug, Clone, Eq, PartialEq, Ord, PartialOrd)]
pub struct TwoValued(ScalarExpression);

impl TwoValued {
    #[must_use]
    pub fn into_expression(self) -> ScalarExpression {
        self.0
    }
}

#[must_use]
pub fn same(a: ScalarExpression, b: ScalarExpression) -> TwoValued {
    // SQL 3-valued logic: `a = b` is UNKNOWN when either side is NULL, so equal values need two
    // non-NULL sides, and two NULLs are the same only through IS NULL.
    let both_present = all([is_not_null(a.clone()), is_not_null(b.clone())]);
    let equal = TwoValued(binary(BinaryOp::And, both_present.0, eq(a.clone(), b.clone())));
    let both_null = all([is_null(a), is_null(b)]);
    any([equal, both_null])
}

#[must_use]
pub fn is_true(p: ScalarExpression) -> TwoValued {
    // SQL 3-valued logic: FALSE AND UNKNOWN is FALSE, so the IS NOT NULL guard turns UNKNOWN into
    // FALSE.
    TwoValued(binary(BinaryOp::And, unary(UnaryOp::IsNotNull, p.clone()), p))
}

#[must_use]
pub fn is_false(p: ScalarExpression) -> TwoValued {
    TwoValued(binary(BinaryOp::And, unary(UnaryOp::IsNotNull, p.clone()), unary(UnaryOp::Not, p)))
}

#[must_use]
pub fn is_null(p: ScalarExpression) -> TwoValued {
    TwoValued(unary(UnaryOp::IsNull, p))
}

#[must_use]
pub fn is_not_null(p: ScalarExpression) -> TwoValued {
    TwoValued(unary(UnaryOp::IsNotNull, p))
}

#[must_use]
pub fn all(parts: impl IntoIterator<Item = TwoValued>) -> TwoValued {
    joined(BinaryOp::And, parts, always())
}

#[must_use]
pub fn any(parts: impl IntoIterator<Item = TwoValued>) -> TwoValued {
    joined(BinaryOp::Or, parts, TwoValued(boolean(false)))
}

#[must_use]
pub fn not(p: TwoValued) -> TwoValued {
    TwoValued(unary(UnaryOp::Not, p.0))
}

#[must_use]
pub fn always() -> TwoValued {
    TwoValued(boolean(true))
}

#[must_use]
pub fn eq(a: ScalarExpression, b: ScalarExpression) -> ScalarExpression {
    binary(BinaryOp::Eq, a, b)
}

#[must_use]
pub fn neq(a: ScalarExpression, b: ScalarExpression) -> ScalarExpression {
    binary(BinaryOp::Neq, a, b)
}

#[must_use]
pub fn lt(a: ScalarExpression, b: ScalarExpression) -> ScalarExpression {
    binary(BinaryOp::Lt, a, b)
}

#[must_use]
pub fn gt(a: ScalarExpression, b: ScalarExpression) -> ScalarExpression {
    binary(BinaryOp::Gt, a, b)
}

#[must_use]
pub fn int(value: i64) -> ScalarExpression {
    ScalarExpression::Literal(Literal::Int(value))
}

fn joined(
    op: BinaryOp,
    parts: impl IntoIterator<Item = TwoValued>,
    of_nothing: TwoValued,
) -> TwoValued {
    parts
        .into_iter()
        .map(TwoValued::into_expression)
        .reduce(|left, right| binary(op, left, right))
        .map_or(of_nothing, TwoValued)
}

const fn boolean(value: bool) -> ScalarExpression {
    ScalarExpression::Literal(Literal::Bool(value))
}

fn unary(op: UnaryOp, expr: ScalarExpression) -> ScalarExpression {
    ScalarExpression::Unary { op, expr: Box::new(expr) }
}

fn binary(op: BinaryOp, left: ScalarExpression, right: ScalarExpression) -> ScalarExpression {
    ScalarExpression::Binary { op, left: Box::new(left), right: Box::new(right) }
}

#[cfg(test)]
mod tests {
    use sqlws_ir::{ColumnName, ColumnRef, Literal, ScalarExpression, SqlType, TableName};

    use super::{all, always, any, eq, gt, int, is_false, is_not_null, is_null, is_true, lt, neq};
    use super::{not, same};
    use crate::relation::Relation;
    use crate::testing::public_catalog;

    fn column(name: &str) -> ScalarExpression {
        ScalarExpression::Column(ColumnRef::unqualified(ColumnName::new(name)))
    }

    #[test]
    fn all_of_nothing_is_true_and_any_of_nothing_is_false() {
        assert_eq!(all([]).into_expression(), ScalarExpression::Literal(Literal::Bool(true)));
        assert_eq!(any([]).into_expression(), ScalarExpression::Literal(Literal::Bool(false)));
    }

    #[test]
    fn not_of_a_comparison_still_validates() {
        let catalog = public_catalog(&[("t", &[("a", SqlType::Int), ("b", SqlType::Int)])]);
        let r = Relation::from_table(&catalog, &TableName::public("t")).unwrap();
        let (a, b) = (r.col(&ColumnName::new("a")).unwrap(), r.col(&ColumnName::new("b")).unwrap());

        let kept = r.clone().filter(not(is_true(eq(a, b)))).unwrap();

        assert_eq!(kept.columns(), r.columns());
    }

    #[test]
    fn predicates_have_the_shapes_the_rules_name() {
        let (a, b) = (column("a"), column("b"));
        let shape = |predicate: super::TwoValued| predicate.into_expression().to_string();

        assert_eq!(
            shape(same(a.clone(), b.clone())),
            "(((a IS NOT NULL) AND (b IS NOT NULL)) AND (a = b)) OR ((a IS NULL) AND (b IS NULL))"
        );
        assert_eq!(shape(is_true(eq(a.clone(), b.clone()))), "((a = b) IS NOT NULL) AND (a = b)");
        assert_eq!(
            shape(is_false(lt(a.clone(), b.clone()))),
            "((a < b) IS NOT NULL) AND (NOT (a < b))"
        );
        assert_eq!(shape(is_true(neq(a.clone(), int(1)))), "((a != 1) IS NOT NULL) AND (a != 1)");
        assert_eq!(shape(is_true(gt(a.clone(), int(1)))), "((a > 1) IS NOT NULL) AND (a > 1)");
        assert_eq!(shape(is_not_null(a.clone())), "a IS NOT NULL");
        assert_eq!(shape(not(is_null(a.clone()))), "NOT (a IS NULL)");
        assert_eq!(shape(all([is_null(a.clone())])), "a IS NULL");
        assert_eq!(
            shape(any([is_null(a.clone()), is_null(b.clone()), always()])),
            "((a IS NULL) OR (b IS NULL)) OR TRUE"
        );
    }
}
