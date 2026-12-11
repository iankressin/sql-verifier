use std::collections::{BTreeMap, BTreeSet};

use sqlws_ir::{ColumnName, LawName, RelationName, SchemaName};

use crate::host::TableRef;
use crate::law::LawError;

#[derive(Debug, Clone, Eq, PartialEq, Ord, PartialOrd)]
pub enum Value {
    Table(RelationName),
    Schema(SchemaName),
    Column(ColumnName),
    Columns(Vec<ColumnName>),
    Flag(bool),
    Pairs(Vec<(ColumnName, ColumnName)>),
}

impl Value {
    #[must_use]
    pub fn table(name: &str) -> Self {
        Self::Table(RelationName::new(name))
    }

    #[must_use]
    pub fn schema(name: &str) -> Self {
        Self::Schema(SchemaName::new(name))
    }

    #[must_use]
    pub fn column(name: &str) -> Self {
        Self::Column(ColumnName::new(name))
    }

    #[must_use]
    pub fn columns(names: &[&str]) -> Self {
        Self::Columns(names.iter().copied().map(ColumnName::new).collect())
    }

    #[must_use]
    pub fn pairs(pairs: &[(&str, &str)]) -> Self {
        Self::Pairs(
            pairs
                .iter()
                .map(|&(input, output)| (ColumnName::new(input), ColumnName::new(output)))
                .collect(),
        )
    }
}

#[derive(Debug, Clone, Eq, PartialEq, Ord, PartialOrd)]
pub struct Call {
    law: LawName,
    values: BTreeMap<String, Value>,
}

impl Call {
    #[must_use]
    pub fn new(law: LawName) -> Self {
        Self { law, values: BTreeMap::new() }
    }

    #[must_use]
    pub fn with(mut self, field: &str, value: Value) -> Self {
        self.values.insert(field.to_owned(), value);
        self
    }

    #[must_use]
    pub const fn law(&self) -> &LawName {
        &self.law
    }

    #[must_use]
    pub fn get(&self, field: &str) -> Option<&Value> {
        self.values.get(field)
    }

    pub fn fields(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.values.iter().map(|(field, value)| (field.as_str(), value))
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Args<'a> {
    call: &'a Call,
    read: BTreeSet<&'a str>,
}

impl<'a> Args<'a> {
    pub(crate) const fn new(call: &'a Call) -> Self {
        Self { call, read: BTreeSet::new() }
    }

    pub(crate) fn mark_read(&mut self, field: &'static str) {
        self.read.insert(field);
    }

    pub(crate) fn first_unread(&self) -> Option<&'a str> {
        self.call.fields().map(|(field, _)| field).find(|field| !self.read.contains(field))
    }

    pub(crate) fn column(&mut self, field: &'static str) -> Result<ColumnName, LawError> {
        let value = self.required(field)?;
        let Value::Column(column) = value else {
            return Err(self.wrong_kind(field, "a column"));
        };
        Ok(column.clone())
    }

    pub(crate) fn optional_column(
        &mut self,
        field: &'static str,
    ) -> Result<Option<ColumnName>, LawError> {
        let Some(value) = self.optional(field) else {
            return Ok(None);
        };
        let Value::Column(column) = value else {
            return Err(self.wrong_kind(field, "a column"));
        };
        Ok(Some(column.clone()))
    }

    pub(crate) fn columns(&mut self, field: &'static str) -> Result<Vec<ColumnName>, LawError> {
        let value = self.required(field)?;
        let Value::Columns(columns) = value else {
            return Err(self.wrong_kind(field, "a column list"));
        };
        Ok(columns.clone())
    }

    pub(crate) fn optional_columns(
        &mut self,
        field: &'static str,
    ) -> Result<Vec<ColumnName>, LawError> {
        let Some(value) = self.optional(field) else {
            return Ok(Vec::new());
        };
        let Value::Columns(columns) = value else {
            return Err(self.wrong_kind(field, "a column list"));
        };
        Ok(columns.clone())
    }

    pub(crate) fn flag(&mut self, field: &'static str) -> Result<bool, LawError> {
        let Some(value) = self.optional(field) else {
            return Ok(false);
        };
        let Value::Flag(set) = value else {
            return Err(self.wrong_kind(field, "true or false"));
        };
        Ok(*set)
    }

    pub(crate) fn key_map(
        &mut self,
        field: &'static str,
    ) -> Result<Vec<(ColumnName, ColumnName)>, LawError> {
        let Some(value) = self.optional(field) else {
            return Ok(Vec::new());
        };
        let Value::Pairs(pairs) = value else {
            return Err(self.wrong_kind(field, "a key map"));
        };
        Ok(pairs.clone())
    }

    pub(crate) fn table(
        &mut self,
        table: &'static str,
        schema: &'static str,
    ) -> Result<TableRef, LawError> {
        let Value::Table(name) = self.required(table)? else {
            return Err(self.wrong_kind(table, "a table"));
        };
        let Some(value) = self.optional(schema) else {
            return Ok(TableRef { schema: None, name: name.clone() });
        };
        let Value::Schema(schema_name) = value else {
            return Err(self.wrong_kind(schema, "a schema"));
        };
        Ok(TableRef { schema: Some(schema_name.clone()), name: name.clone() })
    }

    fn optional(&mut self, field: &'static str) -> Option<&'a Value> {
        let value = self.call.get(field)?;
        self.mark_read(field);
        Some(value)
    }

    fn required(&mut self, field: &'static str) -> Result<&'a Value, LawError> {
        self.optional(field)
            .ok_or_else(|| LawError::MissingField { law: self.call.law().clone(), field })
    }

    fn wrong_kind(&self, field: &'static str, expected: &'static str) -> LawError {
        LawError::WrongKind { law: self.call.law().clone(), field, expected }
    }
}

#[cfg(test)]
mod tests {
    use sqlws_ir::{ColumnName, LawName, RelationName, SchemaName};

    use super::{Args, Call, Value};
    use crate::law::LawError;

    #[test]
    fn call_keeps_named_values() {
        let call = Call::new(LawName::new("unique")).with("columns", Value::columns(&["a", "b"]));
        assert_eq!(
            call.get("columns"),
            Some(&Value::Columns(vec![ColumnName::new("a"), ColumnName::new("b")]))
        );
        assert_eq!(call.get("x"), None);
        assert_eq!(call.law(), &LawName::new("unique"));
    }

    #[test]
    fn value_constructors_build_their_kind() {
        assert_eq!(Value::table("t"), Value::Table(RelationName::new("t")));
        assert_eq!(Value::schema("billing"), Value::Schema(SchemaName::new("billing")));
        assert_eq!(Value::column("a"), Value::Column(ColumnName::new("a")));
        assert_eq!(Value::columns(&[]), Value::Columns(Vec::new()));
        assert_eq!(
            Value::pairs(&[("a", "x")]),
            Value::Pairs(vec![(ColumnName::new("a"), ColumnName::new("x"))])
        );
    }

    #[test]
    fn with_replaces_a_field_given_twice() {
        let call = Call::new(LawName::new("not_null"))
            .with("column", Value::column("a"))
            .with("column", Value::column("b"));
        let fields: Vec<_> = call.fields().collect();
        assert_eq!(fields, [("column", &Value::column("b"))]);
    }

    #[test]
    fn optional_column_reads_a_column_or_nothing() {
        let law = LawName::new("law");
        let absent = Call::new(law.clone());
        assert_eq!(Args::new(&absent).optional_column("output_column"), Ok(None));

        let column = Call::new(law.clone()).with("output_column", Value::column("b"));
        let mut args = Args::new(&column);
        assert_eq!(args.optional_column("output_column"), Ok(Some(ColumnName::new("b"))));
        assert_eq!(args.first_unread(), None);

        let flag = Call::new(law.clone()).with("output_column", Value::Flag(true));
        assert_eq!(
            Args::new(&flag).optional_column("output_column"),
            Err(LawError::WrongKind { law, field: "output_column", expected: "a column" })
        );
    }

    #[test]
    fn optional_columns_reads_columns_or_empty() {
        let law = LawName::new("law");
        let absent = Call::new(law.clone());
        assert_eq!(Args::new(&absent).optional_columns("by"), Ok(Vec::new()));

        let columns = Call::new(law.clone()).with("by", Value::columns(&["a", "b"]));
        let mut args = Args::new(&columns);
        assert_eq!(
            args.optional_columns("by"),
            Ok(vec![ColumnName::new("a"), ColumnName::new("b")])
        );
        assert_eq!(args.first_unread(), None);

        let flag = Call::new(law.clone()).with("by", Value::Flag(true));
        assert_eq!(
            Args::new(&flag).optional_columns("by"),
            Err(LawError::WrongKind { law, field: "by", expected: "a column list" })
        );
    }

    #[test]
    fn key_map_reads_pairs_or_empty() {
        let law = LawName::new("law");
        let absent = Call::new(law.clone());
        assert_eq!(Args::new(&absent).key_map("by"), Ok(Vec::new()));

        let pairs = Call::new(law.clone()).with("by", Value::pairs(&[("a", "x")]));
        let mut args = Args::new(&pairs);
        assert_eq!(args.key_map("by"), Ok(vec![(ColumnName::new("a"), ColumnName::new("x"))]));
        assert_eq!(args.first_unread(), None);

        let flag = Call::new(law.clone()).with("by", Value::Flag(true));
        assert_eq!(
            Args::new(&flag).key_map("by"),
            Err(LawError::WrongKind { law, field: "by", expected: "a key map" })
        );
    }
}
