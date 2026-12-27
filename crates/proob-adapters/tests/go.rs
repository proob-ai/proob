//! The Go adapter against `tests/fixtures/go-repo` and against packages
//! written to fool it, all through the real `go`: discovery, a pass, a
//! counterexample and its replay, and everything that must not be a pass.
//!
//! Needs Go on PATH, and fails (not skips) without it. The first run downloads
//! rapid into Go's module cache.
use proob_adapters::go::{GoAdapter, tools};
use proob_adapters::{
    Adapter, AdapterError, Binding, Budget, Cases, Check, CheckOutcome, Count, Readiness, Seed, TokenProblem,
};
use proob_facts::ulid;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

const A: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XGA";
const B: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XGB";
const C: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XGC";
const DEFAULT: Cases = Cases::AtLeast(Budget::DEFAULT);
/// A property that passes.
const PASSES: &str = "rapid.Check(t, func(t *rapid.T) { rapid.Int().Draw(t, \"n\") })";

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/go-repo").canonicalize().expect("fixture exists")
}

/// A module like the fixture's, with these files.
fn module(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("tempdir");
    for name in ["go.mod", "go.sum"] {
        std::fs::copy(fixture().join(name), dir.path().join(name)).expect("copy");
    }
    for (path, text) in files {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, text).expect("write");
    }
    dir
}

/// A test file of package `p` whose labelled `TestX` has this body, with more declarations after it.
fn test_file(body: &str, more: &str) -> String {
    let uses = |name: &str| if format!("{body}{more}").contains(&format!("{name}.")) { "" } else { "_ " };
    let imports: String = [("flag", "flag"), ("fmt", "fmt"), ("os", "os"), ("time", "time")]
        .iter()
        .map(|(name, path)| format!("\t{}\"{path}\"\n", uses(name)))
        .collect();
    let rapid = uses("rapid");
    format!(
        "package p\n\nimport (\n{imports}\t\"testing\"\n\n\t{rapid}\"pgregory.net/rapid\"\n)\n\n// proob:{A}\nfunc TestX(t *testing.T) {{\n\t{body}\n}}\n\n{more}\n"
    )
}

fn bound(repo: &Path, id: &str) -> Binding {
    let id = ulid::decode(id).expect("ulid");
    GoAdapter::at(".").discover(repo).expect("discovers").into_iter().find(|b| b.id == id).expect("bound")
}

fn check(repo: &Path, id: &str, env: &[(&str, &str)], cases: Cases) -> Check {
    let env = env.iter().map(|(k, v)| (OsString::from(k), OsString::from(v))).collect();
    GoAdapter::at(".").with_tool_env(env).check(repo, &bound(repo, id), cases, Seed(42)).expect("checks")
}

/// The reason a run of the labelled `TestX` in these files is errored.
fn errored(files: &[(&str, &str)], env: &[(&str, &str)]) -> String {
    let dir = module(files);
    match check(dir.path(), A, env, DEFAULT).outcome {
        CheckOutcome::Errored { reason } => reason,
        other => panic!("not errored: {other:?}"),
    }
}

fn ran(files: &[(&str, &str)], env: &[(&str, &str)], cases: Cases) -> Count {
    let dir = module(files);
    match check(dir.path(), A, env, cases).outcome {
        CheckOutcome::NoCounterexample { ran, .. } => ran,
        other => panic!("not a pass: {other:?}"),
    }
}

fn token_problem(files: &[(&str, &str)]) -> TokenProblem {
    let dir = module(files);
    match GoAdapter::at(".").discover(dir.path()) {
        Err(AdapterError::Token { problem, .. }) => problem,
        other => panic!("not a token problem: {other:?}"),
    }
}

#[test]
fn discovery_binds_each_label_to_the_test_files_that_can_change_it() {
    let a = bound(&fixture(), A);
    assert_eq!(a.check_ref, "interval/interval_test.go::TestMergeKeepsEveryPoint");
    assert_eq!(a.files, ["interval/gen_test.go", "interval/interval_test.go"].map(PathBuf::from));
    assert_eq!(GoAdapter::at(".").discover(&fixture()).expect("discovers").len(), 3);
    let below = GoAdapter::at("interval").discover(&fixture()).expect("discovers");
    assert_eq!(below[0].check_ref, "interval_test.go::TestMergeKeepsEveryPoint");
    assert_eq!(below[0].files, a.files, "repo-relative, whatever the root");
}

/// Go takes a byte order mark at the start of a file.
#[test]
fn a_label_on_line_1_after_a_byte_order_mark_is_found() {
    let label = format!("\u{feff}// proob:{A}\npackage p\n");
    let problem = token_problem(&[("x_test.go", &label)]);
    assert!(matches!(problem, TokenProblem::NoGoFunction), "{problem:?}");
}

#[test]
fn a_helper_file_changes_the_hash_and_the_code_under_test_does_not() {
    let test = test_file(PASSES, "");
    let dir = module(&[("x_test.go", &test), ("x.go", "package p\n")]);
    let before = bound(dir.path(), A).binding_hash;
    std::fs::write(dir.path().join("x.go"), "package p\n\nvar V = 1\n").expect("write");
    assert_eq!(bound(dir.path(), A).binding_hash, before);
    let other = |text: &str| {
        std::fs::write(dir.path().join("other_test.go"), text).expect("write");
        bound(dir.path(), A)
    };
    let unrelated = other("package p_test\n\nimport \"testing\"\n\nfunc TestY(t *testing.T) {}\n");
    assert_eq!(unrelated.binding_hash, before, "a test file it cannot reach");
    assert_eq!(unrelated.files, [PathBuf::from("x_test.go")]);
    let method = other("package p\n\nfunc (t T) String() string { return \"\" }\n");
    assert_ne!(method.binding_hash, before, "a method on a type of the code under test");
    assert_ne!(other("//go:build never\n\npackage p\n\nfunc TestX() {}\n").binding_hash, before, "a variant");
}

#[test]
fn rapids_saved_examples_are_part_of_the_check() {
    let test = test_file(PASSES, "");
    let dir = module(&[("x_test.go", &test)]);
    let before = bound(dir.path(), A);
    assert_eq!(before.files, [PathBuf::from("x_test.go")], "old checks without saved examples stay unchanged");

    let write = |path: &str, text: &str| {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, text).expect("write");
    };
    write("testdata/rapid/TestX/TestX-2.fail", "saved input two\n");
    write("testdata/rapid/TestX/TestX-1.fail", "saved input one\n");
    write("testdata/rapid/TestX_sub/TestX_sub-2.fail", "saved subtest input\n");
    write("testdata/rapid/TestX/not-a-failure", "ignored\n");
    write("testdata/rapid/TestXylophone/TestXylophone-1.fail", "similarly named but unrelated\n");
    write("testdata/rapid/TestY/TestY-2.fail", "another test\n");
    let added = bound(dir.path(), A);
    assert_eq!(
        added.files,
        [
            PathBuf::from("testdata/rapid/TestX/TestX-1.fail"),
            PathBuf::from("testdata/rapid/TestX/TestX-2.fail"),
            PathBuf::from("testdata/rapid/TestX_sub/TestX_sub-2.fail"),
            PathBuf::from("x_test.go"),
        ]
    );
    assert_ne!(added.binding_hash, before.binding_hash, "adding a replay invalidates the old record");

    std::fs::write(dir.path().join("testdata/rapid/TestX/TestX-1.fail"), "saved input two\n").expect("write");
    let edited = bound(dir.path(), A);
    assert_ne!(edited.binding_hash, added.binding_hash, "editing a replay invalidates the record");

    std::fs::remove_file(dir.path().join("testdata/rapid/TestX/TestX-1.fail")).expect("remove");
    let deleted = bound(dir.path(), A);
    assert_ne!(deleted.binding_hash, added.binding_hash, "deleting a replay invalidates the recorded version");
    assert_ne!(
        deleted.binding_hash, edited.binding_hash,
        "deleting a replay invalidates the immediately preceding version"
    );
}

#[cfg(unix)]
#[test]
fn rapid_replays_reached_through_symlinks_stop_discovery() {
    use std::os::unix::fs::symlink;

    let test = test_file(PASSES, "");
    let rejected = |link: &str, target: &str, directories: &[&str]| {
        let dir = module(&[("x_test.go", &test)]);
        let outside = tempfile::tempdir().expect("outside tempdir");
        for path in directories {
            std::fs::create_dir_all(outside.path().join(path)).expect("outside directory");
        }
        std::fs::write(outside.path().join("payload"), "outside fixture sentinel\n").expect("outside payload");
        let at = dir.path().join(link);
        std::fs::create_dir_all(at.parent().expect("link parent")).expect("inside directory");
        symlink(outside.path().join(target), &at).expect("link");
        match GoAdapter::at(".").discover(dir.path()) {
            Err(AdapterError::Io { path, message }) => {
                assert_eq!(path, at);
                assert!(
                    message.contains("replace the link with a regular file or directory inside the project"),
                    "{message}"
                );
                assert!(!message.contains("outside fixture sentinel"), "the target was read: {message}");
            }
            other => panic!("did not reject {link}: {other:?}"),
        }
    };

    rejected("testdata", ".", &["rapid/TestX"]);
    rejected("testdata/rapid", ".", &["TestX"]);
    rejected("testdata/rapid/TestX", ".", &[]);
    rejected("testdata/rapid/TestX/TestX-renamed.fail", "payload", &[]);
}

#[test]
fn what_the_program_prints_is_no_part_of_the_example() {
    let print = "fmt.Println(\"key=s3cret\\n        s3cret\"); fmt.Fprint(os.Stderr, \"s3cret\")";
    let body = format!(
        "rapid.Check(t, func(t *rapid.T) {{ n := rapid.IntRange(0, 9).Draw(t, \"n\"); {print}; t.Log(\"a\\n b\"); {print}; t.Fatalf(\"bad\\n%d\", n) }})"
    );
    let witness = |body: &str| {
        let dir = module(&[("x_test.go", &test_file(body, ""))]);
        match check(dir.path(), A, &[], DEFAULT).outcome {
            CheckOutcome::Counterexample { witness, .. } => witness.render().to_string(),
            other => panic!("no counterexample: {other:?}"),
        }
    };
    let note = "(what the program itself printed is left out)";
    assert_eq!(witness(&body), format!("n = 0; a; b; bad; 0 {note}"));
    assert_eq!(witness(&format!("{print}; t.Fail()")), format!("the test failed and logged no reason {note}"));
    let panic = witness(&format!("{print}; panic(\"boom\")"));
    assert!(panic.starts_with("panic: boom") && panic.ends_with(note) && !panic.contains("s3cret"), "{panic}");
}

#[test]
fn a_label_on_what_go_test_does_not_run_is_a_problem() {
    let label = |rest: &str| format!("package p\n\n// proob:{A}\n{rest}\n");
    let method = token_problem(&[("x_test.go", &label("func (s *Suite) TestX() {}"))]);
    assert!(matches!(&method, TokenProblem::NotAGoTest { function, .. } if function == "TestX"), "{method:?}");
    let helper = token_problem(&[("x_test.go", &label("func helper() {}"))]);
    assert!(matches!(&helper, TokenProblem::NotAGoTest { function, .. } if function == "helper"), "{helper:?}");
    assert_eq!(
        token_problem(&[("x.go", &label("func TestX(t *testing.T) {}"))]),
        TokenProblem::NotAGoTestFile,
        "Go reads no test from x.go"
    );
    let dir = module(&[("vendor/v/x_test.go", &label("func helper() {}")), ("_old/x.go", &label("var x int"))]);
    assert_eq!(GoAdapter::at(".").discover(dir.path()), Ok(vec![]), "directories Go leaves out");
}

#[test]
fn a_property_that_holds_passes_with_the_count_rapid_printed() {
    let done = check(&fixture(), A, &[], DEFAULT);
    assert_eq!(done.outcome, CheckOutcome::NoCounterexample { ran: Count::Cases(Budget(256)), replay: Seed(42) });
    let tools: Vec<&str> = done.tool_versions.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(tools, ["go", "rapid"]);
    assert_eq!(done.tool_versions[1].1, "1.3.0");
    let plain = check(&fixture(), C, &[], DEFAULT);
    assert_eq!(plain.outcome, CheckOutcome::NoCounterexample { ran: Count::NoCases, replay: Seed(42) });
}

#[test]
fn a_counterexample_is_shrunk_replays_and_writes_nothing() {
    let CheckOutcome::Counterexample { witness, count, replay } = check(&fixture(), B, &[], DEFAULT).outcome else {
        panic!("Clamp forgets hi")
    };
    assert_eq!(witness.render(), "lo = 0, hi = 0, x = 1; Clamp(1, 0, 0) = 1");
    assert_eq!((count, replay), (Count::Cases(Budget::DEFAULT), Seed(42)));
    let again = check(&fixture(), B, &[], Cases::Exactly(Budget::DEFAULT)).outcome;
    assert_eq!(again, CheckOutcome::Counterexample { witness, count, replay });
    assert!(!fixture().join("interval/testdata").exists(), "rapid left a failure file");
}

#[test]
fn the_count_is_the_projects_own_when_that_is_higher() {
    let test = test_file(PASSES, "");
    let files = [("x_test.go", test.as_str())];
    assert_eq!(ran(&files, &[("RAPID_CHECKS", "1000")], DEFAULT), Count::Cases(Budget(1000)));
    assert_eq!(ran(&files, &[("RAPID_CHECKS", "10")], DEFAULT), Count::Cases(Budget(256)));
    assert_eq!(ran(&files, &[("GOFLAGS", "-short")], DEFAULT), Count::Cases(Budget(256)), "-short divides by five");
    assert_eq!(ran(&files, &[], Cases::Exactly(Budget(40))), Count::Cases(Budget(40)));
    let own = |n: u32| test_file(PASSES, &format!("func init() {{ flag.Set(\"rapid.checks\", \"{n}\") }}"));
    assert_eq!(ran(&[("x_test.go", &own(3000))], &[], DEFAULT), Count::Cases(Budget(3000)));
    let low = errored(&[("x_test.go", &own(10))], &[]);
    assert!(low.contains("ran 10 cases, fewer than the 256"), "{low}");
}

#[test]
fn a_test_that_did_not_run_to_a_pass_is_errored() {
    let says = |body: &str, more: &str, expected: &str| {
        let why = errored(&[("x_test.go", &test_file(body, more))], &[]);
        assert!(why.contains(expected), "{expected}: {why}");
    };
    says("t.Skip(\"not today\")", "", "not tested: the test skipped itself; bound test `x_test.go::TestX` was skipped");
    says(
        "t.Run(\"linux\", func(t *testing.T) { t.Skip() })",
        "",
        "not tested: the test skipped a part of itself; bound test `x_test.go::TestX` skipped its subtest `TestX/linux`, so that part was not checked; run it on a system",
    );
    says(PASSES, "func TestMain(m *testing.M) { os.Exit(0) }", "go ran no test");
    says(PASSES, "func TestMain(m *testing.M) { m.Run(); os.Exit(1) }", "passed but its package failed (exit code 1)");
    says(PASSES, "func TestMain(m *testing.M) { m.Run(); os.Exit(m.Run()) }", "TestMain calls m.Run() twice");
    says("os.Exit(3)", "", "started and never finished");
    says("undefined()", "", "could not build the package");
    says("fmt.Printf(\"%d\", \"s\")", "", "could not build the package");
    says(
        "rapid.Check(t, func(t *rapid.T) { if rapid.Int().Draw(t, \"n\") != 7 { t.Skip() } })",
        "",
        "too many inputs were skipped",
    );
    says(
        "i := 0; rapid.Check(t, func(t *rapid.T) { rapid.Int().Draw(t, \"n\"); i++; if i == 5 { t.Fatal(\"once\") } })",
        "",
        "flaky test",
    );
}

#[test]
fn a_test_that_calls_rapid_and_generates_nothing_is_not_tested() {
    let guarded = format!("if os.Getenv(\"PROOB_NO_SUCH\") == \"\" {{ return }}; {PASSES}");
    let empty = format!("for _, name := range []string{{}} {{ t.Run(name, func(t *testing.T) {{ {PASSES} }}) }}");
    for body in [guarded.as_str(), &empty] {
        let why = errored(&[("x_test.go", &test_file(body, ""))], &[]);
        assert!(why.starts_with("not tested: the test generated no inputs; "), "{why}");
    }
    let helper = format!("func helper(t *testing.T) {{ if false {{ {PASSES} }} }}");
    assert_eq!(ran(&[("x_test.go", &test_file("helper(t)", &helper))], &[], DEFAULT), Count::NoCases, "out of sight");
}

#[test]
fn a_skip_in_goflags_drops_neither_the_test_nor_a_subtest() {
    let test = test_file(PASSES, "");
    assert_eq!(ran(&[("x_test.go", &test)], &[("GOFLAGS", "-skip=TestX")], DEFAULT), Count::Cases(Budget(256)));
    let failing = format!("{PASSES}; t.Run(\"b\", func(t *testing.T) {{ t.Fatal(\"bug\") }})");
    let dir = module(&[("x_test.go", &test_file(&failing, ""))]);
    let done = check(dir.path(), A, &[("GOFLAGS", "-skip=TestX/b")], DEFAULT).outcome;
    assert!(matches!(done, CheckOutcome::Counterexample { .. }), "{done:?}");
}

#[cfg(unix)]
#[test]
fn files_go_ignores_are_no_part_of_a_check() {
    let test = test_file(PASSES, "");
    let dir = module(&[("x_test.go", &test), ("_old_test.go", &test), (".x_test.go", &test)]);
    std::os::unix::fs::symlink("me@host.123:456", dir.path().join(".#x_test.go")).expect("an editor's lock");
    assert_eq!(bound(dir.path(), A).files, [PathBuf::from("x_test.go")]);
}

#[test]
fn the_labelled_test_runs_and_never_its_namesake() {
    let tagged = format!("//go:build integration\n\n{}", test_file(PASSES, ""));
    let namesake = "//go:build !integration\n\npackage p\n\nimport \"testing\"\n\nfunc TestX(t *testing.T) {}\n";
    let files = [("a_test.go", tagged.as_str()), ("b_test.go", namesake)];
    let left_out = errored(&files, &[]);
    assert!(left_out.contains("is not in this build") && left_out.contains("GOFLAGS=-tags"), "{left_out}");
    assert_eq!(ran(&files, &[("GOFLAGS", "-tags=integration")], DEFAULT), Count::Cases(Budget(256)));

    let outer = "package p_test\n\nimport \"testing\"\n\nfunc TestX(t *testing.T) {}\n";
    let both = errored(&[("a_test.go", &test_file("t.Fatal()", "")), ("b_test.go", outer)], &[]);
    assert!(both.contains("more than one test"), "{both}");
}

#[test]
fn a_rapid_that_ignores_the_environment_proves_nothing() {
    let test = test_file(PASSES, "func init() { flag.Set(\"rapid.checks\", \"3000\") }");
    let go_mod = "module example.com/old\n\ngo 1.25\n\nrequire pgregory.net/rapid v1.2.0\n";
    let go_sum = "pgregory.net/rapid v1.2.0 h1:keKAYRcjm+e1F0oAuU5F5+YPAWcyxNNRK2wud503Gnk=\npgregory.net/rapid v1.2.0/go.mod h1:PY5XlDGj0+V1FCq0o192FdRhpKHGTRIWBgqjDBTrq04=\n";
    let why = errored(&[("x_test.go", &test), ("go.mod", go_mod), ("go.sum", go_sum)], &[]);
    assert!(why.contains("rapid v1.2.0, which ignores proob's seed") && why.contains("rapid@v1.3.0"), "{why}");

    let pinned = go_mod.replace("v1.2.0", "v1.3.0") + "\nreplace pgregory.net/rapid => pgregory.net/rapid v1.2.0\n";
    let why = errored(&[("x_test.go", &test), ("go.mod", &pinned), ("go.sum", go_sum)], &[]);
    assert!(why.contains("rapid v1.2.0, which ignores proob's seed"), "{why}");
}

#[test]
fn a_nested_module_runs_in_itself() {
    let dir = module(&[("tool/x_test.go", &test_file(PASSES, ""))]);
    for name in ["go.mod", "go.sum"] {
        std::fs::copy(fixture().join(name), dir.path().join("tool").join(name)).expect("copy");
    }
    assert!(matches!(check(dir.path(), A, &[], DEFAULT).outcome, CheckOutcome::NoCounterexample { .. }));
}

#[test]
fn without_go_the_reason_says_what_to_install() {
    let empty = tempfile::tempdir().expect("tempdir");
    let env = vec![(OsString::from("PATH"), empty.path().as_os_str().to_owned())];
    let adapter = GoAdapter::at(".").with_tool_env(env.clone());
    let Readiness::Missing { reason, .. } = adapter.readiness(&fixture()) else { panic!("ready without go") };
    assert!(reason.contains("install Go"), "{reason}");
    assert!(tools::resolve(&fixture(), &env).is_err());
    let done = adapter.check(&fixture(), &bound(&fixture(), A), DEFAULT, Seed(1)).expect("checks");
    assert!(matches!(done.outcome, CheckOutcome::Errored { .. }));
    let Readiness::Ready(versions) = GoAdapter::at(".").readiness(&fixture()) else { panic!("not ready with go") };
    assert_eq!(versions[0].0, "go");
}

#[test]
fn strength_is_refused_not_faked() {
    let refused = GoAdapter::at(".").score(&fixture(), &bound(&fixture(), A), &[]);
    assert!(matches!(refused, Err(AdapterError::Unmeasured { .. })), "{refused:?}");
}
