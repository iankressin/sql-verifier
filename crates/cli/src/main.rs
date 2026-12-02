//! Command-line entry point for the SQL verifier.

use std::io;
use std::process::ExitCode;

use clap::Parser;
use cli::{Cli, run};

fn main() -> ExitCode {
    let args = Cli::parse();
    run(args, &mut io::stdout().lock(), &mut io::stderr().lock())
}
