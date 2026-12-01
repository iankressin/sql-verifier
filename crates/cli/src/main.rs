//! Command-line entry point for the SQL verifier.
//!
//! All output goes through an injected [`std::io::Write`] so rendering is unit-testable.

use std::io::{self, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    match run(io::stdout().lock()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

fn run(mut out: impl Write) -> io::Result<()> {
    writeln!(out, "sql-verifier {}", env!("CARGO_PKG_VERSION"))
}

#[cfg(test)]
mod tests {
    use super::run;

    #[test]
    fn run_writes_version_banner() {
        let mut out = Vec::new();
        run(&mut out).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            format!("sql-verifier {}\n", env!("CARGO_PKG_VERSION"))
        );
    }
}
