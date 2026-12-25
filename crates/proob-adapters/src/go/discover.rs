//! Discovery: every `.go` file under the adapter root is scanned for tokens,
//! leaving out the files and directories Go itself ignores, and
//! `node_modules/`. The binding set is the labelled file and the `_test.go`
//! files beside it that can change what the test does (`members`). A build
//! constraint is not read: a file it leaves out here is built elsewhere.
use crate::go::members::{GoFile, members};
use crate::go::scan::scan;
use crate::go::{GoAdapter, check_ref};
use crate::python::discover::entries;
use crate::rust::discover::hash_of;
use crate::{AdapterError, Binding, Location, TokenProblem};
use proob_core::types::Kind;
use std::collections::BTreeMap;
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
    let mut directories: BTreeMap<PathBuf, Directory> = BTreeMap::new();
    for file in files {
        let text = read(&file)?;
        let rel = file.strip_prefix(&root).unwrap_or(&file);
        for token in scan(&text) {
            let at = Location { path: adapter.repo_relative(rel), line: token.line };
            let in_test_file = is_test_file(&file);
            let bound = token.bound.and_then(|b| if in_test_file { Ok(b) } else { Err(TokenProblem::NotAGoTestFile) });
            let bound = bound.map_err(|problem| AdapterError::Token { at: at.clone(), problem })?;
            let dir = rel.parent().unwrap_or(Path::new(""));
            if !directories.contains_key(dir) {
                directories.insert(dir.to_path_buf(), Directory::read(&root.join(dir))?);
            }
            let files: Vec<PathBuf> =
                directories[dir].members(rel).iter().map(|name| adapter.repo_relative(&dir.join(name))).collect();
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

fn read(path: &Path) -> Result<String, AdapterError> {
    let bytes =
        std::fs::read(path).map_err(|e| AdapterError::Io { path: path.to_path_buf(), message: e.to_string() })?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The Go files of one directory: its test files by name, and the code under test.
struct Directory {
    tests: Vec<(String, GoFile)>,
    code: Vec<GoFile>,
}

impl Directory {
    fn read(dir: &Path) -> Result<Directory, AdapterError> {
        let (mut tests, mut code) = (Vec::new(), Vec::new());
        for path in entries(dir)?.iter().filter(|p| is_go_file(p) && p.is_file()) {
            let file = GoFile::read(&read(path)?);
            match path.file_name().and_then(|n| n.to_str()) {
                Some(name) if is_test_file(path) => tests.push((name.to_string(), file)),
                _ => code.push(file),
            }
        }
        Ok(Directory { tests, code })
    }

    /// The binding set of a test in `file`, by name, sorted.
    fn members(&self, file: &Path) -> Vec<&str> {
        members(file.file_name().and_then(|n| n.to_str()).unwrap_or(""), &self.tests, &self.code)
    }
}
