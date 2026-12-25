//! `check` for a Go binding: one `go test -json -run ^TestX$ .` in the test's
//! own package directory, so nested modules and go.work need no extra care,
//! with the count and the seed in rapid's environment. `GOFLAGS`, the caches
//! and the toolchain stay the user's: build tags come from `GOFLAGS`. First
//! `go list` must say that the build takes in the file with the label, since
//! a build constraint can put another test of the same name in its place.
use crate::argv::{Checked, Command};
use crate::go::rapid::{self, Ask};
use crate::go::scan::calls_rapid;
use crate::go::{CheckRef, GoAdapter, parse_check_ref, tools};
use crate::python::last;
use crate::{
    AdapterError, Binding, Cases, Check, CheckOutcome, Count, Seed, Witness, WitnessPolicy, exit_text, no_inputs,
};
use proob_facts::evidence::{SKIPPED, SKIPPED_PART};
use proob_facts::parsers::go_test::{GoModule, GoTestClass, GoTestReport, parse_go_test};
use proob_spawn::Output;
use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

/// Compile plus run of one test; past Go's own `-timeout`, so Go reports first.
const TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// How much of a tool's output an error carries.
const TAIL: usize = 600;

/// The argv for one check of `r`, run in its package directory `dir`.
pub fn plan(go: &Path, dir: &Path, r: &CheckRef, ask: Ask, tool_env: &[(OsString, OsString)]) -> Command {
    Command::new(go, TIMEOUT)
        .arg("test")
        .arg("-json")
        .arg("-count=1")
        // rapid divides its count by five under -short.
        .arg("-short=false")
        .arg("-timeout=25m")
        // A -skip in GOFLAGS would drop a failing subtest without a word.
        .arg("-skip=")
        .opt("-run", &Checked::exact_regex(r.test.as_str()))
        .arg(".")
        .cwd(dir)
        .envs(tool_env)
        .env(rapid::CHECKS, ask.checks.0.to_string())
        .env(rapid::SEED, ask.seed.0.to_string())
        .env(rapid::NO_FAILFILE, "1")
        .env(rapid::FAILFILE, "")
}

pub fn run(
    adapter: &GoAdapter,
    repo: &Path,
    binding: &Binding,
    cases: Cases,
    seed: Seed,
) -> Result<Check, AdapterError> {
    let r = parse_check_ref(&binding.check_ref)?;
    let file = adapter.root_in(repo).join(r.file.as_str());
    let source =
        std::fs::read_to_string(&file).map_err(|e| AdapterError::Io { path: file.clone(), message: e.to_string() })?;
    let dir = file.parent().unwrap_or(repo);
    let env = adapter.tool_env();
    let done = |outcome, tool_versions| Ok(Check { outcome, tool_versions, unchecked: Vec::new() });
    let tools = match tools::resolve(dir, env) {
        Ok(tools) => tools,
        Err(reason) => return done(CheckOutcome::Errored { reason }, Vec::new()),
    };
    let mut versions = tools.versions;
    if let Err(reason) = built(&tools.go, dir, &r, env) {
        return done(CheckOutcome::Errored { reason }, versions);
    }
    let module = tools::rapid(&tools.go, dir, env);
    versions.extend(module.iter().map(|m| ("rapid".to_string(), m.version.trim_start_matches('v').to_string())));
    let inherited = env.iter().find(|(k, _)| k == rapid::CHECKS).map(|(_, v)| v.clone());
    let inherited = inherited.or_else(|| std::env::var_os(rapid::CHECKS));
    let ask = rapid::ask(cases, seed, inherited.as_deref().and_then(|v| v.to_str()));
    let outcome = match plan(&tools.go, dir, &r, ask, env).run() {
        Err(e) => CheckOutcome::Errored { reason: format!("go test did not run: {e}") },
        Ok(out) => match parse_go_test(&String::from_utf8_lossy(&out.stdout), r.test.as_str()) {
            Err(e) => CheckOutcome::Errored { reason: format!("{e}; last output: {}", tail(&out)) },
            Ok(report) => match outcome_of(&report, &r, ask, module.as_ref(), adapter.witness(), &out, repo) {
                CheckOutcome::NoCounterexample { ran: Count::NoCases, .. }
                    if calls_rapid(&source, binding.token.line) =>
                {
                    no_inputs(&r.text(), "rapid")
                }
                outcome => outcome,
            },
        },
    };
    done(outcome, versions)
}

/// Refuses a test whose file this build leaves out.
fn built(go: &Path, dir: &Path, r: &CheckRef, env: &[(OsString, OsString)]) -> Result<(), String> {
    let package = tools::package(go, dir, env).map_err(|e| format!("go list failed: {}", last(&e, TAIL)))?;
    let file = Path::new(r.file.as_str()).file_name().and_then(|n| n.to_str()).unwrap_or("");
    match package.error() {
        _ if package.builds(file) => Ok(()),
        Some(e) => Err(format!("go cannot load the package of `{}`: {}", r.file.as_str(), last(e, TAIL))),
        None => Err(format!(
            "bound test `{}` is not in this build: a build constraint (a `//go:build` line, or the operating system or processor in the file's name) leaves its file out; for a tag, set GOFLAGS=-tags=<tag>",
            r.text()
        )),
    }
}

/// The end of what go printed outside the events.
fn tail(out: &Output) -> String {
    last(String::from_utf8_lossy(&out.stderr).trim(), TAIL)
}

/// Only an exact pass that shows its count is one; whatever is not known is errored.
pub fn outcome_of(
    report: &GoTestReport,
    r: &CheckRef,
    ask: Ask,
    module: Option<&GoModule>,
    policy: WitnessPolicy,
    out: &Output,
    repo: &Path,
) -> CheckOutcome {
    let test = r.text();
    let said = |text: &str| last(&[text.trim(), &tail(out)].join("\n"), TAIL).trim().to_string();
    let reason = match &report.class {
        GoTestClass::Passed if out.success() => match enough(&report.printed, ask, module) {
            Ok(ran) => return CheckOutcome::NoCounterexample { ran, replay: ask.seed },
            Err(why) => format!("bound test `{test}` {why}"),
        },
        GoTestClass::Failed => match rapid::gave_up(&report.printed) {
            None => {
                return CheckOutcome::Counterexample {
                    witness: Witness::new(policy, &rapid::witness_text(&report.printed, ask.seed, repo)),
                    count: match rapid::count(&report.printed) {
                        Count::NoCases => Count::NoCases,
                        Count::Cases(_) | Count::Unread => Count::Cases(ask.checks),
                    },
                    replay: ask.seed,
                };
            }
            Some(why) => format!("bound test `{test}` has no result: {why}"),
        },
        GoTestClass::Skipped { name } if name == r.test.as_str() => {
            format!(
                "{SKIPPED}; bound test `{test}` was skipped, so it checked nothing: run it where nothing is skipped, or remove the skip; it said: {}",
                said(&report.printed)
            )
        }
        GoTestClass::Skipped { name } => format!(
            "{SKIPPED_PART}; bound test `{test}` skipped its subtest `{name}`, so that part was not checked; run it on a system where nothing is skipped, or move the subtests that can be skipped into a test of their own"
        ),
        GoTestClass::Unfinished => format!(
            "bound test `{test}` started and never finished (exit {}): the process exited, crashed or ran out of time; last output: {}",
            exit_text(out.code),
            said(&report.printed)
        ),
        GoTestClass::Passed | GoTestClass::PackageFailed => format!(
            "bound test `{test}` passed but its package failed (exit {}): {}",
            exit_text(out.code),
            said(&report.package)
        ),
        GoTestClass::RanTwice => format!(
            "go ran more than one test for `{test}`: another file of the directory declares the same name in the other package (`foo` and `foo_test`), TestMain calls m.Run() twice, or GOFLAGS repeats the run; let one test run once"
        ),
        GoTestClass::NotRun => format!(
            "go ran no test `{test}`: it was renamed or removed, or TestMain exits before the tests; {}",
            said(&report.package)
        ),
        GoTestClass::NotBuilt => format!("go could not build the package of `{test}`: {}", said(&report.package)),
    };
    CheckOutcome::Errored { reason }
}

/// The count a pass can claim, or why it can claim none.
fn enough(printed: &str, ask: Ask, module: Option<&GoModule>) -> Result<Count, String> {
    let old = module.filter(|m| m.is_before(rapid::FIRST_WITH_ENV));
    let ran = rapid::count(printed);
    match (ran, old) {
        (Count::NoCases, _) => Ok(ran),
        (_, Some(m)) => Err(format!(
            "ran under rapid {}, which ignores proob's seed and count: run `go get {}@v1.3.0` or later (a replace line in go.mod or go.work wins over it)",
            m.version,
            rapid::MODULE
        )),
        (Count::Cases(n), None) if n < ask.least => Err(format!(
            "ran {} cases, fewer than the {} proob needs: the test sets a lower rapid.checks in its code, or rapid stopped early to stay within the time limit",
            n.0, ask.least.0
        )),
        (Count::Cases(_), None) => Ok(ran),
        (Count::Unread, None) => Err(format!(
            "passed, but proob cannot read how many cases rapid{} ran from what it printed, `{}`: proob reads rapid v1.3.0's wording; use that version",
            module.map_or(String::new(), |m| format!(" ({})", m.version)),
            rapid::unread(printed).unwrap_or_default()
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Budget;

    fn outcome(class: GoTestClass, printed: &str, code: i32) -> CheckOutcome {
        let report = GoTestReport { class, printed: printed.into(), package: String::new() };
        let r = parse_check_ref("x_test.go::TestX").expect("ref");
        let ask = rapid::ask(Cases::AtLeast(Budget::DEFAULT), Seed(7), None);
        let module = GoModule { version: "v1.4.0".into() };
        let out = Output { code: Some(code), stdout: Vec::new(), stderr: Vec::new() };
        outcome_of(&report, &r, ask, Some(&module), WitnessPolicy::Full, &out, Path::new("/repo"))
    }

    #[test]
    fn a_pass_whose_count_cannot_be_read_is_errored() {
        let printed = "    x_test.go:11: [rapid] all 10 passed\n--- PASS: TestX (0.00s)\n";
        let CheckOutcome::Errored { reason } = outcome(GoTestClass::Passed, printed, 0) else { panic!("passed") };
        assert!(reason.contains("rapid (v1.4.0)") && reason.contains("`all 10 passed`"), "{reason}");
    }

    #[test]
    fn only_a_failure_under_rapid_has_a_count() {
        let count = |printed| match outcome(GoTestClass::Failed, printed, 1) {
            CheckOutcome::Counterexample { count, .. } => count,
            other => panic!("{other:?}"),
        };
        assert_eq!(count("    x_test.go:9: got 1\n--- FAIL: TestX (0.00s)\n"), Count::NoCases);
        assert_eq!(count("    x_test.go:9: [rapid] failed after 0 tests: big\n"), Count::Cases(Budget(256)));
    }
}
