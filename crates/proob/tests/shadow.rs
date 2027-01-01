//! Shadow mode on a committed copy of the Python fixture without its
//! `proob/` and without binding tokens: a repository that has never seen
//! proob. Every test checks the invariant that matters most: nothing in the
//! user's repository changes (a recursive listing of the working tree and
//! `.git` with sizes and mtimes, and `git status --porcelain`), except the
//! one branch `adopt` makes.
mod common;

use common::*;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

const PASSING: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XPA";
const FAILING: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XPB";

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/py-repo").canonicalize().expect("fixture")
}

fn copy_tree(from: &Path, to: &Path) {
    for entry in std::fs::read_dir(from).expect("read_dir").filter_map(Result::ok) {
        let (src, dst) = (entry.path(), to.join(entry.file_name()));
        if src.is_dir() {
            std::fs::create_dir_all(&dst).expect("mkdir");
            copy_tree(&src, &dst);
        } else {
            std::fs::copy(&src, &dst).expect("copy");
        }
    }
}

/// The user's repository and a shadow home of its own.
struct World {
    repo: TempRepo,
    home: TempDir,
}

impl World {
    fn new() -> World {
        let repo = TempRepo::new();
        copy_tree(&fixture_dir(), repo.root());
        std::fs::remove_dir_all(repo.root().join("proob")).expect("rm proob");
        for test in ["tests/test_props.py", "tests/test_vacuous.py"] {
            let text: String =
                repo.read(test).lines().filter(|l| !l.starts_with("# proob:")).map(|l| format!("{l}\n")).collect();
            repo.write(test, &text);
        }
        repo.commit("the code, before proob", NOW - DAY);
        World { repo, home: tempfile::tempdir().expect("home") }
    }

    fn proob(&self) -> Command {
        let mut cmd = self.repo.proob();
        cmd.env("PROOB_SHADOW_HOME", self.home.path());
        cmd
    }

    fn ok(&self, args: &[&str]) -> Run {
        let out = run(self.proob().args(args));
        assert_eq!(out.code, 0, "proob {args:?}\n{}{}", out.stdout, out.stderr);
        out
    }

    fn work(&self) -> PathBuf {
        PathBuf::from(self.ok(&["shadow", "path"]).stdout.trim())
    }

    /// What `/proob:try` would write in the shadow: two properties of the
    /// fixture and the tokened tests that bind them.
    fn declare_in_shadow(&self) -> PathBuf {
        let work = self.work();
        std::fs::create_dir_all(work.join("proob/properties")).expect("mkdir");
        for id in [PASSING, FAILING] {
            let name = format!("proob/properties/{id}.toml");
            std::fs::copy(fixture_dir().join(&name), work.join(&name)).expect("copy property");
        }
        std::fs::copy(fixture_dir().join("tests/test_props.py"), work.join("tests/test_props.py")).expect("copy test");
        work
    }

    fn git_quiet(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(self.repo.root())
            .env("GIT_OPTIONAL_LOCKS", "0")
            .output()
            .expect("git");
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// Every path under the repository (its `.git` included) with size and
    /// mtime, and `git status --porcelain`, read without taking a lock.
    fn footprint(&self) -> Footprint {
        fn walk(dir: &Path, out: &mut BTreeMap<PathBuf, (u64, std::time::SystemTime)>) {
            for entry in std::fs::read_dir(dir).expect("read_dir").filter_map(Result::ok) {
                let meta = std::fs::symlink_metadata(entry.path()).expect("meta");
                out.insert(entry.path(), (meta.len(), meta.modified().expect("mtime")));
                if meta.is_dir() {
                    walk(&entry.path(), out);
                }
            }
        }
        let mut files = BTreeMap::new();
        walk(self.repo.root(), &mut files);
        (files, self.git_quiet(&["status", "--porcelain"]))
    }
}

type Footprint = (BTreeMap<PathBuf, (u64, std::time::SystemTime)>, String);

/// The repository-relative paths that differ from `before`; git status must not.
fn changed(w: &World, before: &Footprint, after: &str) -> Vec<String> {
    let now = w.footprint();
    assert_eq!(before.1, now.1, "git status changed after {after}");
    let mut paths: Vec<String> = before
        .0
        .keys()
        .chain(now.0.keys())
        .filter(|k| before.0.get(*k) != now.0.get(*k))
        .map(|k| k.strip_prefix(w.repo.root()).expect("inside").display().to_string())
        .collect();
    paths.dedup();
    paths
}

fn assert_untouched(w: &World, before: &Footprint, after: &str) {
    let paths = changed(w, before, after);
    assert!(paths.is_empty(), "the user's repository changed after {after}: {paths:?}");
}

fn with_python(mut cmd: Command) -> Command {
    // The adapter runs python3; the sandbox PATH holds only git.
    cmd.env("PATH", std::env::var_os("PATH").expect("PATH"));
    cmd
}

// ---------------------------------------------------------------------------
// open
// ---------------------------------------------------------------------------

#[test]
fn open_works_when_the_repository_ignores_dot_claude() {
    // git add refuses an exclude pathspec that names an ignored path.
    for rule in [".claude/", ".claude/settings.json", ".gitignore"] {
        let w = World::new();
        w.repo.write(".gitignore", &format!("{rule}\n"));
        w.repo.git(&["add", "-f", ".gitignore"]);
        w.repo.commit("ignore", NOW - DAY);
        let out = w.ok(&["shadow", "open"]);
        assert!(out.stdout.starts_with("shadow: ready at "), "{rule}: {}", out.stdout);
    }
}

#[test]
fn open_makes_a_shadow_and_changes_nothing_in_the_repository() {
    let w = World::new();
    let before = w.footprint();
    let out = w.ok(&["shadow", "open"]);
    assert_untouched(&w, &before, "open");
    let head = w.repo.rev("HEAD");
    assert_eq!(out.stdout.lines().count(), 1, "{}", out.stdout);
    assert!(out.stdout.starts_with("shadow: ready at "), "{}", out.stdout);
    assert!(out.stdout.contains(&format!("(your last commit {}, nothing tried yet)", &head[..7])), "{}", out.stdout);
    let work = w.work();
    assert!(work.starts_with(w.home.path().canonicalize().expect("home")), "{}", work.display());
    let dir = work.parent().expect("dir");
    let name = dir.file_name().expect("name").to_string_lossy().into_owned();
    let repo_name = w.repo.root().canonicalize().expect("canon").file_name().expect("n").to_string_lossy().into_owned();
    assert!(name.starts_with(&format!("{repo_name}-")) && name.len() == repo_name.len() + 9, "{name}");
    assert_eq!(std::fs::read_to_string(dir.join("base")).expect("base").trim(), head);
    assert!(
        std::fs::read_to_string(work.join(".proob-shadow"))
            .expect("marker")
            .contains(&w.repo.root().canonicalize().expect("c").display().to_string())
    );
    assert!(work.join("proob/config.toml").is_file(), "init ran in the shadow");
    let patch = std::fs::read_to_string(dir.join("overlay.patch")).expect("overlay");
    assert!(
        patch.contains("proob/config.toml") && !patch.contains(".proob-shadow") && !patch.contains("a/.gitignore"),
        "{patch}"
    );
    let git = |args: &[&str]| {
        String::from_utf8_lossy(&Command::new("git").args(args).current_dir(&work).output().expect("git").stdout)
            .trim()
            .to_string()
    };
    assert_eq!(git(&["rev-parse", "HEAD"]), head);
    assert_eq!(git(&["remote", "get-url", "--push", "origin"]), "no-push");
}

/// A Python on the sandbox's PATH whose venv is a copy of itself and whose pip
/// does nothing: `open` sets the environment up without the network.
#[cfg(unix)]
fn open_with_a_stub_python(pyproject: Option<&str>) -> Run {
    use std::os::unix::fs::PermissionsExt;
    let w = World::new();
    if let Some(text) = pyproject {
        w.repo.write("pyproject.toml", text);
        w.repo.commit("pyproject", NOW - DAY);
    }
    let stub = w.repo.gh_config.path().join("bin/python3.12");
    let script =
        "#!/bin/sh\n[ \"$2\" != venv ] || { /bin/mkdir -p \"$3/bin\" && /bin/cp \"$0\" \"$3/bin/python3\"; }\n";
    std::fs::write(&stub, script).expect("write");
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    w.ok(&["shadow", "open"])
}

#[cfg(unix)]
#[test]
fn open_names_the_extras_and_groups_it_did_not_install() {
    let out = open_with_a_stub_python(Some(
        "[project]\nname = \"svc\"\nversion = \"1\"\n[project.optional-dependencies]\ntest = [\"toolz\"]\n[dependency-groups]\ndev = [\"six\"]\n",
    ));
    assert!(!out.stderr.contains("the Python environment is set up"), "{}", out.stderr);
    let command = |name: &str| {
        let line = out.stderr.lines().find(|l| l.contains(name)).unwrap_or_else(|| panic!("{name}: {}", out.stderr));
        line.split_once("run: ").expect("a command").1.to_string()
    };
    let (extra, group) = (command("the extra `test`"), command("the dependency group `dev`"));
    assert!(
        extra.contains("proob/.cache/python/bin/python3 -m pip install -e ") && extra.contains("[test]"),
        "{extra}"
    );
    assert!(group.contains("-m pip install --group ") && group.contains("/pyproject.toml:dev"), "{group}");
}

#[cfg(unix)]
#[test]
fn open_says_the_environment_is_set_up_when_nothing_was_left_out() {
    let out = open_with_a_stub_python(None);
    assert!(out.stderr.ends_with("shadow: the Python environment is set up\n"), "{}", out.stderr);
    assert!(!out.stderr.contains("not installed"), "{}", out.stderr);
}

/// Neither file stops `open`; a name pip would refuse is never put in a command.
#[cfg(unix)]
#[test]
fn open_says_when_it_could_not_read_what_a_pyproject_declares() {
    for text in ["[tool.x\n", "[dependency-groups]\n\"a;b\" = []\n"] {
        let out = open_with_a_stub_python(Some(text));
        assert!(out.stderr.contains("could not read the extras and dependency groups"), "{}", out.stderr);
        assert!(!out.stderr.contains("the Python environment is set up"), "{}", out.stderr);
    }
}

#[test]
fn open_twice_is_idempotent() {
    let w = World::new();
    w.ok(&["shadow", "open"]);
    let dir = w.work().parent().expect("dir").to_path_buf();
    let patch = std::fs::read(dir.join("overlay.patch")).expect("patch");
    let before = w.footprint();
    let again = w.ok(&["shadow", "open"]);
    assert_untouched(&w, &before, "a second open");
    assert!(again.stdout.contains("up to date, 0 properties"), "{}", again.stdout);
    assert_eq!(std::fs::read(dir.join("overlay.patch")).expect("patch"), patch);
}

#[test]
fn open_says_uncommitted_changes_are_left_out() {
    let w = World::new();
    w.repo.write("interval/merge.py", &(w.repo.read("interval/merge.py") + "# wip\n"));
    let before = w.footprint();
    let out = w.ok(&["shadow", "open"]);
    assert_untouched(&w, &before, "open with uncommitted changes");
    assert_eq!(
        out.stdout.lines().nth(1),
        Some(
            "shadow: uncommitted changes in your repository are not included; to try them, commit them or run proob shadow open --uncommitted"
        )
    );
    assert!(
        !w.work().join("interval/merge.py").is_file()
            || !std::fs::read_to_string(w.work().join("interval/merge.py")).expect("r").contains("# wip")
    );
}

#[test]
fn open_carries_the_overlay_to_a_new_commit_and_keeps_the_old_shadow_on_a_conflict() {
    let w = World::new();
    w.ok(&["shadow", "open"]);
    let work = w.declare_in_shadow();
    w.repo.write("README.md", "notes\n");
    let second = w.repo.commit("unrelated", NOW);
    let out = w.ok(&["shadow", "open"]);
    assert!(
        out.stdout.contains(&format!("(your last commit {}, 2 properties carried over)", &second[..7])),
        "{}",
        out.stdout
    );
    assert!(work.join(format!("proob/properties/{FAILING}.toml")).is_file());
    assert!(
        std::fs::read_to_string(work.join("tests/test_props.py")).expect("r").contains(&format!("# proob:{FAILING}"))
    );
    assert!(work.join("README.md").is_file(), "the new commit is in the shadow");

    // The user rewrites the very lines the overlay changed.
    let text = w
        .repo
        .read("tests/test_props.py")
        .replace("@given(st.lists(st.integers(min_value=0, max_value=10)))", "@given(st.lists(st.integers(0, 3)))");
    w.repo.write("tests/test_props.py", &text);
    w.repo.commit("narrow the strategy", NOW + 1);
    let before = w.footprint();
    let out = run(w.proob().args(["shadow", "open"]));
    assert_untouched(&w, &before, "a conflicting open");
    assert_eq!(out.code, 2, "{}{}", out.stdout, out.stderr);
    assert_eq!(out.stderr.lines().count(), 1, "{}", out.stderr);
    assert!(
        out.stderr.starts_with("shadow: your latest commit changes tests/test_props.py, which the shadow also changed; the shadow is kept as it was;"),
        "{}",
        out.stderr
    );
    let base = std::fs::read_to_string(work.parent().expect("d").join("base")).expect("base");
    assert_eq!(base.trim(), second, "the old shadow is untouched");
    assert!(work.join(format!("proob/properties/{FAILING}.toml")).is_file());
}

// ---------------------------------------------------------------------------
// open --uncommitted
// ---------------------------------------------------------------------------

/// Every kind of edit `git status` shows, and one file it does not.
fn edit_everything(w: &World) {
    w.repo.write(".gitignore", "secret.env\n");
    w.repo.write("old.txt", "old\n");
    w.repo.write("staged.txt", "one\n");
    w.repo.write("same.txt", "same\n");
    w.repo.commit("files to edit", NOW - DAY);
    w.repo.write("interval/merge.py", &(w.repo.read("interval/merge.py") + "# wip\n"));
    std::fs::remove_file(w.repo.root().join("old.txt")).expect("rm");
    w.repo.write("staged.txt", "two\n");
    w.repo.write("added.txt", "added\n");
    w.repo.git(&["add", "staged.txt", "added.txt"]);
    w.repo.write("staged.txt", "three\n");
    // Rewritten with the same bytes: the index is stale and a refresh would write it.
    w.repo.write("same.txt", "same\n");
    w.repo.write("interval/new file é.py", "NEW = 1\n");
    std::fs::write(w.repo.root().join("blob.bin"), [0u8, 159, 146, 150]).expect("binary");
    w.repo.write("secret.env", "TOKEN=1\n");
    // A blob the user's object store already has: staging it there would touch its times.
    w.repo.write("copy.txt", "same\n");
    #[cfg(unix)]
    std::os::unix::fs::symlink("blob.bin", w.repo.root().join("link")).expect("symlink");
}

fn work_git(work: &Path, args: &[&str]) -> String {
    let out = Command::new("git").args(args).current_dir(work).output().expect("git");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[test]
fn open_uncommitted_holds_what_the_user_is_editing_and_touches_nothing() {
    let w = World::new();
    edit_everything(&w);
    let before = w.footprint();
    w.ok(&["shadow", "open"]);
    let work = w.work();
    let read = |name: &str| std::fs::read_to_string(work.join(name)).unwrap_or_default();
    assert!(!read("interval/merge.py").contains("# wip"), "a plain open holds the last commit");
    assert!(!work.join("interval/new file é.py").exists());

    let out = w.ok(&["shadow", "open", "--uncommitted"]);
    assert_untouched(&w, &before, "open --uncommitted");
    let head = w.repo.rev("HEAD");
    assert!(
        out.stdout.contains(&format!("(your last commit {} + uncommitted changes, ", &head[..7])),
        "{}",
        out.stdout
    );
    let files = if cfg!(unix) { 8 } else { 7 };
    assert!(
        out.stdout.contains(&format!("it holds HEAD + uncommitted changes ({files} files, untracked ones included)")),
        "{}",
        out.stdout
    );
    assert_eq!(read("interval/merge.py"), w.repo.read("interval/merge.py"));
    assert_eq!(read("interval/new file é.py"), "NEW = 1\n");
    assert_eq!(
        (read("staged.txt"), read("added.txt"), read("copy.txt")),
        ("three\n".into(), "added\n".into(), "same\n".into())
    );
    assert_eq!(std::fs::read(work.join("blob.bin")).expect("binary"), [0u8, 159, 146, 150]);
    #[cfg(unix)]
    assert_eq!(std::fs::read_link(work.join("link")).expect("link"), Path::new("blob.bin"));
    assert!(!work.join("old.txt").exists(), "a deleted file is deleted");
    assert!(!work.join("secret.env").exists(), "an ignored file stays out");

    // The user's edits are the shadow's base, not proob's additions.
    let patch = std::fs::read_to_string(work.parent().expect("d").join("overlay.patch")).expect("overlay");
    assert!(patch.contains("proob/config.toml") && !patch.contains("# wip"), "{patch}");
    let snapshot = work_git(&work, &["rev-parse", "HEAD"]);
    assert_eq!(work_git(&work, &["rev-parse", "HEAD^"]), head);

    // The same files are the same tree; another edit is another; a plain open goes back to the commit.
    assert!(w.ok(&["shadow", "open", "--uncommitted"]).stdout.contains("up to date"));
    assert_eq!(work_git(&work, &["rev-parse", "HEAD"]), snapshot);
    w.repo.write("added.txt", "edited again\n");
    w.ok(&["shadow", "open", "--uncommitted"]);
    assert_eq!(read("added.txt"), "edited again\n");
    assert_ne!(work_git(&work, &["rev-parse", "HEAD"]), snapshot);
    w.ok(&["shadow", "open"]);
    assert!(!work.join("added.txt").exists());
    assert_eq!(work_git(&work, &["rev-parse", "HEAD"]), head);
}

#[test]
fn open_uncommitted_with_nothing_uncommitted_is_the_last_commit() {
    let w = World::new();
    let out = w.ok(&["shadow", "open", "--uncommitted"]);
    assert_eq!(out.stdout.lines().nth(1), Some("shadow: no uncommitted changes to include; it holds your last commit"));
    assert_eq!(work_git(&w.work(), &["rev-parse", "HEAD"]), w.repo.rev("HEAD"));
}

#[test]
fn open_uncommitted_leaves_out_a_nested_repository() {
    let w = World::new();
    w.repo.write("vendor/lib/a.txt", "a\n");
    w.repo.git(&["init", "-q", "vendor/lib"]);
    w.repo.write("beside.txt", "b\n");
    let before = w.footprint();
    w.ok(&["shadow", "open", "--uncommitted"]);
    assert_untouched(&w, &before, "open --uncommitted with a nested repository");
    assert!(w.work().join("beside.txt").is_file() && !w.work().join("vendor").exists());
}

/// Paths the last commit tracks and git no longer does, with something else on disk there.
#[test]
fn open_uncommitted_leaves_out_what_replaced_a_tracked_path() {
    let w = World::new();
    w.repo.write("secret.env", "TOKEN=old\n");
    w.repo.write("lib/a.txt", "a\n");
    w.repo.write("dir/b.txt", "b\n");
    w.repo.write("local.toml", "a = 1\n");
    w.repo.commit("tracked", NOW - DAY);
    w.repo.git(&["rm", "-q", "--cached", "secret.env"]);
    w.repo.write(".gitignore", "secret.env\n");
    w.repo.write("secret.env", "TOKEN=new\n");
    w.repo.git(&["rm", "-q", "-r", "--cached", "lib"]);
    w.repo.git(&["init", "-q", "lib"]);
    std::fs::remove_dir_all(w.repo.root().join("dir")).expect("rm");
    #[cfg(unix)]
    std::os::unix::fs::symlink("lib", w.repo.root().join("dir")).expect("symlink");
    w.repo.git(&["update-index", "--skip-worktree", "local.toml"]);
    w.repo.write("local.toml", "a = 2\n");
    let before = w.footprint();
    let out = w.ok(&["shadow", "open", "--uncommitted"]);
    assert_untouched(&w, &before, "open --uncommitted over replaced paths");
    let work = w.work();
    assert!(!work.join("secret.env").exists(), "an ignored file stays out, also one the last commit tracks");
    assert!(!work.join("lib").exists(), "a repository in place of a directory stays out");
    #[cfg(unix)]
    assert_eq!(std::fs::read_link(work.join("dir")).expect("link"), Path::new("lib"));
    assert!(
        out.stdout.contains("skip-worktree or assume-unchanged are not included (1, first local.toml)"),
        "{}",
        out.stdout
    );
}

/// The old copy cannot be deleted: the new one is in place and says what it is.
#[cfg(unix)]
#[test]
fn the_shadow_names_its_tree_when_the_old_copy_stays_and_under_another_home() {
    use std::os::unix::fs::PermissionsExt;
    let w = World::new();
    w.ok(&["shadow", "open"]);
    let work = w.work();
    let stuck = work.join("proob/.cache/stuck");
    std::fs::create_dir_all(&stuck).expect("mkdir");
    std::fs::write(stuck.join("f"), "").expect("write");
    std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(0o555)).expect("chmod");
    w.repo.write("notes.txt", "wip\n");
    let out = w.ok(&["shadow", "open", "--uncommitted"]);
    let old = work.parent().expect("d").join("work.old/proob/.cache/stuck");
    if old.exists() {
        assert!(out.stderr.contains("shadow: cannot remove "), "{}", out.stderr);
        std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    assert!(work.join("notes.txt").is_file());
    let elsewhere = tempfile::tempdir().expect("home");
    let mut status = w.repo.proob();
    status.current_dir(&work).env("PROOB_SHADOW_HOME", elsewhere.path()).arg("status").arg("--repo").arg(&work);
    let status = run(&mut status);
    assert!(
        status.stdout.starts_with("This shadow holds HEAD + uncommitted changes"),
        "{}{}",
        status.stdout,
        status.stderr
    );
}

#[test]
fn open_uncommitted_keeps_the_shadows_own_changes_and_the_old_shadow_on_a_conflict() {
    let w = World::new();
    w.ok(&["shadow", "open"]);
    let work = w.declare_in_shadow();
    w.repo.write("interval/merge.py", &(w.repo.read("interval/merge.py") + "# wip\n"));
    let out = w.ok(&["shadow", "open", "--uncommitted"]);
    assert!(out.stdout.contains("2 properties carried over"), "{}", out.stdout);
    let read = |name: &str| std::fs::read_to_string(work.join(name)).expect("read");
    assert!(read("tests/test_props.py").contains(&format!("# proob:{FAILING}")), "the shadow's test is kept");
    assert!(read("interval/merge.py").contains("# wip"), "and the user's edit is there");

    let text = w
        .repo
        .read("tests/test_props.py")
        .replace("@given(st.lists(st.integers(min_value=0, max_value=10)))", "@given(st.lists(st.integers(0, 3)))");
    w.repo.write("tests/test_props.py", &text);
    let (before, held) = (w.footprint(), work_git(&work, &["rev-parse", "HEAD"]));
    let out = run(w.proob().args(["shadow", "open", "--uncommitted"]));
    assert_untouched(&w, &before, "a conflicting open --uncommitted");
    assert_eq!(out.code, 2, "{}{}", out.stdout, out.stderr);
    assert!(
        out.stderr.starts_with("shadow: your uncommitted changes or latest commit change tests/test_props.py, which the shadow also changed; the shadow is kept as it was;"),
        "{}",
        out.stderr
    );
    assert_eq!(work_git(&work, &["rev-parse", "HEAD"]), held, "the old shadow is untouched");
    assert!(read("tests/test_props.py").contains(&format!("# proob:{FAILING}")));
}

#[test]
fn a_result_on_uncommitted_changes_never_counts_for_a_commit() {
    let w = World::new();
    w.ok(&["shadow", "open"]);
    let work = w.declare_in_shadow();
    let check = || run(with_python(w.proob()).args(["--shadow", "run", "check", FAILING, "--seed", "3"]));
    let report = || run(w.proob().args(["shadow", "report"])).stdout;
    let ran = check();
    assert!(!ran.stderr.contains("uncommitted"), "{}", ran.stderr);
    assert!(report().starts_with("shadow: 2 properties tried · 1 fails"), "{}", report());

    // The commit's result does not count for the uncommitted tree.
    w.repo.write("notes.txt", "wip\n");
    w.ok(&["shadow", "open", "--uncommitted"]);
    let text = report();
    assert!(
        text.starts_with("shadow: HEAD + uncommitted changes · nothing was checked · 2 properties tried"),
        "{text}"
    );

    // A run there says so, and its record names a commit the user's repository does not have.
    let ran = check();
    assert_eq!(ran.code, 1, "{}{}", ran.stdout, ran.stderr);
    assert!(ran.stderr.contains("shadow: this runs on HEAD + uncommitted changes"), "{}", ran.stderr);
    let results = std::fs::read_to_string(work.join("proob/.cache/results/results.jsonl")).expect("results");
    let record: Value = serde_json::from_str(results.lines().last().expect("a record")).expect("json");
    assert_eq!(results.lines().count(), 1);
    assert_eq!(record["head_sha"], work_git(&work, &["rev-parse", "HEAD"]));
    assert_ne!(record["head_sha"], w.repo.rev("HEAD"));
    let text = report();
    assert!(text.starts_with("shadow: HEAD + uncommitted changes · 2 properties tried · 1 fails"), "{text}");
    assert!(text.contains("  0. commit your changes, run proob shadow open and the checks again, and "), "{text}");
    let json = run(w.proob().args(["shadow", "report", "--json"])).stdout;
    let j: Value = serde_json::from_str(&json).expect("json");
    assert_eq!((&j["checked_tree"], &j["base"]), (&"HEAD + uncommitted changes".into(), &w.repo.rev("HEAD").into()));
    let status = w.ok(&["--shadow", "status"]).stdout;
    assert!(status.starts_with("This shadow holds HEAD + uncommitted changes (your last commit is "), "{status}");
    let status = w.ok(&["--shadow", "status", "--json"]).stdout;
    assert!(status.contains(" · HEAD + uncommitted changes (your last commit is "), "{status}");

    let before = w.footprint();
    let adopt = run(w.proob().args(["shadow", "adopt"]));
    assert_untouched(&w, &before, "a refused adopt");
    assert_eq!(adopt.code, 2);
    assert!(adopt.stderr.starts_with("shadow: the shadow holds your uncommitted changes"), "{}", adopt.stderr);

    // Committed, the same files are checked again; the overlay is carried over and adopt works.
    w.repo.commit("notes", NOW);
    assert!(w.ok(&["shadow", "open"]).stdout.contains("2 properties carried over"));
    let text = report();
    assert!(text.starts_with("shadow: nothing was checked · 2 properties tried"), "{text}");
    check();
    w.ok(&["shadow", "adopt"]);
}

// ---------------------------------------------------------------------------
// errors
// ---------------------------------------------------------------------------

#[test]
fn outside_a_git_repository_the_error_says_so_in_one_line() {
    let dir = tempfile::tempdir().expect("dir");
    let w = World::new();
    let mut cmd = proob(w.repo.gh_config.path());
    let out = run(cmd.env("PROOB_SHADOW_HOME", w.home.path()).arg("--repo").arg(dir.path()).args(["shadow", "open"]));
    assert_eq!(out.code, 2);
    assert_eq!(out.stderr.lines().count(), 1, "{}", out.stderr);
    assert!(
        out.stderr.starts_with("shadow: ")
            && out.stderr.contains("is not a git repository; run this inside your repository or pass --repo <path>"),
        "{}",
        out.stderr
    );
}

#[test]
fn open_fails_loudly_when_nothing_in_the_repository_can_be_checked() {
    let repo = TempRepo::new();
    repo.write("mix.exs", "defmodule Svc.MixProject do\nend\n");
    repo.commit("an Elixir service", NOW - DAY);
    let w = World { repo, home: tempfile::tempdir().expect("home") };
    let before = w.footprint();
    let out = run(w.proob().args(["shadow", "open"]));
    assert_untouched(&w, &before, "open");
    assert_eq!(out.code, 2, "{}{}", out.stdout, out.stderr);
    assert_eq!(out.stderr.lines().count(), 1, "{}", out.stderr);
    assert!(
        out.stderr.starts_with("shadow: proob cannot check this repository: it found no Python, Rust or Go project")
            && out.stderr.contains("nothing was tried"),
        "{}",
        out.stderr
    );
}

#[test]
fn open_checks_a_project_below_the_root_once_it_is_named() {
    let repo = TempRepo::new();
    repo.write("package.json", "{}\n");
    repo.write("chatbot/requirements.txt", "");
    repo.write("chatbot/app/a.py", "def f(x):\n    return x\n");
    repo.write("docio/b.py", "def g(x):\n    return x\n");
    repo.commit("a monorepo", NOW - DAY);
    let w = World { repo, home: tempfile::tempdir().expect("home") };
    let before = w.footprint();

    let bare = run(w.proob().args(["shadow", "open"]));
    assert_eq!(bare.code, 2, "{}{}", bare.stdout, bare.stderr);
    assert!(bare.stderr.contains("proob shadow open --project python:<dir>"), "{}", bare.stderr);
    let other = run(w.proob().args(["shadow", "open", "--project", "java:chatbot"]));
    assert_eq!(other.code, 2, "{}{}", other.stdout, other.stderr);
    assert_eq!(other.stderr.lines().count(), 1, "{}", other.stderr);
    assert!(
        other.stderr.starts_with("shadow: --project java:chatbot: proob has no adapter for `java`"),
        "{}",
        other.stderr
    );

    // A project that is not there changes nothing: the shadow the first open left stays.
    let typo = run(w.proob().args(["shadow", "open", "--project", "python:chatbto"]));
    assert_eq!(typo.code, 2, "{}{}", typo.stdout, typo.stderr);
    assert!(typo.stderr.contains("`chatbto` is not a committed directory"), "{}", typo.stderr);
    assert!(w.work().join("proob/config.toml").is_file(), "the shadow is still there");

    // The shadow the first open left has no adapter in its files: its workflows are written
    // again, and its config, edited since, gains the block and keeps the edit.
    let work = w.work();
    let read = |p: &str| std::fs::read_to_string(work.join(p)).expect("read");
    std::fs::write(work.join("proob/config.toml"), format!("{}# ours\n", read("proob/config.toml"))).expect("edit");
    let out = w.ok(&["shadow", "open", "--project", "python:chatbot"]);
    assert!(out.stdout.starts_with("shadow: ready at"), "{}", out.stdout);
    assert!(read("proob/config.toml").contains("root = \"chatbot\"\nlanguage = \"python\""));
    let gate = read(".github/workflows/proob-gate.yml");
    assert!(gate.contains("-r chatbot/requirements.txt") && !gate.contains("No adapter detected"), "{gate}");

    // A project named later, twice and in two spellings, joins the shadow's config once.
    w.ok(&["shadow", "open", "--project", "python:docio/", "--project", "python:./docio"]);
    w.ok(&["shadow", "open", "--project", "python:./docio", "--project", "python:chatbot/."]);
    let config = read("proob/config.toml");
    assert_eq!(config.matches("root = \"docio\"\nlanguage = \"python\"").count(), 1, "{config}");
    assert_eq!(config.matches("root = \"chatbot\"").count(), 1, "{config}");
    assert!(config.contains("# ours\n"), "{config}");
    w.ok(&["--shadow", "validate"]);
    assert_untouched(&w, &before, "open --project");
}

#[test]
fn a_project_named_later_joins_the_files_the_shadow_wrote_and_not_the_teams() {
    let repo = TempRepo::new();
    repo.write("requirements.txt", "");
    repo.write("a.py", "def f(x):\n    return x\n");
    repo.write("svc/requirements.txt", "");
    repo.write("svc/b.py", "def g(x):\n    return x\n");
    repo.write("tools/requirements.txt", "");
    repo.write(".github/workflows/proob-evidence.yml", "name: ours\n");
    repo.commit("a root project, one below it, and a workflow of the team's", NOW - DAY);
    let w = World { repo, home: tempfile::tempdir().expect("home") };
    let before = w.footprint();

    w.ok(&["shadow", "open"]);
    let work = w.work();
    let read = |p: &str| std::fs::read_to_string(work.join(p)).expect("read");
    assert!(!read(".github/workflows/proob-gate.yml").contains("svc"));
    // Another build's pin of the Action is not an edit: the gate is still as the shadow wrote it.
    let gate = work.join(".github/workflows/proob-gate.yml");
    let other = read(".github/workflows/proob-gate.yml").replace("proob-ai/proob@", "proob-ai/proob@other-build-");
    std::fs::write(&gate, other).expect("pin");

    w.ok(&["shadow", "open", "--project", "python:svc"]);
    let config = read("proob/config.toml");
    assert!(config.contains("root = \".\"\nlanguage = \"python\""), "{config}");
    assert_eq!(config.matches("root = \"svc\"\nlanguage = \"python\"").count(), 1, "{config}");
    let written = read(".github/workflows/proob-gate.yml");
    assert!(written.contains("-r requirements.txt") && written.contains("-r svc/requirements.txt"), "{written}");
    assert!(!written.contains("other-build"), "{written}");
    assert_eq!(read(".github/workflows/proob-evidence.yml"), "name: ours\n", "the team's workflow is kept");

    // A workflow edited in the shadow is kept as it is; the config still gains the project.
    std::fs::write(&gate, format!("{written}# ours\n")).expect("edit");
    w.ok(&["shadow", "open", "--project", "python:tools"]);
    assert_eq!(read(".github/workflows/proob-gate.yml"), format!("{written}# ours\n"));
    assert!(read("proob/config.toml").contains("root = \"tools\"\nlanguage = \"python\""));
    assert_untouched(&w, &before, "open --project, later");
}

#[test]
fn without_a_shadow_every_shadow_command_says_how_to_make_one() {
    let w = World::new();
    let expected = "shadow: no shadow yet for this repository; run /proob:try or proob shadow open\n";
    for args in [
        &["--shadow", "status"][..],
        &["--shadow", "validate"],
        &["shadow", "report"],
        &["shadow", "path"],
        &["shadow", "adopt"],
    ] {
        let out = run(w.proob().args(args));
        assert_eq!((out.code, out.stderr.as_str()), (2, expected), "{args:?}");
    }
}

// ---------------------------------------------------------------------------
// --shadow
// ---------------------------------------------------------------------------

#[test]
fn the_shadow_flag_runs_each_command_in_the_shadow() {
    let w = World::new();
    w.ok(&["shadow", "open"]);
    w.declare_in_shadow();
    let plain = run(w.proob().args(["status"]));
    assert_eq!(plain.code, 2, "the repository itself has no proob/: {}", plain.stderr);
    let before = w.footprint();

    let status = w.ok(&["--shadow", "status", "--json"]).json();
    let words: Vec<&str> =
        status["properties"].as_array().expect("rows").iter().map(|r| r["word"].as_str().expect("word")).collect();
    assert_eq!(words.len(), 2, "{status}");
    assert!(w.ok(&["--shadow", "validate"]).stdout.starts_with("proob validate: ok (2 property files; "));
    let hash = w.ok(&["--shadow", "hash", FAILING, "--json"]).json();
    assert_eq!(hash["scope_files"], serde_json::json!(["interval/bucket.py"]));
    assert!(hash["binding_files"].as_array().expect("files").contains(&Value::from("tests/test_props.py")));
    let head = w.repo.rev("HEAD");
    let check = run(w.proob().args(["--shadow", "check", "--base", &head, "--head", &head, "--json"]));
    assert!(check.code == 0 || check.code == 1, "{}", check.stderr);
    assert_eq!(check.json()["properties"].as_array().map(Vec::len), Some(2));
    let out = run(with_python(w.proob()).args(["--shadow", "run", "check", FAILING, "--seed", "3", "--json"]));
    assert_eq!(out.code, 1, "a counterexample: {}{}", out.stdout, out.stderr);
    assert_eq!(out.json()["outcome"]["result"], "counterexample");
    assert_untouched(&w, &before, "--shadow status, validate, hash, check, run");
    let results =
        std::fs::read_to_string(w.work().join("proob/.cache/results/results.jsonl")).expect("a shadow run is recorded");
    assert_eq!(results.lines().count(), 1);
}

#[test]
fn inside_the_shadow_commands_find_the_repository_through_the_marker() {
    let w = World::new();
    w.ok(&["shadow", "open"]);
    let work = w.work();
    let mut cmd = proob(w.repo.gh_config.path());
    cmd.env("PROOB_SHADOW_HOME", w.home.path()).arg("--repo").arg(&work).args(["shadow", "path"]);
    let out = run(&mut cmd);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(PathBuf::from(out.stdout.trim()), work);
}

// ---------------------------------------------------------------------------
// report
// ---------------------------------------------------------------------------

#[test]
fn the_report_shows_each_result_the_replay_and_how_to_make_it_real() {
    let w = World::new();
    w.ok(&["shadow", "open"]);
    w.declare_in_shadow();
    let fails = run(with_python(w.proob()).args(["--shadow", "run", "check", FAILING, "--seed", "3"]));
    assert_eq!(fails.code, 1, "{}{}", fails.stdout, fails.stderr);
    let replay = format!(" --shadow run check {FAILING} --seed 3 --budget 256");
    assert!(fails.stdout.contains("; replay with proob --repo ") && fails.stdout.contains(&replay), "{}", fails.stdout);
    let before = w.footprint();
    let out = run(w.proob().args(["shadow", "report"]));
    assert_untouched(&w, &before, "report");
    assert_eq!(out.code, 1, "a property fails: {}{}", out.stdout, out.stderr);
    let text = &out.stdout;
    assert_eq!(
        text.lines().next(),
        Some("shadow: 2 properties tried · 1 fails · 1 not run yet · nothing in your repository was changed"),
        "{text}"
    );
    assert!(text.contains("every property is Proposed (no one has approved it: shadow results are local)"), "{text}");
    assert!(text.contains("fails: input takes=[6]"), "{text}");
    assert!(text.contains(&format!("· replay: proob --shadow run check {FAILING} --seed 3 --budget 256")), "{text}");
    assert!(text.contains(&format!("not run yet: proob --shadow run check {PASSING}")), "{text}");
    assert!(
        text.contains(
            "Make it real:\n  0. fix the code or drop the failing property, and check or drop the property with no check result \
             (each line says how) before adopting\n  1. proob shadow adopt — "
        ),
        "{text}"
    );
    assert!(
        text.contains("2. add your GitHub remote") && text.contains("3. make the `proob gate` check required on main"),
        "{text}"
    );
    for word in ["Holds", "holds", "verified", "approved"] {
        assert!(!text.replace("has approved it", "").contains(word), "{word}: {text}");
    }
    let dir = w.work().parent().expect("d").to_path_buf();
    assert_eq!(std::fs::read_to_string(dir.join("report.md")).expect("md"), *text);

    let json = w.proob().args(["shadow", "report", "--json"]).output().expect("run");
    let j: Value = serde_json::from_slice(&json.stdout).expect("json");
    assert_eq!(j["schema_version"], 1);
    assert_eq!(
        j["verdict"],
        serde_json::json!({ "word": "Proposed", "why": "no one has approved it: shadow results are local" })
    );
    assert_eq!(j["counts"], serde_json::json!({ "tried": 2, "fails": 1, "passes": 0, "not_run": 1, "errored": 0 }));
    let row = j["properties"].as_array().expect("rows").iter().find(|r| r["id"] == FAILING).expect("row").clone();
    assert_eq!(row["verdict"], "Proposed");
    assert_eq!(row["result"]["state"], "fails");
    assert_eq!(row["result"]["seed"], "3");
    assert_eq!(row["strength"]["state"], "not_scored");
    assert_eq!(j["make_it_real"].as_array().map(Vec::len), Some(4));
    assert_eq!(j["adopted_branch"], Value::Null);
    assert_eq!(std::fs::read_to_string(dir.join("report.json")).expect("json"), String::from_utf8_lossy(&json.stdout));
}

/// A shadow records every score, so the hint needs no flag there; and a check
/// and the report read the same score, or the same lack of one.
#[test]
fn a_shadow_check_and_the_report_agree_on_the_score() {
    let w = World::new();
    w.ok(&["shadow", "open"]);
    let work = w.declare_in_shadow();
    let check = || {
        let out = run(with_python(w.proob()).args(["--shadow", "run", "check", PASSING, "--seed", "3"]));
        assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
        out.stdout.lines().find_map(|l| l.strip_prefix("strength  ")).map(str::to_string)
    };
    let report = || run(w.proob().args(["shadow", "report"])).stdout;
    let unscored = format!("--shadow run score {PASSING}");
    assert!(check().is_some_and(|h| h.starts_with("not scored yet: proob --repo ") && h.ends_with(&unscored)));
    assert!(report().contains(&format!("· not scored yet: proob {unscored}\n")), "{}", report());

    let results = work.join("proob/.cache/results/results.jsonl");
    let recorded = std::fs::read_to_string(&results).expect("a shadow records every run");
    let mut score: Value = serde_json::from_str(recorded.lines().last().expect("a line")).expect("json");
    score["kind"] = "score".into();
    score["outcome"] =
        serde_json::json!({ "result": "scored", "killed": 0, "survived": 1, "timeout": 4, "unviable": 0 });
    score.as_object_mut().expect("an object").remove("replay");
    std::fs::write(&results, format!("{recorded}{score}\n")).expect("write");
    assert_eq!(check(), None);
    let text = "· not shown able to fail: killed 0 of 5 viable mutants, 4 timed out, which is no verdict\n";
    assert!(report().contains(text), "{}", report());

    let scope = work.join("interval/merge.py");
    let code = std::fs::read_to_string(&scope).expect("the scoped code");
    std::fs::write(&scope, format!("{code}\n# edited\n")).expect("write");
    assert!(report().contains("· not scored yet: "), "the score was of older code: {}", report());
    assert!(check().is_some_and(|h| h.starts_with("not scored yet: ")));
}

// ---------------------------------------------------------------------------
// adopt
// ---------------------------------------------------------------------------

#[test]
fn adopt_makes_one_branch_with_exactly_the_shadows_files_and_leaves_the_checkout_alone() {
    let w = World::new();
    w.ok(&["shadow", "open"]);
    w.declare_in_shadow();
    let (head, branch_before) = (w.repo.rev("HEAD"), w.git_quiet(&["symbolic-ref", "HEAD"]));
    let status_before = w.git_quiet(&["status", "--porcelain"]);
    let before = w.footprint();
    let out = w.ok(&["shadow", "adopt", "--branch", "proob/try"]);
    let beyond_a_branch: Vec<String> = changed(&w, &before, "adopt")
        .into_iter()
        .filter(|p| ![".git/objects", ".git/refs", ".git/logs"].iter().any(|a| p.starts_with(a)))
        .collect();
    assert!(beyond_a_branch.is_empty(), "adopt changed more than one branch: {beyond_a_branch:?}");
    assert!(out.stdout.starts_with("shadow: adopt creates branch proob/try from your last commit"), "{}", out.stdout);
    assert!(
        out.stdout.contains(
            "shadow: made branch proob/try in your repository (2 properties, 8 files); your checkout is unchanged"
        ),
        "{}",
        out.stdout
    );
    assert!(
        out.stdout.contains("next: git remote add origin <your GitHub URL>, then git push -u origin proob/try"),
        "{}",
        out.stdout
    );
    assert_eq!(w.repo.rev("HEAD"), head);
    assert_eq!(w.git_quiet(&["symbolic-ref", "HEAD"]), branch_before);
    assert_eq!(w.git_quiet(&["status", "--porcelain"]), status_before);
    assert_eq!(w.repo.rev("proob/try^"), head);
    let files: Vec<String> =
        w.git_quiet(&["diff", "--name-only", &head, "proob/try"]).lines().map(str::to_string).collect();
    assert_eq!(
        files,
        [
            ".claude/settings.json",
            ".github/workflows/proob-evidence.yml",
            ".github/workflows/proob-gate.yml",
            ".gitignore",
            "proob/config.toml",
            &format!("proob/properties/{PASSING}.toml"),
            &format!("proob/properties/{FAILING}.toml"),
            "tests/test_props.py",
        ]
    );
    assert!(w.git_quiet(&["show", "proob/try:.gitignore"]).contains("proob/.cache/"));

    let again = run(w.proob().args(["shadow", "adopt", "--branch", "proob/try"]));
    assert_eq!(again.code, 2);
    assert_eq!(
        again.stderr,
        "shadow: branch proob/try already exists in your repository; pick another name with --branch <name>\n"
    );
    let report = run(w.proob().args(["shadow", "report"]));
    assert!(
        report
            .stdout
            .lines()
            .next()
            .unwrap_or("")
            .ends_with("adopt made branch proob/try; nothing else in your repository was changed"),
        "{}",
        report.stdout
    );
    let hook: Value = serde_json::from_str(&run(w.proob().args(["hook", "session-start"])).stdout).expect("json");
    assert!(
        hook["systemMessage"]
            .as_str()
            .expect("line")
            .ends_with("adopt made branch proob/try; nothing else in this repository was changed"),
        "{hook}"
    );
    assert!(
        w.ok(&["shadow", "clean"]).stdout.ends_with("(branch proob/try that adopt made stays in your repository)\n")
    );
}

#[test]
fn adopt_carries_the_go_module_that_gained_rapid() {
    let go_repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/go-repo");
    let repo = TempRepo::new();
    repo.write("go.mod", "module example.com/go-repo\n\ngo 1.25\n");
    repo.write("interval/interval.go", "package interval\n");
    repo.commit("a Go service", NOW - DAY);
    let w = World { repo, home: tempfile::tempdir().expect("home") };
    w.ok(&["shadow", "open"]);
    let work = w.work();
    std::fs::create_dir_all(work.join("proob/properties")).expect("mkdir");
    copy_tree(&go_repo.join("proob/properties"), &work.join("proob/properties"));
    copy_tree(&go_repo.join("interval"), &work.join("interval"));
    for file in ["go.mod", "go.sum"] {
        std::fs::copy(go_repo.join(file), work.join(file)).expect("copy");
    }
    w.ok(&["shadow", "adopt", "--branch", "proob/try"]);
    let files = w.git_quiet(&["diff", "--name-only", "HEAD", "proob/try"]);
    for file in ["go.mod", "go.sum", "interval/interval_test.go"] {
        assert!(files.lines().any(|f| f == file), "{file}: {files}");
    }
    assert!(!files.contains("interval/interval.go\n"), "the code is not the shadow's to change: {files}");
}

#[test]
fn adopt_of_one_property_refuses_a_test_file_that_binds_another() {
    let w = World::new();
    w.ok(&["shadow", "open"]);
    w.declare_in_shadow();
    let out = run(w.proob().args(["shadow", "adopt", PASSING]));
    assert_eq!(out.code, 2);
    assert_eq!(
        out.stderr,
        format!(
            "shadow: tests/test_props.py also binds {FAILING}, which you did not choose; adopt it too or move its test to a file of its own\n"
        )
    );
}

#[test]
fn adopt_refuses_during_a_rebase_or_a_merge() {
    let w = World::new();
    w.ok(&["shadow", "open"]);
    w.declare_in_shadow();
    let git_dir = w.repo.root().join(".git");
    std::fs::create_dir_all(git_dir.join("rebase-merge")).expect("mkdir");
    let out = run(w.proob().args(["shadow", "adopt"]));
    assert_eq!(out.code, 2);
    assert_eq!(
        out.stderr,
        "shadow: a rebase is in progress in your repository; finish it (git rebase --continue) or abort it (git rebase --abort), then run proob shadow adopt again\n"
    );
    std::fs::remove_dir_all(git_dir.join("rebase-merge")).expect("rm");
    std::fs::write(git_dir.join("MERGE_HEAD"), w.repo.rev("HEAD")).expect("write");
    let out = run(w.proob().args(["shadow", "adopt"]));
    assert_eq!(out.code, 2);
    assert!(out.stderr.starts_with("shadow: a merge is in progress in your repository;"), "{}", out.stderr);
    assert_eq!(w.git_quiet(&["branch", "--list", "proob/*"]), "");
}

// ---------------------------------------------------------------------------
// clean, the hook
// ---------------------------------------------------------------------------

#[test]
fn clean_removes_the_shadow_and_nothing_else() {
    let w = World::new();
    w.ok(&["shadow", "open"]);
    let dir = w.work().parent().expect("d").to_path_buf();
    let before = w.footprint();
    let out = w.ok(&["shadow", "clean"]);
    assert_untouched(&w, &before, "clean");
    assert!(
        out.stdout.starts_with("shadow: removed ") && out.stdout.contains("(your repository was not touched)"),
        "{}",
        out.stdout
    );
    assert!(!dir.exists());
    assert_eq!(w.ok(&["shadow", "clean"]).stdout, "shadow: nothing to remove; this repository has no shadow\n");
    w.ok(&["shadow", "open"]);
    assert!(w.ok(&["shadow", "clean", "--all"]).stdout.starts_with("shadow: removed "));
    assert!(!dir.exists());
}

#[test]
fn the_session_hook_in_a_repository_with_a_shadow_prints_its_line() {
    let w = World::new();
    let mut quiet = w.proob();
    quiet.args(["hook", "session-start"]).current_dir(w.repo.root());
    assert_eq!(run(&mut quiet).stdout, "", "no proob/ and no shadow: nothing");
    w.ok(&["shadow", "open"]);
    w.declare_in_shadow();
    let before = w.footprint();
    let out = run(w.proob().args(["hook", "session-start"]));
    assert_untouched(&w, &before, "the session hook");
    assert_eq!(out.code, 0);
    let json: Value = serde_json::from_str(&out.stdout).expect("json");
    assert_eq!(
        json["systemMessage"],
        "proob (shadow): 2 properties tried, 2 not run yet · /proob:try to see them · nothing in this repository was changed"
    );
}
