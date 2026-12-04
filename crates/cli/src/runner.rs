use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::thread;

use sqlws_frontend::{FrontendError, PreparedQuery, SchemaSpec};
use sqlws_ir::VerificationBound;
use sqlws_solver::SolverError;

use crate::CheckArgs;
use crate::render::{FileReport, Report};

#[derive(Debug)]
pub(crate) struct SourceFile {
    pub(crate) display_path: String,
    pub(crate) text: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SourceKind {
    Schema,
    Query,
}

impl SourceKind {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Schema => "schema",
            Self::Query => "query",
        }
    }
}

#[derive(Debug)]
pub(crate) enum CliError {
    ReadSource { kind: SourceKind, path: String, source: io::Error },
    Frontend { error: FrontendError, source: SourceFile },
    Solver { query: String, source: SolverError },
    WriteOutput(io::Error),
}

struct PreparedFile {
    query: String,
    prepared: PreparedQuery,
}

pub(crate) fn check(args: &CheckArgs) -> Result<Report, CliError> {
    let schema = read_source(&args.schema, SourceKind::Schema)?;
    let spec = match sqlws_frontend::parse_schema_toml(&schema.text) {
        Ok(spec) => spec,
        Err(error) => return Err(CliError::Frontend { error, source: schema }),
    };
    let prepare = |path: &PathBuf| prepare_query(path, &spec, args.bound);
    let prepared: Vec<_> = args.queries.iter().map(prepare).collect::<Result<_, _>>()?;
    let files = verify_all(prepared)?;
    Ok(Report { schema: schema.display_path, files })
}

fn read_source(path: &Path, kind: SourceKind) -> Result<SourceFile, CliError> {
    let display_path = display_path(path, cfg!(windows));
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(source) => return Err(CliError::ReadSource { kind, path: display_path, source }),
    };
    Ok(SourceFile { display_path, text })
}

fn prepare_query(
    path: &Path,
    spec: &SchemaSpec,
    bound: Option<VerificationBound>,
) -> Result<PreparedFile, CliError> {
    let query = read_source(path, SourceKind::Query)?;
    let prepared = match sqlws_frontend::prepare_query(&query.text, spec, bound) {
        Ok(prepared) => prepared,
        Err(error) => return Err(CliError::Frontend { error, source: query }),
    };
    Ok(PreparedFile { query: query.display_path, prepared })
}

fn verify_all(prepared: Vec<PreparedFile>) -> Result<Vec<FileReport>, CliError> {
    let worker_count =
        prepared.len().min(thread::available_parallelism().map_or(1, NonZeroUsize::get));
    if worker_count <= 1 {
        return prepared.into_iter().map(verify_query).collect();
    }

    let queue = Mutex::new(prepared.into_iter().enumerate());
    let results = Mutex::new(BTreeMap::new());

    thread::scope(|scope| {
        for _ in 0..worker_count {
            scope.spawn(|| run_worker(&queue, &results));
        }
    });

    results.into_inner().unwrap_or_else(PoisonError::into_inner).into_values().collect()
}

fn run_worker(
    queue: &Mutex<std::iter::Enumerate<std::vec::IntoIter<PreparedFile>>>,
    results: &Mutex<BTreeMap<usize, Result<FileReport, CliError>>>,
) {
    while let Some((index, file)) = next_job(queue) {
        let result = verify_query(file);
        results.lock().unwrap_or_else(PoisonError::into_inner).insert(index, result);
    }
}

fn next_job<I: Iterator>(queue: &Mutex<I>) -> Option<I::Item> {
    queue.lock().unwrap_or_else(PoisonError::into_inner).next()
}

fn verify_query(PreparedFile { query, prepared }: PreparedFile) -> Result<FileReport, CliError> {
    let results = match sqlws_solver::verify(&prepared.plan, &prepared.spec) {
        Ok(results) => results,
        Err(source) => return Err(CliError::Solver { query, source }),
    };
    Ok(FileReport { query, bound: prepared.spec.max_bound, results })
}

fn display_path(path: &Path, is_windows: bool) -> String {
    let raw = path.to_string_lossy();
    if is_windows { raw.replace('\\', "/") } else { raw.into_owned() }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{CliError, SourceKind, check, display_path};
    use crate::{CheckArgs, ExitStatus, OutputFormat};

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
    fn missing_schema_file_returns_read_source_error() {
        let missing = PathBuf::from("definitely_missing_schema_file_for_cli_runner_test.toml");
        let args = CheckArgs {
            schema: missing,
            bound: None,
            format: OutputFormat::Json,
            queries: vec![PathBuf::from("queries/sample.sql")],
        };

        let err = check(&args).unwrap_err();
        let CliError::ReadSource { kind, path, .. } = err else {
            panic!("expected ReadSource error, got: {err:?}");
        };
        assert_eq!(kind, SourceKind::Schema);
        assert!(path.contains("definitely_missing_schema_file_for_cli_runner_test.toml"));
    }

    #[test]
    fn multi_file_verification_preserves_exact_input_order() {
        let queries = vec![
            PathBuf::from("tests/fixtures/failing_left_join_fanout.sql"),
            PathBuf::from("tests/fixtures/passing_order_totals.sql"),
            PathBuf::from("tests/fixtures/bound_override.sql"),
        ];
        let args = CheckArgs {
            schema: PathBuf::from("tests/fixtures/schema.toml"),
            bound: None,
            format: OutputFormat::Text,
            queries,
        };

        let report = check(&args).expect("multi-file check should succeed");
        let ordered_queries: Vec<&str> =
            report.files.iter().map(|file| file.query.as_str()).collect();
        assert_eq!(
            ordered_queries,
            vec![
                "tests/fixtures/failing_left_join_fanout.sql",
                "tests/fixtures/passing_order_totals.sql",
                "tests/fixtures/bound_override.sql",
            ]
        );
        assert_eq!(report.exit_status(), ExitStatus::Violated);
    }
}
