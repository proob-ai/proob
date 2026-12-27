//! `proob shadow`: try proob on a repository without touching it.
//!
//! A shadow is a private `git clone --local --no-hardlinks` of the user's
//! repository at its `HEAD`, kept under the shadow home (`place`). Every
//! proob command can run there with `--shadow` (or from inside `work/`, where
//! the marker says so), and whatever proob or an agent adds there is kept as
//! `overlay.patch`, which `open` carries over to the user's next commit.
//! `open --uncommitted` starts from the user's uncommitted changes instead,
//! committed in the shadow only (`snapshot`).
//!
//! `open` looks for a project at the repository root only. Where the projects
//! of a monorepo are is for the caller to say (`--project`, which the try
//! skill fills in after reading the repository); the adapter, the runner, and
//! the install then follow from what is at the named root.
//!
//! Invariant: nothing here writes to the user's repository except `adopt`,
//! which adds one branch ref and the objects it needs, and never touches the
//! checkout. Every read of the user's repository goes through git with
//! `GIT_OPTIONAL_LOCKS=0`, so not even the index is refreshed.
pub mod adopt;
pub mod git;
pub mod overlay;
pub mod place;
pub mod report;
pub mod snapshot;

use crate::cli::backend::other_server;
use crate::cli::error::CliError;
use crate::cli::workspace::{ConfigSource, Workspace};
use crate::cli::{Common, Exit, init, shell_word};
use clap::Subcommand;
use git::{Step, line};
use place::{BASE_IN_WORK, Base, MARKER, Place, UNCOMMITTED};
use proob_adapters::kani::tools::Resolution;
use proob_adapters::python::{provision, tools::OWN_ENV, tools::own_python};
use proob_effects::git::{Git, Repo};
use proob_facts::config::Language;
use proob_facts::paths::{CONFIG, EVIDENCE_WORKFLOW, GATE_WORKFLOW, RESULTS_DIR};
use proob_facts::results::RESULTS_FILE;
use std::path::{Path, PathBuf};

#[derive(Subcommand)]
pub enum ShadowCmd {
    /// Create or refresh this repository's shadow, a private copy proob works in.
    Open {
        /// A project below the repository root to check, as rust:<dir>, python:<dir> or go:<dir> (repeatable).
        #[arg(long, value_name = "LANGUAGE:DIR")]
        project: Vec<String>,
        /// Check what you are editing: your last commit plus its uncommitted changes and untracked files.
        ///
        /// Files git ignores, and changes inside submodules and nested repositories, are not included.
        /// The shadow holds the files as they are now: run this again after an edit.
        #[arg(long)]
        uncommitted: bool,
    },
    /// What the shadow tried, and the steps to make it real.
    Report,
    /// Put the shadow's declaration, tests, and workflows on a new branch of your repository (your checkout stays as it is).
    Adopt {
        /// Property ids to adopt (default: all).
        ids: Vec<String>,
        /// The branch to create (default: proob/adopt-<date>).
        #[arg(long)]
        branch: Option<String>,
    },
    /// Remove this repository's shadow.
    Clean {
        /// Remove every shadow.
        #[arg(long)]
        all: bool,
    },
    /// Print the shadow's working directory.
    Path,
}

pub fn run(common: &Common, cmd: ShadowCmd) -> Result<Exit, CliError> {
    match cmd {
        ShadowCmd::Open { project, uncommitted } => open(common, &project, uncommitted),
        ShadowCmd::Report => report_cmd(common),
        ShadowCmd::Adopt { ids, branch } => adopt::run(common, &ids, branch.as_deref()),
        ShadowCmd::Clean { all } => clean(common, all),
        ShadowCmd::Path => path(common),
    }
}

/// `--shadow`: the same command, against this repository's shadow.
pub fn redirect(common: &Common) -> Result<Common, CliError> {
    if !common.shadow {
        return Ok(common.clone());
    }
    let place = place::locate(common.repo.as_deref())?;
    place.require()?;
    Ok(Common { repo: Some(place.work()), shadow: false, ..common.clone() })
}

/// A directory is a shadow's `work/` when the marker is at its root.
pub fn is_shadow(root: &Path) -> bool {
    root.join(MARKER).is_file()
}

/// What the workspace at `root` holds, when it is a shadow of uncommitted changes.
pub fn uncommitted_tree(root: &Path) -> Result<Option<String>, CliError> {
    if !is_shadow(root) {
        return Ok(None);
    }
    let base = Base::of(root)?.filter(|b| b.snapshot.is_some());
    Ok(base.map(|b| format!("{UNCOMMITTED} (your last commit is {})", short(&b.head))))
}

// ---------------------------------------------------------------------------
// The user's repository, read only
// ---------------------------------------------------------------------------

/// What shadow reads from the user's repository, all of it read only.
pub struct UserRepo {
    pub head: String,
    pub origin: Option<String>,
    pub default_branch: String,
    pub dirty: bool,
}

pub fn user_repo(place: &Place, common: &Common) -> Result<UserRepo, CliError> {
    let at = |args: &[&str]| Step::new(&place.repo, args);
    let head = line(&at(&["rev-parse", "--verify", "--quiet", "HEAD^{commit}"])).map_err(|_| {
        CliError::Shadow("your repository has no commits yet; commit once, then run proob shadow open".into())
    })?;
    let user = Git::open(&place.repo);
    let origin = user.remote_url("origin").map_err(CliError::failed)?;
    let default_branch =
        super::default_branch(&user, common.default_branch.as_deref()).unwrap_or_else(|_| "main".to_string());
    let dirty = !line(&at(&["status", "--porcelain"]))?.is_empty();
    Ok(UserRepo { head, origin, default_branch, dirty })
}

pub fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

// ---------------------------------------------------------------------------
// open
// ---------------------------------------------------------------------------

/// Ignored in `work`'s own `.git/info/exclude`: the marker, proob's cache, and
/// what test and mutation tools leave behind, so none of it joins the overlay.
const EXCLUDE: &str = "\n# proob shadow\n/.proob-shadow\n/proob/.cache/\n__pycache__/\n.hypothesis/\n.pytest_cache/\n/mutants/\n/mutants.out*/\n/target/\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Opened {
    Created,
    Refreshed,
    Current,
}

fn open(common: &Common, specs: &[String], uncommitted: bool) -> Result<Exit, CliError> {
    let place = place::locate(common.repo.as_deref())?;
    let user = user_repo(&place, common)?;
    let opened = refresh(&place, &user, specs, uncommitted)?;
    add_projects(&place.work(), &user, specs)?;
    require_adapter(&place.work())?;
    provide_python(&place.work())?;
    let n = property_count(&place.work());
    let base = place.base()?;
    println!("{}", opened_line(&place, &base, opened, n));
    match &base.snapshot {
        Some(commit) => {
            let n = snapshot::changed(&place.work(), &base.head, commit)?;
            println!(
                "shadow: it holds {UNCOMMITTED} ({n} file{}, untracked ones included) as they are now; run this again after an edit; \
                 files git ignores and changes inside submodules or nested repositories are not included",
                if n == 1 { "" } else { "s" }
            );
        }
        None if uncommitted => println!("shadow: no uncommitted changes to include; it holds your last commit"),
        None if user.dirty => println!(
            "shadow: uncommitted changes in your repository are not included; to try them, commit them or run proob shadow open --uncommitted"
        ),
        None => {}
    }
    if uncommitted {
        let unwatched = snapshot::unwatched(&place.repo)?;
        if let Some(first) = unwatched.first() {
            println!(
                "shadow: edits to files marked skip-worktree or assume-unchanged are not included ({}, first {first})",
                unwatched.len()
            );
        }
    }
    Ok(Exit::Pass)
}

/// A try that could produce no test and no proof stops here, before any
/// property is written: a finding is a check's result, never a reading.
fn require_adapter(work: &Path) -> Result<(), CliError> {
    if has_adapter(work)? { Ok(()) } else { Err(CliError::Shadow(NOTHING_TO_CHECK.into())) }
}

fn has_adapter(work: &Path) -> Result<bool, CliError> {
    Ok(matches!(Workspace::open(Some(work))?.load_config()?, ConfigSource::File(c) if !c.adapters.is_empty()))
}

/// proob's own Python environment in the shadow, made and filled here so
/// nobody has to before a check can run. A failure is said and is not the
/// open's: the check that needs the environment names what to do.
fn provide_python(work: &Path) -> Result<(), CliError> {
    let roots = python_roots(work)?;
    if roots.is_empty() || !provision::stale(work, &roots) {
        return Ok(());
    }
    eprintln!(
        "shadow: setting up proob's Python environment ({OWN_ENV}): the pinned tools and the project's requirements"
    );
    let provided = provision::provide(work, &roots);
    let left_out: Vec<String> = roots.iter().flat_map(|root| not_installed(work, root)).collect();
    match provided {
        Ok(()) if left_out.is_empty() => eprintln!("shadow: the Python environment is set up"),
        Ok(()) => eprintln!("shadow: the Python environment has the pinned tools and the project's requirements"),
        Err(e) => {
            eprintln!("shadow: the Python environment could not be set up ({e}); a check names the command to run")
        }
    }
    left_out.iter().for_each(|l| eprintln!("shadow: {l}"));
    Ok(())
}

/// One line for each extra and dependency group of the project at `root`,
/// with the command that installs it from any directory; none without an
/// environment to install it into.
fn not_installed(work: &Path, root: &Path) -> Vec<String> {
    let Some(python) = own_python(work) else { return Vec::new() };
    let pip = format!("{} -m pip install", shell_word(&python.display().to_string()));
    let pyproject = root.join("pyproject.toml").display().to_string();
    let line = |what: &str, name: &str, command: String| {
        format!("not installed: the {what} `{name}` of {pyproject}; if your tests need it, run: {command}")
    };
    let extra = |n: &String| line("extra", n, format!("{pip} -e {}", shell_word(&format!("{}[{n}]", root.display()))));
    // A new venv's own pip can be older than 25.1, the first with `--group`.
    let group = |n: &String| {
        let command = format!("{pip} 'pip>=25.1' && {pip} --group {}", shell_word(&format!("{pyproject}:{n}")));
        line("dependency group", n, command)
    };
    match provision::left_out(root) {
        Ok(o) => o.extras.iter().map(extra).chain(o.groups.iter().map(group)).collect(),
        Err(e) => vec![format!(
            "could not read the extras and dependency groups of {pyproject} ({e}); any it declares are not installed"
        )],
    }
}

fn python_roots(work: &Path) -> Result<Vec<PathBuf>, CliError> {
    let ConfigSource::File(config) = Workspace::open(Some(work))?.load_config()? else { return Ok(Vec::new()) };
    Ok(config.adapters.iter().filter(|a| a.language == Language::Python).map(|a| work.join(&a.root)).collect())
}

pub const NOTHING_TO_CHECK: &str = "proob cannot check this repository: it found no Python, Rust or Go project at its root \
     (pyproject.toml, setup.py, requirements.txt, Cargo.toml, go.mod, or go.work); when the project is in a subdirectory, name it with \
     proob shadow open --project python:<dir> (or rust:<dir>, go:<dir>); nothing was tried";

/// The named projects, read in the shadow (the user's last commit): the
/// user's checkout is not read for them.
fn projects(at: &Path, specs: &[String]) -> Result<Vec<init::Project>, CliError> {
    specs.iter().map(|spec| init::Project::named(at, spec).map_err(|e| CliError::Shadow(e.to_string()))).collect()
}

/// A shadow opened before a project was named, or one whose repository
/// committed a config, gains the project here: its adapter in the config and
/// its setup in the workflows `init` wrote for the shadow. A file in the
/// user's commit is the team's: a committed config gains only the block, and
/// a committed workflow is kept as it is.
fn add_projects(work: &Path, user: &UserRepo, specs: &[String]) -> Result<(), CliError> {
    if specs.is_empty() {
        return Ok(());
    }
    let committed =
        line(&Step::new(work, &["ls-tree", "--name-only", "HEAD", "--", CONFIG, GATE_WORKFLOW, EVIDENCE_WORKFLOW]))?;
    let own = |path: &str| !committed.lines().any(|l| l == path);
    let named = projects(work, specs)?;
    init::add_projects(&Workspace::open(Some(work))?, &user.default_branch, init_options(work), &named, &own)
}

fn property_count(work: &Path) -> usize {
    Workspace::open(Some(work)).and_then(|ws| ws.property_paths()).map_or(0, |p| p.len())
}

fn opened_line(place: &Place, base: &Base, opened: Opened, n: usize) -> String {
    let props = format!("{n} propert{}", if n == 1 { "y" } else { "ies" });
    let what = match (opened, n) {
        (Opened::Created, 0) => "nothing tried yet".to_string(),
        (Opened::Current, _) => format!("up to date, {props}"),
        (Opened::Created | Opened::Refreshed, _) => format!("{props} carried over"),
    };
    let extra = if base.snapshot.is_some() { " + uncommitted changes" } else { "" };
    format!("shadow: ready at {} (your last commit {}{extra}, {what})", place::shown(&place.work()), short(&base.head))
}

/// Captures the overlay of an existing shadow; re-clones when the user's
/// `HEAD` or the uncommitted changes to include moved (or there is no shadow),
/// carrying the overlay over.
fn refresh(place: &Place, user: &UserRepo, specs: &[String], uncommitted: bool) -> Result<Opened, CliError> {
    let existing = if place.exists() { Some(place.base()?) } else { None };
    if let Some(base) = &existing {
        overlay::capture(place, base.commit())?;
        if base.head == user.head && base.snapshot == wanted(place, user, &place.work(), uncommitted)? {
            return Ok(Opened::Current);
        }
    }
    build(place, user, specs, existing.as_ref(), uncommitted)?;
    Ok(if existing.is_some() { Opened::Refreshed } else { Opened::Created })
}

/// The commit of the uncommitted changes, made in `clone`, when they are asked for and there are any.
fn wanted(place: &Place, user: &UserRepo, clone: &Path, uncommitted: bool) -> Result<Option<String>, CliError> {
    if uncommitted { snapshot::take(place, clone, &user.head) } else { Ok(None) }
}

/// The clone, its remote made unpushable, and its default branch named.
pub fn clone_plan(repo: &Path, fresh: &Path, user: &UserRepo) -> Vec<Step> {
    let (repo_s, fresh_s) = (repo.display().to_string(), fresh.display().to_string());
    let parent = fresh.parent().unwrap_or(fresh);
    let origin = user.origin.as_deref().map(|url| Step::new(fresh, &["remote", "set-url", "origin", url]));
    let default_ref = format!("refs/remotes/origin/{}", user.default_branch);
    std::iter::once(Step::new(parent, &["clone", "--quiet", "--local", "--no-hardlinks", "--", &repo_s, &fresh_s]))
        .chain(origin)
        .chain([
            Step::new(fresh, &["remote", "set-url", "--push", "origin", "no-push"]),
            Step::new(fresh, &["symbolic-ref", "refs/remotes/origin/HEAD", &default_ref]),
            Step::new(fresh, &["checkout", "--quiet", "--detach", &user.head]),
        ])
        .collect()
}

/// A new `work/` at the user's `HEAD` (plus the uncommitted changes when asked
/// for), swapped in only once it is complete: on any failure the old one is
/// left exactly as it was.
fn build(
    place: &Place,
    user: &UserRepo,
    specs: &[String],
    old: Option<&Base>,
    uncommitted: bool,
) -> Result<(), CliError> {
    let fresh = place.dir.join("work.new");
    remove_dir(&fresh)?;
    std::fs::create_dir_all(&place.dir)
        .map_err(|e| CliError::Shadow(format!("cannot create {}: {e}", place.dir.display())))?;
    let made = (|| {
        git::run_all(&clone_plan(&place.repo, &fresh, user))?;
        let base = Base { head: user.head.clone(), snapshot: wanted(place, user, &fresh, uncommitted)? };
        if let Some(commit) = &base.snapshot {
            git::run_all(&[Step::new(&fresh, &["checkout", "--quiet", "--detach", commit])])?;
        }
        prepare(place, &fresh, user, specs, old, &base)?;
        place::write(&fresh.join(BASE_IN_WORK), base.text().as_bytes())?;
        Ok(base)
    })();
    let base = made.inspect_err(|_| {
        let _ = remove_dir(&fresh);
    })?;
    swap(place, &fresh)?;
    place::write(&place.base_file(), base.text().as_bytes())?;
    overlay::capture(place, base.commit()).map(drop)
}

fn prepare(
    place: &Place,
    fresh: &Path,
    user: &UserRepo,
    specs: &[String],
    old: Option<&Base>,
    new: &Base,
) -> Result<(), CliError> {
    let exclude = fresh.join(".git/info/exclude");
    let existing = std::fs::read_to_string(&exclude).unwrap_or_default();
    place::write(&exclude, format!("{existing}{EXCLUDE}").as_bytes())?;
    place::write(&fresh.join(MARKER), place::marker_text(&place.repo).as_bytes())?;
    carry_over(place, fresh, old, new)?;
    let named = projects(fresh, specs)?;
    init::run(&Workspace::open(Some(fresh))?, &user.default_branch, init_options(fresh), &named).map(drop)
}

/// Mutants a Kani score samples in the shadow: each is a full Kani run.
pub const KANI_MAX_MUTANTS: u32 = 10;

/// Kani, and its build probe, when the repository is a Rust one and the
/// pinned `cargo kani` resolves here; never installed for a try.
fn init_options(fresh: &Path) -> init::Options {
    let rust = init::detect(fresh).iter().any(|d| matches!(d, init::Detected::Rust { .. }));
    let kani = rust && matches!(proob_adapters::kani::tools::resolve(&[]), Resolution::Ready(_));
    init::Options { kani: kani.then_some(init::KaniSetup { max_mutants: Some(KANI_MAX_MUTANTS) }), tla: false }
}

/// The overlay applied to the new clone, and the local results kept from one
/// commit to the next. A result on uncommitted changes never moves to another
/// tree, and none moves to one: it would read as a result for that tree.
fn carry_over(place: &Place, fresh: &Path, old: Option<&Base>, new: &Base) -> Result<(), CliError> {
    let was_uncommitted = old.is_some_and(|b| b.snapshot.is_some());
    let patch = place.overlay();
    if std::fs::metadata(&patch).is_ok_and(|m| m.len() > 0) {
        let (check, apply) = overlay::apply_plan(fresh, &patch);
        git::run(&check).map_err(|e| conflict(&check, &e, was_uncommitted, new.snapshot.is_some()))?;
        git::run_all(&[apply])?;
    }
    let results = Path::new(RESULTS_DIR).join(RESULTS_FILE);
    if was_uncommitted || new.snapshot.is_some() {
        if place.work().join(&results).is_file() {
            eprintln!("shadow: the files it holds changed, so earlier results do not count; run the checks again");
        }
        return Ok(());
    }
    match std::fs::read(place.work().join(&results)) {
        Ok(bytes) => place::write(&fresh.join(&results), &bytes),
        Err(_) => Ok(()),
    }
}

fn conflict(step: &Step, e: &proob_effects::error::GitError, was_uncommitted: bool, uncommitted: bool) -> CliError {
    let (what, undo) = match (was_uncommitted, uncommitted) {
        (_, true) => ("your uncommitted changes or latest commit change", "undo that change"),
        (true, false) => ("without your uncommitted changes, your latest commit differs in", "commit them"),
        (false, false) => ("your latest commit changes", "undo that change"),
    };
    match git::stderr_of(e).map(overlay::conflicts) {
        Some(files) if !files.is_empty() => CliError::Shadow(format!(
            "{what} {}, which the shadow also changed; the shadow is kept as it was; {undo} or run proob shadow clean to start over",
            files.join(", ")
        )),
        _ => git::failed(step, e),
    }
}

fn swap(place: &Place, fresh: &Path) -> Result<(), CliError> {
    let (work, old) = (place.work(), place.dir.join("work.old"));
    remove_dir(&old)?;
    let rename = |from: &Path, to: &Path| {
        std::fs::rename(from, to)
            .map_err(|e| CliError::Shadow(format!("cannot move {} to {}: {e}", from.display(), to.display())))
    };
    if work.exists() {
        rename(&work, &old)?;
    }
    if let Err(e) = rename(fresh, &work) {
        let _ = std::fs::rename(&old, &work);
        return Err(e);
    }
    // proob's Python environment is at the same path again, so it still runs; `open` fills it again when stale.
    if old.join(OWN_ENV).is_dir() && std::fs::create_dir_all(work.join("proob/.cache")).is_ok() {
        let _ = std::fs::rename(old.join(OWN_ENV), work.join(OWN_ENV));
    }
    // The new copy is in place: what is left of the old one does not undo that.
    if let Err(e) = remove_dir(&old) {
        eprintln!("{e}");
    }
    Ok(())
}

fn remove_dir(dir: &Path) -> Result<(), CliError> {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(CliError::Shadow(format!("cannot remove {}: {e}", dir.display())))
        }
        _ => Ok(()),
    }
}

// ---------------------------------------------------------------------------
// report, clean, path
// ---------------------------------------------------------------------------

/// Today's default adopt branch.
pub fn default_adopt_branch(now: u64) -> String {
    let date = proob_facts::date::Date::from_secs(now).map_or_else(|| "today".to_string(), |d| d.to_string());
    format!("proob/adopt-{date}")
}

/// `name` is an executable file in a `PATH` directory.
pub fn on_path(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
}

pub fn next(place: &Place, user: &UserRepo, base: &Base) -> report::Next {
    report::Next {
        branch: default_adopt_branch(crate::cli::workspace::clock()),
        default_branch: user.default_branch.clone(),
        origin: user.origin.clone(),
        other_server: Workspace::open(Some(&place.repo)).and_then(|ws| other_server(&ws)).ok().flatten(),
        gh: on_path("gh"),
        adopted: place.adopted(),
        uncommitted: base.snapshot.is_some(),
    }
}

fn report_cmd(common: &Common) -> Result<Exit, CliError> {
    let place = place::locate(common.repo.as_deref())?;
    place.require()?;
    let base = place.base()?;
    overlay::capture(&place, base.commit())?;
    let user = user_repo(&place, common)?;
    let rows = report::rows(&place.work())?;
    let next = next(&place, &user, &base);
    let text = report::text(&rows, &next);
    let json = serde_json::to_string_pretty(&report::json(&rows, &next, &place.repo, &place.work(), &base.head))
        .map_err(CliError::failed)?;
    place::write(&place.report_md(), text.as_bytes())?;
    place::write(&place.report_json(), format!("{json}\n").as_bytes())?;
    if common.json {
        println!("{json}");
    } else {
        print!("{text}");
    }
    let c = report::counts(&rows);
    Ok(if c.fails > 0 || report::unchecked(&c) > 0 { Exit::Block } else { Exit::Pass })
}

/// The session hook's line for a repository that has a shadow, from the
/// shadow alone (nothing is captured or written).
pub fn hook_line(dir: &Path) -> Option<String> {
    let place = place::locate(Some(dir)).ok().filter(Place::exists)?;
    let c = report::counts(&report::rows(&place.work()).ok()?);
    let tried = match c.tried {
        0 => "a shadow, nothing tried yet".to_string(),
        _ => report::tally(&c).join(", "),
    };
    let tail = match place.adopted() {
        None => "nothing in this repository was changed".to_string(),
        Some(b) => format!("adopt made branch {b}; nothing else in this repository was changed"),
    };
    let tree = if place.base().ok()?.snapshot.is_some() { format!("{UNCOMMITTED} · ") } else { String::new() };
    Some(format!("proob (shadow): {tree}{tried} · /proob:try to see them · {tail}"))
}

fn clean(common: &Common, all: bool) -> Result<Exit, CliError> {
    let dirs = if all {
        let home = place::home()?;
        let entries = std::fs::read_dir(&home)
            .map(|e| e.filter_map(Result::ok).map(|e| e.path()).collect())
            .unwrap_or_else(|_| Vec::new());
        entries
            .into_iter()
            .filter(|d: &std::path::PathBuf| d.join("work").join(MARKER).is_file() || d.join("overlay.patch").is_file())
            .collect()
    } else {
        let place = place::locate(common.repo.as_deref())?;
        if place.dir.exists() { vec![place.dir] } else { Vec::new() }
    };
    if dirs.is_empty() {
        println!(
            "shadow: nothing to remove; {}",
            if all { "there are no shadows" } else { "this repository has no shadow" }
        );
    }
    for d in &dirs {
        let kept =
            std::fs::read_to_string(d.join("adopted")).ok().map(|b| b.trim().to_string()).filter(|b| !b.is_empty());
        remove_dir(d)?;
        let note = kept.map_or_else(
            || "your repository was not touched".to_string(),
            |b| format!("branch {b} that adopt made stays in your repository"),
        );
        println!("shadow: removed {} ({note})", place::shown(d));
    }
    Ok(Exit::Pass)
}

fn path(common: &Common) -> Result<Exit, CliError> {
    let place = place::locate(common.repo.as_deref())?;
    place.require()?;
    println!("{}", place.work().display());
    Ok(Exit::Pass)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clone_never_pushes_and_starts_at_the_users_head() {
        let user = UserRepo {
            head: "abc".into(),
            origin: Some("git@github.com:a/b.git".into()),
            default_branch: "main".into(),
            dirty: false,
        };
        let plan = clone_plan(Path::new("/r"), Path::new("/s/work.new"), &user);
        let argv: Vec<String> = plan.iter().map(|s| s.args.join(" ")).collect();
        assert_eq!(argv[0], "clone --quiet --local --no-hardlinks -- /r /s/work.new");
        assert!(argv.contains(&"remote set-url --push origin no-push".to_string()));
        assert!(argv.contains(&"remote set-url origin git@github.com:a/b.git".to_string()));
        assert_eq!(argv.last().map(String::as_str), Some("checkout --quiet --detach abc"));
    }

    #[test]
    fn the_adopt_branch_is_dated() {
        assert_eq!(default_adopt_branch(1_793_145_600), "proob/adopt-2026-10-28");
    }
}
