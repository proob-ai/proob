//! `proob run check <name>.trace.toml`: does a recorded run follow the spec?
//!
//! The recording becomes a TLA+ constant, and a generated harness lets TLC
//! take only steps that consume the next event through the operator the
//! mapping module gives its kind. The reading is inverted on purpose: the
//! harness claims the recording is never consumed whole, so TLC reporting
//! that violated means some path of the spec explains every event (it
//! follows), and TLC finding no error means none does. Each step consumes one
//! event, so the depth of that search is the longest prefix any path explained,
//! and the event after it is the first that does not fit. Every other outcome
//! is an error.
//!
//! Nothing the design, the cfg, the mapping or a recording writes may look like
//! that result. No file may contain a name proob generates (`proob_`) or stand
//! in for a standard module, "follows" needs a path that counts every event,
//! and nothing printed decides which event is named.
//!
//! The known-bad recording runs first through the same harness. If TLC
//! accepts it, the check cannot fail the way its author expected, and nothing
//! else is worth reporting.
use crate::argv::Checked;
use crate::tla::check::{CFG_NAME, Lab, TIMEOUT, judge, stopped, versions_of};
use crate::tla::scan::{blank, definitions, masked};
use crate::tla::tools::{Resolution, Tools, resolve};
use crate::tla::{TlaAdapter, cfg, discover::modules};
use crate::{
    AdapterError, CheckOutcome, ToolVersions, WITNESS_CAP, WitnessPolicy, cap, exit_text, read_source, slashed,
};
use proob_facts::journal::{self, Event};
use proob_facts::parsers::tlc::{Class, classify, depth, printed, variables};
use proob_facts::trace::{TraceFile, parse_trace};
use proob_spawn::Output;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const HARNESS: &str = "ProobHarness";
const TRACE: &str = "ProobTrace";
/// What the harness claims of a recording: that no path consumes all of it.
const UNFINISHED: &str = "proob_Unfinished";
const AT_PREFIX: &str = "proob_AtPrefix";
/// How TLC prints the number of the next event in a state.
const COUNTER: &str = "proob_l = ";
/// What every generated name starts with; no file of the user's may contain it.
const RESERVED: &str = "proob_";
/// The standard modules the trace module uses, or that those extend.
const STANDARD: [&str; 5] = ["Naturals", "Integers", "Sequences", "FiniteSets", "TLC"];
/// TLC's exit code for a broken invariant (`tests/fixtures/tla/*.exit`).
const VIOLATED: i32 = 12;

/// One run of a trace check that reached an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Traced {
    /// The recording the check must reject, repo-relative, and the event it was rejected at.
    pub known_bad: (PathBuf, usize),
    /// Mapped kinds the known-bad recording did not reach before it was rejected.
    pub unreached: Vec<String>,
    pub journals: Vec<Journal>,
    pub tool_versions: ToolVersions,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Journal {
    /// Relative to the journal directory.
    pub path: PathBuf,
    pub events: usize,
    /// `None`: some path of the spec explains every event.
    pub diverged: Option<Divergence>,
}

/// The first event no path of the spec explains.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Divergence {
    /// 1-based, as `Fit::like` is.
    pub event: usize,
    pub line: usize,
    pub order: i64,
    pub kind: String,
    /// `None` when the witness policy withholds what a recording holds.
    pub detail: Option<Detail>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detail {
    /// The event's line as recorded.
    pub recorded: String,
    /// `name = value` of each spec variable before the event, in the first
    /// state TLC reached, breadth-first; there can be others.
    pub state: Vec<String>,
    /// The kinds of which some recorded event would have fitted there;
    /// `None` when TLC could not evaluate that.
    pub fits: Option<Vec<Fit>>,
    /// Mapped kinds this recording never has, so `fits` cannot speak of them.
    pub untried: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fit {
    pub kind: String,
    /// The first event of that kind that fits.
    pub like: usize,
}

/// A trace check's file, read and placed: every path root-relative and past its grammar.
struct Plan {
    file: TraceFile,
    mapping: String,
    modules: BTreeSet<PathBuf>,
    cfg: String,
    init: String,
}

/// Checks the recordings in `journals` against `path` (repo-relative). `Err` is
/// an errored run: why nothing can be said, by name.
pub fn run(
    adapter: &TlaAdapter,
    repo: &Path,
    path: &Path,
    journals: Option<&Path>,
    witness: WitnessPolicy,
) -> Result<Traced, String> {
    let text = design(repo, path)?;
    let file = parse_trace(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let plan = place(adapter, repo, file).map_err(|e| format!("{}: {e}", path.display()))?;
    let bad_path = slashed(&path.with_file_name(checked("known_bad", &plan.file.known_bad)?.as_str()));
    let bad = known_bad(repo, &bad_path, &plan.file)?;
    let recordings = recordings(journals, &plan.file)?;
    let tools = match resolve(adapter.tool_env()) {
        Resolution::Ready(tools) => tools,
        Resolution::Missing { reason, .. } => return Err(reason),
    };
    let lab = Lab::with_modules(
        plan.modules.iter().map(|m| adapter.root_in(repo).join(m)),
        Path::new(&format!("{HARNESS}.tla")),
    )
    .map_err(|e| e.to_string())?;
    let bench = Bench { adapter, tools: &tools, lab: &lab, plan: &plan, witness };
    // Only the event is reported of the known-bad recording, so no second TLC run looks for more.
    let (rejected, tool_versions) = Bench { witness: WitnessPolicy::SeedOnly, ..bench }
        .check(&bad)
        .map_err(|e| format!("{}: {e}", bad_path.display()))?;
    let Some(rejected) = rejected else {
        return Err(format!(
            "the known-bad recording {} was accepted, so this check cannot tell a bad run from a good one and no result is given; make the operators in {} compare what the events recorded, or fix the recording if it is not bad",
            bad_path.display(),
            plan.file.mapping
        ));
    };
    let journals = recordings.into_iter().map(|(path, events)| {
        let (diverged, _) = bench.check(&events).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(Journal { path, events: events.len(), diverged })
    });
    Ok(Traced {
        known_bad: (bad_path, rejected.event),
        unreached: plan
            .file
            .events
            .mapped
            .keys()
            .filter(|k| bad[..rejected.event].iter().all(|e| e.kind != **k))
            .cloned()
            .collect(),
        journals: journals.collect::<Result<_, String>>()?,
        tool_versions,
    })
}

// ---------------------------------------------------------------------------
// Files
// ---------------------------------------------------------------------------

fn checked(field: &str, path: &str) -> Result<Checked, String> {
    Checked::path(Path::new(path)).map_err(|e| format!("`{field}` = {path:?}: {e}"))
}

fn read(at: &Path, name: &Path) -> Result<String, String> {
    std::fs::read_to_string(at).map_err(|e| format!("cannot read {}: {e}", name.display()))
}

/// A file the claim rests on, repo-relative: it must be the repository's own,
/// so that a change to it is seen. Nothing outside is opened.
fn design(repo: &Path, path: &Path) -> Result<String, String> {
    let at = repo.join(path);
    inside(&at, repo).map_err(|e| format!("{}: {e}", path.display()))?;
    read(&at, path)
}

/// Resolves what the file names, refusing what would check another claim than it says.
fn place(adapter: &TlaAdapter, repo: &Path, file: TraceFile) -> Result<Plan, String> {
    let root = adapter.root_in(repo);
    let spec = slashed(Path::new(checked("spec", &file.spec)?.as_str()));
    let mapping = slashed(Path::new(checked("mapping", &file.mapping)?.as_str()));
    for (field, module) in [("spec", &spec), ("mapping", &mapping)] {
        if module.extension().is_none_or(|e| e != "tla") || !root.join(module).is_file() {
            return Err(format!("`{field}` = {:?} is not a .tla file in {}", module.display(), root.display()));
        }
    }
    let own = |module: &Path| {
        let path = adapter.repo_relative(module);
        inside(&repo.join(&path), repo).map_err(|message| AdapterError::Io { path, message })
    };
    let modules = modules(&root, &mapping, own).map_err(|e| e.to_string())?;
    if !modules.contains(&spec) {
        return Err(format!(
            "{} does not extend {}, so it would check something else; put it beside the spec and name the spec's module in its EXTENDS",
            mapping.display(),
            spec.display()
        ));
    }
    let stem = |p: &Path| p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let taken = |m: &&PathBuf| [HARNESS, TRACE].iter().chain(&STANDARD).any(|t| stem(m).eq_ignore_ascii_case(t));
    if let Some(taken) = modules.iter().find(taken) {
        return Err(format!(
            "{} has the name of a module proob generates or TLA+ provides; rename it",
            taken.display()
        ));
    }
    let cfg_path = slashed(Path::new(checked("cfg", &file.cfg)?.as_str()));
    let original = design(repo, &adapter.repo_relative(&cfg_path))?;
    for path in modules.iter().chain([&cfg_path]) {
        // Anywhere in the text, comments included: what TLC reads as a comment is not for proob to judge.
        let path = adapter.repo_relative(path);
        if String::from_utf8_lossy(&std::fs::read(repo.join(&path)).map_err(|e| e.to_string())?).contains(RESERVED) {
            return Err(format!(
                "{} contains `{RESERVED}`, which starts the names proob generates; rename it",
                path.display()
            ));
        }
    }
    if let Some((kind, op)) =
        file.events.mapped.iter().find(|(_, op)| !journal::identifier(op) || op.starts_with(RESERVED))
    {
        return Err(format!("`events`: {kind:?} is mapped to {op:?}, which is not the name of a TLA+ operator"));
    }
    if !file.events.ignore.is_empty() && !defines(&root, &modules, "vars")? {
        return Err(format!(
            "`ignore` needs {} to define `vars`, the tuple of all its variables: an ignored event leaves them unchanged",
            spec.display()
        ));
    }
    let (cfg, init) = trace_cfg(&original).map_err(|e| format!("{}: {e}", file.cfg))?;
    Ok(Plan { mapping: stem(&mapping), modules, cfg, init, file })
}

fn defines(root: &Path, modules: &BTreeSet<PathBuf>, name: &str) -> Result<bool, String> {
    let texts = modules.iter().map(|m| read_source(&root.join(m)).map_err(|e| e.to_string()));
    let texts = texts.collect::<Result<Vec<_>, _>>()?;
    Ok(texts.iter().any(|t| definitions(&masked(t)).iter().any(|d| d.name == name && !d.params)))
}

/// The constants of the user's cfg, as written, and its initial predicate.
fn trace_cfg(original: &str) -> Result<(String, String), String> {
    let sections = cfg::sections(original);
    if let Some((bound, _)) = sections.iter().find(|(k, _)| k.contains("CONSTRAINT")) {
        return Err(format!(
            "has a {bound}: a real run may go past it, and would then read as not following the design; use a cfg without one"
        ));
    }
    // `a <- b` replaces `a` in every module, so `- <- b` would change what was recorded.
    let symbol = |before: &str| !before.trim_end().ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_');
    if sections
        .iter()
        .map(|(_, body)| blank(body, true))
        .any(|body| body.match_indices("<-").any(|(at, _)| symbol(&body[..at])))
    {
        return Err("replaces an operator that is a symbol, such as `+`; only names can be replaced for a trace".into());
    }
    let init = match cfg::names(original, &["INIT"]).as_slice() {
        [name] => name.clone(),
        [] if cfg::names(original, &["SPECIFICATION"]).is_empty() => "Init".to_string(),
        _ => return Err("names no single INIT: a trace check needs the initial predicate, not a SPECIFICATION".into()),
    };
    let constants =
        sections.iter().filter(|(k, _)| k.starts_with("CONSTANT")).map(|(k, body)| format!("{k}\n{body}\n"));
    Ok((constants.collect(), init))
}

/// The known-bad recording: a file of the repository, so that changing it is reviewed.
fn known_bad(repo: &Path, path: &Path, file: &TraceFile) -> Result<Vec<Event>, String> {
    let at = repo.join(path);
    if !at.is_file() {
        return Err(format!(
            "the known-bad recording {} does not exist: it is a recording this check must reject, kept beside the .trace.toml",
            path.display()
        ));
    }
    inside(&at, repo).map_err(|e| format!("`known_bad` = {}: {e}", path.display()))?;
    journal::read(&read(&at, path)?, file).map_err(|e| format!("{}: {e}", path.display()))
}

/// Refuses a file that a symbolic link takes out of `dir`.
fn inside(file: &Path, dir: &Path) -> Result<(), String> {
    let real = |p: &Path| p.canonicalize().map_err(|e| format!("cannot be read: {e}"));
    if real(file)?.starts_with(real(dir)?) {
        Ok(())
    } else {
        Err(format!("is a symbolic link that leaves {}", dir.display()))
    }
}

/// Every recording the globs match, in path order, read whole before TLC starts.
fn recordings(dir: Option<&Path>, file: &TraceFile) -> Result<Vec<(PathBuf, Vec<Event>)>, String> {
    let dir = dir.ok_or("no journal directory: pass --journals <dir> or set PROOB_JOURNALS")?;
    if !dir.is_dir() {
        return Err(format!("the journal directory {} does not exist or is not a directory", dir.display()));
    }
    let mut files = Vec::new();
    walk(dir, Path::new(""), &mut files)?;
    let mut matched = BTreeSet::new();
    for glob in &file.journals {
        let refuse = |e: String| format!("`journals`: {glob:?}: {e}");
        proob_facts::convert::glob(glob.as_bytes()).map_err(|e| refuse(e.to_string()))?;
        let compiled = globset::GlobBuilder::new(glob).literal_separator(true).build();
        let matcher = compiled.map_err(|e| refuse(e.to_string()))?.compile_matcher();
        let found: Vec<&PathBuf> = files.iter().filter(|f| matcher.is_match(f)).collect();
        if found.is_empty() {
            return Err(refuse(format!("matches no file in {}", dir.display())));
        }
        matched.extend(found);
    }
    let load = |path: &PathBuf| {
        inside(&dir.join(path), dir)?;
        journal::read(&read(&dir.join(path), path)?, file)
    };
    matched.into_iter().map(|p| Ok((p.clone(), load(p).map_err(|e| format!("{}: {e}", p.display()))?))).collect()
}

/// Every file below `dir`, relative to it. A linked directory is refused, never
/// skipped: a recording behind it would be missing without a word.
fn walk(dir: &Path, below: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let here = dir.join(below);
    let failed = |e: std::io::Error| format!("cannot read {}: {e}", here.display());
    for entry in std::fs::read_dir(&here).map_err(failed)? {
        let entry = entry.map_err(failed)?;
        let path = below.join(entry.file_name());
        let kind = entry.file_type().map_err(failed)?;
        if kind.is_dir() {
            walk(dir, &path, out)?;
        } else if kind.is_symlink() && dir.join(&path).is_dir() {
            return Err(format!(
                "{} is a symbolic link to a directory; put the recordings there",
                dir.join(path).display()
            ));
        } else {
            out.push(slashed(&path));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// TLC
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Bench<'a> {
    adapter: &'a TlaAdapter,
    tools: &'a Tools,
    lab: &'a Lab,
    plan: &'a Plan,
    witness: WitnessPolicy,
}

impl Bench<'_> {
    /// Where one recording leaves the spec, if it does.
    fn check(&self, events: &[Event]) -> Result<(Option<Divergence>, ToolVersions), String> {
        self.write(&format!("{TRACE}.tla"), &trace_module(events))?;
        self.write(&format!("{HARNESS}.tla"), &harness(self.plan, events.len(), "")?)?;
        self.write(CFG_NAME, &harness_cfg(self.plan, UNFINISHED))?;
        let out = self.lab.run(self.adapter, self.tools, TIMEOUT).map_err(|e| why(stopped(&e)))?;
        let versions = versions_of(self.tools, &out);
        if let CheckOutcome::NoViolation = judge(&out, UNFINISHED) {
            let depth = depth(&String::from_utf8_lossy(&out.stdout));
            let prefix = depth.and_then(|d| d.checked_sub(1)).ok_or("TLC stopped before it had tried every path")?;
            return Ok((Some(self.locate(events, prefix)?), versions));
        }
        path_to(&out, UNFINISHED, events.len()).map(|_| (None, versions))
    }

    /// The first event past `prefix`, the most any path consumed, with what the spec allowed there.
    fn locate(&self, events: &[Event], prefix: usize) -> Result<Divergence, String> {
        let event =
            events.get(prefix).ok_or("TLC consumed every event and still reported no end, so no result is given")?;
        let detail = match self.witness {
            WitnessPolicy::SeedOnly => None,
            // An operator tried on an event it was not written for can fail to
            // evaluate; the divergence stands, so ask again for the state alone.
            WitnessPolicy::Full => Some(match self.state(events, prefix, true) {
                Ok(detail) => detail,
                Err(_) => self.state(events, prefix, false)?,
            }),
        };
        Ok(Divergence { event: prefix + 1, line: event.line, order: event.order, kind: event.kind.clone(), detail })
    }

    fn state(&self, events: &[Event], prefix: usize, fits: bool) -> Result<Detail, String> {
        let recorded = |kind: &String| events.iter().any(|e| e.kind == *kind);
        let (tried, untried): (Vec<_>, Vec<_>) = self.plan.file.events.mapped.iter().partition(|(k, _)| recorded(k));
        let extra = at_prefix(prefix, self.lab.tag(), if fits { &tried } else { &[] })?;
        self.write(&format!("{HARNESS}.tla"), &harness(self.plan, events.len(), &extra)?)?;
        self.write(CFG_NAME, &harness_cfg(self.plan, AT_PREFIX))?;
        let out = self.lab.run(self.adapter, self.tools, TIMEOUT).map_err(|e| why(stopped(&e)))?;
        let last = path_to(&out, AT_PREFIX, prefix)?;
        let state = last.into_iter().filter(|v| !v.starts_with(COUNTER)).map(|v| cap(&v, WITNESS_CAP));
        let found = printed(&String::from_utf8_lossy(&out.stdout), self.lab.tag());
        let fits = if fits { Some(fitting(&found, &tried, events)?) } else { None };
        Ok(Detail {
            recorded: cap(&events[prefix].text, WITNESS_CAP),
            state: state.collect(),
            fits,
            untried: untried.into_iter().map(|(k, _)| k.clone()).collect(),
        })
    }

    fn write(&self, name: &str, text: &str) -> Result<(), String> {
        self.lab.write(name, text).map_err(|e| e.to_string())
    }
}

/// The variables of the state that broke `invariant` after `consumed` events. TLC
/// must have named that invariant, with its exit code for one, and its path must
/// count the events one by one: the count is in the states, where only proob's
/// own steps can change it.
fn path_to(out: &Output, invariant: &str, consumed: usize) -> Result<Vec<String>, String> {
    let class = classify(&String::from_utf8_lossy(&out.stdout), &String::from_utf8_lossy(&out.stderr));
    let states: Vec<Vec<String>> = match class {
        Class::InvariantViolated { invariant: broken, trace } if broken == invariant && out.code == Some(VIOLATED) => {
            trace.iter().map(|s| variables(s)).collect()
        }
        Class::InvariantViolated { .. } => {
            return Err(format!(
                "TLC reported a broken invariant but ended with {}, so no result is given",
                exit_text(out.code)
            ));
        }
        _ => return Err(why(judge(out, invariant))),
    };
    let counts = |(n, state): (usize, &Vec<String>)| state.contains(&format!("{COUNTER}{}", n + 1));
    match states.last() {
        Some(last) if states.len() == consumed + 1 && states.iter().enumerate().all(counts) => Ok(last.clone()),
        _ => Err(format!("TLC's path does not go through the {consumed} events one by one, so no result is given")),
    }
}

/// What `at_prefix` printed: one line per tried kind, in order, each naming no
/// event or one of that kind. Anything else is no answer.
fn fitting(printed: &[Vec<usize>], tried: &[(&String, &String)], events: &[Event]) -> Result<Vec<Fit>, String> {
    let line = |(n, (kind, _)): (usize, &(&String, &String))| match printed.get(n).map(Vec::as_slice) {
        Some([i, 0]) if *i == n => Ok(None),
        Some([i, like]) if *i == n && events.get(like - 1).is_some_and(|e| e.kind == **kind) => {
            Ok(Some(Fit { kind: kind.to_string(), like: *like }))
        }
        _ => Err("TLC did not say which events would fit".to_string()),
    };
    if printed.len() != tried.len() {
        return Err("TLC did not say which events would fit".to_string());
    }
    tried.iter().enumerate().map(line).filter_map(Result::transpose).collect()
}

/// The reason of an outcome that is no answer.
fn why(outcome: CheckOutcome) -> String {
    match outcome {
        CheckOutcome::Errored { reason } => reason,
        other => format!("unexpected TLC outcome: {other:?}"),
    }
}

// ---------------------------------------------------------------------------
// The generated modules. Every name in them starts with `proob_`, which no file
// of the user's may contain. The harness sees the user's definitions, `<` and `+`
// too if a spec defines those itself, so it uses only what TLA+ builds in; what
// needs a standard module is in the trace module, which sees none of the user's.
// ---------------------------------------------------------------------------

/// The events, the number that follows each event's own, and `PrintT`.
fn trace_module(events: &[Event]) -> String {
    let records: Vec<&str> = events.iter().map(|e| e.tla.as_str()).collect();
    let after: Vec<String> = (2..=events.len() + 1).map(|n| n.to_string()).collect();
    format!(
        "---- MODULE {TRACE} ----\nLOCAL INSTANCE Integers\nLOCAL INSTANCE TLC\nproob_Trace == <<\n{}\n>>\n\
         proob_After == <<{}>>\nproob_Say(proob_v) == PrintT(proob_v)\n====\n",
        records.join(",\n"),
        after.join(", ")
    )
}

/// `proob_l` is the number of the next event, one past the last when none is left.
fn harness(plan: &Plan, events: usize, extra: &str) -> Result<String, String> {
    let mapped = plan.file.events.mapped.iter().map(|(k, op)| (k, format!("{op}(proob_Trace[proob_l])")));
    let ignored = plan.file.events.ignore.iter().map(|k| (k, "UNCHANGED vars".to_string()));
    let steps =
        mapped.chain(ignored).map(|(k, step)| Ok(format!("  \\/ proob_Takes({}) /\\ {step}\n", journal::string(k)?)));
    let steps = steps.collect::<Result<String, String>>()?;
    Ok(format!(
        "---- MODULE {HARNESS} ----\n\
         EXTENDS {mapping}, {TRACE}\n\
         VARIABLE proob_l\n\
         proob_Init == {init} /\\ proob_l = 1\n\
         proob_Takes(proob_kind) ==\n\
         \x20 proob_l # {end} /\\ proob_Trace[proob_l].kind = proob_kind /\\ proob_l' = proob_After[proob_l]\n\
         proob_Next ==\n{steps}\
         {UNFINISHED} == proob_l # {end}\n\
         {extra}====\n",
        mapping = plan.mapping,
        init = plan.init,
        end = events + 1,
    ))
}

/// An invariant that fails in the first state that consumed `prefix` events,
/// after printing under `tag`, for each tried kind, a recorded event of it that
/// the spec allows there (TLC chooses the first; 0 for none). Each kind is tried
/// with its own events: an operator reads the fields of its kind, which another
/// kind's event lacks.
fn at_prefix(prefix: usize, tag: &str, tried: &[(&String, &String)]) -> Result<String, String> {
    let tries = tried.iter().enumerate().map(|(n, (kind, op))| {
        let kind = journal::string(kind)?;
        Ok(format!(
            "    /\\ LET proob_fit == {{proob_i \\in DOMAIN proob_Trace : proob_Trace[proob_i].kind = {kind} /\\ ENABLED {op}(proob_Trace[proob_i])}}\n\
             \x20      IN proob_Say(<<\"{tag}\", {n}, IF proob_fit = {{}} THEN 0 ELSE CHOOSE proob_i \\in proob_fit : TRUE>>)\n"
        ))
    });
    let tries = tries.collect::<Result<String, String>>()?;
    Ok(format!("{AT_PREFIX} ==\n  IF proob_l = {} THEN\n{tries}    /\\ FALSE\n  ELSE TRUE\n", prefix + 1))
}

fn harness_cfg(plan: &Plan, invariant: &str) -> String {
    format!("{}INIT proob_Init\nNEXT proob_Next\nINVARIANT {invariant}\nCHECK_DEADLOCK FALSE\n", plan.cfg)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// TLC's own words for a broken invariant, over two states.
    fn output(code: Option<i32>, counts: [usize; 2]) -> Output {
        let state = |n: usize, l: usize| format!("State {n}: <A>\n/\\ held = \"a\"\n/\\ proob_l = {l}\n\n");
        let error = format!("Error: Invariant {UNFINISHED} is violated.\nError: The behavior up to this point is:\n");
        let stdout = format!("{error}{}{}", state(1, counts[0]), state(2, counts[1]));
        Output { code, stdout: stdout.into_bytes(), stderr: Vec::new() }
    }

    #[test]
    fn a_path_counts_only_with_tlcs_exit_code_and_every_event_in_turn() {
        let to = |code, counts, consumed| path_to(&output(code, counts), UNFINISHED, consumed);
        assert_eq!(to(Some(VIOLATED), [1, 2], 1).expect("a path"), ["held = \"a\"", "proob_l = 2"]);
        for code in [None, Some(0), Some(1), Some(13)] {
            assert!(to(code, [1, 2], 1).expect_err("no result").contains("reported a broken invariant but ended with"));
        }
        for (counts, consumed) in [([1, 2], 2), ([1, 3], 2), ([0, 1], 1), ([1, 1], 1)] {
            assert!(to(Some(VIOLATED), counts, consumed).expect_err("no result").contains("one by one"));
        }
        assert!(path_to(&output(Some(VIOLATED), [1, 2]), AT_PREFIX, 1).is_err(), "another invariant");
    }
}
