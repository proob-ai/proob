//! `check` for a Go binding: one `go test -json -run ^TestX$ .` in the test's
//! own package directory, so nested modules and go.work need no extra care,
//! with the count and the seed in rapid's environment. `GOFLAGS`, the caches
//! and the toolchain stay the user's: build tags come from `GOFLAGS`. First
//! `go list` must say that the build takes in the file with the label, since
//! a build constraint can put another test of the same name in its place.
use crate::argv::{Checked, Command};
use crate::go::rapid::{self, Ask};
use crate::go::{CheckRef, GoAdapter, parse_check_ref, tools};
use crate::python::last;
use crate::{AdapterError, Binding, Cases, Check, CheckOutcome, Count, Seed, Witness, WitnessPolicy, exit_text};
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
            Ok(report) => outcome_of(&report, &r, ask, module.as_ref(), adapter.witness(), &out),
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
) -> CheckOutcome {
    let test = r.text();
    let said = |text: &str| last(&[text.trim(), &tail(out)].join("\n"), TAIL).trim().to_string();
    let reason = match &report.class {
        GoTestClass::Passed if out.success() => match enough(rapid::count(&report.printed), ask, module) {
            Ok(ran) => return CheckOutcome::NoCounterexample { ran, replay: ask.seed },
            Err(why) => format!("bound test `{test}` {why}"),
        },
        GoTestClass::Failed => match rapid::gave_up(&report.printed) {
            None => {
                return CheckOutcome::Counterexample {
                    witness: Witness::new(policy, &rapid::witness_text(&report.printed, ask.seed)),
                    budget: Some(ask.checks),
                    replay: ask.seed,
                };
            }
            Some(why) => format!("bound test `{test}` has no result: {why}"),
        },
        GoTestClass::Skipped { name } if name == r.test.as_str() => {
            format!("bound test `{test}` was skipped, so it checked nothing: {}", said(&report.printed))
        }
        GoTestClass::Skipped { name } => format!(
            "bound test `{test}` skipped its subtest `{name}`, so that part was not checked; run it on a system where nothing is skipped, or move the subtests that can be skipped into a test of their own"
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
            "go ran more than one test for `{test}`: another file of the directory declares the same name in the other package (`foo` and `foo_test`), or GOFLAGS repeats the run; rename one"
        ),
        GoTestClass::NotRun => format!(
            "go ran no test `{test}`: it was renamed or removed, GOFLAGS skips it, or TestMain exits before the tests; {}",
            said(&report.package)
        ),
        GoTestClass::NotBuilt => format!("go could not build the package of `{test}`: {}", said(&report.package)),
    };
    CheckOutcome::Errored { reason }
}

/// The count a pass can claim, or why it can claim none.
fn enough(ran: Count, ask: Ask, module: Option<&GoModule>) -> Result<Count, String> {
    let old = module.filter(|m| m.is_before(rapid::FIRST_WITH_ENV));
    match (ran, old) {
        (Count::NoCases, _) => Ok(ran),
        (_, Some(m)) => Err(format!(
            "ran under rapid {}, which ignores proob's seed and count: run `go get {}@v1.3.0` or later",
            m.version,
            rapid::MODULE
        )),
        (Count::Cases(n), None) if n < ask.least => Err(format!(
            "ran {} cases, fewer than the {} proob needs: the test sets a lower rapid.checks in its code, or rapid stopped early to stay within the time limit",
            n.0, ask.least.0
        )),
        _ => Ok(ran),
    }
}
