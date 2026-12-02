use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

#[derive(Debug, Parser)]
#[command(name = "sql-verifier", version, about = "Static SQL law verifier")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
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

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use clap::{CommandFactory, Parser};

    use super::{Cli, Command, OutputFormat};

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
        let Command::Check(args) = cli.command;
        assert_eq!(args.schema, PathBuf::from("schema.toml"));
        assert_eq!(args.bound, Some(2));
        assert_eq!(args.format, OutputFormat::Json);
        assert_eq!(args.queries, vec![PathBuf::from("a.sql"), PathBuf::from("b.sql")]);
    }

    #[test]
    fn defaults_format_to_text_and_bound_to_none() {
        let cli =
            Cli::try_parse_from(["sql-verifier", "check", "--schema", "s.toml", "q.sql"]).unwrap();
        let Command::Check(args) = cli.command;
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
        let Command::Check(args) = cli.command;
        assert_eq!(args.schema, PathBuf::from("s.toml"));
        assert_eq!(args.bound, Some(2));
        assert_eq!(args.queries, vec![PathBuf::from("a.sql"), PathBuf::from("b.sql")]);
    }
}
