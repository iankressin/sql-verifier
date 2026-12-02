//! Command-line shell wiring the frontend and solver together.

mod args;
mod render_json;
mod render_text;
mod runner;

use std::ffi::OsString;
use std::io::Write;
use std::process::ExitCode;

use clap::Parser;

pub use args::{CheckArgs, Cli, Command, OutputFormat};
pub use runner::{FileReport, run};

pub fn run_from_iter<I, T>(args: I, out: &mut dyn Write, err_out: &mut dyn Write) -> ExitCode
where
    I: IntoIterator<Item = T>,
    T: Into<OsString> + Clone,
{
    match Cli::try_parse_from(args) {
        Ok(cli) => run(cli, out, err_out),
        Err(err) => {
            if err.use_stderr() {
                let _ = write!(err_out, "{err}");
            } else {
                if let Err(write_err) = write!(out, "{err}") {
                    let _ = writeln!(err_out, "failed to write output: {write_err}");
                    return ExitCode::from(2);
                }
            }
            ExitCode::from(u8::try_from(err.exit_code()).unwrap_or(2))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::process::ExitCode;

    use super::run_from_iter;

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
}
