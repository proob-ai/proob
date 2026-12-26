//! `proob run check <name>.trace.toml --journals <dir>`: whether recorded runs
//! follow a TLA+ spec, in words for a reader who knows no TLA+. A result, not
//! a verdict: nothing is recorded, and no property is about it. Exit 0 when
//! every recording follows the spec, 1 when one does not, 2 when the run errored.
use crate::cli::Exit;
use crate::cli::error::CliError;
use crate::cli::vocab::plural;
use crate::cli::workspace::Workspace;
use proob_adapters::argv::Checked;
use proob_adapters::tla::TlaAdapter;
use proob_adapters::tla::trace::{self, Detail, Divergence, Fit, Journal, Traced};
use proob_facts::config::{Config, Language};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// Where the recordings are when `--journals` is not given.
pub const JOURNALS_ENV: &str = "PROOB_JOURNALS";

pub fn run(
    ws: &Workspace,
    config: &Config,
    file: &str,
    journals: Option<PathBuf>,
    json: bool,
) -> Result<Exit, CliError> {
    let path = Checked::path(Path::new(file)).map_err(|e| CliError::Usage(format!("{file}: {e}")))?;
    let path = Path::new(path.as_str());
    let journals = journals.or_else(|| std::env::var_os(JOURNALS_ENV).filter(|v| !v.is_empty()).map(PathBuf::from));
    let traced = trace::run(&adapter(config, path), &ws.root, path, journals.as_deref(), config.witness.into())
        .map_err(|e| CliError::Failed(format!("errored: {e}")))?;
    if json {
        println!("{}", serde_json::to_string_pretty(&to_json(file, &traced)).unwrap_or_default());
    } else {
        print!("{}", text(file, &traced));
    }
    Ok(if traced.journals.iter().any(|j| j.diverged.is_some()) { Exit::Block } else { Exit::Pass })
}

/// The configured tla adapter whose root holds the file, the nearest one; else the repository root.
fn adapter(config: &Config, file: &Path) -> TlaAdapter {
    let roots = config.adapters.iter().filter(|a| a.language == Language::Tla).map(|a| TlaAdapter::at(&a.root));
    roots
        .filter(|a| file.starts_with(a.root()))
        .max_by_key(|a| a.root().components().count())
        .unwrap_or_else(|| TlaAdapter::at("."))
}

fn to_json(file: &str, t: &Traced) -> Value {
    let journals = t.journals.iter().map(|j| {
        json!({
            "path": j.path,
            "events": j.events,
            "result": if j.diverged.is_some() { "diverged" } else { "conforms" },
            "divergence": j.diverged.as_ref().map(divergence_json),
        })
    });
    json!({
        "trace": file,
        "known_bad": { "path": t.known_bad.0, "rejected_at": t.known_bad.1, "never_reached": t.unreached },
        "journals": journals.collect::<Vec<_>>(),
        "tool_versions": t.tool_versions.iter().cloned().collect::<std::collections::BTreeMap<_, _>>(),
    })
}

fn divergence_json(d: &Divergence) -> Value {
    let fit = |f: &Fit| json!({ "kind": f.kind, "like_event": f.like });
    json!({
        "event": d.event,
        "line": d.line,
        "order": d.order,
        "kind": d.kind,
        "recorded": d.detail.as_ref().map(|x| &x.recorded),
        "state_before": d.detail.as_ref().map(|x| &x.state),
        "allowed": d.detail.as_ref().and_then(|x| x.fits.as_ref()).map(|f| f.iter().map(fit).collect::<Vec<_>>()),
        "not_tried": d.detail.as_ref().map(|x| &x.untried),
    })
}

pub fn text(file: &str, t: &Traced) -> String {
    let (bad, at) = &t.known_bad;
    let tools: Vec<String> = t.tool_versions.iter().map(|(k, v)| format!("{k} {v}")).collect();
    format!(
        "proob run check {file}: recorded runs against the design (local run, not evidence)\n\
         known-bad  {}: rejected at event {at}, as it must be\n{}{}\
         tools      {}\n",
        bad.display(),
        unreached_text(&t.unreached),
        t.journals.iter().map(journal_text).collect::<String>(),
        tools.join(", "),
    )
}

/// One known-bad recording tries only the operators it reaches.
fn unreached_text(kinds: &[String]) -> String {
    match kinds {
        [] => String::new(),
        kinds => format!(
            "           it never reached {}, so it shows nothing about how those are mapped\n",
            kinds.join(", ")
        ),
    }
}

fn journal_text(j: &Journal) -> String {
    let (path, n) = (j.path.display(), j.events);
    match &j.diverged {
        None => format!("follows    {path}: the design allows all {n} event{}, in this order\n", plural(n as u64)),
        Some(d) => format!(
            "DIVERGES   {path}: event {} of {n} does not fit the design (line {}, order {}, kind `{}`)\n{}",
            d.event,
            d.line,
            d.order,
            d.kind,
            d.detail.as_ref().map_or_else(
                || "  details withheld by policy witness = \"seed_only\"\n".to_string(),
                |detail| detail_text(d, detail)
            ),
        ),
    }
}

fn detail_text(d: &Divergence, x: &Detail) -> String {
    let before = d.event - 1;
    let state = match x.state.as_slice() {
        [] => "    (the design has no variables)\n".to_string(),
        all => all.iter().map(|v| format!("    {}\n", v.replace('\n', "\n    "))).collect(),
    };
    let untried = match x.untried.as_slice() {
        [] => String::new(),
        kinds => format!("  not tried there, because this recording has none: {}\n", kinds.join(", ")),
    };
    format!(
        "  the recording says    {}\n\
         \x20 the design allowed    {}\n{untried}\
         \x20 the design's state after the {before} event{} before it (if more than one is possible, the first found):\n{state}",
        x.recorded,
        allowed(d, x.fits.as_deref()),
        plural(before as u64),
    )
}

/// The recorded events that would have fitted, by kind; for the diverging kind that means other values.
fn allowed(d: &Divergence, fits: Option<&[Fit]>) -> String {
    let one = |f: &Fit| match f.kind == d.kind {
        true => format!("`{}` with other values, such as event {}", f.kind, f.like),
        false => format!("`{}`, such as event {}", f.kind, f.like),
    };
    match fits {
        None => "unknown: TLC could not try the recording's other events there".to_string(),
        Some([]) => "none of this recording's events there".to_string(),
        Some(fits) => fits.iter().map(one).collect::<Vec<_>>().join("; or "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn traced(detail: Option<Detail>) -> Traced {
        let diverged = Some(Divergence { event: 2, line: 3, order: 9, kind: "claim".into(), detail });
        Traced {
            known_bad: ("specs/bad.jsonl".into(), 4),
            unreached: vec!["cancel".into()],
            journals: vec![
                Journal { path: "a.jsonl".into(), events: 1, diverged: None },
                Journal { path: "b.jsonl".into(), events: 5, diverged },
            ],
            tool_versions: vec![("tlc".into(), "2.19".into())],
        }
    }

    fn detail(fits: Option<Vec<Fit>>) -> Detail {
        let state = vec!["held = \"a\"".into(), "waiting = << 1,\n   2 >>".into()];
        Detail { recorded: "{\"seq\": 9}".into(), state, fits, untried: vec!["cancel".into()] }
    }

    #[test]
    fn the_report_says_which_event_what_was_recorded_and_what_was_allowed() {
        let fits = vec![Fit { kind: "claim".into(), like: 4 }, Fit { kind: "finish".into(), like: 3 }];
        assert_eq!(
            text("Q.trace.toml", &traced(Some(detail(Some(fits))))),
            "proob run check Q.trace.toml: recorded runs against the design (local run, not evidence)\n\
             known-bad  specs/bad.jsonl: rejected at event 4, as it must be\n\
             \x20          it never reached cancel, so it shows nothing about how those are mapped\n\
             follows    a.jsonl: the design allows all 1 event, in this order\n\
             DIVERGES   b.jsonl: event 2 of 5 does not fit the design (line 3, order 9, kind `claim`)\n\
             \x20 the recording says    {\"seq\": 9}\n\
             \x20 the design allowed    `claim` with other values, such as event 4; or `finish`, such as event 3\n\
             \x20 not tried there, because this recording has none: cancel\n\
             \x20 the design's state after the 1 event before it (if more than one is possible, the first found):\n\
             \x20   held = \"a\"\n\
             \x20   waiting = << 1,\n       2 >>\n\
             tools      tlc 2.19\n"
        );
        let nothing = text("Q", &traced(Some(detail(Some(Vec::new())))));
        assert!(nothing.contains("the design allowed    none of this recording's events there\n"), "{nothing}");
        assert!(text("Q", &traced(Some(detail(None)))).contains("the design allowed    unknown: "));
        let withheld = text("Q", &traced(None));
        assert!(withheld.contains("details withheld") && !withheld.contains("recording says"), "{withheld}");
    }
}
