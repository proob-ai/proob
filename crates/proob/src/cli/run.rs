//! `proob run <check|score> <id>`: one property's bound check or strength
//! score through its adapter, rendered as a local run, unverified.
//!
//! The property is found, the registry's adapters discover the bindings, the
//! one carrying this id is run with the adapter's seed and budget (or the
//! flags), and the result is a `RunResultRecord`: the same measurement shape
//! as evidence with no run id and no workflow blob, so nothing can mistake
//! it for evidence. `--json` prints that record on one line, with a score's
//! `mutants` beside it (`mutants::RunJ`); `--record` appends the record alone
//! to `proob/.cache/results/results.jsonl`, the file the Action's execute job
//! uploads and its judge job hands to `check --results`. Exit 0 for a positive
//! or neutral outcome, 1 for a counterexample, 2 when the run errored.
use crate::cli::Exit;
use crate::cli::adapters::{Discovered, adapter_error, read};
use crate::cli::backend::with_offline_backend;
use crate::cli::error::CliError;
use crate::cli::hash::{Hashes, find, hashes, wanted};
use crate::cli::mutants::{self, MutantJ, RunJ};
use crate::cli::shadow::is_shadow;
use crate::cli::strength::{self, Strength, strength_of};
use crate::cli::validate::{problems_of, proof_item};
use crate::cli::vocab;
use crate::cli::workspace::{LoadedProperty, Workspace};
use proob_adapters::{
    AdapterError, Availability, Binding, Budget, Cases, CheckOutcome, Count, MutantReport, ProofMeasure, ScoreOutcome,
    Seed, availability, language_name, tally,
};
use proob_core::types::Kind;
use proob_effects::git::{Git, Repo};
use proob_facts::config::{Config, Language};
use proob_facts::convert;
use proob_facts::evidence::{Algo, EvidenceKind, OutcomeRecord, Replay, not_tested};
use proob_facts::hex;
use proob_facts::paths::RESULTS_DIR;
use proob_facts::results::{RESULTS_FILE, RunResultRecord};
use proob_facts::ulid;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum What {
    /// The kind's primary evidence: the property-based test, proof, or model.
    Check,
    /// The strength measure: mutation scoring with only the bound check.
    Score,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options<'a> {
    /// How this proob was called, up to the subcommand ([`crate::cli::called_as`]): a replay command begins with it.
    pub proob: &'a str,
    pub cases: Cases,
    pub seed: Option<u64>,
    pub record: bool,
    pub json: bool,
}

/// What one run produced, for rendering.
pub struct Outcome {
    pub record: RunResultRecord,
    pub property_path: String,
    pub title: String,
    pub check_ref: String,
    pub token: String,
    pub scope_files: usize,
    pub recorded: Option<PathBuf>,
    /// The command that replays the run from where the user is; not part of the record.
    pub replay: Option<String>,
    /// A score's parallel jobs and why (`Jobs::line`); not part of the record.
    pub jobs: Option<String>,
    /// The count a score asked for; not part of the record.
    pub cases: Option<String>,
    /// What a passing check says of its count; not part of the record.
    pub passed: Option<String>,
    /// The checks the model lists that this check did not run; not part of the record.
    pub unchecked: Vec<String>,
    /// A score's mutants, run or not; not part of the record.
    pub mutants: Vec<MutantReport>,
    /// What a score says of the check: this one, or for a passing check the
    /// latest recorded one. `None` for a check that did not pass or cannot be scored.
    pub strength: Option<Strength>,
    pub kind: Kind,
    /// The whole command that scores this check and records it.
    pub score_command: String,
}

pub fn run(ws: &Workspace, config: &Config, what: What, id: &str, opts: Options<'_>) -> Result<Exit, CliError> {
    let (properties, discovered) = readable(ws, config, id)?;
    let property = find(&properties, id)?;
    let discovered = discovered.ok_or_else(|| no_adapter(config, property))?;
    let out = perform(ws, config, &discovered, property, what, opts)?;
    print(&out, opts.json)?;
    Ok(exit_of(&out.record.outcome))
}

/// The properties and checks that can be read, for a run of `id` alone. A
/// problem elsewhere is only a warning: it cannot change what this one check
/// does. It is an error when it might be about `id`: its text is in the same
/// file (a label proob cannot read there may be a second check of it), or the
/// problem hides which labels there are.
fn readable(ws: &Workspace, config: &Config, id: &str) -> Result<(Vec<LoadedProperty>, Option<Discovered>), CliError> {
    let id = ulid::encode(wanted(id)?);
    let (properties, mut problems) = ws.read_properties()?;
    let (discovered, unread) = read(ws, config)?.map_or((None, Vec::new()), |(d, unread)| (Some(d), unread));
    let hides = |e: &AdapterError| !matches!(e, AdapterError::Token { .. } | AdapterError::Duplicate { .. });
    if let Some((_, e)) = unread.iter().find(|(_, e)| hides(e)) {
        return Err(adapter_error(e.clone()));
    }
    problems.extend(problems_of(&unread));
    if let Some(p) = problems.iter().find(|p| may_name(&ws.root.join(&p.file), &id)) {
        return Err(CliError::Usage(format!(
            "{p}; {} may hold another label or rule file of {id}, so its check did not run; run `proob validate`",
            p.file
        )));
    }
    problems.iter().for_each(|p| eprintln!("warning: {p}"));
    Ok((properties, discovered))
}

/// Whether the file holds the id, in either case as a label may, or cannot be
/// read. Without its NUL bytes, UTF-16 text shows the id too.
fn may_name(file: &Path, id: &str) -> bool {
    std::fs::read(file).map_or(true, |mut bytes| {
        bytes.retain(|b| *b != 0);
        String::from_utf8_lossy(&bytes).to_ascii_uppercase().contains(id)
    })
}

/// One run of `what` for `property` through the adapter that bound it, as
/// `run` performs it: the same code path the Action's execute job calls in
/// process, once per property, with `record` set. Prints nothing.
pub fn perform(
    ws: &Workspace,
    config: &Config,
    discovered: &Discovered,
    property: &LoadedProperty,
    what: What,
    opts: Options<'_>,
) -> Result<Outcome, CliError> {
    let (adapter, binding) = discovered.binding(property.id).ok_or_else(|| unbound(property, discovered))?;
    check_kind(property, adapter.language(), binding)?;
    let h = property_hashes(ws, config, discovered, property)?;
    let mut passed = None;
    let mut mutants = Vec::new();
    let (outcome, replay, tool_versions, kind, jobs, unchecked) = match what {
        What::Check => {
            let seed = Seed(opts.seed.unwrap_or_else(seed_from_clock));
            let check = adapter.check(&ws.root, binding, opts.cases, seed).map_err(adapter_error)?;
            passed = match check.outcome {
                CheckOutcome::NoCounterexample { ran, .. } => Some(passed_text(ran, opts.cases)),
                _ => None,
            };
            let (outcome, replay) = check_record(check.outcome);
            (outcome, replay, check.tool_versions, evidence_kind(binding.kind), None, check.unchecked)
        }
        What::Score => match proob_adapters::mutation::room(&ws.root) {
            Err(reason) => (OutcomeRecord::Errored { reason }, None, Vec::new(), EvidenceKind::Score, None, Vec::new()),
            Ok(()) => {
                let scope: Vec<PathBuf> = h.scope_files.iter().map(PathBuf::from).collect();
                let score = adapter.score(&ws.root, binding, &scope).map_err(adapter_error)?;
                let jobs = score.jobs.map(|j| j.line());
                let (outcome, listed) = score_record(score.outcome);
                mutants = listed;
                (outcome, None, score.tool_versions, EvidenceKind::Score, jobs, Vec::new())
            }
        },
    };
    let record = RunResultRecord {
        schema_version: 1,
        id: property.file.id.clone(),
        kind,
        algo: Algo::Sha256,
        content_hash: h.content_hash.clone(),
        binding_hash: h.binding_hash.clone().unwrap_or_default(),
        scope_hash: h.scope_hash.clone().unwrap_or_default(),
        outcome,
        replay,
        tool_versions: tool_versions.into_iter().collect::<BTreeMap<_, _>>(),
        head_sha: head_sha(&ws.root),
    };
    let strength = match what {
        What::Score => Some(strength_of(&record.outcome, config.kill_floor)),
        What::Check if adapter.language() == Language::Go || exit_of(&record.outcome) != Exit::Pass => None,
        What::Check => Some(strength::current(&strength::records(&ws.root), &h, config.kill_floor)),
    };
    let recorded = if opts.record { Some(append(&ws.root, &record)?) } else { None };
    Ok(Outcome {
        score_command: score_command(opts.proob, &record.id, is_shadow(&ws.root)),
        replay: record.replay.as_ref().map(|r| replay_command(opts.proob, &record.id, r)),
        record,
        property_path: property.path.clone(),
        title: property.file.title.clone(),
        check_ref: binding.check_ref.clone(),
        token: binding.token.to_string(),
        scope_files: h.scope_files.len(),
        recorded,
        jobs,
        cases: score_cases(what, binding.kind, adapter.language()),
        passed,
        unchecked,
        mutants,
        strength,
        kind: binding.kind,
    })
}

// ---------------------------------------------------------------------------
// Resolution
// ---------------------------------------------------------------------------

pub fn no_adapter(config: &Config, p: &LoadedProperty) -> CliError {
    match config.adapters.first() {
        None => CliError::Usage(format!(
            "cannot run {}: proob/config.toml lists no adapters; `proob doctor` says what to add",
            p.file.id
        )),
        Some(a) => match availability(a.language) {
            Availability::Planned(unit) => CliError::Usage(format!(
                "cannot run {}: no adapter for language {} yet (it arrives in {unit}); the property renders Not checked (no adapter)",
                p.file.id,
                language_name(a.language)
            )),
            Availability::Available => {
                CliError::Usage(format!("cannot run {}: the adapter list resolved to nothing", p.file.id))
            }
        },
    }
}

pub fn unbound(p: &LoadedProperty, d: &Discovered) -> CliError {
    let kani_proof = p.file.kind.map(convert::kind) == Some(Kind::Proof)
        && d.adapters.iter().any(|a| a.language() == Language::Kani);
    match d.uncovered.get(&p.id) {
        Some(u) => CliError::Usage(format!(
            "`proob:{}` at {} binds nothing: {}; the property is Not checked (no adapter)",
            p.file.id, u.token, u.reason
        )),
        None if p.file.kind.map(convert::kind) == Some(Kind::Model) => CliError::Usage(format!(
            "no check carries `proob:{}`: the property is Not checked (no check); bind a model by writing `\\* proob:{}` on the line above \
             the definition of the invariant or property it checks in a .tla module under the tla adapter's root, with the module's .cfg beside it",
            p.file.id, p.file.id
        )),
        None if kani_proof => CliError::Usage(format!(
            "no check carries `proob:{}`: the property is Not checked (no check); bind a Kani harness by writing `// proob:{}` on the line above \
             a `#[kani::proof]` fn (usually in a `#[cfg(kani)]` module of the crate under proof), with its inputs from `kani::any()`",
            p.file.id, p.file.id
        )),
        None => CliError::Usage(format!(
            "no check carries `proob:{}`: the property is Not checked (no check); bind a test by writing `// proob:{}` on the line above its #[test] \
             (Rust), `# proob:{}` on the line above a module-level pytest test function (Python), or `// proob:{}` on the line above a \
             `func TestXxx(t *testing.T)` (Go), or a proof by writing it above an item in a \
             verus! block of a verified crate",
            p.file.id, p.file.id, p.file.id, p.file.id
        )),
    }
}

/// A property that names a kind binds only a check of that kind.
fn check_kind(p: &LoadedProperty, language: Language, b: &Binding) -> Result<(), CliError> {
    let bound = match b.kind {
        Kind::Proof => format!("a proof, {}", proof_item(language)),
        k => format!("a {}", kind_name(k)),
    };
    match p.file.kind.map(convert::kind) {
        Some(declared) if declared != b.kind => Err(CliError::invalid(
            &p.path,
            format!("kind = {} but the bound check at {} is {bound}", kind_name(declared), b.token),
        )),
        _ => Ok(()),
    }
}

fn kind_name(k: Kind) -> &'static str {
    match k {
        Kind::Test => "test",
        Kind::Proof => "proof",
        Kind::Model => "model",
    }
}

fn evidence_kind(k: Kind) -> EvidenceKind {
    match k {
        Kind::Test => EvidenceKind::Check,
        Kind::Proof => EvidenceKind::Proof,
        Kind::Model => EvidenceKind::Model,
    }
}

/// The hashes a run is about, from git and the tree alone: a run never needs
/// GitHub, so it never looks for a token.
fn property_hashes(ws: &Workspace, config: &Config, d: &Discovered, p: &LoadedProperty) -> Result<Hashes, CliError> {
    let bindings = d.bindings();
    let h = with_offline_backend(ws, Some(&bindings), |backend| hashes(ws, backend, p, config.waiver_max_days))?;
    if h.scope_hash.is_none() {
        return Err(CliError::Usage(format!(
            "{}: the scope matches no tracked file, so no run can be about anything (the property is Broken: scope matches nothing). If matching files are new and meant to be tracked, stage only those files with `git add -- <path>`, then run this check again; do not force-add an ignored file solely for proob. Otherwise correct `scope` (or the ignore rule, if the file should be tracked)",
            p.path
        )));
    }
    Ok(h)
}

/// A seed for a run nobody asked to replay: the clock and the process id.
fn seed_from_clock() -> u64 {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    nanos ^ u64::from(std::process::id()).rotate_left(32)
}

fn head_sha(root: &Path) -> Option<String> {
    Git::open(root).head("HEAD").ok().map(|oid| hex::encode_oid(&oid))
}

// ---------------------------------------------------------------------------
// Outcomes to records
// ---------------------------------------------------------------------------

/// Nothing replays a test that generated no input: a seed does nothing there.
fn replay_of(count: Count, seed: Seed) -> Option<Replay> {
    let cases = match count {
        Count::Cases(n) => Some(u64::from(n.0)),
        Count::Unread => None,
        Count::NoCases => return None,
    };
    Some(Replay { seed: seed.0.to_string(), cases })
}

fn check_record(o: CheckOutcome) -> (OutcomeRecord, Option<Replay>) {
    match o {
        CheckOutcome::NoCounterexample { ran, replay } => {
            let budget = match ran {
                Count::Cases(n) => Some(u64::from(n.0)),
                Count::NoCases => Some(0),
                Count::Unread => None,
            };
            (OutcomeRecord::NoCounterexample { budget }, replay_of(ran, replay))
        }
        CheckOutcome::Counterexample { witness, count, replay } => {
            (OutcomeRecord::Counterexample { witness: witness.render() }, replay_of(count, replay))
        }
        CheckOutcome::Verified { measure: ProofMeasure::Verus { rlimit } } => {
            (OutcomeRecord::Verified { rlimit: Some(rlimit), checks: None }, None)
        }
        CheckOutcome::Verified { measure: ProofMeasure::Kani { checks } } => {
            (OutcomeRecord::Verified { rlimit: None, checks: Some(checks) }, None)
        }
        CheckOutcome::ProofFailed { diagnostics } => (OutcomeRecord::ProofFailed { diagnostics }, None),
        CheckOutcome::NoViolation => (OutcomeRecord::NoViolation, None),
        CheckOutcome::Violation { trace } => (OutcomeRecord::Violation { trace }, None),
        CheckOutcome::Errored { reason } => (OutcomeRecord::Errored { reason }, None),
    }
}

/// The record keeps a score's counts; its mutants are for the reader of this run.
fn score_record(o: ScoreOutcome) -> (OutcomeRecord, Vec<MutantReport>) {
    match o {
        ScoreOutcome::Scored { mutants } => {
            let t = tally(&mutants);
            let record = OutcomeRecord::Scored {
                killed: t.killed,
                survived: t.survived,
                timeout: t.timeout,
                unviable: t.unviable,
                unsampled: (t.unsampled > 0).then_some(t.unsampled),
            };
            (record, mutants)
        }
        ScoreOutcome::NoMutants => (OutcomeRecord::NoMutants, Vec::new()),
        ScoreOutcome::Errored { reason } => (OutcomeRecord::Errored { reason }, Vec::new()),
    }
}

pub fn exit_of(o: &OutcomeRecord) -> Exit {
    match o {
        OutcomeRecord::Counterexample { .. } | OutcomeRecord::ProofFailed { .. } | OutcomeRecord::Violation { .. } => {
            Exit::Block
        }
        OutcomeRecord::Errored { .. } => Exit::Usage,
        _ => Exit::Pass,
    }
}

// ---------------------------------------------------------------------------
// Recording and rendering
// ---------------------------------------------------------------------------

/// Appends the record as one line to `proob/.cache/results/results.jsonl`.
fn append(root: &Path, record: &RunResultRecord) -> Result<PathBuf, CliError> {
    let dir = root.join(RESULTS_DIR);
    std::fs::create_dir_all(&dir).map_err(|e| CliError::failed(format!("cannot create {}: {e}", dir.display())))?;
    let path = dir.join(RESULTS_FILE);
    let line = serde_json::to_string(record).map_err(|e| CliError::failed(format!("cannot encode the record: {e}")))?;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| CliError::failed(format!("cannot open {}: {e}", path.display())))?;
    writeln!(file, "{line}").map_err(|e| CliError::failed(format!("cannot write {}: {e}", path.display())))?;
    Ok(PathBuf::from(RESULTS_DIR).join(RESULTS_FILE))
}

fn print(out: &Outcome, json: bool) -> Result<(), CliError> {
    if json {
        let scored = matches!(out.record.outcome, OutcomeRecord::Scored { .. });
        let mutants = scored.then(|| out.mutants.iter().map(MutantJ::from).collect());
        let line = serde_json::to_string(&RunJ { record: &out.record, mutants })
            .map_err(|e| CliError::failed(format!("cannot encode the record: {e}")))?;
        println!("{line}");
        // That line stays the only stdout; the jobs line is for the reader.
        if let Some(jobs) = &out.jobs {
            eprintln!("jobs      {jobs}");
        }
        if let Some(cases) = &out.cases {
            eprintln!("cases     {cases}");
        }
        if let Some(line) = unchecked_text(&out.unchecked) {
            eprintln!("outcome   {line}");
        }
    } else {
        print!("{}", text(out));
    }
    Ok(())
}

/// The whole command that replays a run: without the count, a seed stops at the default.
fn replay_command(proob: &str, id: &str, r: &Replay) -> String {
    let budget = r.cases.map_or(String::new(), |n| format!(" --budget {n}"));
    format!("{proob} run check {id} --seed {}{budget}", r.seed)
}

/// The command that scores `id` and keeps the result, which a shadow does by itself.
pub fn score_command(proob: &str, id: &str, shadow: bool) -> String {
    format!("{proob} run score {id}{}", if shadow { "" } else { " --record" })
}

/// The count a score asked for. Only the runner knows what a test made of it, so this names no count as run.
fn score_cases(what: What, kind: Kind, language: Language) -> Option<String> {
    let keeps = match language {
        Language::Python => "a test's own @settings(max_examples) wins",
        _ => "TestRunner and #[property_test] keep the test's own count",
    };
    (what == What::Score && kind == Kind::Test).then(|| {
        format!(
            "proob asked for {} per mutant ({keeps}); a test that asks for more runs more in `run check` and in the gate",
            Budget::DEFAULT.0
        )
    })
}

/// What a passing check says of its count; `cases` holds a person's `--budget`, when there was one.
fn passed_text(ran: Count, cases: Cases) -> String {
    let inputs = |n: Budget| format!("{} input{}", n.0, vocab::plural(u64::from(n.0)));
    match (ran, cases) {
        (Count::Cases(n), Cases::Exactly(a)) if n == a => {
            format!("passed {} (set with --budget; the test's own count was not used)", inputs(n))
        }
        (Count::Cases(n), Cases::Exactly(a)) => {
            format!("passed {} (--budget asked for {})", inputs(n), a.0)
        }
        (Count::Cases(n), Cases::AtLeast(_)) => format!("passed {}", inputs(n)),
        (Count::Unread, Cases::Exactly(a)) => format!(
            "passed (--budget asked for {} inputs; the test sets its own number and proob could not read it)",
            a.0
        ),
        (Count::Unread, Cases::AtLeast(_)) => {
            "passed; the test sets its own number of inputs and proob could not read it".to_string()
        }
        (Count::NoCases, _) => "passed, fixed examples only".to_string(),
    }
}

/// `replay` is the whole command ([`Outcome::replay`]), `passed` a passing check's own words ([`passed_text`]).
pub fn outcome_text(o: &OutcomeRecord, replay: Option<&str>, passed: Option<&str>) -> String {
    let fixed = replay.is_none();
    let replay = replay.map_or(String::new(), |r| format!("; replay with {r}"));
    match o {
        OutcomeRecord::NoCounterexample { .. } => {
            format!("{}{replay}", passed.unwrap_or("no counterexample"))
        }
        OutcomeRecord::Counterexample { witness } if fixed => format!("counterexample, fixed examples only: {witness}"),
        OutcomeRecord::Counterexample { witness } => format!("counterexample: {witness}{replay}"),
        OutcomeRecord::Scored { killed, survived, timeout, unviable, unsampled } => {
            scored_text(*killed, *survived, *timeout, *unviable, unsampled.unwrap_or(0))
        }
        OutcomeRecord::NoMutants => "no mutants: nothing in the scope could be mutated".to_string(),
        OutcomeRecord::Errored { reason } if not_tested(reason).is_some() => reason.clone(),
        OutcomeRecord::Errored { reason } => format!("errored: {reason}"),
        OutcomeRecord::Verified { rlimit: Some(rlimit), .. } => format!("verified (rlimit {rlimit})"),
        OutcomeRecord::Verified { checks: Some(checks), .. } => {
            format!("verified within the harness's bounds ({checks} checks)")
        }
        OutcomeRecord::Verified { .. } => "verified".to_string(),
        OutcomeRecord::ProofFailed { diagnostics } => format!("proof failed: {diagnostics}"),
        OutcomeRecord::NoViolation => "no violation".to_string(),
        OutcomeRecord::Violation { trace } => format!("violation: {trace}"),
    }
}

/// A score's line; a sampled one says it is a sample and of how many.
fn scored_text(killed: u32, survived: u32, timeout: u32, unviable: u32, unsampled: u32) -> String {
    let sampled = killed + survived + timeout + unviable;
    match unsampled {
        0 => format!(
            "scored: {killed} killed, {survived} survived, {timeout} timed out, {unviable} unviable (only the bound check ran)"
        ),
        n => format!(
            "scored: killed {killed} of {sampled} sampled ({} in scope); {survived} survived, {timeout} timed out, {unviable} unviable (only the bound check ran; {n} not run past max_mutants, so the counts and the kill floor are the sample's)",
            sampled.saturating_add(n)
        ),
    }
}

/// Names the checks this run left out, so a clean outcome is not read as the whole model's.
fn unchecked_text(names: &[String]) -> Option<String> {
    (!names.is_empty()).then(|| format!("not checked here: {}", names.join(", ")))
}

fn short(hash: &str) -> &str {
    hash.get(..12).unwrap_or(hash)
}

/// The outcome in words, with the checks this run left out.
pub fn detail(out: &Outcome) -> String {
    let r = &out.record;
    let left_out = unchecked_text(&out.unchecked).map_or(String::new(), |t| format!("; {t}"));
    format!("{}{left_out}", outcome_text(&r.outcome, out.replay.as_deref(), out.passed.as_deref()))
}

/// What the score says, for the reader of a score; for that of a passing
/// check only that there is none yet, and how to get one.
fn strength_text(out: &Outcome) -> String {
    let said = match (&out.record.outcome, &out.strength) {
        (OutcomeRecord::Scored { .. }, s) => s.as_ref(),
        (OutcomeRecord::NoMutants | OutcomeRecord::Errored { .. }, _) => None,
        (_, Some(s @ (Strength::NotScored | Strength::Errored { .. }))) => Some(s),
        _ => None,
    };
    said.map_or(String::new(), |s| format!("{}{}\n", s.label(), s.text(out.kind, &out.score_command)))
}

pub fn text(out: &Outcome) -> String {
    let r = &out.record;
    let (strength, mutants) = (strength_text(out), mutants::text(&out.mutants));
    let tools: Vec<String> = r.tool_versions.iter().map(|(k, v)| format!("{k} {v}")).collect();
    let recorded = out.recorded.as_ref().map_or(String::new(), |p| format!("recorded  {}\n", p.display()));
    let jobs = out.jobs.as_ref().map_or(String::new(), |j| format!("jobs      {j}\n"));
    let cases = out.cases.as_ref().map_or(String::new(), |c| format!("cases     {c}\n"));
    format!(
        "proob run {}: local run, unverified (not evidence; only an Action run on the default branch produces evidence)\n\
         property  {} ({})\n\
         check     {} (token at {})\n\
         outcome   {}\n\
         {strength}\
         {mutants}\
         {cases}\
         {jobs}\
         tools     {}\n\
         hashes    content {}… binding {}… scope {}… over {} file{}\n\
         {recorded}",
        r.kind.name(),
        out.property_path,
        out.title,
        out.check_ref,
        out.token,
        detail(out),
        if tools.is_empty() { "none recorded".to_string() } else { tools.join(", ") },
        short(&r.content_hash),
        short(&r.binding_hash),
        short(&r.scope_hash),
        out.scope_files,
        if out.scope_files == 1 { "" } else { "s" },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tla_outcome_names_the_checks_it_left_out() {
        let record = RunResultRecord {
            schema_version: 1,
            id: "p".to_string(),
            kind: EvidenceKind::Model,
            algo: Algo::Sha256,
            content_hash: String::new(),
            binding_hash: String::new(),
            scope_hash: String::new(),
            outcome: OutcomeRecord::NoViolation,
            replay: None,
            tool_versions: BTreeMap::new(),
            head_sha: None,
        };
        let out = |unchecked: &[&str]| Outcome {
            record: record.clone(),
            property_path: "p.md".to_string(),
            title: "t".to_string(),
            check_ref: "tla:Spec.tla#Safety".to_string(),
            token: "t".to_string(),
            scope_files: 1,
            recorded: None,
            replay: None,
            jobs: None,
            cases: None,
            passed: None,
            unchecked: unchecked.iter().map(|n| n.to_string()).collect(),
            mutants: Vec::new(),
            strength: None,
            kind: Kind::Model,
            score_command: String::new(),
        };
        assert!(text(&out(&["TypeOK", "Live"])).contains("outcome   no violation; not checked here: TypeOK, Live\n"));
        assert!(text(&out(&[])).contains("outcome   no violation\n"));
    }

    #[test]
    fn a_count_is_named_only_when_it_is_known() {
        let (cases, own) = (|n| Count::Cases(Budget(n)), Cases::AtLeast(Budget::DEFAULT));
        let asked = Cases::Exactly(Budget(40));
        assert_eq!(passed_text(cases(3000), own), "passed 3000 inputs");
        assert_eq!(
            passed_text(cases(40), asked),
            "passed 40 inputs (set with --budget; the test's own count was not used)"
        );
        assert_eq!(passed_text(cases(4), asked), "passed 4 inputs (--budget asked for 40)");
        for count in [own, asked] {
            let text = passed_text(Count::Unread, count);
            assert!(text.contains("could not read it") && !text.contains("passed 40"), "{text}");
            let text = passed_text(Count::NoCases, count);
            assert_eq!(text, "passed, fixed examples only");
        }
        let command = |cases| replay_command("proob --shadow", "X", &Replay { seed: "7".into(), cases });
        assert_eq!(command(Some(3000)), "proob --shadow run check X --seed 7 --budget 3000");
        assert_eq!(command(None), "proob --shadow run check X --seed 7");
    }

    #[test]
    fn a_test_without_generated_inputs_gets_no_seed() {
        let said = |outcome, passed: Option<&str>| {
            let (record, replay) = check_record(outcome);
            outcome_text(&record, replay.map(|r| replay_command("proob", "X", &r)).as_deref(), passed)
        };
        let failed = |count| {
            let witness = proob_adapters::Witness::Full("x_test.go:9: got 1".into());
            said(CheckOutcome::Counterexample { witness, count, replay: Seed(7) }, None)
        };
        assert_eq!(failed(Count::NoCases), "counterexample, fixed examples only: x_test.go:9: got 1");
        assert_eq!(failed(Count::Unread), "counterexample: x_test.go:9: got 1; replay with proob run check X --seed 7");
        let passes = CheckOutcome::NoCounterexample { ran: Count::NoCases, replay: Seed(7) };
        assert_eq!(said(passes, Some("passed, fixed examples only")), "passed, fixed examples only");
        let skipped = format!("{}; why", proob_facts::evidence::SKIPPED);
        assert_eq!(said(CheckOutcome::Errored { reason: skipped.clone() }, None), skipped);
        assert_eq!(said(CheckOutcome::Errored { reason: "no go".into() }, None), "errored: no go");
    }

    #[test]
    fn a_sampled_score_says_it_is_a_sample() {
        let sampled = OutcomeRecord::Scored { killed: 9, survived: 18, timeout: 2, unviable: 1, unsampled: Some(382) };
        assert!(
            outcome_text(&sampled, None, None)
                .starts_with("scored: killed 9 of 30 sampled (412 in scope); 18 survived"),
            "{}",
            outcome_text(&sampled, None, None)
        );
        let all = OutcomeRecord::Scored { killed: 3, survived: 1, timeout: 0, unviable: 0, unsampled: None };
        assert_eq!(
            outcome_text(&all, None, None),
            "scored: 3 killed, 1 survived, 0 timed out, 0 unviable (only the bound check ran)"
        );
    }
}
