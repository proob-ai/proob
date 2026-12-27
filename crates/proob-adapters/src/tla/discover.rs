//! Discovery: every `.tla` file under the adapter root (skipping the
//! directories the Python adapter skips) is scanned for tokens, and each
//! bound definition gets the binding set of the module doc.
use crate::python::discover::files_with;
use crate::rust::discover::hash_of;
use crate::tla::scan::{Bound, imports, masked, tokens};
use crate::tla::{TlaAdapter, check_ref};
use crate::{AdapterError, Binding, Discovery, Location, TokenProblem, read_source};
use proob_core::types::Kind;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub fn scan_into(adapter: &TlaAdapter, repo: &Path, found: &mut Discovery) -> Result<(), AdapterError> {
    let root = adapter.root_in(repo);
    for rel in files_with(&root, "tla")? {
        for token in tokens(&read_source(&root.join(&rel))?) {
            let at = Location { path: adapter.repo_relative(&rel), line: token.line };
            match token.bound {
                Bound::Problem(problem) => found.problems.push(AdapterError::Token { at, problem }),
                Bound::Definition { id, name } => {
                    let set = match binding_set(&root, &rel, &at) {
                        Ok(set) => set,
                        Err(e) => {
                            found.problems.push(e);
                            continue;
                        }
                    };
                    let files = set.iter().map(|f| adapter.repo_relative(f)).collect::<Vec<_>>();
                    found.bindings.push(Binding {
                        id,
                        kind: Kind::Model,
                        check_ref: check_ref(&rel, &name),
                        binding_hash: hash_of(repo, &files)?,
                        files,
                        token: at,
                    });
                }
            }
        }
    }
    found.bindings.sort_by(|a, b| (&a.token.path, a.token.line).cmp(&(&b.token.path, b.token.line)));
    Ok(())
}

/// The module's `.cfg`, root-relative.
pub fn cfg_of(module: &Path) -> PathBuf {
    module.with_extension("cfg")
}

/// The module (root-relative), its `.cfg`, and the modules beside it that
/// it reaches through `EXTENDS` and `INSTANCE`, sorted. A missing `.cfg` is
/// the problem of the token `at`.
pub fn binding_set(root: &Path, module: &Path, at: &Location) -> Result<Vec<PathBuf>, AdapterError> {
    let cfg = cfg_of(module);
    if !root.join(&cfg).is_file() {
        let problem = TokenProblem::NoTlaConfig { config: cfg.display().to_string() };
        return Err(AdapterError::Token { at: at.clone(), problem });
    }
    Ok(modules(root, module, |_| Ok(()))?.into_iter().chain([cfg]).collect::<BTreeSet<_>>().into_iter().collect())
}

/// The module and every module beside it that it reaches, root-relative; each
/// passes `allowed` before it is read.
pub fn modules(
    root: &Path,
    module: &Path,
    allowed: impl Fn(&Path) -> Result<(), AdapterError>,
) -> Result<BTreeSet<PathBuf>, AdapterError> {
    let mut files = BTreeSet::new();
    let mut todo = vec![module.to_path_buf()];
    while let Some(m) = todo.pop() {
        if !files.insert(m.clone()) {
            continue;
        }
        allowed(&m)?;
        let text = read_source(&root.join(&m))?;
        let dir = m.parent().unwrap_or(Path::new(""));
        todo.extend(
            imports(&masked(&text))
                .iter()
                .map(|name| dir.join(format!("{name}.tla")))
                .filter(|p| root.join(p).is_file()),
        );
    }
    Ok(files)
}
