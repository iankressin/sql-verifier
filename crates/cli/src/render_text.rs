use std::io::{self, Write};

use comfy_table::{Table, presets};
use ir::{
    CellValue, ColumnName, Counterexample, Law, LawResult, TableInstance, VerificationOutcome,
};

use crate::runner::FileReport;

pub(crate) fn write_text_report(reports: &[FileReport], out: &mut dyn Write) -> io::Result<()> {
    for (index, report) in reports.iter().enumerate() {
        if index > 0 {
            writeln!(out)?;
        }
        write_file_report(report, out)?;
    }
    Ok(())
}

fn write_file_report(report: &FileReport, out: &mut dyn Write) -> io::Result<()> {
    writeln!(out, "==> {} (bound: {})", report.query, report.bound)?;
    for result in &report.results {
        write_law_result(result, out)?;
    }
    Ok(())
}

fn write_law_result(result: &LawResult, out: &mut dyn Write) -> io::Result<()> {
    let law = format_law(&result.law);
    match &result.outcome {
        VerificationOutcome::ProvenUpToBound { bound } => {
            writeln!(out, "PASS  {law}  [proven up to {bound} {}/table]", row_word(*bound))
        }
        VerificationOutcome::Unsupported(reason) => {
            writeln!(out, "UNSUPPORTED  {law}  [{reason}]")
        }
        VerificationOutcome::Violated(counterexample) => {
            let total_rows: usize =
                counterexample.inputs.values().map(|table| table.rows.len()).sum();
            writeln!(
                out,
                "FAIL  {law}  [counterexample found: {total_rows} input {}]",
                row_word(total_rows),
            )?;
            write_counterexample(counterexample, out)
        }
    }
}

fn write_counterexample(counterexample: &Counterexample, out: &mut dyn Write) -> io::Result<()> {
    for (table_name, instance) in &counterexample.inputs {
        let count = instance.rows.len();
        if count == 0 {
            writeln!(out, "  Input table: {table_name} (0 rows)")?;
        } else {
            writeln!(out, "  Input table: {table_name} ({count} {})", row_word(count))?;
            write_indented_table(instance, out)?;
        }
    }

    let output_count = counterexample.output.rows.len();
    if output_count == 0 {
        writeln!(out, "  Query output (0 rows)")
    } else {
        writeln!(out, "  Query output ({output_count} {})", row_word(output_count))?;
        write_indented_table(&counterexample.output, out)
    }
}

fn write_indented_table(instance: &TableInstance, out: &mut dyn Write) -> io::Result<()> {
    let mut table = Table::new();
    table.load_style(presets::UTF8_FULL);
    table.force_no_tty();
    table.set_header(instance.columns.iter().map(ColumnName::as_str));

    for row in &instance.rows {
        let cells: Vec<String> = instance
            .columns
            .iter()
            .map(|col| row.cells.get(col).map_or_else(|| String::from("<NULL>"), format_cell))
            .collect();
        table.add_row(cells);
    }

    let rendered = table.to_string();
    for line in rendered.lines() {
        writeln!(out, "  {line}")?;
    }
    Ok(())
}

fn format_law(law: &Law) -> String {
    match law {
        Law::Unique { columns, nulls_distinct } => {
            let cols: Vec<&str> = columns.iter().map(ColumnName::as_str).collect();
            let joined = cols.join(", ");
            if *nulls_distinct {
                if joined.is_empty() {
                    String::from("unique(nulls_distinct = true)")
                } else {
                    format!("unique({joined}, nulls_distinct = true)")
                }
            } else {
                format!("unique({joined})")
            }
        }
        Law::NotNull { column } => format!("not_null({column})"),
        Law::PreservesSum { input_table, input_column, output_column } => {
            format!("preserves_sum({input_table}.{input_column} -> {output_column})")
        }
    }
}

fn format_cell(value: &CellValue) -> String {
    match value {
        CellValue::Null => String::from("<NULL>"),
        CellValue::Int(v) => v.to_string(),
        CellValue::Bool(v) => v.to_string(),
        CellValue::Text(s) => format!("{s:?}"),
    }
}

fn row_word(count: usize) -> &'static str {
    if count == 1 { "row" } else { "rows" }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use ir::{
        CellValue, ColumnName, Counterexample, Law, LawResult, Row, TableInstance, TableName,
        VerificationOutcome,
    };

    use super::{format_cell, format_law, write_text_report};
    use crate::runner::FileReport;

    fn make_row(entries: &[(&str, CellValue)]) -> Row {
        let cells = entries
            .iter()
            .map(|(col, val)| (ColumnName::new(*col), val.clone()))
            .collect::<BTreeMap<_, _>>();
        Row { cells }
    }

    fn make_table(columns: &[&str], rows: Vec<Row>) -> TableInstance {
        TableInstance { columns: columns.iter().map(|col| ColumnName::new(*col)).collect(), rows }
    }

    fn render_to_string(reports: &[FileReport]) -> String {
        let mut buf = Vec::new();
        write_text_report(reports, &mut buf).unwrap();
        String::from_utf8(buf).unwrap()
    }

    #[test]
    fn formats_all_law_variants() {
        let unique_default = Law::Unique {
            columns: vec![ColumnName::new("id"), ColumnName::new("tenant_id")],
            nulls_distinct: false,
        };
        assert_eq!(format_law(&unique_default), "unique(id, tenant_id)");

        let unique_nulls_distinct =
            Law::Unique { columns: vec![ColumnName::new("email")], nulls_distinct: true };
        assert_eq!(format_law(&unique_nulls_distinct), "unique(email, nulls_distinct = true)");

        let not_null = Law::NotNull { column: ColumnName::new("total") };
        assert_eq!(format_law(&not_null), "not_null(total)");

        let preserves_sum = Law::PreservesSum {
            input_table: TableName::new("orders"),
            input_column: ColumnName::new("amount"),
            output_column: ColumnName::new("total_amount"),
        };
        assert_eq!(format_law(&preserves_sum), "preserves_sum(orders.amount -> total_amount)");
    }

    #[test]
    fn formats_all_cell_value_variants() {
        assert_eq!(format_cell(&CellValue::Null), "<NULL>");
        assert_eq!(format_cell(&CellValue::Int(-42)), "-42");
        assert_eq!(format_cell(&CellValue::Bool(true)), "true");
        assert_eq!(format_cell(&CellValue::Bool(false)), "false");
        assert_eq!(format_cell(&CellValue::Text(String::from("alice"))), "\"alice\"");
        assert_eq!(format_cell(&CellValue::Text(String::from("<NULL>"))), "\"<NULL>\"");
    }

    #[test]
    fn renders_proven_and_unsupported_with_pluralization() {
        let reports = vec![FileReport {
            query: String::from("queries/a.sql"),
            bound: 1,
            results: vec![
                LawResult {
                    law: Law::NotNull { column: ColumnName::new("id") },
                    outcome: VerificationOutcome::ProvenUpToBound { bound: 1 },
                },
                LawResult {
                    law: Law::Unique {
                        columns: vec![ColumnName::new("id")],
                        nulls_distinct: false,
                    },
                    outcome: VerificationOutcome::ProvenUpToBound { bound: 4 },
                },
                LawResult {
                    law: Law::PreservesSum {
                        input_table: TableName::new("items"),
                        input_column: ColumnName::new("price"),
                        output_column: ColumnName::new("sum_price"),
                    },
                    outcome: VerificationOutcome::Unsupported(String::from("window functions")),
                },
            ],
        }];

        let rendered = render_to_string(&reports);
        let expected = "\
==> queries/a.sql (bound: 1)
PASS  not_null(id)  [proven up to 1 row/table]
PASS  unique(id)  [proven up to 4 rows/table]
UNSUPPORTED  preserves_sum(items.price -> sum_price)  [window functions]
";
        assert_eq!(rendered, expected);
    }

    #[test]
    fn renders_violated_with_tables_and_all_cell_types() {
        let mut inputs = BTreeMap::new();
        inputs.insert(
            TableName::new("orders"),
            make_table(
                &["id", "active", "note", "missing"],
                vec![
                    make_row(&[
                        ("id", CellValue::Int(1)),
                        ("active", CellValue::Bool(true)),
                        ("note", CellValue::Text(String::from("ok"))),
                    ]),
                    make_row(&[
                        ("id", CellValue::Null),
                        ("active", CellValue::Bool(false)),
                        ("note", CellValue::Text(String::from("bad"))),
                        ("missing", CellValue::Null),
                    ]),
                ],
            ),
        );

        let output = make_table(&["id"], vec![make_row(&[("id", CellValue::Null)])]);

        let report = FileReport {
            query: String::from("queries/orders.sql"),
            bound: 3,
            results: vec![LawResult {
                law: Law::NotNull { column: ColumnName::new("id") },
                outcome: VerificationOutcome::Violated(Counterexample { inputs, output }),
            }],
        };

        let rendered = render_to_string(&[report]);
        assert!(rendered.starts_with(
            "==> queries/orders.sql (bound: 3)\n\
             FAIL  not_null(id)  [counterexample found: 2 input rows]\n\
             \x20\x20Input table: orders (2 rows)\n\
             \x20\x20┌"
        ));
        assert!(rendered.contains("<NULL>"));
        assert!(rendered.contains("true"));
        assert!(rendered.contains("false"));
        assert!(rendered.contains("\"ok\""));
        assert!(rendered.contains("\"bad\""));
        assert!(rendered.contains("  Query output (1 row)\n  ┌"));
        for line in rendered.lines().skip(2) {
            assert!(line.starts_with("  "), "expected 2-space indent: {line:?}");
        }
    }

    #[test]
    fn renders_violated_with_zero_total_input_rows() {
        let mut inputs = BTreeMap::new();
        inputs.insert(TableName::new("empty_tbl"), make_table(&["id"], Vec::new()));

        let report = FileReport {
            query: String::from("queries/zero.sql"),
            bound: 2,
            results: vec![LawResult {
                law: Law::PreservesSum {
                    input_table: TableName::new("empty_tbl"),
                    input_column: ColumnName::new("id"),
                    output_column: ColumnName::new("id"),
                },
                outcome: VerificationOutcome::Violated(Counterexample {
                    inputs,
                    output: make_table(&["id"], Vec::new()),
                }),
            }],
        };

        let rendered = render_to_string(&[report]);
        let expected = "\
==> queries/zero.sql (bound: 2)
FAIL  preserves_sum(empty_tbl.id -> id)  [counterexample found: 0 input rows]
  Input table: empty_tbl (0 rows)
  Query output (0 rows)
";
        assert_eq!(rendered, expected);
    }

    #[test]
    fn renders_violated_with_empty_input_and_output_tables() {
        let mut inputs = BTreeMap::new();
        inputs.insert(TableName::new("a_empty"), make_table(&["id"], Vec::new()));
        inputs.insert(
            TableName::new("b_single"),
            make_table(&["id"], vec![make_row(&[("id", CellValue::Int(7))])]),
        );

        let output = make_table(&["total"], Vec::new());

        let report = FileReport {
            query: String::from("queries/empty.sql"),
            bound: 2,
            results: vec![LawResult {
                law: Law::Unique { columns: vec![ColumnName::new("id")], nulls_distinct: true },
                outcome: VerificationOutcome::Violated(Counterexample { inputs, output }),
            }],
        };

        let rendered = render_to_string(&[report]);
        assert!(rendered.contains(
            "FAIL  unique(id, nulls_distinct = true)  [counterexample found: 1 input row]\n"
        ));
        assert!(
            rendered.contains("  Input table: a_empty (0 rows)\n  Input table: b_single (1 row)\n")
        );
        assert!(rendered.ends_with("  Query output (0 rows)\n"));
    }

    #[test]
    fn separates_multiple_file_reports_with_single_blank_line() {
        let reports = vec![
            FileReport {
                query: String::from("first.sql"),
                bound: 2,
                results: vec![LawResult {
                    law: Law::NotNull { column: ColumnName::new("a") },
                    outcome: VerificationOutcome::ProvenUpToBound { bound: 2 },
                }],
            },
            FileReport {
                query: String::from("second.sql"),
                bound: 3,
                results: vec![LawResult {
                    law: Law::NotNull { column: ColumnName::new("b") },
                    outcome: VerificationOutcome::ProvenUpToBound { bound: 3 },
                }],
            },
        ];

        let rendered = render_to_string(&reports);
        let expected = "\
==> first.sql (bound: 2)
PASS  not_null(a)  [proven up to 2 rows/table]

==> second.sql (bound: 3)
PASS  not_null(b)  [proven up to 3 rows/table]
";
        assert_eq!(rendered, expected);
    }

    #[test]
    fn renders_empty_report_slice_as_empty_output() {
        assert_eq!(render_to_string(&[]), "");
    }
}
