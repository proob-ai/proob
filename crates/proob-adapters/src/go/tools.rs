//! The Go tools: `go` from `PATH`, and what it says of the package before the
//! test runs. Go picks its own toolchain (`GOTOOLCHAIN`, the `toolchain` line
//! of go.mod) and may download it, as any go command in that directory does.
use crate::ToolVersions;
use crate::argv::Command;
use crate::go::rapid;
use crate::rust::tools::find_on_path;
use proob_facts::parsers::go_test::{GoModule, GoPackage, parse_module, parse_package};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Room for a toolchain or a module Go downloads first.
const PROBE_TIMEOUT: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tools {
    pub go: PathBuf,
    pub versions: ToolVersions,
}

/// `go` and the version that runs in `dir`, or why there is none.
pub fn resolve(dir: &Path, tool_env: &[(OsString, OsString)]) -> Result<Tools, String> {
    let go = find_on_path("go", tool_env).ok_or("go was not found on PATH: install Go (https://go.dev/doc/install)")?;
    let command = Command::new(&go, PROBE_TIMEOUT).arg("env").arg("GOVERSION");
    let version = stdout(command, dir, tool_env).map_err(|e| format!("go cannot run here: {e}"))?;
    let version = version.trim().trim_start_matches("go").to_string();
    Ok(Tools { go, versions: vec![("go".to_string(), version)] })
}

/// The package in `dir`: which of its test files this build takes in.
pub fn package(go: &Path, dir: &Path, tool_env: &[(OsString, OsString)]) -> Result<GoPackage, String> {
    let command = Command::new(go, PROBE_TIMEOUT).arg("list").arg("-e").arg("-json").arg(".");
    parse_package(&stdout(command, dir, tool_env)?).map_err(|e| format!("`go list` could not be read: {e}"))
}

/// The rapid the module in `dir` uses; `None` when it uses none.
pub fn rapid(go: &Path, dir: &Path, tool_env: &[(OsString, OsString)]) -> Option<GoModule> {
    let command = Command::new(go, PROBE_TIMEOUT).arg("list").arg("-m").arg("-e").arg("-json").arg(rapid::MODULE);
    parse_module(&stdout(command, dir, tool_env).ok()?)
}

fn stdout(command: Command, dir: &Path, tool_env: &[(OsString, OsString)]) -> Result<String, String> {
    let out = command.cwd(dir).envs(tool_env).run().map_err(|e| e.to_string())?;
    if out.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}
