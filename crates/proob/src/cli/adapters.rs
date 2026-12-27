//! Discovery through the adapter registry: the bindings that `status`,
//! `check`, `hash`, `validate`, and `run` read, and the "no adapter" answer
//! when `proob/config.toml` lists none this proob has.
//!
//! Discovery is a fact about the working tree, so it runs before GitHub is
//! consulted and its problems (a malformed token, two tests bound to one
//! property) stop a command with the file and line. Only two commands go on
//! past one, through `read`: `validate`, which reports them all, and `run` of
//! one named property, which warns of those that cannot be about it.
use crate::cli::backend::{self, Bindings};
use crate::cli::error::CliError;
use crate::cli::workspace::Workspace;
use proob_adapters::used::{self, Check};
use proob_adapters::{Adapter, AdapterError, Binding, Uncovered, adapters_for};
use proob_core::types::PropertyId;
use proob_effects::facts::GovernedSet;
use proob_effects::gather::BindingSet;
use proob_effects::git::Git;
use proob_facts::config::{Config, Language};
use proob_facts::ulid;
use std::collections::BTreeMap;
use std::path::Path;

/// The adapters a config names and this proob has.
pub fn registry(config: &Config) -> Result<Vec<Box<dyn Adapter>>, CliError> {
    adapters_for(config).map_err(|e| CliError::Usage(e.to_string()))
}

/// What discovery found: each bound property with the adapter that bound it.
pub struct Discovered {
    pub adapters: Vec<Box<dyn Adapter>>,
    pub by_id: BTreeMap<PropertyId, (usize, Binding)>,
    /// Tokens an adapter saw where no configured adapter checks, for ids no
    /// adapter bound: these properties render `Not checked (no adapter)`.
    pub uncovered: BTreeMap<PropertyId, Uncovered>,
}

impl Discovered {
    /// The binding sets as the pipeline reads them.
    pub fn bindings(&self) -> Bindings {
        let by_id: BTreeMap<PropertyId, BindingSet> = self
            .by_id
            .iter()
            .map(|(id, (_, b))| {
                (*id, BindingSet { files: b.files.iter().map(|f| f.to_string_lossy().into_owned()).collect() })
            })
            .collect();
        let governed = GovernedSet::new(by_id.values().flat_map(|b| b.files.iter().cloned()));
        Bindings { by_id, governed, no_adapter: self.uncovered.keys().copied().collect() }
    }

    pub fn binding(&self, id: PropertyId) -> Option<(&dyn Adapter, &Binding)> {
        self.by_id.get(&id).map(|(i, b)| (self.adapters[*i].as_ref(), b))
    }
}

/// Every binding under every configured adapter; `None` when the config
/// lists no adapter this proob has, so every property renders
/// `Not checked (no adapter)`.
pub fn discover(ws: &Workspace, config: &Config) -> Result<Option<Discovered>, CliError> {
    let Some((discovered, problems)) = read(ws, config)? else { return Ok(None) };
    problems.into_iter().next().map_or(Ok(Some(discovered)), |(_, e)| Err(adapter_error(e)))
}

/// A problem of discovery, with the language of the adapter that met it.
pub type Unread = (Language, AdapterError);

/// `discover`, with every problem beside what could be read. Of two checks
/// for one property only the first is in `by_id`.
pub fn read(ws: &Workspace, config: &Config) -> Result<Option<(Discovered, Vec<Unread>)>, CliError> {
    let adapters = registry(config)?;
    if adapters.is_empty() {
        return Ok(None);
    }
    let mut by_id: BTreeMap<PropertyId, (usize, Binding)> = BTreeMap::new();
    let mut problems: Vec<Unread> = Vec::new();
    for (i, adapter) in adapters.iter().enumerate() {
        let found = adapter.read(&ws.root);
        problems.extend(found.problems.into_iter().map(|e| (adapter.language(), e)));
        for b in found.bindings {
            match by_id.get(&b.id) {
                None => drop(by_id.insert(b.id, (i, b))),
                // Two of one adapter are among its own problems.
                Some((by, _)) if *by == i => {}
                Some((_, first)) => {
                    let (first, second) = (first.token.clone(), b.token);
                    problems
                        .push((adapter.language(), AdapterError::Duplicate { id: ulid::encode(b.id), first, second }));
                }
            }
        }
    }
    let mut uncovered: BTreeMap<PropertyId, Uncovered> = BTreeMap::new();
    for adapter in &adapters {
        match adapter.uncovered(&ws.root) {
            Ok(tokens) => tokens.into_iter().filter(|u| !by_id.contains_key(&u.id)).for_each(|u| {
                uncovered.entry(u.id).or_insert(u);
            }),
            Err(e) => problems.push((adapter.language(), e)),
        }
    }
    Ok(Some((Discovered { adapters, by_id, uncovered }, problems)))
}

/// The binding sets for the pipeline: the fixture's when a test supplies
/// them, else real discovery.
pub fn bindings(ws: &Workspace, config: &Config) -> Result<Option<Bindings>, CliError> {
    if backend::fixture_has_bindings() {
        return Ok(None);
    }
    Ok(discover(ws, config)?.map(|d| d.bindings()))
}

/// The checks of each property in a tree.
pub type Checks = BTreeMap<PropertyId, Vec<Check>>;

/// What a scan of a commit's tree for checks found.
pub struct Scan {
    /// The properties with a check, or why the adapters cannot scan the tree.
    pub bound: Result<Checks, String>,
    /// The links that lead out of the tree. A check behind one is not seen.
    pub left_out: Vec<String>,
}

/// Every check under `root`; two for one property are both here.
pub fn checks_in(root: &Path, config: &Config) -> Result<Checks, CliError> {
    let mut checks = Checks::new();
    for adapter in registry(config)? {
        for b in adapter.bindings(root).map_err(adapter_error)? {
            checks.entry(b.id).or_default().push(used::read(adapter.language(), root, &b));
        }
    }
    Ok(checks)
}

/// Scans the tree of `rev` under `config`. The tree is read from git into a temporary directory and only
/// scanned: nothing in it runs, and nothing outside it is read.
pub fn bound_at(git: &Git, rev: &str, config: &Config) -> Result<Scan, CliError> {
    let dir = tempfile::tempdir().map_err(|e| CliError::failed(format!("cannot create a temporary directory: {e}")))?;
    let left_out = git.export(rev, dir.path()).map_err(CliError::failed)?;
    // The temporary directory's name says nothing to a reader.
    let place = format!("{}/", dir.path().display());
    let bound = checks_in(dir.path(), config).map_err(|e| e.to_string().replace(&place, ""));
    Ok(Scan { bound, left_out })
}

pub fn adapter_error(e: AdapterError) -> CliError {
    match e {
        AdapterError::Token { at, problem } => {
            CliError::invalid(at.to_string(), format!("{problem}; run `proob validate`"))
        }
        AdapterError::Duplicate { id, first, second } => CliError::invalid(
            second.to_string(),
            format!("binding token `proob:{id}` is already bound at {first}; a property binds one check"),
        ),
        AdapterError::Unmeasured { .. } => CliError::Usage(e.to_string()),
        other => CliError::failed(format!("adapter: {other}")),
    }
}
