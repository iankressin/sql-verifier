use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use miette::{GraphicalReportHandler, GraphicalTheme};
use sqlws_frontend::{ErrorSource, FrontendError, PreparedQuery, SchemaSpec};
use sqlws_ir::{LawResult, VerificationOutcome};

use crate::CheckArgs;
use crate::render::{FileReport, Report};

struct SourceFile {
    display_path: String,
    text: String,
}

#[derive(Clone, Copy)]
enum SourceKind {
    Schema,
    Query,
}

impl SourceKind {
    fn label(self) -> &'static str {
        match self {
            Self::Schema => "schema",
            Self::Query => "query",
        }
    }
}

struct PreparedFile {
    query: String,
    prepared: PreparedQuery,
}

pub(crate) fn check(args: &CheckArgs, out: &mut dyn Write) -> Result<ExitCode, String> {
    let schema = read_source(&args.schema, SourceKind::Schema)?;
    let spec = sqlws_frontend::parse_schema_toml(&schema.text)
        .map_err(|err| render_frontend_error(err, &schema))?;
    let prepare = |path: &PathBuf| prepare_query(path, &schema, &spec, args.bound);
    let prepared: Vec<_> = args.queries.iter().map(prepare).collect::<Result<_, _>>()?;
    let reports: Vec<_> = prepared.into_iter().map(verify_query).collect::<Result<_, _>>()?;
    let report = Report { schema: &schema.display_path, files: &reports };
    report.write(args.format, out).map_err(|err| format!("failed to write output: {err}"))?;
    Ok(compute_exit_code(&reports))
}

fn read_source(path: &Path, kind: SourceKind) -> Result<SourceFile, String> {
    let display_path = display_path(path, cfg!(windows));
    let text = fs::read_to_string(path)
        .map_err(|err| format!("failed to read {} `{display_path}`: {err}", kind.label()))?;
    Ok(SourceFile { display_path, text })
}

fn prepare_query(
    path: &Path,
    schema: &SourceFile,
    spec: &SchemaSpec,
    bound: Option<usize>,
) -> Result<PreparedFile, String> {
    let query = read_source(path, SourceKind::Query)?;
    let prepared = sqlws_frontend::prepare_query(&query.text, spec, bound).map_err(|err| {
        let source = match err.error_source() {
            ErrorSource::Schema => schema,
            ErrorSource::Query => &query,
        };
        render_frontend_error(err, source)
    })?;
    Ok(PreparedFile { query: query.display_path, prepared })
}

fn verify_query(PreparedFile { query, prepared }: PreparedFile) -> Result<FileReport, String> {
    let results = sqlws_solver::verify(&prepared.plan, &prepared.spec)
        .map_err(|err| format!("solver error for `{query}`: {err}"))?;
    Ok(FileReport { query, bound: prepared.spec.max_bound, results })
}

fn render_frontend_error(err: FrontendError, source: &SourceFile) -> String {
    let source_line = match err.span() {
        Some(_) => String::new(),
        None => format!("source: {}\n", source.display_path),
    };
    let report = err.into_miette_report(source.display_path.clone(), source.text.clone());
    let handler =
        GraphicalReportHandler::new_themed(GraphicalTheme::unicode_nocolor()).with_width(100);
    let mut rendered = String::new();
    match handler.render_report(&mut rendered, report.as_ref()) {
        Ok(()) => format!("{source_line}{}", rendered.trim_end_matches('\n')),
        Err(_) => format!("{source_line}{report}"),
    }
}

fn display_path(path: &Path, is_windows: bool) -> String {
    let raw = path.to_string_lossy();
    if is_windows { raw.replace('\\', "/") } else { raw.into_owned() }
}

fn compute_exit_code(reports: &[FileReport]) -> ExitCode {
    let severity = |result: &LawResult| match result.outcome {
        VerificationOutcome::ProvenUpToBound { .. } => 0,
        VerificationOutcome::Violated(_) => 1,
        VerificationOutcome::Unsupported(_) => 2,
    };
    let results = reports.iter().flat_map(|report| &report.results);
    ExitCode::from(results.map(severity).max().unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};
    use std::process::ExitCode;

    use sqlws_frontend::{FrontendError, TextSpan};
    use sqlws_ir::{
        ColumnName, Counterexample, Law, LawResult, TableInstance, VerificationOutcome,
    };

    use super::{SourceFile, compute_exit_code, display_path, render_frontend_error};
    use crate::render::FileReport;
    use crate::{CheckArgs, Cli, OutputFormat, run, write_failure};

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
            display_path(Path::new(r"queries\nested\check.sql"), true),
            "queries/nested/check.sql"
        );
        assert_eq!(
            display_path(Path::new(r"queries\nested\check.sql"), false),
            r"queries\nested\check.sql"
        );
        assert_eq!(
            display_path(Path::new("queries/check.sql"), cfg!(windows)),
            "queries/check.sql"
        );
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
        let source =
            SourceFile { display_path: String::from("queries/bad.sql"), text: String::from(sql) };

        let mut first = Vec::new();
        let mut second = Vec::new();
        assert_exit_code(
            write_failure(&render_frontend_error(err.clone(), &source), &mut first),
            2,
        );
        write_failure(&render_frontend_error(err, &source), &mut second);

        assert_eq!(first, second);
        let rendered = String::from_utf8(first).expect("miette output should be valid UTF-8");
        assert!(!rendered.contains('\x1b'));
        assert!(rendered.contains("unknown directive `@bogus`"));
        assert!(rendered.contains("queries/bad.sql"));
        assert!(rendered.ends_with('\n'));
        assert!(!rendered.ends_with("\n\n"));

        let unspanned = render_frontend_error(
            FrontendError::EmptyQuery,
            &SourceFile { display_path: String::from("queries/empty.sql"), text: String::new() },
        );
        let mut unspanned_buf = Vec::new();
        write_failure(&unspanned, &mut unspanned_buf);
        let unspanned_rendered =
            String::from_utf8(unspanned_buf).expect("miette output should be valid UTF-8");
        assert!(!unspanned_rendered.contains('\x1b'));
        assert!(unspanned_rendered.contains("query contains no SQL statement"));
        assert!(unspanned_rendered.contains("source: queries/empty.sql"));
        assert!(unspanned_rendered.ends_with('\n'));
        assert!(!unspanned_rendered.ends_with("\n\n"));

        let schema_report = render_frontend_error(
            FrontendError::EmptyCatalog,
            &SourceFile { display_path: String::from("schemas/empty.toml"), text: String::new() },
        );
        let mut schema_buf = Vec::new();
        write_failure(&schema_report, &mut schema_buf);
        let schema_rendered = String::from_utf8(schema_buf).expect("stderr should be valid UTF-8");
        assert!(schema_rendered.contains("source: schemas/empty.toml"));
    }

    #[test]
    fn missing_schema_file_returns_two_with_empty_stdout_and_stderr_message() {
        let missing = PathBuf::from("definitely_missing_schema_file_for_cli_runner_test.toml");
        let cli = Cli::Check(CheckArgs {
            schema: missing,
            bound: None,
            format: OutputFormat::Json,
            queries: vec![PathBuf::from("queries/sample.sql")],
        });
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
        let cli = Cli::Check(CheckArgs {
            schema: PathBuf::from("tests/fixtures/schema.toml"),
            bound: None,
            format: OutputFormat::Text,
            queries: vec![PathBuf::from("tests/fixtures/passing_order_totals.sql")],
        });
        let mut out = FailingWriter;
        let mut err_out = Vec::new();

        let code = run(cli, &mut out, &mut err_out);
        assert_exit_code(code, 2);
        let stderr = String::from_utf8(err_out).expect("stderr should be valid UTF-8");
        assert!(stderr.contains("failed to write output"));
    }
}
