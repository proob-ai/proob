//! Where proob's cargo builds go: one directory per checked tree.
//!
//! Cargo names a path package's build by its path relative to its workspace,
//! never by where the workspace is, and calls it fresh when no source is
//! newer than the build. Two copies of one repository (the working tree and
//! its shadow, base and head) that build into one directory are therefore one
//! package to cargo: the second runs the first one's binary, and its verdict
//! would be about code that was never built. A user's `CARGO_TARGET_DIR`,
//! `build.target-dir` or `build.build-dir` makes every copy share one. So
//! proob builds in a directory named after the tree's own path, inside the
//! one the user chose, and no other tree and no other cargo writes there; it
//! persists, so the same tree's next check is incremental.
use crate::AdapterError;
use crate::argv::Command;
use crate::rust::tools::find_on_path;
use proob_facts::parsers::cargo_metadata::parse_target_directory;
use sha2::{Digest, Sha256};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// `build.build-dir`, where cargo keeps what it reuses; `--target-dir` does not move it.
pub const BUILD_DIR_VAR: &str = "CARGO_BUILD_BUILD_DIR";
const METADATA_TIMEOUT: Duration = Duration::from_secs(120);

/// `<target>/proob-<tree>`, absolute: `<target>` is where cargo itself would
/// build `root` (environment and cargo config included), `<tree>` a digest of
/// `root`'s absolute path.
// shortcut: a deleted tree's directory stays behind in a `<target>` outside it; remove it in `shadow` if that fills disks.
pub fn target_base(root: &Path, tool_env: &[(OsString, OsString)]) -> Result<PathBuf, AdapterError> {
    let root =
        root.canonicalize().map_err(|e| AdapterError::Io { path: root.to_path_buf(), message: e.to_string() })?;
    let digest = Sha256::digest(root.as_os_str().as_encoded_bytes());
    let tree: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    // Where cargo cannot say, its build fails too and the check reports why.
    let target = configured(&root, tool_env).unwrap_or_else(|| root.join("target"));
    Ok(target.join(format!("proob-{tree}")))
}

fn configured(root: &Path, tool_env: &[(OsString, OsString)]) -> Option<PathBuf> {
    let out = Command::new(find_on_path("cargo", tool_env)?, METADATA_TIMEOUT)
        .arg("metadata")
        .arg("--no-deps")
        .arg("--format-version")
        .arg("1")
        .cwd(root)
        .envs(tool_env)
        .run()
        .ok()?;
    parse_target_directory(&String::from_utf8_lossy(&out.stdout)).ok()
}

/// `command` building in `dir` and nowhere else, whatever the user configured.
pub fn build_in(command: Command, dir: &Path) -> Command {
    command.own("--target-dir", dir).env(BUILD_DIR_VAR, dir)
}

/// The environment for cargo-mutants, which copies the tree once per job:
/// relative, so each copy builds inside itself.
pub fn per_copy_env() -> [(OsString, OsString); 2] {
    ["CARGO_TARGET_DIR", BUILD_DIR_VAR].map(|k| (k.into(), "target".into()))
}
