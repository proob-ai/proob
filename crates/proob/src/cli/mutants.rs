//! A score's mutants for the reader of `run score`: all of them in `--json`,
//! and in text the survivors and the symbols left untried, bounded. Neither is
//! part of the record, which stays small whatever the scope holds.
use crate::cli::strength::one_line;
use proob_adapters::{MutantReport, MutantStatus};
use proob_facts::results::RunResultRecord;
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::BTreeMap;

const MAX_SURVIVORS: usize = 20;
const MAX_SYMBOLS: usize = 8;

/// The line `run --json` prints: the record, and for a score its mutants.
#[derive(Serialize)]
pub struct RunJ<'a> {
    #[serde(flatten)]
    pub record: &'a RunResultRecord,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mutants: Option<Vec<MutantJ<'a>>>,
}

#[derive(Serialize)]
pub struct MutantJ<'a> {
    name: &'a str,
    /// Relative to the repository's root.
    file: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    symbol: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    column: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    edit: Option<&'a str>,
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<&'a str>,
}

impl<'a> From<&'a MutantReport> for MutantJ<'a> {
    fn from(m: &'a MutantReport) -> MutantJ<'a> {
        MutantJ {
            name: &m.name,
            file: &m.file,
            symbol: m.symbol.as_deref(),
            line: m.line,
            column: m.column,
            edit: m.edit.as_deref(),
            status: match m.status {
                MutantStatus::Killed => "killed",
                MutantStatus::Survived => "survived",
                MutantStatus::Timeout => "timeout",
                MutantStatus::Unviable => "unviable",
                MutantStatus::Unsampled => "unsampled",
            },
            detail: m.detail.as_deref(),
        }
    }
}

/// The survivors, counted by symbol and then one a line, and the symbols of
/// the mutants not run; empty when there are neither.
pub fn text(mutants: &[MutantReport]) -> String {
    let of = |status| mutants.iter().filter(|m| m.status == status).collect::<Vec<_>>();
    let (survived, unsampled) = (of(MutantStatus::Survived), of(MutantStatus::Unsampled));
    let counted = |label: &str, some: &[&MutantReport]| match some.len() {
        0 => String::new(),
        n => format!("{label}{n}: {}\n", by_symbol(some)),
    };
    let lines: String = survived.iter().take(MAX_SURVIVORS).map(|m| format!("  {}\n", line(m))).collect();
    let more = match survived.len() {
        n if n > MAX_SURVIVORS => format!("  ... {} more survived; --json lists all {n}\n", n - MAX_SURVIVORS),
        _ => String::new(),
    };
    format!("{}{lines}{more}{}", counted("survived  ", &survived), counted("not run   ", &unsampled))
}

fn line(m: &MutantReport) -> String {
    let at = m.line.map_or(String::new(), |n| format!(":{n}"));
    let symbol = m.symbol.as_ref().map_or(String::new(), |s| format!(" [{s}]"));
    let detail = m.detail.as_ref().map_or(String::new(), |d| format!(" ({d})"));
    format!("{}{at}{symbol} {}{detail}", m.file, one_line(m.edit.as_ref().unwrap_or(&m.name)))
}

/// "Approve (18), Reject (11)", most first; a mutant outside every symbol counts for its file.
fn by_symbol(mutants: &[&MutantReport]) -> String {
    let counts = mutants.iter().fold(BTreeMap::<&str, usize>::new(), |mut c, m| {
        *c.entry(m.symbol.as_ref().unwrap_or(&m.file)).or_default() += 1;
        c
    });
    let mut groups: Vec<(&str, usize)> = counts.into_iter().collect();
    groups.sort_by_key(|(name, n)| (Reverse(*n), *name));
    let shown: Vec<String> = groups.iter().take(MAX_SYMBOLS).map(|(name, n)| format!("{name} ({n})")).collect();
    match groups.len().saturating_sub(MAX_SYMBOLS) {
        0 => shown.join(", "),
        more => format!("{}, and {more} more (--json lists them)", shown.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mutant(symbol: &str, line: usize, status: MutantStatus) -> MutantReport {
        MutantReport {
            name: format!("Spec.tla:{line}:9: replace < with <="),
            file: "model/Spec.tla".into(),
            symbol: Some(symbol.into()),
            line: Some(line),
            column: Some(9),
            edit: Some("replace < with <=".into()),
            status,
            detail: None,
        }
    }

    #[test]
    fn a_noisy_symbol_hides_no_other_and_the_list_is_bounded() {
        let survived = |symbol, n| (1..=n).map(move |i| mutant(symbol, i, MutantStatus::Survived));
        let all: Vec<MutantReport> = survived("Approve", 190)
            .chain(survived("Reject", 10))
            .chain((0..12).map(|i| mutant(&format!("Act{i:02}"), i, MutantStatus::Unsampled)))
            .chain([mutant("Act11", 99, MutantStatus::Unsampled), mutant("Killed", 1, MutantStatus::Killed)])
            .collect();
        let text = text(&all);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "survived  200: Approve (190), Reject (10)");
        assert_eq!(lines[1], "  model/Spec.tla:1 [Approve] replace < with <=");
        assert_eq!(lines[21], "  ... 180 more survived; --json lists all 200");
        assert_eq!(
            lines[22],
            "not run   13: Act11 (2), Act00 (1), Act01 (1), Act02 (1), Act03 (1), Act04 (1), Act05 (1), Act06 (1), and 4 more (--json lists them)"
        );
        assert_eq!(lines.len(), 23);
    }

    #[test]
    fn a_survivor_says_only_what_its_tool_said() {
        let python = MutantReport {
            name: "pkg.m.x_f__mutmut_1".into(),
            symbol: None,
            line: None,
            column: None,
            edit: None,
            detail: Some("not reached by the bound test".into()),
            ..mutant("", 0, MutantStatus::Survived)
        };
        assert_eq!(
            text(std::slice::from_ref(&python)),
            "survived  1: model/Spec.tla (1)\n  model/Spec.tla pkg.m.x_f__mutmut_1 (not reached by the bound test)\n"
        );
        let json = serde_json::to_value(MutantJ::from(&python)).expect("serializes");
        let expected = serde_json::json!({
            "name": "pkg.m.x_f__mutmut_1", "file": "model/Spec.tla", "status": "survived",
            "detail": "not reached by the bound test",
        });
        assert_eq!(json, expected, "nothing is made up for what mutmut leaves out");
        assert_eq!(text(&[mutant("A", 1, MutantStatus::Killed)]), "");
    }
}
