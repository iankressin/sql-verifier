//! Command-line entry point for the SQL verifier.

use clap::Parser;

fn main() -> std::process::ExitCode {
    cli::run(cli::Cli::parse(), &mut std::io::stdout().lock(), &mut std::io::stderr().lock())
}
