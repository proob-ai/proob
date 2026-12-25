//! `Git` against a real repository built in a temporary directory: heads,
//! introducing commits, history, drift commits, blobs, tracked files, changed
//! paths, and the refusal of option-shaped revisions.
#![cfg(unix)]
use proob_effects::error::GitError;
use proob_effects::git::{Git, Repo};
use proob_facts::hex;
use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

const P: &str = "proob/properties/01J9Z3W1V8Q4K7N2M5R8T1X4C6.toml";
const LIB: &str = "src/lib.rs";

fn git(root: &Path, args: &[&str]) -> String {
    let argv: Vec<OsString> = args.iter().map(OsString::from).collect();
    let env = [
        (OsString::from("GIT_CONFIG_GLOBAL"), OsString::from("/dev/null")),
        (OsString::from("GIT_CONFIG_NOSYSTEM"), OsString::from("1")),
        (OsString::from("GIT_AUTHOR_NAME"), OsString::from("t")),
        (OsString::from("GIT_AUTHOR_EMAIL"), OsString::from("t@example.invalid")),
        (OsString::from("GIT_COMMITTER_NAME"), OsString::from("t")),
        (OsString::from("GIT_COMMITTER_EMAIL"), OsString::from("t@example.invalid")),
    ];
    let out = proob_spawn::run(Path::new("git"), &argv, Some(root), &env, Duration::from_secs(60)).expect("git runs");
    assert!(out.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn write(root: &Path, path: &str, text: &str) {
    let full = root.join(path);
    std::fs::create_dir_all(full.parent().expect("parent")).expect("mkdir");
    std::fs::write(full, text).expect("write");
}

/// A repository with three commits on `main`: A adds P, B modifies P, C adds src/lib.rs.
fn repository() -> (tempfile::TempDir, [String; 3]) {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path();
    git(root, &["init", "-q", "-b", "main"]);
    write(root, P, "id = \"01J9Z3W1V8Q4K7N2M5R8T1X4C6\"\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "A: add property"]);
    let a = git(root, &["rev-parse", "HEAD"]);
    write(root, P, "id = \"01J9Z3W1V8Q4K7N2M5R8T1X4C6\"\ntitle = \"t\"\n");
    git(root, &["commit", "-q", "-am", "B: amend property"]);
    let b = git(root, &["rev-parse", "HEAD"]);
    write(root, LIB, "pub fn f() {}\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "C: add lib"]);
    let c = git(root, &["rev-parse", "HEAD"]);
    (dir, [a, b, c])
}

fn oid(text: &str) -> [u8; 32] {
    hex::decode_oid(text).expect("sha")
}

/// The files of an older commit land in the directory; this repository's index
/// and working tree stay as they are, and none of its hooks runs.
#[test]
fn export_writes_a_commits_files_and_touches_nothing_else() {
    let (dir, [a, _, c]) = repository();
    let root = dir.path();
    let hook = root.join(".git/hooks/post-index-change");
    write(root, ".git/hooks/post-index-change", "#!/bin/sh\ntouch hook-ran\n");
    std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).expect("chmod");
    let out = tempfile::tempdir().expect("tempdir");
    let repo = Git::open(root);
    repo.export(&a, out.path()).expect("export");
    let text = std::fs::read_to_string(out.path().join(P)).expect("the property at A");
    assert_eq!(text, "id = \"01J9Z3W1V8Q4K7N2M5R8T1X4C6\"\n");
    assert!(!out.path().join(LIB).exists(), "added after A");
    assert!(!root.join("hook-ran").exists());
    assert_eq!(git(root, &["status", "--porcelain"]), "");
    assert_eq!(repo.merge_base(&a, &c).expect("merge base"), a);
    assert!(matches!(repo.export("--all", out.path()), Err(GitError::UnsafeRevision { .. })));
}

/// Neither the exported commit's attributes nor this checkout's change a byte,
/// and a link comes along only when what it finds is in the tree.
#[test]
fn export_writes_raw_blobs_and_only_the_links_that_stay_inside() {
    let (dir, _) = repository();
    let root = dir.path();
    let link = |target: &str, at: &str| std::os::unix::fs::symlink(target, root.join(at)).expect("symlink");
    std::fs::create_dir_all(root.join("a/b")).expect("mkdir");
    link("../../src", "a/b/inside");
    link("../../../src", "a/b/outside");
    link("/etc", "absolute");
    link("nowhere", "dangling");
    // `up` is the root itself, so this one leads out although its parts never do.
    link("..", "a/up");
    link("../up/../x", "a/b/through");
    write(root, "empty", "");
    write(root, ".gitattributes", "*.rs text eol=crlf\n");
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "links"]);
    write(root, ".gitattributes", "*.rs working-tree-encoding=UTF-16LE\n");
    let out = tempfile::tempdir().expect("tempdir");
    let left_out = Git::open(root).export("HEAD", out.path()).expect("export");
    let read = |p: &str| std::fs::read_to_string(out.path().join(p)).expect(p);
    assert_eq!(read(LIB), "pub fn f() {}\n");
    assert_eq!(read("a/b/inside/lib.rs"), "pub fn f() {}\n", "through the link");
    assert_eq!(read("empty"), "");
    let there = |p: &str| out.path().join(p).symlink_metadata().is_ok();
    assert_eq!(left_out, ["a/b/outside", "a/b/through", "absolute", "dangling"]);
    assert!(there("a/up") && left_out.iter().all(|p| !there(p)));
}

/// A commit may hold names that are one name on a disk that ignores case, as a
/// Mac's does by default. No link is written through another one there. On a
/// disk that tells case apart the names never meet, and this proves less.
#[test]
fn export_writes_no_link_through_another_whose_name_differs_only_in_case() {
    let (dir, _) = repository();
    let root = dir.path();
    let outside = tempfile::tempdir().expect("tempdir");
    // Plumbing, since such a disk cannot hold a checkout with both names.
    write(root, "target", outside.path().to_str().expect("utf-8"));
    let blob = git(root, &["hash-object", "-w", "target"]);
    for path in ["A", "a/planted", "a/b/planted", "SRC", "src/link"] {
        git(root, &["update-index", "--add", "--cacheinfo", &format!("120000,{blob},{path}")]);
    }
    let commit = git(root, &["commit-tree", "-m", "two names", &git(root, &["write-tree"])]);
    let out = tempfile::tempdir().expect("tempdir");
    let mut left_out = Git::open(root).export(&commit, out.path()).expect("export");
    let planted: Vec<_> = std::fs::read_dir(outside.path()).expect("read_dir").flatten().map(|e| e.path()).collect();
    assert!(planted.is_empty(), "written outside the tree: {planted:?}");
    left_out.sort();
    assert_eq!(left_out, ["A", "SRC", "a/b/planted", "a/planted", "src/link"]);
    assert_eq!(std::fs::read_to_string(out.path().join(LIB)).expect(LIB), "pub fn f() {}\n", "files stay");
}

#[test]
fn history_questions_are_answered_from_a_real_repository() {
    let (dir, [a, b, c]) = repository();
    let repo = Git::open(dir.path());

    assert_eq!(repo.head("main").expect("head"), oid(&c));
    assert_eq!(hex::encode_oid(&repo.head("main").expect("head")), c, "ids round-trip to git's text");

    assert_eq!(repo.introducing_commit("main", &[P]).expect("log"), Some(oid(&b)));
    assert_eq!(repo.introducing_commit("main", &[LIB]).expect("log"), Some(oid(&c)));
    assert_eq!(repo.introducing_commit("main", &["absent.txt"]).expect("log"), None);
    assert_eq!(repo.introducing_commit("main", &[P, LIB]).expect("log"), Some(oid(&c)), "the latest over a set");

    assert_eq!(repo.touching_commits("main", &[P], 5).expect("log"), vec![oid(&b), oid(&a)]);
    assert_eq!(repo.touching_commits("main", &[P], 1).expect("log"), vec![oid(&b)]);

    let since_a: Vec<[u8; 32]> =
        repo.commits_since(&oid(&a), "main", &[P]).expect("log").into_iter().map(|(o, _)| o).collect();
    assert_eq!(since_a, vec![oid(&b)], "drift counts the amendment, not the unrelated commit");
    assert!(repo.commits_since(&oid(&b), "main", &[P]).expect("log").is_empty());
    let (_, t) = repo.commits_since(&oid(&b), "main", &[LIB]).expect("log")[0];
    assert!(t >= repo.commit_time(&oid(&b)).expect("time"), "commit times are ordered");

    let blob_b = repo.blob_at(&b, P).expect("blob").expect("present");
    let blob_a = repo.blob_at(&a, P).expect("blob").expect("present");
    assert_ne!(blob_a, blob_b, "the amendment changed the blob");
    assert_eq!(repo.blob_at("main", P).expect("blob"), Some(blob_b));
    assert_eq!(repo.blob_at(&a, LIB).expect("blob"), None, "not yet added at A");
    assert_eq!(repo.blob_at("main", "nope.txt").expect("blob"), None);

    let mut files = repo.ls_files().expect("ls-files");
    files.sort();
    assert_eq!(files, vec![P.to_string(), LIB.to_string()]);

    let mut changed = repo.changed_paths(&a, "main").expect("diff");
    changed.sort();
    assert_eq!(changed, vec![P.to_string(), LIB.to_string()]);
    assert_eq!(repo.changed_paths(&b, "main").expect("diff"), vec![LIB.to_string()]);

    assert_eq!(repo.read_file(LIB).expect("read"), Some(b"pub fn f() {}\n".to_vec()));
    assert_eq!(repo.read_file("absent.txt").expect("read"), None);
}

#[test]
fn option_shaped_revisions_are_refused_before_git_sees_them() {
    let (dir, _) = repository();
    let repo = Git::open(dir.path());
    assert!(matches!(repo.head("--output=/tmp/x"), Err(GitError::UnsafeRevision { .. })));
    assert!(matches!(repo.blob_at("-x", P), Err(GitError::UnsafeRevision { .. })));
    assert!(matches!(repo.changed_paths("-a", "main"), Err(GitError::UnsafeRevision { .. })));
}

#[test]
fn an_unknown_revision_fails_closed() {
    let (dir, _) = repository();
    let repo = Git::open(dir.path());
    assert!(matches!(repo.head("no-such-branch"), Err(GitError::Failed { .. })));
}
