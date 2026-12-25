//! What the adapter knows about rapid (pgregory.net/rapid), read from v1.3.0:
//! the environment that sets a run's count and seed, and what it prints.
use crate::{Budget, Cases, Count, Seed};
use std::path::Path;

pub const MODULE: &str = "pgregory.net/rapid";
/// The first release that reads the environment; an older one ignores it without a word.
pub const FIRST_WITH_ENV: (u32, u32) = (1, 3);
pub const CHECKS: &str = "RAPID_CHECKS";
pub const SEED: &str = "RAPID_SEED";
/// Write no failure file under `testdata/rapid`.
pub const NO_FAILFILE: &str = "RAPID_NOFAILFILE";
pub const FAILFILE: &str = "RAPID_FAILFILE";

const DRAW: &str = "draw ";
const FLAKY: &str = "flaky test, can not reproduce a failure";
const STARVED: &str = "only generated ";
/// How far `testing` indents a logged line; its further lines go twice as far.
const INDENT: &str = "    ";
const FURTHER: &str = "        ";
const LEFT_OUT: &str = "what the program itself printed is left out";
const REPRODUCE: &str = "To reproduce, specify";
const OUTPUT: &str = "Failed test output:";
/// The labels of a testify report.
const TESTIFY: [&str; 4] = ["Error Trace:", "Error:", "Test:", "Messages:"];

/// The count and seed a run asks rapid for, and the count a pass must show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ask {
    pub checks: Budget,
    pub seed: Seed,
    /// A test's own count, set in its code, wins over [`CHECKS`]; it stands
    /// when it is no lower than this.
    pub least: Budget,
}

/// `inherited` is the count the user's own environment sets.
pub fn ask(cases: Cases, seed: Seed, inherited: Option<&str>) -> Ask {
    let own = inherited.and_then(|v| v.parse().ok()).map_or(Budget(0), Budget);
    let (checks, least) = match cases {
        Cases::Exactly(n) => (n, n.min(Budget::DEFAULT)),
        Cases::AtLeast(n) => (n.max(own), n.min(Budget::DEFAULT).max(own)),
    };
    // rapid reads 0 as "a random seed".
    Ask { checks, seed: Seed(seed.0.max(1)), least }
}

fn after_place<'a>(line: &'a str, separator: &str) -> Option<&'a str> {
    let (place, text) = line.trim_start().split_once(separator)?;
    let (file, n) = place.rsplit_once(':')?;
    (file.ends_with(".go") && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).then_some(text)
}

/// What rapid itself says on such a line, also behind text the code under test
/// printed without a newline (`progress: 50%    x_test.go:11: [rapid] OK, …`).
// shortcut: a test can log such a line itself; it can only lower the count of a test that also runs rapid.
fn said(line: &str) -> Option<&str> {
    after_place(line, ": [rapid] ")
}

/// The number in `OK, passed 256 tests (1ms)`.
fn passed(said: &str) -> Option<u32> {
    said.strip_prefix("OK, passed ")?.split_once(" tests")?.0.parse().ok()
}

/// The last thing rapid said that is no count proob can read.
pub fn unread(printed: &str) -> Option<&str> {
    printed.lines().filter_map(said).rfind(|t| passed(t).is_none())
}

/// The cases a passing test ran: the fewest any of its `rapid.Check` calls passed.
pub fn count(printed: &str) -> Count {
    let said: Vec<&str> = printed.lines().filter_map(said).collect();
    let counts: Option<Vec<u32>> = said.iter().filter(|t| t.starts_with("OK, passed ")).map(|t| passed(t)).collect();
    match counts.map(|c| c.into_iter().min()) {
        Some(Some(n)) => Count::Cases(Budget(n)),
        Some(None) if said.is_empty() => Count::NoCases,
        _ => Count::Unread,
    }
}

/// Why a failed test is no counterexample: rapid gave up, or its failure did not come back.
pub fn gave_up(printed: &str) -> Option<String> {
    let said: Vec<&str> = printed.lines().filter_map(said).collect();
    if said.iter().any(|t| headline(t).is_some()) {
        return None;
    }
    said.iter().find_map(|t| match t {
        t if t.starts_with(STARVED) => {
            Some(format!("rapid {t}: too many inputs were skipped; generate valid ones instead of filtering"))
        }
        t if t.starts_with(FLAKY) => Some(format!(
            "rapid says: {t}. The test gives different results for the same input, so there is no example to replay"
        )),
        _ => None,
    })
}

/// The reason in `failed after 8 tests: big` or `panic after 0 tests: …`.
fn headline(said: &str) -> Option<&str> {
    let rest = said.strip_prefix("failed after ").or_else(|| said.strip_prefix("panic after "))?;
    rest.split_once(" tests: ").map(|(_, why)| why)
}

/// A line `testing` logged, from its place on (`x_test.go:11: big`), and what it
/// says after the place. Behind text the program printed without a newline, only
/// a test file is a place: `INFO    store.go:3: …` is some logger's line.
fn logged(line: &str) -> Option<(&str, &str)> {
    line.match_indices(".go:").find_map(|(at, _)| {
        let start = line[..at].rfind(' ')? + 1;
        let number = &line[at + ".go:".len()..];
        let text = number.trim_start_matches(|c: char| c.is_ascii_digit());
        let placed = start < at && text.len() < number.len() && line[..start].ends_with(INDENT);
        let known = start == INDENT.len() || line[..at].ends_with("_test");
        (placed && known).then_some((&line[start..], text.strip_prefix(": ")?))
    })
}

/// The lines `testing` printed for the test, each as [`logged`] reads it, and
/// whether others were left out: what the code under test wrote to stdout or
/// stderr can bury the example and hold private data.
// shortcut: a program's line that looks like a logged one, or like the next line of the one just before it, is kept.
fn own_lines<'a>(lines: &[&'a str]) -> (Vec<(&'a str, &'a str)>, bool) {
    let (mut kept, mut inside, mut left_out) = (Vec::new(), false, false);
    for &line in lines {
        let own = if inside && line.starts_with(FURTHER) { Some((line, line)) } else { logged(line) };
        inside = own.is_some();
        left_out |= own.is_none() && !line.trim().is_empty() && !is_status(line);
        kept.extend(own);
    }
    (kept, left_out)
}

/// The witness of a failed test: for rapid, the shrunk draws and what the test
/// logged for them (`lo = 18, names = []string{"", ""}; lo too big: 18`), then
/// a warning when the seed does not replay it; for any other failure, what it
/// logged. A panic adds its first frame under `repo`.
pub fn witness_text(printed: &str, seed: Seed, repo: &Path) -> String {
    let mut lines = printed.lines().skip_while(|l| said(l).and_then(headline).is_none());
    let Some(first) = lines.next().and_then(said) else { return plain_text(printed, repo) };
    let rest: Vec<&str> = lines.take_while(|l| said(l).and_then(headline).is_none()).collect();
    let output: Vec<&str> =
        rest.iter().copied().skip_while(|l| l.trim() != OUTPUT).skip(1).take_while(|l| !is_status(l)).collect();
    let draws: Vec<String> = output
        .iter()
        .filter_map(|l| said(l)?.strip_prefix(DRAW)?.split_once(": "))
        .map(|(name, value)| format!("{name} = {value}"))
        .collect();
    let (own, left_out) = own_lines(&output);
    let own = readable(own.into_iter().filter(|(line, _)| said(line).is_none()).map(|(_, text)| text));
    let reason = || {
        let more = rest.iter().copied().take_while(|l| l.starts_with(FURTHER) && !l.trim().starts_with(REPRODUCE));
        readable(headline(first).into_iter().chain(more))
    };
    let why = match first.starts_with("panic") {
        true => at(&reason(), &rest, repo),
        false if own.is_empty() => reason(),
        false => String::new(),
    };
    let example = [draws.join(", "), own, why].into_iter().filter(|t| !t.is_empty()).collect::<Vec<_>>().join("; ");
    let warning = rest.iter().find(|l| l.trim().starts_with(REPRODUCE)).and_then(|l| no_replay(l, seed));
    noted(example, left_out, warning)
}

/// `text`, then in brackets what a reader must know of it.
fn noted(text: String, left_out: bool, warning: Option<String>) -> String {
    let notes: Vec<String> = warning.into_iter().chain(left_out.then(|| LEFT_OUT.to_string())).collect();
    if notes.is_empty() { text } else { format!("{text} ({})", notes.join("; ")) }
}

/// A line `go test` prints about a test: `=== RUN   TestX`, `--- FAIL: TestX (0.00s)`.
fn is_status(line: &str) -> bool {
    let line = line.trim_start_matches(' ');
    ["=== ", "--- FAIL: ", "--- PASS: ", "--- SKIP: "].iter().any(|s| line.starts_with(s))
}

/// Lines joined into one. Of a testify report (`\tError:      \t…`, its further
/// lines under a blank label) only the error and the message stay: its trace is
/// mostly rapid's own frames, and its diff repeats the two values.
fn readable<'a>(lines: impl Iterator<Item = &'a str>) -> String {
    let mut label = "";
    let mut kept: Vec<&str> = Vec::new();
    for line in lines {
        let text = match line.trim_start_matches(' ').strip_prefix('\t').and_then(|l| l.split_once('\t')) {
            Some((l, text)) if TESTIFY.contains(&l.trim()) || (l.trim().is_empty() && !label.is_empty()) => {
                label = if l.trim().is_empty() { label } else { l.trim() };
                if label == "Error:" && text.trim() == "Diff:" {
                    label = "Diff:";
                }
                if matches!(label, "Error:" | "Messages:") { text } else { "" }
            }
            _ => {
                label = "";
                line
            }
        };
        kept.extend(Some(text.trim()).filter(|t| !t.is_empty()));
    }
    kept.join("; ").replace(":; ", ": ")
}

/// `why` with the first frame of `trace` in the project's own code, relative to `repo`.
fn at(why: &str, trace: &[&str], repo: &Path) -> String {
    // Go names files by the directory it ran in, whichever spelling of it that was.
    let roots = [repo.canonicalize().ok(), Some(repo.to_path_buf())];
    let frame = |line: &&str| {
        // `/repo/x.go:3 in pkg.f` from rapid, `/repo/x.go:3 +0x68` from a goroutine.
        let line = line.trim();
        let place = line.split_once(".go:").map(|(file, rest)| {
            let n: String = rest.chars().take_while(char::is_ascii_digit).collect();
            (Path::new(file), n)
        });
        let (file, n) = place?;
        let own = roots.iter().flatten().find_map(|root| file.strip_prefix(root).ok())?;
        (!own.components().any(|c| c.as_os_str() == "vendor")).then(|| format!("{}.go:{n}", own.display()))
    };
    trace.iter().find_map(frame).map_or_else(|| why.to_string(), |place| format!("{why} at {place}"))
}

/// Why the seed proob sent does not replay the failure `line` tells how to
/// reproduce: it came from a stored failure file, or from another seed. rapid
/// adds the number of the case to the seed before each one, so its own
/// is the sent one plus 1 + 2 + … + k.
fn no_replay(line: &str, sent: Seed) -> Option<String> {
    let Some((_, own)) = line.split_once("-rapid.seed=") else {
        let file = line.split_once("-rapid.failfile=").map_or("a failure file", |(_, f)| f.trim());
        return Some(format!("replayed from {file}; the seed alone does not find it where that file is missing"));
    };
    let follows = own.trim().parse::<u64>().is_ok_and(|own| {
        let twice = 2 * u128::from(own.wrapping_sub(sent.0));
        let k = twice.isqrt();
        k * (k + 1) == twice
    });
    (!follows).then(|| "rapid did not use proob's seed, so the replay command may not find it again".to_string())
}

fn plain_text(printed: &str, repo: &Path) -> String {
    let lines: Vec<&str> = printed.lines().collect();
    let (before, crash) = lines.split_at(crash(&lines).unwrap_or(lines.len()));
    let (own, left_out) = own_lines(before);
    let end = crash.iter().position(|l| is_goroutine(l)).unwrap_or(crash.len());
    let text = readable(own.into_iter().map(|(line, _)| line).chain(crash[..end].iter().copied()));
    let why = if text.is_empty() { "the test failed and logged no reason" } else { &text };
    noted(at(why, &crash[end..], repo), left_out, None)
}

/// Where the panic that ended the test starts. One the program caught and
/// printed has the test's own `--- FAIL` line after it, not before.
fn crash(lines: &[&str]) -> Option<usize> {
    let start = lines.iter().rposition(|l| l.starts_with("panic: "))?;
    let after = &lines[start..];
    (after.iter().any(|l| is_goroutine(l)) && !after.iter().any(|l| is_status(l))).then_some(start)
}

/// The line that opens a stack trace: `goroutine 19 [running]:`.
fn is_goroutine(line: &str) -> bool {
    line.starts_with("goroutine ") && line.ends_with("]:")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn witness_text(printed: &str, seed: Seed) -> String {
        super::witness_text(printed, seed, Path::new("/repo"))
    }

    fn captured(name: &str) -> String {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/go-output");
        std::fs::read_to_string(dir.join(name)).expect("captured output")
    }

    const FAILED: &str = "=== RUN   TestFail\n    ev_test.go:15: [rapid] failed after 0 tests: lo too big: 18\n        To reproduce, specify -run=\"TestFail\" -rapid.seed=42\n        Failed test output:\n    ev_test.go:16: [rapid] draw lo: 18\n    ev_test.go:17: [rapid] draw names: []string{\"\", \"\"}\n    ev_test.go:19: lo too big: 18\n--- FAIL: TestFail (0.01s)\n";

    #[test]
    fn a_count_is_the_fewest_rapid_printed() {
        let ok = |n: u32| format!("    x_test.go:11: [rapid] OK, passed {n} tests (114.084µs)\n");
        assert_eq!(count(&ok(256)), Count::Cases(Budget(256)));
        assert_eq!(count(&(ok(3000) + &ok(256))), Count::Cases(Budget(256)));
        assert_eq!(count("--- PASS: TestX (0.00s)\n"), Count::NoCases);
        assert_eq!(
            count("[rapid] OK, passed 9999 tests (1s)\n"),
            Count::NoCases,
            "printed by the test, not logged by rapid"
        );
        assert_eq!(count("    x_test.go:11: [rapid] all 256 passed\n"), Count::Unread, "another wording");
        assert_eq!(count("    x_test.go:11: [rapid] OK, passed many tests\n"), Count::Unread);
    }

    #[test]
    fn rapids_line_is_found_behind_text_without_a_newline() {
        let after = |said: &str| format!("progress: 50%    x_test.go:11: [rapid] {said}\n");
        assert_eq!(count(&after("OK, passed 10 tests (1ms)")), Count::Cases(Budget(10)));
        assert!(gave_up(&after("only generated 22 valid tests from 2582 total (10.4ms)")).is_some());
        assert!(
            witness_text(&FAILED.replace("    ev_test.go:15", "at: 1%    ev_test.go:15"), Seed(42))
                .starts_with("lo = 18")
        );
    }

    #[test]
    fn the_count_asked_for_is_never_below_the_projects_own() {
        let of = |cases, own| {
            let a = ask(cases, Seed(0), own);
            (a.checks.0, a.least.0, a.seed.0)
        };
        assert_eq!(of(Cases::AtLeast(Budget(256)), None), (256, 256, 1), "seed 0 would be a random one");
        assert_eq!(of(Cases::AtLeast(Budget(256)), Some("1000")), (1000, 1000, 1));
        assert_eq!(of(Cases::AtLeast(Budget(256)), Some("10")), (256, 256, 1));
        assert_eq!(of(Cases::AtLeast(Budget(10_000)), None), (10_000, 256, 1), "a test's own 500 stands");
        assert_eq!(of(Cases::Exactly(Budget(40)), Some("1000")), (40, 40, 1));
    }

    #[test]
    fn a_failure_reads_as_its_draws_and_its_reason() {
        assert_eq!(witness_text(FAILED, Seed(42)), "lo = 18, names = []string{\"\", \"\"}; lo too big: 18");
        let panic = "    x_test.go:26: [rapid] panic after 0 tests: runtime error: index out of range [0] with length 0\n        To reproduce, specify -run=\"TestP\" -rapid.seed=42\n        Traceback:\n            /x_test.go:29 in p.TestP.func1\n        Failed test output:\n    x_test.go:28: [rapid] draw i: 0\n";
        assert_eq!(witness_text(panic, Seed(42)), "i = 0; runtime error: index out of range [0] with length 0");
        let plain = "=== RUN   TestE\n    x_test.go:23: plain error\n        second line\n--- FAIL: TestE (0.00s)\n";
        assert_eq!(witness_text(plain, Seed(1)), "x_test.go:23: plain error; second line");
        let boom = "=== RUN   TestP\n--- FAIL: TestP (0.00s)\npanic: boom [recovered, repanicked]\n\ngoroutine 19 [running]:\ntesting.x()\n";
        assert_eq!(witness_text(boom, Seed(1)), "panic: boom [recovered, repanicked]");
    }

    #[test]
    fn a_testify_failure_reads_as_its_error_and_message() {
        assert_eq!(
            witness_text(&captured("require.txt"), Seed(42)),
            "n = 50; \"50\" is not less than \"50\"; n must stay below 50"
        );
        assert_eq!(
            witness_text(&captured("assert.txt"), Seed(42)),
            "n = 90; \"90\" is not less than \"50\"; n must stay below 50; Not equal: expected: []int{1, 2}; actual  : []int{90}; second"
        );
    }

    #[test]
    fn what_the_test_logged_is_kept_and_a_bare_failnow_says_so() {
        let logged =
            FAILED.replace("    ev_test.go:19: ", "    ev_test.go:18: state\n        \ta\tb\n    ev_test.go:19: ");
        assert!(
            witness_text(&logged, Seed(42)).ends_with("; state; a\tb; lo too big: 18"),
            "a table is no testify report"
        );
        let bare = FAILED.replace("lo too big: 18\n        To", "(*T).FailNow() called\n        To");
        let bare = bare.replace("    ev_test.go:19: lo too big: 18\n", "");
        assert!(witness_text(&bare, Seed(42)).ends_with("; (*T).FailNow() called"));
    }

    #[test]
    fn a_panic_keeps_its_first_frame_in_the_projects_code() {
        let panic = captured("panic.txt");
        assert_eq!(
            witness_text(&panic, Seed(42)),
            "i = 2; runtime error: index out of range [2] with length 2 at lib/lib.go:3"
        );
        assert!(
            witness_text(&panic.replace("/repo/lib/", "/repo/vendor/lib/"), Seed(42)).ends_with(" at x_test.go:53")
        );
        assert_eq!(
            witness_text(&captured("setup-panic.txt"), Seed(42)),
            "panic: setup: no database [recovered, repanicked] at x_test.go:57"
        );
    }

    #[test]
    fn what_the_program_printed_is_left_out() {
        const NOISE: &str = "2026/12/25 15:53:27 [STORAGE] key=s3cret\n{\n        \"token\": \"s3cret\"\n}\nstore.go:12: s3cret\nINFO    store.go:12: s3cret\n";
        let noisy = |text: &str| {
            let noisy = text.replace("    ev_test.go:17", &format!("{NOISE}    ev_test.go:17")).replace(
                "    ev_test.go:19: lo too big: 18\n",
                &format!(
                    "s3cret    ev_test.go:19: lo too big: 18\n        by  8\n        \n        ev.go:3: far\n{NOISE}"
                ),
            );
            assert!(noisy.matches("s3cret").count() > 8, "{noisy}");
            witness_text(&noisy, Seed(42))
        };
        assert_eq!(
            noisy(FAILED),
            "lo = 18, names = []string{\"\", \"\"}; lo too big: 18; by  8; ev.go:3: far (what the program itself printed is left out)"
        );
        assert!(
            noisy(&FAILED.replace("seed=42", "seed=79"))
                .ends_with("find it again; what the program itself printed is left out)")
        );

        let plain = |own: &str, end: &str| {
            witness_text(&format!("=== RUN   TestE\n{NOISE}{own}{NOISE}s3cret--- FAIL: TestE (0.00s)\n{end}"), Seed(1))
        };
        let note = "(what the program itself printed is left out)";
        assert_eq!(plain("    x_test.go:23: plain\n        more\n", ""), format!("x_test.go:23: plain; more {note}"));
        assert_eq!(plain("", ""), format!("the test failed and logged no reason {note}"));
        assert_eq!(
            witness_text("=== RUN   TestE\n--- FAIL: TestE (0.00s)\n", Seed(1)),
            "the test failed and logged no reason"
        );
        let trace = "\ngoroutine 7 [running]:\np.TestE()\n\t/repo/x_test.go:9 +0x74\n";
        assert_eq!(
            plain("", &format!("--- FAIL: TestE (0.00s)\npanic: one\n\tpanic: two\n{trace}")),
            format!("panic: one; panic: two at x_test.go:9 {note}")
        );
        let caught = format!("panic: s3cret\n{trace}goroutine pool ready\n    x_test.go:23: plain\n");
        assert_eq!(plain(&caught, "--- FAIL: TestE (0.00s)\n"), format!("x_test.go:23: plain {note}"));
    }

    #[test]
    fn a_failure_the_seed_does_not_replay_says_so() {
        let eighth = FAILED.replace("seed=42", "seed=78");
        assert!(!witness_text(&eighth, Seed(42)).contains("replay"), "42 + (1 + … + 8)");
        assert!(witness_text(&FAILED.replace("seed=42", "seed=79"), Seed(42)).contains("did not use proob's seed"));
        assert!(!witness_text(&FAILED.replace("seed=42", "seed=2"), Seed(u64::MAX)).contains("replay"), "it wraps");
        let stored = FAILED.replace("-rapid.seed=42", "-rapid.failfile=\"testdata/rapid/TestFail/a.fail\"");
        assert!(witness_text(&stored, Seed(42)).contains("replayed from \"testdata/rapid/TestFail/a.fail\""));
    }

    #[test]
    fn giving_up_is_not_a_counterexample() {
        let starved = "    x_test.go:50: [rapid] only generated 22 valid tests from 2582 total (10.4ms)\n";
        assert!(gave_up(starved).is_some_and(|w| w.contains("only generated 22 valid tests")));
        assert!(gave_up("    x_test.go:56: [rapid] flaky test, can not reproduce a failure\n").is_some());
        assert_eq!(gave_up(FAILED), None);
        assert_eq!(gave_up(&(starved.to_string() + FAILED)), None, "a real failure beside it");
    }
}
