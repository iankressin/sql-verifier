#![cfg(test)]

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use sqlws::ExitStatus;

const LAW_FIXTURES_DIR: &str = "tests/fixtures/laws";

#[derive(Clone, Copy, Debug)]
enum Verdict {
    Pass,
    Fail,
}

impl Verdict {
    const ALL: [Self; 2] = [Self::Pass, Self::Fail];

    const fn folder(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
        }
    }

    const fn exit_status(self) -> ExitStatus {
        match self {
            Self::Pass => ExitStatus::Pass,
            Self::Fail => ExitStatus::Violated,
        }
    }

    const fn outcome(self) -> &'static str {
        match self {
            Self::Pass => "Proven",
            Self::Fail => "Violated",
        }
    }

    const fn has_violation(self) -> bool {
        match self {
            Self::Pass => false,
            Self::Fail => true,
        }
    }
}

fn law_folders() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join(LAW_FIXTURES_DIR);
    let entries =
        fs::read_dir(&root).unwrap_or_else(|err| panic!("cannot list `{}`: {err}", root.display()));
    let mut folders: Vec<PathBuf> = entries
        .map(|entry| entry.expect("a fixture entry should be readable").path())
        .filter(|path| path.is_dir())
        .collect();
    folders.sort();
    folders
}

fn folder_name(folder: &Path) -> String {
    let name = folder.file_name().expect("a fixture folder should have a name");
    name.to_str().expect("a fixture folder name should be UTF-8").to_owned()
}

fn sql_files(folder: &Path, verdict: Verdict) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(folder.join(verdict.folder())) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .map(|entry| entry.expect("a fixture entry should be readable").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "sql"))
        .collect();
    files.sort();
    files
}

fn run_check_json(schema: &Path, query: &Path) -> (ExitStatus, serde_json::Value) {
    let args: Vec<OsString> = vec![
        "sqlws".into(),
        "check".into(),
        "--schema".into(),
        schema.into(),
        "--format".into(),
        "json".into(),
        query.into(),
    ];
    let mut out = Vec::new();
    let mut err_out = Vec::new();
    let status = sqlws::run(args, &mut out, &mut err_out);
    let stderr = String::from_utf8(err_out).expect("stderr should be valid UTF-8");
    assert!(stderr.is_empty(), "`{}`: expected empty stderr, got: {stderr}", query.display());
    let report = serde_json::from_slice(&out).expect("stdout should be valid JSON");
    (status, report)
}

fn assert_verdict(law: &str, schema: &Path, query: &Path, verdict: Verdict) {
    let (status, report) = run_check_json(schema, query);
    let shown = query.display();
    assert_eq!(status, verdict.exit_status(), "`{shown}` gave the wrong exit status: {report}");
    let results = report["files"][0]["results"].as_array().expect("results should be an array");
    assert!(!results.is_empty(), "`{shown}` should check at least one law");
    for result in results {
        assert_eq!(result["label"]["law"], law, "`{shown}` checks another law: {result}");
        let outcome = &result["outcome"];
        assert!(
            outcome.get(verdict.outcome()).is_some(),
            "`{shown}` should be {}: {result}",
            verdict.outcome(),
        );
        assert_eq!(
            result["violation"].is_string(),
            verdict.has_violation(),
            "`{shown}` has the wrong violation: {result}",
        );
    }
}

#[test]
fn every_law_fixture_gives_its_verdict() {
    let folders = law_folders();
    assert!(!folders.is_empty(), "expected at least one law fixture folder");
    for folder in &folders {
        let law = folder_name(folder);
        let schema = folder.join("schema.toml");
        for verdict in Verdict::ALL {
            for query in sql_files(folder, verdict) {
                assert_verdict(&law, &schema, &query, verdict);
            }
        }
    }
}

#[test]
fn every_directive_law_has_a_fixture_folder() {
    let folders = law_folders();
    let folder_names: BTreeSet<String> = folders.iter().map(|folder| folder_name(folder)).collect();
    let directive_laws: BTreeSet<String> =
        sqlws_frontend::directive_laws().iter().map(|law| law.as_str().to_owned()).collect();
    assert_eq!(folder_names, directive_laws);
    for folder in &folders {
        let shown = folder.display();
        assert!(folder.join("schema.toml").is_file(), "`{shown}` should have a schema.toml");
        for verdict in Verdict::ALL {
            assert!(
                !sql_files(folder, verdict).is_empty(),
                "`{shown}/{}` should hold at least one .sql file",
                verdict.folder(),
            );
        }
    }
}
