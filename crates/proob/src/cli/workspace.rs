//! The repository a command runs in: its root, its clock, and the proob files
//! in its working tree, read once and parsed through the facts crate so every
//! error names the file and the field.
use crate::cli::error::CliError;
use crate::cli::validate::{Problem, also_the_id};
use proob_core::types::{PropertyId, Secs};
use proob_facts::config::{Config, parse_config};
use proob_facts::paths::{CONFIG, PROOB_DIR, PROPERTIES_DIR};
use proob_facts::property::{PropertyFile, parse_property};
use proob_facts::ulid;
use std::path::{Path, PathBuf};

/// Test hook: a fixed clock, in seconds since the epoch, so goldens are stable.
pub const NOW_ENV: &str = "PROOB_NOW";

#[derive(Debug, Clone)]
pub struct Workspace {
    pub root: PathBuf,
    pub now: Secs,
}

/// One property file of the working tree.
pub struct LoadedProperty {
    /// Root-relative, such as `proob/properties/x.toml`.
    pub path: String,
    pub text: String,
    pub file: PropertyFile,
    pub id: PropertyId,
}

/// `proob/config.toml` as found, or absent (the built-in defaults then apply).
pub enum ConfigSource {
    File(Config),
    Missing,
}

impl ConfigSource {
    pub fn candidate(&self) -> Config {
        match self {
            ConfigSource::File(c) => c.clone(),
            ConfigSource::Missing => Config::defaults(),
        }
    }
}

impl Workspace {
    /// `repo` or the current directory; it must exist.
    pub fn open(repo: Option<&Path>) -> Result<Workspace, CliError> {
        let root = match repo {
            Some(path) => path.to_path_buf(),
            None => std::env::current_dir()
                .map_err(|e| CliError::failed(format!("cannot read the current directory: {e}")))?,
        };
        if !root.is_dir() {
            return Err(CliError::Usage(format!("{} is not a directory", root.display())));
        }
        Ok(Workspace { root, now: clock() })
    }

    pub fn has_proob_dir(&self) -> bool {
        self.root.join(PROOB_DIR).is_dir()
    }

    /// The error for a repository without a `proob/` directory.
    pub fn require_proob_dir(&self) -> Result<(), CliError> {
        if self.has_proob_dir() {
            return Ok(());
        }
        let here = self.root.display();
        Err(CliError::Usage(match self.above() {
            Some((dir, true)) => format!(
                "no proob/ directory in {here}, but this repository has one in {0}; run proob there, or pass `--repo` with that directory",
                dir.display()
            ),
            Some((dir, false)) => format!(
                "no proob/ directory in {here}; run `proob init` in {}, the root of this repository, to start",
                dir.display()
            ),
            None => format!("no proob/ directory in {here}; run `proob init` to start"),
        }))
    }

    /// For a directory below a repository's root: the nearest one above that
    /// proob is set up in (`true`), else the root. A `proob/` without proob's
    /// own files is some other directory of that name.
    fn above(&self) -> Option<(PathBuf, bool)> {
        let is_root = |dir: &Path| dir.join(".git").exists();
        let start = self.root.canonicalize().ok().filter(|dir| !is_root(dir))?;
        let root = start.ancestors().find(|dir| is_root(dir))?;
        let set_up = |dir: &&Path| dir.join(CONFIG).is_file() || dir.join(PROPERTIES_DIR).is_dir();
        let found = start.ancestors().skip(1).take_while(|dir| dir.starts_with(root)).find(set_up);
        Some(found.map_or((root.to_path_buf(), false), |dir| (dir.to_path_buf(), true)))
    }

    /// Refuses a symbolic link where proob keeps its files. A pull request is
    /// read as the paths git says it changes, and what changes behind a link
    /// has another path.
    fn refuse_link(&self, path: &str) -> Result<(), CliError> {
        match std::fs::symlink_metadata(self.root.join(path)) {
            Ok(m) if m.file_type().is_symlink() => Err(CliError::Usage(format!(
                "{path} is a symbolic link, and proob would not see a change behind it; put the real files at {path}"
            ))),
            _ => Ok(()),
        }
    }

    /// Every `proob/properties/*.toml`, by name; a file that does not parse
    /// is an error naming it.
    pub fn load_properties(&self) -> Result<Vec<LoadedProperty>, CliError> {
        self.property_paths()?.into_iter().map(|path| self.load_property(&path)).collect()
    }

    /// `load_properties`, with the files that do not parse, or repeat an id,
    /// beside the ones that do, as `validate` words them.
    pub fn read_properties(&self) -> Result<(Vec<LoadedProperty>, Vec<Problem>), CliError> {
        let (mut properties, mut problems) = (Vec::<LoadedProperty>::new(), Vec::new());
        for path in self.property_paths()? {
            match self.load_property(&path) {
                Ok(p) => {
                    if let Some(first) = properties.iter().find(|q| q.id == p.id) {
                        problems.push(Problem::at(&path, None, also_the_id(&p.file.id, &first.path)));
                    }
                    properties.push(p);
                }
                Err(CliError::Invalid { message, .. }) => problems.push(Problem::at(&path, None, message)),
                Err(e) => problems.push(Problem::at(&path, None, e.to_string())),
            }
        }
        Ok((properties, problems))
    }

    /// Root-relative paths of the property files, sorted.
    pub fn property_paths(&self) -> Result<Vec<String>, CliError> {
        self.refuse_link(PROOB_DIR)?;
        self.refuse_link(PROPERTIES_DIR)?;
        let dir = self.root.join(PROPERTIES_DIR);
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(CliError::failed(format!("cannot read {}: {e}", dir.display()))),
        };
        let mut names: Vec<String> = entries
            .filter_map(Result::ok)
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| n.ends_with(".toml") && !n.starts_with('.'))
            .collect();
        names.sort();
        names
            .into_iter()
            .map(|n| format!("{PROPERTIES_DIR}/{n}"))
            .map(|path| self.refuse_link(&path).map(|()| path))
            .collect()
    }

    fn load_property(&self, path: &str) -> Result<LoadedProperty, CliError> {
        let text = self.read_text(path)?;
        let file = parse_property(&text).map_err(|e| CliError::invalid(path, e))?;
        let id = ulid::decode(&file.id).map_err(|e| CliError::invalid(path, format!("id: not a ULID: {e}")))?;
        Ok(LoadedProperty { path: path.to_string(), text, file, id })
    }

    /// The text of `proob/config.toml`; `None` when there is none.
    pub fn config_text(&self) -> Result<Option<String>, CliError> {
        self.refuse_link(CONFIG)?;
        self.read_optional(CONFIG)
    }

    pub fn load_config(&self) -> Result<ConfigSource, CliError> {
        match self.config_text()? {
            Some(text) => parse_config_text(&text, CONFIG).map(ConfigSource::File),
            None => Ok(ConfigSource::Missing),
        }
    }

    pub fn read_text(&self, path: &str) -> Result<String, CliError> {
        std::fs::read_to_string(self.root.join(path)).map_err(|e| CliError::failed(format!("cannot read {path}: {e}")))
    }

    pub fn read_optional(&self, path: &str) -> Result<Option<String>, CliError> {
        match std::fs::read_to_string(self.root.join(path)) {
            Ok(text) => Ok(Some(text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(CliError::failed(format!("cannot read {path}: {e}"))),
        }
    }
}

/// Parses config text, naming `label` in the error.
pub fn parse_config_text(text: &str, label: &str) -> Result<Config, CliError> {
    parse_config(text).map_err(|e| CliError::invalid(label, e))
}

/// The clock: `PROOB_NOW` when set (tests and goldens), else the platform's.
/// A clock before the epoch reads as the epoch.
pub fn clock() -> Secs {
    std::env::var(NOW_ENV).ok().and_then(|t| t.trim().parse().ok()).unwrap_or_else(|| {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
    })
}
