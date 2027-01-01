//! `proob run check --all`: every property's check, one after the other, for
//! a git hook or a CI job without GitHub's gate.
//!
//! Each check is `run::perform`, as for one id and in the Action's execute
//! job. A failure never stops the ones after it. Exit 0 says that every
//! property asked for has a check that ran and passed: 1 when one failed, else
//! 2 when one errored, tried nothing or has no check (a deleted test takes its label along,
//! and here nothing else would notice), or when there was nothing to run.
use crate::cli::Exit;
use crate::cli::adapters::{Discovered, discover};
use crate::cli::error::CliError;
use crate::cli::run::{self, Options, Outcome, What};
use crate::cli::shadow::is_shadow;
use crate::cli::strength::Strength;
use crate::cli::validate::file_problems;
use crate::cli::workspace::{LoadedProperty, Workspace};
use proob_core::types::Kind;
use proob_facts::config::Config;
use proob_facts::convert;
use proob_facts::evidence::{OutcomeRecord, not_tested};
use proob_facts::results::RunResultRecord;
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum KindArg {
    Test,
    Proof,
    Model,
}

impl KindArg {
    fn is(self, k: Kind) -> bool {
        matches!((self, k), (KindArg::Test, Kind::Test) | (KindArg::Proof, Kind::Proof) | (KindArg::Model, Kind::Model))
    }
}

/// What `--all` found for one property.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Verdict {
    Passed,
    Failed,
    /// The check ran and tried nothing: a skipped test, or one that generated no inputs.
    NotTested,
    Errored,
    NoCheck,
}

impl Verdict {
    const ALL: [Verdict; 5] =
        [Verdict::Passed, Verdict::Failed, Verdict::NotTested, Verdict::Errored, Verdict::NoCheck];

    /// How the list names it, and how the last line counts it.
    fn words(self) -> (&'static str, &'static str) {
        match self {
            Verdict::Passed => ("passed", "passed"),
            Verdict::Failed => ("FAILED", "failed"),
            Verdict::NotTested => ("not tested", "not tested"),
            Verdict::Errored => ("errored", "errored"),
            Verdict::NoCheck => ("no check", "without a check"),
        }
    }

    fn exit(self) -> Exit {
        match self {
            Verdict::Passed => Exit::Pass,
            Verdict::Failed => Exit::Block,
            Verdict::NotTested | Verdict::Errored | Verdict::NoCheck => Exit::Usage,
        }
    }
}

#[derive(Serialize)]
struct Rule {
    id: String,
    title: String,
    path: String,
    result: Verdict,
    /// The outcome in words, or why there is none.
    detail: String,
    /// What `run check <id> --json` prints; absent when nothing ran.
    #[serde(skip_serializing_if = "Option::is_none")]
    record: Option<RunResultRecord>,
    /// What its latest score says, for the closing hint (`Outcome::strength`).
    #[serde(skip)]
    strength: Option<Strength>,
}

#[derive(Serialize)]
struct ReportJ<'a> {
    schema_version: u32,
    headline: String,
    rules: &'a [Rule],
    exit: u8,
}

pub fn run(
    ws: &Workspace,
    config: &Config,
    properties: &[LoadedProperty],
    kinds: &[KindArg],
    opts: Options<'_>,
) -> Result<Exit, CliError> {
    // One label proob cannot read hides which checks exist, so nothing runs: a
    // rule could be missing from "all". Only `run` of one named rule goes on (`run::readable`).
    let discovered = discover(ws, config).map_err(|e| CliError::failed(format!("no check ran: {e}")))?;
    let chosen: Vec<&LoadedProperty> = properties.iter().filter(|p| is_chosen(p, discovered.as_ref(), kinds)).collect();
    if chosen.is_empty() {
        let which = if properties.is_empty() { "there is no property" } else { "no property of that kind is" };
        return Err(CliError::Usage(format!("no check ran: {which} under proob/properties/")));
    }
    let rules: Vec<Rule> = chosen
        .into_iter()
        .map(|p| {
            let rule = check(ws, config, discovered.as_ref(), p, opts);
            if !opts.json {
                print!("{}", entry(&rule));
            }
            rule
        })
        .collect();
    let exit = exit_of(&rules);
    if opts.json {
        let body = ReportJ { schema_version: 1, headline: headline(&rules), rules: &rules, exit: exit.code() };
        println!("{}", serde_json::to_string_pretty(&body).unwrap_or_default());
    } else {
        println!("{}", headline(&rules));
        print!("{}", hints(&rules, |id| run::score_command(opts.proob, id, is_shadow(&ws.root))));
    }
    Ok(exit)
}

/// By the kind the property names and the kind of its check, so that one whose
/// two kinds differ is reported under both. One that names none and has no
/// check is a test, as in the gate.
fn is_chosen(p: &LoadedProperty, d: Option<&Discovered>, kinds: &[KindArg]) -> bool {
    let declared = p.file.kind.map(convert::kind);
    let bound = d.and_then(|d| d.binding(p.id)).map(|(_, b)| b.kind);
    let named = declared.or(bound).unwrap_or(Kind::Test);
    kinds.is_empty() || kinds.iter().any(|k| k.is(named) || bound.is_some_and(|b| k.is(b)))
}

fn check(ws: &Workspace, config: &Config, d: Option<&Discovered>, p: &LoadedProperty, opts: Options<'_>) -> Rule {
    let rule = |result, detail, record| Rule {
        id: p.file.id.clone(),
        title: p.file.title.clone(),
        path: p.path.clone(),
        result,
        detail,
        record,
        strength: None,
    };
    let problems = file_problems(&p.file, ws.now, config.waiver_max_days);
    if !problems.is_empty() {
        return rule(Verdict::Errored, format!("{}: {}", p.path, problems.join("; ")), None);
    }
    let Some(d) = d else { return rule(Verdict::NoCheck, run::no_adapter(config, p).to_string(), None) };
    if d.binding(p.id).is_none() {
        return rule(Verdict::NoCheck, run::unbound(p, d).to_string(), None);
    }
    match run::perform(ws, config, d, p, What::Check, opts) {
        // A pass needs no replay command.
        Ok(out) => {
            let detail = out.passed.clone().unwrap_or_else(|| run::detail(&out));
            Rule { strength: out.strength.clone(), ..rule(verdict(&out), detail, Some(out.record)) }
        }
        Err(e) => rule(Verdict::Errored, e.to_string(), None),
    }
}

fn verdict(out: &Outcome) -> Verdict {
    if let OutcomeRecord::Errored { reason } = &out.record.outcome
        && not_tested(reason).is_some()
    {
        return Verdict::NotTested;
    }
    match run::exit_of(&out.record.outcome) {
        Exit::Pass => Verdict::Passed,
        Exit::Block => Verdict::Failed,
        Exit::Usage => Verdict::Errored,
    }
}

/// A failure outranks what could not be judged; only an all-passed run passes.
fn exit_of(rules: &[Rule]) -> Exit {
    let any = |exit| rules.iter().any(|r| r.result.exit() == exit);
    if any(Exit::Block) {
        Exit::Block
    } else if any(Exit::Usage) || rules.is_empty() {
        Exit::Usage
    } else {
        Exit::Pass
    }
}

fn entry(r: &Rule) -> String {
    let title = if r.title.trim().is_empty() { "(no title)" } else { &r.title };
    let detail: String = r.detail.lines().map(|l| format!("           {l}\n")).collect();
    format!("{:<10} {title} ({})\n{detail}", r.result.words().0, r.id)
}

/// A line for the passing checks nobody has scored, and one for those whose score could not run.
fn hints(rules: &[Rule], command: impl Fn(&str) -> String) -> String {
    let line = |wanted: fn(&Strength) -> bool, one: &str, many: &str| {
        let ids: Vec<&str> =
            rules.iter().filter(|r| r.strength.as_ref().is_some_and(wanted)).map(|r| r.id.as_str()).collect();
        match ids[..] {
            [] => String::new(),
            [id] => format!("hint: 1 passing check {one}: {}\n", command(id)),
            _ => format!("hint: {} passing checks {many}: {}\n", ids.len(), command("<id>")),
        }
    };
    line(
        |s| *s == Strength::NotScored,
        "is not scored yet; to see whether it can fail",
        "are not scored yet; to see whether one can fail",
    ) + &line(
        |s| matches!(s, Strength::Errored { .. }),
        "has a score that could not run; retry",
        "have a score that could not run; retry",
    )
}

fn headline(rules: &[Rule]) -> String {
    let counts: Vec<String> = Verdict::ALL
        .into_iter()
        .map(|v| (rules.iter().filter(|r| r.result == v).count(), v))
        .filter(|(n, _)| *n > 0)
        .map(|(n, v)| format!("{n} {}", v.words().1))
        .collect();
    format!("proob run check --all: {} (local run, unverified)", counts.join(", "))
}
