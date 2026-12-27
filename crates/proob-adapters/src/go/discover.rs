//! Discovery: every `.go` file under the adapter root is scanned for tokens,
//! leaving out the files and directories Go itself ignores, and
//! `node_modules/`. The binding set is the labelled file and the `_test.go`
//! files beside it that can change what the test does (`members`), and rapid's
//! saved examples for that test under `testdata/rapid`. A build constraint is
//! not read: a file it leaves out here is built elsewhere.
use crate::go::members::{GoFile, members};
use crate::go::scan::scan;
use crate::go::{GoAdapter, check_ref};
use crate::python::discover::entries;
use crate::rust::discover::hash_of;
use crate::{AdapterError, Binding, Discovery, Location, TokenProblem, read_source};
use proob_core::types::Kind;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const TEST_SUFFIX: &str = "_test.go";

fn skip_dir(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    name.starts_with(['.', '_']) || ["vendor", "testdata", "node_modules"].contains(&name) || path.is_symlink()
}

pub fn scan_into(adapter: &GoAdapter, repo: &Path, found: &mut Discovery) -> Result<(), AdapterError> {
    let root = adapter.root_in(repo);
    let mut files = Vec::new();
    walk(&root, &mut files)?;
    let mut directories: BTreeMap<PathBuf, Directory> = BTreeMap::new();
    for file in files {
        let text = read_source(&file)?;
        let rel = file.strip_prefix(&root).unwrap_or(&file);
        for token in scan(&text) {
            let at = Location { path: adapter.repo_relative(rel), line: token.line };
            let in_test_file = is_test_file(&file);
            let bound = token.bound.and_then(|b| if in_test_file { Ok(b) } else { Err(TokenProblem::NotAGoTestFile) });
            let bound = match bound {
                Ok(bound) => bound,
                Err(problem) => {
                    found.problems.push(AdapterError::Token { at, problem });
                    continue;
                }
            };
            let dir = rel.parent().unwrap_or(Path::new(""));
            if !directories.contains_key(dir) {
                directories.insert(dir.to_path_buf(), Directory::read(&root.join(dir))?);
            }
            let mut files: Vec<PathBuf> =
                directories[dir].members(rel).iter().map(|name| adapter.repo_relative(&dir.join(name))).collect();
            rapid_failures(&root, dir, &bound.function, adapter, &mut files)?;
            files.sort();
            let binding_hash = hash_of(repo, &files)?;
            found.bindings.push(Binding {
                id: bound.id,
                kind: Kind::Test,
                check_ref: check_ref(rel, &bound.function),
                files,
                binding_hash,
                token: at,
            });
        }
    }
    found.bindings.sort_by(|a, b| (&a.token.path, a.token.line).cmp(&(&b.token.path, b.token.line)));
    Ok(())
}

/// rapid replays every file saved for this test before generated inputs. Those
/// files therefore change the check just as surely as its Go source does.
fn rapid_failures(
    root: &Path,
    dir: &Path,
    test: &str,
    adapter: &GoAdapter,
    out: &mut Vec<PathBuf>,
) -> Result<(), AdapterError> {
    let testdata = root.join(dir).join("testdata");
    if safe_directory(&testdata)?.is_none() {
        return Ok(());
    }
    let saved = testdata.join("rapid");
    if safe_directory(&saved)?.is_none() {
        return Ok(());
    }
    for directory in entries(&saved)? {
        let Some(name) = directory.file_name().and_then(|n| n.to_str()) else { continue };
        if name != test && !name.starts_with(&format!("{test}_")) {
            continue;
        }
        if safe_directory(&directory)?.is_none() {
            continue;
        }
        let prefix = format!("{name}-");
        for path in entries(&directory)? {
            let is_failure = path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(&prefix) && n.ends_with(".fail"));
            if !is_failure {
                continue;
            }
            let metadata = safe_metadata(&path)?;
            if metadata.is_some_and(|m| m.is_file()) {
                let rel = path.strip_prefix(root).unwrap_or(&path);
                out.push(adapter.repo_relative(rel));
            }
        }
    }
    Ok(())
}

/// Rapid follows links while globbing saved failures. Proob cannot safely bind
/// whatever a link reaches, so stop before following it instead of preserving
/// evidence that omits an input Rapid can consume.
fn safe_metadata(path: &Path) -> Result<Option<std::fs::Metadata>, AdapterError> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(AdapterError::Io {
            path: path.to_path_buf(),
            message: "Rapid can read this saved failure through a symbolic link, but proob cannot bind files outside the Go project; replace the link with a regular file or directory inside the project".into(),
        }),
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(AdapterError::Io { path: path.to_path_buf(), message: error.to_string() }),
    }
}

fn safe_directory(path: &Path) -> Result<Option<std::fs::Metadata>, AdapterError> {
    Ok(safe_metadata(path)?.filter(std::fs::Metadata::is_dir))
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

/// The Go files of one directory: its test files by name, and the code under test.
struct Directory {
    tests: Vec<(String, GoFile)>,
    code: Vec<GoFile>,
}

impl Directory {
    fn read(dir: &Path) -> Result<Directory, AdapterError> {
        let (mut tests, mut code) = (Vec::new(), Vec::new());
        for path in entries(dir)?.iter().filter(|p| is_go_file(p) && p.is_file()) {
            let file = GoFile::read(&read_source(path)?);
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
