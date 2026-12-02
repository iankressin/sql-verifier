use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::ExitCode;

use frontend::{ErrorSource, FrontendError, PreparedQuery, SchemaSpec};
use ir::{LawResult, VerificationOutcome};
use miette::{GraphicalReportHandler, GraphicalTheme, Report};
use serde::Serialize;

use crate::args::{CheckArgs, Cli, Command, OutputFormat};
use crate::{render_json, render_text};

#[derive(Debug, Serialize)]
pub struct FileReport {
    pub query: String,
    pub bound: usize,
    pub results: Vec<LawResult>,
}

struct LoadedSchema {
    display_path: String,
    source_text: String,
    spec: SchemaSpec,
}

struct PreparedFile {
    query: String,
    prepared: PreparedQuery,
}

pub fn run(cli: Cli, out: &mut dyn Write, err_out: &mut dyn Write) -> ExitCode {
    match cli.command {
        Command::Check(args) => run_check(&args, out, err_out),
    }
}

fn run_check(args: &CheckArgs, out: &mut dyn Write, err_out: &mut dyn Write) -> ExitCode {
    let schema = match load_schema(&args.schema, err_out) {
        Ok(schema) => schema,
        Err(code) => return code,
    };
    let prepared_files = match prepare_queries(args, &schema, err_out) {
        Ok(files) => files,
        Err(code) => return code,
    };
    let reports = match verify_queries(prepared_files, err_out) {
        Ok(reports) => reports,
        Err(code) => return code,
    };
    if let Err(code) = write_report(args.format, &schema.display_path, &reports, out, err_out) {
        return code;
    }
    compute_exit_code(&reports)
}

fn display_path(path: &Path) -> String {
    normalize_display_path(&path.to_string_lossy(), cfg!(windows))
}

fn normalize_display_path(raw: &str, is_windows: bool) -> String {
    if is_windows { raw.replace('\\', "/") } else { raw.to_owned() }
}

fn write_miette_report(report: &Report, source_path: Option<&str>, err_out: &mut dyn Write) {
    let handler =
        GraphicalReportHandler::new_themed(GraphicalTheme::unicode_nocolor()).with_width(100);
    let mut buf = String::new();
    if let Some(source_path) = source_path {
        let _ = writeln!(err_out, "source: {source_path}");
    }
    if handler.render_report(&mut buf, report.as_ref()).is_ok() {
        let trimmed = buf.trim_end_matches('\n');
        let _ = writeln!(err_out, "{trimmed}");
    } else {
        let _ = writeln!(err_out, "{report}");
    }
}

fn load_schema(path: &Path, err_out: &mut dyn Write) -> Result<LoadedSchema, ExitCode> {
    let display = display_path(path);
    let source_text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) => {
            let _ = writeln!(err_out, "failed to read schema `{display}`: {err}");
            return Err(ExitCode::from(2));
        }
    };
    let spec = match frontend::parse_schema_toml(&source_text) {
        Ok(spec) => spec,
        Err(err) => {
            let (report, source_path) = frontend_error_report(err, display, source_text);
            write_miette_report(&report, source_path.as_deref(), err_out);
            return Err(ExitCode::from(2));
        }
    };
    Ok(LoadedSchema { display_path: display, source_text, spec })
}

fn frontend_error_report(
    err: FrontendError,
    source_path: String,
    source_text: String,
) -> (Report, Option<String>) {
    let explicit_source_path = err.span().is_none().then(|| source_path.clone());
    let report = err.into_miette_report(source_path, source_text);
    (report, explicit_source_path)
}

fn prepare_single_query(
    path: &Path,
    schema: &LoadedSchema,
    bound: Option<usize>,
    err_out: &mut dyn Write,
) -> Result<PreparedFile, ExitCode> {
    let query_display = display_path(path);
    let sql_text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) => {
            let _ = writeln!(err_out, "failed to read query `{query_display}`: {err}");
            return Err(ExitCode::from(2));
        }
    };
    let prepared = match frontend::prepare_query(&sql_text, &schema.spec, bound) {
        Ok(prepared) => prepared,
        Err(err) => {
            let (source_path, source_text) = match err.error_source() {
                ErrorSource::Schema => (schema.display_path.clone(), schema.source_text.clone()),
                ErrorSource::Query => (query_display, sql_text),
            };
            let (report, explicit_source_path) =
                frontend_error_report(err, source_path, source_text);
            write_miette_report(&report, explicit_source_path.as_deref(), err_out);
            return Err(ExitCode::from(2));
        }
    };
    Ok(PreparedFile { query: query_display, prepared })
}

fn prepare_queries(
    args: &CheckArgs,
    schema: &LoadedSchema,
    err_out: &mut dyn Write,
) -> Result<Vec<PreparedFile>, ExitCode> {
    let mut prepared_files = Vec::with_capacity(args.queries.len());
    for query_path in &args.queries {
        let prepared = prepare_single_query(query_path, schema, args.bound, err_out)?;
        prepared_files.push(prepared);
    }
    Ok(prepared_files)
}

fn verify_queries(
    prepared_files: Vec<PreparedFile>,
    err_out: &mut dyn Write,
) -> Result<Vec<FileReport>, ExitCode> {
    let mut reports = Vec::with_capacity(prepared_files.len());
    for file in prepared_files {
        let results = match solver::verify(&file.prepared.plan, &file.prepared.spec) {
            Ok(results) => results,
            Err(err) => {
                let _ = writeln!(err_out, "solver error for `{}`: {err}", file.query);
                return Err(ExitCode::from(2));
            }
        };
        reports.push(FileReport {
            query: file.query,
            bound: file.prepared.spec.max_bound,
            results,
        });
    }
    Ok(reports)
}

fn write_report(
    format: OutputFormat,
    schema_display: &str,
    reports: &[FileReport],
    out: &mut dyn Write,
    err_out: &mut dyn Write,
) -> Result<(), ExitCode> {
    let write_result = match format {
        OutputFormat::Text => render_text::write_text_report(reports, out),
        OutputFormat::Json => render_json::write_json_report(schema_display, reports, out),
    };
    if let Err(err) = write_result {
        let _ = writeln!(err_out, "failed to write output: {err}");
        return Err(ExitCode::from(2));
    }
    Ok(())
}

fn compute_exit_code(reports: &[FileReport]) -> ExitCode {
    let mut has_violated = false;
    for result in reports.iter().flat_map(|report| &report.results) {
        match &result.outcome {
            VerificationOutcome::Unsupported(_) => return ExitCode::from(2),
            VerificationOutcome::Violated(_) => has_violated = true,
            VerificationOutcome::ProvenUpToBound { .. } => {}
        }
    }
    if has_violated { ExitCode::from(1) } else { ExitCode::from(0) }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::process::ExitCode;

    use frontend::{FrontendError, TextSpan};
    use ir::{ColumnName, Counterexample, Law, LawResult, TableInstance, VerificationOutcome};

    use super::{
        FileReport, compute_exit_code, display_path, frontend_error_report, normalize_display_path,
        run, write_miette_report, write_report,
    };
    use crate::args::{CheckArgs, Cli, Command, OutputFormat};

    fn assert_exit_code(actual: ExitCode, expected: u8) {
        assert_eq!(format!("{actual:?}"), format!("{:?}", ExitCode::from(expected)));
    }

    fn sample_law() -> Law {
        Law::NotNull { column: ColumnName::new("id") }
    }

    fn empty_counterexample() -> Counterexample {
        Counterexample { inputs: BTreeMap::new(), output: TableInstance::default() }
    }

    fn report_with_outcomes(outcomes: Vec<VerificationOutcome>) -> FileReport {
        let results =
            outcomes.into_iter().map(|outcome| LawResult { law: sample_law(), outcome }).collect();
        FileReport { query: String::from("queries/sample.sql"), bound: 2, results }
    }

    #[test]
    fn display_path_normalizes_windows_backslashes_to_forward_slashes() {
        assert_eq!(
            normalize_display_path(r"queries\nested\check.sql", true),
            "queries/nested/check.sql"
        );
        assert_eq!(
            normalize_display_path(r"queries\nested\check.sql", false),
            r"queries\nested\check.sql"
        );
        assert_eq!(display_path(Path::new("queries/check.sql")), "queries/check.sql");
    }

    #[test]
    fn compute_exit_code_for_empty_and_all_proven_returns_zero() {
        assert_exit_code(compute_exit_code(&[]), 0);
        let reports = vec![report_with_outcomes(vec![
            VerificationOutcome::ProvenUpToBound { bound: 2 },
            VerificationOutcome::ProvenUpToBound { bound: 3 },
        ])];
        assert_exit_code(compute_exit_code(&reports), 0);
    }

    #[test]
    fn compute_exit_code_for_violated_returns_one() {
        let reports = vec![report_with_outcomes(vec![
            VerificationOutcome::ProvenUpToBound { bound: 2 },
            VerificationOutcome::Violated(empty_counterexample()),
        ])];
        assert_exit_code(compute_exit_code(&reports), 1);
    }

    #[test]
    fn compute_exit_code_for_unsupported_and_mixed_returns_two() {
        let unsupported_only = vec![report_with_outcomes(vec![VerificationOutcome::Unsupported(
            String::from("window function"),
        )])];
        assert_exit_code(compute_exit_code(&unsupported_only), 2);

        let mixed_violated_first = vec![
            report_with_outcomes(vec![VerificationOutcome::Violated(empty_counterexample())]),
            report_with_outcomes(vec![VerificationOutcome::Unsupported(String::from("cte"))]),
        ];
        assert_exit_code(compute_exit_code(&mixed_violated_first), 2);

        let mixed_unsupported_first = vec![
            report_with_outcomes(vec![VerificationOutcome::Unsupported(String::from("cte"))]),
            report_with_outcomes(vec![VerificationOutcome::Violated(empty_counterexample())]),
        ];
        assert_exit_code(compute_exit_code(&mixed_unsupported_first), 2);
    }

    #[test]
    fn write_miette_report_is_deterministic_without_ansi_escapes() {
        let sql = "-- @bogus\nSELECT 1;";
        let err = FrontendError::UnknownDirective {
            name: String::from("bogus"),
            span: TextSpan { offset: 3, len: 6 },
        };
        let report = err.into_miette_report("queries/bad.sql", sql);

        let mut first = Vec::new();
        let mut second = Vec::new();
        write_miette_report(&report, None, &mut first);
        write_miette_report(&report, None, &mut second);

        assert_eq!(first, second);
        let rendered = String::from_utf8(first).expect("miette output should be valid UTF-8");
        assert!(!rendered.contains('\x1b'));
        assert!(rendered.contains("unknown directive `@bogus`"));
        assert!(rendered.contains("queries/bad.sql"));
        assert!(rendered.ends_with('\n'));
        assert!(!rendered.ends_with("\n\n"));

        let (unspanned, source_path) = frontend_error_report(
            FrontendError::EmptyQuery,
            String::from("queries/empty.sql"),
            String::new(),
        );
        let mut unspanned_buf = Vec::new();
        write_miette_report(&unspanned, source_path.as_deref(), &mut unspanned_buf);
        let unspanned_rendered =
            String::from_utf8(unspanned_buf).expect("miette output should be valid UTF-8");
        assert!(!unspanned_rendered.contains('\x1b'));
        assert!(unspanned_rendered.contains("query contains no SQL statement"));
        assert!(unspanned_rendered.contains("source: queries/empty.sql"));
        assert!(unspanned_rendered.ends_with('\n'));
        assert!(!unspanned_rendered.ends_with("\n\n"));

        let (schema_report, schema_path) = frontend_error_report(
            FrontendError::EmptyCatalog,
            String::from("schemas/empty.toml"),
            String::new(),
        );
        let mut schema_buf = Vec::new();
        write_miette_report(&schema_report, schema_path.as_deref(), &mut schema_buf);
        let schema_rendered = String::from_utf8(schema_buf).expect("stderr should be valid UTF-8");
        assert!(schema_rendered.contains("source: schemas/empty.toml"));
    }

    #[test]
    fn missing_schema_file_returns_two_with_empty_stdout_and_stderr_message() {
        let missing = PathBuf::from("definitely_missing_schema_file_for_cli_runner_test.toml");
        let cli = Cli {
            command: Command::Check(CheckArgs {
                schema: missing,
                bound: None,
                format: OutputFormat::Json,
                queries: vec![PathBuf::from("queries/sample.sql")],
            }),
        };
        let mut out = Vec::new();
        let mut err_out = Vec::new();

        let code = run(cli, &mut out, &mut err_out);

        assert_exit_code(code, 2);
        assert!(out.is_empty());
        let stderr = String::from_utf8(err_out).expect("stderr should be valid UTF-8");
        assert!(stderr.contains("definitely_missing_schema_file_for_cli_runner_test.toml"));
        assert!(stderr.contains("failed to read schema"));
    }

    struct FailingWriter;

    impl std::io::Write for FailingWriter {
        fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "broken pipe"))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn write_report_io_error_returns_two_and_logs_to_stderr() {
        let reports =
            vec![report_with_outcomes(vec![VerificationOutcome::ProvenUpToBound { bound: 2 }])];
        let mut out = FailingWriter;
        let mut err_out = Vec::new();

        let err = write_report(OutputFormat::Text, "schema.toml", &reports, &mut out, &mut err_out)
            .unwrap_err();
        assert_exit_code(err, 2);
        let stderr = String::from_utf8(err_out).expect("stderr should be valid UTF-8");
        assert!(stderr.contains("failed to write output"));
    }
}
