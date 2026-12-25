//! What the adapter knows about proptest: the environment variables that
//! make a run reproducible from the seed alone, and the shape of its failure
//! message, from which the witness is read.
use crate::{Budget, Count};

pub const RNG_SEED: &str = "PROPTEST_RNG_SEED";
pub const CASES: &str = "PROPTEST_CASES";
pub const DISABLE_FAILURE_PERSISTENCE: &str = "PROPTEST_DISABLE_FAILURE_PERSISTENCE";
/// No proptest knows this variable, so each reading of the environment says it ignores it.
pub const MARKER: &str = "PROPTEST_PROOB";
/// A [`CASES`] that is no number: proptest keeps the test's own count and prints it.
pub const OWN_COUNT: &str = "own";

/// The count a test run under [`OWN_COUNT`] set for itself, from what
/// proptest printed: one line for its default config, then one per
/// `proptest!` block entered. A test that never passes its config through the
/// environment (`TestRunner::new`, `#[property_test]`, proptest before 1.2)
/// prints the first alone, and several blocks may disagree: `Unread`. A plain
/// test prints nothing at all.
// shortcut: a `TestRunner` beside a `proptest!` in one test goes unseen; ask proptest to report counts if that misleads.
pub fn own_count(printed: &str) -> Count {
    known(printed, blocks_count(printed))
}

fn blocks_count(printed: &str) -> Option<Budget> {
    let line = format!("proptest: The env-var {CASES}={OWN_COUNT} can't be parsed as u32, using default of ");
    let said: Vec<Option<u32>> = printed
        .lines()
        .filter_map(|l| l.trim().strip_prefix(&line))
        .map(|n| n.strip_suffix('.').and_then(|n| n.parse().ok()))
        .collect();
    let (_default, blocks) = said.split_first()?;
    let first = blocks.first().copied().flatten()?;
    blocks.iter().all(|n| *n == Some(first)).then_some(Budget(first))
}

/// proptest starts every line it prints with its name; [`MARKER`] makes it print one, whatever it says of the count.
fn known(printed: &str, count: Option<Budget>) -> Count {
    match count {
        Some(n) => Count::Cases(n),
        None if printed.lines().any(|l| l.trim().starts_with("proptest: ")) => Count::Unread,
        None => Count::NoCases,
    }
}

/// The count of a run under a numeric [`CASES`]. It reached the test's config
/// if [`MARKER`] was read for the default config and again for the test's.
pub fn given_count(printed: &str, given: Budget) -> Count {
    let line = format!("proptest: Ignoring unknown env-var {MARKER}.");
    known(printed, (printed.lines().filter(|l| l.trim() == line).count() >= 2).then_some(given))
}

const INPUT_MARK: &str = "minimal failing input:";
const WHY_MARK: &str = "Test failed:";

/// The witness text for a failed case: for a proptest failure, the shrunk
/// input and the reason (`x = 1, (lo, hi) = (0, 0); clamp_to(1, 0, 0) = 1`);
/// for any other failing test, the panic message without its location line
/// and backtrace note.
pub fn witness_text(message: &str, body: &str) -> String {
    match body.find(INPUT_MARK) {
        Some(at) => {
            let input = collapse(until_stats(&body[at + INPUT_MARK.len()..]));
            match why(body) {
                Some(why) => format!("{input}; {why}"),
                None => input,
            }
        }
        None => panic_text(message, body),
    }
}

fn until_stats(text: &str) -> &str {
    let end = text
        .lines()
        .scan(0usize, |offset, line| {
            let start = *offset;
            *offset += line.len() + 1;
            Some((start, line))
        })
        .find(|(_, line)| line.trim_start().starts_with("successes:"))
        .map_or(text.len(), |(start, _)| start);
    &text[..end]
}

/// Lines joined, with the spacing a pretty-printed `{:#?}` adds removed.
fn collapse(text: &str) -> String {
    let joined: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    joined
        .join(" ")
        .replace("( ", "(")
        .replace(", )", ")")
        .replace(" )", ")")
        .replace("[ ", "[")
        .replace(", ]", "]")
        .replace(" ]", "]")
}

fn why(body: &str) -> Option<String> {
    let line = body.lines().find(|l| l.trim_start().starts_with(WHY_MARK))?;
    Some(line.trim_start()[WHY_MARK.len()..].trim().trim_end_matches('.').to_string())
}

fn panic_text(message: &str, body: &str) -> String {
    let lines: Vec<&str> = body
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("thread '") && !l.starts_with("note: run with"))
        .collect();
    if lines.is_empty() { message.trim().to_string() } else { lines.join("; ") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proptest_failure_yields_input_and_reason() {
        let body = "thread 'clamp' panicked at tests/props.rs:11:1:\nTest failed: clamp_to(1, 0, 0) = 1 at tests/props.rs:22.\nminimal failing input: x = 1, (lo, hi) = (\n    0,\n    0,\n)\nsuccesses: 5\nlocal rejects: 0\n";
        assert_eq!(
            witness_text("ignored", body),
            "x = 1, (lo, hi) = (0, 0); clamp_to(1, 0, 0) = 1 at tests/props.rs:22"
        );
    }

    #[test]
    fn a_count_is_read_only_from_a_config_that_took_the_environment() {
        let said = |counts: &[&str]| -> String {
            counts
                .iter()
                .map(|n| {
                    format!("proptest: The env-var PROPTEST_CASES=own can't be parsed as u32, using default of {n}.\n")
                })
                .collect()
        };
        assert_eq!(own_count(&said(&["256", "3000"])), Count::Cases(Budget(3000)));
        assert_eq!(own_count(&said(&["256", "256"])), Count::Cases(Budget(256)));
        assert_eq!(own_count(&said(&["256"])), Count::Unread, "only the default config was read");
        assert_eq!(own_count(&said(&["256", "3000", "50"])), Count::Unread, "two blocks, two counts");
        assert_eq!(
            own_count(&said(&["256", "3000"]).replace("using default of", "keeping")),
            Count::Unread,
            "another wording"
        );
        assert_eq!(own_count(""), Count::NoCases, "a plain test");
        let ignored = "proptest: Ignoring unknown env-var PROPTEST_PROOB.\n";
        let given = |printed: &str| given_count(printed, Budget(40));
        assert_eq!(given(&ignored.repeat(2)), Count::Cases(Budget(40)));
        assert_eq!(given(ignored), Count::Unread);
        assert_eq!(given(""), Count::NoCases);
    }

    #[test]
    fn plain_panic_yields_its_message() {
        let body = "thread 'exact' panicked at tests/u.rs:7:5:\nassertion `left == right` failed\n  left: 1\n right: 2\nnote: run with `RUST_BACKTRACE=1`\n";
        assert_eq!(
            witness_text("thread 'exact' panicked", body),
            "assertion `left == right` failed; left: 1; right: 2"
        );
        assert_eq!(witness_text("short", ""), "short");
    }
}
