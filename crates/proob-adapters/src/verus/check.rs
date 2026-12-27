//! `check` for a Verus binding: the whole crate through `cargo verus verify`
//! under `--no-cheating` with the fixed `--rlimit`, then, when it verifies,
//! the log of that run (`--log vir`), which must hold a function at the
//! label's place: the crate verified, so an item it holds is proved. The
//! verdict comes from `--output-json` on stdout and the diagnostics from
//! stderr (`proob_facts::parsers::verus`). `score` verifies the item alone
//! (`plan_item`).
//!
//! # The build directory
//!
//! Every run builds under `<target>/proob-verus` (`<target>` is the tree's
//! own, `target::target_base`): the adapter's own, so nothing another cargo
//! invocation cached can be replayed as a verdict. Cargo replays a cached
//! build's diagnostics but never the verifier's stdout, and it fingerprints
//! none of the arguments forwarded to Verus, so an unchanged crate would
//! yield no JSON at all and a `focus` run with other arguments would be
//! replayed as this one's result. `plan_clean` therefore removes the one
//! package's artifacts before every run (`verify` builds under `debug`,
//! `focus` under `verus-partial`); the dependencies, `vstd` among them, stay
//! built, so the cost is the crate's own rebuild. Cargo also keys the crate's
//! artifacts without the tree's path and calls a tree of identical content
//! fresh, so a second proob run (a copy of the same tree, a parallel test)
//! that built between a clean and its run would make cargo replay a build
//! whose stdout, the verdict, it never replays; `lock` holds the build
//! directory for each clean-and-run pair (cargo's own lock serialises single
//! invocations, not pairs). `lock` also writes cargo's `CACHEDIR.TAG` into
//! the directory it creates: cargo refuses to clean a build directory
//! without one, and a refused clean is exactly the silent replay above.
use crate::argv::{Checked, Command};
use crate::label::Label;
use crate::rust::scan::fn_after;
use crate::target::{BUILD_DIR_VAR, build_in, target_base};
use crate::verus::scan::rewriter;
use crate::verus::tools::{Resolution, Toolchain, resolve};
use crate::verus::{CheckRef, VerusAdapter, parse_check_ref};
use crate::{AdapterError, Binding, Check, CheckOutcome, ProofMeasure, ToolVersions, WITNESS_CAP, cap, exit_text};
use proob_facts::parsers::verus::{Function, Results, diagnostics, functions, parse_output, summarise};
use proob_spawn::Output;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A cold build of `vstd` under Verus, then the crate.
pub const CRATE_TIMEOUT: Duration = Duration::from_secs(60 * 60);
/// Cleaning one package.
const CLEAN_TIMEOUT: Duration = Duration::from_secs(30 * 60);
pub const TARGET_SUBDIR: &str = "proob-verus";
pub const PARTIAL_SUBDIR: &str = "verus-partial";
pub const LOCK_FILE: &str = ".proob-adapter.lock";
/// What `--log vir` writes in `--log-dir`.
const VIR_LOG: &str = "crate.vir";
const NOT_FOUND_MARK: &str = "specified by --verify-function";

/// `<target>/proob-verus`, absolute.
pub fn target_dir(root: &Path, tool_env: &[(OsString, OsString)]) -> Result<PathBuf, AdapterError> {
    Ok(target_base(root, tool_env)?.join(TARGET_SUBDIR))
}

/// The verus arguments every run forwards after `--`; `log` is where
/// `VIR_LOG` goes.
fn verus_args(command: Command, rlimit: u32, log: &Path) -> Command {
    command
        .separator()
        .arg("--no-cheating")
        .tail_opt("--rlimit", &Checked::number(u64::from(rlimit)))
        .arg("--output-json")
        .arg("--log")
        .arg("vir")
        .own("--log-dir", log)
}

/// The whole crate: `cargo-verus verus verify --locked -p <pkg>
/// --fwd-verus-args-to roots --target-dir <X> -- --no-cheating --rlimit N --output-json --log vir --log-dir <log>`.
pub fn plan_crate(tc: &Toolchain, root: &Path, target: &Path, r: &CheckRef, rlimit: u32, log: &Path) -> Command {
    let command = Command::new(tc.cargo_verus(), CRATE_TIMEOUT)
        .arg("verus")
        .arg("verify")
        .arg("--locked")
        .opt("-p", &r.package)
        .arg("--fwd-verus-args-to")
        .arg("roots")
        .cwd(root);
    verus_args(build_in(command, target), rlimit, log)
}

/// The bound item: `cargo-verus verus focus --locked -p <pkg> --target-dir <X>
/// -- --no-cheating --rlimit N --output-json --log vir --log-dir <log> (--verify-only-module M |
/// --verify-root) --verify-function F`.
pub fn plan_item(
    tc: &Toolchain,
    root: &Path,
    target: &Path,
    r: &CheckRef,
    rlimit: u32,
    log: &Path,
    timeout: Duration,
) -> Command {
    let command = Command::new(tc.cargo_verus(), timeout)
        .arg("verus")
        .arg("focus")
        .arg("--locked")
        .opt("-p", &r.package)
        .own("--target-dir", target)
        .env(BUILD_DIR_VAR, partial_dir(target))
        .cwd(root);
    let command = verus_args(command, rlimit, log);
    let command = match &r.module {
        Some(module) => command.tail_opt("--verify-only-module", module),
        None => command.arg("--verify-root"),
    };
    command.tail_opt("--verify-function", &r.function)
}

/// Where `focus` builds: `<X>/verus-partial`.
pub fn partial_dir(target: &Path) -> PathBuf {
    target.join(PARTIAL_SUBDIR)
}

/// `cargo clean --locked -p <pkg> --target-dir <dir>`: the package's
/// artifacts in one build directory, so the next run there really runs.
pub fn plan_clean(cargo: &Path, root: &Path, dir: &Path, r: &CheckRef) -> Command {
    let command = Command::new(cargo, CLEAN_TIMEOUT).arg("clean").arg("--locked").opt("-p", &r.package).cwd(root);
    build_in(command, dir)
}

/// The cache directory tag cargo writes into a build directory it creates,
/// and refuses to `clean` without (it aborts rather than delete a directory
/// it did not make). The lock file below is created before cargo's first
/// build there, so the tag is written here too; its signature is the one
/// cargo checks (https://bford.info/cachedir/).
pub const CACHEDIR_TAG: &str = "CACHEDIR.TAG";
const CACHEDIR_TAG_TEXT: &str = "Signature: 8a477f597d28d172789f06886806bc55\n# This file is a cache directory tag created by proob's adapters.\n# For information about cache directory tags see https://bford.info/cachedir/\n";

/// An exclusive lock on the build directory, held while a clean and the run
/// that follows it happen; released when dropped. Creating the directory
/// also tags it, or every later clean would be refused and an unchanged
/// crate replayed from cache with no verdict.
pub fn lock(target: &Path) -> Result<std::fs::File, AdapterError> {
    let io = |path: &Path, e: std::io::Error| AdapterError::Io { path: path.to_path_buf(), message: e.to_string() };
    std::fs::create_dir_all(target).map_err(|e| io(target, e))?;
    let tag = target.join(CACHEDIR_TAG);
    if !tag.is_file() {
        std::fs::write(&tag, CACHEDIR_TAG_TEXT).map_err(|e| io(&tag, e))?;
    }
    let path = target.join(LOCK_FILE);
    let file =
        std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path).map_err(|e| io(&path, e))?;
    file.lock().map_err(|e| io(&path, e))?;
    Ok(file)
}

/// Runs the clean when `cargo` is on the path; a clean that finds nothing
/// to remove (nothing built yet) is not a failed check.
pub fn clean(root: &Path, dir: &Path, r: &CheckRef, env: &[(OsString, OsString)]) {
    if let Some(cargo) = crate::rust::tools::find_on_path("cargo", env) {
        let _ = plan_clean(&cargo, root, dir, r).envs(env).run();
    }
}

/// What one verifier run says, read from its JSON and its stderr.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Judged {
    Verified,
    /// The SMT ran and rejected a proof. The text is the diagnostics.
    Rejected(String),
    /// rustc rejected the crate before any proof was judged. The text is
    /// the diagnostics. Not a failed proof: a check is `Errored`, a mutant
    /// unviable.
    Aborted(String),
    /// Verification never reached the SMT: a construct `--no-cheating`
    /// forbids, or a mode or type error in ghost code. For a check this is
    /// the crate's failure; for a mutant it means the mutant is unviable.
    VirError(String),
    /// `--verify-function` named an item the verifier has no function for.
    ItemNotFound,
    /// No JSON object: rustc failed, or the run did not finish. The text is
    /// the exit and the diagnostics or the last output.
    NoReport(String),
}

pub fn judge(out: &Output) -> Judged {
    let stderr = String::from_utf8_lossy(&out.stderr);
    let diags = diagnostics_text(&stderr);
    match parse_output(&String::from_utf8_lossy(&out.stdout)) {
        Ok(report) => match report.results {
            Results::Success { .. } => Judged::Verified,
            Results::Failed { .. } => Judged::Rejected(diags),
            Results::Aborted { .. } => Judged::Aborted(diags),
            Results::VirError if stderr.contains(NOT_FOUND_MARK) => Judged::ItemNotFound,
            Results::VirError => Judged::VirError(diags),
        },
        Err(_) => Judged::NoReport(format!("exit {}: {diags}", exit_text(out.code))),
    }
}

/// The diagnostics on stderr as one capped line, or its tail when there are none.
pub fn diagnostics_text(stderr: &str) -> String {
    let d = diagnostics(stderr);
    if d.is_empty() { cap(stderr.trim(), 600) } else { cap(&summarise(&d), WITNESS_CAP) }
}

pub fn run(adapter: &VerusAdapter, repo: &Path, binding: &Binding) -> Result<Check, AdapterError> {
    let r = parse_check_ref(&binding.check_ref)?;
    let root = adapter.root_in(repo);
    let tc = match resolve(adapter.tool_env()) {
        Resolution::Ready(tc) => tc,
        Resolution::Missing { reason, versions } => return Ok(errored(reason, versions)),
    };
    let target = target_dir(&root, adapter.tool_env())?;
    let env = tc.env(adapter.tool_env());
    let _held = lock(&target)?;
    clean(&root, &target, &r, &env);
    let log = tempfile::tempdir().map_err(|e| AdapterError::Temp { message: e.to_string() })?;
    let crate_out = match plan_crate(&tc, &root, &target, &r, adapter.rlimit(), log.path()).envs(&env).run() {
        Ok(out) => out,
        Err(e) => return Ok(errored(format!("cargo verus verify did not run: {e}"), tc.versions)),
    };
    let outcome = match judge(&crate_out) {
        Judged::Verified => {
            let label = Label { file: repo.join(&binding.token.path), shown: &binding.token };
            match missing(log.path(), &root, &r, &label, &env) {
                Some(reason) => CheckOutcome::Errored { reason },
                None => CheckOutcome::Verified { measure: ProofMeasure::Verus { rlimit: adapter.rlimit() } },
            }
        }
        Judged::Rejected(diagnostics) | Judged::VirError(diagnostics) => CheckOutcome::ProofFailed { diagnostics },
        Judged::Aborted(text) => {
            CheckOutcome::Errored { reason: format!("cargo verus verify stopped before any proof was judged: {text}") }
        }
        Judged::ItemNotFound => CheckOutcome::Errored {
            reason: "cargo verus verify named a function it should not have; report this".into(),
        },
        Judged::NoReport(text) => {
            CheckOutcome::Errored { reason: format!("cargo verus verify did not report a verdict ({text})") }
        }
    };
    Ok(Check { outcome, tool_versions: tc.versions, unchecked: Vec::new() })
}

/// Why the labelled item is not among what the verifier read, if it is not,
/// from the log of a run. `--verify-function` cannot tell: it goes by name,
/// and by a part of the name when none is equal.
pub fn missing(
    log: &Path,
    root: &Path,
    r: &CheckRef,
    label: &Label,
    tool_env: &[(OsString, OsString)],
) -> Option<String> {
    let read = || {
        let vir = std::fs::read_to_string(log.join(VIR_LOG)).map_err(|e| format!("{VIR_LOG}: {e}"))?;
        let at = fn_after(&label.text()?, label.shown.line).ok_or("no `fn` on a line of its own there")?;
        if let Some(name) = rewriter(&label.text()?, at) {
            let off = if name.contains("cfg_attr") { " (it counts even when its condition is off)" } else { "" };
            return Err(format!(
                "`{name}` is on it or around it{off}, and a macro can put other code at the same place; take the item out of it, and put instrumentation on a wrapper that calls the item"
            ));
        }
        Ok::<_, String>((functions(&vir), at, label.is_file(root, tool_env)?))
    };
    let (found, at, is_file) = match read() {
        Ok(read) => read,
        Err(e) => {
            return Some(format!("could not tell whether Verus verified the item labelled at {}: {e}", label.shown));
        }
    };
    // The module too: the file may be built a second time as another one, where `super::` is other code.
    let module = r.module.as_ref().map_or("", |m| m.as_str());
    let named = |f: &&Function| f.module == module && f.name == r.function.as_str();
    if found.iter().filter(named).any(|f| (f.start..=f.end).contains(&at) && is_file(&f.file)) {
        return None;
    }
    let item = r.module.iter().map(|m| m.as_str()).chain([r.function.as_str()]).collect::<Vec<_>>().join("::");
    Some(match found.iter().find(named) {
        Some(ran) => format!(
            "the item Verus verified is not the labelled one: `{item}` is labelled at {}, but the one it read is at {}:{}. The labelled one is not in this build (its `cfg`, or its `mod` line) or is marked external: rename one, or move the label to the one that is built",
            label.shown, ran.file, ran.start.0
        ),
        None => format!(
            "bound item not found: the verifier has no function `{item}` at {}; was it renamed, moved, put behind a `cfg`, or taken out of the verus! block?",
            label.shown
        ),
    })
}

fn errored(reason: String, tool_versions: ToolVersions) -> Check {
    Check { outcome: CheckOutcome::Errored { reason }, tool_versions, unchecked: Vec::new() }
}
