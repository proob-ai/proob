//! `mutants.out/outcomes.json`, as cargo-mutants 27 writes it: the counts
//! over every mutant (`total_mutants`, `caught`, `missed`, `timeout`,
//! `unviable`) and one entry per scenario, the first of which is the
//! unmutated baseline. The baseline's `summary` says whether the selected
//! tests pass before any mutation; when they do not, no count means anything.
//! Every other entry names its mutant and what became of it.
//!
//! Also the output of `cargo mutants --list --json [--diff]`: an array with
//! one object per mutant, read for its `name` (the text `--re` matches), its
//! `file`, the line its span starts on, the function it sits in (named by
//! its path inside the file: inline modules and impls, not file modules),
//! and, with `--diff`, the unified diff that makes it.
use crate::error::ParseError;
use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MutantsOutcome {
    pub total_mutants: u32,
    pub caught: u32,
    pub missed: u32,
    pub timeout: u32,
    pub unviable: u32,
    pub baseline: Baseline,
    /// Each mutant that ran, by the name `--list` gives it, in the file's order.
    pub ran: Vec<(String, Ran)>,
}

impl MutantsOutcome {
    /// The run's own counts in words, for an error that gives up its score.
    pub fn counts_text(&self) -> String {
        let MutantsOutcome { total_mutants, caught, missed, timeout, unviable, .. } = self;
        format!("{total_mutants} mutants: {caught} caught, {missed} missed, {timeout} timed out, {unviable} unviable")
    }
}

/// What became of one mutant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ran {
    Caught,
    Missed,
    Timeout,
    Unviable,
}

/// What the unmutated tree did under the selected tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Baseline {
    Passed,
    Failed,
    /// `--baseline skip`, or a file from a run that recorded none.
    NotRun,
}

#[derive(Deserialize)]
struct Lab {
    #[serde(default)]
    outcomes: Vec<ScenarioOutcome>,
    total_mutants: u32,
    #[serde(default)]
    caught: u32,
    #[serde(default)]
    missed: u32,
    #[serde(default)]
    timeout: u32,
    #[serde(default)]
    unviable: u32,
}

#[derive(Deserialize)]
struct ScenarioOutcome {
    scenario: serde_json::Value,
    summary: String,
}

pub fn parse_outcomes(json: &str) -> Result<MutantsOutcome, ParseError> {
    let lab: Lab = serde_json::from_str(json).map_err(|e| ParseError::Schema(format!("outcomes.json: {e}")))?;
    let counted = MutantsOutcome {
        total_mutants: lab.total_mutants,
        caught: lab.caught,
        missed: lab.missed,
        timeout: lab.timeout,
        unviable: lab.unviable,
        baseline: baseline_of(&lab.outcomes),
        ran: Vec::new(),
    };
    let ran: Result<Vec<_>, String> = lab.outcomes.iter().filter(|o| o.scenario != BASELINE).map(ran_of).collect();
    match ran {
        Ok(ran) => Ok(MutantsOutcome { ran, ..counted }),
        // Hours may be behind these counts, so they are not lost with the score.
        Err(e) => Err(ParseError::Schema(format!("outcomes.json: {e}; the run counted {}", counted.counts_text()))),
    }
}

/// The scenario of the unmutated tree.
const BASELINE: &str = "Baseline";

fn ran_of(o: &ScenarioOutcome) -> Result<(String, Ran), String> {
    let name =
        o.scenario["Mutant"]["name"].as_str().ok_or_else(|| format!("a scenario names no mutant: {}", o.scenario))?;
    let ran = match o.summary.as_str() {
        "CaughtMutant" => Ran::Caught,
        "MissedMutant" => Ran::Missed,
        "Timeout" => Ran::Timeout,
        "Unviable" => Ran::Unviable,
        other => return Err(format!("mutant `{name}` ended in `{other}`, which proob does not know")),
    };
    Ok((name.to_string(), ran))
}

/// One listed mutant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub name: String,
    /// Relative to the directory cargo-mutants ran in.
    pub file: String,
    /// 1-based line the mutated span starts on.
    pub line: usize,
    /// 1-based column it starts on.
    pub column: usize,
    /// What changes: `name` without the position before it.
    pub edit: String,
    /// The enclosing function's path inside its file, when there is one.
    pub function: Option<String>,
    /// The unified diff of `file`; empty without `--diff`.
    pub diff: String,
}

#[derive(Deserialize)]
struct Wire {
    name: String,
    file: String,
    span: Span,
    function: Option<Function>,
    #[serde(default)]
    diff: String,
}

#[derive(Deserialize)]
struct Span {
    start: Position,
}

#[derive(Deserialize)]
struct Position {
    line: usize,
    column: usize,
}

#[derive(Deserialize)]
struct Function {
    function_name: String,
}

/// The mutants `cargo mutants --list --json` printed, in its order.
pub fn parse_listing(json: &str) -> Result<Vec<Listed>, ParseError> {
    let listed: Vec<Wire> =
        serde_json::from_str(json).map_err(|e| ParseError::Schema(format!("cargo mutants --list --json: {e}")))?;
    Ok(listed
        .into_iter()
        .map(|w| {
            let Position { line, column } = w.span.start;
            let at = format!("{}:{line}:{column}: ", w.file);
            Listed {
                edit: w.name.strip_prefix(&at).unwrap_or(&w.name).to_string(),
                name: w.name,
                file: w.file,
                line,
                column,
                function: w.function.map(|f| f.function_name),
                diff: w.diff,
            }
        })
        .collect())
}

fn baseline_of(outcomes: &[ScenarioOutcome]) -> Baseline {
    match outcomes.iter().find(|o| o.scenario == BASELINE) {
        Some(b) if b.summary == "Success" => Baseline::Passed,
        Some(_) => Baseline::Failed,
        None => Baseline::NotRun,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_listed_names() {
        let json = r#"[{"name":"src/a.rs:4:5: replace f -> i64 with 0","package":"p","file":"src/a.rs","function":null,"span":{"start":{"line":4,"column":5},"end":{"line":4,"column":9}},"replacement":"0","genre":"FnValue"}]"#;
        let listed = parse_listing(json).expect("parses");
        assert_eq!(listed[0].name, "src/a.rs:4:5: replace f -> i64 with 0");
        assert_eq!((listed[0].column, listed[0].edit.as_str()), (5, "replace f -> i64 with 0"));
        let bare = parse_listing(&json.replace("src/a.rs:4:5: ", "")).expect("parses");
        assert_eq!(bare[0].edit, "replace f -> i64 with 0", "a name without its position is the edit");
        assert_eq!((listed[0].file.as_str(), listed[0].line, &listed[0].function), ("src/a.rs", 4, &None));
        assert_eq!(listed[0].diff, "", "no --diff");
        assert_eq!(parse_listing("[]").expect("parses"), Vec::new());
        assert!(parse_listing(r#"{"name":"x"}"#).is_err());
    }

    /// `tests/fixtures/kani/mutants_list.json`: `--list --json --diff` over the Kani fixture.
    #[test]
    fn reads_a_captured_listing_with_its_diffs() {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/kani");
        let json = std::fs::read_to_string(dir.join("mutants_list.json")).expect("captured listing");
        let listed = parse_listing(&json).expect("parses");
        assert!(!listed.is_empty());
        assert!(listed.iter().all(|m| m.file == "src/lib.rs" && m.line > 0 && m.diff.starts_with("--- src/lib.rs\n")));
        let first = &listed[0];
        assert_eq!(first.name, "src/lib.rs:6:5: replace clamp -> i32 with 0");
        assert_eq!((first.line, first.function.as_deref()), (6, Some("clamp")));
        assert!(first.diff.contains("\n+    0 /* ~ changed by cargo-mutants ~ */\n"), "{}", first.diff);
        assert!(listed.iter().any(|m| m.function.as_deref() == Some("verification::clamp_stays_within_bounds")));
    }

    #[test]
    fn reads_counts_and_the_baseline() {
        let json = r#"{"outcomes":[{"scenario":"Baseline","summary":"Success","log_path":"l","phase_results":[]},
            {"scenario":{"Mutant":{"name":"m","package":"p","file":"src/a.rs"}},"summary":"MissedMutant","log_path":"l","phase_results":[]}],
            "total_mutants":5,"missed":5,"caught":0,"timeout":0,"unviable":0,"success":0,"cargo_mutants_version":"27.1.0"}"#;
        let o = parse_outcomes(json).expect("parses");
        assert_eq!(
            o,
            MutantsOutcome {
                total_mutants: 5,
                caught: 0,
                missed: 5,
                timeout: 0,
                unviable: 0,
                baseline: Baseline::Passed,
                ran: vec![("m".to_string(), Ran::Missed)],
            }
        );
    }

    #[test]
    fn each_mutant_keeps_its_fate_and_an_unknown_one_keeps_the_counts() {
        let file = |last: &str| {
            let entry = |(name, summary): (&str, &str)| {
                format!(r#"{{"scenario":{{"Mutant":{{"name":"{name}"}}}},"summary":"{summary}"}}"#)
            };
            let ran =
                [("a", "CaughtMutant"), ("b", "MissedMutant"), ("c", "Timeout"), ("d", last)].map(entry).join(",");
            format!(
                r#"{{"outcomes":[{{"scenario":"Baseline","summary":"Success"}},{ran}],"total_mutants":4,"caught":1,"missed":1,"timeout":1,"unviable":1}}"#
            )
        };
        let fates: Vec<Ran> =
            parse_outcomes(&file("Unviable")).expect("parses").ran.into_iter().map(|(_, r)| r).collect();
        assert_eq!(fates, [Ran::Caught, Ran::Missed, Ran::Timeout, Ran::Unviable]);
        let Err(ParseError::Schema(why)) = parse_outcomes(&file("Exploded")) else {
            panic!("an unknown summary parsed")
        };
        for part in ["`d` ended in `Exploded`", "4 mutants: 1 caught, 1 missed, 1 timed out, 1 unviable"] {
            assert!(why.contains(part), "{part}: {why}");
        }
    }

    #[test]
    fn a_failed_baseline_and_an_absent_one_are_distinct() {
        let failed = r#"{"outcomes":[{"scenario":"Baseline","summary":"Failure"}],"total_mutants":0}"#;
        assert_eq!(parse_outcomes(failed).expect("parses").baseline, Baseline::Failed);
        let none = r#"{"outcomes":[],"total_mutants":0}"#;
        assert_eq!(parse_outcomes(none).expect("parses").baseline, Baseline::NotRun);
        assert!(parse_outcomes("{}").is_err());
    }
}
