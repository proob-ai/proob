//! What `proob validate` counts as run, against a model of edits and recorded runs.
mod common;

use common::{NOW, TempRepo, run};
use proptest::prelude::*;
use serde_json::json;

const RULES: [&str; 3] = ["01J9Z3W1V8Q4K7N2M5R8T1X4A1", "01J9Z3W1V8Q4K7N2M5R8T1X4B2", "01J9Z3W1V8Q4K7N2M5R8T1X4C3"];
const RESULTS: &str = "proob/.cache/results/results.jsonl";
const ADAPTER: &str =
    "\n[[adapters]]\nroot = \".\"\nlanguage = \"python\"\nrunner = \"pytest\"\nmutation_tool = \"mutmut\"\n";

/// How a recorded run ended. A counterexample is a result; an error is none.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Ran {
    Passed,
    Failed,
    Errored,
}

#[derive(Debug, Clone, Copy)]
enum Op {
    /// A run of this rule's check is recorded as the files are now.
    Record(usize, Ran),
    /// A comment in the test file of the first two rules, in the third's, or in the conftest.py above both.
    Edit(&'static str),
    EditRule(usize),
}

fn ops() -> impl Strategy<Value = Vec<Op>> {
    let ran = prop::sample::select(vec![Ran::Passed, Ran::Failed, Ran::Errored]);
    let file = prop::sample::select(vec!["tests/test_shared.py", "tests/test_own.py", "tests/conftest.py"]);
    let op = prop_oneof![
        3 => (0..3usize, ran).prop_map(|(i, ran)| Op::Record(i, ran)),
        1 => file.prop_map(Op::Edit),
        1 => (0..3usize).prop_map(Op::EditRule),
    ];
    prop::collection::vec(op, 0..8)
}

fn rule(id: &str, title: &str) -> String {
    format!(
        "id = \"{id}\"\ntitle = \"{title}\"\nstatement = \"A sum stays the same.\"\nscope = [\"svc.py\"]\nseverity = \"low\"\nrationale = \"svc.py\"\n"
    )
}

fn test(id: &str, name: &str) -> String {
    format!("# proob:{id}\n@given(st.integers())\ndef test_{name}(x):\n    assert same(x) == x\n\n\n")
}

fn project() -> TempRepo {
    let r = TempRepo::new();
    reset(&r);
    r.commit("project", NOW);
    r
}

thread_local! {
    /// One repository for every case: making one takes longer than the case.
    static PROJECT: TempRepo = project();
}

/// Writes every file an edit can change as it was at first.
fn reset(r: &TempRepo) {
    let head = "from hypothesis import given, strategies as st\nfrom svc import same\n\n\n";
    r.write("proob/config.toml", &format!("{}{ADAPTER}", common::CONFIG_TOML));
    r.write("svc.py", "def same(x):\n    return x\n");
    r.write("tests/conftest.py", "");
    r.write("tests/test_shared.py", &format!("{head}{}{}", test(RULES[0], "a"), test(RULES[1], "b")));
    r.write("tests/test_own.py", &format!("{head}{}", test(RULES[2], "c")));
    RULES.iter().for_each(|id| r.write(&common::property_path(id), &rule(id, "Same")));
}

/// Appends a run of rule `i` as `proob run check --record` would, for the files as they are now.
fn record(r: &TempRepo, i: usize, ran: Ran) {
    let hash = run(r.proob().args(["hash", RULES[i], "--json"])).json();
    let outcome = match ran {
        Ran::Passed => json!({"result": "no_counterexample", "budget": 256}),
        Ran::Failed => json!({"result": "counterexample", "witness": "x=0"}),
        Ran::Errored => json!({"result": "errored", "reason": "pytest is not installed"}),
    };
    let line = json!({
        "schema_version": 1, "id": RULES[i], "kind": "check", "algo": "sha256",
        "content_hash": hash["content_hash"], "binding_hash": hash["binding_hash"], "scope_hash": hash["scope_hash"],
        "outcome": outcome,
    });
    let before = std::fs::read_to_string(r.root().join(RESULTS)).unwrap_or_default();
    r.write(RESULTS, &format!("{before}{line}\n"));
}

/// The first line for three rules, `n` of them without a current run.
fn first_line(n: usize) -> String {
    match n {
        0 => "proob validate: ok (3 property files)".into(),
        1 => "proob validate: ok (3 property files; 1 check without a current recorded run)".into(),
        n => format!("proob validate: ok (3 property files; {n} checks without a current recorded run)"),
    }
}

fn validate(r: &TempRepo) -> String {
    let out = run(r.proob().arg("validate"));
    assert_eq!(out.code, 0, "a hint, not an error: {}{}", out.stdout, out.stderr);
    out.stdout
}

/// Plays the edits and runs on a fresh project: what `validate` says, and how many checks have no current run.
fn play(r: &TempRepo, ops: &[Op]) -> (String, usize) {
    reset(r);
    r.write(RESULTS, "");
    // Whether the newest run of each rule's check, as rule and check are now, gave a result.
    let mut current = [false; 3];
    for (n, op) in ops.iter().enumerate() {
        match *op {
            Op::Record(i, ran) => {
                record(r, i, ran);
                current[i] = ran != Ran::Errored;
            }
            Op::Edit(file) => {
                r.write(file, &format!("{}# edit {n}\n", r.read(file)));
                current = match file {
                    "tests/test_shared.py" => [false, false, current[2]],
                    "tests/test_own.py" => [current[0], current[1], false],
                    _ => [false; 3],
                };
            }
            Op::EditRule(i) => {
                r.write(&common::property_path(RULES[i]), &rule(RULES[i], &format!("Same {n}")));
                current[i] = false;
            }
        }
    }
    (validate(r), current.iter().filter(|c| !**c).count())
}

proptest! {
    // proob:01MAV1SD8PYWJ3AVS7HGA66VAB
    #[test]
    fn the_first_line_counts_every_check_without_a_current_run(ops in ops()) {
        let (said, missing) = PROJECT.with(|r| play(r, &ops));
        prop_assert_eq!(said.lines().next().unwrap_or_default(), first_line(missing), "after {:?}", ops);
    }
}

#[test]
fn an_errored_run_asks_for_a_retry_until_one_gives_a_result() {
    let r = project();
    let line = |r: &TempRepo| validate(r).lines().next().unwrap_or_default().to_string();
    (0..3).for_each(|i| record(&r, i, Ran::Passed));
    assert_eq!(line(&r), first_line(0));

    record(&r, 0, Ran::Errored);
    record(&r, 0, Ran::Errored);
    let said = validate(&r);
    assert!(said.starts_with(&first_line(1)), "one check, however often it errored: {said}");
    assert!(said.contains("as it is now: 1, of which 1 errored and needs a retry. A label"), "{said}");
    r.write(&common::property_path(RULES[2]), &rule(RULES[2], "Changed"));
    let said = validate(&r);
    assert!(said.contains("as it is now: 2, of which 1 errored and needs a retry. A label"), "{said}");

    record(&r, 2, Ran::Passed);
    record(&r, 0, Ran::Failed);
    assert_eq!(line(&r), first_line(0), "a counterexample is a result");
}
