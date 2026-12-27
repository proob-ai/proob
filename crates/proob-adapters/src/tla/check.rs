//! `check` for a TLA+ binding: TLC on a copy of the binding set's modules
//! with a cfg that checks only the bound name, classified by
//! `proob_facts::parsers::tlc`. The classifier decides, never the exit
//! code: a run is `NoViolation` only when TLC printed its completion line, no
//! error, no warning that it can have missed one, and exited 0.
use crate::argv::Command;
use crate::tla::tools::{Resolution, Tools, resolve};
use crate::tla::{CheckRef, TlaAdapter, cfg, discover::cfg_of, parse_check_ref};
use crate::{AdapterError, Binding, Check, CheckOutcome, ToolVersions, WITNESS_CAP, cap, exit_text};
use proob_facts::parsers::tlc::{Blind, Class, classify, trace, version};
use proob_spawn::{Output, SpawnError};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The wall-clock limit on one run.
pub const TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// The generated cfg, beside the spec: TLC finds a cfg only in the spec's directory.
pub const CFG_NAME: &str = "proob-check.cfg";
const REASON_CAP: usize = 600;

/// `java -XX:+UseParallelGC -Djava.io.tmpdir=<tmp> -cp <jar> tlc2.TLC -config <cfg> -workers 1 -fp 0 -seed 0 -metadir <dir> <spec>`.
/// TLC extracts the standard modules it parses (`Naturals.tla`, …) into
/// `java.io.tmpdir`; a shared one lets two runs read each other's half-written
/// copies, so each lab gives TLC its own.
pub fn plan(tools: &Tools, spec: &Path, cfg: &Path, metadir: &Path, tmp: &Path, timeout: Duration) -> Command {
    let dir = spec.parent().unwrap_or(Path::new("/"));
    Command::new(&tools.java, timeout)
        .arg("-XX:+UseParallelGC")
        .own_joined("-Djava.io.tmpdir=", tmp)
        .own("-cp", &tools.jar)
        .arg("tlc2.TLC")
        .own("-config", cfg)
        .arg("-workers")
        .arg("1")
        .arg("-fp")
        .arg("0")
        .arg("-seed")
        .arg("0")
        .own("-metadir", metadir)
        .own_path(spec)
        .cwd(dir)
}

pub fn run(adapter: &TlaAdapter, repo: &Path, binding: &Binding) -> Result<Check, AdapterError> {
    let r = parse_check_ref(&binding.check_ref)?;
    let tools = match resolve(adapter.tool_env()) {
        Resolution::Ready(tools) => tools,
        Resolution::Missing { reason, versions } => {
            return Ok(Check {
                outcome: CheckOutcome::Errored { reason },
                tool_versions: versions,
                unchecked: Vec::new(),
            });
        }
    };
    let lab = Lab::new(adapter, repo, binding, &r)?;
    let (outcome, versions) = match lab.run(adapter, &tools, TIMEOUT) {
        Ok(out) => (judge(&out, r.name.as_str()), versions_of(&tools, &out)),
        Err(e) => (stopped(&e), tools.versions.clone()),
    };
    Ok(Check { outcome, tool_versions: versions, unchecked: lab.unchecked })
}

/// The tools' versions with the TLC release the run printed.
pub fn versions_of(tools: &Tools, out: &Output) -> ToolVersions {
    let tlc = version(&String::from_utf8_lossy(&out.stdout)).map(|v| ("tlc".to_string(), v));
    tools.versions.iter().cloned().chain(tlc).collect()
}

/// The outcome of a run that never finished: always errored.
pub fn stopped(e: &SpawnError) -> CheckOutcome {
    let reason = match e {
        SpawnError::TimedOut { after, .. } => format!(
            "TLC timed out after {} minutes, the adapter's limit on one run; shrink the model's constants",
            after.as_secs() / 60
        ),
        SpawnError::OutOfMemory { limit_bytes, .. } => out_of_memory(*limit_bytes),
        e => format!("TLC did not run: {e}"),
    };
    CheckOutcome::Errored { reason }
}

/// Why a run proob stopped for memory has no verdict.
pub fn out_of_memory(limit_bytes: u64) -> String {
    format!(
        "TLC used more than {} MB and was stopped (out of memory); raise {} or shrink the model's constants",
        limit_bytes >> 20,
        proob_spawn::MEMORY_LIMIT_VAR
    )
}

/// The outcome of one finished run checking `name`.
pub fn judge(out: &Output, name: &str) -> CheckOutcome {
    let class = classify(&String::from_utf8_lossy(&out.stdout), &String::from_utf8_lossy(&out.stderr));
    outcome(class, out.code, name)
}

/// The outcome table, row by row.
pub fn outcome(class: Class, code: Option<i32>, name: &str) -> CheckOutcome {
    let errored = |reason: String| CheckOutcome::Errored { reason: cap(&reason, REASON_CAP) };
    // Each trace gets the room its cap leaves after the text before it, so the cap never cuts the trace.
    let violation = |what: String, states: Vec<String>| {
        let trace = trace(&states, WITNESS_CAP.saturating_sub(what.len() + 1));
        CheckOutcome::Violation { trace: cap(&format!("{what}\n{trace}"), WITNESS_CAP) }
    };
    match class {
        Class::NoError if code == Some(0) => CheckOutcome::NoViolation,
        Class::NoError => errored(format!("unrecognised TLC output: no error found but exit {}", exit_text(code))),
        Class::NoStates => errored(format!(
            "TLC explored 0 reachable states (0 distinct states found), so `{name}` held vacuously: `Init` or a CONSTRAINT admits no state; fix the spec or the cfg's constants"
        )),
        Class::MayMiss(why) => errored(format!(
            "TLC found no violation of `{name}`, but warned that it can miss one here, so this proves nothing: {}",
            remedy(why)
        )),
        Class::InvariantViolated { .. }
        | Class::PropertyViolated { .. }
        | Class::ConjunctViolated { .. }
        | Class::TemporalViolated { .. }
            if code == Some(0) =>
        {
            errored("unrecognised TLC output: a violation but exit code 0".to_string())
        }
        Class::InvariantViolated { invariant, trace } if invariant == name => {
            violation(format!("Invariant {name} is violated."), trace)
        }
        Class::InvariantViolated { invariant, .. } => {
            errored(format!("TLC reported invariant `{invariant}` violated, but only `{name}` was checked"))
        }
        Class::PropertyViolated { property, trace } if property == name => {
            violation(format!("Property {name} is violated."), trace)
        }
        Class::PropertyViolated { property, .. } => {
            errored(format!("TLC reported property `{property}` violated, but only `{name}` was checked"))
        }
        // No name to compare, as for a temporal property: the cfg lists only `name`.
        Class::ConjunctViolated { at, trace } => violation(format!("Property {name} is violated ({at})."), trace),
        Class::TemporalViolated { trace } => violation(format!("Temporal property {name} is violated."), trace),
        Class::Deadlock { trace: states } => {
            let why = format!(
                "deadlock reached: a reachable state has no next state, so TLC stopped before checking `{name}` everywhere; fix the spec, or add `CHECK_DEADLOCK FALSE` to the cfg if stopping is intended. "
            );
            errored(format!("{why}{}", trace(&states, REASON_CAP.saturating_sub(why.len())).replace('\n', " ")))
        }
        Class::ParseError { detail } => errored(format!("TLC could not parse the spec: {detail}")),
        Class::SemanticError { detail } => errored(format!("TLC rejected the spec (semantic error): {detail}")),
        Class::OutOfMemory => errored("TLC ran out of Java heap; shrink the model's constants".to_string()),
        Class::Unrecognised { .. } if code.is_none() => {
            errored("TLC was killed by a signal before it finished".to_string())
        }
        Class::Unrecognised { detail } => errored(format!("unrecognised TLC output: {detail}")),
    }
}

/// What hides the violation, and what to change.
fn remedy(why: Blind) -> &'static str {
    match why {
        Blind::Constraint => {
            "the cfg has a CONSTRAINT or ACTION_CONSTRAINT, which can cut off the steps a liveness property needs; remove it, and bound the model in the action's own condition or with smaller constants"
        }
        Blind::Symmetry => "the cfg has SYMMETRY, which TLC cannot combine with a liveness property; remove it",
        Blind::Subscript => {
            "the subscript of the spec's `[][Next]_vars` does not list every variable, or TLC cannot tell, so the spec may allow steps TLC never tried; write it as a tuple of all variables"
        }
    }
}

fn io(path: &Path, e: std::io::Error) -> AdapterError {
    AdapterError::Io { path: path.to_path_buf(), message: e.to_string() }
}

/// A temporary directory with copies of the binding set's modules and the
/// generated cfg, where TLC runs (and where `score` writes its mutants).
pub(crate) struct Lab {
    dir: tempfile::TempDir,
    /// The bound module's copy.
    pub(crate) spec: PathBuf,
    /// The cfg's other invariants and properties, which the generated cfg drops.
    pub(crate) unchecked: Vec<String>,
    runs: Cell<u32>,
}

impl Lab {
    pub(crate) fn new(adapter: &TlaAdapter, repo: &Path, binding: &Binding, r: &CheckRef) -> Result<Lab, AdapterError> {
        let modules = binding.files.iter().filter(|f| f.extension().is_some_and(|e| e == "tla"));
        let name = Path::new(r.module.as_str()).file_name().unwrap_or_default();
        let lab = Lab::with_modules(modules.map(|f| repo.join(f)), Path::new(name))?;
        let cfg_path = adapter.root_in(repo).join(cfg_of(Path::new(r.module.as_str())));
        let original = std::fs::read_to_string(&cfg_path).map_err(|e| io(&cfg_path, e))?;
        lab.write(CFG_NAME, &cfg::only(&original, r.name.as_str()))?;
        Ok(Lab { unchecked: cfg::dropped(&original, r.name.as_str()), ..lab })
    }

    /// A lab with copies of `modules` where `spec` is the module TLC runs; its cfg is still to be written.
    pub(crate) fn with_modules(modules: impl Iterator<Item = PathBuf>, spec: &Path) -> Result<Lab, AdapterError> {
        let dir = tempfile::tempdir().map_err(|e| AdapterError::Temp { message: e.to_string() })?;
        let model = dir.path().join("model");
        std::fs::create_dir(&model).map_err(|e| io(&model, e))?;
        for file in modules {
            let to = model.join(file.file_name().unwrap_or_default());
            std::fs::copy(&file, &to).map_err(|e| io(&file, e))?;
        }
        Ok(Lab { spec: model.join(spec), dir, unchecked: Vec::new(), runs: Cell::new(0) })
    }

    /// The directory's random name: a mark no file written before this run can contain.
    pub(crate) fn tag(&self) -> &str {
        self.dir.path().file_name().and_then(|n| n.to_str()).unwrap_or_default()
    }

    /// Writes one generated file beside the spec.
    pub(crate) fn write(&self, name: &str, text: &str) -> Result<(), AdapterError> {
        let path = self.spec.with_file_name(name);
        std::fs::write(&path, text).map_err(|e| io(&path, e))
    }

    /// Another lab with the same modules and cfg, for a run beside this one's.
    pub(crate) fn twin(&self) -> Result<Lab, AdapterError> {
        let model = self.spec.parent().unwrap_or(Path::new("/"));
        let entries = std::fs::read_dir(model).and_then(Iterator::collect::<Result<Vec<_>, _>>);
        let files = entries.map_err(|e| io(model, e))?.into_iter().map(|e| e.path()).filter(|p| p.is_file());
        Lab::with_modules(files, Path::new(self.spec.file_name().unwrap_or_default()))
    }

    /// One TLC run in the lab under the whole memory budget.
    pub(crate) fn run(&self, adapter: &TlaAdapter, tools: &Tools, timeout: Duration) -> Result<Output, SpawnError> {
        self.run_limited(adapter, tools, timeout, proob_spawn::memory_budget()).map(|(out, _)| out)
    }

    /// One TLC run under `limit` bytes of memory, with the peak read, and with
    /// a metadir of its own (TLC refuses to reuse one).
    pub(crate) fn run_limited(
        &self,
        adapter: &TlaAdapter,
        tools: &Tools,
        timeout: Duration,
        limit: Option<u64>,
    ) -> Result<(Output, Option<u64>), SpawnError> {
        let n = self.runs.get() + 1;
        self.runs.set(n);
        let metadir = self.dir.path().join(format!("meta-{n}"));
        // The lab's runs are sequential, so its root serves as each one's java.io.tmpdir.
        plan(tools, &self.spec, &self.spec.with_file_name(CFG_NAME), &metadir, self.dir.path(), timeout)
            .envs(adapter.tool_env())
            .run_limited(limit)
    }
}
