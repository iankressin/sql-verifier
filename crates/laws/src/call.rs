use std::collections::BTreeMap;

use sqlws_ir::{ColumnName, LawName, RelationName, SchemaName};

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

#[cfg(test)]
mod tests {
    use sqlws_ir::{ColumnName, LawName, RelationName, SchemaName};

    use super::{Call, Value};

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
    }

    #[test]
    fn with_replaces_a_field_given_twice() {
        let call = Call::new(LawName::new("not_null"))
            .with("column", Value::column("a"))
            .with("column", Value::column("b"));
        let fields: Vec<_> = call.fields().collect();
        assert_eq!(fields, [("column", &Value::column("b"))]);
    }
}
