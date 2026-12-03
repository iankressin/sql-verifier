//! Command-line shell wiring the frontend and solver together.

mod render;
mod runner;

use std::ffi::OsString;
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Args, Parser, ValueEnum};

#[derive(Debug, Parser)]
#[command(name = "sql-verifier", version, about = "Static SQL law verifier")]
pub enum Cli {
    Check(CheckArgs),
}

#[derive(Debug, Args)]
pub struct CheckArgs {
    #[arg(long)]
    pub schema: PathBuf,
    #[arg(long)]
    pub bound: Option<usize>,
    #[arg(long, value_enum, default_value_t = OutputFormat::Text)]
    pub format: OutputFormat,
    #[arg(required = true)]
    pub queries: Vec<PathBuf>,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, ValueEnum)]
pub enum OutputFormat {
    Text,
    Json,
}

pub fn run_from_iter<I, T>(args: I, out: &mut dyn Write, err_out: &mut dyn Write) -> ExitCode
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    let err = match Cli::try_parse_from(args) {
        Ok(cli) => return run(cli, out, err_out),
        Err(err) => err,
    };
    if err.use_stderr() {
        let _ = write!(err_out, "{err}");
    } else if let Err(write_err) = write!(out, "{err}") {
        return write_failure(&format!("failed to write output: {write_err}"), err_out);
    }
    ExitCode::from(u8::try_from(err.exit_code()).unwrap_or(2))
}

pub fn run(cli: Cli, out: &mut dyn Write, err_out: &mut dyn Write) -> ExitCode {
    let Cli::Check(args) = cli;
    runner::check(&args, out).unwrap_or_else(|diagnostic| write_failure(&diagnostic, err_out))
}

fn write_failure(diagnostic: &str, err_out: &mut dyn Write) -> ExitCode {
    let _ = writeln!(err_out, "{diagnostic}");
    ExitCode::from(2)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::process::ExitCode;

    use clap::{CommandFactory, Parser};

    use super::{Cli, OutputFormat, run_from_iter};

    fn assert_exit_code(actual: ExitCode, expected: u8) {
        assert_eq!(format!("{actual:?}"), format!("{:?}", ExitCode::from(expected)));
    }

    #[test]
    fn help_and_version_write_to_stdout_with_exit_zero() {
        let mut help_out = Vec::new();
        let mut help_err = Vec::new();
        let help_code = run_from_iter(["sql-verifier", "--help"], &mut help_out, &mut help_err);
        assert_exit_code(help_code, 0);
        assert!(!help_out.is_empty());
        assert!(help_err.is_empty());

        let mut ver_out = Vec::new();
        let mut ver_err = Vec::new();
        let ver_code = run_from_iter(["sql-verifier", "--version"], &mut ver_out, &mut ver_err);
        assert_exit_code(ver_code, 0);
        let ver_text = String::from_utf8(ver_out).unwrap();
        assert!(ver_text.contains(env!("CARGO_PKG_VERSION")));
        assert!(ver_err.is_empty());
    }

    #[test]
    fn missing_subcommand_writes_to_stderr_with_exit_two() {
        let mut out = Vec::new();
        let mut err = Vec::new();
        let code = run_from_iter(["sql-verifier"], &mut out, &mut err);
        assert_exit_code(code, 2);
        assert!(out.is_empty());
        assert!(!err.is_empty());
    }

    #[test]
    fn command_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn parses_trailing_flags_after_queries() {
        let cli = Cli::try_parse_from([
            "sql-verifier",
            "check",
            "--schema",
            "schema.toml",
            "a.sql",
            "b.sql",
            "--bound",
            "2",
            "--format",
            "json",
        ])
        .unwrap();
        let Cli::Check(args) = cli;
        assert_eq!(args.schema, PathBuf::from("schema.toml"));
        assert_eq!(args.bound, Some(2));
        assert_eq!(args.format, OutputFormat::Json);
        assert_eq!(args.queries, vec![PathBuf::from("a.sql"), PathBuf::from("b.sql")]);
    }

    #[test]
    fn defaults_format_to_text_and_bound_to_none() {
        let cli =
            Cli::try_parse_from(["sql-verifier", "check", "--schema", "s.toml", "q.sql"]).unwrap();
        let Cli::Check(args) = cli;
        assert_eq!(args.bound, None);
        assert_eq!(args.format, OutputFormat::Text);
        assert_eq!(args.queries, vec![PathBuf::from("q.sql")]);
    }

    #[test]
    fn rejects_invalid_format_and_missing_queries() {
        assert!(
            Cli::try_parse_from([
                "sql-verifier",
                "check",
                "--schema",
                "s.toml",
                "q.sql",
                "--format",
                "yaml",
            ])
            .is_err()
        );
        assert!(Cli::try_parse_from(["sql-verifier", "check", "--schema", "s.toml"]).is_err());
    }

    #[test]
    fn parses_interleaved_flags_between_positional_queries() {
        let cli = Cli::try_parse_from([
            "sql-verifier",
            "check",
            "a.sql",
            "--schema",
            "s.toml",
            "b.sql",
            "--bound",
            "2",
        ])
        .unwrap();
        let Cli::Check(args) = cli;
        assert_eq!(args.schema, PathBuf::from("s.toml"));
        assert_eq!(args.bound, Some(2));
        assert_eq!(args.queries, vec![PathBuf::from("a.sql"), PathBuf::from("b.sql")]);
    }
}
