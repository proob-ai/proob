//! The user's uncommitted changes as one commit that only the shadow has.
//!
//! The user's repository answers two read-only questions: which tracked files
//! differ from `HEAD`, and which untracked files git does not ignore. Those
//! paths are then staged from the user's files into a scratch index, with the
//! shadow's clone as the git directory, so every object lands in the clone.
//! Git never writes an object while it runs on the user's own git directory:
//! that would touch the times of objects already there.
//!
//! The commit has a fixed author and date, so the same files on the same
//! `HEAD` are the same commit. Its id is in every result recorded on it, and
//! it is no commit of the user's.
use crate::cli::error::CliError;
use crate::cli::shadow::git::{self, Step, line};
use crate::cli::shadow::place::{self, Place, UNCOMMITTED};
use std::fs::File;
use std::path::Path;

/// A read-only list of the tracked paths that differ from `head`, NUL-separated.
/// The plumbing diff never refreshes the index; a file it lists that has not changed is staged as it was.
fn differ(repo: &Path, head: &str, filter: &str) -> Step {
    let filter = format!("--diff-filter={filter}");
    Step::new(
        repo,
        &["diff-index", "--name-only", "-z", "--no-renames", "--ignore-submodules=all", &filter, head, "--"],
    )
}

fn list(step: &Step) -> Result<Vec<u8>, CliError> {
    git::run(step).map_err(|e| git::failed(step, &e))
}

/// The commit of the uncommitted changes on `head`, made in `clone`; none when there are none.
pub fn take(place: &Place, clone: &Path, head: &str) -> Result<Option<String>, CliError> {
    // A path git no longer tracks can still be on disk, now ignored or in a submodule: it is removed whatever is there.
    let gone = list(&differ(&place.repo, head, "D"))?;
    let untracked = list(&Step::new(&place.repo, &["ls-files", "--others", "--exclude-standard", "-z"]))?;
    let mut present = list(&differ(&place.repo, head, "d"))?;
    // A directory in the list is a nested repository.
    untracked.split_inclusive(|b| *b == 0).filter(|p| !p.ends_with(b"/\0")).for_each(|p| present.extend_from_slice(p));
    let index = place.dir.join("uncommitted.index");
    let made = commit(place, clone, head, &gone, &present, &index);
    let _ = std::fs::remove_file(&index);
    made
}

fn commit(
    place: &Place,
    clone: &Path,
    head: &str,
    gone: &[u8],
    present: &[u8],
    index: &Path,
) -> Result<Option<String>, CliError> {
    let scratch = |step: Step| step.env("GIT_INDEX_FILE", &index.display().to_string());
    git::run_all(&[scratch(Step::new(clone, &["read-tree", head]))])?;
    let stage = |how: &[&str], paths: &[u8]| {
        let args: Vec<&str> = ["update-index"].iter().chain(how).chain(&["-z", "--stdin"]).copied().collect();
        let step = scratch(Step::new(&place.repo, &args))
            .env("GIT_DIR", &clone.join(".git").display().to_string())
            .env("GIT_WORK_TREE", &place.repo.display().to_string());
        let file = place.dir.join("uncommitted.paths");
        let input = place::write(&file, paths).and_then(|()| {
            File::open(&file).map_err(|e| CliError::Shadow(format!("cannot read {}: {e}", file.display())))
        });
        let _ = std::fs::remove_file(&file);
        git::run_with(&step, Some(input?)).map(drop).map_err(|e| git::failed(&step, &e))
    };
    stage(&["--force-remove"], gone)?;
    stage(&["--add", "--remove", "--replace"], present)?;
    let tree = line(&scratch(Step::new(clone, &["write-tree"])))?;
    if tree == line(&Step::new(clone, &["rev-parse", &format!("{head}^{{tree}}")]))? {
        return Ok(None);
    }
    let made = ["AUTHOR", "COMMITTER"].iter().fold(
        Step::new(clone, &["commit-tree", &tree, "-p", head, "-m", &format!("proob shadow: {UNCOMMITTED}")]),
        |s, who| {
            s.env(&format!("GIT_{who}_NAME"), "proob shadow")
                .env(&format!("GIT_{who}_EMAIL"), "shadow@localhost")
                .env(&format!("GIT_{who}_DATE"), "@0 +0000")
        },
    );
    line(&made).map(Some)
}

/// The tracked files on disk whose edits git was told not to look for
/// (`update-index --skip-worktree` or `--assume-unchanged`): no list above has them.
pub fn unwatched(repo: &Path) -> Result<Vec<String>, CliError> {
    let listed = list(&Step::new(repo, &["ls-files", "-v", "-z"]))?;
    Ok(listed
        .split(|b| *b == 0)
        .filter(|l| l.first().is_some_and(|tag| *tag == b'S' || tag.is_ascii_lowercase()))
        .filter_map(|l| l.get(2..).map(|p| String::from_utf8_lossy(p).into_owned()))
        .filter(|p| repo.join(p).symlink_metadata().is_ok())
        .collect())
}

/// How many files `commit` changes on `head`.
pub fn changed(work: &Path, head: &str, commit: &str) -> Result<usize, CliError> {
    let step = Step::new(work, &["diff-tree", "-r", "--name-only", "-z", "--no-renames", head, commit]);
    Ok(list(&step)?.iter().filter(|b| **b == 0).count())
}
