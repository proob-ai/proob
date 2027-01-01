//! `score` for a TLA+ binding: TLC with only the bound property, on spec
//! mutants (`mutate`) in the check's temporary copy. The scope files are
//! code the model describes and never runs, so they are not mutated.
//!
//! Fates:
//!
//! - the bound property is violated: **killed**;
//! - TLC completes with no error: **survived**;
//! - the per-mutant limit, proob's memory budget, or a Java heap exhausted:
//!   **timeout**;
//! - a parse or semantic error, a deadlock (it says nothing about the
//!   property), or anything unrecognised: **unviable**, excluded from every
//!   denominator.
//!
//! The unmutated spec runs first (the baseline) and must report no
//! violation, or nothing is scored. Each mutant gets five times the
//! baseline's time, at least `MIN_MUTANT_TIMEOUT`. Mutants
//! beyond `max_mutants` are chosen by `mutation::sample` under the
//! property's scoring seed and the rest counted as unsampled.
//!
//! # Jobs
//!
//! Mutants run side by side (`mutation::Limits::jobs_for`), each in a TLC
//! process of its own with the check's one worker, in a lab of its own. The
//! jobs share one memory budget: no more run than baselines fit in it
//! (`Jobs::within_memory`), and each is stopped past its equal share. Only
//! a verdict that load cannot change stands (`settled`); every other mutant,
//! such as one out of time or memory, runs again alone with the whole budget,
//! so the score is the one a sequential run gives.
use crate::mutation::{placed, sample};
use crate::tla::check::{Lab, judge, out_of_memory, versions_of};
use crate::tla::discover::cfg_of;
use crate::tla::mutate::{Mutant, OPERATOR_SET, mutants};
use crate::tla::tools::{Resolution, Tools, resolve};
use crate::tla::{TlaAdapter, cfg, parse_check_ref};
use crate::verus::score::{BASELINE_TIMEOUT, TIMEOUT_MULTIPLIER};
use crate::{
    AdapterError, Binding, CheckOutcome, MutantReport, MutantStatus, Score, ScoreOutcome, Seed, ToolVersions, repo_path,
};
use proob_facts::parsers::tlc::{Class, classify};
use proob_spawn::{Output, SpawnError};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Recorded in `tool_versions` under `OPERATOR_SET_KEY`.
pub const OPERATOR_SET_KEY: &str = "spec-mutants";
/// The least a mutant gets: a JVM start and a parse, with room. A mutant
/// that unbounds the state space (`+ 1` to `- 1` on a counter) runs until
/// this, so it is far below the cargo adapters' minimum.
pub const MIN_MUTANT_TIMEOUT: Duration = Duration::from_secs(20);

/// TLC's exit codes for a spec, a safety or a liveness property it could not
/// evaluate (`FAILURE_*_EVAL` in its `EC.ExitStatus`): the spec's fault, not the load's.
const EVAL_FAILURES: std::ops::RangeInclusive<i32> = 75..=77;

/// What one mutant's TLC run means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fate {
    Killed,
    Survived,
    Timeout,
    Unviable,
}

impl From<Fate> for MutantStatus {
    fn from(f: Fate) -> MutantStatus {
        match f {
            Fate::Killed => MutantStatus::Killed,
            Fate::Survived => MutantStatus::Survived,
            Fate::Timeout => MutantStatus::Timeout,
            Fate::Unviable => MutantStatus::Unviable,
        }
    }
}

/// Pure: the fate of a finished run's class and exit code, checking `name`.
pub fn fate_of(class: &Class, code: Option<i32>, name: &str) -> Fate {
    match class {
        Class::InvariantViolated { invariant, .. } if invariant == name && code != Some(0) => Fate::Killed,
        Class::PropertyViolated { property, .. } if property == name && code != Some(0) => Fate::Killed,
        Class::ConjunctViolated { .. } | Class::TemporalViolated { .. } if code != Some(0) => Fate::Killed,
        Class::NoError if code == Some(0) => Fate::Survived,
        Class::OutOfMemory => Fate::Timeout,
        // A mutant that leaves no reachable state is checked against nothing: no verdict.
        Class::NoError
        | Class::NoStates
        | Class::MayMiss(_)
        | Class::InvariantViolated { .. }
        | Class::PropertyViolated { .. }
        | Class::ConjunctViolated { .. }
        | Class::TemporalViolated { .. }
        | Class::Deadlock { .. }
        | Class::ParseError { .. }
        | Class::SemanticError { .. }
        | Class::Unrecognised { .. } => Fate::Unviable,
    }
}

/// Pure: the fate of one run. A process that never started aborts the
/// score (`Err`): every later mutant would fail the same way.
pub fn fate(run: Result<&Output, &SpawnError>, name: &str) -> Result<Fate, String> {
    match run {
        Err(SpawnError::TimedOut { .. } | SpawnError::OutOfMemory { .. }) => Ok(Fate::Timeout),
        Err(e) => Err(e.to_string()),
        Ok(out) => {
            let class = classify(&String::from_utf8_lossy(&out.stdout), &String::from_utf8_lossy(&out.stderr));
            Ok(fate_of(&class, out.code, name))
        }
    }
}

/// Pure: the fate of a run that had others beside it, when it is also the fate
/// of the same run alone: TLC finished and said something it always says of
/// this spec. Out of time or memory, not started, killed, or not understood
/// can be the load's doing: `None`.
pub fn settled(run: Result<&Output, &SpawnError>, name: &str) -> Option<Fate> {
    let out = run.ok().filter(|out| out.code.is_some())?;
    match classify(&String::from_utf8_lossy(&out.stdout), &String::from_utf8_lossy(&out.stderr)) {
        Class::Unrecognised { .. } if out.code.is_some_and(|c| EVAL_FAILURES.contains(&c)) => Some(Fate::Unviable),
        Class::OutOfMemory | Class::Unrecognised { .. } => None,
        class => Some(fate_of(&class, out.code, name)),
    }
}

/// `f` of every index below `n`, in index order, computed by one thread per worker.
fn pool<W: Send, T: Send>(workers: Vec<W>, n: usize, f: impl Fn(&W, usize) -> T + Sync) -> Vec<T> {
    let (next, f) = (&AtomicUsize::new(0), &f);
    let mut done: Vec<(usize, T)> = std::thread::scope(|scope| {
        let work = |w: W| {
            let claimed = std::iter::from_fn(|| Some(next.fetch_add(1, Ordering::Relaxed)).filter(|i| *i < n));
            claimed.map(|i| (i, f(&w, i))).collect::<Vec<_>>()
        };
        let threads: Vec<_> = workers.into_iter().map(|w| scope.spawn(move || work(w))).collect();
        threads.into_iter().flat_map(|t| t.join().unwrap_or_else(|p| std::panic::resume_unwind(p))).collect()
    });
    done.sort_unstable_by_key(|(i, _)| *i);
    done.into_iter().map(|(_, t)| t).collect()
}

/// Pure: every spec mutant of the module at `file` (from the repository's
/// root), with the fates of the `chosen` ones.
pub fn scored(all: &[Mutant], file: &str, chosen: &[usize], fates: &[Fate]) -> ScoreOutcome {
    let report = |(m, fate): (&Mutant, Option<Fate>)| MutantReport {
        name: m.name.clone(),
        file: file.to_string(),
        symbol: Some(m.definition.clone()),
        line: Some(m.line),
        column: Some(m.column),
        edit: Some(m.edit.clone()),
        status: fate.map_or(MutantStatus::Unsampled, MutantStatus::from),
        detail: None,
    };
    ScoreOutcome::Scored { mutants: all.iter().zip(placed(all.len(), chosen, fates)).map(report).collect() }
}

/// The names `mutate` starts from (`NEXT`, `SPECIFICATION`) and those it
/// leaves alone (`INIT`, else `Init`, and the bound name), from the cfg.
pub fn roots(cfg_text: &str, name: &str) -> (Vec<String>, Vec<String>) {
    let init = cfg::names(cfg_text, &["INIT"]);
    let init = if init.is_empty() { vec!["Init".to_string()] } else { init };
    (cfg::names(cfg_text, &["NEXT", "SPECIFICATION"]), init.into_iter().chain([name.to_string()]).collect())
}

pub fn run(adapter: &TlaAdapter, repo: &Path, binding: &Binding) -> Result<Score, AdapterError> {
    let r = parse_check_ref(&binding.check_ref)?;
    let operator_set = (OPERATOR_SET_KEY.to_string(), OPERATOR_SET.to_string());
    let tools = match resolve(adapter.tool_env()) {
        Resolution::Ready(tools) => tools,
        Resolution::Missing { reason, versions } => {
            return Ok(errored(reason, versions.into_iter().chain([operator_set]).collect()));
        }
    };
    let root = adapter.root_in(repo);
    let module = Path::new(r.module.as_str());
    let text = read(&root.join(module))?;
    let (from, excluded) = roots(&read(&root.join(cfg_of(module)))?, r.name.as_str());
    let all = mutants(&text, r.module.as_str(), &from, &excluded);
    let versions = |v: ToolVersions| v.into_iter().chain([operator_set.clone()]).collect::<ToolVersions>();
    if all.is_empty() {
        return Ok(Score { outcome: ScoreOutcome::NoMutants, tool_versions: versions(tools.versions), jobs: None });
    }
    let names: Vec<String> = all.iter().map(|m| m.name.clone()).collect();
    let chosen = sample(&names, adapter.limits().max_mutants, Seed::for_scoring(binding.id));
    let lab = Lab::new(adapter, repo, binding, &r)?;
    let (took, peak, baseline_versions) = match baseline(adapter, &lab, &tools, r.name.as_str()) {
        Ok(ok) => ok,
        Err(reason) => return Ok(errored(reason, versions(tools.versions))),
    };
    let per_mutant = (took * TIMEOUT_MULTIPLIER).max(MIN_MUTANT_TIMEOUT);
    let io = |e: std::io::Error| AdapterError::Io { path: lab.spec.clone(), message: e.to_string() };
    let budget = proob_spawn::memory_budget();
    let jobs = adapter.limits().jobs_for(&std::env::temp_dir(), None).within_memory(budget, peak);
    let sampled: Vec<&Mutant> = chosen.iter().map(|&i| &all[i]).collect();
    let beside = |lab: &Lab, i: usize, share: Option<u64>| {
        std::fs::write(&lab.spec, sampled[i].apply(&text)).ok()?;
        let run = lab.run_limited(adapter, &tools, per_mutant, share).map(|(out, _)| out);
        settled(run.as_ref(), r.name.as_str())
    };
    let first = match (jobs.count() as usize).min(sampled.len()) {
        0 | 1 => vec![None; sampled.len()],
        n => {
            let labs = (0..n).map(|_| lab.twin()).collect::<Result<Vec<_>, _>>()?;
            pool(labs, sampled.len(), |lab, i| beside(lab, i, budget.map(|b| b / n as u64)))
        }
    };
    let mut fates = Vec::with_capacity(sampled.len());
    for (m, first) in sampled.iter().zip(first) {
        if let Some(f) = first {
            fates.push(f);
            continue;
        }
        std::fs::write(&lab.spec, m.apply(&text)).map_err(io)?;
        match fate(lab.run(adapter, &tools, per_mutant).as_ref(), r.name.as_str()) {
            Ok(f) => fates.push(f),
            Err(e) => return Ok(errored(format!("mutant {} did not run: {e}", m.name), versions(baseline_versions))),
        }
    }
    let outcome = scored(&all, &repo_path(adapter.root(), r.module.as_str()), &chosen, &fates);
    Ok(Score { outcome, tool_versions: versions(baseline_versions), jobs: Some(jobs) })
}

/// The unmutated spec must hold; how long it took, the most memory it was seen
/// to use, and the versions it printed, or why it did not.
fn baseline(
    adapter: &TlaAdapter,
    lab: &Lab,
    tools: &Tools,
    name: &str,
) -> Result<(Duration, Option<u64>, ToolVersions), String> {
    let started = Instant::now();
    let why = match lab.run_limited(adapter, tools, BASELINE_TIMEOUT, proob_spawn::memory_budget()) {
        Ok((out, peak)) => match judge(&out, name) {
            CheckOutcome::NoViolation => return Ok((started.elapsed(), peak, versions_of(tools, &out))),
            CheckOutcome::Violation { trace } => format!("violation: {trace}"),
            CheckOutcome::Errored { reason } => reason,
            other => format!("{other:?}"),
        },
        Err(SpawnError::TimedOut { after, .. }) => format!("TLC timed out after {} minutes", after.as_secs() / 60),
        Err(SpawnError::OutOfMemory { limit_bytes, .. }) => out_of_memory(limit_bytes),
        Err(e) => format!("TLC did not run: {e}"),
    };
    Err(format!("baseline failed: the spec does not hold before any mutation: {why}"))
}

fn errored(reason: String, tool_versions: ToolVersions) -> Score {
    Score { outcome: ScoreOutcome::Errored { reason }, tool_versions, jobs: None }
}

fn read(path: &Path) -> Result<String, AdapterError> {
    std::fs::read_to_string(path).map_err(|e| AdapterError::Io { path: path.to_path_buf(), message: e.to_string() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fates_by_class() {
        let violated = Class::InvariantViolated { invariant: "Inv".into(), trace: Vec::new() };
        assert_eq!(fate_of(&violated, Some(12), "Inv"), Fate::Killed);
        assert_eq!(fate_of(&violated, Some(12), "Other"), Fate::Unviable, "not the bound invariant");
        assert_eq!(fate_of(&Class::TemporalViolated { trace: Vec::new() }, Some(13), "P"), Fate::Killed);
        let action = Class::PropertyViolated { property: "P".into(), trace: Vec::new() };
        assert_eq!(fate_of(&action, Some(13), "P"), Fate::Killed);
        assert_eq!(fate_of(&action, Some(13), "Other"), Fate::Unviable, "not the bound property");
        assert_eq!(fate_of(&action, Some(0), "P"), Fate::Unviable, "the exit code must agree");
        let conjunct =
            Class::ConjunctViolated { at: "line 1, col 1 to line 1, col 2 of module M".into(), trace: Vec::new() };
        assert_eq!(fate_of(&conjunct, Some(13), "P"), Fate::Killed);
        assert_eq!(fate_of(&Class::NoError, Some(0), "Inv"), Fate::Survived);
        assert_eq!(fate_of(&Class::NoError, Some(1), "Inv"), Fate::Unviable);
        assert_eq!(
            fate_of(&Class::NoStates, Some(0), "Inv"),
            Fate::Unviable,
            "no state is no verdict, never a survivor"
        );
        assert_eq!(fate_of(&Class::Deadlock { trace: Vec::new() }, Some(11), "Inv"), Fate::Unviable);
        assert_eq!(fate_of(&Class::ParseError { detail: String::new() }, Some(150), "Inv"), Fate::Unviable);
        assert_eq!(fate_of(&Class::OutOfMemory, Some(1), "Inv"), Fate::Timeout);
        let timed_out = SpawnError::TimedOut { program: "java".into(), after: Duration::from_secs(1) };
        assert_eq!(fate(Err(&timed_out), "Inv"), Ok(Fate::Timeout));
        let oom = SpawnError::OutOfMemory { program: "java".into(), limit_bytes: 1, peak_bytes: 2 };
        assert_eq!(fate(Err(&oom), "Inv"), Ok(Fate::Timeout));
        assert!(fate(Err(&SpawnError::Start { program: "java".into(), message: "gone".into() }), "Inv").is_err());
    }

    #[test]
    fn a_capped_score_names_every_mutant_and_the_action_it_is_in() {
        let text = "---- MODULE M ----\nA == x < 1\nB == x < 2\nC == x < 3\nNext == A \\/ B \\/ C\n====\n";
        let all = mutants(text, "M.tla", &["Next".to_string()], &[]);
        let file = repo_path(Path::new("services/api"), "M.tla");
        let outcome = scored(&all, &file, &[0, 2], &[Fate::Killed, Fate::Survived]);
        let ScoreOutcome::Scored { mutants } = &outcome else { panic!("{outcome:?}") };
        let seen: Vec<_> = mutants.iter().map(|m| (m.symbol.as_deref().unwrap_or(""), m.line, m.status)).collect();
        assert_eq!(
            seen,
            [
                ("A", Some(2), MutantStatus::Killed),
                ("B", Some(3), MutantStatus::Unsampled),
                ("C", Some(4), MutantStatus::Survived),
            ]
        );
        assert!(mutants.iter().all(|m| m.file == "services/api/M.tla"), "{mutants:?}");
        assert_eq!(outcome.tally(), Some(crate::Tally { killed: 1, survived: 1, unsampled: 1, ..Default::default() }));
    }

    #[test]
    fn beside_others_only_a_verdict_load_cannot_change_is_settled() {
        let out = |code, stdout: &str| Output { code, stdout: stdout.as_bytes().to_vec(), stderr: Vec::new() };
        let violated = "Error: Invariant Inv is violated.\n";
        assert_eq!(settled(Ok(&out(Some(12), violated)), "Inv"), Some(Fate::Killed));
        assert_eq!(settled(Ok(&out(Some(11), "Error: Deadlock reached.\n")), "Inv"), Some(Fate::Unviable));
        assert_eq!(settled(Ok(&out(None, violated)), "Inv"), None, "killed by a signal");
        assert_eq!(settled(Ok(&out(Some(1), "java.lang.OutOfMemoryError: Java heap space\n")), "Inv"), None);
        assert_eq!(settled(Ok(&out(Some(1), "could not reserve enough space\n")), "Inv"), None);
        assert_eq!(settled(Ok(&out(Some(75), "Error: y is not assigned\n")), "Inv"), Some(Fate::Unviable));
        assert_eq!(settled(Ok(&out(Some(75), "java.lang.OutOfMemoryError\n")), "Inv"), None);
        let program = || "java".into();
        for e in [
            SpawnError::TimedOut { program: program(), after: Duration::from_secs(1) },
            SpawnError::OutOfMemory { program: program(), limit_bytes: 1, peak_bytes: 2 },
            SpawnError::Start { program: program(), message: "no more processes".into() },
        ] {
            assert_eq!(settled(Err(&e), "Inv"), None, "{e}");
        }
    }

    #[test]
    fn a_pool_gives_every_index_once_in_order_whichever_finishes_first() {
        let slow_first = |w: &u8, i: usize| {
            std::thread::sleep(Duration::from_millis(if i == 0 { 50 } else { 1 }));
            (i, *w)
        };
        let done = pool(vec![1_u8, 2, 3], 20, slow_first);
        assert_eq!(done.iter().map(|(i, _)| *i).collect::<Vec<_>>(), (0..20).collect::<Vec<_>>());
        assert!(done[1..].iter().any(|(_, w)| *w != done[0].1), "another worker went on beside the slow one");
        assert!(pool(vec![1_u8], 0, slow_first).is_empty());
    }

    #[test]
    fn roots_and_exclusions_come_from_the_cfg() {
        let (from, excluded) = roots("SPECIFICATION Spec\nINVARIANT Inv\n", "Inv");
        assert_eq!((from, excluded), (vec!["Spec".to_string()], vec!["Init".to_string(), "Inv".to_string()]));
        let (from, excluded) = roots("INIT Start\nNEXT Step\n", "Inv");
        assert_eq!((from, excluded), (vec!["Step".to_string()], vec!["Start".to_string(), "Inv".to_string()]));
    }
}
