use std::collections::BTreeMap;

use sqlws_ir::{
    Catalog, CellValue, ColumnDef, ColumnName, Row, SqlType, TableInstance, TableName, TableSchema,
};

use crate::call::Call;

#[derive(Debug, Clone, Eq, PartialEq, Ord, PartialOrd)]
pub struct ExampleTable {
    pub name: TableName,
    pub columns: Vec<ColumnDef>,
    pub rows: Vec<Row>,
}

impl ExampleTable {
    #[must_use]
    pub fn public(name: &str, columns: &[(&str, SqlType)], rows: Vec<Vec<CellValue>>) -> Self {
        Self {
            name: TableName::public(name),
            columns: columns.iter().map(|&(column, ty)| nullable_column(column, ty)).collect(),
            rows: rows.into_iter().map(|cells| Row { cells }).collect(),
        }
    }

    fn schema(&self) -> TableSchema {
        TableSchema { columns: self.columns.clone() }
    }

    fn instance(&self) -> TableInstance {
        TableInstance {
            columns: self.columns.iter().map(|column| column.name.clone()).collect(),
            rows: self.rows.clone(),
        }
    }
}

fn nullable_column(name: &str, ty: SqlType) -> ColumnDef {
    ColumnDef { name: ColumnName::new(name), ty, nullable: true, numeric_typmod: None }
}

#[derive(Debug, Clone, Eq, PartialEq, Ord, PartialOrd)]
pub struct Example {
    pub name: &'static str,
    pub tables: Vec<ExampleTable>,
    pub subject: TableName,
    pub call: Call,
    pub holds: bool,
}

impl Example {
    #[must_use]
    pub fn catalog(&self) -> Catalog {
        let tables = self.tables.iter().map(|table| (table.name.clone(), table.schema()));
        Catalog { tables: tables.collect() }
    }

    #[must_use]
    pub fn dataset(&self) -> BTreeMap<TableName, TableInstance> {
        self.tables.iter().map(|table| (table.name.clone(), table.instance())).collect()
    }
}

#[cfg(test)]
mod tests {
    use sqlws_ir::{
        CellValue, ColumnDef, ColumnName, LawName, Row, SqlType, TableInstance, TableName,
    };

    use super::{Example, ExampleTable};
    use crate::call::{Call, Value};

    fn null_cell() -> Example {
        Example {
            name: "null_cell",
            tables: vec![ExampleTable::public(
                "t",
                &[("a", SqlType::Int)],
                vec![vec![CellValue::Int(1)], vec![CellValue::Null]],
            )],
            subject: TableName::public("t"),
            call: Call::new(LawName::new("not_null")).with("column", Value::column("a")),
            holds: false,
        }
    }

    #[test]
    fn example_builds_its_catalog_and_dataset() {
        let example = null_cell();
        let a = ColumnName::new("a");

        let catalog = example.catalog();
        let schema = catalog.table(&TableName::public("t"));
        assert_eq!(
            schema.and_then(|schema| schema.column(&a)),
            Some(&ColumnDef {
                name: a.clone(),
                ty: SqlType::Int,
                nullable: true,
                numeric_typmod: None
            })
        );
        assert_eq!(catalog.tables.len(), 1);

        let dataset = example.dataset();
        let expected = TableInstance {
            columns: vec![a],
            rows: vec![
                Row { cells: vec![CellValue::Int(1)] },
                Row { cells: vec![CellValue::Null] },
            ],
        };
        assert_eq!(dataset.get(&TableName::public("t")), Some(&expected));
        assert_eq!(dataset.len(), 1);
    }

    #[test]
    fn example_keeps_an_empty_table_and_duplicate_rows() {
        let duplicate = vec![CellValue::Int(1)];
        let example = Example {
            tables: vec![
                ExampleTable::public("empty", &[("a", SqlType::Int)], Vec::new()),
                ExampleTable::public(
                    "t",
                    &[("a", SqlType::Int)],
                    vec![duplicate.clone(), duplicate],
                ),
            ],
            ..null_cell()
        };

        let dataset = example.dataset();
        let rows = |name: &str| dataset.get(&TableName::public(name)).map(|table| table.rows.len());
        assert_eq!(rows("empty"), Some(0));
        assert_eq!(rows("t"), Some(2));
        assert_eq!(example.catalog().tables.len(), 2);
    }
}
