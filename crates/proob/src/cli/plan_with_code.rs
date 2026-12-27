//! Rules whose approved plan and code one change edits together.
//!
//! The plan is what an approval covers: the property file, `proob/config.toml`,
//! and the check. The code is what the scope matches, before or after the
//! change. Whoever writes both could bend the plan to code that does not fit
//! it, so the gate blocks, beside the policy, as for a deletion. No review is
//! asked for: an approval of the new plan in the same pull request changes
//! nothing.
//!
//! A check shares its files with other tests, and a unit test with its code, so
//! `proob_adapters::used` tells what of them is the check. An edit beside it
//! does not block, nor one in a language it does not support; it changes the
//! binding hash all the same, and the property reads `Re-approve`. A check that
//! could not be compared counts as changed.
use super::{Derived, Loaded, LoadedProperty, RowVerdict, Seen, base_config, scan_at, seen};
use crate::cli::adapters::{self, Checks, Scan};
use crate::cli::backend;
use crate::cli::error::CliError;
use crate::cli::pipeline::property_at;
use crate::cli::report::{PlanWithCode, Row};
use proob_adapters::used::{Check, Part, Unread};
use proob_core::types::{Decl, PropertyId, ProposedWhy, Status};
use proob_effects::gather::glob_set;
use proob_effects::git::{Git, Repo};
use proob_facts::config::Config;
use proob_facts::paths::{CONFIG, PROOB_DIR};
use std::collections::BTreeSet;

/// Some content of the rule was approved once, so there is a plan to bend.
fn once_approved(row: &Row) -> bool {
    matches!(&row.verdict, RowVerdict::Derived(Derived { status: Status::ScopeEmpty { decl } | Status::Scoped { decl, .. }, .. })
        if *decl != Decl::Proposed(ProposedWhy::NeverReviewed))
}

/// The changed files that `globs` match, less proob's own.
fn matched(globs: &[String], changed: &[String]) -> Result<BTreeSet<String>, CliError> {
    let globs = glob_set(&globs.iter().map(|g| g.as_bytes().to_vec()).collect::<Vec<_>>()).map_err(CliError::failed)?;
    let own = format!("{PROOB_DIR}/");
    Ok(changed.iter().filter(|c| globs.is_match(c) && !c.starts_with(&own)).cloned().collect())
}

/// The change edits a setting of `proob/config.toml`. A comment is none, and
/// neither is `uncovered_ignore`: that list decides nothing.
fn config_changed(git: &Git, fork: &str, changed: &[String], loaded: &Loaded) -> Result<bool, CliError> {
    if !changed.iter().any(|c| c == CONFIG) {
        return Ok(false);
    }
    let head = loaded.config.candidate();
    let base = base_config(git, fork)?;
    Ok(base.is_none_or(|b| Config { uncovered_ignore: head.uncovered_ignore.clone(), ..b } != head))
}

/// A rule with changed code, and the scope the base gives it.
struct Candidate<'a> {
    property: &'a LoadedProperty,
    code: BTreeSet<String>,
    /// The changed files the base's scope matches.
    covered: BTreeSet<String>,
}

/// `None` for a rule this change does not touch the code of, or that is new in it.
fn candidate<'a>(
    git: &Git,
    fork: &str,
    changed: &[String],
    property: &'a LoadedProperty,
) -> Result<Option<Candidate<'a>>, CliError> {
    if git.file_at(fork, &property.path).map_err(CliError::failed)?.is_none() {
        return Ok(None);
    }
    let head = matched(&property.file.scope, changed)?;
    // A base scope nobody can read has nothing to compare: the head's stands for it.
    let base = property_at(git, fork, &property.path)?.and_then(|f| matched(&f.scope, changed).ok());
    let covered = base.unwrap_or_else(|| head.clone());
    let code: BTreeSet<String> = covered.union(&head).cloned().collect();
    Ok((!code.is_empty()).then_some(Candidate { property, code, covered }))
}

/// What a change does to a rule's check.
enum Edit {
    /// The changed files that changed the check itself; none when it is the same.
    Files(Vec<String>),
    /// These changed files are part of a check that nothing here tells from its code.
    Unsupported(Vec<String>),
    /// These changed files are part of a check that could not be compared, and why.
    Failed(Vec<String>, String),
}

fn edit(base: &[Check], head: &[Check], changed: &[String]) -> Edit {
    let touched = |f: &&String| base.iter().chain(head).any(|c| c.files.contains(f));
    let files = || changed.iter().filter(touched).cloned().collect();
    let parts = |checks: &[Check], side: &str| {
        let all: Result<Vec<_>, _> = checks.iter().map(|c| c.parts.clone()).collect();
        all.map(|p| p.concat()).map_err(|e| match e {
            Unread::Unsupported => Edit::Unsupported(files()),
            Unread::Failed(f) => Edit::Failed(files(), format!("`{f}` cannot be read as source on the {side}")),
        })
    };
    let (old, new) = match (parts(base, "base"), parts(head, "head")) {
        (Ok(old), Ok(new)) => (old, new),
        (Err(e), _) | (_, Err(e)) => return e,
    };
    if old.iter().map(|p| &p.text).eq(new.iter().map(|p| &p.text)) {
        return Edit::Files(Vec::new());
    }
    let of = |parts: &[Part], f: &String| parts.iter().filter(|p| p.file == *f).cloned().collect::<Vec<_>>();
    let differs = |f: &&String| of(&old, f) != of(&new, f);
    Edit::Files(changed.iter().filter(touched).filter(differs).cloned().collect())
}

/// The base's check of a property, or why the scan of the base cannot show it.
fn base_check<'s>(
    git: &Git,
    fork: &str,
    scan: Option<&'s Scan>,
    id: PropertyId,
) -> Result<Result<&'s [Check], String>, CliError> {
    let Some(scan) = scan else { return Ok(Ok(&[])) };
    if let Some(found) = scan.bound.as_ref().ok().and_then(|b| b.get(&id)) {
        return Ok(Ok(found));
    }
    Ok(match (seen(git, fork, scan, id)?, &scan.bound) {
        (Seen::Absent, _) => Ok(&[]),
        (_, Err(e)) => {
            Err(format!("the base could not be scanned: {}", e.split_whitespace().collect::<Vec<_>>().join(" ")))
        }
        (_, Ok(_)) => {
            let links = crate::cli::uncovered::listing(&scan.left_out);
            Err(format!("the base has links that lead out of the repository ({links})"))
        }
    })
}

/// The changed files that are the rule's code: not the files that hold only its
/// check, and not the file that holds both when only its check changed. A file
/// the base's scope matches stays code when this change moves the check into it.
fn code_of(c: &Candidate<'_>, base: &[Check], head: &[Check]) -> Vec<String> {
    let only_check = |f: &String| {
        base.iter().any(|b| b.tests.contains(f))
            || !c.covered.contains(f) && head.iter().any(|h| h.tests.contains(f))
            || base
                .iter()
                .any(|b| b.code.as_ref().is_some_and(|p| p.file == *f && head.iter().any(|h| h.code == b.code)))
    };
    c.code.iter().filter(|f| !only_check(f)).cloned().collect()
}

/// The rules whose plan and code differ from `fork`, where this change left the
/// base, and a note on each whose check nothing can tell from its code.
pub fn find(
    git: &Git,
    fork: &str,
    changed: &[String],
    loaded: &Loaded,
    rows: &[Row],
) -> Result<(Vec<PlanWithCode>, Vec<String>), CliError> {
    let approved: BTreeSet<&str> = rows.iter().filter(|r| once_approved(r)).map(|r| r.path.as_str()).collect();
    let mut candidates = Vec::new();
    for p in loaded.properties.iter().filter(|p| approved.contains(p.path.as_str())) {
        candidates.extend(candidate(git, fork, changed, p)?);
    }
    if candidates.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let (scan, now) = match backend::fixture_has_bindings() {
        true => (None, Checks::new()),
        false => (scan_at(git, fork)?, adapters::checks_in(&loaded.ws.root, &loaded.config.candidate())?),
    };
    let config = config_changed(git, fork, changed, loaded)?;
    let (mut found, mut notes) = (Vec::new(), Vec::new());
    for c in candidates {
        let property = &c.property.path;
        let head = now.get(&c.property.id).map_or(&[][..], Vec::as_slice);
        let (base, unseen) = match base_check(git, fork, scan.as_ref(), c.property.id)? {
            Ok(base) => (base, None),
            Err(why) => (&[][..], Some(why)),
        };
        let code = code_of(&c, base, head);
        if code.is_empty() {
            continue;
        }
        let (of_check, unread) = match (unseen, edit(base, head, changed)) {
            // This change adds the first check, and bends none.
            (None, _) if base.is_empty() => (Vec::new(), None),
            (None, Edit::Files(files)) => (files, None),
            (None, Edit::Failed(files, why)) => (files, Some(why)),
            (None, Edit::Unsupported(files)) => {
                if !files.is_empty() {
                    notes.push(unknown_note(&c.property.file.title, &files));
                }
                (Vec::new(), None)
            }
            (Some(why), _) => {
                let files = changed.iter().filter(|f| head.iter().any(|h| h.files.contains(f)));
                (files.cloned().collect(), Some(why))
            }
        };
        let unread = unread.filter(|_| !of_check.is_empty());
        let is_plan = |f: &&String| *f == property || config && *f == CONFIG || of_check.contains(f);
        let plan: Vec<String> = changed.iter().filter(is_plan).cloned().collect();
        if !plan.is_empty() {
            found.push(PlanWithCode { property: property.clone(), plan, code, unread });
        }
    }
    Ok((found, notes))
}

fn unknown_note(title: &str, files: &[String]) -> String {
    let files: Vec<String> = files.iter().map(|f| format!("`{f}`")).collect();
    format!(
        "proob cannot tell whether this change alters the check of \"{title}\" or only its code, because nothing tells them apart in this language, so it does not block: look at {}",
        crate::cli::uncovered::listing(&files)
    )
}
