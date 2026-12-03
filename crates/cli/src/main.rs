//! Command-line entry point for the SQL verifier.

use clap::Parser;

fn main() -> std::process::ExitCode {
    sqlws::run(sqlws::Cli::parse(), &mut std::io::stdout().lock(), &mut std::io::stderr().lock())
}
