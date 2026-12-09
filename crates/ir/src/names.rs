use std::fmt;

use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

macro_rules! string_name {
    ($name:ident) => {
        #[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
        pub struct $name(String);

        impl $name {
            #[must_use]
            pub fn new(name: impl Into<String>) -> Self {
                Self(name.into())
            }

            #[must_use]
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                self.as_str()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

string_name!(SchemaName);
string_name!(RelationName);
string_name!(ColumnName);
string_name!(LawName);

impl SchemaName {
    pub const PUBLIC: &str = "public";

    #[must_use]
    pub fn public() -> Self {
        Self::new(Self::PUBLIC)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct TableName {
    schema: SchemaName,
    name: RelationName,
}

impl TableName {
    #[must_use]
    pub const fn new(schema: SchemaName, name: RelationName) -> Self {
        Self { schema, name }
    }

    #[must_use]
    pub fn qualified(schema: impl Into<String>, name: impl Into<String>) -> Self {
        Self { schema: SchemaName::new(schema), name: RelationName::new(name) }
    }

    #[must_use]
    pub fn public(name: impl Into<String>) -> Self {
        Self { schema: SchemaName::public(), name: RelationName::new(name) }
    }

    #[must_use]
    pub const fn schema(&self) -> &SchemaName {
        &self.schema
    }

    #[must_use]
    pub const fn name(&self) -> &RelationName {
        &self.name
    }

    #[must_use]
    pub fn qualifier(&self) -> TableQualifier {
        TableQualifier::from_table(self)
    }
}

impl fmt::Display for TableName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_sql_ident(self.schema.as_str(), f)?;
        f.write_str(".")?;
        write_sql_ident(self.name.as_str(), f)
    }
}

impl Serialize for TableName {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

struct TableNameVisitor;

impl Visitor<'_> for TableNameVisitor {
    type Value = TableName;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a canonical schema-qualified table name such as `public.orders`")
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
        parse_canonical_table_name(value)
            .ok_or_else(|| E::custom(format!("invalid canonical table name `{value}`")))
    }
}

impl<'de> Deserialize<'de> for TableName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_str(TableNameVisitor)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct TableQualifier {
    schema: Option<SchemaName>,
    name: RelationName,
}

impl TableQualifier {
    #[must_use]
    pub const fn unqualified(name: RelationName) -> Self {
        Self { schema: None, name }
    }

    #[must_use]
    pub const fn qualified(schema: SchemaName, name: RelationName) -> Self {
        Self { schema: Some(schema), name }
    }

    #[must_use]
    pub fn from_table(table: &TableName) -> Self {
        Self { schema: Some(table.schema.clone()), name: table.name.clone() }
    }

    #[must_use]
    pub const fn schema(&self) -> Option<&SchemaName> {
        self.schema.as_ref()
    }

    #[must_use]
    pub const fn name(&self) -> &RelationName {
        &self.name
    }

    // PostgreSQL FROM-item reference matching: an unqualified qualifier `t` matches an alias `t`
    // or an unaliased base table `s.t`; a schema-qualified `s.t` matches only unaliased `s.t`.
    #[must_use]
    pub fn matches_scope(&self, scope: &Self) -> bool {
        self.name == scope.name
            && self.schema.as_ref().is_none_or(|schema| scope.schema.as_ref() == Some(schema))
    }

    // PostgreSQL FROM-clause scope conflict (checkNameSpaceConflicts): two items conflict when
    // they share a bare name and either lacks a schema (alias or CTE) or both share a schema.
    #[must_use]
    pub fn conflicts_with(&self, other: &Self) -> bool {
        self.name == other.name
            && (self.schema.is_none() || other.schema.is_none() || self.schema == other.schema)
    }
}

impl From<TableName> for TableQualifier {
    fn from(table: TableName) -> Self {
        Self { schema: Some(table.schema), name: table.name }
    }
}

impl From<RelationName> for TableQualifier {
    fn from(name: RelationName) -> Self {
        Self::unqualified(name)
    }
}

impl fmt::Display for TableQualifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(schema) = &self.schema {
            write_sql_ident(schema.as_str(), f)?;
            f.write_str(".")?;
        }
        write_sql_ident(self.name.as_str(), f)
    }
}

impl Serialize for TableQualifier {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

struct TableQualifierVisitor;

impl Visitor<'_> for TableQualifierVisitor {
    type Value = TableQualifier;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a canonical table qualifier such as `orders` or `public.orders`")
    }

    fn visit_str<E: de::Error>(self, value: &str) -> Result<Self::Value, E> {
        parse_canonical_table_qualifier(value)
            .ok_or_else(|| E::custom(format!("invalid canonical table qualifier `{value}`")))
    }
}

impl<'de> Deserialize<'de> for TableQualifier {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_str(TableQualifierVisitor)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
pub struct ColumnRef {
    pub table: Option<TableQualifier>,
    pub column: ColumnName,
}

impl ColumnRef {
    #[must_use]
    pub const fn unqualified(column: ColumnName) -> Self {
        Self { table: None, column }
    }

    #[must_use]
    pub fn qualified(table: impl Into<TableQualifier>, column: ColumnName) -> Self {
        Self { table: Some(table.into()), column }
    }

    #[must_use]
    pub fn matches(&self, qualifier: Option<&TableQualifier>, name: &ColumnName) -> bool {
        &self.column == name
            && self
                .table
                .as_ref()
                .is_none_or(|table| qualifier.is_some_and(|scope| table.matches_scope(scope)))
    }
}

pub(crate) fn write_sql_ident(name: &str, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    if is_unquoted_sql_ident(name) {
        return f.write_str(name);
    }
    f.write_str("\"")?;
    for (index, segment) in name.split('"').enumerate() {
        if index > 0 {
            f.write_str("\"\"")?;
        }
        f.write_str(segment)?;
    }
    f.write_str("\"")
}

fn is_unquoted_sql_ident(name: &str) -> bool {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    if !(first.is_ascii_lowercase() || first == b'_') {
        return false;
    }
    bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

fn parse_sql_ident(input: &str) -> Option<(String, &str)> {
    if let Some(rest) = input.strip_prefix('"') {
        return parse_quoted_sql_ident(rest);
    }
    let end = input.find('.').unwrap_or(input.len());
    let (ident, rest) = input.split_at_checked(end)?;
    is_unquoted_sql_ident(ident).then(|| (ident.to_owned(), rest))
}

fn parse_quoted_sql_ident(rest: &str) -> Option<(String, &str)> {
    let mut out = String::new();
    let mut chars = rest.char_indices();
    while let Some((idx, ch)) = chars.next() {
        if ch != '"' {
            out.push(ch);
            continue;
        }
        let after = rest.get(idx + 1..)?;
        if after.starts_with('"') {
            out.push('"');
            chars.next();
            continue;
        }
        return Some((out, after));
    }
    None
}

fn parse_canonical_table_name(input: &str) -> Option<TableName> {
    let (schema, rest) = parse_sql_ident(input)?;
    let rest = rest.strip_prefix('.')?;
    let (name, tail) = parse_sql_ident(rest)?;
    if !tail.is_empty() {
        return None;
    }
    Some(TableName::qualified(schema, name))
}

fn parse_canonical_table_qualifier(input: &str) -> Option<TableQualifier> {
    let (first, rest) = parse_sql_ident(input)?;
    if rest.is_empty() {
        return Some(TableQualifier::unqualified(RelationName::new(first)));
    }
    let rest = rest.strip_prefix('.')?;
    let (second, tail) = parse_sql_ident(rest)?;
    if !tail.is_empty() {
        return None;
    }
    Some(TableQualifier::qualified(SchemaName::new(first), RelationName::new(second)))
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;
    use serde::de::value::{Error, StrDeserializer};

    use super::{
        ColumnName, ColumnRef, LawName, RelationName, SchemaName, TableName, TableQualifier,
    };

    fn from_text<'de, T: Deserialize<'de>>(text: &'de str) -> Result<T, Error> {
        T::deserialize(StrDeserializer::<Error>::new(text))
    }

    #[test]
    fn schema_relation_and_column_names_expose_inner_text() {
        let schema = SchemaName::public();
        assert_eq!(schema.as_str(), "public");
        assert_eq!(schema.as_ref(), "public");
        assert_eq!(schema.to_string(), "public");

        let relation = RelationName::new("orders");
        assert_eq!(relation.as_str(), "orders");
        assert_eq!(relation.as_ref(), "orders");
        assert_eq!(relation.to_string(), "orders");

        let column = ColumnName::new("customer_id");
        assert_eq!(column.as_str(), "customer_id");
        assert_eq!(column.as_ref(), "customer_id");
        assert_eq!(column.to_string(), "customer_id");
    }

    #[test]
    fn law_name_exposes_inner_text() {
        let law = LawName::new("preserves_sum");
        assert_eq!(law.as_str(), "preserves_sum");
        assert_eq!(law.to_string(), "preserves_sum");
    }

    #[test]
    fn table_name_formats_and_round_trips_canonically() {
        let cases = [
            (TableName::public("orders"), "public.orders"),
            (
                TableName::qualified("analytics", "int_binance_token_prices"),
                "analytics.int_binance_token_prices",
            ),
            (TableName::public("Orders"), r#"public."Orders""#),
            (TableName::qualified("MySchema", "Orders"), r#""MySchema"."Orders""#),
            (TableName::qualified("a.b", "c"), r#""a.b".c"#),
            (TableName::qualified("a", "b.c"), r#"a."b.c""#),
            (TableName::qualified(r#"a"b"#, r#"c""d"#), r#""a""b"."c""""d""#),
            (TableName::qualified("123", "with space"), r#""123"."with space""#),
            (TableName::qualified("", ""), r#"""."""#),
        ];
        for (table, expected) in cases {
            let rendered = table.to_string();
            assert_eq!(rendered, expected);
            let parsed: TableName = from_text(&rendered).expect("deserialize table name");
            assert_eq!(parsed, table);
        }

        assert_ne!(
            TableName::qualified("a.b", "c").to_string(),
            TableName::qualified("a", "b.c").to_string()
        );

        for invalid in ["orders", "a.b.c", r#""unterminated.orders"#, "public.", ".orders"] {
            assert!(
                from_text::<TableName>(invalid).is_err(),
                "expected `{invalid}` to fail TableName deserialization"
            );
        }
    }

    #[test]
    fn table_qualifier_formats_and_round_trips_canonically() {
        let cases = [
            (TableQualifier::unqualified(RelationName::new("orders")), "orders"),
            (TableQualifier::unqualified(RelationName::new("a.b")), r#""a.b""#),
            (TableQualifier::from_table(&TableName::qualified("a", "b")), "a.b"),
            (TableQualifier::from_table(&TableName::qualified("a.b", "c")), r#""a.b".c"#),
            (TableQualifier::from_table(&TableName::qualified("a", "b.c")), r#"a."b.c""#),
        ];
        for (qualifier, expected) in cases {
            let rendered = qualifier.to_string();
            assert_eq!(rendered, expected);
            let parsed: TableQualifier = from_text(&rendered).expect("deserialize qualifier");
            assert_eq!(parsed, qualifier);
        }

        for invalid in ["", "a.b.c", r#""unterminated"#, "public.", ".orders"] {
            assert!(
                from_text::<TableQualifier>(invalid).is_err(),
                "expected `{invalid}` to fail TableQualifier deserialization"
            );
        }
    }

    #[test]
    fn table_qualifier_matches_scope_and_conflicts_like_postgresql() {
        let s1_orders = TableQualifier::from_table(&TableName::qualified("s1", "orders"));
        let s2_orders = TableQualifier::from_table(&TableName::qualified("s2", "orders"));
        let bare_orders = TableQualifier::unqualified(RelationName::new("orders"));
        let bare_s1 = TableQualifier::unqualified(RelationName::new("s1"));

        assert!(bare_orders.matches_scope(&s1_orders));
        assert!(bare_orders.matches_scope(&s2_orders));
        assert!(bare_orders.matches_scope(&bare_orders));
        assert!(s1_orders.matches_scope(&s1_orders));
        assert!(!s1_orders.matches_scope(&s2_orders));
        assert!(!s1_orders.matches_scope(&bare_orders));
        assert!(!bare_s1.matches_scope(&s1_orders));

        assert!(s1_orders.conflicts_with(&s1_orders));
        assert!(!s1_orders.conflicts_with(&s2_orders));
        assert!(bare_orders.conflicts_with(&s1_orders));
        assert!(s1_orders.conflicts_with(&bare_orders));
        assert!(bare_orders.conflicts_with(&bare_orders));
        assert!(!bare_s1.conflicts_with(&s1_orders));
    }

    #[test]
    fn column_ref_matches_respects_qualifier_and_name() {
        let s1_orders = TableQualifier::from_table(&TableName::qualified("s1", "orders"));
        let s2_orders = TableQualifier::from_table(&TableName::qualified("s2", "orders"));
        let bare_orders = TableQualifier::unqualified(RelationName::new("orders"));
        let id = ColumnName::new("id");
        let amount = ColumnName::new("amount");

        let unqualified = ColumnRef::unqualified(id.clone());
        assert!(unqualified.matches(None, &id));
        assert!(unqualified.matches(Some(&s1_orders), &id));
        assert!(!unqualified.matches(Some(&s1_orders), &amount));

        let two_part = ColumnRef::qualified(bare_orders.clone(), id.clone());
        assert!(two_part.matches(Some(&s1_orders), &id));
        assert!(two_part.matches(Some(&s2_orders), &id));
        assert!(two_part.matches(Some(&bare_orders), &id));
        assert!(!two_part.matches(None, &id));

        let three_part = ColumnRef::qualified(s1_orders.clone(), id.clone());
        assert!(three_part.matches(Some(&s1_orders), &id));
        assert!(!three_part.matches(Some(&s2_orders), &id));
        assert!(!three_part.matches(Some(&bare_orders), &id));
        assert!(!three_part.matches(None, &id));
    }
}
