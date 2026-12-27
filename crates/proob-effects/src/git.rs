//! The repository as the effects read it: history through `git` (shelled out
//! through proob-spawn, never linked) and the working tree through the file
//! system, behind the `Repo` trait so facts can be assembled from fixtures.
//!
//! Every git answer is parsed strictly and anything else fails closed as
//! `GitError::Unparsable`. Object ids are `[u8; 32]`, left-aligned: a SHA-1
//! id fills 20 bytes and the rest are zero (`proob_facts::hex`), and
//! `encode_oid` turns one back into the 40 characters git expects. Paths are
//! passed after `--`; a revision that starts with `-` is refused before git
//! sees it. Full history is required: `fetch-depth: 0` in CI.
use crate::error::GitError;
use proob_core::types::{Oid, Secs};
use proob_facts::hex;
use std::ffi::OsString;
use std::fs::File;
use std::io::{Seek as _, Write as _};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

/// What the facts layer asks of a repository.
pub trait Repo {
    /// The commit a revision names.
    fn head(&self, rev: &str) -> Result<Oid, GitError>;
    /// The last first-parent commit on `rev` that touched any of `paths`;
    /// `None` when none did (the file is not on that branch).
    fn introducing_commit(&self, rev: &str, paths: &[&str]) -> Result<Option<Oid>, GitError>;
    /// Up to `limit` first-parent commits on `rev` touching any of `paths`, newest first.
    fn touching_commits(&self, rev: &str, paths: &[&str], limit: usize) -> Result<Vec<Oid>, GitError>;
    /// First-parent commits on `rev` after `since` touching any of `paths`,
    /// newest first, with their commit times.
    fn commits_since(&self, since: &Oid, rev: &str, paths: &[&str]) -> Result<Vec<(Oid, Secs)>, GitError>;
    /// A commit's committer time.
    fn commit_time(&self, oid: &Oid) -> Result<Secs, GitError>;
    /// The blob id of `path` at `rev`; `None` when the revision or the path
    /// does not exist there.
    fn blob_at(&self, rev: &str, path: &str) -> Result<Option<Oid>, GitError>;
    /// Tracked files of the working tree, root-relative.
    fn ls_files(&self) -> Result<Vec<String>, GitError>;
    /// Paths that differ between `base`'s merge base with `head` and `head`.
    fn changed_paths(&self, base: &str, head: &str) -> Result<Vec<String>, GitError>;
    /// A working-tree file's bytes; `None` when it does not exist.
    fn read_file(&self, path: &str) -> Result<Option<Vec<u8>>, GitError>;
    /// The bytes of `path` as committed at `rev`; `None` when the revision or
    /// the path does not exist there.
    fn file_at(&self, rev: &str, path: &str) -> Result<Option<Vec<u8>>, GitError>;
    /// The branch `origin/HEAD` points at (`main` for `refs/remotes/origin/main`);
    /// `None` when the remote's HEAD is not recorded locally.
    fn default_branch(&self) -> Result<Option<String>, GitError>;
    /// The fetch URL of a remote; `None` when no such remote is configured.
    fn remote_url(&self, remote: &str) -> Result<Option<String>, GitError>;
}

/// `git` in a working tree.
#[derive(Debug, Clone)]
pub struct Git {
    root: PathBuf,
    program: PathBuf,
    timeout: Duration,
}

impl Git {
    pub fn open(root: &Path) -> Git {
        Git { root: root.to_path_buf(), program: PathBuf::from("git"), timeout: Duration::from_secs(120) }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Runs git and returns stdout on success.
    fn run(&self, args: &[&str]) -> Result<Vec<u8>, GitError> {
        let out = self.run_any(args)?;
        if out.success() { Ok(out.stdout) } else { Err(failed(args, &out)) }
    }

    /// Runs git and returns whatever happened.
    fn run_any(&self, args: &[&str]) -> Result<proob_spawn::Output, GitError> {
        self.run_env(args, &[], None)
    }

    fn run_env(
        &self,
        args: &[&str],
        extra: &[(&str, &str)],
        input: Option<File>,
    ) -> Result<proob_spawn::Output, GitError> {
        let argv: Vec<OsString> = args.iter().map(OsString::from).collect();
        let fixed = [("GIT_TERMINAL_PROMPT", "0"), ("GIT_OPTIONAL_LOCKS", "0"), ("LC_ALL", "C")];
        let env: Vec<(OsString, OsString)> =
            fixed.iter().chain(extra).map(|(k, v)| (OsString::from(k), OsString::from(v))).collect();
        let root = Some(self.root.as_path());
        match input {
            None => proob_spawn::run(&self.program, &argv, root, &env, self.timeout),
            Some(file) => proob_spawn::run_with_input(&self.program, &argv, root, &env, self.timeout, file),
        }
        .map_err(GitError::Spawn)
    }

    /// Any git command, run in this directory with `env` added and `input` as
    /// its stdin; stdout on success. For shadow mode, which clones, applies patches, and builds a
    /// commit with plumbing; the caller plans every argument. Not part of
    /// `Repo`: fixtures never write.
    pub fn exec(&self, args: &[&str], env: &[(&str, &str)], input: Option<File>) -> Result<Vec<u8>, GitError> {
        let out = self.run_env(args, env, input)?;
        if out.success() { Ok(out.stdout) } else { Err(failed(args, &out)) }
    }

    /// The URL git fetches `remote` from, with `url.<base>.insteadOf` applied,
    /// which `Repo::remote_url` leaves out. Not part of `Repo`: only the choice
    /// of the repository to ask needs it. It can hold a credential: never print it.
    pub fn fetch_url(&self, remote: &str) -> Result<Option<String>, GitError> {
        let out = self.run_any(&["remote", "get-url", checked_rev(remote)?])?;
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Ok((out.success() && !text.is_empty()).then_some(text))
    }

    /// `git fetch <remote> <ref>`: brings a base branch into a checkout that
    /// lacks it. Not part of `Repo`: fixtures never fetch, and the judge and
    /// execute jobs reach it only when `fetch-depth: 0` was not honoured.
    pub fn fetch(&self, remote: &str, git_ref: &str) -> Result<(), GitError> {
        self.run(&["fetch", "--quiet", checked_rev(remote)?, checked_rev(git_ref)?]).map(|_| ())
    }

    /// The parents of a commit, in order; none for a root (or a shallow boundary).
    pub fn parents(&self, rev: &str) -> Result<Vec<String>, GitError> {
        let out = self.run(&["rev-list", "--parents", "--max-count=1", checked_rev(rev)?])?;
        Ok(String::from_utf8_lossy(&out).split_whitespace().skip(1).map(str::to_string).collect())
    }

    /// The commit `changed_paths` compares `head` with.
    pub fn merge_base(&self, base: &str, head: &str) -> Result<String, GitError> {
        let args = ["merge-base", checked_rev(base)?, checked_rev(head)?];
        let sha = String::from_utf8_lossy(&self.run(&args)?).trim().to_string();
        parse_oid(&sha).ok_or_else(|| unparsable(&args, &sha))?;
        Ok(sha)
    }

    /// Writes the files of `rev` into the empty directory `dir`, as git stores
    /// them: raw blobs, so no attribute, filter, hook or index of this checkout
    /// has a say in what is written. A submodule and a name that is not UTF-8
    /// are left out, and so are the links that find nothing in the tree: their
    /// paths are returned.
    pub fn export(&self, rev: &str, dir: &Path) -> Result<Vec<String>, GitError> {
        let args = ["ls-tree", "-r", "-l", "-z", "--full-tree", checked_rev(rev)?];
        let listed = nul_separated(&self.run(&args)?);
        let mut links = Vec::new();
        let mut entries = Vec::new();
        for line in listed.iter().filter(|l| !l.starts_with("160000 ")) {
            entries.push(parse_tree_entry(line).ok_or_else(|| unparsable(&args, line))?);
        }
        let mut rest = entries.as_slice();
        while !rest.is_empty() {
            let held = rest.iter().scan(0, |sum, e| Some(std::mem::replace(sum, *sum + e.size)));
            let fits = held.take_while(|before| *before < EXPORT_BATCH).count();
            let (batch, later) = rest.split_at(fits);
            for (entry, blob) in batch.iter().zip(self.blobs(batch)?) {
                if entry.link { links.push((entry, blob)) } else { write_new(&dir.join(entry.path), &blob)? }
            }
            rest = later;
        }
        // Last, so that no file is written through one.
        place_links(dir, &links)
    }

    /// The files of `rev`, root-relative.
    pub fn files_at(&self, rev: &str) -> Result<Vec<String>, GitError> {
        Ok(nul_separated(&self.run(&["ls-tree", "-r", "-z", "--name-only", "--full-tree", checked_rev(rev)?])?))
    }

    /// Whether `path` is a symbolic link in `rev`.
    pub fn is_link(&self, rev: &str, path: &str) -> Result<bool, GitError> {
        Ok(self.run(&["ls-tree", "--full-tree", checked_rev(rev)?, "--", path])?.starts_with(b"120000 "))
    }

    /// The files of `rev` that hold `text`, in upper or lower case.
    pub fn files_with(&self, rev: &str, text: &str) -> Result<Vec<String>, GitError> {
        let args = ["grep", "-l", "-z", "-a", "-i", "-F", "--full-name", "-e", text, checked_rev(rev)?];
        let out = self.run_any(&args)?;
        // Exit code 1 is git's "no match".
        if !out.success() && out.code != Some(1) {
            return Err(failed(&args, &out));
        }
        let prefix = format!("{rev}:");
        Ok(nul_separated(&out.stdout).iter().map(|l| l.strip_prefix(&prefix).unwrap_or(l).to_string()).collect())
    }

    /// The contents of `entries`, in order, from one `git cat-file --batch`.
    fn blobs(&self, entries: &[TreeEntry<'_>]) -> Result<Vec<Vec<u8>>, GitError> {
        let args = ["cat-file", "--batch"];
        let io =
            |e: std::io::Error| GitError::Read { path: PathBuf::from("git cat-file --batch"), message: e.to_string() };
        let mut input = tempfile::tempfile().map_err(io)?;
        entries.iter().try_for_each(|e| writeln!(input, "{}", e.oid)).map_err(io)?;
        input.rewind().map_err(io)?;
        let out = self.run_env(&args, &[], Some(input))?;
        if !out.success() {
            return Err(failed(&args, &out));
        }
        // Per blob: `<oid> blob <size>`, a newline, the content, a newline.
        let mut rest = out.stdout.as_slice();
        entries
            .iter()
            .map(|e| {
                let header = format!("{} blob {}\n", e.oid, e.size);
                let blob = rest.strip_prefix(header.as_bytes()).and_then(|r| r.split_at_checked(e.size));
                let (blob, after) = blob.ok_or_else(|| unparsable(&args, &format!("no blob {}", e.oid)))?;
                rest = after.strip_prefix(b"\n").unwrap_or(after);
                Ok(blob.to_vec())
            })
            .collect()
    }

    /// Paths the working tree changes against `base`'s merge base with
    /// `HEAD`: committed, staged, unstaged, and untracked (not ignored), sorted.
    /// Not part of `Repo`: only the informational uncovered list reads it.
    pub fn worktree_changed_paths(&self, base: &str) -> Result<Vec<String>, GitError> {
        let mb = self.merge_base(base, "HEAD")?;
        let mut paths = nul_separated(&self.run(&["diff", "--name-only", "-z", &mb])?);
        paths.extend(nul_separated(&self.run(&["ls-files", "-z", "--others", "--exclude-standard"])?));
        paths.sort();
        paths.dedup();
        Ok(paths)
    }

    /// Lines of `git log` with a `%H` or `%H %ct` format, parsed strictly.
    fn log(&self, args: &[&str]) -> Result<Vec<(Oid, Option<Secs>)>, GitError> {
        let out = self.run(args)?;
        let text = String::from_utf8_lossy(&out);
        text.lines()
            .filter(|l| !l.trim().is_empty())
            .map(|line| parse_log_line(line).ok_or_else(|| unparsable(args, line)))
            .collect()
    }
}

fn command_line(args: &[&str]) -> String {
    std::iter::once("git").chain(args.iter().copied()).collect::<Vec<_>>().join(" ")
}

fn failed(args: &[&str], out: &proob_spawn::Output) -> GitError {
    GitError::Failed {
        command: command_line(args),
        code: out.code,
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

/// How many bytes of blobs `export` holds in memory at a time (a larger blob goes alone).
const EXPORT_BATCH: usize = 64 << 20;

/// One file of `git ls-tree -r -l`.
struct TreeEntry<'a> {
    link: bool,
    oid: &'a str,
    size: usize,
    path: &'a str,
}

/// `<mode> blob <oid> <padded size>\t<path>`; `None` for anything else, and for
/// a path that would lead out of the directory it is written to.
fn parse_tree_entry(line: &str) -> Option<TreeEntry<'_>> {
    let (meta, path) = line.split_once('\t')?;
    let [mode, "blob", oid, size] = meta.split_whitespace().collect::<Vec<_>>()[..] else { return None };
    let plain = Path::new(path).components().all(|c| matches!(c, Component::Normal(_)));
    plain.then_some(TreeEntry { link: mode == "120000", oid, size: size.parse().ok()?, path })
}

fn write_new(path: &Path, bytes: &[u8]) -> Result<(), GitError> {
    let parent = path.parent().unwrap_or(path);
    std::fs::create_dir_all(parent)
        .and_then(|()| std::fs::write(path, bytes))
        .map_err(|e| GitError::Read { path: path.to_path_buf(), message: e.to_string() })
}

/// Writes the links of an exported tree, then removes and returns those that
/// find nothing in it: what a link finds elsewhere on the machine is not part
/// of the commit. Resolved on disk, since a link may lead through another one.
///
/// Every directory is made before the first link. Two names may be one on this
/// disk (`A` and `a`, where case is ignored), and a directory made after the
/// link `A` could be made through it, outside the tree. A link that cannot be
/// written, because its name is taken, is left out too.
#[cfg(unix)]
fn place_links(dir: &Path, links: &[(&TreeEntry<'_>, Vec<u8>)]) -> Result<Vec<String>, GitError> {
    use std::os::unix::ffi::OsStrExt;
    let io = |path: &Path, e: std::io::Error| GitError::Read { path: path.to_path_buf(), message: e.to_string() };
    let root = dir.canonicalize().map_err(|e| io(dir, e))?;
    let at = |entry: &TreeEntry<'_>| root.join(entry.path);
    let has_parent: Vec<bool> =
        links.iter().map(|(e, _)| at(e).parent().is_some_and(|p| std::fs::create_dir_all(p).is_ok())).collect();
    let written: Vec<bool> = links
        .iter()
        .zip(has_parent)
        .map(|((e, target), ready)| {
            ready && std::os::unix::fs::symlink(std::ffi::OsStr::from_bytes(target), at(e)).is_ok()
        })
        .collect();
    let inside = |e: &TreeEntry<'_>| at(e).canonicalize().is_ok_and(|found| found.starts_with(&root));
    let left_out: Vec<(&TreeEntry<'_>, bool)> =
        links.iter().zip(written).map(|((e, _), written)| (*e, written)).filter(|(e, w)| !(*w && inside(e))).collect();
    // Only what was written here: another name may hold a directory or a file of the tree.
    for (entry, _) in left_out.iter().filter(|(_, written)| *written) {
        std::fs::remove_file(at(entry)).map_err(|e| io(&at(entry), e))?;
    }
    Ok(left_out.into_iter().map(|(e, _)| e.path.to_string()).collect())
}

/// As git without core.symlinks: files that hold the target.
#[cfg(not(unix))]
fn place_links(dir: &Path, links: &[(&TreeEntry<'_>, Vec<u8>)]) -> Result<Vec<String>, GitError> {
    links.iter().try_for_each(|(entry, target)| write_new(&dir.join(entry.path), target)).map(|()| Vec::new())
}

fn unparsable(args: &[&str], output: &str) -> GitError {
    GitError::Unparsable { command: command_line(args), output: output.to_string() }
}

fn parse_oid(text: &str) -> Option<Oid> {
    hex::decode_oid(text.trim()).ok()
}

/// `<sha>` or `<sha> <secs>`.
fn parse_log_line(line: &str) -> Option<(Oid, Option<Secs>)> {
    let mut parts = line.split_whitespace();
    let oid = parse_oid(parts.next()?)?;
    let time = match parts.next() {
        Some(t) => Some(t.parse().ok()?),
        None => None,
    };
    Some((oid, time))
}

/// A revision must not look like an option.
fn checked_rev(rev: &str) -> Result<&str, GitError> {
    if rev.starts_with('-') || rev.is_empty() {
        Err(GitError::UnsafeRevision { rev: rev.to_string() })
    } else {
        Ok(rev)
    }
}

/// NUL-separated paths; non-UTF-8 names are skipped (a scope glob could not
/// have matched them anyway: the glob alphabet is ASCII).
fn nul_separated(bytes: &[u8]) -> Vec<String> {
    bytes
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .filter_map(|p| std::str::from_utf8(p).ok().map(str::to_string))
        .collect()
}

fn with_paths<'a>(mut args: Vec<&'a str>, paths: &[&'a str]) -> Vec<&'a str> {
    args.push("--");
    args.extend_from_slice(paths);
    args
}

impl Repo for Git {
    fn head(&self, rev: &str) -> Result<Oid, GitError> {
        let spec = format!("{}^{{commit}}", checked_rev(rev)?);
        let args = ["rev-parse", "--verify", "--quiet", spec.as_str()];
        let out = self.run(&args)?;
        let text = String::from_utf8_lossy(&out);
        parse_oid(&text).ok_or_else(|| unparsable(&args, &text))
    }

    fn introducing_commit(&self, rev: &str, paths: &[&str]) -> Result<Option<Oid>, GitError> {
        Ok(self.touching_commits(rev, paths, 1)?.into_iter().next())
    }

    fn touching_commits(&self, rev: &str, paths: &[&str], limit: usize) -> Result<Vec<Oid>, GitError> {
        let n = limit.to_string();
        let args = with_paths(vec!["log", "--first-parent", "--format=%H", "-n", &n, checked_rev(rev)?], paths);
        Ok(self.log(&args)?.into_iter().map(|(oid, _)| oid).collect())
    }

    fn commits_since(&self, since: &Oid, rev: &str, paths: &[&str]) -> Result<Vec<(Oid, Secs)>, GitError> {
        let range = format!("{}..{}", hex::encode_oid(since), checked_rev(rev)?);
        let args = with_paths(vec!["log", "--first-parent", "--format=%H %ct", &range], paths);
        self.log(&args)?
            .into_iter()
            .map(|(oid, t)| t.map(|t| (oid, t)).ok_or_else(|| unparsable(&args, "missing commit time")))
            .collect()
    }

    fn commit_time(&self, oid: &Oid) -> Result<Secs, GitError> {
        let sha = hex::encode_oid(oid);
        let args = ["show", "-s", "--format=%ct", &sha];
        let out = self.run(&args)?;
        let text = String::from_utf8_lossy(&out);
        text.trim().parse().map_err(|_| unparsable(&args, &text))
    }

    fn blob_at(&self, rev: &str, path: &str) -> Result<Option<Oid>, GitError> {
        let spec = format!("{}:{path}", checked_rev(rev)?);
        let args = ["rev-parse", "--verify", "--quiet", spec.as_str()];
        let out = self.run_any(&args)?;
        if !out.success() {
            return Ok(None);
        }
        let text = String::from_utf8_lossy(&out.stdout);
        parse_oid(&text).map(Some).ok_or_else(|| unparsable(&args, &text))
    }

    fn ls_files(&self) -> Result<Vec<String>, GitError> {
        Ok(nul_separated(&self.run(&["ls-files", "-z", "--cached"])?))
    }

    fn changed_paths(&self, base: &str, head: &str) -> Result<Vec<String>, GitError> {
        let range = format!("{}...{}", checked_rev(base)?, checked_rev(head)?);
        // No rename detection: a moved file is its old path and its new one, never the new alone.
        Ok(nul_separated(&self.run(&["diff", "--name-only", "--no-renames", "-z", &range])?))
    }

    fn read_file(&self, path: &str) -> Result<Option<Vec<u8>>, GitError> {
        let full = self.root.join(path);
        match std::fs::read(&full) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(GitError::Read { path: full, message: e.to_string() }),
        }
    }

    fn file_at(&self, rev: &str, path: &str) -> Result<Option<Vec<u8>>, GitError> {
        if self.blob_at(rev, path)?.is_none() {
            return Ok(None);
        }
        let spec = format!("{}:{path}", checked_rev(rev)?);
        self.run(&["cat-file", "blob", spec.as_str()]).map(Some)
    }

    fn default_branch(&self) -> Result<Option<String>, GitError> {
        let args = ["symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD"];
        let out = self.run_any(&args)?;
        if !out.success() {
            return Ok(None);
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let short = text.trim();
        match short.strip_prefix("origin/") {
            Some(name) if !name.is_empty() => Ok(Some(name.to_string())),
            _ => Err(unparsable(&args, short)),
        }
    }

    fn remote_url(&self, remote: &str) -> Result<Option<String>, GitError> {
        let key = format!("remote.{remote}.url");
        let out = self.run_any(&["config", "--get", key.as_str()])?;
        if !out.success() {
            return Ok(None);
        }
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        Ok(if text.is_empty() { None } else { Some(text) })
    }
}
