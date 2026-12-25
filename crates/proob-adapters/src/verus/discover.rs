//! Discovery: the verified crates under the adapter root, the items their
//! tokens bind, and each crate's binding set (see the module doc of `verus`).
//! Tokens in crates that are not verified are reported as `uncovered`, so
//! the property renders `Not checked (no adapter)` rather than silently
//! `Not checked (no check)`.
use crate::rust::discover::{hash_of, resolve_mod};
use crate::rust::manifest::{
    CrateKind, Package, crate_roots, expand_member, is_verus_verified, package_at, packages, read_manifest, strings,
};
use crate::rust::scan as rust_scan;
use crate::verus::scan::{Bound, scan};
use crate::verus::{VerusAdapter, check_ref};
use crate::{AdapterError, Binding, Location, Uncovered, slashed};
use proob_core::types::Kind;
use proob_facts::ulid;
use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};
use toml::Table;

pub const TOOLCHAIN_FILES: [&str; 2] = ["rust-toolchain.toml", "rust-toolchain"];

/// A source file a crate compiles: where it is, repo-relative, and the
/// module path of the file (empty for the crate root).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceFile {
    pub abs: PathBuf,
    pub rel: PathBuf,
    pub module_path: Vec<String>,
}

/// The packages under the adapter root whose manifests say `verify = true`.
pub fn verified_packages(adapter: &VerusAdapter, repo: &Path) -> Result<Vec<Package>, AdapterError> {
    Ok(packages(&adapter.root_in(repo), adapter.root())?
        .into_iter()
        .filter(|p| is_verus_verified(&p.manifest))
        .collect())
}

pub fn bindings(adapter: &VerusAdapter, repo: &Path) -> Result<Vec<Binding>, AdapterError> {
    let root = adapter.root_in(repo);
    let root_manifest = read_manifest(&root.join("Cargo.toml"))?;
    let toolchain = toolchain_file(adapter, repo);
    let mut bindings = Vec::new();
    for pkg in verified_packages(adapter, repo)? {
        let sources = verified_sources(repo, &pkg)?;
        let files = binding_files(adapter, repo, &root_manifest, &pkg, &sources, toolchain.as_deref())?;
        let binding_hash = hash_of(repo, &files)?;
        for file in &sources {
            for token in scan(&read(&file.abs)?).tokens {
                let at = Location { path: file.rel.clone(), line: token.line };
                match token.bound {
                    Bound::Item { id, item } => {
                        let module_path: Vec<String> =
                            file.module_path.iter().chain(item.module_path.iter()).cloned().collect();
                        bindings.push(Binding {
                            id,
                            kind: Kind::Proof,
                            check_ref: check_ref(&pkg.name, &module_path, &item.name),
                            files: files.clone(),
                            binding_hash,
                            token: at,
                        });
                    }
                    Bound::Problem(problem) => return Err(AdapterError::Token { at, problem }),
                }
            }
        }
    }
    bindings.sort_by(|a, b| (&a.token.path, a.token.line).cmp(&(&b.token.path, b.token.line)));
    Ok(bindings)
}

/// Tokens in crates under the root that are not verified: nothing here can
/// bind them, and the reason says what would.
pub fn uncovered(adapter: &VerusAdapter, repo: &Path) -> Result<Vec<Uncovered>, AdapterError> {
    let mut found = Vec::new();
    for pkg in packages(&adapter.root_in(repo), adapter.root())?.into_iter().filter(|p| !is_verus_verified(&p.manifest))
    {
        let reason = format!(
            "`{}` is not a verified crate (no `[package.metadata.verus] verify = true` in {}), so the Verus adapter cannot bind a proof there",
            pkg.name,
            slashed(&pkg.rel.join("Cargo.toml")).display()
        );
        for root in crate_roots(&pkg)? {
            for file in walk(repo, &root.file)? {
                let text = read(&file.abs)?;
                found.extend(token_lines(&text).map(|(line, id)| Uncovered {
                    id,
                    token: Location { path: file.rel.clone(), line },
                    reason: reason.clone(),
                }));
            }
        }
    }
    Ok(found)
}

/// Comment-only `// proob:<ULID>` lines that decode, with their 1-based line.
fn token_lines(text: &str) -> impl Iterator<Item = (usize, u128)> + '_ {
    text.lines().enumerate().filter_map(|(i, line)| {
        let rest = line.trim().strip_prefix("//")?;
        if rest.starts_with('/') || rest.starts_with('!') {
            return None;
        }
        ulid::decode(rest.trim_start().strip_prefix("proob:")?.trim_end()).ok().map(|id| (i + 1, id))
    })
}

fn read(path: &Path) -> Result<String, AdapterError> {
    std::fs::read_to_string(path).map_err(|e| AdapterError::Io { path: path.to_path_buf(), message: e.to_string() })
}

fn repo_relative(repo: &Path, abs: &Path) -> PathBuf {
    slashed(abs.strip_prefix(repo).unwrap_or(abs))
}

/// The files `cargo verus` verifies: the lib and bin roots and what their
/// `mod` declarations reach. Integration tests are plain Rust and not here.
pub fn verified_sources(repo: &Path, pkg: &Package) -> Result<Vec<SourceFile>, AdapterError> {
    let mut seen: BTreeSet<PathBuf> = BTreeSet::new();
    let mut out = Vec::new();
    for root in crate_roots(pkg)?.into_iter().filter(|r| r.kind != CrateKind::Test) {
        out.extend(walk(repo, &root.file)?.into_iter().filter(|f| seen.insert(f.rel.clone())));
    }
    Ok(out)
}

/// Breadth-first over `mod` declarations from a crate root file.
fn walk(repo: &Path, root_file: &Path) -> Result<Vec<SourceFile>, AdapterError> {
    let mut seen: BTreeSet<PathBuf> = BTreeSet::new();
    let mut out = Vec::new();
    let mut queue: Vec<(PathBuf, Vec<String>)> = vec![(root_file.to_path_buf(), Vec::new())];
    while let Some((abs, module_path)) = queue.pop() {
        if !seen.insert(abs.clone()) {
            continue;
        }
        let text = read(&abs)?;
        let is_root = out.is_empty();
        for decl in &rust_scan::scan(&text).mods {
            if let Some(child) = resolve_mod(&abs, is_root, decl) {
                let child_path: Vec<String> =
                    module_path.iter().chain(decl.module_path.iter()).cloned().chain([decl.name.clone()]).collect();
                queue.push((child, child_path));
            }
        }
        out.push(SourceFile { rel: repo_relative(repo, &abs), abs, module_path });
    }
    out.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok(out)
}

/// `rust-toolchain.toml` (or `rust-toolchain`) at the adapter root, else at
/// the repository root, repo-relative.
fn toolchain_file(adapter: &VerusAdapter, repo: &Path) -> Option<PathBuf> {
    TOOLCHAIN_FILES
        .iter()
        .map(|f| adapter.repo_relative(Path::new(f)))
        .chain(TOOLCHAIN_FILES.iter().map(PathBuf::from))
        .find(|rel| repo.join(rel).is_file())
}

/// The binding set of a verified crate (see the module doc of `verus`),
/// repo-relative, sorted, deduplicated.
fn binding_files(
    adapter: &VerusAdapter,
    repo: &Path,
    root_manifest: &Table,
    pkg: &Package,
    sources: &[SourceFile],
    toolchain: Option<&Path>,
) -> Result<Vec<PathBuf>, AdapterError> {
    let mut files: Vec<PathBuf> = sources.iter().map(|f| f.rel.clone()).collect();
    files.push(slashed(&pkg.rel.join("Cargo.toml")));
    if root_manifest.contains_key("workspace") {
        files.push(adapter.repo_relative(Path::new("Cargo.toml")));
    }
    files.extend(toolchain.map(Path::to_path_buf));
    let mut seen: BTreeSet<PathBuf> = BTreeSet::from([pkg.dir.clone()]);
    let named = path_deps(pkg)?.into_iter().chain(patches(pkg)?).collect();
    files.extend(trusted_files(repo, named, &mut seen)?);
    files.sort();
    files.dedup();
    Ok(files)
}

/// A directory a manifest names a package in.
struct Named {
    dir: PathBuf,
    /// The workspace root's manifest, when the path is written there.
    by: Option<PathBuf>,
}

/// The files of the verified crates among `named` and what they depend on by
/// path: the trusted base a proof rests on. The workspace manifest that says
/// where one is belongs to them.
fn trusted_files(repo: &Path, named: Vec<Named>, seen: &mut BTreeSet<PathBuf>) -> Result<Vec<PathBuf>, AdapterError> {
    let mut files = Vec::new();
    for Named { dir, by } in named {
        let dir = as_git_names(repo, dir);
        if !dir.join("Cargo.toml").is_file() || !seen.insert(dir.clone()) {
            continue;
        }
        let dep = package_at(&dir, &repo_relative(repo, &dir))?;
        // Through an unverified one too: it can hand on a lemma with `pub use`.
        let mut found = trusted_files(repo, path_deps(&dep)?, seen)?;
        if is_verus_verified(&dep.manifest) {
            found.extend(verified_sources(repo, &dep)?.into_iter().map(|f| f.rel));
            found.push(slashed(&dep.rel.join("Cargo.toml")));
        }
        if !found.is_empty() {
            files.extend(by.map(|manifest| repo_relative(repo, &manifest)));
        }
        files.extend(found);
    }
    Ok(files)
}

/// The `path = "…"` dependencies of a package, and the `workspace = true` ones
/// whose `[workspace.dependencies]` entry has a path.
fn path_deps(pkg: &Package) -> Result<Vec<Named>, AdapterError> {
    let mut out = Vec::new();
    for (name, spec) in dependencies(&pkg.manifest) {
        if let Some(path) = spec.get("path").and_then(toml::Value::as_str) {
            out.push(Named { dir: pkg.dir.join(path), by: None });
        } else if spec.get("workspace").and_then(toml::Value::as_bool) == Some(true) {
            let found = workspace_of(pkg)?;
            let entry =
                found.as_ref().and_then(|(root, w)| Some((root, w.get("workspace")?.get("dependencies")?.get(name)?)));
            let (root, entry) = entry.ok_or_else(|| AdapterError::Manifest {
                path: pkg.dir.join("Cargo.toml"),
                message: format!("`{name}` says `workspace = true`, but proob found no workspace that lists it"),
            })?;
            let path = entry.get("path").and_then(toml::Value::as_str);
            out.extend(path.map(|p| Named { dir: root.join(p), by: Some(root.join("Cargo.toml")) }));
        }
    }
    Ok(out)
}

/// Every `[patch.<registry>]` entry with a path in the manifest cargo reads
/// patches from: the package builds that crate in place of the registry's.
fn patches(pkg: &Package) -> Result<Vec<Named>, AdapterError> {
    let (root, manifest) = workspace_of(pkg)?.unwrap_or_else(|| (pkg.dir.clone(), pkg.manifest.clone()));
    let mut replaced = manifest.get("replace").and_then(toml::Value::as_table).into_iter().flat_map(Table::values);
    if replaced.any(|spec| spec.get("path").is_some()) {
        return Err(AdapterError::Manifest {
            path: root.join("Cargo.toml"),
            message: "proob does not follow a `[replace]` with a path, so it cannot tell which crates a Verus proof rests on; use `[patch]`".into(),
        });
    }
    let tables = manifest.get("patch").and_then(toml::Value::as_table).into_iter().flat_map(Table::values);
    let entries = tables.filter_map(toml::Value::as_table).flat_map(Table::values);
    let paths = entries.filter_map(|spec| spec.get("path")?.as_str());
    Ok(paths.map(|p| Named { dir: root.join(p), by: Some(root.join("Cargo.toml")) }).collect())
}

/// The root of the workspace a package belongs to and its manifest:
/// `package.workspace`, else the nearest `[workspace]` upward that does not
/// exclude the package. Cargo's own search goes on past one that does not list
/// it, and follows the `package.workspace` of a package on the way; proob does
/// neither, so more than one candidate is an error, never a guess.
fn workspace_of(pkg: &Package) -> Result<Option<(PathBuf, Table)>, AdapterError> {
    let dir = plain(&pkg.dir);
    if let Some(root) = pointer(&dir, &pkg.manifest) {
        let manifest = read_manifest(&root.join("Cargo.toml"))?;
        return Ok(manifest.contains_key("workspace").then_some((root, manifest)));
    }
    let mut nearest: Option<(PathBuf, Table)> = None;
    // Where else cargo may end: the manifest that says so, and the root it names.
    let mut others: Vec<(&Path, PathBuf)> = Vec::new();
    for up in dir.ancestors().filter(|d| d.join("Cargo.toml").is_file()) {
        let manifest = read_manifest(&up.join("Cargo.toml"))?;
        if !manifest.contains_key("workspace") {
            others.extend(pointer(up, &manifest).map(|root| (up, root)));
            continue;
        }
        if up != dir && excludes(up, &manifest, &dir) {
            continue;
        }
        let settled = up == dir || lists(up, &manifest, &dir)?;
        match nearest {
            None => nearest = Some((up.to_path_buf(), manifest)),
            Some(_) => others.push((up, up.to_path_buf())),
        }
        if settled {
            break;
        }
    }
    let found = nearest.as_ref().map(|(root, _)| root.as_path());
    match others.iter().find(|(_, root)| Some(root.as_path()) != found) {
        Some((by, root)) => Err(unsettled(&dir, found, by, root)),
        None => Ok(nearest),
    }
}

/// The directory a manifest's `package.workspace` names.
fn pointer(dir: &Path, manifest: &Table) -> Option<PathBuf> {
    Some(plain(&dir.join(manifest.get("package")?.get("workspace")?.as_str()?)))
}

/// Cargo's `is_excluded`: by path, never as a glob, and a member named in full stays one.
fn excludes(root: &Path, manifest: &Table, dir: &Path) -> bool {
    let named = |key| strings(manifest, "workspace", key).iter().any(|d| dir.starts_with(root.join(d)));
    named("exclude") && !named("members")
}

/// Whether `members` names the package, in full or by a pattern.
fn lists(root: &Path, manifest: &Table, dir: &Path) -> Result<bool, AdapterError> {
    let members = strings(manifest, "workspace", "members");
    let found = members.iter().map(|m| expand_member(root, m)).collect::<Result<Vec<_>, _>>()?;
    Ok(found.iter().flatten().any(|d| plain(&root.join(d)) == dir))
}

fn unsettled(dir: &Path, found: Option<&Path>, by: &Path, root: &Path) -> AdapterError {
    let at = |d: &Path| format!("`{}`", d.join("Cargo.toml").display());
    let other = if by == root { at(root) } else { format!("{} (named by {})", at(root), at(by)) };
    let which = found.map_or(other.clone(), |found| format!("{} or {other}", at(found)));
    AdapterError::Manifest {
        path: dir.join("Cargo.toml"),
        message: format!(
            "proob cannot tell which workspace this crate belongs to: {which}. List the crate in `members` of its workspace, and either put it in `exclude` of the other or write `workspace = \"<path to its workspace>\"` under `[package]` here"
        ),
    }
}

/// `clamp/../dep` as `dep`.
fn plain(dir: &Path) -> PathBuf {
    dir.components().fold(PathBuf::new(), |mut out, c| {
        match c {
            Component::ParentDir => drop(out.pop()),
            c => out.push(c),
        }
        out
    })
}

/// The gate finds a changed file among the members by the path git gives it.
/// A directory outside the repository stays as it is.
fn as_git_names(repo: &Path, dir: PathBuf) -> PathBuf {
    Some(plain(&dir)).filter(|p| p.starts_with(repo)).unwrap_or(dir)
}

/// The entries of `[dependencies]` and of every `[target.<…>.dependencies]`,
/// for whatever system: approval covers the proof on all of them. Not
/// `build-dependencies` or `dev-dependencies`: the crate's own code cannot
/// name either, so no proof can rest on them.
fn dependencies(manifest: &Table) -> impl Iterator<Item = (&String, &toml::Value)> {
    let targets = manifest.get("target").and_then(toml::Value::as_table).into_iter().flat_map(Table::values);
    std::iter::once(manifest.get("dependencies"))
        .chain(targets.map(|t| t.get("dependencies")))
        .flatten()
        .filter_map(toml::Value::as_table)
        .flatten()
}
