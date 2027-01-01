//! proob's adapters: the kind-indexed contract between the CLI and a
//! language's own tools, and its implementations.
//!
//! An adapter does three things and nothing else. `discover` finds the checks
//! that carry a `proob:<ULID>` binding token and computes each check's binding
//! set, the files whose content gives the check its meaning. `check` runs the
//! kind's primary check for one binding with a seed and a budget the adapter
//! chose. `score` runs the kind's strength measure with only the bound check,
//! against mutants inside the property's scope files. Every result is a value
//! of a closed type: an adapter maps a runner's output to one of them and
//! records the tool versions, and never interprets what the value means for
//! a verdict. That interpretation is the verified core's, through the facts
//! the CLI builds from these values.
//!
//! Adapters never build a shell string. A child process is started only
//! through `argv::Command`, whose arguments are fixed literals the adapter
//! wrote, adapter-owned paths, or `argv::Checked` values that passed a
//! closed grammar first (`argv.rs` is the one place both are built).
//!
//! The Rust adapter (`rust`), the Verus adapter (`verus`), the Kani adapter
//! (`kani`), the Python adapter (`python`), the TLA+ adapter (`tla`), and the
//! Go adapter (`go`, check only) are here. A language without an adapter yet would be left out by
//! `adapters_for`, so every property in such a repository renders `Not
//! checked (no adapter)` rather than failing or faking.
pub mod argv;
pub mod go;
pub mod kani;
pub mod label;
pub mod mutation;
pub mod python;
pub mod rust;
pub mod target;
pub mod tla;
pub mod used;
pub mod verus;

use proob_core::types::Kind;
pub use proob_facts::config::Language;
use proob_facts::config::{Adapter as AdapterConfig, Config, Witness as WitnessName};
use proob_facts::evidence::NO_INPUTS;
use proob_facts::parsers::cargo_mutants::Listed;
use proob_facts::ulid::{self, UlidError};
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------------------
// Values
// ---------------------------------------------------------------------------

/// A number of generated cases of a property-based test.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Budget(pub u32);

impl Budget {
    /// proptest's own default, so an unconfigured run matches a plain `cargo test`.
    pub const DEFAULT: Budget = Budget(256);
}

/// The masked source of the test whose token is on 1-based `line`: its
/// attributes, its signature and its body, to the brace that closes it.
pub(crate) fn declaration(masked: &str, line: usize) -> &str {
    let below = &masked[masked.split_inclusive('\n').take(line).map(str::len).sum()..];
    let mut depth = 0usize;
    for (i, c) in below.char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        if c == '}' && depth == 0 {
            return &below[..=i];
        }
    }
    below
}

/// Why a pass without generated inputs is none, for a test that calls `library`.
pub(crate) fn no_inputs(test: &str, library: &str) -> CheckOutcome {
    CheckOutcome::Errored {
        reason: format!(
            "{NO_INPUTS}; bound test `{test}` calls {library}, but it ended before {library} tried any input, for example because a setting was missing or a table was empty: run it where it does generate inputs, or let it fail instead of returning early"
        ),
    }
}

/// How many cases a check runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cases {
    /// The test's own count, and never fewer than this: a run nobody gave a budget.
    AtLeast(Budget),
    /// This count, whatever the test sets: a person's `--budget`.
    Exactly(Budget),
}

/// What an adapter knows of the cases a passing test ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Count {
    Cases(Budget),
    /// The test sets its own count, and it could not be read.
    Unread,
    /// The test never started its property-testing library, so there is nothing to count.
    NoCases,
}

/// The RNG seed the adapter hands the runner, and that replays the run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Seed(pub u64);

impl Seed {
    /// The fixed seed a score runs under: a function of the property id, so
    /// the same property scores the same way on every machine.
    pub fn for_scoring(id: u128) -> Seed {
        Seed((id as u64) ^ ((id >> 64) as u64))
    }
}

/// `path` spelled with forward slashes, as git, the scope globs and the hash
/// preimages spell it: `join` and `strip_prefix` write the operating system's
/// separator. Every root- or repo-relative path an adapter reports passes
/// through here. Only Windows' own separator is replaced: elsewhere `\` is a
/// character of a file's name, and stays for `Checked::path` to refuse.
pub fn slashed(path: &Path) -> PathBuf {
    path.to_str().map_or_else(|| path.to_path_buf(), |p| PathBuf::from(p.replace(std::path::MAIN_SEPARATOR, "/")))
}

/// Where a binding token was found, repo-relative.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    pub path: PathBuf,
    pub line: usize,
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.path.display(), self.line)
    }
}

/// A check bound to a property.
///
/// `check_ref` is the adapter's own name for the check (for Rust, nextest's
/// `<binary id> <test path>`); `files` is the binding set, repo-relative,
/// sorted, deduplicated; `binding_hash` is `proob-binding-v1` over the
/// normalised content of those files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub id: u128,
    pub kind: Kind,
    pub check_ref: String,
    pub files: Vec<PathBuf>,
    pub binding_hash: [u8; 32],
    pub token: Location,
}

/// How much of a counterexample leaves the adapter (`witness` in config).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WitnessPolicy {
    Full,
    SeedOnly,
}

impl From<WitnessName> for WitnessPolicy {
    fn from(w: WitnessName) -> Self {
        match w {
            WitnessName::Full => WitnessPolicy::Full,
            WitnessName::SeedOnly => WitnessPolicy::SeedOnly,
        }
    }
}

/// The longest witness text an adapter records, in bytes.
pub const WITNESS_CAP: usize = 2048;

/// A counterexample as the policy lets it leave the adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Witness {
    /// The shrunk failing input and the reason, capped at `WITNESS_CAP`.
    Full(String),
    /// Withheld by policy; the seed replays it.
    SeedOnly,
}

impl Witness {
    pub fn new(policy: WitnessPolicy, text: &str) -> Witness {
        match policy {
            WitnessPolicy::Full => Witness::Full(cap(text, WITNESS_CAP)),
            WitnessPolicy::SeedOnly => Witness::SeedOnly,
        }
    }

    /// The text a record carries.
    pub fn render(&self) -> String {
        match self {
            Witness::Full(text) => text.clone(),
            Witness::SeedOnly => {
                "(witness withheld by policy witness = \"seed_only\"; replay with the seed)".to_string()
            }
        }
    }
}

/// An exit status for a message: the code, or `a signal` when there is none.
pub fn exit_text(code: Option<i32>) -> String {
    code.map_or_else(|| "a signal".to_string(), |c| format!("code {c}"))
}

/// `text` cut to at most `max` bytes on a character boundary, marked when cut.
pub fn cap(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut end = max.saturating_sub(1);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckOutcome {
    NoCounterexample {
        ran: Count,
        replay: Seed,
    },
    Counterexample {
        witness: Witness,
        /// The count in force, which `--budget` needs to replay.
        count: Count,
        replay: Seed,
    },
    /// A proof: the verifier accepted the bound item; the measure says what
    /// the acceptance was bounded by.
    Verified {
        measure: ProofMeasure,
    },
    /// A proof: the verifier rejected the crate; the diagnostics say where.
    ProofFailed {
        diagnostics: String,
    },
    /// A model: the model checker explored every reachable state of the
    /// spec under its constants and the bound property held in all of them.
    NoViolation,
    /// A model: the bound property fails; the trace's states or, past
    /// `WITNESS_CAP`, the first and as many of the last as fit.
    Violation {
        trace: String,
    },
    Errored {
        reason: String,
    },
}

/// What bounds a proof, by verifier: closed, so a proof without one cannot be
/// built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProofMeasure {
    /// Verus: the SMT resource limit the crate verified under.
    Verus { rlimit: u32 },
    /// Kani: the checks the harness passed, within its bounds.
    Kani { checks: u32 },
}

/// Tool name and version, as the adapter probed them.
pub type ToolVersions = Vec<(String, String)>;

/// Whether an adapter's check and score can start on this machine (`proob doctor`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Readiness {
    /// Every tool found, at a version the adapter accepts.
    Ready(ToolVersions),
    /// The first tool missing or refused, with how to install it, and what was learnt before it.
    Missing { reason: String, versions: ToolVersions },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub outcome: CheckOutcome,
    pub tool_versions: ToolVersions,
    /// The checks the model lists that this check did not run (TLA+: the
    /// cfg's other invariants and properties); for text output only, never
    /// evidence.
    pub unchecked: Vec<String>,
}

/// What one listed mutant came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MutantStatus {
    Killed,
    Survived,
    Timeout,
    Unviable,
    /// In scope beyond the run's cap (`max_mutants`), and not run.
    Unsampled,
}

/// One mutant of a score, with what its tool says of it and no more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MutantReport {
    /// The tool's own name for it.
    pub name: String,
    /// Relative to the repository's root, whatever the adapter's `root`.
    pub file: String,
    /// The function, `Class.method`, or TLA+ definition it is in.
    pub symbol: Option<String>,
    /// 1-based, as `column`.
    pub line: Option<usize>,
    pub column: Option<usize>,
    pub edit: Option<String>,
    pub status: MutantStatus,
    /// What the tool said where `status` folds it into a broader one.
    pub detail: Option<String>,
}

impl MutantReport {
    /// A mutant cargo-mutants listed under the adapter's `root`.
    pub(crate) fn listed(root: &Path, m: &Listed, status: MutantStatus) -> MutantReport {
        MutantReport {
            name: m.name.clone(),
            file: repo_path(root, &m.file),
            symbol: m.function.clone(),
            line: Some(m.line),
            column: Some(m.column),
            edit: Some(m.edit.clone()),
            status,
            detail: None,
        }
    }
}

/// How many mutants ended in each status. `unsampled` are in no other count.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tally {
    pub killed: u32,
    pub survived: u32,
    pub timeout: u32,
    pub unviable: u32,
    pub unsampled: u32,
}

pub fn tally(mutants: &[MutantReport]) -> Tally {
    mutants.iter().fold(Tally::default(), |t, m| match m.status {
        MutantStatus::Killed => Tally { killed: t.killed + 1, ..t },
        MutantStatus::Survived => Tally { survived: t.survived + 1, ..t },
        MutantStatus::Timeout => Tally { timeout: t.timeout + 1, ..t },
        MutantStatus::Unviable => Tally { unviable: t.unviable + 1, ..t },
        MutantStatus::Unsampled => Tally { unsampled: t.unsampled + 1, ..t },
    })
}

/// `file`, relative to an adapter's `root`, as a `/`-separated path from the repository's root.
pub(crate) fn repo_path(root: &Path, file: &str) -> String {
    let path = root.join(file);
    let parts = path.components().filter_map(|c| match c {
        std::path::Component::Normal(part) => Some(part.to_string_lossy()),
        _ => None,
    });
    parts.collect::<Vec<_>>().join("/")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScoreOutcome {
    /// Every mutant listed in scope, run or not, in the tool's order. The
    /// counts are `tally`'s, so they cannot disagree with the list.
    Scored {
        mutants: Vec<MutantReport>,
    },
    NoMutants,
    Errored {
        reason: String,
    },
}

impl ScoreOutcome {
    /// The counts of a score; `None` when nothing was scored.
    pub fn tally(&self) -> Option<Tally> {
        match self {
            ScoreOutcome::Scored { mutants } => Some(tally(mutants)),
            ScoreOutcome::NoMutants | ScoreOutcome::Errored { .. } => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Score {
    pub outcome: ScoreOutcome,
    pub tool_versions: ToolVersions,
    /// How many mutants ran at once and why, when the tool runs them in
    /// parallel; for text output only, never evidence.
    pub jobs: Option<mutation::Jobs>,
}

// ---------------------------------------------------------------------------
// Errors: the adapter could not even attempt the operation
// ---------------------------------------------------------------------------

/// Why a `// proob:…` line binds nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenProblem {
    /// What follows `proob:` is not one ULID (a version suffix, a truncation).
    NotUlid { text: String, error: UlidError },
    /// A comment between the token and the test it would bind declares another test: the token's own, commented out.
    CommentedOut { removed: String, next: String },
    /// No `fn` follows the token before the next item.
    NoFunction,
    /// A `fn` follows, but no `#[test]` (or `#[…::test]`, `#[proptest]`) is between.
    NotATest { function: String },
    /// No `fn` follows the token inside a `verus!` block before the next item.
    NoVerusItem,
    /// A `fn` follows, but outside every `verus!` block, where Verus verifies nothing.
    OutsideVerus { function: String },
    /// Python: no `def` follows the token before the next statement.
    NoDef,
    /// Python: a `def` follows, but its name does not start with `test`, so pytest collects nothing.
    NotATestDef { function: String },
    /// Python: the `def` is indented (a method, or a nested function); only module-level tests are bound.
    NestedDef { function: String },
    /// Python: the function's name is not an ASCII identifier, which a node id argument cannot carry.
    NonAsciiName { function: String },
    /// Python: the token is in a file pytest does not collect (`test_*.py`, `*_test.py`).
    NotATestFile,
    /// Go: no `func` follows the token before the next declaration.
    NoGoFunction,
    /// Go: a `func` follows that `go test` does not run as a test, or proob cannot name.
    NotAGoTest { function: String, why: &'static str },
    /// Go: the token is in a file `go test` does not read tests from.
    NotAGoTestFile,
    /// TLA+: no definition without parameters (`Name == …`) follows the token.
    NoTlaDefinition,
    /// TLA+: the module has no `.cfg` of the same base name beside it.
    NoTlaConfig { config: String },
}

/// A symbolic link that nothing can be opened through: a score's copy leaves it out.
pub(crate) fn dead_link(path: &Path) -> bool {
    path.is_symlink() && std::fs::metadata(path).is_err()
}

/// A source file as the scanners read it. Labels are ASCII, so bytes that are
/// not UTF-8 become U+FFFD and hide none; a byte order mark would hide one on
/// line 1. For scanning only: hashes are over the file's bytes, and text that
/// is written back must be read strictly.
pub(crate) fn read_source(path: &Path) -> Result<String, AdapterError> {
    let bytes =
        std::fs::read(path).map_err(|e| AdapterError::Io { path: path.to_path_buf(), message: e.to_string() })?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(text.strip_prefix('\u{feff}').unwrap_or(&text).to_string())
}

/// The problem of a token that would bind `next` although the first test
/// declared in the comments between them (0-based lines) is another one.
/// `declares` names the test a line of source declares. An old version of `next` itself
/// is no problem: the token still binds the test it was written for.
pub(crate) fn commented_out(
    text: &str,
    masked: &str,
    between: std::ops::Range<usize>,
    next: &str,
    declares: impl Fn(&str) -> Option<String>,
) -> Option<TokenProblem> {
    text.lines()
        .zip(masked.lines())
        .take(between.end)
        .skip(between.start)
        .filter(|(_, code)| !code.contains(char::is_alphanumeric))
        .find_map(|(orig, _)| declares(orig.trim_start_matches(|c: char| c.is_whitespace() || "/*!#\\".contains(c))))
        .filter(|removed| removed != next)
        .map(|removed| TokenProblem::CommentedOut { removed, next: next.to_string() })
}

impl fmt::Display for TokenProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TokenProblem::NotUlid { text, error } => {
                write!(f, "binding token `proob:{text}` is not `proob:<ULID>`: {error}")
            }
            TokenProblem::CommentedOut { removed, next } => write!(
                f,
                "binding token belongs to `{removed}`, which is commented out, and would bind `{next}` instead: remove the token together with `{removed}`, or move it to the line directly above the test that checks the property"
            ),
            TokenProblem::NoFunction => {
                write!(f, "binding token binds nothing: write it on the line directly above a `#[test]` fn")
            }
            TokenProblem::NotATest { function } => {
                write!(f, "binding token sits above `fn {function}`, which is not a `#[test]`")
            }
            TokenProblem::NoVerusItem => write!(
                f,
                "binding token binds nothing: write it on the line directly above a `fn`, `proof fn`, or `spec fn` inside a `verus!` block"
            ),
            TokenProblem::OutsideVerus { function } => {
                write!(
                    f,
                    "binding token sits above `fn {function}`, which is outside every `verus!` block; Verus verifies nothing there"
                )
            }
            TokenProblem::NoDef => {
                write!(
                    f,
                    "binding token binds nothing: write it on the line directly above a module-level `def test_…` (above its decorators)"
                )
            }
            TokenProblem::NotATestDef { function } => {
                write!(
                    f,
                    "binding token sits above `def {function}`, which pytest does not collect (test functions start with `test`)"
                )
            }
            TokenProblem::NestedDef { function } => write!(
                f,
                "binding token sits above `def {function}`, which is indented inside a class or function; bind a module-level test function (methods are not supported)"
            ),
            TokenProblem::NonAsciiName { function } => {
                write!(
                    f,
                    "binding token sits above `def {function}`, whose name is not an ASCII identifier; a node id argument cannot carry it"
                )
            }
            TokenProblem::NotATestFile => {
                write!(
                    f,
                    "binding token is in a file pytest does not collect; test files are named `test_*.py` or `*_test.py`"
                )
            }
            TokenProblem::NoGoFunction => write!(
                f,
                "binding token binds nothing: write it on the line directly above a `func TestXxx(t *testing.T)`"
            ),
            TokenProblem::NotAGoTest { function, why } => {
                write!(f, "binding token sits above `func {function}`, which is not a test proob can bind: {why}")
            }
            TokenProblem::NotAGoTestFile => {
                write!(f, "binding token is in a file `go test` reads no tests from; test files are named `*_test.go`")
            }
            TokenProblem::NoTlaDefinition => write!(
                f,
                "binding token binds nothing: write `\\* proob:<ULID>` on the line directly above the definition of the invariant or property it checks (`Name == …`, no parameters)"
            ),
            TokenProblem::NoTlaConfig { config } => {
                write!(f, "binding token is in a module without its model: TLC needs `{config}` beside it")
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdapterError {
    Io {
        path: PathBuf,
        message: String,
    },
    Manifest {
        path: PathBuf,
        message: String,
    },
    Token {
        at: Location,
        problem: TokenProblem,
    },
    /// Two tests carry the same property's token.
    Duplicate {
        id: String,
        first: Location,
        second: Location,
    },
    /// The binding was not produced by this adapter, or names something it
    /// cannot pass to a tool safely.
    Binding {
        check_ref: String,
        message: String,
    },
    /// A value that would reach a tool failed the grammar.
    Unsafe {
        value: String,
        rule: String,
    },
    Temp {
        message: String,
    },
    /// This proob does not measure the strength of this language's checks yet.
    Unmeasured {
        language: Language,
    },
}

impl fmt::Display for AdapterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AdapterError::Io { path, message } => write!(f, "{}: {message}", path.display()),
            AdapterError::Manifest { path, message } => write!(f, "{}: {message}", path.display()),
            AdapterError::Token { at, problem } => write!(f, "{at}: {problem}"),
            AdapterError::Duplicate { id, first, second } => {
                write!(
                    f,
                    "{second}: binding token `proob:{id}` is already bound at {first}; a property binds one check"
                )
            }
            AdapterError::Binding { check_ref, message } => write!(f, "binding `{check_ref}`: {message}"),
            AdapterError::Unsafe { value, rule } => write!(f, "`{value}` cannot be passed to a tool: {rule}"),
            AdapterError::Unmeasured { language } => write!(
                f,
                "this proob does not measure strength for {} yet; the property stays at strength pending",
                language_name(*language)
            ),
            AdapterError::Temp { message } => write!(f, "cannot create a temporary directory: {message}"),
        }
    }
}

impl std::error::Error for AdapterError {}

// ---------------------------------------------------------------------------
// The contract
// ---------------------------------------------------------------------------

/// A token an adapter saw and cannot bind because of where it is: a
/// `// proob:<ULID>` above a `verus!` item in a crate that is not verified.
/// Unless another adapter binds the id, the property renders `Not checked
/// (no adapter)`, and `reason` says what would cover it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Uncovered {
    pub id: u128,
    pub token: Location,
    pub reason: String,
}

/// What discovery found in a tree: the checks it could read, and what it could not.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Discovery {
    /// Sorted by place, unless a problem ended the scan.
    pub bindings: Vec<Binding>,
    /// In the order found. Any but `Token` and `Duplicate` hides what else is there.
    pub problems: Vec<AdapterError>,
}

impl Discovery {
    /// The checks, or the first problem: what every caller wants that must not miss one.
    pub fn complete(self) -> Result<Vec<Binding>, AdapterError> {
        self.problems.into_iter().next().map_or(Ok(self.bindings), Err)
    }
}

pub trait Adapter {
    fn language(&self) -> Language;
    /// Adds every check under the adapter's root that carries a token to
    /// `found`, with its binding set, sorted by place, and every token that
    /// binds nothing as a problem; an error ends the scan.
    fn scan(&self, repo: &Path, found: &mut Discovery) -> Result<(), AdapterError>;
    /// What `scan` finds; the error that ended it is the last problem. Two checks for one property are both here.
    fn scanned(&self, repo: &Path) -> Discovery {
        let mut found = Discovery::default();
        if let Err(e) = self.scan(repo, &mut found) {
            found.problems.push(e);
        }
        found
    }
    /// `scanned`, with a second check for one property as a problem.
    fn read(&self, repo: &Path) -> Discovery {
        let mut found = self.scanned(repo);
        found.problems.extend(duplicates(&found.bindings));
        found
    }
    /// Every check; the first problem is an error. Two for one property are both here.
    fn bindings(&self, repo: &Path) -> Result<Vec<Binding>, AdapterError> {
        self.scanned(repo).complete()
    }
    /// `bindings`, refusing a second check for one property.
    fn discover(&self, repo: &Path) -> Result<Vec<Binding>, AdapterError> {
        self.read(repo).complete()
    }
    /// The kind's primary check for one binding, under the adapter's seed and count.
    fn check(&self, repo: &Path, binding: &Binding, cases: Cases, seed: Seed) -> Result<Check, AdapterError>;
    /// The kind's strength measure: only the bound check, against mutants in `scope_files`.
    fn score(&self, repo: &Path, binding: &Binding, scope_files: &[PathBuf]) -> Result<Score, AdapterError>;
    /// Tokens under the root this adapter saw and binds nothing to, with why.
    fn uncovered(&self, _repo: &Path) -> Result<Vec<Uncovered>, AdapterError> {
        Ok(Vec::new())
    }
    /// The tools `check` and `score` need, located and version-probed; nothing is installed.
    fn readiness(&self, repo: &Path) -> Readiness;
}

fn duplicates(bindings: &[Binding]) -> Vec<AdapterError> {
    let mut seen: BTreeMap<u128, &Location> = BTreeMap::new();
    bindings
        .iter()
        .filter_map(|b| {
            seen.insert(b.id, &b.token).map(|first| AdapterError::Duplicate {
                id: ulid::encode(b.id),
                first: first.clone(),
                second: b.token.clone(),
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------
// The registry
// ---------------------------------------------------------------------------

/// Whether a language has an adapter in this proob.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability {
    Available,
    /// Not yet: the unit that brings it.
    Planned(&'static str),
}

pub fn availability(language: Language) -> Availability {
    match language {
        Language::Rust | Language::Verus | Language::Python | Language::Kani | Language::Tla | Language::Go => {
            Availability::Available
        }
    }
}

pub fn language_name(l: Language) -> &'static str {
    match l {
        Language::Rust => "rust",
        Language::Verus => "verus",
        Language::Python => "python",
        Language::Tla => "tla",
        Language::Kani => "kani",
        Language::Go => "go",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegistryError {
    UnsupportedRunner {
        language: Language,
        runner: String,
        expected: &'static str,
    },
    UnsupportedMutationTool {
        language: Language,
        tool: String,
        expected: &'static str,
    },
    /// An adapter option this language's adapter does not take, or a value it cannot take.
    UnsupportedOption {
        language: Language,
        option: &'static str,
        message: &'static str,
    },
    UnsafeRoot {
        root: String,
        rule: String,
    },
}

impl fmt::Display for RegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RegistryError::UnsupportedRunner { language, runner, expected } => write!(
                f,
                "proob/config.toml: adapter {}: runner `{runner}` is not supported; use `{expected}`",
                language_name(*language)
            ),
            RegistryError::UnsupportedMutationTool { language, tool, expected } => write!(
                f,
                "proob/config.toml: adapter {}: mutation_tool `{tool}` is not supported; use `{expected}`",
                language_name(*language)
            ),
            RegistryError::UnsupportedOption { language, option, message } => {
                write!(f, "proob/config.toml: adapter {}: `{option}` {message}", language_name(*language))
            }
            RegistryError::UnsafeRoot { root, rule } => {
                write!(f, "proob/config.toml: adapter root `{root}` is not a root-relative path: {rule}")
            }
        }
    }
}

impl std::error::Error for RegistryError {}

/// The adapters a config lists and this proob has, in config order. A
/// language without an adapter yet is left out (`availability` says which);
/// a listed runner or mutation tool the adapter does not drive is an error.
pub fn adapters_for(config: &Config) -> Result<Vec<Box<dyn Adapter>>, RegistryError> {
    config.adapters.iter().filter_map(|a| adapter_for(a, config.witness.into()).transpose()).collect()
}

/// One `[[adapters]]` entry's adapter; `None` when this proob has none for its language.
pub fn adapter_for(a: &AdapterConfig, witness: WitnessPolicy) -> Result<Option<Box<dyn Adapter>>, RegistryError> {
    let root = argv::Checked::path(Path::new(&a.root))
        .map_err(|rule| RegistryError::UnsafeRoot { root: a.root.clone(), rule })?;
    if !matches!(a.language, Language::Rust | Language::Kani) && a.sets_cargo_features() {
        return Err(RegistryError::UnsupportedOption {
            language: a.language,
            option: "features",
            message: "(and `all_features`, `no_default_features`) are cargo options: only a rust or kani adapter takes them",
        });
    }
    match a.language {
        Language::Rust => {
            rust::RustAdapter::configured(a, root, witness).map(|r| Some(Box::new(r) as Box<dyn Adapter>))
        }
        Language::Verus => verus::VerusAdapter::configured(a, root).map(|v| Some(Box::new(v) as Box<dyn Adapter>)),
        Language::Python => {
            python::PythonAdapter::configured(a, root, witness).map(|p| Some(Box::new(p) as Box<dyn Adapter>))
        }
        Language::Go => go::GoAdapter::configured(a, root, witness).map(|g| Some(Box::new(g) as Box<dyn Adapter>)),
        Language::Kani => kani::KaniAdapter::configured(a, root).map(|k| Some(Box::new(k) as Box<dyn Adapter>)),
        Language::Tla => tla::TlaAdapter::configured(a, root).map(|t| Some(Box::new(t) as Box<dyn Adapter>)),
    }
}
