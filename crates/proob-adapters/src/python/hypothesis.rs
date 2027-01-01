//! What the adapter knows about Hypothesis: the settings profile proob
//! registers through a plugin module it writes per run, the pytest options
//! that load the profile and fix the seed, the environment that keeps
//! `.hypothesis/` out of the tree, and the shape of a failure's text, from
//! which the witness is read.
use crate::{Budget, Cases};

pub const PROFILE: &str = "proob";
pub const PLUGIN_MODULE: &str = "proob_hypothesis";
pub const PLUGIN_FILE: &str = "proob_hypothesis.py";
pub const PROFILE_OPTION: &str = "--hypothesis-profile";
pub const SEED_OPTION: &str = "--hypothesis-seed";
/// Where Hypothesis keeps its example database and failure patches; pointed
/// at a temporary directory so a run writes nothing into the repository.
pub const STORAGE_DIR_ENV: &str = "HYPOTHESIS_STORAGE_DIRECTORY";
pub const NO_BYTECODE_ENV: &str = "PYTHONDONTWRITEBYTECODE";

/// The plugin module: registers the `proob` profile that
/// `--hypothesis-profile proob` loads. No example database, so the seed alone
/// replays a run (the analogue of `PROPTEST_DISABLE_FAILURE_PERSISTENCE`); no
/// deadline, so wall-clock noise never fails a test; `print_blob`, so the
/// failure text carries the reproduction decorator.
///
/// It also records, for every test it runs, what Hypothesis actually did
/// ([`RECORDS_FILE`] beside the module, one line per [`Ran`]): a test's own
/// `@settings` overrides the profile, and a plain test never runs Hypothesis
/// at all, so the budget alone does not say how many examples ran.
///
/// In a check (`Some`) the profile takes the larger of the minimum and the
/// count of the profile the project loads, or with `--budget` that number,
/// which then also replaces the test's own. A score (`None`) runs
/// [`Budget::DEFAULT`] or the test's own.
pub fn plugin_text(cases: Option<Cases>) -> String {
    let (budget, raise, exact) = match cases {
        None => (Budget::DEFAULT, "False", "False"),
        Some(Cases::AtLeast(b)) => (b, "True", "False"),
        Some(Cases::Exactly(b)) => (b, "False", "True"),
    };
    format!(
        "\"\"\"Written by proob for one run; never read from the repository.\"\"\"\n\
         from hypothesis import settings\n\
         \n\
         settings.register_profile(\n\
         \x20   \"{PROFILE}\",\n\
         \x20   max_examples={},\n\
         \x20   database=None,\n\
         \x20   deadline=None,\n\
         \x20   derandomize=False,\n\
         \x20   print_blob=True,\n\
         )\n\
         _CASES, _RAISE, _EXACT = {}, {raise}, {exact}\n\
         {RECORDER}",
        budget.0, budget.0
    )
}

/// The file, beside the plugin module, its recorder appends to.
pub const RECORDS_FILE: &str = "examples.tsv";

/// The recorder: a pytest hook innermost around each test call (`trylast`,
/// so inside Hypothesis's own, whose statistics callback it chains to). Per
/// Hypothesis run it writes the valid examples of the reuse and generate
/// phases and why the engine stopped; a test with no run writes `-`. A
/// statistics format it cannot read is recorded as `-` too, so it errs
/// closed.
const RECORDER: &str = r#"
import os as _os

import pytest as _pytest
from hypothesis import Phase as _Phase
from hypothesis.statistics import collector as _collector

try:
    from hypothesis import is_hypothesis_test as _is_given
except ImportError:  # older Hypothesis
    from hypothesis.internal.detection import is_hypothesis_test as _is_given

_RECORDS = _os.path.join(_os.path.dirname(_os.path.abspath(__file__)), "examples.tsv")
_EXHAUSTED = "nothing left to do"


def _clean(text):
    return " ".join(str(text).split())


def _valid(stats):
    try:
        return str(sum(
            1
            for phase in ("reuse", "generate")
            for case in stats.get(phase + "-phase", {}).get("test-cases", [])
            if case["status"] == "valid"
        ))
    except Exception:
        return "-"


@_pytest.hookimpl(trylast=True)
def pytest_configure(config):
    # After Hypothesis's own hook and the project's: settings.default is the project's profile.
    cases = max(_CASES, settings.default.max_examples) if _RAISE else _CASES
    settings.register_profile("proob", settings.get_profile("proob"), max_examples=cases)
    settings.load_profile("proob")


if int(_pytest.__version__.split(".")[0]) >= 7:  # older: another signature, and Hypothesis does not warn

    @_pytest.hookimpl(tryfirst=True)
    def pytest_ignore_collect(collection_path):
        # Hypothesis skips its folder with a warning, which stops a project that makes warnings errors.
        return True if collection_path.name == ".hypothesis" else None


@_pytest.hookimpl(hookwrapper=True, trylast=True)
def pytest_runtest_call(item):
    obj = getattr(item, "obj", None)
    given = obj is not None and _is_given(obj)
    own = getattr(obj, "_hypothesis_internal_use_settings", None) if given else None
    if own is not None and _EXACT:
        own = obj._hypothesis_internal_use_settings = settings(own, max_examples=_CASES)
    current = own if own is not None else settings.default
    runs = []
    outer = _collector.value

    def note(stats):
        runs.append(stats)
        if outer is not None:
            outer(stats)

    with _collector.with_value(note):
        yield
    limit = str(current.max_examples) if given else "-"
    generates = _Phase.generate in current.phases
    lines = [
        "\t".join([
            _clean(item.name),
            "1" if given else "0",
            limit,
            _valid(stats),
            "1" if generates and stats.get("stopped-because") == _EXHAUSTED else "0",
            _clean(stats.get("stopped-because", "")),
        ])
        for stats in runs
    ] or ["\t".join([_clean(item.name), "1" if given else "0", limit, "-", "0", ""])]
    with open(_RECORDS, "a", encoding="utf-8") as f:
        f.write("".join(line + "\n" for line in lines))
"#;

/// One line of [`RECORDS_FILE`]: one Hypothesis run inside a test call, or
/// the test call alone when Hypothesis never ran in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ran {
    /// pytest's item name: the function, with its parametrization.
    pub name: String,
    /// The test is a Hypothesis `@given` test.
    pub given: bool,
    /// The `max_examples` in force for the test (its own `@settings`, else proob's profile).
    pub max_examples: Option<u32>,
    /// Valid examples the run tried; `None` when Hypothesis never ran or its statistics were unreadable.
    pub valid: Option<u32>,
    /// The engine stopped because the search space was used up, not at a limit.
    pub exhausted: bool,
    /// Hypothesis's own words for why it stopped.
    pub stopped: String,
}

/// The recorder's lines; a line it did not write (too few fields) is skipped.
pub fn parse_records(text: &str) -> Vec<Ran> {
    text.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.splitn(6, '\t').collect();
            let [name, given, max, valid, exhausted, stopped] = f.as_slice() else { return None };
            Some(Ran {
                name: (*name).to_string(),
                given: *given == "1",
                max_examples: max.parse().ok(),
                valid: valid.parse().ok(),
                exhausted: *exhausted == "1",
                stopped: (*stopped).to_string(),
            })
        })
        .collect()
}

/// The lines Hypothesis puts in front of the shrunk input, by version
/// (6.169 says `Failing test case:`; earlier releases `Falsifying example:`).
const INPUT_MARKS: [&str; 3] = ["Failing test case:", "Falsifying example:", "Falsifying explicit example:"];
/// Hypothesis exceptions raised when generation could not proceed without
/// finding a failing input.
const GAVE_UP_ERRORS: [&str; 2] = ["hypothesis.errors.FailedHealthCheck", "hypothesis.errors.Unsatisfiable"];

/// Why a failed case is no counterexample: Hypothesis raised
/// `FailedHealthCheck` or `Unsatisfiable` without finding a failing input. A
/// failure that carries a failing example mark (`Failing test case:`,
/// `Falsifying example:`, `Falsifying explicit example:`) still broke the
/// property and returns `None`.
pub fn gave_up(message: &str, body: &str) -> Option<String> {
    if has_input(message, body) {
        return None;
    }
    let line = reason(message, body);
    let (error, detail) = GAVE_UP_ERRORS.iter().find_map(|prefix| {
        let rest = line.strip_prefix(prefix)?;
        if rest.is_empty() { Some((*prefix, "")) } else { rest.strip_prefix(':').map(|d| (*prefix, d.trim())) }
    })?;
    let name = error.rsplit('.').next().unwrap_or(error);
    if detail.is_empty() {
        Some(format!("Hypothesis raised {name} without finding a failing input"))
    } else {
        Some(format!("Hypothesis raised {name}: {detail}"))
    }
}

fn has_input(message: &str, body: &str) -> bool {
    let marked = |text: &str| clean_lines(text).iter().any(|l| INPUT_MARKS.iter().any(|m| l.starts_with(m)));
    marked(message) || marked(body)
}

/// The witness text for a failed case: for a Hypothesis failure, the shrunk
/// arguments and the failure's first line (`takes=[6]; AssertionError: took 6
/// with 5 left`); for any other failing test, that first line alone. Only
/// those two parts are taken because pytest's assertion introspection prints
/// object addresses (`<TokenBucket object at 0x…>`), which would make two
/// runs of one seed disagree.
pub fn witness_text(message: &str, body: &str) -> String {
    let reason = reason(message, body);
    let input = input_block(&clean_lines(message)).or_else(|| input_block(&clean_lines(body)));
    match input {
        Some(input) if reason.is_empty() => input,
        Some(input) => format!("{input}; {reason}"),
        None => reason,
    }
}

/// The failure's first line: the report's message, else the first `E ` line
/// of the traceback (the body's other lines are source context), else its
/// first line of anything.
fn reason(message: &str, body: &str) -> String {
    first_line(message)
        .or_else(|| body.lines().map(str::trim).find_map(|l| l.strip_prefix("E ")).map(|l| l.trim().to_string()))
        .or_else(|| first_line(body))
        .unwrap_or_default()
}

/// Lines with pytest's `E ` failure prefix removed and trimmed.
fn clean_lines(text: &str) -> Vec<String> {
    text.lines().map(|l| l.trim().strip_prefix("E ").map_or_else(|| l.trim(), str::trim).to_string()).collect()
}

fn first_line(text: &str) -> Option<String> {
    clean_lines(text).into_iter().find(|l| !l.is_empty())
}

/// The arguments of the `test_x(\n    a=1,\n    b=2,\n)` block after a mark.
fn input_block(lines: &[String]) -> Option<String> {
    let at = lines.iter().position(|l| INPUT_MARKS.iter().any(|m| l.starts_with(m)))?;
    let head = &lines[at];
    if let Some(inline) = head.find('(').filter(|_| head.ends_with(')')).map(|i| &head[i + 1..head.len() - 1]) {
        return Some(if inline.is_empty() {
            head.rsplit(':').next().unwrap_or(head).trim().to_string()
        } else {
            inline.to_string()
        });
    }
    let end = lines[at + 1..].iter().position(|l| l == ")").map(|i| at + 1 + i)?;
    let args: Vec<&str> = lines[at + 1..end].iter().filter_map(|l| uncommented(l)).collect();
    let joined = args.join(" ");
    let joined = joined.trim_end_matches(',');
    Some(if joined.is_empty() {
        head.rsplit(':').next().unwrap_or(head).trim().to_string()
    } else {
        joined.to_string()
    })
}

/// An argument line without Hypothesis's explain-phase comments: a line that
/// is only a comment (`# The test always failed when …`) is dropped, and a
/// trailing `  # or any other generated value` is cut. Hypothesis separates
/// those comments with two spaces, which a `#` inside a value's repr never has.
fn uncommented(line: &str) -> Option<&str> {
    let line = line.split("  # ").next().unwrap_or(line).trim();
    (!line.is_empty() && !line.starts_with('#')).then_some(line)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MESSAGE: &str = "AssertionError: took 6 with 5 left\nassert -1 >= 0\n +  where -1 = <interval.bucket.TokenBucket object at 0x10bc13ad0>.tokens\nFailing test case: test_bucket_never_goes_negative(\n    takes=[6],\n)\n\nYou can reproduce this test case by temporarily adding @reproduce_failure('6.169.4', b'AAFBBgA=') as a decorator on your test function";

    #[test]
    fn explain_phase_comments_are_not_part_of_the_witness() {
        let message = "AssertionError: x\nFailing test case: test_bump(\n    # The test always failed when commented parts were varied together.\n    version=Version(\n        0,  # or any other generated value\n        1,\n    ),\n    token='a#b',  # or any other generated value\n)\n";
        assert_eq!(witness_text(message, ""), "version=Version( 0, 1, ), token='a#b'; AssertionError: x");
    }

    #[test]
    fn hypothesis_failure_yields_input_and_reason_without_addresses() {
        assert_eq!(witness_text(MESSAGE, ""), "takes=[6]; AssertionError: took 6 with 5 left");
        let body = "    def test_x(a, b):\n>       assert a < b\nE       assert 2 < 1\nE       Falsifying example: test_x(\nE           a=2,\nE           b=1,\nE       )\n";
        assert_eq!(witness_text("", body), "a=2, b=1; assert 2 < 1");
        assert_eq!(
            witness_text("ZeroDivisionError: division by zero\nFalsifying example: test_x()", ""),
            "test_x(); ZeroDivisionError: division by zero"
        );
    }

    #[test]
    fn plain_failure_yields_its_first_line() {
        assert_eq!(witness_text("assert 1 == 2\n +  where 1 = f()", ""), "assert 1 == 2");
        assert_eq!(witness_text("", "E   AssertionError\n"), "AssertionError");
    }

    #[test]
    fn hypothesis_health_check_and_unsatisfiable_without_example_are_gave_up() {
        let hc = "hypothesis.errors.FailedHealthCheck: It looks like this test is filtering out a lot of inputs.\n\nMore details";
        assert!(
            gave_up(hc, "").is_some_and(|w| w.contains("FailedHealthCheck") && w.contains("filtering out a lot")),
            "{:?}",
            gave_up(hc, "")
        );

        let unsat = "hypothesis.errors.Unsatisfiable: Unable to satisfy assumptions of test_x.";
        assert!(
            gave_up(unsat, "").is_some_and(|w| w.contains("Unsatisfiable") && w.contains("Unable to satisfy")),
            "{:?}",
            gave_up(unsat, "")
        );

        assert!(
            gave_up("", "E   hypothesis.errors.Unsatisfiable: Unable to satisfy assumptions\n").is_some(),
            "fallback to body E line"
        );
        assert!(gave_up("hypothesis.errors.FailedHealthCheck", "").is_some());

        // Raised on a concrete input (with Failing test case / Falsifying example): stays Counterexample.
        let on_input = "hypothesis.errors.Unsatisfiable: raised inside test\nFailing test case: test_x(\n    x=0,\n)";
        assert_eq!(gave_up(on_input, ""), None);
        let legacy_on_input =
            "hypothesis.errors.FailedHealthCheck: raised inside test\nFalsifying example: test_x(\n    x=0,\n)";
        assert_eq!(gave_up(legacy_on_input, ""), None);

        // Genuine failures without Hypothesis generator errors stay Counterexample.
        assert_eq!(gave_up(MESSAGE, ""), None);
        assert_eq!(gave_up("assert 1 == 2", ""), None);
        assert_eq!(gave_up("ValueError: bad input", ""), None);
    }

    #[test]
    fn records_read_back_and_a_torn_line_is_skipped() {
        let text = "test_a[1]\t1\t1\t1\t0\tsettings.max_examples=1\ntest_b\t0\t-\t-\t0\t\ntest_c\t1\n";
        assert_eq!(
            parse_records(text),
            vec![
                Ran {
                    name: "test_a[1]".into(),
                    given: true,
                    max_examples: Some(1),
                    valid: Some(1),
                    exhausted: false,
                    stopped: "settings.max_examples=1".into()
                },
                Ran {
                    name: "test_b".into(),
                    given: false,
                    max_examples: None,
                    valid: None,
                    exhausted: false,
                    stopped: String::new()
                },
            ]
        );
    }

    #[test]
    fn plugin_carries_the_budget_and_the_profile_name() {
        let text = plugin_text(Some(Cases::Exactly(Budget(40))));
        assert!(
            text.contains("max_examples=40,")
                && text.contains("\"proob\",")
                && text.contains("database=None")
                && text.contains(RECORDS_FILE),
            "{text}"
        );
    }
}
