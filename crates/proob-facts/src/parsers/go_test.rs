//! One `go test -json -run ^TestX$ .` run, as Go 1.25 prints it, read for
//! what happened to the one test it selected.
//!
//! Every line of stdout is one JSON event (`go doc test2json`); a line that is
//! not makes the report unreadable. An event with a `Test` is about that test
//! or subtest (`TestX/row`), one without is about the package or its build.
//! Classification fails closed: `Passed` needs exactly one `run` and one
//! `pass` of exactly the test, no skipped subtest, and a package that passed
//! too. A package that ran nothing also ends in `pass`, so the package's own
//! event never stands for the test's.
use crate::error::ParseError;
use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Event {
    action: String,
    #[serde(default)]
    test: Option<String>,
    #[serde(default)]
    output: String,
    #[serde(default)]
    failed_build: Option<String>,
}

/// What happened to the selected test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GoTestClass {
    Passed,
    Failed,
    /// The test, or the named subtest of a passing one, was skipped.
    Skipped {
        name: String,
    },
    /// It started and nothing says how it ended: the process exited or was killed under it.
    Unfinished,
    /// It passed, but the package did not.
    PackageFailed,
    /// More than one test of this name ran (`foo` and `foo_test` in one directory, `-cpu=1,2`).
    RanTwice,
    /// The package was run and holds no such test, or never started it.
    NotRun,
    /// The package was not built (a compile error, a vet finding, a missing module).
    NotBuilt,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoTestReport {
    pub class: GoTestClass,
    /// What the test and its subtests printed.
    pub printed: String,
    /// What the build and the package printed.
    pub package: String,
}

/// Reads the run of `name` from stdout.
pub fn parse_go_test(text: &str, name: &str) -> Result<GoTestReport, ParseError> {
    let events = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            serde_json::from_str::<Event>(l)
                .map_err(|_| ParseError::Schema(format!("not a `go test -json` event: {l}")))
        })
        .collect::<Result<Vec<Event>, ParseError>>()?;
    let output = |of_test: bool| -> String {
        events.iter().filter(|e| e.test.is_some() == of_test).map(|e| e.output.as_str()).collect()
    };
    Ok(GoTestReport { class: classify(&events, name), printed: output(true), package: output(false) })
}

fn classify(events: &[Event], name: &str) -> GoTestClass {
    let own = |action: &str| events.iter().filter(|e| e.test.as_deref() == Some(name) && e.action == action).count();
    let package = |action: &str| events.iter().any(|e| e.test.is_none() && e.action == action);
    let skipped = events.iter().filter(|e| e.action == "skip").find_map(|e| {
        e.test.clone().filter(|t| t == name || t.strip_prefix(name).is_some_and(|rest| rest.starts_with('/')))
    });
    let not_built = package("build-fail") || events.iter().any(|e| e.failed_build.is_some());
    match (own("run"), own("pass"), own("fail"), skipped) {
        (0, 0, 0, None) if not_built => GoTestClass::NotBuilt,
        (0, ..) => GoTestClass::NotRun,
        (1, 0, 1, _) => GoTestClass::Failed,
        (1, 0 | 1, 0, Some(name)) => GoTestClass::Skipped { name },
        (1, 0, 0, None) => GoTestClass::Unfinished,
        (1, 1, 0, None) if package("pass") && !package("fail") => GoTestClass::Passed,
        (1, 1, 0, None) => GoTestClass::PackageFailed,
        _ => GoTestClass::RanTwice,
    }
}

/// The fields of `go list -e -json .` that say which test files are built.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct GoPackage {
    test_go_files: Vec<String>,
    #[serde(rename = "XTestGoFiles")]
    x_test_go_files: Vec<String>,
    error: Option<GoListError>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct GoListError {
    err: String,
}

impl GoPackage {
    /// Whether `file` is one of the test files this build compiles.
    pub fn builds(&self, file: &str) -> bool {
        self.test_go_files.iter().chain(&self.x_test_go_files).any(|f| f == file)
    }

    /// What `go list` found wrong with the package.
    pub fn error(&self) -> Option<&str> {
        self.error.as_ref().map(|e| e.err.as_str())
    }
}

pub fn parse_package(text: &str) -> Result<GoPackage, ParseError> {
    serde_json::from_str(text).map_err(|e| ParseError::Schema(e.to_string()))
}

/// A module the build uses, from `go list -m -e -json <path>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoModule {
    pub version: String,
    /// Replaced by a fork or a directory: the version says nothing of its code.
    pub replaced: bool,
}

impl GoModule {
    /// Whether this is a release before `major.minor`, as far as its version tells.
    pub fn is_before(&self, (major, minor): (u32, u32)) -> bool {
        let mut parts = self.version.trim_start_matches('v').split('.').map(|p| p.parse::<u32>().ok());
        match (parts.next().flatten(), parts.next().flatten()) {
            (Some(a), Some(b)) => !self.replaced && (a, b) < (major, minor),
            _ => false,
        }
    }
}

/// `None` for a module the build does not use, which has no version.
pub fn parse_module(text: &str) -> Option<GoModule> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let version = value.get("Version")?.as_str()?.to_string();
    Some(GoModule { version, replaced: value.get("Replace").is_some() })
}
