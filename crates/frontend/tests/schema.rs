use std::collections::BTreeMap;

use miette::NarratableReportHandler;
use sqlws_frontend::error::{ErrorSource, FrontendError};
use sqlws_frontend::schema::{SchemaSpec, parse_schema_toml};
use sqlws_ir::{
    Axiom, Catalog, ColumnDef, ColumnName, ColumnRef, IrError, SqlType, TableName, TableSchema,
};

fn col(name: &str, ty: SqlType, nullable: bool) -> ColumnDef {
    ColumnDef { name: ColumnName::new(name), ty, nullable }
}

fn table(name: &str, columns: Vec<ColumnDef>) -> (TableName, TableSchema) {
    let table_name = TableName::new(name);
    (table_name.clone(), TableSchema { name: table_name, columns })
}

#[cfg(test)]
fn assert_toml_parse_error_with_span(input: &str, expected_fragment: &str) {
    let err = parse_schema_toml(input).expect_err("invalid schema TOML should fail");
    assert_eq!(err.error_source(), ErrorSource::Schema);
    let FrontendError::TomlParse { message, span } = err else {
        panic!("expected FrontendError::TomlParse, got {err:?}");
    };
    assert!(message.contains(expected_fragment), "expected `{expected_fragment}` in `{message}`");
    let text_span = span.expect("TOML error should include a byte span");
    assert!(text_span.len > 0);
    assert!(text_span.offset + text_span.len <= input.len());
}

const MULTI_TABLE_SCHEMA_TOML: &str = r#"
max_bound = 5

[[tables]]
name = "users"
columns = [
  { name = "id", type = "int", nullable = false },
  { name = "email", type = "text", nullable = false },
  { name = "active", type = "bool", nullable = true },
]

[[tables]]
name = "orders"
columns = [
  { name = "id", type = "int", nullable = false },
  { name = "user_id", type = "int", nullable = false },
  { name = "note", type = "text" },
]

[[axioms]]
kind = "unique"
table = "users"
columns = ["email"]
nulls_distinct = true

[[axioms]]
kind = "not_null"
table = "users"
column = "id"

[[axioms]]
kind = "foreign_key"
child_table = "orders"
child_column = "user_id"
parent_table = "users"
parent_column = "id"
"#;

#[test]
fn parses_valid_multi_table_schema_with_all_types_and_axioms() {
    let actual =
        parse_schema_toml(MULTI_TABLE_SCHEMA_TOML).expect("valid multi-table schema should parse");
    let expected = SchemaSpec {
        catalog: Catalog {
            tables: BTreeMap::from([
                table(
                    "users",
                    vec![
                        col("id", SqlType::Int, false),
                        col("email", SqlType::Text, false),
                        col("active", SqlType::Bool, true),
                    ],
                ),
                table(
                    "orders",
                    vec![
                        col("id", SqlType::Int, false),
                        col("user_id", SqlType::Int, false),
                        col("note", SqlType::Text, true),
                    ],
                ),
            ]),
        },
        axioms: vec![
            Axiom::Unique {
                table: TableName::new("users"),
                columns: vec![ColumnName::new("email")],
                nulls_distinct: true,
            },
            Axiom::NotNull { table: TableName::new("users"), column: ColumnName::new("id") },
            Axiom::ForeignKey {
                child_table: TableName::new("orders"),
                child_column: ColumnName::new("user_id"),
                parent_table: TableName::new("users"),
                parent_column: ColumnName::new("id"),
            },
        ],
        default_max_bound: 5,
    };

    assert_eq!(actual, expected);
}

#[test]
fn applies_schema_column_and_axiom_defaults() {
    let minimal = r#"
[[tables]]
name = "items"
columns = [{ name = "id", type = "int" }]
"#;
    let minimal_spec = parse_schema_toml(minimal).expect("minimal schema should parse");
    assert_eq!(minimal_spec.default_max_bound, 3);
    assert!(minimal_spec.axioms.is_empty());
    let items = minimal_spec.catalog.table(&TableName::new("items")).expect("items table exists");
    assert_eq!(items.columns, vec![col("id", SqlType::Int, true)]);

    let with_unique = r#"
[[tables]]
name = "items"
columns = [{ name = "id", type = "int" }]

[[axioms]]
kind = "unique"
table = "items"
columns = ["id"]
"#;
    let unique_spec = parse_schema_toml(with_unique).expect("unique axiom default should parse");
    assert_eq!(
        unique_spec.axioms,
        vec![Axiom::Unique {
            table: TableName::new("items"),
            columns: vec![ColumnName::new("id")],
            nulls_distinct: false,
        }]
    );
}

#[test]
fn rejects_unknown_keys_at_all_nesting_levels_and_legacy_laws() {
    let top_level = r#"
unexpected_key = true

[[tables]]
name = "users"
columns = [{ name = "id", type = "int" }]
"#;
    assert_toml_parse_error_with_span(top_level, "unexpected_key");

    let legacy_laws = r#"
[[tables]]
name = "users"
columns = [{ name = "id", type = "int" }]

[[laws]]
kind = "not_null"
column = "id"
"#;
    assert_toml_parse_error_with_span(legacy_laws, "laws");

    let table_key = r#"
[[tables]]
name = "users"
extra_table_key = 1
columns = [{ name = "id", type = "int" }]
"#;
    assert_toml_parse_error_with_span(table_key, "extra_table_key");

    let column_key = r#"
[[tables]]
name = "users"
columns = [{ name = "id", type = "int", extra_col_key = true }]
"#;
    assert_toml_parse_error_with_span(column_key, "extra_col_key");

    let axiom_key = r#"
[[tables]]
name = "users"
columns = [{ name = "id", type = "int" }]

[[axioms]]
kind = "not_null"
table = "users"
column = "id"
extra_axiom_key = true
"#;
    assert_toml_parse_error_with_span(axiom_key, "extra_axiom_key");
}

#[test]
fn rejects_zero_max_bound_before_empty_catalog() {
    let empty_with_zero = "max_bound = 0";
    let err = parse_schema_toml(empty_with_zero).expect_err("max_bound = 0 should fail");
    assert_eq!(
        err,
        FrontendError::InvalidBound { max_bound: 0, source: ErrorSource::Schema, span: None }
    );
    assert_eq!(err.error_source(), ErrorSource::Schema);
    assert_eq!(err.span(), None);

    let nonempty_with_zero = r#"
max_bound = 0

[[tables]]
name = "users"
columns = [{ name = "id", type = "int" }]
"#;
    assert_eq!(
        parse_schema_toml(nonempty_with_zero),
        Err(FrontendError::InvalidBound { max_bound: 0, source: ErrorSource::Schema, span: None })
    );
}

#[test]
fn rejects_empty_tables() {
    assert_eq!(parse_schema_toml(""), Err(FrontendError::EmptyCatalog));
    assert_eq!(parse_schema_toml("tables = []"), Err(FrontendError::EmptyCatalog));
}

#[test]
fn rejects_duplicate_table_and_duplicate_column_names() {
    let dup_table = r#"
[[tables]]
name = "users"
columns = [{ name = "id", type = "int" }]

[[tables]]
name = "users"
columns = [{ name = "other", type = "text" }]
"#;
    assert_eq!(
        parse_schema_toml(dup_table),
        Err(FrontendError::DuplicateTableName(TableName::new("users")))
    );

    let dup_column = r#"
[[tables]]
name = "users"
columns = [
  { name = "id", type = "int" },
  { name = "id", type = "text" },
]
"#;
    assert_eq!(
        parse_schema_toml(dup_column),
        Err(FrontendError::SchemaIr(IrError::DuplicateColumnName(ColumnName::new("id"))))
    );
}

#[test]
fn rejects_missing_axiom_table_and_column() {
    let missing_table = r#"
[[tables]]
name = "users"
columns = [{ name = "id", type = "int" }]

[[axioms]]
kind = "not_null"
table = "missing"
column = "id"
"#;
    assert_eq!(
        parse_schema_toml(missing_table),
        Err(FrontendError::SchemaIr(IrError::UnknownTable(TableName::new("missing"))))
    );

    let missing_column = r#"
[[tables]]
name = "users"
columns = [{ name = "id", type = "int" }]

[[axioms]]
kind = "not_null"
table = "users"
column = "missing"
"#;
    assert_eq!(
        parse_schema_toml(missing_column),
        Err(FrontendError::SchemaIr(IrError::UnknownColumn(ColumnRef::qualified(
            TableName::new("users"),
            ColumnName::new("missing"),
        ))))
    );
}

#[test]
fn rejects_foreign_key_type_mismatch() {
    let input = r#"
[[tables]]
name = "users"
columns = [{ name = "id", type = "int" }]

[[tables]]
name = "orders"
columns = [{ name = "user_id", type = "text" }]

[[axioms]]
kind = "foreign_key"
child_table = "orders"
child_column = "user_id"
parent_table = "users"
parent_column = "id"
"#;
    assert_eq!(
        parse_schema_toml(input),
        Err(FrontendError::SchemaIr(IrError::ForeignKeyTypeMismatch {
            child: SqlType::Text,
            parent: SqlType::Int,
        }))
    );
}

#[test]
fn rejects_empty_and_duplicate_unique_axiom_columns() {
    let empty_cols = r#"
[[tables]]
name = "users"
columns = [{ name = "id", type = "int" }]

[[axioms]]
kind = "unique"
table = "users"
columns = []
"#;
    assert_eq!(
        parse_schema_toml(empty_cols),
        Err(FrontendError::SchemaIr(IrError::EmptyUniqueColumns))
    );

    let dup_cols = r#"
[[tables]]
name = "users"
columns = [{ name = "id", type = "int" }]

[[axioms]]
kind = "unique"
table = "users"
columns = ["id", "id"]
"#;
    assert_eq!(
        parse_schema_toml(dup_cols),
        Err(FrontendError::SchemaIr(IrError::DuplicateColumnName(ColumnName::new("id"))))
    );
}

#[test]
fn renders_miette_report_for_spanned_and_unspanned_schema_errors() {
    let input = r#"
[[tables]]
name = "users"
columns = [{ name = "id", type = "int" }]

[[laws]]
kind = "not_null"
column = "id"
"#;
    let spanned_err = parse_schema_toml(input).expect_err("legacy laws should fail");
    let expected_span = spanned_err.span().expect("TOML error should have a span");
    let report = spanned_err.into_miette_report("schema.toml", input);

    assert!(report.to_string().contains("TOML parse error"));
    assert!(report.source_code().is_some());
    let labels: Vec<_> = report.labels().expect("spanned report should have labels").collect();
    assert_eq!(labels.len(), 1);
    assert_eq!(labels[0].offset(), expected_span.offset);
    assert_eq!(labels[0].len(), expected_span.len);

    let mut rendered = String::new();
    NarratableReportHandler::new()
        .render_report(&mut rendered, &*report)
        .expect("narratable handler should render spanned report");
    assert!(rendered.contains("schema.toml"));
    assert!(rendered.contains("Begin snippet for schema.toml"));

    let unspanned_err = parse_schema_toml("").expect_err("empty schema should fail");
    let unspanned_report = unspanned_err.into_miette_report("empty.toml", "");
    assert_eq!(unspanned_report.labels().map_or(0, Iterator::count), 0);
    let mut unspanned_rendered = String::new();
    NarratableReportHandler::new()
        .render_report(&mut unspanned_rendered, &*unspanned_report)
        .expect("narratable handler should render unspanned report");
    assert!(unspanned_rendered.contains("at least one table"));
    assert!(!unspanned_rendered.contains("Begin snippet"));
}
