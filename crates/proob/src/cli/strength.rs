//! What a check's mutation score says of it: whether it can fail. `run score`,
//! the hint of `run check`, and `shadow report` all read a score here, so they
//! cannot disagree about one.
//!
//! "Cannot fail" is said only when every mutant in scope ran to an end and
//! none was killed. A mutant that timed out, or that the sample left out,
//! might have been the one the check catches.
use crate::cli::hash::Hashes;
use crate::cli::vocab::plural;
use proob_core::types::Kind;
use proob_facts::evidence::{EvidenceKind, OutcomeRecord};
use proob_facts::paths::RESULTS_DIR;
use proob_facts::results::{RESULTS_FILE, RunResultRecord, parse_results};
use serde::Serialize;
use std::path::Path;

/// Whether a check can fail: its latest local mutation score. `mutants` are
/// those that ran and built: killed, survived or timed out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Strength {
    NotScored,
    /// This proob has no strength measure for the check's language.
    NotMeasured,
    CanFail {
        killed: u32,
        mutants: u32,
        survived: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        unsampled: Option<u32>,
        /// The configured floor, when `killed` is below it.
        #[serde(skip_serializing_if = "Option::is_none")]
        kill_floor: Option<u32>,
    },
    /// Every mutant in scope ran to an end and none was killed.
    CannotFail {
        mutants: u32,
    },
    /// A sample ran and killed none; `unsampled` more were not run.
    NoneKilledInSample {
        mutants: u32,
        unsampled: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        timeout: Option<u32>,
    },
    /// Every mutant ran and none was killed, but `timeout` of them gave no verdict.
    NoneKilledWithTimeouts {
        mutants: u32,
        timeout: u32,
    },
    /// No mutant gave a verdict: none was listed, or all that ran were `unviable`.
    NothingToMutate {
        #[serde(skip_serializing_if = "Option::is_none")]
        unviable: Option<u32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        unsampled: Option<u32>,
    },
    Errored {
        reason: String,
    },
}

/// The local results, oldest first; a file that is missing or a line that does not parse is skipped.
pub fn records(root: &Path) -> Vec<RunResultRecord> {
    let text = std::fs::read_to_string(root.join(RESULTS_DIR).join(RESULTS_FILE)).unwrap_or_default();
    parse_results(&text).filter_map(|(_, r)| r.ok()).collect()
}

/// The newest score of exactly these files: the property, its check, and the
/// code in its scope, which is what a score mutates.
pub fn current(records: &[RunResultRecord], h: &Hashes, kill_floor: u32) -> Strength {
    let of_these = |r: &&RunResultRecord| {
        r.kind == EvidenceKind::Score
            && r.id == h.id
            && r.content_hash == h.content_hash
            && Some(&r.binding_hash) == h.binding_hash.as_ref()
            && Some(&r.scope_hash) == h.scope_hash.as_ref()
    };
    records.iter().rfind(of_these).map_or(Strength::NotScored, |r| strength_of(&r.outcome, kill_floor))
}

pub fn strength_of(o: &OutcomeRecord, kill_floor: u32) -> Strength {
    let some = |n: u32| (n > 0).then_some(n);
    match o {
        OutcomeRecord::Scored { killed, survived, timeout, unviable, unsampled } => {
            let unsampled = unsampled.and_then(some);
            match (*killed, killed + survived + timeout, unsampled) {
                (_, 0, _) => Strength::NothingToMutate { unviable: some(*unviable), unsampled },
                (0, mutants, Some(unsampled)) => {
                    Strength::NoneKilledInSample { mutants, unsampled, timeout: some(*timeout) }
                }
                (0, mutants, None) if *timeout > 0 => Strength::NoneKilledWithTimeouts { mutants, timeout: *timeout },
                (0, mutants, None) => Strength::CannotFail { mutants },
                (killed, mutants, unsampled) => Strength::CanFail {
                    killed,
                    mutants,
                    survived: *survived,
                    unsampled,
                    kill_floor: (killed < kill_floor).then_some(kill_floor),
                },
            }
        }
        OutcomeRecord::NoMutants => Strength::NothingToMutate { unviable: None, unsampled: None },
        OutcomeRecord::Errored { reason } => Strength::Errored { reason: one_line(reason) },
        _ => Strength::NotScored,
    }
}

/// What a check of this kind is called in a sentence.
fn noun(kind: Kind) -> &'static str {
    match kind {
        Kind::Test => "test",
        Kind::Proof => "proof",
        Kind::Model => "model property",
    }
}

impl Strength {
    /// The verdict in words; `rescore` is the whole command that scores this check.
    pub fn text(&self, kind: Kind, rescore: &str) -> String {
        let noun = noun(kind);
        match self {
            Strength::NotScored => format!("not scored yet: {rescore}"),
            Strength::NotMeasured => "proob does not measure this language's tests for strength yet".to_string(),
            Strength::CanFail { killed, mutants, unsampled, kill_floor: Some(floor), .. } => {
                let of = viable(*mutants, *unsampled);
                format!("below kill_floor: killed {killed} of {mutants} {of}, needs at least {floor}")
            }
            Strength::CanFail { killed, mutants, survived, unsampled, kill_floor: None } => {
                let share = match self.mostly_survived() {
                    true => format!(
                        "; {survived} survived: they may lie outside what it states, or show a missing assertion"
                    ),
                    false => String::new(),
                };
                format!("{noun} can fail: killed {killed} of {mutants} {}{share}", viable(*mutants, *unsampled))
            }
            Strength::CannotFail { mutants } => {
                let advice = match kind {
                    Kind::Test => "make it look at the code",
                    Kind::Proof => "make it constrain the code",
                    Kind::Model => "make it constrain the spec",
                };
                format!("{noun} cannot fail: killed 0 of {mutants} {}; {advice}", viable(*mutants, None))
            }
            Strength::NoneKilledInSample { mutants, unsampled, timeout } => format!(
                "not shown able to fail: killed 0 of {mutants} {}{}; the sample may miss what the {noun} reads: \
                 raise max_mutants in proob/config.toml and rescore: {rescore}",
                viable(*mutants, Some(*unsampled)),
                timeout.map_or(String::new(), |n| format!(", {n} timed out"))
            ),
            Strength::NoneKilledWithTimeouts { mutants, timeout } => format!(
                "not shown able to fail: killed 0 of {mutants} {}, {timeout} timed out, which is no verdict",
                viable(*mutants, None)
            ),
            Strength::NothingToMutate { unviable: Some(n), unsampled } => format!(
                "no viable mutants: all {n} {} were unviable, so nothing shows whether the {noun} can fail",
                sampled(*n, *unsampled)
            ),
            Strength::NothingToMutate { unviable: None, .. } => "nothing in its scope to mutate".to_string(),
            Strength::Errored { reason } => format!("score could not run: {reason}; retry: {rescore}"),
        }
    }

    /// The ten-column label `run` puts before the verdict.
    pub fn label(&self) -> &'static str {
        match self {
            Strength::CanFail { kill_floor: None, .. } if self.mostly_survived() => "note      ",
            Strength::CanFail { kill_floor: None, .. }
            | Strength::NotScored
            | Strength::NotMeasured
            | Strength::Errored { .. } => "strength  ",
            Strength::CanFail { .. }
            | Strength::CannotFail { .. }
            | Strength::NoneKilledInSample { .. }
            | Strength::NoneKilledWithTimeouts { .. }
            | Strength::NothingToMutate { .. } => "warning   ",
        }
    }

    fn mostly_survived(&self) -> bool {
        matches!(self, Strength::CanFail { survived, mutants, .. } if u64::from(*survived) * 2 > u64::from(*mutants))
    }
}

/// "viable mutants", or for a sampled score what the sample left out. The run's
/// own line counts the unviable too, so the word keeps the two apart.
fn viable(mutants: u32, unsampled: Option<u32>) -> String {
    format!("viable {}", sampled(mutants, unsampled))
}

fn sampled(mutants: u32, unsampled: Option<u32>) -> String {
    let s = plural(u64::from(mutants));
    match unsampled {
        None => format!("mutant{s}"),
        Some(n) => format!("sampled mutant{s} ({n} more in scope not run)"),
    }
}

/// Whitespace collapsed, at most 120 characters.
pub fn one_line(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(120) {
        Some((cut, _)) => format!("{}…", &flat[..cut]),
        None => flat,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scored(killed: u32, survived: u32, timeout: u32, unviable: u32, unsampled: u32) -> OutcomeRecord {
        OutcomeRecord::Scored { killed, survived, timeout, unviable, unsampled: Some(unsampled) }
    }

    fn said(o: &OutcomeRecord, floor: u32) -> String {
        let s = strength_of(o, floor);
        format!("{}{}", s.label(), s.text(Kind::Test, "RESCORE"))
    }

    #[test]
    fn cannot_fail_is_said_only_when_every_mutant_ran_to_an_end() {
        assert_eq!(
            said(&scored(0, 4, 0, 3, 0), 1),
            "warning   test cannot fail: killed 0 of 4 viable mutants; make it look at the code"
        );
        for (o, part) in [
            (scored(0, 0, 5, 0, 0), "killed 0 of 5 viable mutants, 5 timed out"),
            (scored(0, 4, 1, 0, 0), "killed 0 of 5 viable mutants, 1 timed out"),
            (scored(0, 29, 0, 1, 90), "killed 0 of 29 viable sampled mutants (90 more in scope not run); "),
            (scored(0, 2, 1, 0, 9), "killed 0 of 3 viable sampled mutants (9 more in scope not run), 1 timed out; "),
        ] {
            let text = said(&o, 1);
            assert!(text.starts_with("warning   not shown able to fail: ") && text.contains(part), "{text}");
            assert!(!text.contains("cannot fail"), "{text}");
        }
        // A sample that left something out can be raised; a timeout cannot be sampled away.
        assert!(
            said(&scored(0, 17, 0, 13, 143), 1)
                .ends_with("raise max_mutants in proob/config.toml and rescore: RESCORE")
        );
        assert!(!said(&scored(0, 0, 5, 0, 0), 1).contains("max_mutants"));
    }

    #[test]
    fn a_score_with_no_viable_mutant_says_nothing_of_the_check() {
        assert_eq!(
            said(&scored(0, 0, 0, 4, 0), 1),
            "warning   no viable mutants: all 4 mutants were unviable, so nothing shows whether the test can fail"
        );
        assert!(
            said(&scored(0, 0, 0, 4, 7), 1).contains("all 4 sampled mutants (7 more in scope not run) were unviable")
        );
        assert_eq!(strength_of(&OutcomeRecord::NoMutants, 1).text(Kind::Test, ""), "nothing in its scope to mutate");
    }

    #[test]
    fn kills_are_read_against_the_floor_and_the_survivors() {
        assert_eq!(said(&scored(9, 3, 0, 3, 0), 1), "strength  test can fail: killed 9 of 12 viable mutants");
        assert_eq!(said(&scored(5, 5, 0, 0, 0), 1), "strength  test can fail: killed 5 of 10 viable mutants");
        assert_eq!(
            said(&scored(2, 8, 0, 0, 0), 1),
            "note      test can fail: killed 2 of 10 viable mutants; 8 survived: they may lie outside what it states, or show a missing assertion"
        );
        assert_eq!(
            said(&scored(2, 8, 0, 0, 0), 3),
            "warning   below kill_floor: killed 2 of 10 viable mutants, needs at least 3"
        );
        let sample = strength_of(&scored(9, 12, 8, 1, 382), 1).text(Kind::Model, "");
        assert_eq!(
            sample,
            "model property can fail: killed 9 of 29 viable sampled mutants (382 more in scope not run)"
        );
    }

    /// `report.json` readers match on these.
    #[test]
    fn the_json_states_keep_their_names_and_gain_only_optional_fields() {
        let json = |o: &OutcomeRecord| serde_json::to_value(strength_of(o, 1)).expect("serializes");
        for (o, expected) in [
            (
                scored(9, 3, 0, 0, 0),
                serde_json::json!({ "state": "can_fail", "killed": 9, "mutants": 12, "survived": 3 }),
            ),
            (scored(0, 4, 0, 0, 0), serde_json::json!({ "state": "cannot_fail", "mutants": 4 })),
            (
                scored(0, 17, 0, 13, 143),
                serde_json::json!({ "state": "none_killed_in_sample", "mutants": 17, "unsampled": 143 }),
            ),
            (
                scored(0, 1, 4, 0, 0),
                serde_json::json!({ "state": "none_killed_with_timeouts", "mutants": 5, "timeout": 4 }),
            ),
            (OutcomeRecord::NoMutants, serde_json::json!({ "state": "nothing_to_mutate" })),
        ] {
            assert_eq!(json(&o), expected);
        }
    }

    #[test]
    fn only_the_newest_score_of_these_very_files_counts() {
        let record = |kind: &str, scope: &str, outcome: &str| {
            let line = format!(
                r#"{{"schema_version":1,"id":"X","kind":"{kind}","algo":"sha256","content_hash":"c","binding_hash":"b","scope_hash":"{scope}","outcome":{outcome}}}"#
            );
            proob_facts::results::parse_result(&line).expect("a valid record")
        };
        let hashes = Hashes {
            id: "X".into(),
            path: String::new(),
            algo: crate::cli::hash::Algos { content: "", binding: "", scope: "" },
            content_hash: "c".into(),
            binding_hash: Some("b".into()),
            binding_files: Vec::new(),
            scope_hash: Some("now".into()),
            scope_files: Vec::new(),
        };
        let killed = r#"{"result":"scored","killed":2,"survived":0,"timeout":0,"unviable":0}"#;
        let errored = r#"{"result":"errored","reason":"no  cargo-mutants"}"#;
        let before = record("score", "before the edit", killed);
        let check = record("check", "now", r#"{"result":"no_counterexample","budget":1}"#);
        assert_eq!(current(&[before.clone(), check], &hashes, 1), Strength::NotScored);
        let now = record("score", "now", killed);
        assert!(matches!(current(&[before, now.clone()], &hashes, 1), Strength::CanFail { killed: 2, .. }));
        let text = current(&[now, record("score", "now", errored)], &hashes, 1).text(Kind::Test, "RESCORE");
        assert_eq!(text, "score could not run: no cargo-mutants; retry: RESCORE");
    }
}
