//! `check` for a Rust binding: one `cargo nextest run` selecting exactly the
//! bound test, with the adapter's seed and case count in proptest's environment,
//! and a tool-specific nextest profile whose only setting is a JUnit report
//! at a temporary path. A run nobody gave a budget goes first at the test's own
//! count, which proptest prints, and again at the minimum when that is higher. The repository's own `.config/nextest.toml` stays in
//! force underneath (it is a member of the binding set for that reason); the
//! tool config only adds the profile. The build goes to the tree's own
//! directory (`target::target_base`), never one another copy builds in.
use crate::argv::{Checked, Command};
use crate::rust::scan::{calls_proptest, is_ignored};
use crate::rust::tools::{Need, Resolution, resolve};
use crate::rust::{CheckRef, Features, RustAdapter, parse_check_ref, proptest};
use crate::target::{build_in, target_base};
use crate::{
    AdapterError, Binding, Cases, Check, CheckOutcome, Count, Seed, ToolVersions, Witness, WitnessPolicy, cap,
    exit_text, no_inputs,
};
use proob_facts::evidence::{IGNORED, SKIPPED};
use proob_facts::parsers::junit::{CaseStatus, JUnitReport, parse_junit};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Compile plus run of one test, with room for a cold build.
pub const TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// The tool-specific profile name nextest requires of tool configs.
pub const PROFILE: &str = "@tool:proob:check";
pub const CONFIG_FILE: &str = "nextest.toml";
pub const JUNIT_FILE: &str = "junit.xml";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub command: Command,
    pub junit: PathBuf,
}

/// The nextest tool config: one profile writing JUnit to `junit`.
pub fn config_text(junit: &Path) -> String {
    let mut junit_table = toml::Table::new();
    junit_table.insert("path".into(), toml::Value::String(junit.to_string_lossy().into_owned()));
    // proptest prints the count a test sets for itself; a passing test's output is dropped otherwise.
    junit_table.insert("store-success-output".into(), toml::Value::Boolean(true));
    let mut profile = toml::Table::new();
    profile.insert("junit".into(), toml::Value::Table(junit_table));
    let mut profiles = toml::Table::new();
    profiles.insert(PROFILE.into(), toml::Value::Table(profile));
    let mut root = toml::Table::new();
    root.insert("profile".into(), toml::Value::Table(profiles));
    format!("# Written by proob for one `run check`; never read from the repository.\n{root}")
}

/// The argv for one check, given the directory to build in and the temporary
/// one the config and the report live in. Pure apart from writing that config file.
#[allow(clippy::too_many_arguments)]
pub fn plan(
    cargo: &Path,
    root: &Path,
    target: &Path,
    r: &CheckRef,
    features: &Features,
    tmp: &Path,
    cases: &str,
    seed: Seed,
) -> Result<Plan, AdapterError> {
    let junit = tmp.join(JUNIT_FILE);
    let config = tmp.join(CONFIG_FILE);
    std::fs::write(&config, config_text(&junit))
        .map_err(|e| AdapterError::Io { path: config.clone(), message: e.to_string() })?;
    let tool_config = format!("proob:{}", config.display());
    let command = features
        .apply(build_in(Command::new(cargo, TIMEOUT).arg("nextest").arg("run"), target))
        .opt("--package", &r.package)
        .own("--tool-config-file", Path::new(&tool_config))
        .arg("--profile")
        .arg(PROFILE)
        .arg("--no-fail-fast")
        .opt("--filterset", &Checked::filterset(&r.binary_id, &r.test_path))
        .cwd(root)
        .env("CARGO_TERM_COLOR", "never")
        .env(proptest::RNG_SEED, seed.0.to_string())
        .env(proptest::CASES, cases)
        .env(proptest::MARKER, "1")
        .env(proptest::DISABLE_FAILURE_PERSISTENCE, "1");
    Ok(Plan { command, junit })
}

pub fn run(
    adapter: &RustAdapter,
    repo: &Path,
    binding: &Binding,
    cases: Cases,
    seed: Seed,
) -> Result<Check, AdapterError> {
    let r = parse_check_ref(&binding.check_ref)?;
    let root = adapter.root_in(repo);
    let tools = match resolve(&root, &[Need::Nextest], adapter.tool_env()) {
        Resolution::Ready(tools) => tools,
        Resolution::Missing { reason, versions } => return Ok(errored(reason, versions)),
    };
    let tmp = tempfile::tempdir().map_err(|e| AdapterError::Temp { message: e.to_string() })?;
    let target = target_base(&root, adapter.tool_env())?;
    let once = |count: &str| -> Result<Result<JUnitReport, String>, AdapterError> {
        let plan = plan(&tools.cargo, &root, &target, &r, adapter.features(), tmp.path(), count, seed)?;
        // A second run must never read the first one's report.
        let _ = std::fs::remove_file(&plan.junit);
        Ok(reported(&plan, adapter))
    };
    let file = repo.join(&binding.token.path);
    let source = std::fs::read_to_string(&file).map_err(|e| AdapterError::Io { path: file, message: e.to_string() })?;
    let judged = |report: &JUnitReport, ran| match outcome_of(report, &r, ran, seed, adapter.witness()) {
        CheckOutcome::NoCounterexample { ran: Count::NoCases, .. } if calls_proptest(&source, binding.token.line) => {
            no_inputs(r.test_path.as_str(), "proptest")
        }
        // nextest leaves an ignored test out of its report.
        CheckOutcome::Errored { .. }
            if report.case(r.binary_id.as_str(), r.test_path.as_str()).is_none()
                && is_ignored(&source, binding.token.line) =>
        {
            CheckOutcome::Errored {
                reason: format!(
                    "{IGNORED}; nextest leaves bound test `{}` out: remove the attribute so that it runs",
                    r.test_path.as_str()
                ),
            }
        }
        outcome => outcome,
    };
    let outcome = match cases {
        Cases::Exactly(budget) => once(&budget.0.to_string())?
            .map(|report| judged(&report, proptest::given_count(printed(&report, &r), budget))),
        Cases::AtLeast(least) => match once(proptest::OWN_COUNT)? {
            Err(reason) => Err(reason),
            Ok(report) => {
                let own = proptest::own_count(printed(&report, &r));
                let raised = match own {
                    Count::Cases(n) if n < least => Some(Count::Cases(least)),
                    // Unknown, and so maybe below the minimum.
                    Count::Unread => Some(Count::Unread),
                    Count::Cases(_) | Count::NoCases => None,
                };
                match (judged(&report, own), raised) {
                    (CheckOutcome::NoCounterexample { .. }, Some(raised)) => {
                        once(&least.0.to_string())?.map(|report| judged(&report, raised))
                    }
                    (outcome, _) => Ok(outcome),
                }
            }
        },
    }
    .unwrap_or_else(|reason| CheckOutcome::Errored { reason });
    Ok(Check { outcome, tool_versions: tools.versions, unchecked: Vec::new() })
}

/// One nextest run's report, or why there is none.
fn reported(plan: &Plan, adapter: &RustAdapter) -> Result<JUnitReport, String> {
    let out = plan.command.clone().envs(adapter.tool_env()).run().map_err(|e| format!("nextest did not run: {e}"))?;
    let text = std::fs::read_to_string(&plan.junit).map_err(|_| {
        let tail = cap(String::from_utf8_lossy(&out.stderr).trim(), 600);
        format!("nextest produced no report (exit {}); last output: {tail}", exit_text(out.code))
    })?;
    parse_junit(&text).map_err(|e| format!("nextest's JUnit report could not be read: {e}"))
}

/// What the bound test printed.
fn printed<'a>(report: &'a JUnitReport, r: &CheckRef) -> &'a str {
    report.case(r.binary_id.as_str(), r.test_path.as_str()).map_or("", |c| c.printed.as_str())
}

fn errored(reason: String, tool_versions: ToolVersions) -> Check {
    Check { outcome: CheckOutcome::Errored { reason }, tool_versions, unchecked: Vec::new() }
}

/// The bound test's case in the report, mapped to an outcome.
pub fn outcome_of(report: &JUnitReport, r: &CheckRef, ran: Count, seed: Seed, policy: WitnessPolicy) -> CheckOutcome {
    match report.case(r.binary_id.as_str(), r.test_path.as_str()).map(|c| &c.status) {
        Some(CaseStatus::Passed) => CheckOutcome::NoCounterexample { ran, replay: seed },
        Some(CaseStatus::Failed { message, body }) => match proptest::gave_up(message, body) {
            None => CheckOutcome::Counterexample {
                witness: Witness::new(policy, &proptest::witness_text(message, body)),
                count: ran,
                replay: seed,
            },
            Some(why) => CheckOutcome::Errored {
                reason: format!("bound test `{}` has no result: {}", r.test_path.as_str(), cap(&why, 600)),
            },
        },
        Some(CaseStatus::Errored { message, .. }) => CheckOutcome::Errored {
            reason: format!(
                "bound test `{}` could not run (nextest reported an error, not a test failure): {message}",
                r.test_path.as_str()
            ),
        },
        Some(CaseStatus::Skipped) => CheckOutcome::Errored {
            reason: format!("{SKIPPED}; bound test `{}` was skipped by nextest", r.test_path.as_str()),
        },
        None => CheckOutcome::Errored {
            reason: format!(
                "bound test not found: nextest ran no test `{}` in `{}`; was it renamed or removed?",
                r.test_path.as_str(),
                r.binary_id.as_str()
            ),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Budget;
    use crate::rust::parse_check_ref;

    #[test]
    fn an_error_case_is_errored_not_a_counterexample() {
        let report = parse_junit(
            r#"<testsuites><testsuite name="pkg::props"><testcase classname="pkg::props" name="m::t"><error message="test exited with signal 9">killed</error></testcase></testsuite></testsuites>"#,
        )
        .expect("parses");
        let r = parse_check_ref("pkg::props m::t").expect("ref");
        match outcome_of(&report, &r, Count::Cases(Budget(256)), Seed(1), WitnessPolicy::Full) {
            CheckOutcome::Errored { reason } => {
                assert!(reason.contains("signal 9") && reason.contains("m::t"), "{reason}")
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_proptest_abort_is_errored_and_a_failing_input_stays_counterexample() {
        let aborted = parse_junit(
            r#"<testsuites><testsuite name="pkg::props"><testcase classname="pkg::props" name="m::t"><failure message="thread 'm::t' panicked">thread 'm::t' panicked at tests/props.rs:5:1:
Test aborted: Too many global rejects
	successes: 0
	global rejects: 1024</failure></testcase></testsuite></testsuites>"#,
        )
        .expect("parses");
        let r = parse_check_ref("pkg::props m::t").expect("ref");
        match outcome_of(&aborted, &r, Count::Cases(Budget(256)), Seed(1), WitnessPolicy::Full) {
            CheckOutcome::Errored { reason } => {
                assert!(reason.contains("m::t") && reason.contains("Too many global rejects"), "{reason}")
            }
            other => panic!("{other:?}"),
        }

        let failing = parse_junit(
            r#"<testsuites><testsuite name="pkg::props"><testcase classname="pkg::props" name="m::t"><failure message="thread 'm::t' panicked">Test failed: assertion failed at tests/props.rs:9.
minimal failing input: x = 10
	successes: 1</failure></testcase></testsuite></testsuites>"#,
        )
        .expect("parses");
        match outcome_of(&failing, &r, Count::Cases(Budget(256)), Seed(1), WitnessPolicy::Full) {
            CheckOutcome::Counterexample { witness: Witness::Full(w), .. } => assert!(w.contains("x = 10"), "{w}"),
            other => panic!("{other:?}"),
        }
    }
}
