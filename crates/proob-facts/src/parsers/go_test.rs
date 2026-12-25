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
    let not_built = package("build-fail")
        || events.iter().any(|e| {
            // Before Go 1.24 this line is all there is of a failed build.
            let line = e.output.trim_end();
            let says =
                line.starts_with("FAIL\t") && [" [build failed]", " [setup failed]"].iter().any(|s| line.ends_with(s));
            e.failed_build.is_some() || (e.test.is_none() && says)
        });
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

/// The version of a module replaced by a fork or a directory: its number would say nothing of the code.
pub const REPLACED: &str = "replaced";

/// A module the build uses, from `go list -m -e -json <path>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoModule {
    /// `v1.3.0`, or [`REPLACED`].
    pub version: String,
}

impl GoModule {
    /// Whether this is a release before `major.minor`, as far as its version tells.
    pub fn is_before(&self, (major, minor): (u32, u32)) -> bool {
        let mut parts = self.version.trim_start_matches('v').split('.').map(|p| p.parse::<u32>().ok());
        match (parts.next().flatten(), parts.next().flatten()) {
            (Some(a), Some(b)) => (a, b) < (major, minor),
            _ => false,
        }
    }
}

/// `None` for a module the build does not use, which has no version.
pub fn parse_module(text: &str) -> Option<GoModule> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let version = |module: &serde_json::Value| module.get("Version")?.as_str().map(str::to_string);
    let own = version(&value)?;
    let version = match value.get("Replace") {
        None => own,
        // The same module at another version.
        Some(other) if other.get("Path") == value.get("Path") => version(other).unwrap_or_else(|| REPLACED.into()),
        Some(_) => REPLACED.into(),
    };
    Some(GoModule { version })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_build_is_known_without_its_own_event() {
        let run = |line: &str| {
            let text = format!(
                "{{\"Action\":\"start\",\"Package\":\"p\"}}\n{{\"Action\":\"output\",\"Package\":\"p\",\"Output\":\"{line}\\n\"}}\n{{\"Action\":\"fail\",\"Package\":\"p\"}}\n"
            );
            parse_go_test(&text, "TestX").expect("reads").class
        };
        assert_eq!(run("FAIL\\tp [build failed]"), GoTestClass::NotBuilt);
        assert_eq!(run("FAIL\\tp [setup failed]"), GoTestClass::NotBuilt);
        assert_eq!(run("FAIL\\tp\\t0.2s"), GoTestClass::NotRun);
    }

    #[test]
    fn a_replaced_module_has_the_version_that_is_built() {
        let module = |replace: &str| {
            let text = format!("{{\"Path\":\"r\",\"Version\":\"v1.3.0\"{replace}}}");
            parse_module(&text).expect("a module")
        };
        assert_eq!(module("").version, "v1.3.0");
        let pinned = module(",\"Replace\":{\"Path\":\"r\",\"Version\":\"v1.2.0\"}");
        assert!(pinned.version == "v1.2.0" && pinned.is_before((1, 3)), "{pinned:?}");
        for other in [",\"Replace\":{\"Path\":\"../r\"}", ",\"Replace\":{\"Path\":\"fork/r\",\"Version\":\"v1.2.0\"}"] {
            let replaced = module(other);
            assert!(replaced.version == REPLACED && !replaced.is_before((1, 3)), "{replaced:?}");
        }
        assert_eq!(parse_module("{\"Path\":\"r\",\"Error\":{}}"), None);
    }
}
