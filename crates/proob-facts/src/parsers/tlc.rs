//! One `tlc2.TLC` model-checking run, as TLC 2.19 prints it
//! (`tests/fixtures/tla/README.md`), read into a closed class.
//!
//! TLC prints everything that decides the class on stdout: `Model checking
//! completed. No error has been found.` for a run that explored the whole
//! state space, `Error: Invariant <name> is violated.`, `Error: Action
//! property <name> is violated.`, `Error: Temporal properties were violated.`,
//! or `Error: Deadlock reached.` followed by the error trace (`State <n>:
//! <action>` blocks), `Error: Invariant <name> is violated by the initial
//! state:` (or `Property <name>`) followed by that state alone, `***Parse
//! Error***` or `Semantic errors:` before `Error: Parsing or semantic analysis
//! failed.` When only one conjunct of a property is violated, `<name>` is the
//! conjunct's position: `line 9, col 5 to line 9, col 20 of module M`.
//!
//! Classification fails closed: `NoError` needs the completion line, no
//! `Error:` line at all, and at least one distinct state in TLC's
//! `<N> states generated, <M> distinct states found` line (none is
//! `NoStates`: the property held over nothing; no such line is `Unrecognised`),
//! and none of the warnings that say TLC can have missed a violation
//! (`MayMiss`); a violation needs exactly one recognised error and
//! nothing else TLC calls an error; anything else is `Unrecognised`, never a
//! pass and never a violation. The exit code is the adapter's to check.

/// What one run says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Class {
    /// TLC explored every reachable state, at least one, and found no error.
    NoError,
    /// TLC completed without error over zero distinct states: `Init` (or a
    /// `CONSTRAINT`) admits no state, so every property holds vacuously.
    NoStates,
    /// TLC completed without error, but warned that it can have missed a
    /// violation for this reason.
    MayMiss(Blind),
    /// A state violates the invariant `invariant`; `trace` is every state
    /// of the error trace, in order, one string each (render with `trace`).
    InvariantViolated {
        invariant: String,
        trace: Vec<String>,
    },
    /// A step violates the action property `property` (`[][A]_v`), or the
    /// initial state violates it; `trace` as above.
    PropertyViolated {
        property: String,
        trace: Vec<String>,
    },
    /// One conjunct of a property is violated, and TLC says where the
    /// conjunct is (`at`) instead of naming the property; `trace` as above.
    ConjunctViolated {
        at: String,
        trace: Vec<String>,
    },
    /// A behaviour violates a temporal property; `trace` as above.
    TemporalViolated {
        trace: Vec<String>,
    },
    /// A reachable state has no successor and the cfg checks deadlock.
    Deadlock {
        trace: Vec<String>,
    },
    /// SANY could not parse a module.
    ParseError {
        detail: String,
    },
    /// SANY parsed the modules but rejected their meaning (an unknown name, a
    /// wrong arity).
    SemanticError {
        detail: String,
    },
    /// The JVM ran out of memory.
    OutOfMemory,
    Unrecognised {
        detail: String,
    },
}

/// Why TLC can miss a violation in a run it completes without error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blind {
    /// A `CONSTRAINT` or `ACTION_CONSTRAINT` under a liveness property: it can
    /// cut off every fair behaviour, and then any liveness property holds.
    Constraint,
    /// `SYMMETRY` under a liveness property.
    Symmetry,
    /// The subscript `v` of the spec's `[][Next]_v` leaves out a variable, so
    /// the spec allows steps that change it while TLC tries only `Next`'s.
    Subscript,
}

/// How each warning of the pinned TLC that means this begins. Its others are
/// about speed, printing, or a step the spec rules out.
const BLIND: [(&str, Blind); 4] = [
    ("Warning: Declaring state or action constraints during liveness checking is dangerous", Blind::Constraint),
    ("Warning: Declaring symmetry during liveness checking is dangerous", Blind::Symmetry),
    ("Warning: The subscript of the next-state relation specified by the specification", Blind::Subscript),
    ("Warning: TLC could not determine if the subscript of the next-state relation contains", Blind::Subscript),
];
const NO_ERROR: &str = "Model checking completed. No error has been found.";
const INVARIANT: &str = "Error: Invariant ";
const PROPERTIES: [&str; 2] = ["Error: Action property ", "Error: Property "];
const VIOLATED: &str = " is violated.";
const VIOLATED_INITIALLY: &str = " is violated by the initial state:";
/// TLC prints a violating initial state without the header it has in a trace.
const INITIAL_STATE: &str = "State 1: <Initial predicate>";
const TEMPORAL: &str = "Error: Temporal properties were violated.";
const DEADLOCK: &str = "Error: Deadlock reached.";
const PARSE: &str = "***Parse Error***";
const SEMANTIC: &str = "Semantic errors:";
const FRONT_END: &str = "Error: Parsing or semantic analysis failed.";
const OOM: &str = "java.lang.OutOfMemoryError";
/// `Error:` lines that introduce a trace rather than name an error.
const TRACE_INTROS: [&str; 2] =
    ["Error: The behavior up to this point is:", "Error: The following behavior constitutes a counter-example:"];
const VERSION: &str = "TLC2 Version ";
/// `<N> states generated, <M> distinct states found, <K> states left on queue.`
const DISTINCT: (&str, &str) = (" states generated, ", " distinct states found");
const EXPLORED: &str = ", 0 states left on queue.";
const DEPTH: &str = "The depth of the complete state graph search is ";
const DETAIL_LINES: usize = 6;

/// The class of one run, from its stdout and stderr.
pub fn classify(stdout: &str, stderr: &str) -> Class {
    let all = format!("{stdout}\n{stderr}");
    let lines: Vec<&str> = all.lines().collect();
    if all.contains(OOM) {
        return Class::OutOfMemory;
    }
    if lines.iter().any(|l| l.trim() == PARSE) {
        return Class::ParseError { detail: detail_after(&lines, PARSE) };
    }
    if lines.iter().any(|l| l.trim() == SEMANTIC) {
        return Class::SemanticError { detail: detail_after(&lines, SEMANTIC) };
    }
    let errors: Vec<(usize, &str)> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.starts_with("Error:") && !TRACE_INTROS.contains(&l.trim_end()))
        .map(|(i, l)| (i, l.trim_end()))
        .collect();
    let completed = lines.iter().any(|l| l.trim_end() == NO_ERROR);
    match (completed, errors.as_slice()) {
        (true, []) => match distinct_found(&lines) {
            Some(0) => Class::NoStates,
            Some(_) => blind(&lines).map_or(Class::NoError, Class::MayMiss),
            None => unrecognised("a completion line but no count of distinct states", &lines),
        },
        (false, [(at, line)]) => violation(&lines, *at, line),
        (_, []) => unrecognised("no completion line and no error", &lines),
        _ => unrecognised(&errors.iter().map(|(_, l)| *l).collect::<Vec<_>>().join("; "), &lines),
    }
}

/// Whether TLC warned that it can have missed a violation, however it broke the lines.
fn blind(lines: &[&str]) -> Option<Blind> {
    let said = lines.iter().flat_map(|l| l.split_whitespace()).collect::<Vec<_>>().join(" ");
    BLIND.iter().find(|(warning, _)| said.contains(warning)).map(|(_, why)| *why)
}

/// `M` of TLC's last `<N> states generated, <M> distinct states found` line.
pub fn distinct_found(lines: &[&str]) -> Option<u64> {
    lines.iter().rev().find_map(|l| {
        let (generated, rest) = l.split_once(DISTINCT.0)?;
        generated.trim().parse::<u64>().ok()?;
        rest.split_once(DISTINCT.1)?.0.trim().parse().ok()
    })
}

/// The class of the one `Error:` line at `at`.
fn violation(lines: &[&str], at: usize, line: &str) -> Class {
    let trace = || states(&lines[at + 1..]).iter().map(|b| b.join("\n")).collect();
    if line == TEMPORAL {
        return Class::TemporalViolated { trace: trace() };
    }
    if line == DEADLOCK {
        return Class::Deadlock { trace: trace() };
    }
    if line == FRONT_END {
        return unrecognised("parsing or semantic analysis failed with no parse or semantic error printed", lines);
    }
    let (said, trace) = match line.strip_suffix(VIOLATED_INITIALLY) {
        Some(said) => {
            let state = [&[INITIAL_STATE], &lines[at + 1..]].concat();
            (Some(said), states(&state).iter().map(|b| b.join("\n")).collect())
        }
        None => (line.strip_suffix(VIOLATED), trace()),
    };
    let invariant = said.and_then(|s| s.strip_prefix(INVARIANT));
    let property = said.and_then(|s| PROPERTIES.iter().find_map(|p| s.strip_prefix(p)));
    match (invariant, property) {
        (Some(name), _) if is_name(name) => Class::InvariantViolated { invariant: name.to_string(), trace },
        (_, Some(name)) if is_name(name) => Class::PropertyViolated { property: name.to_string(), trace },
        (Some(at), _) | (_, Some(at)) if is_position(at) => Class::ConjunctViolated { at: at.to_string(), trace },
        _ => Class::Unrecognised { detail: line.to_string() },
    }
}

fn unrecognised(why: &str, lines: &[&str]) -> Class {
    let last: Vec<&str> = lines.iter().rev().filter(|l| !l.trim().is_empty()).take(3).copied().collect();
    let tail: Vec<&str> = last.into_iter().rev().collect();
    Class::Unrecognised { detail: format!("{why} (last lines: {})", tail.join(" | ")) }
}

fn is_name(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// `line 9, col 5 to line 9, col 20 of module M`.
fn is_position(s: &str) -> bool {
    s.starts_with("line ") && s.rsplit_once(" of module ").is_some_and(|(_, module)| is_name(module))
}

/// Up to `DETAIL_LINES` non-blank lines after the `marker` line, before TLC
/// moves on (`Starting...`) or gives up.
fn detail_after(lines: &[&str], marker: &str) -> String {
    let stops = ["Starting...", "Residual stack trace", "Fatal errors", "Error:", "tla2sany."];
    lines
        .iter()
        .skip_while(|l| l.trim() != marker)
        .skip(1)
        .map(|l| l.trim())
        .take_while(|l| !stops.iter().any(|s| l.starts_with(s)))
        .filter(|l| !l.is_empty())
        .take(DETAIL_LINES)
        .collect::<Vec<_>>()
        .join("; ")
}

/// The error trace's states as text of at most `budget` bytes, so the
/// caller's own cap never cuts it: every state when they fit, since the
/// middle states are the interleaving that explains a race. Otherwise the
/// first state, one line saying how many were left out, and as many of the
/// last states as fit: the steps into the violation are what explains it. A
/// first state that does not fit beside the last is left out too.
pub fn trace(states: &[String], budget: usize) -> String {
    let whole = states.join("\n");
    // A lasso's closing `Back to state` line is a block of its own, but no state.
    let all = states.iter().filter(|s| s.starts_with("State ")).count();
    // That line and `Stuttering` show no values, so either stays with the state before it.
    let joined = match states {
        [head @ .., last, closing] if !closing.contains('\n') => [head, &[format!("{last}\n{closing}")]].concat(),
        _ => states.to_vec(),
    };
    let states = joined.as_slice();
    let least = gap(all, all).len() + 1 + states.last().map_or(0, String::len);
    match states {
        [] => "(TLC printed no trace)".to_string(),
        [only] => only.clone(),
        _ if whole.len() <= budget => whole,
        // shortcut: the last state alone does not fit, so print the first and
        // last as before and let the caller's cap cut it.
        [first, .., last] if least > budget => format!("{first}\n… ({all} states in all)\n{last}"),
        [head @ .., _] => {
            let room = budget - least;
            let (opening, middle) = head.split_at(usize::from(head[0].len() < room));
            let used = opening.iter().map(|s| s.len() + 1).sum::<usize>();
            let kept = middle
                .iter()
                .rev()
                .scan(used, |used, s| {
                    *used += s.len() + 1;
                    (*used <= room).then_some(())
                })
                .count();
            let left_out = middle.len() - kept;
            [opening, &[gap(left_out, all)], &states[opening.len() + left_out..]].concat().join("\n")
        }
    }
}

/// The line that stands for the states a budget left out; `gap(n, n)` is
/// the longest it gets for an `n`-state trace.
fn gap(left_out: usize, all: usize) -> String {
    let noun = if left_out == 1 { "state" } else { "states" };
    format!("… {left_out} {noun} left out ({all} in all)")
}

fn states<'a>(lines: &[&'a str]) -> Vec<Vec<&'a str>> {
    let mut blocks: Vec<Vec<&str>> = Vec::new();
    let mut open = false;
    for line in lines {
        if is_state_header(line) {
            blocks.push(vec![line.trim_end()]);
            open = true;
        } else if open && is_state_line(line) {
            if let Some(b) = blocks.last_mut() {
                b.push(line.trim_end());
            }
        } else {
            open = false;
        }
    }
    blocks
}

fn is_state_header(line: &str) -> bool {
    let rest = line.strip_prefix("State ").or_else(|| line.strip_prefix("Back to state "));
    rest.is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()) && r.contains(':'))
}

/// A variable's line in a state: `/\ x = …`, a continuation (indented), or
/// a lone `x = …` when the spec has one variable.
fn is_state_line(line: &str) -> bool {
    let lone = line.split_once(" = ").is_some_and(|(name, _)| is_name(name));
    line.starts_with("/\\ ") || line.starts_with([' ', '\t']) && !line.trim().is_empty() || lone
}

/// The length in states of the longest shortest path of a search that explored
/// everything: `None` when TLC left states on its queue or did not say. TLC
/// quotes and escapes whatever a spec prints, so no spec can write this line.
pub fn depth(stdout: &str) -> Option<usize> {
    let mut found = stdout.lines().filter_map(|l| l.strip_prefix(DEPTH)?.strip_suffix('.')?.parse().ok());
    let explored = stdout.lines().rfind(|l| l.contains(DISTINCT.1))?.ends_with(EXPLORED);
    found.next().filter(|_| explored && found.next().is_none())
}

/// The numbers of each `<<"tag", 3, 17>>` line that `PrintT` wrote, in order.
pub fn printed(stdout: &str, tag: &str) -> Vec<Vec<usize>> {
    let start = format!("<<\"{tag}\", ");
    let numbers =
        |l: &str| l.trim_end().strip_prefix(&start)?.strip_suffix(">>")?.split(", ").map(|n| n.parse().ok()).collect();
    stdout.lines().filter_map(numbers).collect()
}

/// The variables of one state of a trace, each `name = value`, without the
/// state's header. TLC writes `/\` before each, unless there is only one.
pub fn variables(state: &str) -> Vec<String> {
    let body = state.split_once('\n').map_or("", |(_, body)| body);
    match body.strip_prefix("/\\ ") {
        Some(all) => all.split("\n/\\ ").map(str::to_string).collect(),
        None if body.is_empty() => Vec::new(),
        None => vec![body.to_string()],
    }
}

/// The TLC release a run printed, from `TLC2 Version 2.19 of 08 August 2024 (rev: 5a47802)`.
pub fn version(stdout: &str) -> Option<String> {
    stdout.lines().find_map(|l| l.strip_prefix(VERSION)).map(|v| v.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn read(name: &str) -> String {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/tla");
        std::fs::read_to_string(dir.join(name)).unwrap_or_default()
    }

    fn captured(case: &str) -> Class {
        classify(&read(&format!("{case}.stdout.txt")), &read(&format!("{case}.stderr.txt")))
    }

    /// The whole trace, as an unbounded caller sees it.
    fn all(states: &[String]) -> String {
        trace(states, usize::MAX)
    }

    #[test]
    fn a_complete_run_without_error_is_no_error_and_names_its_release() {
        assert_eq!(captured("no_error"), Class::NoError);
        assert_eq!(version(&read("no_error.stdout.txt")).as_deref(), Some("2.19 of 08 August 2024 (rev: 5a47802)"));
    }

    #[test]
    fn an_invariant_violation_names_the_invariant_and_keeps_every_state() {
        let Class::InvariantViolated { invariant, trace } = captured("invariant_violated") else {
            panic!("{:?}", captured("invariant_violated"))
        };
        let trace = all(&trace);
        assert_eq!(invariant, "CountBelowTwo");
        assert!(trace.starts_with("State 1: <Initial predicate>\n/\\ lock = FALSE"), "{trace}");
        assert!(trace.ends_with("/\\ count = 2"), "{trace}");
        let headers: Vec<&str> = trace.lines().filter(|l| l.starts_with("State ")).map(|l| &l[..8]).collect();
        assert_eq!(headers, ["State 1:", "State 2:", "State 3:", "State 4:"], "every state, in order: {trace}");
    }

    #[test]
    fn a_temporal_violation_and_a_deadlock_carry_their_traces() {
        let Class::TemporalViolated { trace } = captured("temporal_violated") else { panic!() };
        let trace = all(&trace);
        assert!(trace.starts_with("State 1: <Initial predicate>") && trace.ends_with("State 2: Stuttering"), "{trace}");
        let Class::Deadlock { trace } = captured("deadlock") else { panic!("{:?}", captured("deadlock")) };
        let trace = all(&trace);
        assert!(trace.contains("State 2: <Acquire"), "{trace}");
    }

    #[test]
    fn an_action_property_violation_names_the_property_or_its_conjunct_and_keeps_every_state() {
        let Class::PropertyViolated { property, trace } = captured("action_violated") else {
            panic!("{:?}", captured("action_violated"))
        };
        assert_eq!((property.as_str(), trace.len()), ("StaysLocked", 3));
        assert!(trace[2].starts_with("State 3: <Release") && trace[2].ends_with("/\\ count = 1"), "{trace:?}");
        let Class::ConjunctViolated { at, trace } = captured("action_violated_at_a_line") else {
            panic!("{:?}", captured("action_violated_at_a_line"))
        };
        assert_eq!((at.as_str(), trace.len()), ("line 37, col 24 to line 37, col 37 of module Mutex", 3));
    }

    #[test]
    fn a_violating_initial_state_is_the_whole_trace() {
        let state = "State 1: <Initial predicate>\n/\\ lock = FALSE\n/\\ pc = (p1 :> \"idle\" @@ p2 :> \"idle\")\n/\\ count = 2";
        let (name, trace) = ("CountBelowTwo".to_string(), vec![state.to_string()]);
        assert_eq!(
            captured("invariant_violated_initially"),
            Class::InvariantViolated { invariant: name.clone(), trace: trace.clone() }
        );
        assert_eq!(captured("property_violated_initially"), Class::PropertyViolated { property: name, trace });
    }

    #[test]
    fn front_end_errors_say_where() {
        let Class::ParseError { detail } = captured("parse_error") else { panic!("{:?}", captured("parse_error")) };
        assert!(detail.contains("line 34, column 18"), "{detail}");
        let Class::SemanticError { detail } = captured("semantic_error") else { panic!() };
        assert!(detail.contains("Unknown operator: `cnt'."), "{detail}");
    }

    #[test]
    fn a_complete_run_over_no_state_is_no_states() {
        assert_eq!(captured("no_states"), Class::NoStates);
        assert_eq!(distinct_found(&read("no_states.stdout.txt").lines().collect::<Vec<_>>()), Some(0));
        assert_eq!(distinct_found(&read("no_error.stdout.txt").lines().collect::<Vec<_>>()), Some(10));
        let no_count = format!("{NO_ERROR}\n");
        assert!(matches!(classify(&no_count, ""), Class::Unrecognised { .. }), "no count of states fails closed");
    }

    #[test]
    fn a_complete_run_that_can_have_missed_a_violation_is_no_pass() {
        assert_eq!(captured("may_miss_constraint"), Class::MayMiss(Blind::Constraint));
        assert_eq!(captured("may_miss_symmetry"), Class::MayMiss(Blind::Symmetry));
        assert_eq!(captured("may_miss_subscript"), Class::MayMiss(Blind::Subscript));
        let wrapped = read("may_miss_constraint.stdout.txt").replace("Warning: ", "  Warning:\n");
        assert_eq!(classify(&wrapped, ""), Class::MayMiss(Blind::Constraint));
    }

    #[test]
    fn anything_else_fails_closed() {
        assert!(matches!(captured("unrecognised"), Class::Unrecognised { .. }));
        assert!(matches!(classify("", ""), Class::Unrecognised { .. }));
        let header = "TLC2 Version 2.19 of 08 August 2024 (rev: 5a47802)\nStarting...\n";
        assert!(matches!(classify(header, ""), Class::Unrecognised { .. }), "started, never finished");
        let both = format!("{NO_ERROR}\nError: Invariant Inv is violated.\n");
        assert!(matches!(classify(&both, ""), Class::Unrecognised { .. }), "a completion and an error");
        let unknown =
            format!("{NO_ERROR}\nError: The invariant Inv specified in the configuration file is not defined.\n");
        assert!(matches!(classify(&unknown, ""), Class::Unrecognised { .. }), "an error TLC printed beside completing");
        let two = "Error: Invariant A is violated.\nError: Deadlock reached.\n";
        assert!(matches!(classify(two, ""), Class::Unrecognised { .. }));
        assert!(matches!(classify("Error: Invariant a b is violated.\n", ""), Class::Unrecognised { .. }));
        assert!(matches!(classify("Error: Action property a b is violated.\n", ""), Class::Unrecognised { .. }));
        assert!(matches!(classify("Error: Evaluating action property P failed.\n", ""), Class::Unrecognised { .. }));
        // Not captured: a JVM out of memory, whatever else it printed.
        assert_eq!(
            classify(NO_ERROR, "Exception in thread \"main\" java.lang.OutOfMemoryError: Java heap space"),
            Class::OutOfMemory
        );
    }

    #[test]
    fn a_lone_variable_and_a_lasso_are_read_as_states() {
        let lines = [
            "State 1: <Initial predicate>",
            "x = 0",
            "",
            "State 2: <Inc>",
            "x = 1",
            "",
            "Back to state 1: <Inc>",
            "Finished",
        ];
        let blocks: Vec<String> = states(&lines).iter().map(|b| b.join("\n")).collect();
        assert_eq!(all(&blocks), "State 1: <Initial predicate>\nx = 0\nState 2: <Inc>\nx = 1\nBack to state 1: <Inc>");
    }

    #[test]
    fn the_depth_is_that_of_a_search_that_explored_everything() {
        let out = read("no_error.stdout.txt");
        assert!(depth(&out).is_some_and(|d| d > 1));
        assert_eq!(depth(&out.replace(", 0 states left", ", 3 states left")), None);
        assert_eq!(depth(&format!("{out}{DEPTH}2.\n")), None, "two depths are none");
        assert_eq!(depth(&format!("\"{DEPTH}2.\"\n{out}")), depth(&out), "a printed string is quoted");
        assert_eq!(depth(""), None);
    }

    #[test]
    fn printed_numbers_and_state_variables_are_read_by_name() {
        let out = "<<\"k\", 1>>\n<<\"kk\", 9>>\nProgress\n<<\"k\", 2, 30>>\n<<\"k\", x>>\n";
        assert_eq!(printed(out, "k"), [vec![1], vec![2, 30]]);
        let state = "State 2: <A>\n/\\ q = << 1,\n   2 >>\n/\\ l = 1";
        assert_eq!(variables(state), ["q = << 1,\n   2 >>", "l = 1"]);
        assert_eq!(variables("State 1: <Initial predicate>\nl = 1"), ["l = 1"], "a lone variable has no conjunction");
        assert_eq!(variables("State 1: <Initial predicate>"), Vec::<String>::new());
    }

    /// `n` states, `State <i>: <Step>` with two variables each.
    fn steps(n: usize) -> Vec<String> {
        (1..=n).map(|i| format!("State {i}: <Step>\n/\\ x = {i}\n/\\ y = {}", i * 2)).collect()
    }

    fn headers(trace: &str) -> Vec<&str> {
        trace.lines().filter(|l| l.starts_with("State ")).collect()
    }

    #[test]
    fn a_race_trace_shows_every_state_in_order() {
        let race = steps(9);
        let shown = all(&race);
        let want: Vec<String> = (1..=9).map(|i| format!("State {i}: <Step>")).collect();
        assert_eq!(headers(&shown), want, "{shown}");
        assert_eq!(trace(&race, shown.len()), shown, "a trace that fits its budget is printed whole");
    }

    #[test]
    fn a_trace_past_its_budget_keeps_the_first_state_and_the_steps_into_the_violation() {
        let race = steps(10);
        let want = format!("{}\n… 6 states left out (10 in all)\n{}", race[0], race[7..].join("\n"));
        // A budget one byte short of the seventh state.
        let budget = want.len() + race[6].len();
        assert_eq!(trace(&race, budget), want);
        assert_eq!(
            trace(&race, want.len() + 1),
            want,
            "the least budget that holds it: `gap` is reserved at its longest"
        );
    }

    #[test]
    fn a_trace_one_state_past_its_budget_leaves_out_the_second() {
        let race = steps(10);
        let want = format!("{}\n… 1 state left out (10 in all)\n{}", race[0], race[2..].join("\n"));
        let long = [&race[..1], &[format!("{}{}", race[1], "0".repeat(99))], &race[2..]].concat();
        assert_eq!(trace(&long, want.len() + 2), want);
    }

    #[test]
    fn a_first_state_too_big_for_the_budget_leaves_its_room_to_the_last_ones() {
        let race = [vec![format!("State 1: <Init>\nx = {}", "0".repeat(500))], steps(4)[1..].to_vec()].concat();
        let want = format!("… 2 states left out (4 in all)\n{}", race[2..].join("\n"));
        assert_eq!(trace(&race, want.len() + 2), want);
        let two = format!("… 1 state left out (2 in all)\n{}", race[1]);
        assert_eq!(trace(&race[..2], two.len() + 2), two);
    }

    #[test]
    fn a_lasso_past_its_budget_keeps_where_it_loops_and_does_not_count_that_line_as_a_state() {
        let lasso = [steps(10), vec!["Back to state 3: <Step>".to_string()]].concat();
        let want = format!("{}\n… 7 states left out (10 in all)\n{}", lasso[0], lasso[8..].join("\n"));
        assert_eq!(trace(&lasso, want.len() + 2), want);
    }

    #[test]
    fn a_closing_line_without_values_never_takes_the_place_of_the_last_state() {
        let big = |i: usize| format!("State {i}: <Step>\nx = {}", "0".repeat(300));
        for closing in ["State 4: Stuttering", "Back to state 2: <Step>"] {
            let states = [big(1), big(2), big(3), closing.to_string()];
            let all = if closing.starts_with("State ") { 4 } else { 3 };
            let want = format!("… 2 states left out ({all} in all)\n{}\n{closing}", states[2]);
            assert_eq!(trace(&states, 450), want);
            assert_eq!(trace(&states[2..], 10), format!("{}\n{closing}", states[2]), "one state and its closing line");
        }
    }

    #[test]
    fn a_shortened_trace_never_passes_a_budget_its_last_state_fits() {
        let race = steps(12);
        let least = gap(race.len(), race.len()).len() + 1 + race[11].len();
        for budget in least..all(&race).len() {
            let shown = trace(&race, budget);
            assert!(shown.len() <= budget && shown.ends_with(&race[11]), "{budget}: {shown}");
            let left_out = race.len() - headers(&shown).len();
            assert!(shown.contains(&gap(left_out, race.len())), "{budget}: {shown}");
        }
    }

    #[test]
    fn a_last_state_too_big_for_the_budget_falls_back_to_the_first_and_last() {
        let race = steps(5);
        assert_eq!(trace(&race, 10), format!("{}\n… (5 states in all)\n{}", race[0], race[4]));
    }
}
