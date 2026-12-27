//! The Go adapter: rapid property tests (pgregory.net/rapid) through `go
//! test` for `check`, a source scan for `discover`. Strength is not measured
//! yet: `score` refuses, so a Go property stays at `strength pending`.
//!
//! # Binding convention
//!
//! ```text
//! // proob:01K8V5NQ4A0F3R7Y2M9D6P1XGA
//! func TestMergeKeepsEveryPoint(t *testing.T) {
//!     rapid.Check(t, func(t *rapid.T) { … })
//! }
//! ```
//!
//! A comment-only line holding exactly one token, above a top-level `func
//! TestXxx(t *testing.T)` of a `_test.go` file, with only blank lines and
//! comments between. The check reference is `<file>::<TestXxx>`, the file
//! relative to the adapter root. The binding set is that file and the other
//! `_test.go` files of its directory that can change what the test does
//! (`members`), plus rapid's saved examples for that test under
//! `testdata/rapid`. go.mod and go.sum are not members, as
//! `Cargo.lock` is not for Rust.
//!
//! # Running
//!
//! `check` says how, and `outcome_of` there lists what is not a pass. `go`
//! is the first on `PATH`. A `TestMain` that prints a false report deceives
//! `go test -json` itself; it is in the binding set, for a reviewer to see.
pub mod check;
pub mod discover;
pub mod members;
pub mod rapid;
pub mod scan;
pub mod tools;

use crate::argv::Checked;
use crate::{
    Adapter, AdapterError, Binding, Cases, Check, Discovery, Language, Readiness, RegistryError, Score, Seed,
    WitnessPolicy, slashed,
};
use proob_facts::config::Adapter as AdapterConfig;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub const RUNNER: &str = "go-test";
/// The config names a mutation tool for every adapter; Go has none yet.
pub const MUTATION_TOOL: &str = "none";

#[derive(Debug, Clone)]
pub struct GoAdapter {
    /// The adapter root, relative to the repository (`.` for the root itself).
    root: PathBuf,
    witness: WitnessPolicy,
    /// Variables set on every tool process. Empty in production.
    tool_env: Vec<(OsString, OsString)>,
}

impl GoAdapter {
    /// An adapter at `root` (repo-relative) with full witnesses.
    pub fn at(root: impl Into<PathBuf>) -> GoAdapter {
        GoAdapter { root: root.into(), witness: WitnessPolicy::Full, tool_env: Vec::new() }
    }

    /// A tool environment override, for tests.
    pub fn with_tool_env(self, tool_env: Vec<(OsString, OsString)>) -> GoAdapter {
        GoAdapter { tool_env, ..self }
    }

    /// From a config entry whose root already passed the path grammar.
    pub fn configured(a: &AdapterConfig, root: Checked, witness: WitnessPolicy) -> Result<GoAdapter, RegistryError> {
        let language = Language::Go;
        if a.runner != RUNNER {
            return Err(RegistryError::UnsupportedRunner { language, runner: a.runner.clone(), expected: RUNNER });
        }
        if a.mutation_tool != MUTATION_TOOL {
            let tool = a.mutation_tool.clone();
            return Err(RegistryError::UnsupportedMutationTool { language, tool, expected: MUTATION_TOOL });
        }
        let unmeasured = "is not taken: strength is not measured for Go yet";
        match (a.max_mutants, a.jobs) {
            (Some(_), _) => {
                Err(RegistryError::UnsupportedOption { language, option: "max_mutants", message: unmeasured })
            }
            (_, Some(_)) => Err(RegistryError::UnsupportedOption { language, option: "jobs", message: unmeasured }),
            _ => Ok(GoAdapter { root: PathBuf::from(root.as_str()), witness, tool_env: Vec::new() }),
        }
    }

    pub fn tool_env(&self) -> &[(OsString, OsString)] {
        &self.tool_env
    }

    pub fn witness(&self) -> WitnessPolicy {
        self.witness
    }

    /// The root as a directory on disk.
    pub fn root_in(&self, repo: &Path) -> PathBuf {
        if self.root == Path::new(".") { repo.to_path_buf() } else { repo.join(&self.root) }
    }

    /// A root-relative path made repo-relative.
    pub fn repo_relative(&self, under_root: &Path) -> PathBuf {
        if self.root == Path::new(".") { slashed(under_root) } else { slashed(&self.root.join(under_root)) }
    }
}

/// The parts of a Go check reference, each past its grammar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckRef {
    pub file: Checked,
    pub test: Checked,
}

impl CheckRef {
    pub fn text(&self) -> String {
        format!("{}::{}", self.file.as_str(), self.test.as_str())
    }
}

/// `<file>::<TestXxx>`.
pub fn check_ref(file: &Path, test: &str) -> String {
    format!("{}::{test}", slashed(file).display())
}

pub fn parse_check_ref(text: &str) -> Result<CheckRef, AdapterError> {
    let bad = |message: &str| AdapterError::Binding { check_ref: text.to_string(), message: message.to_string() };
    let (file, test) = text.rsplit_once("::").ok_or_else(|| bad("expected `<file>::<TestXxx>`"))?;
    let file = Checked::path(Path::new(file)).map_err(|e| bad(&format!("file: {e}")))?;
    let test = Checked::identifier(test).map_err(|e| bad(&format!("test: {e}")))?;
    Ok(CheckRef { file, test })
}

impl Adapter for GoAdapter {
    fn language(&self) -> Language {
        Language::Go
    }

    fn readiness(&self, repo: &Path) -> Readiness {
        match tools::resolve(&self.root_in(repo), self.tool_env()) {
            Ok(t) => Readiness::Ready(t.versions),
            Err(reason) => Readiness::Missing { reason, versions: Vec::new() },
        }
    }

    fn scan(&self, repo: &Path, found: &mut Discovery) -> Result<(), AdapterError> {
        discover::scan_into(self, repo, found)
    }

    fn check(&self, repo: &Path, binding: &Binding, cases: Cases, seed: Seed) -> Result<Check, AdapterError> {
        check::run(self, repo, binding, cases, seed)
    }

    fn score(&self, _repo: &Path, _binding: &Binding, _scope_files: &[PathBuf]) -> Result<Score, AdapterError> {
        Err(AdapterError::Unmeasured { language: Language::Go })
    }
}
