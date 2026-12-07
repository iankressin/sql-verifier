#![cfg(test)]

use std::collections::BTreeMap;

use sqlws_frontend::{
    DateOrder, FrontendError, SessionSettings, SessionTimeZone, UtcOffset, parse_schema_toml,
};
use sqlws_ir::{
    Axiom, Catalog, ColumnDef, ColumnName, ColumnRef, IrError, SqlType, TableName, TableSchema,
};

fn col(name: &str, ty: SqlType, nullable: bool) -> ColumnDef {
    ColumnDef { name: ColumnName::new(name), ty, nullable }
}

fn table(name: &str, columns: Vec<ColumnDef>) -> (TableName, TableSchema) {
    (TableName::public(name), TableSchema { columns })
}

fn assert_toml_parse_error_with_span(input: &str, expected_fragment: &str) {
    let err = parse_schema_toml(input).expect_err("invalid schema TOML should fail");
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
  { name = "placed_on", type = "date", nullable = false },
  { name = "placed_at", type = "timestamp" },
  { name = "settled_at", type = "timestamptz" },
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
    let expected_catalog = Catalog {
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
                    col("placed_on", SqlType::Date, false),
                    col("placed_at", SqlType::Timestamp, true),
                    col("settled_at", SqlType::TimestampTz, true),
                ],
            ),
        ]),
    };
    let expected_axioms = vec![
        Axiom::Unique {
            table: TableName::public("users"),
            columns: vec![ColumnName::new("email")],
            nulls_distinct: true,
        },
        Axiom::NotNull { table: TableName::public("users"), column: ColumnName::new("id") },
        Axiom::ForeignKey {
            child_table: TableName::public("orders"),
            child_column: ColumnName::new("user_id"),
            parent_table: TableName::public("users"),
            parent_column: ColumnName::new("id"),
        },
    ];

    assert_eq!(actual.catalog(), &expected_catalog);
    assert_eq!(actual.axioms(), expected_axioms.as_slice());
    assert_eq!(actual.default_max_bound().get(), 5);
}

#[test]
fn rejects_unknown_column_type_listing_every_supported_type() {
    let schema = r#"
[[tables]]
name = "items"
columns = [{ name = "at", type = "timestamp_tz" }]
"#;
    assert_toml_parse_error_with_span(
        schema,
        "unknown variant `timestamp_tz`, expected one of `int`, `bool`, `text`, `date`, `timestamp`, `timestamptz`",
    );
}

#[test]
fn applies_schema_column_and_axiom_defaults() {
    let minimal = r#"
[[tables]]
name = "items"
columns = [{ name = "id", type = "int" }]
"#;
    let minimal_spec = parse_schema_toml(minimal).expect("minimal schema should parse");
    assert_eq!(minimal_spec.default_max_bound().get(), 3);
    assert!(minimal_spec.axioms().is_empty());
    let items =
        minimal_spec.catalog().table(&TableName::public("items")).expect("items table exists");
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
        unique_spec.axioms(),
        &[Axiom::Unique {
            table: TableName::public("items"),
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
    assert_eq!(err, FrontendError::InvalidBound { max_bound: 0, span: None });
    assert_eq!(err.span(), None);

    let nonempty_with_zero = r#"
max_bound = 0

[[tables]]
name = "users"
columns = [{ name = "id", type = "int" }]
"#;
    assert_eq!(
        parse_schema_toml(nonempty_with_zero),
        Err(FrontendError::InvalidBound { max_bound: 0, span: None })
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
        Err(FrontendError::DuplicateTableName(TableName::public("users")))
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
        Err(FrontendError::Ir {
            source: IrError::DuplicateColumnName(ColumnName::new("id")),
            span: None,
        })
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
        Err(FrontendError::Ir {
            source: IrError::UnknownTable(TableName::public("missing").qualifier()),
            span: None,
        })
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
        Err(FrontendError::Ir {
            source: IrError::UnknownColumn(ColumnRef::qualified(
                TableName::public("users"),
                ColumnName::new("missing"),
            )),
            span: None,
        })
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
        Err(FrontendError::Ir {
            source: IrError::ForeignKeyTypeMismatch { child: SqlType::Text, parent: SqlType::Int },
            span: None,
        })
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
        Err(FrontendError::Ir { source: IrError::EmptyUniqueColumns, span: None })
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
        Err(FrontendError::Ir {
            source: IrError::DuplicateColumnName(ColumnName::new("id")),
            span: None,
        })
    );
}

#[test]
fn attaches_span_to_toml_errors_and_none_to_empty_catalog() {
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
    assert_eq!(&input[expected_span.offset..expected_span.offset + expected_span.len], "laws");

    let unspanned_err = parse_schema_toml("").expect_err("empty schema should fail");
    assert_eq!(unspanned_err.span(), None);
}

const SESSION_TABLES_TOML: &str = r#"
[[tables]]
name = "prices"
columns = [{ name = "open_time", type = "timestamptz" }]
"#;

fn with_session(session: &str) -> String {
    format!("{session}\n{SESSION_TABLES_TOML}")
}

fn span_text(input: &str, err: &FrontendError) -> String {
    let span = err.span().expect("session error should carry a span");
    input[span.offset..span.offset + span.len].to_owned()
}

#[test]
fn session_defaults_to_utc_and_mdy_when_absent_or_empty() {
    let absent = parse_schema_toml(SESSION_TABLES_TOML).expect("schema without [session]");
    assert_eq!(absent.session(), &SessionSettings::default());
    assert_eq!(absent.session().time_zone, SessionTimeZone::Fixed(UtcOffset::UTC));
    assert_eq!(absent.session().date_order, DateOrder::Mdy);

    let empty = parse_schema_toml(&with_session("[session]")).expect("empty [session]");
    assert_eq!(empty.session(), &SessionSettings::default());
}

#[test]
fn session_reads_time_zone_and_date_order_settings() {
    let input = with_session("[session]\ntime_zone = \"utc\"\ndate_order = \"dmy\"");
    let spec = parse_schema_toml(&input).expect("valid [session]");
    assert_eq!(
        spec.session(),
        &SessionSettings {
            time_zone: SessionTimeZone::Fixed(UtcOffset::UTC),
            date_order: DateOrder::Dmy,
            ..SessionSettings::default()
        }
    );

    for setting in ["+05:30", "America/Sao_Paulo", "america/new_york", "Pacific/Apia"] {
        let input = with_session(&format!("[session]\ntime_zone = \"{setting}\""));
        let spec = parse_schema_toml(&input).expect("offsets and bundled zone names resolve");
        assert_eq!(Some(spec.session().time_zone.clone()), SessionTimeZone::from_setting(setting));
        assert_eq!(spec.session().date_order, DateOrder::Mdy);
    }

    let input = with_session("[session]\ndate_order = \" YMD \"");
    let spec = parse_schema_toml(&input).expect("date_order is trimmed and case-insensitive");
    assert_eq!(spec.session().date_order, DateOrder::Ymd);
}

#[test]
fn session_rejects_invalid_values_with_spans() {
    let bad_order = with_session("[session]\ndate_order = \"MYD\"");
    let err = parse_schema_toml(&bad_order).expect_err("unknown date order");
    assert!(err.to_string().contains("invalid date_order \"MYD\""), "{err}");
    assert_eq!(span_text(&bad_order, &err), "\"MYD\"");

    let empty_zone = with_session("[session]\ntime_zone = \"  \"");
    let err = parse_schema_toml(&empty_zone).expect_err("empty time zone");
    assert!(err.to_string().contains("invalid time_zone"), "{err}");
    assert_eq!(span_text(&empty_zone, &err), "\"  \"");

    let bad_offset = with_session("[session]\ntime_zone = \"+25:00\"");
    let err = parse_schema_toml(&bad_offset).expect_err("offset beyond 15 hours");
    assert!(err.to_string().contains("invalid time_zone \"+25:00\""), "{err}");
    assert_eq!(span_text(&bad_offset, &err), "\"+25:00\"");

    let unknown_zone = with_session("[session]\ntime_zone = \"Mars/Olympus_Mons\"");
    let err = parse_schema_toml(&unknown_zone).expect_err("zone missing from the bundled tzdb");
    assert!(err.to_string().contains("invalid time_zone \"Mars/Olympus_Mons\""), "{err}");
    assert!(err.to_string().contains("IANA time zone database release"), "{err}");
    assert_eq!(span_text(&unknown_zone, &err), "\"Mars/Olympus_Mons\"");

    let numeric_zone = with_session("[session]\ntime_zone = 5");
    let err = parse_schema_toml(&numeric_zone).expect_err("non-string time zone");
    assert!(matches!(err, FrontendError::TomlParse { .. }), "{err:?}");
    assert_eq!(span_text(&numeric_zone, &err), "5");
}

#[test]
fn session_rejects_unknown_keys_with_spans() {
    let input = with_session("[session]\ntimezone = \"UTC\"");
    let err = parse_schema_toml(&input).expect_err("unknown [session] key");
    assert!(err.to_string().contains("unknown field `timezone`"), "{err}");
    assert_eq!(span_text(&input, &err), "timezone");

    assert_toml_parse_error_with_span(&with_session("session = 1"), "invalid type");
}
