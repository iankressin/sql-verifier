use std::cmp::Ordering;

use sqlws_ir::{
    BinaryOp, CellValue, ColumnName, ColumnRef, Decimal, Literal, Numeric, Row, ScalarExpression,
    UnaryOp,
};

use super::world::{Total, WorldError};

// SQL WHERE keeps a row only when its condition is TRUE; FALSE and UNKNOWN (NULL) drop it.
pub(crate) fn passes(
    condition: &ScalarExpression,
    columns: &[ColumnName],
    row: &Row,
) -> Result<bool, WorldError> {
    let value = RowScope { columns, row }.eval(condition)?;
    Ok(truth(value)? == Some(true))
}

#[derive(Clone, Copy)]
struct RowScope<'a> {
    columns: &'a [ColumnName],
    row: &'a Row,
}

impl RowScope<'_> {
    fn eval(self, expression: &ScalarExpression) -> Result<CellValue, WorldError> {
        match expression {
            ScalarExpression::Column(column) => self.cell(column),
            ScalarExpression::Literal(literal) => Ok(literal_value(literal)),
            ScalarExpression::Unary { op, expr } => unary(*op, self.eval(expr)?),
            ScalarExpression::Binary { op, left, right } => {
                binary(*op, &self.eval(left)?, &self.eval(right)?)
            }
        }
    }

    fn cell(self, column: &ColumnRef) -> Result<CellValue, WorldError> {
        self.columns
            .iter()
            .position(|name| *name == column.column)
            .and_then(|index| self.row.cells.get(index))
            .cloned()
            .ok_or_else(|| WorldError::MissingColumn(column.column.clone()))
    }
}

fn literal_value(literal: &Literal) -> CellValue {
    match literal {
        Literal::Null | Literal::TypedNull(_) => CellValue::Null,
        Literal::Int(value) => CellValue::Int(i128::from(*value)),
        Literal::Bool(value) => CellValue::Bool(*value),
        Literal::Text(text) => CellValue::Text(text.clone()),
        Literal::Date(date) => CellValue::Date(*date),
        Literal::Timestamp(timestamp) => CellValue::Timestamp(*timestamp),
        Literal::TimestampTz(timestamp) => CellValue::TimestampTz(*timestamp),
        Literal::Numeric(numeric) => CellValue::Numeric(numeric.clone()),
    }
}

fn unary(op: UnaryOp, value: CellValue) -> Result<CellValue, WorldError> {
    match op {
        // SQL IS NULL and IS NOT NULL are two-valued: they never evaluate to NULL.
        UnaryOp::IsNull => Ok(CellValue::Bool(value.is_null())),
        UnaryOp::IsNotNull => Ok(CellValue::Bool(!value.is_null())),
        UnaryOp::Not => Ok(from_truth(truth(value)?.map(|known| !known))),
        UnaryOp::Neg => negate(value),
    }
}

fn binary(op: BinaryOp, left: &CellValue, right: &CellValue) -> Result<CellValue, WorldError> {
    match op {
        BinaryOp::And => Ok(from_truth(kleene_and(truth(left.clone())?, truth(right.clone())?))),
        BinaryOp::Or => Ok(from_truth(kleene_or(truth(left.clone())?, truth(right.clone())?))),
        BinaryOp::Eq => Ok(from_truth(equals(left, right)?)),
        BinaryOp::Neq => Ok(from_truth(equals(left, right)?.map(|equal| !equal))),
        BinaryOp::Lt => compare(left, right, Ordering::is_lt),
        BinaryOp::Lte => compare(left, right, Ordering::is_le),
        BinaryOp::Gt => compare(left, right, Ordering::is_gt),
        BinaryOp::Gte => compare(left, right, Ordering::is_ge),
        BinaryOp::Add => arithmetic(left, right, Arithmetic::Add),
        BinaryOp::Sub => arithmetic(left, right, Arithmetic::Sub),
    }
}

fn truth(value: CellValue) -> Result<Option<bool>, WorldError> {
    match value {
        CellValue::Null => Ok(None),
        CellValue::Bool(known) => Ok(Some(known)),
        CellValue::Int(_)
        | CellValue::Text(_)
        | CellValue::Date(_)
        | CellValue::Timestamp(_)
        | CellValue::TimestampTz(_)
        | CellValue::Numeric(_)
        | CellValue::Opaque(_) => Err(WorldError::NotBoolean { value }),
    }
}

fn from_truth(truth: Option<bool>) -> CellValue {
    truth.map_or(CellValue::Null, CellValue::Bool)
}

// SQL three-valued (Kleene) logic: FALSE AND UNKNOWN is FALSE, TRUE AND UNKNOWN is UNKNOWN.
fn kleene_and(left: Option<bool>, right: Option<bool>) -> Option<bool> {
    if left == Some(false) || right == Some(false) {
        return Some(false);
    }
    left.zip(right).map(|_| true)
}

// SQL three-valued (Kleene) logic: TRUE OR UNKNOWN is TRUE, FALSE OR UNKNOWN is UNKNOWN.
fn kleene_or(left: Option<bool>, right: Option<bool>) -> Option<bool> {
    if left == Some(true) || right == Some(true) {
        return Some(true);
    }
    left.zip(right).map(|_| false)
}

fn compare(
    left: &CellValue,
    right: &CellValue,
    holds: fn(Ordering) -> bool,
) -> Result<CellValue, WorldError> {
    Ok(from_truth(order(left, right)?.map(holds)))
}

// SQL comparisons with a NULL operand evaluate to UNKNOWN.
fn equals(left: &CellValue, right: &CellValue) -> Result<Option<bool>, WorldError> {
    if left.is_null() || right.is_null() {
        return Ok(None);
    }
    if let Some(ordering) = numeric_order(left, right)? {
        return Ok(Some(ordering.is_eq()));
    }
    if left.sql_type() != right.sql_type() {
        return Err(not_comparable(left, right));
    }
    Ok(Some(left == right))
}

fn order(left: &CellValue, right: &CellValue) -> Result<Option<Ordering>, WorldError> {
    if left.is_null() || right.is_null() {
        return Ok(None);
    }
    if let Some(ordering) = numeric_order(left, right)? {
        return Ok(Some(ordering));
    }
    if left.sql_type() != right.sql_type() || !is_orderable(left) {
        return Err(not_comparable(left, right));
    }
    Ok(Some(left.cmp(right)))
}

// PostgreSQL casts an int operand to numeric when the other operand is numeric.
fn numeric_order(left: &CellValue, right: &CellValue) -> Result<Option<Ordering>, WorldError> {
    if !is_numeric(left) && !is_numeric(right) {
        return Ok(None);
    }
    let (Some(left_number), Some(right_number)) = (Number::of_cell(left)?, Number::of_cell(right)?)
    else {
        return Err(not_comparable(left, right));
    };
    left_number.compare(right_number).map(Some)
}

fn not_comparable(left: &CellValue, right: &CellValue) -> WorldError {
    WorldError::NotComparable { left: Box::new(left.clone()), right: Box::new(right.clone()) }
}

const fn is_numeric(value: &CellValue) -> bool {
    match value {
        CellValue::Numeric(_) => true,
        CellValue::Null
        | CellValue::Int(_)
        | CellValue::Bool(_)
        | CellValue::Text(_)
        | CellValue::Date(_)
        | CellValue::Timestamp(_)
        | CellValue::TimestampTz(_)
        | CellValue::Opaque(_) => false,
    }
}

const fn is_orderable(value: &CellValue) -> bool {
    match value {
        CellValue::Int(_)
        | CellValue::Date(_)
        | CellValue::Timestamp(_)
        | CellValue::TimestampTz(_) => true,
        CellValue::Null
        | CellValue::Bool(_)
        | CellValue::Text(_)
        | CellValue::Numeric(_)
        | CellValue::Opaque(_) => false,
    }
}

fn negate(value: CellValue) -> Result<CellValue, WorldError> {
    match value {
        CellValue::Null => Ok(CellValue::Null),
        CellValue::Int(units) => {
            units.checked_neg().map(CellValue::Int).ok_or(WorldError::Overflow)
        }
        CellValue::Numeric(numeric) => Ok(CellValue::Numeric(numeric.negate())),
        CellValue::Bool(_)
        | CellValue::Text(_)
        | CellValue::Date(_)
        | CellValue::Timestamp(_)
        | CellValue::TimestampTz(_)
        | CellValue::Opaque(_) => Err(WorldError::NotArithmetic { value }),
    }
}

#[derive(Clone, Copy)]
enum Arithmetic {
    Add,
    Sub,
}

impl Arithmetic {
    fn ints(self, left: i128, right: i128) -> Result<i128, WorldError> {
        let result = match self {
            Self::Add => left.checked_add(right),
            Self::Sub => left.checked_sub(right),
        };
        result.ok_or(WorldError::Overflow)
    }

    fn numbers(self, left: Number, right: Number) -> Result<Number, WorldError> {
        match self {
            Self::Add => left.plus(right),
            Self::Sub => left.plus(right.negate()?),
        }
    }
}

// SQL arithmetic with a NULL operand evaluates to NULL.
fn arithmetic(
    left: &CellValue,
    right: &CellValue,
    arithmetic: Arithmetic,
) -> Result<CellValue, WorldError> {
    if left.is_null() || right.is_null() {
        return Ok(CellValue::Null);
    }
    if is_numeric(left) || is_numeric(right) {
        let sum = arithmetic.numbers(arithmetic_number(left)?, arithmetic_number(right)?)?;
        return sum.into_cell();
    }
    arithmetic.ints(arithmetic_int(left)?, arithmetic_int(right)?).map(CellValue::Int)
}

fn arithmetic_number(value: &CellValue) -> Result<Number, WorldError> {
    Number::of_cell(value)?.ok_or_else(|| WorldError::NotArithmetic { value: value.clone() })
}

fn arithmetic_int(value: &CellValue) -> Result<i128, WorldError> {
    match value {
        CellValue::Int(units) => Ok(*units),
        CellValue::Null
        | CellValue::Bool(_)
        | CellValue::Text(_)
        | CellValue::Date(_)
        | CellValue::Timestamp(_)
        | CellValue::TimestampTz(_)
        | CellValue::Numeric(_)
        | CellValue::Opaque(_) => Err(WorldError::NotArithmetic { value: value.clone() }),
    }
}

#[derive(Clone, Copy)]
enum Number {
    NegInfinity,
    Finite(Total),
    Infinity,
    NaN,
}

impl Number {
    fn of_cell(value: &CellValue) -> Result<Option<Self>, WorldError> {
        match value {
            CellValue::Int(units) => Self::of_numeric(&Numeric::Finite(Decimal::from_i128(*units))),
            CellValue::Numeric(numeric) => Self::of_numeric(numeric),
            CellValue::Null
            | CellValue::Bool(_)
            | CellValue::Text(_)
            | CellValue::Date(_)
            | CellValue::Timestamp(_)
            | CellValue::TimestampTz(_)
            | CellValue::Opaque(_) => Ok(None),
        }
    }

    fn of_numeric(numeric: &Numeric) -> Result<Option<Self>, WorldError> {
        Ok(Some(match numeric {
            Numeric::NegInfinity => Self::NegInfinity,
            Numeric::Finite(decimal) => Self::Finite(Total::of_decimal(decimal)?),
            Numeric::Infinity => Self::Infinity,
            Numeric::NaN => Self::NaN,
        }))
    }

    fn into_cell(self) -> Result<CellValue, WorldError> {
        Ok(CellValue::Numeric(match self {
            Self::NegInfinity => Numeric::NegInfinity,
            Self::Finite(total) => Numeric::Finite(total.to_decimal()?),
            Self::Infinity => Numeric::Infinity,
            Self::NaN => Numeric::NaN,
        }))
    }

    // PostgreSQL orders numerics as -Infinity < finite values < Infinity < NaN, with NaN = NaN.
    const fn rank(self) -> u8 {
        match self {
            Self::NegInfinity => 0,
            Self::Finite(_) => 1,
            Self::Infinity => 2,
            Self::NaN => 3,
        }
    }

    fn compare(self, other: Self) -> Result<Ordering, WorldError> {
        if let (Self::Finite(left), Self::Finite(right)) = (self, other) {
            return left.compare(right);
        }
        Ok(self.rank().cmp(&other.rank()))
    }

    // PostgreSQL negation swaps -Infinity and Infinity and leaves NaN unchanged.
    fn negate(self) -> Result<Self, WorldError> {
        match self {
            Self::NegInfinity => Ok(Self::Infinity),
            Self::Finite(total) => total.negate().map(Self::Finite),
            Self::Infinity => Ok(Self::NegInfinity),
            Self::NaN => Ok(Self::NaN),
        }
    }

    fn plus(self, other: Self) -> Result<Self, WorldError> {
        if let (Self::Finite(left), Self::Finite(right)) = (self, other) {
            return left.plus(right).map(Self::Finite);
        }
        Ok(self.special_plus(other))
    }

    // PostgreSQL numeric addition is NaN when either side is NaN or the sides are opposite
    // infinities; otherwise the infinite side wins.
    fn special_plus(self, other: Self) -> Self {
        let either = |kind: Self| self.rank() == kind.rank() || other.rank() == kind.rank();
        if either(Self::NaN) || (either(Self::Infinity) && either(Self::NegInfinity)) {
            return Self::NaN;
        }
        if either(Self::Infinity) {
            return Self::Infinity;
        }
        Self::NegInfinity
    }
}

#[cfg(test)]
mod tests {
    use sqlws_ir::{
        BinaryOp, CellValue, CivilDate, ColumnName, ColumnRef, Date, Literal, Numeric, Row,
        ScalarExpression, Timestamp, UnaryOp,
    };

    use super::passes;
    use crate::shared::world::WorldError;

    fn column(name: &str) -> ScalarExpression {
        ScalarExpression::Column(ColumnRef::unqualified(ColumnName::new(name)))
    }

    const fn literal(value: Literal) -> ScalarExpression {
        ScalarExpression::Literal(value)
    }

    const fn int(value: i64) -> ScalarExpression {
        literal(Literal::Int(value))
    }

    const fn boolean(value: bool) -> ScalarExpression {
        literal(Literal::Bool(value))
    }

    const fn null() -> ScalarExpression {
        literal(Literal::Null)
    }

    fn numeric(text: &str) -> ScalarExpression {
        literal(Literal::Numeric(Numeric::parse_output(text).unwrap()))
    }

    fn text(value: &str) -> ScalarExpression {
        literal(Literal::Text(value.to_owned()))
    }

    fn date(year: i32, month: u8, day: u8) -> ScalarExpression {
        literal(Literal::Date(Date::from_civil(CivilDate::new(year, month, day)).unwrap()))
    }

    fn binary(op: BinaryOp, left: ScalarExpression, right: ScalarExpression) -> ScalarExpression {
        ScalarExpression::Binary { op, left: Box::new(left), right: Box::new(right) }
    }

    fn unary(op: UnaryOp, expr: ScalarExpression) -> ScalarExpression {
        ScalarExpression::Unary { op, expr: Box::new(expr) }
    }

    fn not(expr: ScalarExpression) -> ScalarExpression {
        unary(UnaryOp::Not, expr)
    }

    fn eq(left: ScalarExpression, right: ScalarExpression) -> ScalarExpression {
        binary(BinaryOp::Eq, left, right)
    }

    fn lt(left: ScalarExpression, right: ScalarExpression) -> ScalarExpression {
        binary(BinaryOp::Lt, left, right)
    }

    fn passes_alone(condition: &ScalarExpression) -> Result<bool, WorldError> {
        passes(condition, &[], &Row::default())
    }

    fn passes_over(
        condition: &ScalarExpression,
        names: &[&str],
        cells: Vec<CellValue>,
    ) -> Result<bool, WorldError> {
        let columns: Vec<ColumnName> = names.iter().copied().map(ColumnName::new).collect();
        passes(condition, &columns, &Row { cells })
    }

    #[test]
    fn kleene_logic() {
        let and = |l, r| binary(BinaryOp::And, l, r);
        let or = |l, r| binary(BinaryOp::Or, l, r);
        assert_eq!(passes_alone(&not(and(null(), boolean(false)))), Ok(true));
        assert_eq!(passes_alone(&not(and(null(), boolean(true)))), Ok(false));
        assert_eq!(passes_alone(&or(null(), boolean(true))), Ok(true));
        assert_eq!(passes_alone(&not(or(null(), boolean(false)))), Ok(false));
        assert_eq!(
            passes_alone(&and(int(1), boolean(true))),
            Err(WorldError::NotBoolean { value: CellValue::Int(1) })
        );
    }

    #[test]
    fn null_comparisons_are_unknown() {
        let over_null =
            |condition: &ScalarExpression| passes_over(condition, &["a"], vec![CellValue::Null]);
        assert_eq!(over_null(&eq(column("a"), int(1))), Ok(false));
        assert_eq!(over_null(&not(eq(column("a"), int(1)))), Ok(false));
        assert_eq!(over_null(&unary(UnaryOp::IsNull, column("a"))), Ok(true));
        assert_eq!(over_null(&unary(UnaryOp::IsNotNull, column("a"))), Ok(false));
        let plus_one = binary(BinaryOp::Add, column("a"), int(1));
        assert_eq!(over_null(&unary(UnaryOp::IsNull, plus_one)), Ok(true));
    }

    #[test]
    fn numbers_promote_and_order_like_postgres() {
        assert_eq!(passes_alone(&eq(int(2), numeric("2.0"))), Ok(true));
        assert_eq!(passes_alone(&lt(numeric("-Infinity"), int(-5))), Ok(true));
        assert_eq!(passes_alone(&lt(numeric("Infinity"), numeric("NaN"))), Ok(true));
        assert_eq!(passes_alone(&eq(numeric("NaN"), numeric("NaN"))), Ok(true));
        let nan_above_infinity = binary(BinaryOp::Gt, numeric("NaN"), numeric("Infinity"));
        assert_eq!(passes_alone(&nan_above_infinity), Ok(true));
        assert_eq!(passes_alone(&lt(int(1), numeric("1.5"))), Ok(true));
    }

    #[test]
    fn numeric_arithmetic_keeps_specials() {
        let add = |l, r| binary(BinaryOp::Add, l, r);
        let sub = |l, r| binary(BinaryOp::Sub, l, r);
        let opposite = add(numeric("Infinity"), numeric("-Infinity"));
        assert_eq!(passes_alone(&eq(opposite, numeric("NaN"))), Ok(true));
        let minus_one = sub(numeric("Infinity"), int(1));
        assert_eq!(passes_alone(&eq(minus_one, numeric("Infinity"))), Ok(true));
        assert_eq!(passes_alone(&eq(add(numeric("1.5"), int(1)), numeric("2.5"))), Ok(true));
        let negated = unary(UnaryOp::Neg, column("a"));
        assert_eq!(passes_over(&eq(negated, int(-3)), &["a"], vec![CellValue::Int(3)]), Ok(true));
    }

    #[test]
    fn int_arithmetic_reports_overflow() {
        let condition = eq(binary(BinaryOp::Add, column("a"), int(1)), int(0));
        assert_eq!(
            passes_over(&condition, &["a"], vec![CellValue::Int(i128::MAX)]),
            Err(WorldError::Overflow)
        );
    }

    #[test]
    fn temporal_values_compare_within_their_type() {
        assert_eq!(passes_alone(&lt(date(2024, 1, 1), date(2024, 1, 2))), Ok(true));
        let epoch = Timestamp::from_micros(0).unwrap();
        let mixed = lt(literal(Literal::Timestamp(epoch)), literal(Literal::TimestampTz(epoch)));
        assert_eq!(
            passes_alone(&mixed),
            Err(WorldError::NotComparable {
                left: Box::new(CellValue::Timestamp(epoch)),
                right: Box::new(CellValue::TimestampTz(epoch)),
            })
        );
    }

    #[test]
    fn text_bool_and_opaque_compare_for_equality_only() {
        assert_eq!(passes_alone(&eq(text("a"), text("a"))), Ok(true));
        assert_eq!(
            passes_alone(&lt(text("a"), text("b"))),
            Err(WorldError::NotComparable {
                left: Box::new(CellValue::Text("a".to_owned())),
                right: Box::new(CellValue::Text("b".to_owned())),
            })
        );
        assert_eq!(passes_alone(&eq(boolean(true), boolean(true))), Ok(true));
        let opaque = || CellValue::Opaque("v0".to_owned());
        let over_opaque = |condition: &ScalarExpression| {
            passes_over(condition, &["a", "b"], vec![opaque(), opaque()])
        };
        assert_eq!(over_opaque(&eq(column("a"), column("b"))), Ok(true));
        assert_eq!(
            over_opaque(&lt(column("a"), column("b"))),
            Err(WorldError::NotComparable { left: Box::new(opaque()), right: Box::new(opaque()) })
        );
    }

    #[test]
    fn a_condition_that_reads_no_column_needs_no_cells() {
        assert_eq!(passes_alone(&eq(int(1), int(1))), Ok(true));
        assert_eq!(passes_alone(&boolean(false)), Ok(false));
        assert_eq!(passes_alone(&null()), Ok(false));
        assert_eq!(passes_alone(&binary(BinaryOp::Neq, null(), null())), Ok(false));
    }

    #[test]
    fn missing_column_is_an_error() {
        assert_eq!(
            passes_over(&eq(column("zz"), int(1)), &["a"], vec![CellValue::Int(1)]),
            Err(WorldError::MissingColumn(ColumnName::new("zz")))
        );
    }
}
