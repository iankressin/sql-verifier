use std::cmp::Ordering;
use std::collections::BTreeMap;

use sqlws_ir::{CellValue, ColumnName, Decimal, Numeric, Row, TableInstance, TableName};

#[derive(Debug, Clone, Copy)]
pub struct World<'a> {
    subject: &'a TableInstance,
    tables: &'a BTreeMap<TableName, TableInstance>,
}

impl<'a> World<'a> {
    #[must_use]
    pub const fn new(
        subject: &'a TableInstance,
        tables: &'a BTreeMap<TableName, TableInstance>,
    ) -> Self {
        Self { subject, tables }
    }

    #[must_use]
    pub const fn subject(&self) -> &'a TableInstance {
        self.subject
    }

    /// # Errors
    /// Returns [`WorldError::MissingTable`] when the world holds no table of that name.
    pub fn table(&self, name: &TableName) -> Result<&'a TableInstance, WorldError> {
        self.tables.get(name).ok_or_else(|| WorldError::MissingTable(name.clone()))
    }
}

#[derive(Debug, Clone, Eq, PartialEq, thiserror::Error)]
pub enum WorldError {
    #[error("the world holds no table `{0}`")]
    MissingTable(TableName),
    #[error("the rows hold no column `{0}`")]
    MissingColumn(ColumnName),
    #[error("column `{column}` holds {value:?}, which cannot be summed")]
    NotSummable { column: ColumnName, value: CellValue },
    #[error("column `{column}` holds NaN or an infinity, which has no exact sum")]
    NonFinite { column: ColumnName },
    #[error("the exact sum overflows")]
    Overflow,
    #[error("cannot compare {left:?} with {right:?}")]
    NotComparable { left: CellValue, right: CellValue },
    #[error("cannot do arithmetic on {value:?}")]
    NotArithmetic { value: CellValue },
    #[error("{value:?} is not a boolean")]
    NotBoolean { value: CellValue },
}

pub(crate) fn cells<'a>(
    rows: &'a TableInstance,
    column: &ColumnName,
) -> Result<Vec<&'a CellValue>, WorldError> {
    let index = column_index(rows, column)?;
    rows.rows.iter().map(|row| cell(row, index, column)).collect()
}

pub(crate) fn key_rows<'a>(
    rows: &'a TableInstance,
    columns: &[ColumnName],
) -> Result<Vec<Vec<&'a CellValue>>, WorldError> {
    let indexes = columns
        .iter()
        .map(|column| Ok((column_index(rows, column)?, column)))
        .collect::<Result<Vec<_>, WorldError>>()?;
    rows.rows
        .iter()
        .map(|row| indexes.iter().map(|&(index, column)| cell(row, index, column)).collect())
        .collect()
}

fn column_index(rows: &TableInstance, column: &ColumnName) -> Result<usize, WorldError> {
    rows.column_index(column).ok_or_else(|| WorldError::MissingColumn(column.clone()))
}

fn cell<'a>(row: &'a Row, index: usize, column: &ColumnName) -> Result<&'a CellValue, WorldError> {
    row.cells.get(index).ok_or_else(|| WorldError::MissingColumn(column.clone()))
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Total {
    units: i128,
    scale: u32,
}

impl Total {
    pub(crate) const ZERO: Self = Self { units: 0, scale: 0 };
    pub(crate) const ONE: Self = Self { units: 1, scale: 0 };

    pub(crate) fn compare(self, other: Self) -> Result<Ordering, WorldError> {
        let scale = self.scale.max(other.scale);
        Ok(self.units_at_scale(scale)?.cmp(&other.units_at_scale(scale)?))
    }

    pub(crate) fn of_decimal(decimal: &Decimal) -> Result<Self, WorldError> {
        let (numerator, denominator) = decimal.to_rational_parts();
        let units = numerator.parse::<i128>().map_err(|_| WorldError::Overflow)?;
        let digits = denominator.len().checked_sub(1).ok_or(WorldError::Overflow)?;
        let scale = u32::try_from(digits).map_err(|_| WorldError::Overflow)?;
        Ok(Self { units, scale })
    }

    fn units_at_scale(self, scale: u32) -> Result<i128, WorldError> {
        let extra_digits = scale.checked_sub(self.scale).ok_or(WorldError::Overflow)?;
        let factor = 10_i128.checked_pow(extra_digits).ok_or(WorldError::Overflow)?;
        self.units.checked_mul(factor).ok_or(WorldError::Overflow)
    }

    pub(crate) fn plus(self, other: Self) -> Result<Self, WorldError> {
        let scale = self.scale.max(other.scale);
        let units = self.units_at_scale(scale)?.checked_add(other.units_at_scale(scale)?);
        Ok(Self { units: units.ok_or(WorldError::Overflow)?, scale })
    }

    pub(crate) fn to_decimal(self) -> Result<Decimal, WorldError> {
        let digits = self.units.unsigned_abs().to_string();
        let length = i64::try_from(digits.len()).map_err(|_| WorldError::Overflow)?;
        let exponent = length - i64::from(self.scale);
        Decimal::from_parts(self.units.is_negative(), &digits, exponent)
            .map_err(|_| WorldError::Overflow)
    }
}

pub(crate) fn count(rows: &TableInstance) -> Result<Total, WorldError> {
    let units = i128::try_from(rows.rows.len()).map_err(|_| WorldError::Overflow)?;
    Ok(Total { units, scale: 0 })
}

pub(crate) fn sum(rows: &TableInstance, column: &ColumnName) -> Result<Total, WorldError> {
    summands(rows, column)?.into_iter().try_fold(Total::ZERO, |total, addend| {
        addend.map_or(Ok(total), |addend| total.plus(addend))
    })
}

pub(crate) fn summands(
    rows: &TableInstance,
    column: &ColumnName,
) -> Result<Vec<Option<Total>>, WorldError> {
    cells(rows, column)?.into_iter().map(|cell| summand(cell, column)).collect()
}

fn summand(cell: &CellValue, column: &ColumnName) -> Result<Option<Total>, WorldError> {
    match cell {
        CellValue::Null => Ok(None),
        CellValue::Int(units) => Ok(Some(Total { units: *units, scale: 0 })),
        CellValue::Numeric(Numeric::Finite(decimal)) => Total::of_decimal(decimal).map(Some),
        CellValue::Numeric(Numeric::NegInfinity | Numeric::Infinity | Numeric::NaN) => {
            Err(WorldError::NonFinite { column: column.clone() })
        }
        CellValue::Bool(_)
        | CellValue::Text(_)
        | CellValue::Date(_)
        | CellValue::Timestamp(_)
        | CellValue::TimestampTz(_)
        | CellValue::Opaque(_) => {
            Err(WorldError::NotSummable { column: column.clone(), value: cell.clone() })
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cmp::Ordering;
    use std::collections::BTreeMap;

    use sqlws_ir::{CellValue, ColumnName, Decimal, Row, TableInstance, TableName};

    use super::{Total, World, WorldError, count, summands};

    fn decimal(text: &str) -> Decimal {
        Decimal::from_plain_str(text).unwrap()
    }

    fn total(text: &str) -> Total {
        Total::of_decimal(&decimal(text)).unwrap()
    }

    #[test]
    fn count_reads_rows() {
        let row = |value: Option<i128>| Row {
            cells: vec![value.map_or(CellValue::Null, CellValue::Int)],
        };
        let columns = vec![ColumnName::new("a")];
        let three = TableInstance {
            columns: columns.clone(),
            rows: vec![row(Some(1)), row(None), row(Some(1))],
        };
        let empty = TableInstance { columns, rows: Vec::new() };

        assert_eq!(count(&three).unwrap().compare(total("3")), Ok(Ordering::Equal));
        assert_eq!(count(&empty).unwrap().compare(total("0")), Ok(Ordering::Equal));
    }

    #[test]
    fn summands_checks_column_even_when_empty() {
        let row = |value: Option<i128>| Row {
            cells: vec![value.map_or(CellValue::Null, CellValue::Int)],
        };
        let columns = vec![ColumnName::new("a")];
        let empty = TableInstance { columns: columns.clone(), rows: Vec::new() };
        let rows = TableInstance { columns, rows: vec![row(Some(2)), row(None), row(Some(-1))] };
        let as_decimals = |totals: Vec<Option<Total>>| -> Vec<Option<Decimal>> {
            totals.into_iter().map(|total| total.map(|total| total.to_decimal().unwrap())).collect()
        };

        assert_eq!(
            summands(&empty, &ColumnName::new("zz")).err(),
            Some(WorldError::MissingColumn(ColumnName::new("zz")))
        );
        assert_eq!(summands(&empty, &ColumnName::new("a")).unwrap().len(), 0);
        assert_eq!(
            as_decimals(summands(&rows, &ColumnName::new("a")).unwrap()),
            vec![Some(decimal("2")), None, Some(decimal("-1"))]
        );
    }

    #[test]
    fn world_reports_a_missing_table() {
        let subject = TableInstance::default();
        let tables = BTreeMap::new();
        let world = World::new(&subject, &tables);
        assert_eq!(
            world.table(&TableName::public("nope")),
            Err(WorldError::MissingTable(TableName::public("nope")))
        );
    }

    #[test]
    fn world_reads_only_the_exact_table_name() {
        let subject = TableInstance::default();
        let billing = TableName::qualified("billing", "orders");
        let tables = BTreeMap::from([(billing.clone(), TableInstance::default())]);
        let world = World::new(&subject, &tables);
        assert_eq!(world.table(&billing), Ok(&TableInstance::default()));
        assert_eq!(
            world.table(&TableName::public("orders")),
            Err(WorldError::MissingTable(TableName::public("orders")))
        );
        assert_eq!(world.subject(), &subject);
    }

    #[test]
    fn total_turns_back_into_the_same_decimal() {
        for text in ["0", "7", "12.5", "-0.005", "-1200", "170141183460469231731687303715884105727"]
        {
            assert_eq!(total(text).to_decimal(), Ok(decimal(text)), "{text}");
        }
    }

    #[test]
    fn total_plus_is_exact_across_scales() {
        assert_eq!(total("1.25").plus(total("-0.5")).unwrap().to_decimal(), Ok(decimal("0.75")));
        assert_eq!(total("0.1").plus(total("-0.10")).unwrap().to_decimal(), Ok(decimal("0")));
        let largest = total("170141183460469231731687303715884105727");
        assert_eq!(largest.plus(total("1")).err(), Some(WorldError::Overflow));
    }
}
