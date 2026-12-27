//! Discovery: every `.py` file under the adapter root is scanned for tokens
//! (skipping hidden directories, `__pycache__/`, `mutants/`, `node_modules/`,
//! `target/`, and virtual environments, recognised by their `pyvenv.cfg`),
//! and each bound test's binding set is computed by the rule in the module
//! doc: the test file, the `conftest.py` files on its directory path, and
//! the pytest configuration files that can apply to it.
use crate::python::scan::{Bound, Token, scan};
use crate::python::{PythonAdapter, check_ref};
use crate::rust::discover::hash_of;
use crate::{AdapterError, Binding, Discovery, Location, TokenProblem, read_source, slashed};
use proob_core::types::Kind;
use std::path::{Path, PathBuf};

pub const SKIPPED_DIRS: [&str; 4] = ["__pycache__", "mutants", "node_modules", "target"];
pub const VENV_MARKER: &str = "pyvenv.cfg";
pub const CONFTEST: &str = "conftest.py";
/// pytest's configuration files, in its order of precedence within one directory.
pub const CONFIG_FILES: [&str; 7] =
    ["pytest.toml", ".pytest.toml", "pytest.ini", ".pytest.ini", "pyproject.toml", "tox.ini", "setup.cfg"];

/// pytest's default `python_files`: `test_*.py` and `*_test.py`.
pub fn is_test_file(name: &str) -> bool {
    name.ends_with(".py") && (name.starts_with("test_") || name.ends_with("_test.py"))
}

/// A directory discovery and the score copy leave alone.
pub fn skip_dir(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    name.starts_with('.') || SKIPPED_DIRS.contains(&name) || path.join(VENV_MARKER).is_file()
}

pub fn scan_into(adapter: &PythonAdapter, repo: &Path, found: &mut Discovery) -> Result<(), AdapterError> {
    let root = adapter.root_in(repo);
    for rel in python_files(&root)? {
        let test_file = rel.file_name().and_then(|n| n.to_str()).is_some_and(is_test_file);
        let tokens = tokens(&root.join(&rel)).unwrap_or_else(|e| {
            found.problems.push(e);
            Vec::new()
        });
        for token in tokens {
            let at = Location { path: adapter.repo_relative(&rel), line: token.line };
            match token.bound {
                Bound::Problem(problem) => found.problems.push(AdapterError::Token { at, problem }),
                Bound::Test { .. } if !test_file => {
                    found.problems.push(AdapterError::Token { at, problem: TokenProblem::NotATestFile });
                }
                Bound::Test { id, function } => found.bindings.push(binding(adapter, repo, &rel, id, &function, at)?),
            }
        }
    }
    found.bindings.sort_by(|a, b| (&a.token.path, a.token.line).cmp(&(&b.token.path, b.token.line)));
    Ok(())
}

fn binding(
    adapter: &PythonAdapter,
    repo: &Path,
    rel: &Path,
    id: u128,
    function: &str,
    token: Location,
) -> Result<Binding, AdapterError> {
    let mut files: Vec<PathBuf> =
        binding_files(repo, adapter.root(), &adapter.repo_relative(rel)).iter().map(|f| slashed(f)).collect();
    files.sort();
    files.dedup();
    let binding_hash = hash_of(repo, &files)?;
    Ok(Binding { id, kind: Kind::Test, check_ref: check_ref(rel, function), files, binding_hash, token })
}

/// The tokens of a source file. In Shift-JIS, GBK and Big5 the second byte of
/// a character can be a backslash, which would escape the quote after it and
/// hide the labels below: when it matters whether such a byte is one, proob
/// cannot tell, and says so.
fn tokens(path: &Path) -> Result<Vec<Token>, AdapterError> {
    let text = read_source(path)?;
    let tokens = scan(&text).tokens;
    if !text.contains('\u{fffd}') {
        return Ok(tokens);
    }
    let pairs = std::iter::once(' ').chain(text.chars()).zip(text.chars());
    let without: String = pairs.filter(|(before, c)| *c != '\\' || before.is_ascii()).map(|(_, c)| c).collect();
    if scan(&without).tokens != tokens {
        return Err(AdapterError::Io {
            path: path.to_path_buf(),
            message: "its encoding hides where a string ends, so proob cannot tell which labels count; save the file as UTF-8".into(),
        });
    }
    Ok(tokens)
}

/// Every `.py` file under `root`, root-relative, sorted by path.
pub fn python_files(root: &Path) -> Result<Vec<PathBuf>, AdapterError> {
    files_with(root, "py")
}

/// Every file with `extension` under `root` outside the skipped
/// directories, root-relative, sorted by path.
pub fn files_with(root: &Path, extension: &str) -> Result<Vec<PathBuf>, AdapterError> {
    let mut out = Vec::new();
    walk(root, root, extension, &mut out)?;
    out.sort();
    Ok(out)
}

fn walk(root: &Path, dir: &Path, extension: &str, out: &mut Vec<PathBuf>) -> Result<(), AdapterError> {
    for path in entries(dir)? {
        if path.is_dir() {
            if !skip_dir(&path) {
                walk(root, &path, extension, out)?;
            }
        } else if path.extension().is_some_and(|e| e == extension) {
            out.push(path.strip_prefix(root).map(Path::to_path_buf).unwrap_or(path));
        }
    }
    Ok(())
}

/// The entries of `dir`, sorted by name.
pub fn entries(dir: &Path) -> Result<Vec<PathBuf>, AdapterError> {
    let read =
        std::fs::read_dir(dir).map_err(|e| AdapterError::Io { path: dir.to_path_buf(), message: e.to_string() })?;
    let mut paths: Vec<PathBuf> = read.filter_map(Result::ok).map(|e| e.path()).collect();
    paths.sort();
    Ok(paths)
}

/// The files that give the test in `test_file` its meaning, all
/// repo-relative and unsorted: the file, its conftests, its pytest configs.
/// pytest looks for its configuration above the adapter `root` too, and takes
/// the conftests from the configuration's directory down.
pub fn binding_files(repo: &Path, root: &Path, test_file: &Path) -> Vec<PathBuf> {
    let configs = pytest_configs(repo, test_file);
    let highest = configs.last().and_then(|c| c.parent()).filter(|d| root.starts_with(d)).unwrap_or(root);
    let conftests = conftests(repo, test_file).into_iter().filter(|c| c.starts_with(highest));
    [test_file.to_path_buf()].into_iter().chain(conftests).chain(configs.iter().cloned()).collect()
}

/// The directories from the root down to the test file's, root-relative
/// (the first is empty).
fn lineage(test_file: &Path) -> Vec<PathBuf> {
    let parent = test_file.parent().unwrap_or(Path::new(""));
    std::iter::once(PathBuf::new())
        .chain(parent.components().scan(PathBuf::new(), |acc, c| {
            acc.push(c);
            Some(acc.clone())
        }))
        .collect()
}

/// Every `conftest.py` pytest imports for the test, root down.
pub fn conftests(root: &Path, test_file: &Path) -> Vec<PathBuf> {
    lineage(test_file).into_iter().map(|d| d.join(CONFTEST)).filter(|c| root.join(c).is_file()).collect()
}

/// Which pytest versions take their configuration from a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReadBy {
    None,
    Some,
    Every,
}

/// The files pytest may take the test's configuration from, nearest directory
/// first and in its order of precedence. pytest reads the first it knows, and
/// that depends on its version, which discovery does not run pytest to learn:
/// so this is every candidate up to the first one that every version reads.
pub fn pytest_configs(root: &Path, test_file: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for path in lineage(test_file).iter().rev().flat_map(|d| CONFIG_FILES.map(|name| d.join(name))) {
        let read = read_by(&root.join(&path));
        if read != ReadBy::None {
            found.push(path);
        }
        if read == ReadBy::Every {
            break;
        }
    }
    found
}

/// Run against pytest 6.2, 7.4, 8.4, 9.0 and 9.1: 9.0 added the `pytest.toml`
/// names and `[tool.pytest]`; 6.2 does not know `.pytest.ini`.
fn read_by(path: &Path) -> ReadBy {
    if !path.is_file() {
        return ReadBy::None;
    }
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let section = |text: &str, header| if has_section(text, header) { ReadBy::Every } else { ReadBy::None };
    match (name, read_source(path)) {
        ("pytest.ini", _) => ReadBy::Every,
        ("pyproject.toml", Ok(text)) => pyproject_read_by(&text),
        ("tox.ini", Ok(text)) => section(&text, "[pytest]"),
        ("setup.cfg", Ok(text)) => section(&text, "[tool:pytest]"),
        // Also a file that cannot be read: hashing the binding set reports it.
        _ => ReadBy::Some,
    }
}

fn pyproject_read_by(text: &str) -> ReadBy {
    match text.parse::<toml::Table>() {
        Ok(t) => match t.get("tool").and_then(|tool| tool.get("pytest")) {
            Some(pytest) if pytest.get("ini_options").is_some() => ReadBy::Every,
            Some(_) => ReadBy::Some,
            None => ReadBy::None,
        },
        Err(_) if text.contains("pytest") => ReadBy::Some,
        Err(_) => ReadBy::None,
    }
}

/// A section header as pytest reads it: at the start of a line, a comment may follow.
fn has_section(text: &str, header: &str) -> bool {
    text.lines().any(|l| l.split(['#', ';']).next().is_some_and(|l| l.trim_end() == header))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_file_names_and_lineage() {
        assert!(is_test_file("test_props.py") && is_test_file("props_test.py"));
        assert!(!is_test_file("conftest.py") && !is_test_file("merge.py") && !is_test_file("test_data.json"));
        let dirs = lineage(Path::new("tests/unit/test_x.py"));
        assert_eq!(dirs, vec![PathBuf::new(), PathBuf::from("tests"), PathBuf::from("tests/unit")]);
        assert_eq!(lineage(Path::new("test_x.py")), vec![PathBuf::new()]);
    }

    #[test]
    fn a_pyproject_counts_by_its_pytest_table() {
        assert_eq!(pyproject_read_by("[tool.pytest.ini_options]\ntestpaths = [\"tests\"]\n"), ReadBy::Every);
        assert_eq!(pyproject_read_by("[tool.pytest]\naddopts = [\"-ra\"]\n"), ReadBy::Some);
        assert_eq!(pyproject_read_by("[project]\nname = \"x\"\n"), ReadBy::None);
        assert_eq!(pyproject_read_by("[tool.pytest.ini_options\nbroken = [\n"), ReadBy::Some, "not TOML, still counts");
    }

    #[test]
    fn a_section_header_is_read_as_pytest_reads_it() {
        assert!(has_section("[tox]\n[pytest]  # ours\n", "[pytest]"));
        assert!(!has_section("[tox]\ndeps =\n  [pytest]\n", "[pytest]"), "indented, it continues a value");
    }

    #[test]
    fn config_candidates_within_a_directory_and_upward() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("tests/unit")).expect("mkdir");
        let with = |file: &str, text: &str| {
            std::fs::write(root.join(file), text).expect("write");
            let found = pytest_configs(root, Path::new("tests/unit/test_x.py"));
            found.iter().map(|p| p.display().to_string().replace('\\', "/")).collect::<Vec<_>>()
        };
        assert_eq!(with("setup.cfg", "[tool:pytest]\n"), ["setup.cfg"]);
        assert_eq!(with("pyproject.toml", "[tool.pytest]\n"), ["pyproject.toml", "setup.cfg"], "8 reads setup.cfg");
        assert_eq!(with("pyproject.toml", "[tool.pytest.ini_options]\n"), ["pyproject.toml"]);
        assert_eq!(with(".pytest.ini", ""), [".pytest.ini", "pyproject.toml"], "6 reads pyproject.toml");
        assert_eq!(with("pytest.ini", ""), ["pytest.ini"], "even when empty");
        assert_eq!(with("tests/tox.ini", "[tox]\n"), ["pytest.ini"], "no [pytest] section");
        assert_eq!(with("tests/tox.ini", "[pytest]\n"), ["tests/tox.ini"], "the nearest directory wins");
        assert_eq!(with("tests/.pytest.toml", ""), ["tests/.pytest.toml", "tests/tox.ini"], "8 reads tox.ini");
        assert_eq!(with("tests/pytest.toml", "")[..2], ["tests/pytest.toml", "tests/.pytest.toml"]);
    }

    #[test]
    fn conftests_and_skipped_directories() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        std::fs::create_dir_all(root.join("tests/unit")).expect("mkdir");
        std::fs::write(root.join("conftest.py"), "").expect("write");
        std::fs::write(root.join("tests/unit/conftest.py"), "").expect("write");
        assert_eq!(
            conftests(root, Path::new("tests/unit/test_x.py")),
            vec![PathBuf::from("conftest.py"), PathBuf::from("tests/unit/conftest.py")]
        );
        assert!(skip_dir(&root.join(".venv")) && skip_dir(&root.join("__pycache__")));
        std::fs::write(root.join("tests/unit/pyvenv.cfg"), "").expect("write");
        assert!(skip_dir(&root.join("tests/unit")), "a pyvenv.cfg marks a virtual environment");
    }
}
