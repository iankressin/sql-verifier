use std::collections::BTreeMap;

use sqlws_ir::{CellValue, ColumnName, Row, TableInstance, TableName};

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

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use sqlws_ir::{TableInstance, TableName};

    use super::{World, WorldError};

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
}
