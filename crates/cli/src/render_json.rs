use std::io::{self, Write};

use serde::Serialize;

use crate::runner::FileReport;

#[derive(Debug, Serialize)]
struct JsonReport<'a> {
    schema: &'a str,
    files: &'a [FileReport],
}

pub(crate) fn write_json_report(
    schema: &str,
    files: &[FileReport],
    out: &mut dyn Write,
) -> io::Result<()> {
    let report = JsonReport { schema, files };
    serde_json::to_writer_pretty(&mut *out, &report).map_err(io::Error::from)?;
    writeln!(out)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use ir::{
        CellValue, ColumnName, Counterexample, Law, LawResult, Row, TableInstance, TableName,
        VerificationOutcome,
    };

    use super::write_json_report;
    use crate::runner::FileReport;

    fn render_json(schema: &str, files: &[FileReport]) -> String {
        let mut buf = Vec::new();
        write_json_report(schema, files, &mut buf).unwrap();
        String::from_utf8(buf).unwrap()
    }

    #[test]
    fn renders_empty_files_pretty_json_with_trailing_newline() {
        let output = render_json("schema.toml", &[]);
        assert!(output.ends_with('\n'));
        assert!(!output.ends_with("\n\n"));

        let parsed: serde_json::Value = serde_json::from_str(&output).unwrap();
        assert_eq!(
            parsed,
            serde_json::json!({
                "schema": "schema.toml",
                "files": []
            })
        );
    }

    fn sample_counterexample() -> Counterexample {
        let mut cells = BTreeMap::new();
        cells.insert(ColumnName::new("id"), CellValue::Int(1));
        cells.insert(ColumnName::new("flag"), CellValue::Bool(true));
        cells.insert(ColumnName::new("label"), CellValue::Text(String::from("x")));
        cells.insert(ColumnName::new("empty"), CellValue::Null);

        let mut inputs = BTreeMap::new();
        inputs.insert(
            TableName::new("orders"),
            TableInstance {
                columns: vec![
                    ColumnName::new("id"),
                    ColumnName::new("flag"),
                    ColumnName::new("label"),
                    ColumnName::new("empty"),
                ],
                rows: vec![Row { cells }],
            },
        );

        Counterexample { inputs, output: TableInstance::default() }
    }

    #[test]
    fn renders_all_outcomes_and_law_variants_in_pretty_json() {
        let files = vec![
            FileReport {
                query: String::from("q1.sql"),
                bound: 3,
                results: vec![
                    LawResult {
                        law: Law::Unique {
                            columns: vec![ColumnName::new("id")],
                            nulls_distinct: true,
                        },
                        outcome: VerificationOutcome::ProvenUpToBound { bound: 3 },
                    },
                    LawResult {
                        law: Law::NotNull { column: ColumnName::new("id") },
                        outcome: VerificationOutcome::Violated(sample_counterexample()),
                    },
                ],
            },
            FileReport {
                query: String::from("q2.sql"),
                bound: 2,
                results: vec![LawResult {
                    law: Law::PreservesSum {
                        input_table: TableName::new("orders"),
                        input_column: ColumnName::new("amount"),
                        output_column: ColumnName::new("total"),
                    },
                    outcome: VerificationOutcome::Unsupported(String::from("cte")),
                }],
            },
        ];

        let output = render_json("db/schema.toml", &files);
        assert!(output.ends_with('\n'));
        assert!(output.contains("\n  \"schema\": \"db/schema.toml\","));

        let parsed: serde_json::Value = serde_json::from_str(&output).unwrap();
        assert_eq!(parsed["schema"], "db/schema.toml");
        assert_eq!(parsed["files"].as_array().unwrap().len(), 2);
        assert_eq!(parsed["files"][0]["query"], "q1.sql");
        assert_eq!(parsed["files"][0]["bound"], 3);
        assert_eq!(parsed["files"][0]["results"][0]["outcome"]["ProvenUpToBound"]["bound"], 3);
        assert_eq!(parsed["files"][1]["results"][0]["outcome"]["Unsupported"], "cte");
    }
}
