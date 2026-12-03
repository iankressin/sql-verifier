//! Command-line entry point for the SQL verifier.

use std::io;
use std::process::ExitCode;

use clap::Parser;

fn main() -> ExitCode {
    cli::run(cli::Cli::parse(), &mut io::stdout().lock(), &mut io::stderr().lock())
}
