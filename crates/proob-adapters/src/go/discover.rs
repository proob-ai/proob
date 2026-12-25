//! Discovery: every `.go` file under the adapter root is scanned for tokens,
//! leaving out the files and directories Go itself ignores, and
//! `node_modules/`. The binding set is every `_test.go` file of the test's
//! directory: Go compiles them together, so a helper, a generator or a
//! `TestMain` in any of them can change what the test means. A file a build
//! constraint leaves out is a member too, since another platform builds it.
use crate::go::scan::scan;
use crate::go::{GoAdapter, check_ref};
use crate::python::discover::entries;
use crate::rust::discover::hash_of;
use crate::{AdapterError, Binding, Location, TokenProblem};
use proob_core::types::Kind;
use std::path::{Path, PathBuf};

const TEST_SUFFIX: &str = "_test.go";

fn skip_dir(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    name.starts_with(['.', '_']) || ["vendor", "testdata", "node_modules"].contains(&name) || path.is_symlink()
}

pub fn bindings(adapter: &GoAdapter, repo: &Path) -> Result<Vec<Binding>, AdapterError> {
    let root = adapter.root_in(repo);
    let mut files = Vec::new();
    walk(&root, &mut files)?;
    let mut bindings = Vec::new();
    for file in files {
        let text = std::fs::read(&file).map_err(|e| AdapterError::Io { path: file.clone(), message: e.to_string() })?;
        let rel = file.strip_prefix(&root).unwrap_or(&file);
        for token in scan(&String::from_utf8_lossy(&text)) {
            let at = Location { path: adapter.repo_relative(rel), line: token.line };
            let in_test_file = is_test_file(&file);
            let bound = token.bound.and_then(|b| if in_test_file { Ok(b) } else { Err(TokenProblem::NotAGoTestFile) });
            let bound = bound.map_err(|problem| AdapterError::Token { at: at.clone(), problem })?;
            let files = binding_files(adapter, &root, rel)?;
            let binding_hash = hash_of(repo, &files)?;
            bindings.push(Binding {
                id: bound.id,
                kind: Kind::Test,
                check_ref: check_ref(rel, &bound.function),
                files,
                binding_hash,
                token: at,
            });
        }
    }
    bindings.sort_by(|a, b| (&a.token.path, a.token.line).cmp(&(&b.token.path, b.token.line)));
    Ok(bindings)
}

/// Go ignores a name that starts with `.` or `_`: an editor's lock link, a parked file.
fn is_go_file(path: &Path) -> bool {
    path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(".go") && !n.starts_with(['.', '_']))
}

fn is_test_file(path: &Path) -> bool {
    is_go_file(path) && path.to_str().is_some_and(|p| p.ends_with(TEST_SUFFIX))
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), AdapterError> {
    for path in entries(dir)? {
        if path.is_dir() {
            if !skip_dir(&path) {
                walk(&path, out)?;
            }
        } else if is_go_file(&path) {
            out.push(path);
        }
    }
    Ok(())
}

/// Every test file beside `rel`, repo-relative, sorted.
fn binding_files(adapter: &GoAdapter, root: &Path, rel: &Path) -> Result<Vec<PathBuf>, AdapterError> {
    let dir = rel.parent().unwrap_or(Path::new(""));
    let mut files: Vec<PathBuf> = entries(&root.join(dir))?
        .iter()
        .filter(|p| is_test_file(p) && p.is_file())
        .filter_map(|p| p.file_name())
        .map(|name| adapter.repo_relative(&dir.join(name)))
        .collect();
    files.sort();
    Ok(files)
}
