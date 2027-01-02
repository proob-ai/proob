//! The command line: subcommands, exit codes (0 pass, 1 block, 2 usage or
//! internal error), and the glue from arguments to the pipeline and the
//! renderers. Every subcommand takes `--json`.
pub mod action;
pub mod adapters;
pub mod backend;
pub mod doctor;
pub mod error;
pub mod hash;
pub mod init;
pub mod json;
pub mod mutants;
pub mod new;
pub mod pipeline;
mod plan_with_code;
pub mod render;
pub mod report;
pub mod run;
pub mod run_all;
pub mod run_trace;
pub mod shadow;
pub mod strength;
pub mod uncovered;
pub mod validate;
pub mod vocab;
pub mod workspace;

use crate::cli::backend::{Backend, Bindings, with_backend};
use crate::cli::error::CliError;
use crate::cli::pipeline::{CheckInputs, Inputs, property_at};
use crate::cli::report::{Derived, Mode, Report, Row, RowVerdict};
use crate::cli::workspace::{ConfigSource, LoadedProperty, Workspace, parse_config_text};
use clap::{Args, Parser, Subcommand};
use proob_adapters::{Budget, Cases};
use proob_core::types::{Decl, PropertyId, ProposedWhy, Status};
use proob_effects::gather::{GlobSet, glob_set};
use proob_effects::git::{Git, Repo};
use proob_facts::config::Config;
use proob_facts::date::SECS_PER_DAY;
use proob_facts::evidence::EvidenceKind;
use proob_facts::paths::{CONFIG, PROOB_DIR, PROPERTIES_DIR};
use proob_facts::results::{RunResultRecord, parse_results};
use proob_facts::trace::SUFFIX;
use proob_facts::ulid;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::process::ExitCode;

/// Team-approved, machine-checked, continuously guarded properties.
#[derive(Parser)]
#[command(name = "proob", version = env!("PROOB_LONG_VERSION"), about, long_about = None)]
pub struct Cli {
    #[command(flatten)]
    common: Common,
    #[command(subcommand)]
    command: Command,
}

#[derive(Args, Clone, Debug)]
pub struct Common {
    /// The repository root (default: the current directory).
    #[arg(long, global = true)]
    pub repo: Option<PathBuf>,
    /// Print JSON instead of text.
    #[arg(long, global = true)]
    pub json: bool,
    /// The default branch on GitHub (default: origin/HEAD, else main or master).
    #[arg(long, global = true)]
    pub default_branch: Option<String>,
    /// Run against this repository's shadow (`proob shadow open`) instead of the repository.
    #[arg(long, global = true)]
    pub shadow: bool,
}

#[derive(Subcommand)]
enum Command {
    /// Check proob's files: schemas, binding tokens, an untracked cache, no secrets.
    Validate,
    /// Write an empty rule file with a fresh id under proob/properties/, to fill in by hand.
    New,
    /// Print a property's content, binding, and scope hashes for the current tree.
    Hash {
        /// The property's ULID.
        id: String,
    },
    /// Derive the status of every property from GitHub's records and the tree.
    Status {
        /// The default-branch revision to derive against (default: origin/<branch>).
        #[arg(long)]
        base: Option<String>,
        /// Print exactly one line (the session hook's message).
        #[arg(long, conflicts_with = "json")]
        summary: bool,
    },
    /// Status plus the gate policy over the properties this change affects (their scope or check files changed).
    Check {
        /// The base revision (the default branch as the PR will merge into it).
        #[arg(long)]
        base: String,
        /// The head revision; the working tree must be checked out at it.
        #[arg(long)]
        head: String,
        /// `results.jsonl` from the execute job: this PR's own run.
        #[arg(long)]
        results: Option<PathBuf>,
        /// The pull request number, for the "if merged now" rows.
        #[arg(long)]
        pr: Option<u64>,
    },
    /// Run a property's bound check or its strength score through its adapter (local, unverified).
    Run {
        #[arg(value_enum)]
        what: run::What,
        /// The property's ULID (or `--all`), or a `.trace.toml` file: do the recorded runs in --journals follow its TLA+ spec?
        id: Option<String>,
        /// The directory of the recorded runs a `.trace.toml` file checks (default: PROOB_JOURNALS).
        #[arg(long, value_name = "DIR", conflicts_with_all = ["all", "budget", "seed", "record"])]
        journals: Option<PathBuf>,
        /// Check every property, one after the other; exit 0 only when each one's check ran and passed.
        #[arg(long, conflicts_with_all = ["id", "seed"])]
        all: bool,
        /// With --all: only the properties of this kind (repeatable); proofs can take minutes.
        #[arg(long, value_enum, requires = "all")]
        kind: Vec<run_all::KindArg>,
        /// Cases for the property-based test (check only), whatever the test sets; default: the test's own count, and at least 256.
        #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
        budget: Option<u32>,
        /// RNG seed to replay (check only; default: fresh).
        #[arg(long)]
        seed: Option<u64>,
        /// Append the record to proob/.cache/results/results.jsonl.
        #[arg(long)]
        record: bool,
    },
    /// Write proob/config.toml, the two workflows, and the plugin recommendation.
    Init {
        /// Also set up Kani: its adapter, a pinned and cached install in both workflows, and the build probe.
        #[arg(long)]
        kani: bool,
        /// Also set up the TLA+ adapter (TLC); TLC itself is not installed.
        #[arg(long)]
        tla: bool,
        /// Also set up a project below the repository root, as rust:<dir>, python:<dir> or go:<dir> (repeatable).
        #[arg(long, value_name = "LANGUAGE:DIR")]
        project: Vec<String>,
    },
    /// Whether this machine has the tools each configured adapter runs, and the room to run them; installs nothing.
    Doctor,
    /// Try proob in a private copy of this repository; nothing in the repository changes until you adopt.
    Shadow {
        #[command(subcommand)]
        cmd: shadow::ShadowCmd,
    },
    /// Claude Code hooks (JSON on stdin, JSON on stdout, never non-zero).
    Hook {
        #[command(subcommand)]
        event: HookEvent,
    },
    /// The GitHub Action's jobs: reads the Actions environment, nothing else.
    Action {
        /// `check` for the pull-request gate, `evidence` for the default-branch run.
        #[arg(long, value_enum)]
        mode: action::Mode,
        /// `execute` runs the adapters and holds no token; `judge` derives verdicts and runs no repository code.
        #[arg(long, value_enum)]
        job: action::Job,
    },
}

#[derive(Subcommand)]
enum HookEvent {
    /// The one-line status at session start.
    SessionStart,
    /// Deny a schema-invalid Write or Edit under proob/ (fail-fast feedback, never the boundary).
    PreToolUse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    Pass,
    Block,
    Usage,
}

impl Exit {
    pub fn code(self) -> u8 {
        match self {
            Exit::Pass => 0,
            Exit::Block => 1,
            Exit::Usage => 2,
        }
    }
}

pub fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Command::Hook { event: HookEvent::SessionStart } => {
            return crate::hook::session_start::run(&mut std::io::stdin().lock(), cli.common.repo.as_deref());
        }
        Command::Hook { event: HookEvent::PreToolUse } => {
            return crate::hook::pre_tool_use::run(&mut std::io::stdin().lock());
        }
        _ => {}
    }
    match dispatch(&cli.common, cli.command) {
        Ok(exit) => ExitCode::from(exit.code()),
        Err(e) => {
            report_error(&e, cli.common.json);
            ExitCode::from(Exit::Usage.code())
        }
    }
}

#[derive(Serialize)]
struct ErrorJ<'a> {
    error: String,
    exit: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    problems: Option<&'a [validate::Problem]>,
}

fn report_error(e: &CliError, json: bool) {
    if json {
        let body = ErrorJ { error: e.to_string(), exit: Exit::Usage.code(), problems: None };
        println!("{}", serde_json::to_string(&body).unwrap_or_default());
    }
    match e {
        CliError::Shadow(_) => eprintln!("{e}"),
        _ => eprintln!("proob: {e}"),
    }
}

fn dispatch(common: &Common, command: Command) -> Result<Exit, CliError> {
    let proob = &called_as(common);
    let common = &shadow::redirect(common)?;
    match command {
        Command::Validate => cmd_validate(common),
        Command::New => cmd_new(common),
        Command::Hash { id } => cmd_hash(common, &id),
        Command::Status { base, summary } => cmd_status(common, base.as_deref(), summary),
        Command::Check { base, head, results, pr } => cmd_check(common, &base, &head, results.as_deref(), pr),
        Command::Run { what, id: Some(file), journals, budget, seed, record, .. } if file.ends_with(SUFFIX) => {
            if what == run::What::Score || budget.is_some() || seed.is_some() || record {
                return Err(CliError::Usage(format!(
                    "{file}: a trace check takes only `run check` and --journals: it has no score, budget, seed or record yet"
                )));
            }
            let ws = Workspace::open(common.repo.as_deref())?;
            say_tree(&ws)?;
            run_trace::run(&ws, &ws.load_config()?.candidate(), &file, journals, common.json)
        }
        Command::Run { journals: Some(_), .. } => {
            Err(CliError::Usage(format!("--journals goes with a `{SUFFIX}` file, not with a property")))
        }
        Command::Run { what, id, journals: None, all, kind, budget, seed, record } => {
            if id.is_none() && !all {
                return Err(CliError::Usage("name a property's id, or pass --all for every property".into()));
            }
            let cases = budget.map_or(Cases::AtLeast(Budget::DEFAULT), |n| Cases::Exactly(Budget(n)));
            cmd_run(common, what, id.as_deref(), &kind, run::Options { proob, cases, seed, record, json: common.json })
        }
        Command::Init { kani, tla, project } => {
            cmd_init(common, init::Options { kani: kani.then_some(init::KaniSetup::default()), tla }, &project)
        }
        Command::Doctor => cmd_doctor(common),
        Command::Shadow { cmd } => shadow::run(common, cmd),
        Command::Hook { .. } => Ok(Exit::Pass),
        Command::Action { mode, job } => action::run(common, mode, job),
    }
}

// ---------------------------------------------------------------------------
// Shared pieces
// ---------------------------------------------------------------------------

/// `proob` with the flags that say which repository it reads, as the user gave
/// them, so that a printed command works from the same directory.
fn called_as(common: &Common) -> String {
    let repo = common.repo.as_ref().map(|dir| format!(" --repo {}", shell_word(&dir.display().to_string())));
    format!("proob{}{}", repo.unwrap_or_default(), if common.shadow { " --shadow" } else { "" })
}

/// `text` as one word of a POSIX shell.
fn shell_word(text: &str) -> String {
    let plain = |c: char| c.is_alphanumeric() || "/._-+:,@%=".contains(c);
    if !text.is_empty() && text.chars().all(plain) {
        text.to_string()
    } else {
        format!("'{}'", text.replace('\'', r"'\''"))
    }
}

/// The default branch's name: the flag, `origin/HEAD`, else `main` or
/// `master` when one exists.
fn default_branch(repo: &dyn Repo, flag: Option<&str>) -> Result<String, CliError> {
    if let Some(name) = flag {
        return Ok(name.to_string());
    }
    if let Some(name) = repo.default_branch().map_err(CliError::failed)? {
        return Ok(name);
    }
    ["main", "master"]
        .into_iter()
        .find(|b| repo.head(&format!("origin/{b}")).is_ok() || repo.head(b).is_ok())
        .map(str::to_string)
        .ok_or_else(|| {
            CliError::Usage(
                "cannot determine the default branch (no origin/HEAD, main, or master); pass --default-branch".into(),
            )
        })
}

/// The revision the default branch is read at: `origin/<branch>` when the
/// remote-tracking ref exists, else the local branch.
fn default_ref(repo: &dyn Repo, branch: &str, base: Option<&str>) -> String {
    match base {
        Some(b) => b.to_string(),
        None => {
            let remote = format!("origin/{branch}");
            if repo.head(&remote).is_ok() { remote } else { branch.to_string() }
        }
    }
}

struct Loaded {
    ws: Workspace,
    properties: Vec<LoadedProperty>,
    config: ConfigSource,
}

fn load(common: &Common) -> Result<Loaded, CliError> {
    let ws = Workspace::open(common.repo.as_deref())?;
    ws.require_proob_dir()?;
    let properties = ws.load_properties()?;
    let config = ws.load_config()?;
    Ok(Loaded { ws, properties, config })
}

fn ttl_secs(c: &Config) -> u64 {
    u64::from(c.freshness_days) * SECS_PER_DAY
}

/// `tree` is what the workspace holds when that is no commit of the user's.
fn print_report(report: &Report, json: bool, summary: bool, tree: Option<&str>) -> Exit {
    let exit = if report.blocks() { Exit::Block } else { Exit::Pass };
    if json {
        let body = json::report_json(report, with_tree(render::summary_line(report), tree), exit.code());
        println!("{}", serde_json::to_string_pretty(&body).unwrap_or_default());
    } else if summary {
        println!("{}", with_tree(render::summary_line(report), tree));
    } else {
        if let Some(t) = tree {
            println!("This shadow holds {t}: no status here is for a commit of yours.\n");
        }
        print!("{}", render::markdown(report));
    }
    exit
}

fn with_tree(line: String, tree: Option<&str>) -> String {
    match tree {
        Some(t) => format!("{line} · {t}"),
        None => line,
    }
}

/// The status report of a workspace, as the hook and `status` compute it,
/// with the working tree's uncovered paths against the default branch.
fn status_report(loaded: &Loaded, common: &Common, base: Option<&str>) -> Result<Report, CliError> {
    let candidate = loaded.config.candidate();
    let bindings = adapters::bindings(&loaded.ws, &candidate)?;
    with_backend(&loaded.ws, candidate.call_budget, ttl_secs(&candidate), bindings.as_ref(), |backend| {
        let branch = default_branch(backend.repo, common.default_branch.as_deref())?;
        let default_ref = default_ref(backend.repo, &branch, base);
        let inputs = Inputs {
            ws: &loaded.ws,
            backend,
            properties: &loaded.properties,
            default_branch: &branch,
            default_ref: &default_ref,
            candidate: &candidate,
            candidate_missing: matches!(loaded.config, ConfigSource::Missing),
        };
        let report = pipeline::run(&inputs, None)?;
        // Informational only: a shallow clone or an unrelated history leaves it out, never fails status.
        let uncovered = worktree_uncovered(loaded, backend.bindings, &candidate, &default_ref).ok();
        Ok(Report { uncovered, ..report })
    })?
}

/// The working tree's uncovered paths against its merge base with the default branch.
fn worktree_uncovered(
    loaded: &Loaded,
    bindings: Option<&backend::Bindings>,
    config: &Config,
    default_ref: &str,
) -> Result<Vec<String>, CliError> {
    let changed =
        proob_effects::git::Git::open(&loaded.ws.root).worktree_changed_paths(default_ref).map_err(CliError::failed)?;
    uncovered::for_tree(&loaded.ws.root, changed, &loaded.properties, bindings, config)
}

/// The one-line summary for a workspace (the session hook).
pub fn summary_for(ws: &Workspace, common: &Common) -> Result<String, CliError> {
    let loaded = Loaded { properties: ws.load_properties()?, config: ws.load_config()?, ws: ws.clone() };
    let report = status_report(&loaded, common, None)?;
    // A shadow's line stays as it is: its proposals are never committed anywhere.
    Ok(if shadow::is_shadow(&ws.root) {
        with_tree(render::summary_line(&report), shadow::uncommitted_tree(&ws.root)?.as_deref())
    } else {
        render::hook_line(&report)
    })
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

#[derive(Serialize)]
struct ValidateJ<'a> {
    ok: bool,
    problems: &'a [validate::Problem],
    #[serde(skip_serializing_if = "<[_]>::is_empty")]
    without_check: &'a [validate::Unchecked],
}

fn cmd_validate(common: &Common) -> Result<Exit, CliError> {
    let ws = Workspace::open(common.repo.as_deref())?;
    ws.require_proob_dir()?;
    let repo = proob_effects::git::Git::open(&ws.root);
    let validate::Findings { problems, unchecked } = validate::run(&ws, &repo)?;
    let ok = problems.is_empty();
    if common.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&ValidateJ { ok, problems: &problems, without_check: &unchecked })
                .unwrap_or_default()
        );
    } else if ok {
        let (to_run, errored) = validate::to_run(&ws);
        // On the first line too: `validate | head -1` hides the hint below.
        let stale = match to_run {
            0 => String::new(),
            n => format!("; {n} check{} without a current recorded run", vocab::plural(n as u64)),
        };
        println!(
            "proob validate: ok ({} property file{}{stale})",
            ws.property_paths()?.len(),
            vocab::plural(ws.property_paths()?.len() as u64)
        );
        if !unchecked.is_empty() {
            println!(
                "without a check: {}. Write the label in a comment on the line directly above the test, proof or model that checks it, then run it with `{} run check <id> --record`:",
                unchecked.len(),
                called_as(common)
            );
            unchecked.iter().for_each(|u| println!("  proob:{}  {}", u.id, u.title));
        }
        if to_run > 0 {
            let retry = match errored {
                0 => String::new(),
                1 => ", of which 1 errored and needs a retry".to_string(),
                n => format!(", of which {n} errored and need a retry"),
            };
            println!(
                "labelled, but no recorded run here of the check as it is now: {to_run}{retry}. A label alone checks nothing; run and record with:\n  {} run check --all --record",
                called_as(common)
            );
        }
    } else {
        for p in &problems {
            println!("{p}");
        }
        println!("proob validate: {} problem{}", problems.len(), vocab::plural(problems.len() as u64));
    }
    Ok(if ok { Exit::Pass } else { Exit::Block })
}

fn cmd_new(common: &Common) -> Result<Exit, CliError> {
    let made = new::run(&Workspace::open(common.repo.as_deref())?)?;
    if common.json {
        println!("{}", serde_json::to_string_pretty(&made).unwrap_or_default());
    } else {
        print!("{}", new::text(&made));
    }
    Ok(Exit::Pass)
}

fn cmd_doctor(common: &Common) -> Result<Exit, CliError> {
    let ws = Workspace::open(common.repo.as_deref())?;
    let report = doctor::run(&ws, &ws.load_config()?.candidate())?;
    if common.json {
        println!("{}", serde_json::to_string_pretty(&report).unwrap_or_default());
    } else {
        print!("{}", doctor::text(&report));
    }
    Ok(if report.ok { Exit::Pass } else { Exit::Block })
}

fn cmd_hash(common: &Common, id: &str) -> Result<Exit, CliError> {
    let loaded = load(common)?;
    let candidate = loaded.config.candidate();
    let property = hash::find(&loaded.properties, id)?;
    let bindings = adapters::bindings(&loaded.ws, &candidate)?;
    let hashes = with_backend(&loaded.ws, 0, 0, bindings.as_ref(), |backend: &Backend<'_>| {
        hash::hashes(&loaded.ws, backend, property, candidate.waiver_max_days)
    })??;
    if common.json {
        println!("{}", serde_json::to_string_pretty(&hashes).unwrap_or_default());
    } else {
        print!("{}", hash::text(&hashes));
    }
    Ok(Exit::Pass)
}

fn cmd_status(common: &Common, base: Option<&str>, summary: bool) -> Result<Exit, CliError> {
    let loaded = load(common)?;
    let report = status_report(&loaded, common, base)?;
    print_report(&report, common.json, summary, shadow::uncommitted_tree(&loaded.ws.root)?.as_deref());
    Ok(Exit::Pass)
}

/// Check results by property id, the last check line per id winning. Scores
/// are left out: a score measures test strength, not whether the check passed,
/// so it must neither overwrite a check result nor stand in for a missing one.
pub(crate) fn check_results_by_id<I>(records: I, label: &str) -> Result<BTreeMap<PropertyId, RunResultRecord>, CliError>
where
    I: IntoIterator<Item = (Option<usize>, RunResultRecord)>,
{
    let mut by_id = BTreeMap::new();
    for (line, record) in records {
        let id = ulid::decode(&record.id).map_err(|e| match line {
            Some(n) => CliError::invalid(label, format!("line {n}: id: {e}")),
            None => CliError::invalid(label, format!("id: {e}")),
        })?;
        if record.kind == EvidenceKind::Score {
            continue;
        }
        by_id.insert(id, record);
    }
    Ok(by_id)
}

/// `results.jsonl` by property id; a malformed line names its number. A result
/// that names another commit than `head` is left out, as the Action does: a
/// shadow's result on uncommitted changes names a commit only the shadow has.
fn load_results(path: &std::path::Path, head: &str) -> Result<BTreeMap<PropertyId, RunResultRecord>, CliError> {
    let label = path.display().to_string();
    let text = std::fs::read_to_string(path).map_err(|e| CliError::failed(format!("cannot read {label}: {e}")))?;
    let mut own = Vec::new();
    for (line, parsed) in parse_results(&text) {
        let record = parsed.map_err(|e| CliError::invalid(&label, format!("line {line}: {e}")))?;
        if record.head_sha.as_deref().is_some_and(|sha| sha != head) {
            ulid::decode(&record.id).map_err(|e| CliError::invalid(&label, format!("line {line}: id: {e}")))?;
            eprintln!("proob: {label}: line {line}: the result for {} names another commit and was ignored", record.id);
            continue;
        }
        own.push((Some(line), record));
    }
    check_results_by_id(own, &label)
}

/// The base ref's `proob/config.toml`, the candidate that governs a check;
/// `None` is bootstrap. A symbolic link there holds no config, so the defaults
/// govern the change that replaces it.
fn base_config(git: &Git, base: &str) -> Result<Option<Config>, CliError> {
    if git.is_link(base, CONFIG).map_err(CliError::failed)? {
        return Ok(Some(Config::defaults()));
    }
    git.file_at(base, CONFIG)
        .map_err(CliError::failed)?
        .map(|bytes| parse_config_text(&String::from_utf8_lossy(&bytes), &format!("{base}:{CONFIG}")))
        .transpose()
}

fn cmd_check(
    common: &Common,
    base: &str,
    head: &str,
    results: Option<&std::path::Path>,
    pr: Option<u64>,
) -> Result<Exit, CliError> {
    let loaded = load(common)?;
    let at = Git::open(&loaded.ws.root).head("HEAD").map_err(CliError::failed)?;
    let results = results.map(|path| load_results(path, &proob_facts::hex::encode_oid(&at))).transpose()?;
    let report = check_report(common, &loaded, base, head, results.as_ref(), pr)?;
    Ok(print_report(&report, common.json, false, shadow::uncommitted_tree(&loaded.ws.root)?.as_deref()))
}

/// The `check` report: the base ref's config governs, the head's adapters
/// find the bindings, and bootstrap applies when the base has no config. The
/// Action's judge job computes exactly this.
fn check_report(
    common: &Common,
    loaded: &Loaded,
    base: &str,
    head: &str,
    results: Option<&BTreeMap<PropertyId, RunResultRecord>>,
    pr: Option<u64>,
) -> Result<Report, CliError> {
    let head_config = loaded.config.candidate();
    let git = Git::open(&loaded.ws.root);
    require_checked_out(&git, head)?;
    let base_config = base_config(&git, base)?;
    // The base config governs everything about the check, its call budget included.
    let governing = base_config.clone().unwrap_or_else(Config::defaults);
    // Bindings are a fact about the tree, which is at the head: the head's adapters find them.
    let bindings = adapters::bindings(&loaded.ws, &head_config)?;
    with_backend(&loaded.ws, governing.call_budget, ttl_secs(&governing), bindings.as_ref(), |backend| {
        let branch = default_branch(backend.repo, common.default_branch.as_deref())?;
        let default_ref = default_ref(backend.repo, &branch, None);
        let inputs = Inputs {
            ws: &loaded.ws,
            backend,
            properties: &loaded.properties,
            default_branch: &branch,
            default_ref: &default_ref,
            candidate: &governing,
            candidate_missing: false,
        };
        let report = match base_config {
            None => bootstrap(loaded, &inputs, base, head)?,
            Some(_) => {
                let chk =
                    CheckInputs { base, head, results, pr, head_allow_self_signed: head_config.allow_self_signed };
                pipeline::run(&inputs, Some(&chk))?
            }
        };
        // The head's config names the languages and the ignore list: like the
        // bindings, they are facts about the tree, and the list decides nothing.
        let changed = git.changed_paths(base, head).map_err(CliError::failed)?;
        let (deleted, unbound, plan_with_code, base_notes) = match report.mode {
            Mode::Check { .. } => {
                let fork = git.merge_base(base, head).map_err(CliError::failed)?;
                let (unbound, notes) = unbound_properties(&git, base, &fork, &changed, loaded, backend)?;
                let emptied = emptied_scopes(&git, &fork, &changed, &loaded.properties, &report.rows)?;
                let unbound: BTreeSet<String> = unbound.into_iter().chain(emptied).collect();
                let deleted = deleted_declarations(&git, base, &fork, &changed, &loaded.properties)?;
                let together = plan_with_code::find(&git, &fork, &changed, loaded, &report.rows)?;
                (deleted, unbound.into_iter().collect(), together.0, notes.into_iter().chain(together.1).collect())
            }
            Mode::Status | Mode::Bootstrap { .. } => (Vec::new(), Vec::new(), Vec::new(), Vec::new()),
        };
        let uncovered =
            uncovered::for_tree(&loaded.ws.root, changed, &loaded.properties, backend.bindings, &head_config)?;
        let notes = report
            .notes
            .iter()
            .cloned()
            .chain(skipped_note(&report.rows, backend.bindings))
            .chain(base_notes)
            .chain(base_link_notes(&git, base)?)
            .collect();
        Ok(Report { uncovered: Some(uncovered), deleted, unbound, plan_with_code, notes, ..report })
    })?
}

/// Names the approved properties with a check that this change does not
/// affect, so the gate did not run them. Information only. One whose approval
/// could not be read is on the base, so it is named too.
fn skipped_note(rows: &[Row], bindings: Option<&Bindings>) -> Option<String> {
    let approved = |v: &RowVerdict| match v {
        RowVerdict::Derived(Derived { status, .. }) => match status {
            Status::ScopeEmpty { decl } | Status::Scoped { decl, .. } => !matches!(decl, Decl::Proposed(_)),
        },
        RowVerdict::Proposal => false,
        RowVerdict::Unverified(_) => true,
    };
    let bound = |id: &str| ulid::decode(id).is_ok_and(|id| bindings.is_some_and(|b| b.by_id.contains_key(&id)));
    let titles: Vec<String> = rows
        .iter()
        .filter(|r| r.affected == Some(false) && approved(&r.verdict) && bound(&r.id))
        .map(|r| format!("\"{}\"", r.title))
        .collect();
    (!titles.is_empty()).then(|| {
        format!(
            "{} propert{} not re-checked, because this change touches none of {} files: {}. The run after the merge runs every check.",
            titles.len(),
            if titles.len() == 1 { "y" } else { "ies" },
            if titles.len() == 1 { "its" } else { "their" },
            uncovered::listing(&titles)
        )
    })
}

/// What `base` declares that the head (the loaded tree) does not: the config,
/// and each property file (a changed path of the loader's shape,
/// `proob/properties/<name>.toml`) that is gone, or has another `id` than at
/// `fork`, where this change left the base: the id is what ties a check to it.
fn deleted_declarations(
    repo: &dyn Repo,
    base: &str,
    fork: &str,
    changed: &[String],
    head: &[LoadedProperty],
) -> Result<Vec<String>, CliError> {
    let shape = |p: &str| {
        p.strip_prefix(PROPERTIES_DIR)
            .and_then(|r| r.strip_prefix('/'))
            .is_some_and(|n| n.ends_with(".toml") && !n.starts_with('.') && !n.contains('/'))
    };
    let mut deleted = Vec::new();
    for p in changed.iter().filter(|p| shape(p) || *p == CONFIG) {
        let gone = match repo.file_at(base, p).map_err(CliError::failed)? {
            None => false,
            Some(_) if p == CONFIG => repo.read_file(p).map_err(CliError::failed)?.is_none(),
            // An approval belongs to the file, so the old id in a new file
            // would be a property nobody approved: same file, same id.
            Some(_) => match head.iter().find(|h| h.path == *p) {
                None => true,
                Some(h) => property_at(repo, fork, p)?.is_some_and(|before| before.id != h.file.id),
            },
        };
        if gone {
            deleted.push(p.clone());
        }
    }
    Ok(deleted)
}

/// The property files whose scope this change emptied, so that their check has
/// nothing to run for. Two rules, since neither sees every case:
///
/// - The change affects the property, and its scope finds no file to read. An
///   approved one reads `Broken` and needs no help here. One that awaits
///   re-approval, whoever edited it, reads `Re-approve`, which only warns.
/// - The change edited the file, and the scope matched a file where the change
///   left the base (`fork`) and matches none now. That needs no code change,
///   so the property need not be affected.
fn emptied_scopes(
    git: &Git,
    fork: &str,
    changed: &[String],
    properties: &[LoadedProperty],
    rows: &[Row],
) -> Result<Vec<String>, CliError> {
    let awaits = |v: &RowVerdict| {
        matches!(v, RowVerdict::Derived(Derived { status: Status::ScopeEmpty { decl: Decl::Proposed(why) }, .. })
            if *why != ProposedWhy::NeverReviewed)
    };
    let matches = |scope: &GlobSet, files: &[String]| files.iter().any(|f| scope.is_match(f));
    let globs = |scope: &[String]| glob_set(&scope.iter().map(|g| g.as_bytes().to_vec()).collect::<Vec<_>>());
    let files = git.ls_files().map_err(CliError::failed)?;
    let mut emptied: Vec<String> =
        rows.iter().filter(|r| r.affected == Some(true) && awaits(&r.verdict)).map(|r| r.path.clone()).collect();
    for p in properties.iter().filter(|p| changed.contains(&p.path)) {
        if matches(&globs(&p.file.scope).map_err(CliError::failed)?, &files) {
            continue;
        }
        let before = property_at(git, fork, &p.path)?.and_then(|before| globs(&before.scope).ok());
        if let Some(before) = before
            && matches(&before, &git.files_at(fork).map_err(CliError::failed)?)
        {
            emptied.push(p.path.clone());
        }
    }
    Ok(emptied)
}

/// What a commit says about a property's check.
enum Seen {
    Bound,
    /// The scan could not see everything, and these files hold the label.
    Labelled(Vec<String>),
    Absent,
}

/// The checks of `rev` under its own config; `None` when it has none.
fn scan_at(git: &Git, rev: &str) -> Result<Option<adapters::Scan>, CliError> {
    if git.is_link(rev, CONFIG).map_err(CliError::failed)? {
        let why = format!("{CONFIG} is a symbolic link there");
        return Ok(Some(adapters::Scan { bound: Err(why), left_out: Vec::new() }));
    }
    base_config(git, rev)?.map(|config| adapters::bound_at(git, rev, &config)).transpose()
}

fn seen(git: &Git, rev: &str, scan: &adapters::Scan, id: PropertyId) -> Result<Seen, CliError> {
    match &scan.bound {
        Ok(bound) if bound.contains_key(&id) => return Ok(Seen::Bound),
        Ok(_) if scan.left_out.is_empty() => return Ok(Seen::Absent),
        _ => {}
    }
    let files = git.files_with(rev, &format!("proob:{}", ulid::encode(id))).map_err(CliError::failed)?;
    Ok(if files.is_empty() { Seen::Absent } else { Seen::Labelled(files) })
}

/// The property files whose property had a check where this change left the
/// base branch (`fork`) and still has it there (`base`), but has none on the
/// head, whatever took it away: the token, its file, or the adapter. A check
/// that moved is still bound.
///
/// Where the scan of the fork could not see everything, the label in the
/// commit's text stands for the check. It may never have been one. A scan that
/// failed counts it anyway, since the next change finds the base repaired. A
/// link that leads out may stay for good, so there the label counts only when
/// the change touches it or such a link; otherwise a note names it.
fn unbound_properties(
    git: &Git,
    base: &str,
    fork: &str,
    changed: &[String],
    loaded: &Loaded,
    backend: &Backend<'_>,
) -> Result<(Vec<String>, Vec<String>), CliError> {
    if backend::fixture_has_bindings() {
        return Ok((Vec::new(), Vec::new()));
    }
    let bound = |p: &LoadedProperty| backend.bindings.is_some_and(|b| b.by_id.contains_key(&p.id));
    let mut lost = Vec::new();
    for p in loaded.properties.iter().filter(|p| !bound(p)) {
        if git.file_at(fork, &p.path).map_err(CliError::failed)?.is_some() {
            lost.push(p);
        }
    }
    if lost.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let Some(scan) = scan_at(git, fork)? else { return Ok((Vec::new(), Vec::new())) };
    // On GitHub's merge commit the two are one; a local branch may be behind.
    let moved = git.head(base).map_err(CliError::failed)? != git.head(fork).map_err(CliError::failed)?;
    let mut now = None;
    let mut removed = Vec::new();
    let mut notes = Vec::new();
    if let Err(e) = &scan.bound {
        notes.push(format!("the base could not be scanned for checks, so only a check's label can show that this change removes it: {e}"));
    }
    for p in lost {
        let before = seen(git, fork, &scan, p.id)?;
        if matches!(before, Seen::Absent) {
            continue;
        }
        if moved && now.is_none() {
            now = scan_at(git, base)?;
        }
        if let Some(now) = &now
            && matches!(seen(git, base, now, p.id)?, Seen::Absent)
        {
            continue;
        }
        let Seen::Labelled(files) = before else {
            removed.push(p.path.clone());
            continue;
        };
        let counts = scan.bound.is_err() || files.iter().chain(&scan.left_out).any(|f| changed.contains(f));
        notes.push(label_note(p, &files, &scan, counts));
        if counts {
            removed.push(p.path.clone());
        }
    }
    Ok((removed, notes))
}

/// Why a label on the base does, or does not, count as a removed check.
fn label_note(p: &LoadedProperty, files: &[String], scan: &adapters::Scan, counts: bool) -> String {
    let (why, way_out) = match &scan.bound {
        Err(_) => ("the base could not be scanned".to_string(), ""),
        Ok(_) => (
            format!("the base has links that lead out of the repository ({})", uncovered::listing(&scan.left_out)),
            ", or leave the files with the label and those links as they are",
        ),
    };
    let label = format!(
        "\"{}\" has no check, and the base has its label `proob:{}` in {}. Because {why}, ",
        p.file.title,
        p.file.id,
        uncovered::listing(files)
    );
    if counts {
        format!(
            "{label}that counts as a check this change removes. Put the label on the check that replaces it. \
             If it never was a check, bind one to the rule{way_out}; failing that, merge past the gate."
        )
    } else {
        format!(
            "{label}proob cannot tell whether that was a check. This change touches neither, so it is not counted as removed."
        )
    }
}

/// Links on the base in place of proob's own files, and what they keep the
/// gate from seeing. The head can no longer have them.
fn base_link_notes(git: &Git, base: &str) -> Result<Vec<String>, CliError> {
    let unseen = "a rule that this change deletes cannot be named; compare the rules yourself";
    let links = [(PROOB_DIR, unseen), (PROPERTIES_DIR, unseen), (CONFIG, "the built-in defaults govern this change")];
    let mut notes = Vec::new();
    for (path, effect) in links {
        if git.is_link(base, path).map_err(CliError::failed)? {
            notes.push(format!("{path} is a symbolic link on the base, so {effect}"));
        }
    }
    Ok(notes)
}

/// The working tree is what `check` judges, so it must be at `--head`.
fn require_checked_out(repo: &dyn Repo, head: &str) -> Result<(), CliError> {
    let at = repo.head("HEAD").map_err(CliError::failed)?;
    let wanted = repo.head(head).map_err(|e| CliError::Usage(format!("cannot resolve --head {head}: {e}")))?;
    if at == wanted {
        Ok(())
    } else {
        Err(CliError::Usage(format!(
            "the working tree is at {} but --head {head} is {}; check out {head} first (check judges the tree)",
            &proob_facts::hex::encode_oid(&at)[..12],
            &proob_facts::hex::encode_oid(&wanted)[..12]
        )))
    }
}

/// The base ref has no config: validate the head and render every property
/// as proposed. Invalid files are an error (exit 2): a bootstrap PR must be
/// well-formed before the gate it introduces can mean anything.
fn bootstrap(loaded: &Loaded, inputs: &Inputs<'_>, base: &str, head: &str) -> Result<Report, CliError> {
    let problems = validate::run(&loaded.ws, inputs.backend.repo)?.problems;
    if let Some(first) = problems.first() {
        let rest = problems.len() - 1;
        return Err(CliError::Usage(format!(
            "bootstrap: the head's proob files are not valid: {first}{}",
            if rest > 0 { format!(" (and {rest} more; run `proob validate`)") } else { String::new() }
        )));
    }
    Ok(pipeline::bootstrap(inputs, base, head))
}

/// Says so when a run is on a shadow of uncommitted changes.
fn say_tree(ws: &Workspace) -> Result<(), CliError> {
    if let Some(tree) = shadow::uncommitted_tree(&ws.root)? {
        eprintln!("shadow: this runs on {tree}; the result is for no commit of yours");
    }
    Ok(())
}

/// `id` is `None` for `--all`, which `kinds` narrows.
fn cmd_run(
    common: &Common,
    what: run::What,
    id: Option<&str>,
    kinds: &[run_all::KindArg],
    opts: run::Options<'_>,
) -> Result<Exit, CliError> {
    let ws = Workspace::open(common.repo.as_deref())?;
    ws.require_proob_dir()?;
    // In a shadow every run is recorded: `proob shadow report` reads them.
    let opts = run::Options { record: opts.record || shadow::is_shadow(&ws.root), ..opts };
    say_tree(&ws)?;
    let config = || Ok::<_, CliError>(ws.load_config()?.candidate());
    match (id, what) {
        (Some(id), _) => run::run(&ws, &config()?, what, id, opts),
        (None, run::What::Check) => {
            let properties = ws.load_properties()?;
            run_all::run(&ws, &config()?, &properties, kinds, opts)
        }
        (None, run::What::Score) => Err(CliError::Usage(
            "`run score` takes one property's id: a score runs the check once per mutant, which takes too long for all of them"
                .into(),
        )),
    }
}

fn cmd_init(common: &Common, opts: init::Options, projects: &[String]) -> Result<Exit, CliError> {
    let ws = Workspace::open(common.repo.as_deref())?;
    let named = projects.iter().map(|spec| init::Project::named(&ws.root, spec)).collect::<Result<Vec<_>, _>>()?;
    let repo = proob_effects::git::Git::open(&ws.root);
    let branch = default_branch(&repo, common.default_branch.as_deref()).unwrap_or_else(|_| "main".to_string());
    let outcome = init::run(&ws, &branch, opts, &named)?;
    if common.json {
        println!("{}", serde_json::to_string_pretty(&outcome).unwrap_or_default());
    } else {
        print!("{}", init::text(&outcome));
    }
    Ok(Exit::Pass)
}
