//! Where a `// proob:<ULID>` label sits, held against the place a tool gives
//! for what it ran. Kani and Verus pick a proof by name, and another of that
//! name stands in when the labelled one is not compiled (a `cfg`, a `mod` line
//! with another `path`). The place tells two of a name apart. It does not tell
//! one from itself built a second time around other code, in another crate or
//! module: a Kani run builds only the label's crate (`kani::check::Built`),
//! and for Verus the module must match too.
use crate::Location;
use crate::argv::Command;
use crate::rust::tools::find_on_path;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

const LOCATE_TIMEOUT: Duration = Duration::from_secs(120);

pub struct Label<'a> {
    /// The labelled file in the tree the run built.
    pub file: PathBuf,
    /// The label's place as the user knows it.
    pub shown: &'a Location,
}

impl Label<'_> {
    pub fn text(&self) -> Result<String, String> {
        std::fs::read_to_string(&self.file).map_err(|e| format!("{}: {e}", self.file.display()))
    }

    /// Whether a file name a tool printed is the labelled file. rustc names a
    /// file from the workspace root, wherever under it the run started
    /// (`root`); Kani makes an absolute name relative to `root`.
    pub fn is_file(
        &self,
        root: &Path,
        tool_env: &[(OsString, OsString)],
    ) -> Result<impl Fn(&str) -> bool + use<>, String> {
        let file = self.file.canonicalize().map_err(|e| format!("{}: {e}", self.file.display()))?;
        let bases = [workspace_root(root, tool_env)?, root.to_path_buf()];
        Ok(move |name: &str| {
            let mut found = bases.iter().filter_map(|base| base.join(name).canonicalize().ok()).peekable();
            found.peek().is_some() && found.all(|f| f == file)
        })
    }
}

/// `cargo locate-project --workspace`: the directory cargo runs rustc in.
fn workspace_root(root: &Path, tool_env: &[(OsString, OsString)]) -> Result<PathBuf, String> {
    let cargo = find_on_path("cargo", tool_env).ok_or("no `cargo` on PATH")?;
    let out = Command::new(cargo, LOCATE_TIMEOUT)
        .arg("locate-project")
        .arg("--workspace")
        .arg("--message-format")
        .arg("plain")
        .cwd(root)
        .envs(tool_env)
        .run()
        .map_err(|e| e.to_string())?;
    let manifest = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    match manifest.parent() {
        Some(dir) if out.success() => Ok(dir.to_path_buf()),
        _ => Err(format!("cargo locate-project: {}", String::from_utf8_lossy(&out.stderr).trim())),
    }
}
