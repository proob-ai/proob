//! `score` for a Rust binding: `cargo mutants` over the property's scope
//! files with nextest as the test tool and the one-test filterset forwarded
//! after cargo-mutants' own `--`, so the bound test is the only test that can
//! kill a mutant. Counts come from `mutants.out/outcomes.json`; the baseline
//! must pass or nothing is scored.
//!
//! # Sample and jobs
//!
//! `cargo mutants --list --json` first lists every mutant the run's own
//! filters (`--workspace`, `--test-package`, `--file`, and the tree's
//! `.cargo/mutants.toml`) select. When more than `max_mutants` are listed,
//! `mutation::sample` chooses that many by name and the run gets one `--re`
//! per chosen name, the name escaped and anchored, so cargo-mutants runs
//! exactly those (its `--re` matches the `--list` names, line and column
//! included). A listed mutant `outcomes.json` does not name is unsampled; a
//! name listed twice is run twice. A run that does not fit its listing, or
//! whose entries do not add up to its own counts, is no score.
//! Every count, and so the kill floor, is the sample's.
//! The run takes `--jobs` (`mutation::Limits::jobs_for` on the temporary
//! directory, where cargo-mutants copies and builds the tree once per job),
//! with a copy's size measured as `copy_bytes`: the tree as cargo-mutants
//! copies it (no `target/`, `.git`, `mutants.out*`) plus the `debug` of the
//! directory the tree's checks build in (`target::target_base`). With no
//! check run yet there is nothing to measure the build by, and
//! `mutation::BYTES_PER_JOB` stands in.
use crate::argv::{Checked, Command};
use crate::mutation::sample;
use crate::rust::tools::{Need, Resolution, resolve};
use crate::rust::{CheckRef, Features, RustAdapter, parse_check_ref, proptest};
use crate::target::{per_copy_env, target_base};
use crate::{
    AdapterError, Binding, Budget, MutantReport, MutantStatus, Score, ScoreOutcome, Seed, Tally, ToolVersions, cap,
    exit_text, tally,
};
use proob_facts::parsers::cargo_mutants::{Baseline, Listed, MutantsOutcome, Ran, parse_listing, parse_outcomes};
use proob_spawn::Output;
use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A mutation run builds once per mutant; hours, not minutes.
pub const TIMEOUT: Duration = Duration::from_secs(4 * 60 * 60);
/// cargo-mutants' per-mutant test timeout, as a multiple of the baseline's.
pub const TIMEOUT_MULTIPLIER: &str = "5";
pub const OUTCOMES_FILE: &str = "mutants.out/outcomes.json";
/// Listing mutants parses the tree and builds nothing.
pub const LIST_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// cargo-mutants exit codes that still leave a complete `outcomes.json`.
const EXIT_SUCCESS: i32 = 0;
const EXIT_FOUND_PROBLEMS: i32 = 2;
const EXIT_TIMEOUT: i32 = 3;
const EXIT_BASELINE_FAILED: i32 = 4;

/// The options the listing and the run share, so both see the same mutants. Pure.
fn selecting(command: Command, r: &CheckRef, features: &Features, files: &[Checked]) -> Command {
    let command = features.apply(command.arg("mutants").arg("--workspace").opt("--test-package", &r.package));
    files.iter().fold(command, |c, file| c.opt("--file", file))
}

/// The argv that lists the scope's mutants. Pure.
pub fn list_plan(cargo: &Path, root: &Path, r: &CheckRef, features: &Features, files: &[Checked]) -> Command {
    selecting(Command::new(cargo, LIST_TIMEOUT), r, features, files)
        .arg("--list")
        .arg("--json")
        .cwd(root)
        .env("CARGO_TERM_COLOR", "never")
}

/// The argv for one score: `chosen` holds one `--re` per sampled mutant, or
/// nothing when every listed mutant runs. Pure.
#[allow(clippy::too_many_arguments)]
pub fn plan(
    cargo: &Path,
    root: &Path,
    r: &CheckRef,
    features: &Features,
    out_dir: &Path,
    files: &[Checked],
    chosen: &[Checked],
    jobs: u32,
    seed: Seed,
    budget: Budget,
) -> Command {
    let command = selecting(Command::new(cargo, TIMEOUT), r, features, files)
        .arg("--test-tool")
        .arg("nextest")
        .arg("--no-shuffle")
        .arg("--cap-lints")
        .arg("true")
        .arg("--timeout-multiplier")
        .arg(TIMEOUT_MULTIPLIER)
        .opt("--jobs", &Checked::number(u64::from(jobs)))
        .own("--output", out_dir);
    chosen
        .iter()
        .fold(command, |c, re| c.opt("--re", re))
        .tail_opt("-E", &Checked::filterset(&r.binary_id, &r.test_path))
        .cwd(root)
        .env("CARGO_TERM_COLOR", "never")
        .env(proptest::RNG_SEED, seed.0.to_string())
        .env(proptest::CASES, budget.0.to_string())
        .env(proptest::DISABLE_FAILURE_PERSISTENCE, "1")
}

/// Every mutant the run's filters select, or why they could not be listed.
fn list(
    cargo: &Path,
    root: &Path,
    r: &CheckRef,
    features: &Features,
    files: &[Checked],
    tool_env: &[(OsString, OsString)],
) -> Result<Vec<Listed>, String> {
    parse_listing(&listing(list_plan(cargo, root, r, features, files).envs(tool_env))?)
        .map_err(|e| format!("cargo mutants --list --json could not be read: {e}"))
}

/// Runs a `cargo mutants --list` command: its stdout, or why it gave none.
pub fn listing(command: Command) -> Result<String, String> {
    let out = command.run().map_err(|e| format!("cargo mutants --list did not run: {e}"))?;
    if !out.success() {
        return Err(format!(
            "cargo mutants --list failed (exit {}); last output: {}",
            exit_text(out.code),
            cap(String::from_utf8_lossy(&out.stderr).trim(), 600)
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// One `--re` per sampled name; none when the sample is everything.
pub fn selectors(listed: &[String], max_mutants: u32, seed: Seed) -> Vec<Checked> {
    let chosen = sample(listed, max_mutants, seed);
    if chosen.len() == listed.len() {
        Vec::new()
    } else {
        chosen.into_iter().map(|i| Checked::exact_regex(&listed[i])).collect()
    }
}

/// Scope files as root-relative checked paths; only Rust sources can be
/// mutated, and a file outside the adapter root cannot be reached.
pub fn mutable_files(adapter: &RustAdapter, scope_files: &[PathBuf]) -> Result<Vec<Checked>, Outside> {
    rust_files_under(adapter.root(), scope_files)
}

/// `scope_files`' Rust sources made relative to `root` (repo-relative, empty
/// for the repository root) and checked.
pub fn rust_files_under(root: &Path, scope_files: &[PathBuf]) -> Result<Vec<Checked>, Outside> {
    scope_files
        .iter()
        .filter(|f| f.extension().is_some_and(|e| e == "rs"))
        .map(|f| {
            let under_root = f.strip_prefix(root).map_err(|_| Outside::Root(f.clone()))?;
            Checked::path(under_root).map_err(|rule| Outside::Grammar(f.clone(), rule))
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outside {
    Root(PathBuf),
    Grammar(PathBuf, String),
}

pub fn run(
    adapter: &RustAdapter,
    repo: &Path,
    binding: &Binding,
    scope_files: &[PathBuf],
) -> Result<Score, AdapterError> {
    let r = parse_check_ref(&binding.check_ref)?;
    let root = adapter.root_in(repo);
    let tools = match resolve(&root, &[Need::Nextest, Need::Mutants], adapter.tool_env()) {
        Resolution::Ready(tools) => tools,
        Resolution::Missing { reason, versions } => return Ok(errored(reason, versions)),
    };
    let files = match mutable_files(adapter, scope_files) {
        Ok(files) => files,
        Err(Outside::Root(f)) => {
            let reason = format!(
                "scope file {} lies outside the adapter root `{}`; this adapter cannot mutate it",
                f.display(),
                adapter.root().display()
            );
            return Ok(errored(reason, tools.versions));
        }
        Err(Outside::Grammar(f, rule)) => return Err(AdapterError::Unsafe { value: f.display().to_string(), rule }),
    };
    if files.is_empty() {
        return Ok(Score { outcome: ScoreOutcome::NoMutants, tool_versions: tools.versions, jobs: None });
    }
    let listed = match list(&tools.cargo, &root, &r, adapter.features(), &files, adapter.tool_env()) {
        Ok(listed) => listed,
        Err(reason) => return Ok(errored(reason, tools.versions)),
    };
    if listed.is_empty() {
        return Ok(Score { outcome: ScoreOutcome::NoMutants, tool_versions: tools.versions, jobs: None });
    }
    let seed = Seed::for_scoring(binding.id);
    let names: Vec<String> = listed.iter().map(|m| m.name.clone()).collect();
    let chosen = selectors(&names, adapter.limits().max_mutants, seed);
    let tmp = tempfile::tempdir().map_err(|e| AdapterError::Temp { message: e.to_string() })?;
    let jobs =
        adapter.limits().jobs_for(&std::env::temp_dir(), copy_bytes(&root, &target_base(&root, adapter.tool_env())?));
    let command = plan(
        &tools.cargo,
        &root,
        &r,
        adapter.features(),
        tmp.path(),
        &files,
        &chosen,
        jobs.count(),
        seed,
        Budget::DEFAULT,
    )
    .envs(adapter.tool_env())
    // Last, so it wins: in one shared directory parallel jobs run each other's mutants.
    .envs(&per_copy_env());
    let out = match command.run() {
        Ok(out) => out,
        Err(e) => return Ok(errored(format!("cargo-mutants did not run: {e}"), tools.versions)),
    };
    let outcomes = std::fs::read_to_string(tmp.path().join(OUTCOMES_FILE)).ok().map(|text| parse_outcomes(&text));
    Ok(Score {
        outcome: outcome_of(&out, outcomes, adapter.root(), &listed),
        tool_versions: tools.versions,
        jobs: Some(jobs),
    })
}

/// Names cargo-mutants leaves out of a copy of the tree.
const NOT_COPIED: &[&str] = &["target", ".git", "mutants.out", "mutants.out.old"];

/// The bytes one cargo-mutants job takes: the tree it copies plus the
/// build it makes, read as the `debug` of `target`, where the tree's checks
/// build. `None` with none to measure by.
// shortcut: file lengths, symlinks not followed, every checked test counted; measure one job's build if that misleads.
pub fn copy_bytes(root: &Path, target: &Path) -> Option<u64> {
    let build = target.join("debug");
    build.is_dir().then(|| tree_bytes(root, NOT_COPIED).saturating_add(tree_bytes(&build, &[])))
}

/// The summed file lengths under `dir`, skipping the top-level names in `skip`.
fn tree_bytes(dir: &Path, skip: &[&str]) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    entries
        .flatten()
        .filter(|e| !skip.iter().any(|s| e.file_name() == *s))
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => tree_bytes(&e.path(), &[]),
            Ok(t) if t.is_file() => e.metadata().map_or(0, |m| m.len()),
            _ => 0,
        })
        .fold(0, u64::saturating_add)
}

fn errored(reason: String, tool_versions: ToolVersions) -> Score {
    Score { outcome: ScoreOutcome::Errored { reason }, tool_versions, jobs: None }
}

/// Exit code and `outcomes.json` to an outcome, with the mutants `listed`
/// under the adapter's `root` before the run; anything incomplete is `Errored`.
pub fn outcome_of(
    out: &Output,
    outcomes: Option<Result<MutantsOutcome, proob_facts::error::ParseError>>,
    root: &Path,
    listed: &[Listed],
) -> ScoreOutcome {
    let tail = || cap(String::from_utf8_lossy(&out.stderr).trim(), 600);
    match (out.code, outcomes) {
        (Some(EXIT_BASELINE_FAILED), _) => ScoreOutcome::Errored {
            reason: "baseline failed: the bound test does not pass before any mutation, so nothing can be scored"
                .into(),
        },
        (Some(EXIT_SUCCESS | EXIT_FOUND_PROBLEMS | EXIT_TIMEOUT), Some(Ok(o))) => scored(&o, root, listed),
        (_, Some(Err(e))) => {
            ScoreOutcome::Errored { reason: format!("cargo-mutants' outcomes.json could not be read: {e}") }
        }
        (code, _) => ScoreOutcome::Errored {
            reason: format!("cargo-mutants failed (exit {}); last output: {}", exit_text(code), tail()),
        },
    }
}

fn scored(o: &MutantsOutcome, root: &Path, listed: &[Listed]) -> ScoreOutcome {
    match (o.baseline, o.total_mutants) {
        (Baseline::Failed, _) => ScoreOutcome::Errored {
            reason: "baseline failed: the bound test does not pass before any mutation, so nothing can be scored"
                .into(),
        },
        (_, 0) => ScoreOutcome::NoMutants,
        _ => match reports(o, root, listed) {
            Ok(mutants) => ScoreOutcome::Scored { mutants },
            Err(why) => ScoreOutcome::Errored {
                reason: format!("cargo-mutants' outcomes.json cannot be scored: {why}; it counted {}", o.counts_text()),
            },
        },
    }
}

/// Every listed mutant with what the run made of it, or why the two do not fit.
fn reports(o: &MutantsOutcome, root: &Path, listed: &[Listed]) -> Result<Vec<MutantReport>, String> {
    let mut ran: BTreeMap<&str, VecDeque<Ran>> = BTreeMap::new();
    o.ran.iter().for_each(|(name, fate)| ran.entry(name).or_default().push_back(*fate));
    let mut status = |m: &Listed| match ran.get_mut(m.name.as_str()).and_then(VecDeque::pop_front) {
        Some(Ran::Caught) => MutantStatus::Killed,
        Some(Ran::Missed) => MutantStatus::Survived,
        Some(Ran::Timeout) => MutantStatus::Timeout,
        Some(Ran::Unviable) => MutantStatus::Unviable,
        None => MutantStatus::Unsampled,
    };
    let mutants: Vec<MutantReport> = listed.iter().map(|m| MutantReport::listed(root, m, status(m))).collect();
    if let Some((name, _)) = ran.iter().find(|(_, left)| !left.is_empty()) {
        return Err(format!("mutant `{name}` ran and was not listed"));
    }
    let t = tally(&mutants);
    let own = Tally { killed: o.caught, survived: o.missed, timeout: o.timeout, unviable: o.unviable, ..t };
    let all_ran = o.ran.len() == o.total_mutants as usize;
    if t == own && all_ran { Ok(mutants) } else { Err("its entries do not add up to its counts".to_string()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(name: &str) -> Listed {
        Listed {
            name: name.into(),
            file: "src/a.rs".into(),
            line: 4,
            column: 5,
            edit: "replace f with 0".into(),
            function: Some("f".into()),
            diff: String::new(),
        }
    }

    fn outcome(names: &[&str], ran: &[(&str, Ran)], missed: u32) -> ScoreOutcome {
        let o = MutantsOutcome {
            total_mutants: ran.len() as u32,
            caught: ran.iter().filter(|(_, r)| *r == Ran::Caught).count() as u32,
            missed,
            timeout: 0,
            unviable: 0,
            baseline: Baseline::Passed,
            ran: ran.iter().map(|(n, r)| (n.to_string(), *r)).collect(),
        };
        let out = Output { code: Some(EXIT_FOUND_PROBLEMS), stdout: Vec::new(), stderr: Vec::new() };
        let listed: Vec<Listed> = names.iter().map(|n| listed(n)).collect();
        outcome_of(&out, Some(Ok(o)), Path::new("services/api"), &listed)
    }

    #[test]
    fn every_listed_mutant_keeps_its_place_and_its_fate() {
        let got = outcome(
            &["a", "b", "twice", "twice", "c"],
            &[("twice", Ran::Caught), ("a", Ran::Missed), ("twice", Ran::Missed)],
            2,
        );
        let ScoreOutcome::Scored { mutants } = &got else { panic!("{got:?}") };
        use MutantStatus::{Killed, Survived, Unsampled};
        let seen: Vec<MutantStatus> = mutants.iter().map(|m| m.status).collect();
        assert_eq!(seen, [Survived, Unsampled, Killed, Survived, Unsampled]);
        assert_eq!(mutants[0].file, "services/api/src/a.rs", "from the repository's root");
        assert_eq!((mutants[0].symbol.as_deref(), mutants[0].line), (Some("f"), Some(4)));
        assert_eq!(got.tally(), Some(Tally { killed: 1, survived: 2, unsampled: 2, ..Tally::default() }));

        let forward = outcome(&["twice", "twice"], &[("twice", Ran::Caught), ("twice", Ran::Missed)], 1);
        let reversed = outcome(&["twice", "twice"], &[("twice", Ran::Missed), ("twice", Ran::Caught)], 1);
        let ScoreOutcome::Scored { mutants } = &reversed else { panic!("{reversed:?}") };
        let seen: Vec<MutantStatus> = mutants.iter().map(|m| m.status).collect();
        assert_eq!(seen, [Survived, Killed]);
        assert_eq!(reversed.tally(), Some(Tally { killed: 1, survived: 1, ..Tally::default() }));
        assert_eq!(reversed.tally(), forward.tally());
    }

    #[test]
    fn a_run_that_does_not_fit_its_listing_or_its_counts_is_no_score_and_keeps_the_counts() {
        for (names, ran, missed, why) in [
            (vec!["a"], vec![("a", Ran::Missed), ("b", Ran::Missed)], 2, "`b` ran and was not listed"),
            (vec!["a"], vec![("a", Ran::Missed), ("a", Ran::Missed)], 2, "`a` ran and was not listed"),
            (vec!["a", "b"], vec![("a", Ran::Missed)], 2, "do not add up"),
        ] {
            let got = outcome(&names, &ran, missed);
            let ScoreOutcome::Errored { reason } = &got else { panic!("{got:?}") };
            assert!(reason.contains(why) && reason.contains("0 caught, 2 missed"), "{reason}");
        }
    }
}
