//! `check` for a Python binding: one `python3 -m pytest` selecting exactly
//! the bound node id, with the adapter's seed and example count reaching
//! Hypothesis through the `proob` settings profile (registered by a plugin
//! module proob writes to a temporary directory and puts first on
//! `PYTHONPATH`, and loaded by it after the project's own) and `--hypothesis-seed`, and a JUnit report at a temporary
//! path; the report is the only thing read. `--rootdir` is the adapter root,
//! so the report names the case by the node id's module path
//! (`tests.test_props`) whatever pytest's own rootdir rule would pick, and
//! the node id follows `--`, where pytest reads it as a path.
use crate::argv::{Checked, Command};
use crate::python::hypothesis::{
    self, NO_BYTECODE_ENV, PLUGIN_FILE, PLUGIN_MODULE, RECORDS_FILE, Ran, SEED_OPTION, STORAGE_DIR_ENV, parse_records,
};
use crate::python::tools::{Need, Resolution, resolve};
use crate::python::{CheckRef, PythonAdapter, last, parse_check_ref};
use crate::{
    AdapterError, Binding, Budget, Cases, Check, CheckOutcome, Count, Seed, ToolVersions, Witness, WitnessPolicy, cap,
    exit_text,
};
use proob_facts::evidence::SKIPPED;
use proob_facts::parsers::junit::{CaseStatus, JUnitReport, TestCase, parse_junit};
use proob_spawn::Output;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Collection plus one property run, with room for a slow import.
pub const TIMEOUT: Duration = Duration::from_secs(30 * 60);
pub const JUNIT_FILE: &str = "junit.xml";
/// Under the temporary directory: the plugin module's directory and Hypothesis's storage.
pub const PLUGIN_DIR: &str = "plugin";
pub const STORAGE_DIR: &str = "hypothesis";
/// How much of a runner's output an error carries.
pub const TAIL: usize = 600;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub command: Command,
    pub junit: PathBuf,
    pub plugin: PathBuf,
}

/// Writes the profile plugin under `tmp` and returns its path.
pub fn write_plugin(tmp: &Path, cases: Option<Cases>) -> Result<PathBuf, AdapterError> {
    let io = |path: &Path, e: std::io::Error| AdapterError::Io { path: path.to_path_buf(), message: e.to_string() };
    let dir = tmp.join(PLUGIN_DIR);
    std::fs::create_dir_all(&dir).map_err(|e| io(&dir, e))?;
    let file = dir.join(PLUGIN_FILE);
    std::fs::write(&file, hypothesis::plugin_text(cases)).map_err(|e| io(&file, e))?;
    Ok(file)
}

/// The override's value, else the process's.
fn var(tool_env: &[(OsString, OsString)], key: &str) -> Option<OsString> {
    tool_env.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone()).or_else(|| std::env::var_os(key))
}

/// What every Python run gets on top of the override: the plugin directory
/// first on `PYTHONPATH`, then `src` (the `src/` directory of a src-layout
/// project, so the copy under test is imported even when an editable install
/// points at another checkout of it), no bytecode written beside the sources,
/// Hypothesis's storage under `tmp`, and no colour.
pub fn environment(tmp: &Path, src: Option<&Path>, tool_env: &[(OsString, OsString)]) -> Vec<(OsString, OsString)> {
    let plugin = tmp.join(PLUGIN_DIR).into_os_string();
    let lead: Vec<OsString> = std::iter::once(plugin.clone()).chain(src.map(|p| p.as_os_str().to_owned())).collect();
    let rest: Vec<OsString> = var(tool_env, "PYTHONPATH")
        .filter(|v| !v.is_empty())
        .map(|existing| std::env::split_paths(&existing).map(PathBuf::into_os_string).collect())
        .unwrap_or_default();
    let pythonpath = std::env::join_paths(lead.into_iter().chain(rest)).unwrap_or(plugin);
    vec![
        (OsString::from("PYTHONPATH"), pythonpath),
        (OsString::from(NO_BYTECODE_ENV), OsString::from("1")),
        (OsString::from(STORAGE_DIR_ENV), tmp.join(STORAGE_DIR).into_os_string()),
        (OsString::from("PY_COLORS"), OsString::from("0")),
    ]
}

/// The argv for one check, given the temporary directory the plugin and the
/// report live in. Pure apart from writing the plugin module.
pub fn plan(
    python: &Path,
    root: &Path,
    r: &CheckRef,
    tmp: &Path,
    cases: Cases,
    seed: Seed,
    tool_env: &[(OsString, OsString)],
) -> Result<Plan, AdapterError> {
    let plugin = write_plugin(tmp, Some(cases))?;
    let junit = tmp.join(JUNIT_FILE);
    let command = Command::new(python, TIMEOUT)
        .arg("-m")
        .arg("pytest")
        .own("--rootdir", root)
        .arg("-p")
        .arg("no:cacheprovider")
        .arg("-p")
        .arg(PLUGIN_MODULE)
        .opt(SEED_OPTION, &Checked::number(seed.0))
        .own("--junitxml", &junit)
        .arg("-q")
        .tail(&r.node_id())
        .cwd(root)
        .envs(tool_env)
        .envs(&environment(tmp, src_layout(root).as_deref(), tool_env));
    Ok(Plan { command, junit, plugin })
}

/// `root/src` when the project keeps its package there (the src layout).
pub fn src_layout(root: &Path) -> Option<PathBuf> {
    Some(root.join("src")).filter(|p| p.is_dir())
}

pub fn run(
    adapter: &PythonAdapter,
    repo: &Path,
    binding: &Binding,
    cases: Cases,
    seed: Seed,
) -> Result<Check, AdapterError> {
    let r = parse_check_ref(&binding.check_ref)?;
    let (Cases::AtLeast(least) | Cases::Exactly(least)) = cases;
    let root = adapter.root_in(repo);
    let tools = match resolve(repo, &root, &[Need::Pytest], adapter.tool_env()) {
        Resolution::Ready(tools) => tools,
        Resolution::Missing { reason, versions } => return Ok(errored(reason, versions)),
    };
    let tmp = tempfile::tempdir().map_err(|e| AdapterError::Temp { message: e.to_string() })?;
    let plan = plan(&tools.python, &root, &r, tmp.path(), cases, seed, adapter.tool_env())?;
    let out = match plan.command.run() {
        Ok(out) => out,
        Err(e) => return Ok(errored(format!("pytest did not run: {e}"), tools.versions)),
    };
    let report = match std::fs::read_to_string(&plan.junit) {
        Ok(text) => text,
        Err(_) => return Ok(errored(no_report(&out), tools.versions)),
    };
    // No file: the recorder saw no test call, and every passing case errs below.
    let records = std::fs::read_to_string(plan.plugin.with_file_name(RECORDS_FILE)).unwrap_or_default();
    let outcome = match parse_junit(&report) {
        Ok(parsed) => outcome_of(&parsed, &r, least, seed, adapter.witness(), &out, &parse_records(&records)),
        Err(e) => CheckOutcome::Errored { reason: format!("pytest's JUnit report could not be read: {e}") },
    };
    Ok(Check { outcome, tool_versions: tools.versions, unchecked: Vec::new() })
}

/// Why pytest wrote no report. A configuration whose `addopts` names a
/// plugin's options (`--cov`, `-n auto`) that this environment lacks is the
/// common case, so it gets its own one-line fix.
pub fn no_report(out: &Output) -> String {
    let stderr = String::from_utf8_lossy(&out.stderr);
    match stderr.lines().find(|l| l.contains("unrecognized arguments:")) {
        Some(line) => format!(
            "pytest refused its own configuration ({}): the project's pytest settings use a plugin that is not installed here; install it in this environment (for --cov, pytest-cov), or set PYTEST_ADDOPTS=\"-o addopts=\" to run without those settings",
            line.trim().trim_start_matches("ERROR: ").trim_start_matches("error: ")
        ),
        None => format!("pytest produced no report (exit {}); last output: {}", exit_text(out.code), tail(out)),
    }
}

fn errored(reason: String, tool_versions: ToolVersions) -> Check {
    Check { outcome: CheckOutcome::Errored { reason }, tool_versions, unchecked: Vec::new() }
}

/// The end of what the runner printed: stderr when it said anything there, else stdout.
pub fn tail(out: &Output) -> String {
    let stderr = String::from_utf8_lossy(&out.stderr);
    let text = if stderr.trim().is_empty() { String::from_utf8_lossy(&out.stdout) } else { stderr };
    last(text.trim(), TAIL)
}

/// pytest's `classname` for a node id's file: the path without `.py`, dotted.
pub fn classname(file: &Checked) -> String {
    file.as_str().strip_suffix(".py").unwrap_or(file.as_str()).replace('/', ".")
}

/// The bound test's cases in the report, mapped to one outcome: the test
/// itself, or each of its parametrizations (`<function>[<id>]`). It passes
/// only if every case passed and ran the budget (see [`examples_run`]); a
/// failed case is a counterexample named by its parametrization, and an
/// errored (setup, teardown) or skipped one is an error.
pub fn outcome_of(
    report: &JUnitReport,
    r: &CheckRef,
    budget: Budget,
    seed: Seed,
    policy: WitnessPolicy,
    out: &Output,
    records: &[Ran],
) -> CheckOutcome {
    let cases = report.cases_of(&classname(&r.file), r.function.as_str());
    let mut counterexample = None;
    let mut gave_up = None;
    for c in &cases {
        if let CaseStatus::Failed { message, body } = &c.status {
            match hypothesis::gave_up(message, body) {
                None if counterexample.is_none() => counterexample = Some((c, message, body)),
                Some(why) if gave_up.is_none() => gave_up = Some((c, why)),
                _ => {}
            }
        }
    }
    let errored = cases.iter().find_map(|c| match &c.status {
        CaseStatus::Errored { message, body } => Some((c, message, body)),
        _ => None,
    });
    let skipped = cases.iter().find(|c| c.status == CaseStatus::Skipped);
    match (cases.first(), counterexample, gave_up, errored, skipped) {
        (None, ..) => CheckOutcome::Errored { reason: not_found(report, r, out) },
        (_, Some((case, message, body)), ..) => CheckOutcome::Counterexample {
            witness: Witness::new(policy, &named(case, r, hypothesis::witness_text(message, body))),
            count: records
                .iter()
                .filter(|x| x.name == case.name)
                .filter_map(|x| x.max_examples)
                .max()
                .map_or(Count::Unread, |n| Count::Cases(Budget(n))),
            replay: seed,
        },
        (_, None, Some((case, why)), ..) => CheckOutcome::Errored {
            reason: format!("bound test `{}` has no result: {}", node_of(case, r), cap(&why, TAIL)),
        },
        (_, None, None, Some((case, message, body)), _) => CheckOutcome::Errored {
            reason: format!(
                "bound test `{}` could not run (a fixture, setup or teardown error, not a counterexample): {}",
                node_of(case, r),
                last(&hypothesis::witness_text(message, body), TAIL)
            ),
        },
        (_, None, None, None, Some(case)) => CheckOutcome::Errored {
            reason: format!(
                "{SKIPPED}; bound test `{}` was skipped by pytest: run it where nothing is skipped, or remove the skip",
                node_of(case, r)
            ),
        },
        (Some(_), None, None, None, None) => cases
            .iter()
            .map(|c| examples_run(&node_of(c, r), records.iter().filter(|x| x.name == c.name), budget))
            .try_fold(Budget(u32::MAX), |fewest, ran| ran.map(|n| fewest.min(n)))
            .map_or_else(
                |reason| CheckOutcome::Errored { reason },
                |ran| CheckOutcome::NoCounterexample { ran: Count::Cases(ran), replay: seed },
            ),
    }
}

/// The examples a passing case can claim, from what the plugin recorded of
/// it: the fewest any Hypothesis run in it tried when each tried enough, fewer than that
/// when a run used up its whole search space first (`@given(st.booleans())`
/// has two inputs), and an error otherwise: a test that is not a `@given`
/// test, or one whose own `@settings` or an early stop ran fewer examples.
pub fn examples_run<'a>(node: &str, runs: impl Iterator<Item = &'a Ran>, budget: Budget) -> Result<Budget, String> {
    let runs: Vec<&Ran> = runs.collect();
    let ran = |x: &Ran| match x.valid {
        Some(n) if n >= enough(x, budget).0 => Ok(Budget(n)),
        Some(n) if x.exhausted && n > 0 => Ok(Budget(n)),
        Some(n) => Err(short(node, n, x, enough(x, budget))),
        None if x.given => Err(format!(
            "bound test `{node}` is a Hypothesis test, but proob could not read how many examples it ran, so it cannot claim proob's budget of {}",
            budget.0
        )),
        None => Err(format!(
            "bound test `{node}` is not a Hypothesis @given test: it runs its one fixed example, not proob's budget of {} generated examples; bind a @given property test",
            budget.0
        )),
    };
    match runs.as_slice() {
        [] => Err(format!(
            "proob recorded no test call for `{node}`, so it cannot tell how many examples ran (proob's budget is {})",
            budget.0
        )),
        runs => runs.iter().map(|x| ran(x)).try_fold(Budget(u32::MAX), |fewest, n| n.map(|n| fewest.min(n))),
    }
}

/// The examples a run must reach: the budget, or the test's own
/// `max_examples` when that is lower but at least the default minimum, which
/// a scheduled run's larger budget does not raise.
fn enough(x: &Ran, budget: Budget) -> Budget {
    x.max_examples.map_or(budget, |own| budget.min(Budget(own).max(Budget::DEFAULT)))
}

/// A run that stopped below the budget without a counterexample.
fn short(node: &str, n: u32, x: &Ran, budget: Budget) -> String {
    let cause = match x.max_examples {
        Some(m) if m < budget.0 => format!(
            "the test's own @settings sets max_examples={m}, which overrides proob's budget; remove it so the budget applies"
        ),
        _ => format!("Hypothesis stopped early: {}", x.stopped),
    };
    format!(
        "bound test `{node}` ran {n} of proob's budget of {} examples without a counterexample, so it proves nothing at that budget: {cause}",
        budget.0
    )
}

/// A case's node id: the bound one, with the parametrization if it has one.
fn node_of(case: &TestCase, r: &CheckRef) -> String {
    format!("{}{}", r.node_id().as_str(), &case.name[r.function.as_str().len()..])
}

/// The witness of a parametrization names it; the bound test's own is unchanged.
fn named(case: &TestCase, r: &CheckRef, text: String) -> String {
    match case.name == r.function.as_str() {
        true => text,
        false => format!("{}: {text}", node_of(case, r)),
    }
}

/// Why the bound case is absent: a collection error pytest reported as a
/// case of its own, or no such test.
fn not_found(report: &JUnitReport, r: &CheckRef, out: &Output) -> String {
    match report.cases.iter().find_map(collection_error) {
        Some((name, reason)) => format!("pytest could not collect `{name}`: {reason}"),
        None => format!(
            "bound test not found: pytest ran no test `{}` (exit {}); was it renamed or removed? last output: {}",
            r.node_id().as_str(),
            exit_text(out.code),
            tail(out)
        ),
    }
}

/// A case pytest emits for a module it could not import: no classname, an
/// `error` child; the reason is the last `E ` line of the traceback.
fn collection_error(case: &TestCase) -> Option<(String, String)> {
    match &case.status {
        CaseStatus::Failed { message, body } | CaseStatus::Errored { message, body }
            if case.classname.is_empty() || message == "collection failure" =>
        {
            let reason = body
                .lines()
                .rev()
                .map(str::trim)
                .find_map(|l| l.strip_prefix("E "))
                .map(str::trim)
                .unwrap_or(message.as_str());
            Some((case.name.clone(), last(reason, TAIL)))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classnames_follow_the_node_id() {
        let file = Checked::path(Path::new("tests/unit/test_props.py")).expect("path");
        assert_eq!(classname(&file), "tests.unit.test_props");
        assert_eq!(classname(&Checked::path(Path::new("test_x.py")).expect("path")), "test_x");
    }

    #[test]
    fn a_missing_pytest_plugin_is_named_with_its_fix() {
        let out = Output { code: Some(4), stdout: Vec::new(), stderr: b"ERROR: usage: __main__.py [options] [file_or_dir]\n__main__.py: error: unrecognized arguments: --cov=semver --cov-report=term\n".to_vec() };
        let why = no_report(&out);
        assert!(
            why.contains("unrecognized arguments: --cov=semver")
                && why.contains("pytest-cov")
                && why.contains("PYTEST_ADDOPTS"),
            "{why}"
        );
        let other = Output { code: Some(2), stdout: b"collected 0 items".to_vec(), stderr: Vec::new() };
        assert!(
            no_report(&other).starts_with("pytest produced no report (exit"),
            "other failures keep the generic reason"
        );
    }

    /// What faulthandler prints when a native extension segfaults under
    /// pytest: the cause first, then every loaded extension module.
    fn segfault_dump() -> String {
        let modules: Vec<String> = (0..80).map(|i| format!("torch._C._module_{i}")).collect();
        format!(
            "Fatal Python error: Segmentation fault\n\nThread 0x00007f3a1c7fe640 (most recent call first):\n  File \"/usr/lib/python3.12/threading.py\", line 359 in wait\n\nCurrent thread 0x00007f3a9e1b5740 (most recent call first):\n  File \"/repo/ops/_custom_ops.py\", line 142 in paged_attention_v1\n  File \"/repo/tests/kernels/test_attention.py\", line 88 in test_paged_attention\n\nExtension modules: numpy._core._multiarray_umath, {} (total: 81)\n",
            modules.join(", ")
        )
    }

    #[test]
    fn a_fatal_python_error_keeps_its_cause_and_first_frames() {
        let out = Output { code: None, stdout: Vec::new(), stderr: segfault_dump().into_bytes() };
        let why = no_report(&out);
        assert!(why.contains("Fatal Python error: Segmentation fault"), "{why}");
        assert!(why.contains("line 359 in wait"), "first frame: {why}");
        assert!(why.contains("(total: 81)"), "the tail is kept: {why}");
    }

    #[test]
    fn a_short_error_is_unchanged() {
        let out = Output { code: Some(1), stdout: Vec::new(), stderr: b"\nImportError: no module named x\n".to_vec() };
        assert_eq!(tail(&out), "ImportError: no module named x");
        let long = "x".repeat(2 * TAIL);
        let out = Output { code: Some(1), stdout: Vec::new(), stderr: long.clone().into_bytes() };
        assert_eq!(tail(&out), last(&long, TAIL), "no Fatal line: the plain tail");
        assert!(tail(&out).starts_with('…') && tail(&out).len() == TAIL - 1 + '…'.len_utf8());
    }

    #[test]
    fn the_plugin_directory_leads_pythonpath() {
        let tmp = Path::new("/tmp/proob-x");
        let env = environment(tmp, None, &[(OsString::from("PYTHONPATH"), OsString::from("/a:/b"))]);
        let pythonpath =
            env.iter().find(|(k, _)| k == "PYTHONPATH").map(|(_, v)| v.to_string_lossy().into_owned()).expect("set");
        assert_eq!(pythonpath, "/tmp/proob-x/plugin:/a:/b");
        let env = environment(tmp, Some(Path::new("/w/src")), &[(OsString::from("PYTHONPATH"), OsString::from("/a"))]);
        let pythonpath =
            env.iter().find(|(k, _)| k == "PYTHONPATH").map(|(_, v)| v.to_string_lossy().into_owned()).expect("set");
        assert_eq!(pythonpath, "/tmp/proob-x/plugin:/w/src:/a", "the copy's src comes before anything installed");
        assert!(env.iter().any(|(k, v)| k == STORAGE_DIR_ENV && v == tmp.join(STORAGE_DIR).as_os_str()));
    }

    fn ran(line: &str) -> Ran {
        parse_records(line).pop().expect("one record")
    }

    #[test]
    fn a_passing_case_claims_only_the_examples_it_ran() {
        let budget = Budget(256);
        let full = ran("test_x\t1\t256\t256\t0\tsettings.max_examples=256");
        assert_eq!(examples_run("t.py::test_x", [&full].into_iter(), budget), Ok(budget));

        let capped = ran("test_x\t1\t1\t1\t0\tsettings.max_examples=1");
        let why = examples_run("t.py::test_x", [&capped].into_iter(), budget).expect_err("one example is not 256");
        assert!(
            why.contains("ran 1 of proob's budget of 256")
                && why.contains("max_examples=1")
                && why.contains("t.py::test_x"),
            "{why}"
        );

        let plain = ran("test_x\t0\t-\t-\t0\t");
        let why = examples_run("t.py::test_x", [&plain].into_iter(), budget).expect_err("not a property test");
        assert!(why.contains("not a Hypothesis @given test") && why.contains("256"), "{why}");

        let used_up = ran("test_x\t1\t256\t4\t1\tnothing left to do");
        assert_eq!(examples_run("t.py::test_x", [&used_up].into_iter(), budget), Ok(Budget(4)), "all four inputs ran");

        let starved =
            ran("test_x\t1\t256\t3\t0\tsettings.max_examples=256, but < 1% of test cases satisfied assumptions");
        let why = examples_run("t.py::test_x", [&starved].into_iter(), budget).expect_err("stopped early");
        assert!(why.contains("ran 3 of") && why.contains("satisfied assumptions"), "{why}");

        assert!(examples_run("t.py::test_x", std::iter::empty(), budget).is_err(), "nothing recorded errs closed");
        assert!(
            examples_run("t.py::test_x", [&ran("test_x\t1\t256\t-\t0\t")].into_iter(), budget).is_err(),
            "unreadable statistics err closed"
        );
    }

    #[test]
    fn a_setup_error_is_errored_not_a_counterexample() {
        let report = proob_facts::parsers::junit::parse_junit(
            r#"<testsuite><testcase classname="tests.test_x" name="test_x"><error message="failed on setup with &quot;ConnectionError: refused&quot;">E   ConnectionError: refused</error></testcase></testsuite>"#,
        )
        .expect("parses");
        let r = crate::python::parse_check_ref("tests/test_x.py::test_x").expect("ref");
        let out = Output { code: Some(1), stdout: Vec::new(), stderr: Vec::new() };
        match outcome_of(&report, &r, Budget(256), Seed(1), WitnessPolicy::Full, &out, &[]) {
            CheckOutcome::Errored { reason } => {
                assert!(reason.contains("could not run") && reason.contains("ConnectionError"), "{reason}")
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn hypothesis_gave_up_is_errored_unless_another_parametrization_found_a_counterexample() {
        let r = crate::python::parse_check_ref("tests/test_x.py::test_x").expect("ref");
        let out = Output { code: Some(1), stdout: Vec::new(), stderr: Vec::new() };

        let gave_up_only = proob_facts::parsers::junit::parse_junit(
            r#"<testsuite><testcase classname="tests.test_x" name="test_x"><failure message="hypothesis.errors.Unsatisfiable: Unable to satisfy assumptions of test_x.">E   hypothesis.errors.Unsatisfiable: Unable to satisfy assumptions of test_x.</failure></testcase></testsuite>"#,
        )
        .expect("parses");
        match outcome_of(&gave_up_only, &r, Budget(256), Seed(1), WitnessPolicy::Full, &out, &[]) {
            CheckOutcome::Errored { reason } => {
                assert!(reason.contains("tests/test_x.py::test_x") && reason.contains("Unsatisfiable"), "{reason}")
            }
            other => panic!("{other:?}"),
        }

        let mixed = proob_facts::parsers::junit::parse_junit(
            r#"<testsuite>
                <testcase classname="tests.test_x" name="test_x[0]"><failure message="hypothesis.errors.Unsatisfiable: Unable to satisfy assumptions.">E   hypothesis.errors.Unsatisfiable: Unable to satisfy assumptions.</failure></testcase>
                <testcase classname="tests.test_x" name="test_x[1]"><failure message="assert 10 &lt; 10&#10;Failing test case: test_x(&#10;    x=10,&#10;)">E   assert 10 &lt; 10</failure></testcase>
            </testsuite>"#,
        )
        .expect("parses");
        match outcome_of(&mixed, &r, Budget(256), Seed(1), WitnessPolicy::Full, &out, &[]) {
            CheckOutcome::Counterexample { witness: Witness::Full(w), .. } => {
                assert!(w.contains("tests/test_x.py::test_x[1]") && w.contains("x=10"), "{w}")
            }
            other => panic!("real counterexample in another parametrization must win: {other:?}"),
        }
    }

    #[test]
    fn a_collection_error_is_named() {
        let case = TestCase {
            printed: String::new(),
            classname: String::new(),
            name: "tests.test_broken".into(),
            status: CaseStatus::Errored {
                message: "collection failure".into(),
                body: "ImportError while importing\nE   ModuleNotFoundError: No module named 'x'\n".into(),
            },
        };
        assert_eq!(
            collection_error(&case),
            Some(("tests.test_broken".into(), "ModuleNotFoundError: No module named 'x'".into()))
        );
    }
}
