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

/// The two questions to the user's repository, each a NUL-separated list of paths.
fn list_plan(repo: &Path, head: &str) -> [Step; 2] {
    [
        // The plumbing diff never refreshes the index; a file it lists that has not changed is staged as it was.
        Step::new(repo, &["diff-index", "--name-only", "-z", "--no-renames", "--ignore-submodules=all", head, "--"]),
        Step::new(repo, &["ls-files", "--others", "--exclude-standard", "-z"]),
    ]
}

/// The commit of the uncommitted changes on `head`, made in `clone`; none when there are none.
pub fn take(place: &Place, clone: &Path, head: &str) -> Result<Option<String>, CliError> {
    let mut paths = Vec::new();
    for step in list_plan(&place.repo, head) {
        let listed = git::run(&step).map_err(|e| git::failed(&step, &e))?;
        // A directory in the list is a nested repository.
        listed.split_inclusive(|b| *b == 0).filter(|p| !p.ends_with(b"/\0")).for_each(|p| paths.extend_from_slice(p));
    }
    let (list, index) = (place.dir.join("uncommitted.paths"), place.dir.join("uncommitted.index"));
    let made = place::write(&list, &paths).and_then(|()| commit(place, clone, head, &list, &index));
    let _ = std::fs::remove_file(&list);
    let _ = std::fs::remove_file(&index);
    made
}

fn commit(place: &Place, clone: &Path, head: &str, list: &Path, index: &Path) -> Result<Option<String>, CliError> {
    let scratch = |step: Step| step.env("GIT_INDEX_FILE", &index.display().to_string());
    let stage = scratch(Step::new(&place.repo, &["update-index", "--add", "--remove", "--replace", "-z", "--stdin"]))
        .env("GIT_DIR", &clone.join(".git").display().to_string())
        .env("GIT_WORK_TREE", &place.repo.display().to_string());
    let input = File::open(list).map_err(|e| CliError::Shadow(format!("cannot read {}: {e}", list.display())))?;
    git::run_all(&[scratch(Step::new(clone, &["read-tree", head]))])?;
    git::run_with(&stage, Some(input)).map_err(|e| git::failed(&stage, &e))?;
    let tree = line(&scratch(Step::new(clone, &["write-tree"])))?;
    if tree == line(&Step::new(clone, &["rev-parse", &format!("{head}^{{tree}}")]))? {
        return Ok(None);
    }
    let who = ["AUTHOR", "COMMITTER"].iter().fold(
        Step::new(clone, &["commit-tree", &tree, "-p", head, "-m", &format!("proob shadow: {UNCOMMITTED}")]),
        |s, who| {
            s.env(&format!("GIT_{who}_NAME"), "proob shadow")
                .env(&format!("GIT_{who}_EMAIL"), "shadow@localhost")
                .env(&format!("GIT_{who}_DATE"), "@0 +0000")
        },
    );
    line(&who).map(Some)
}

/// How many files `commit` changes on `head`.
pub fn changed(work: &Path, head: &str, commit: &str) -> Result<usize, CliError> {
    let step = Step::new(work, &["diff-tree", "-r", "--name-only", "-z", "--no-renames", head, commit]);
    let listed = git::run(&step).map_err(|e| git::failed(&step, &e))?;
    Ok(listed.iter().filter(|b| **b == 0).count())
}
