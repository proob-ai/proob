//! One label or rule file proob cannot read: `run check|score <ID>` warns of
//! it and goes on when it cannot be about `<ID>`, every other command still
//! stops, and `validate` lists every one. Real runs need `python3` with the
//! pins in `tools/python-tools.txt`, as in `proob-adapters/tests/python.rs`.
mod common;

use common::*;
use std::path::Path;

/// `tests/test_props.py`, holds.
const A: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XPA";
/// `tests/test_vacuous.py`.
const D: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XPD";
/// `Mutex.tla`.
const TA: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XTA";
const TB: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XTB";

const BAD_LABEL: &str =
    "binding token `proob:NOTAULID` is not `proob:<ULID>`: expected 26 Crockford base32 characters, found 8";

fn copy_tree(from: &Path, to: &Path) {
    for entry in std::fs::read_dir(from).expect("read_dir").filter_map(Result::ok).filter(|e| e.file_name() != "target")
    {
        let (src, dst) = (entry.path(), to.join(entry.file_name()));
        if src.is_dir() {
            std::fs::create_dir_all(&dst).expect("mkdir");
            copy_tree(&src, &dst);
        } else {
            std::fs::copy(&src, &dst).expect("copy");
        }
    }
}

fn copy_of(fixtures: &[&str]) -> TempRepo {
    let repo = TempRepo::new();
    let all = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
    fixtures.iter().for_each(|f| copy_tree(&all.join(f), repo.root()));
    repo
}

/// The Python fixture with a TLA+ spec, a Go test and their adapters beside it, all readable.
fn mixed() -> TempRepo {
    let repo = copy_of(&["py-repo", "tla-spec"]);
    let adapter = |language, runner, tool| {
        format!(
            "[[adapters]]\nroot = \".\"\nlanguage = \"{language}\"\nrunner = \"{runner}\"\nmutation_tool = \"{tool}\"\n\n"
        )
    };
    let more = adapter("tla", "tlc", "spec-mutants") + &adapter("go", "go-test", "none");
    let config = repo.read("proob/config.toml");
    repo.write("proob/config.toml", &config.replace("[policy]", &format!("{more}[policy]")));
    for id in [TA, TB, "01K8V5NQ4A0F3R7Y2M9D6P1XTC"] {
        repo.write(&property_path(id), &property_toml(id, "A model", &["interval/merge.py"], "model"));
    }
    repo.commit("three languages", NOW - 10 * DAY);
    repo.add_origin();
    repo
}

fn edit(repo: &TempRepo, path: &str, from: &str, to: &str) {
    let text = repo.read(path);
    assert!(text.contains(from), "{path} has no {from}");
    repo.write(path, &text.replacen(from, to, 1));
}

fn proob_in(repo: &TempRepo, args: &[&str]) -> Run {
    let mut cmd = repo.proob();
    // The adapter runs python3; the sandbox PATH holds only git.
    run(cmd.env("PATH", std::env::var_os("PATH").expect("PATH")).args(args))
}

/// `run check <id>` passes and `warnings` are all it says of the rest.
fn passes_with(repo: &TempRepo, id: &str, warnings: &[String]) {
    let out = proob_in(repo, &["run", "check", id, "--json"]);
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert_eq!(out.json()["outcome"]["result"], "no_counterexample", "{}", out.stdout);
    let said: Vec<&str> = out.stderr.lines().filter(|l| l.starts_with("warning: ")).collect();
    assert_eq!(said, warnings.iter().map(|w| format!("warning: {w}")).collect::<Vec<_>>());
    // The words of `validate`.
    let validate = proob_in(repo, &["validate"]);
    assert_eq!(validate.code, 1);
    assert!(warnings.iter().all(|w| validate.stdout.contains(w.as_str())), "{}", validate.stdout);
}

/// `run check <id>` and `run score <id>` do not start, and name `file`.
fn refused(repo: &TempRepo, id: &str, file: &str) {
    for what in ["check", "score"] {
        let out = proob_in(repo, &["run", what, id]);
        assert_eq!(out.code, 2, "{what}: {}{}", out.stdout, out.stderr);
        assert_eq!(out.stdout, "", "{what}: nothing ran");
        assert!(out.stderr.starts_with(&format!("proob: {file}:")), "{what}: {}", out.stderr);
        assert!(out.stderr.contains(&format!("{id}, so its check did not run")), "{what}: {}", out.stderr);
    }
}

#[test]
fn a_bad_tla_label_does_not_stop_one_named_python_check_and_stops_everything_else() {
    let repo = mixed();
    let base = repo.rev("HEAD");
    edit(&repo, "Mutex.tla", TA, "NOTAULID");
    repo.commit("a bad label", NOW - DAY);
    let problem = format!("Mutex.tla:30: {BAD_LABEL}");
    passes_with(&repo, A, std::slice::from_ref(&problem));

    let stopped: [&[&str]; 5] = [
        &["status"],
        &["check", "--base", &base, "--head", "HEAD"],
        &["hash", A],
        &["run", "check", "--all"],
        &["run", "check", "--all", "--kind", "test"],
    ];
    for args in stopped {
        let out = proob_in(&repo, args);
        assert_eq!(out.code, 2, "{args:?}: {}{}", out.stdout, out.stderr);
        assert!(out.stderr.contains(&format!("{problem}; run `proob validate`")), "{args:?}: {}", out.stderr);
    }
}

#[test]
fn bad_go_and_python_labels_and_a_broken_rule_file_do_not_stop_one_named_check() {
    let repo = mixed();
    repo.write(
        "lib/x_test.go",
        "package lib\n\nimport \"testing\"\n\n// proob:NOTAULID\nfunc TestX(t *testing.T) {}\n",
    );
    edit(&repo, "tests/test_vacuous.py", D, "NOTAULID");
    edit(&repo, &property_path(TB), "title", "heading");
    let toml = proob_in(&repo, &["validate"]).stdout;
    let first_line = toml.lines().find(|l| l.starts_with(&property_path(TB))).expect("validate names it").to_string();
    let bad = |place: &str| format!("{place}: {BAD_LABEL}");
    passes_with(&repo, A, &[first_line, bad("tests/test_vacuous.py:9"), bad("lib/x_test.go:5")]);
}

#[test]
fn a_problem_in_a_file_that_names_the_property_refuses_it() {
    // The label is readable, and another in its file is not.
    let repo = mixed();
    edit(&repo, "tests/test_props.py", "01K8V5NQ4A0F3R7Y2M9D6P1XPB", "NOTAULID");
    refused(&repo, A, "tests/test_props.py");

    // A second label of it that proob cannot read, in lower case and another language.
    let repo = mixed();
    edit(&repo, "Mutex.tla", TA, &format!("{} cfg=X", A.to_lowercase()));
    refused(&repo, A, "Mutex.tla");
}

#[test]
fn a_problem_with_the_property_itself_refuses_it() {
    let repo = mixed();
    edit(&repo, "tests/test_props.py", A, &format!("{A}:v2"));
    refused(&repo, A, "tests/test_props.py");

    let repo = mixed();
    edit(&repo, &property_path(A), "title", "heading");
    refused(&repo, A, &property_path(A));

    let repo = mixed();
    repo.write("proob/properties/again.toml", &repo.read(&property_path(A)));
    refused(&repo, A, "proob/properties/again.toml");

    // The same in UTF-16, as Windows PowerShell saves it: not readable, and still about it.
    let repo = mixed();
    let utf16: Vec<u8> = repo.read(&property_path(A)).encode_utf16().flat_map(u16::to_le_bytes).collect();
    std::fs::write(repo.root().join("proob/properties/again.toml"), [&[0xff, 0xfe], &utf16[..]].concat())
        .expect("write");
    refused(&repo, A, "proob/properties/again.toml");

    // Bound in two languages: `validate` lists that too.
    let repo = mixed();
    edit(&repo, "Mutex.tla", TA, A);
    refused(&repo, A, "Mutex.tla");
    let out = proob_in(&repo, &["validate"]);
    assert!(
        out.stdout.contains(&format!("Mutex.tla:30: binding token `proob:{A}` is already bound at")),
        "{}",
        out.stdout
    );
}

/// What ends a scan may hide a second label of the property.
#[test]
fn a_tree_an_adapter_cannot_scan_refuses_every_property() {
    let repo = mixed();
    let config = repo.read("proob/config.toml");
    let rust = "[[adapters]]\nroot = \"gone\"\nlanguage = \"rust\"\nrunner = \"nextest\"\nmutation_tool = \"cargo-mutants\"\n\n[policy]";
    repo.write("proob/config.toml", &config.replace("[policy]", rust));
    repo.write("gone/Cargo.toml", "not toml");
    let out = proob_in(&repo, &["run", "check", A]);
    assert_eq!(out.code, 2, "{}{}", out.stdout, out.stderr);
    assert!(out.stderr.starts_with("proob: adapter: ") && out.stderr.contains("Cargo.toml"), "{}", out.stderr);
}

#[test]
fn a_rule_file_that_is_not_utf8_hides_no_other_problem() {
    let repo = mixed();
    edit(&repo, "Mutex.tla", TA, "NOTAULID");
    std::fs::write(repo.root().join(property_path(TB)), b"title = \"caf\xe9\"\n").expect("write");
    let file = property_path(TB);
    let unread = format!("{file}: cannot read {file}: stream did not contain valid UTF-8");
    passes_with(&repo, A, &[unread, format!("Mutex.tla:30: {BAD_LABEL}")]);
}

#[test]
fn validate_lists_every_bad_label_in_every_language() {
    let two = |fixture: &str, file: &str, ids: [&str; 2]| {
        let repo = if fixture == "tla-spec" { mixed() } else { copy_of(&[fixture]) };
        ids.iter().for_each(|id| edit(&repo, file, id, "NOTAULID"));
        repo.commit("two bad labels", NOW - DAY);
        let out = proob_in(&repo, &["validate"]);
        assert_eq!(out.code, 1, "{fixture}: {}{}", out.stdout, out.stderr);
        let named = out.stdout.lines().filter(|l| l.starts_with(file) && l.contains(BAD_LABEL)).count();
        assert_eq!(named, 2, "{fixture}: {}", out.stdout);
        assert!(out.stdout.contains("proob validate: 2 problems"), "{fixture}: {}", out.stdout);
    };
    two("tla-spec", "Mutex.tla", [TA, TB]);
    two("py-repo", "tests/test_props.py", [A, "01K8V5NQ4A0F3R7Y2M9D6P1XPB"]);
    two("rust-repo", "tests/props.rs", ["01K8V5NQ4A0F3R7Y2M9D6P1XHA", "01K8V5NQ4A0F3R7Y2M9D6P1XHB"]);
    two("go-repo", "interval/interval_test.go", ["01K8V5NQ4A0F3R7Y2M9D6P1XGA", "01K8V5NQ4A0F3R7Y2M9D6P1XGB"]);
    // The Rust adapter reads these too: each is listed once.
    two("kani-crate", "src/lib.rs", ["01K8V5NQ4A0F3R7Y2M9D6P1XKB", "01K8V5NQ4A0F3R7Y2M9D6P1XKC"]);
    two("verus-crate", "clamp/src/lib.rs", ["01K8V5NQ4A0F3R7Y2M9D6P1XVA", "01K8V5NQ4A0F3R7Y2M9D6P1XVB"]);
}
