//! Command-line entry point for the SQL verifier.

fn main() -> std::process::ExitCode {
    sqlws::run(std::env::args_os(), &mut std::io::stdout().lock(), &mut std::io::stderr().lock())
        .into()
}
