//! The TLA+ adapter against `tests/fixtures/tla-spec`: discovery and binding
//! sets, the argv, config refusals, the outcome table over the captured TLC
//! 2.19 outputs in `tests/fixtures/tla`, and real runs of TLC (check and
//! score). Real runs need `java` on `PATH` and `PROOB_TLA2TOOLS` naming a
//! `tla2tools.jar`; without them they say so and return, and fail instead
//! under `PROOB_REQUIRE_TLC=1`.
use proob_adapters::mutation::Limits;
use proob_adapters::tla::TlaAdapter;
use proob_adapters::tla::check::{outcome, plan, stopped};
use proob_adapters::tla::tools::{JAR_ENV, Resolution, Tools, resolve};
use proob_adapters::tla::trace::{self, Divergence, Fit, Traced};
use proob_adapters::{
    Adapter, AdapterError, Binding, Budget, Cases, CheckOutcome, RegistryError, ScoreOutcome, Seed, Tally,
    TokenProblem, WITNESS_CAP, WitnessPolicy,
};
use proob_core::types::Kind;
use proob_facts::parsers::tlc::classify;
use proob_facts::ulid;
use proob_spawn::SpawnError;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

const MUTUAL_EXCLUSION: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XTA";
const COUNT_BELOW_TWO: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XTB";
const SOMEONE_ENTERS: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XTC";

fn id(text: &str) -> u128 {
    ulid::decode(text).expect("ulid")
}

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/tla-spec").canonicalize().expect("fixture exists")
}

fn captured(case: &str) -> (String, String, Option<i32>) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/tla");
    let read = |ext: &str| std::fs::read_to_string(dir.join(format!("{case}.{ext}"))).unwrap_or_default();
    (read("stdout.txt"), read("stderr.txt"), read("exit").trim().parse().ok())
}

fn binding(text: &str) -> Binding {
    TlaAdapter::at(".")
        .discover(&fixture())
        .expect("discovery succeeds")
        .into_iter()
        .find(|b| b.id == id(text))
        .unwrap_or_else(|| panic!("{text} is bound"))
}

fn write(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
    std::fs::write(path, text).expect("write");
}

// ---------------------------------------------------------------------------
// Discovery
// ---------------------------------------------------------------------------

#[test]
fn discovery_binds_each_tokened_definition_as_a_model_with_its_modules_and_cfg() {
    let found = TlaAdapter::at(".").discover(&fixture()).expect("discovery succeeds");
    let ids: Vec<u128> = found.iter().map(|b| b.id).collect();
    assert_eq!(ids, [MUTUAL_EXCLUSION, COUNT_BELOW_TWO, SOMEONE_ENTERS].map(id).to_vec());
    let b = &found[0];
    assert_eq!(b.kind, Kind::Model);
    assert_eq!(b.check_ref, "Mutex.tla MutualExclusion");
    assert_eq!(b.token.to_string(), "Mutex.tla:30");
    let files: Vec<PathBuf> = ["Bounds.tla", "Mutex.cfg", "Mutex.tla"].iter().map(PathBuf::from).collect();
    assert_eq!(b.files, files, "the module, its cfg, and the local module it extends; not Naturals");
}

#[test]
fn a_root_below_the_repository_and_its_problems() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    let spec = "---- MODULE S ----\nEXTENDS Naturals, Helper\nVARIABLE x\nInit == x = 0\nNext == x' = x\n\\* proob:01K8V5NQ4A0F3R7Y2M9D6P1XWA\nInv == x = 0\n====\n";
    write(root, "specs/S.tla", spec);
    write(root, "specs/Helper.tla", "---- MODULE Helper ----\nINSTANCE Deep\n====\n");
    write(root, "specs/Deep.tla", "---- MODULE Deep ----\n====\n");
    write(root, "specs/Other.tla", "---- MODULE Other ----\n====\n");
    let adapter = TlaAdapter::at("specs");
    let missing_cfg = adapter.discover(root).expect_err("no cfg");
    assert!(
        matches!(&missing_cfg, AdapterError::Token { problem: TokenProblem::NoTlaConfig { config }, .. } if config == "S.cfg"),
        "{missing_cfg}"
    );
    write(root, "specs/S.cfg", "INIT Init\nNEXT Next\nINVARIANT Inv\n");
    let found = adapter.discover(root).expect("discovery succeeds");
    assert_eq!(found[0].check_ref, "S.tla Inv");
    assert_eq!(found[0].token.to_string(), "specs/S.tla:6");
    let files: Vec<PathBuf> =
        ["specs/Deep.tla", "specs/Helper.tla", "specs/S.cfg", "specs/S.tla"].iter().map(PathBuf::from).collect();
    assert_eq!(found[0].files, files, "transitive through EXTENDS and INSTANCE; Other is not reached");
    let before = found[0].binding_hash;
    write(root, "specs/Deep.tla", "---- MODULE Deep ----\nX == 1\n====\n");
    assert_ne!(adapter.discover(root).expect("discovers")[0].binding_hash, before);
    write(root, "specs/T.tla", "---- MODULE T ----\n\\* proob:01K8V5NQ4A0F3R7Y2M9D6P1XWB\nVARIABLE y\n====\n");
    let err = adapter.discover(root).expect_err("binds nothing");
    assert!(matches!(&err, AdapterError::Token { problem: TokenProblem::NoTlaDefinition, .. }), "{err}");
    write(root, "specs/T.tla", "---- MODULE T ----\n\\* proob:01K8V5NQ4A0F3R7Y2M9D6P1XWA\nJ == TRUE\n====\n");
    write(root, "specs/T.cfg", "INVARIANT J\n");
    assert!(matches!(adapter.discover(root), Err(AdapterError::Duplicate { .. })));
}

#[test]
fn an_imported_module_that_is_not_utf_8_still_brings_its_own_imports() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path();
    write(root, "A.tla", "---- MODULE A ----\nEXTENDS B\n\\* proob:01K8V5NQ4A0F3R7Y2M9D6P1XWA\nInv == TRUE\n====\n");
    write(root, "A.cfg", "INVARIANT Inv\n");
    write(root, "C.tla", "---- MODULE C ----\n====\n");
    let with = |name: &[u8]| {
        let text = [b"---- MODULE B ----\n\\* caf", name, b"\nEXTENDS C\n====\n"].concat();
        std::fs::write(root.join("B.tla"), text).expect("write");
        TlaAdapter::at(".").discover(root).expect("discovery succeeds").remove(0)
    };
    let before = with(b"\xe9");
    let files: Vec<PathBuf> = ["A.cfg", "A.tla", "B.tla", "C.tla"].iter().map(PathBuf::from).collect();
    assert_eq!(before.files, files);
    assert_ne!(with(b"\xe8").binding_hash, before.binding_hash);
}

// ---------------------------------------------------------------------------
// Argv and config
// ---------------------------------------------------------------------------

#[test]
fn the_argv_runs_one_worker_with_a_fixed_fingerprint_and_seed_in_its_own_metadir() {
    let tools = Tools { java: "/j/java".into(), jar: "/t/tla2tools.jar".into(), versions: Vec::new() };
    let c = plan(
        &tools,
        Path::new("/lab/model/Mutex.tla"),
        Path::new("/lab/c.cfg"),
        Path::new("/lab/meta-1"),
        Path::new("/lab"),
        Duration::ZERO,
    );
    let args: Vec<String> = c.args().iter().map(|a| a.to_string_lossy().into_owned()).collect();
    assert_eq!(
        args,
        [
            "-XX:+UseParallelGC",
            "-Djava.io.tmpdir=/lab",
            "-cp",
            "/t/tla2tools.jar",
            "tlc2.TLC",
            "-config",
            "/lab/c.cfg",
            "-workers",
            "1",
            "-fp",
            "0",
            "-seed",
            "0",
            "-metadir",
            "/lab/meta-1",
            "/lab/model/Mutex.tla"
        ]
    );
    assert!(!args.iter().any(|a| a == "-deadlock"), "deadlock is the cfg's to turn off");
}

#[test]
fn config_refuses_what_the_tla_adapter_does_not_take() {
    use proob_facts::config::parse_config;
    let config = |runner: &str, tool: &str, options: &str| {
        let text = format!(
            "schema_version = 1\n[[adapters]]\nroot = \".\"\nlanguage = \"tla\"\nrunner = \"{runner}\"\nmutation_tool = \"{tool}\"\n{options}\n[policy]\nholds = \"pass\"\nchecked = \"pass\"\nproposed = \"pass\"\nwaived = \"pass\"\nnot_checked_within_grace = \"pass\"\nnot_checked_after_grace = \"warn\"\nre_approve = \"warn\"\nbroken_affected = \"block\"\nbroken_unaffected = \"pass\"\n"
        );
        proob_adapters::adapters_for(&parse_config(&text).expect("parses"))
    };
    let ok = config("tlc", "spec-mutants", "max_mutants = 5").expect("accepted");
    assert_eq!(ok[0].language(), proob_adapters::Language::Tla);
    let refused = |runner: &str, tool: &str, options: &str| config(runner, tool, options).err().expect("refused");
    assert!(matches!(refused("apalache", "spec-mutants", ""), RegistryError::UnsupportedRunner { .. }));
    assert!(matches!(refused("tlc", "mutmut", ""), RegistryError::UnsupportedMutationTool { .. }));
    config("tlc", "spec-mutants", "jobs = 2").expect("accepted");
    assert!(matches!(
        refused("tlc", "spec-mutants", "jobs = 0"),
        RegistryError::UnsupportedOption { option: "jobs", .. }
    ));
    assert!(matches!(
        refused("tlc", "spec-mutants", "max_mutants = 0"),
        RegistryError::UnsupportedOption { option: "max_mutants", .. }
    ));
    assert!(matches!(
        refused("tlc", "spec-mutants", "features = [\"x\"]"),
        RegistryError::UnsupportedOption { option: "features", .. }
    ));
}

// ---------------------------------------------------------------------------
// The outcome table over captured TLC output
// ---------------------------------------------------------------------------

fn judged(case: &str, name: &str) -> CheckOutcome {
    let (stdout, stderr, code) = captured(case);
    outcome(classify(&stdout, &stderr), code, name)
}

fn reason(o: &CheckOutcome) -> &str {
    match o {
        CheckOutcome::Errored { reason } => reason,
        other => panic!("expected errored, got {other:?}"),
    }
}

#[test]
fn each_row_of_the_outcome_table() {
    assert_eq!(judged("no_error", "MutualExclusion"), CheckOutcome::NoViolation);
    let CheckOutcome::Violation { trace } = judged("invariant_violated", "CountBelowTwo") else { panic!() };
    assert!(trace.starts_with("Invariant CountBelowTwo is violated.\nState 1: <Initial predicate>"), "{trace}");
    assert!(trace.contains("/\\ count = 2"), "the last state: {trace}");
    assert!(reason(&judged("invariant_violated", "MutualExclusion")).contains("only `MutualExclusion` was checked"));
    let CheckOutcome::Violation { trace } = judged("temporal_violated", "SomeoneEnters") else { panic!() };
    assert!(trace.contains("Stuttering"), "{trace}");
    let CheckOutcome::Violation { trace } = judged("action_violated", "StaysLocked") else { panic!() };
    assert!(trace.starts_with("Property StaysLocked is violated.\nState 1: <Initial predicate>"), "{trace}");
    assert!(trace.contains("State 3: <Release"), "{trace}");
    assert!(reason(&judged("action_violated", "MutualExclusion")).contains("only `MutualExclusion` was checked"));
    let CheckOutcome::Violation { trace } = judged("action_violated_at_a_line", "StartsFree") else { panic!() };
    assert!(trace.starts_with("Property StartsFree is violated (line 37, col 24"), "{trace}");
    for (case, what) in [("invariant_violated_initially", "Invariant"), ("property_violated_initially", "Property")] {
        let CheckOutcome::Violation { trace } = judged(case, "CountBelowTwo") else { panic!("{case}") };
        assert!(trace.starts_with(&format!("{what} CountBelowTwo is violated.\nState 1: <Initial")), "{trace}");
        assert!(trace.ends_with("/\\ count = 2"), "{trace}");
    }
    assert!(reason(&judged("deadlock", "MutualExclusion")).starts_with("deadlock reached"));
    assert!(reason(&judged("deadlock", "MutualExclusion")).contains("CHECK_DEADLOCK FALSE"));
    assert!(reason(&judged("parse_error", "MutualExclusion")).starts_with("TLC could not parse the spec"));
    assert!(reason(&judged("semantic_error", "MutualExclusion")).contains("Unknown operator"));
    assert!(reason(&judged("unrecognised", "MutualExclusion")).starts_with("unrecognised TLC output"));
    assert!(reason(&judged("no_states", "MutualExclusion")).contains("TLC explored 0 reachable states"));
    let (stdout, _, _) = captured("no_error");
    assert!(
        reason(&outcome(classify(&stdout, ""), Some(1), "MutualExclusion")).contains("exit code 1"),
        "the exit code must agree"
    );
    assert!(reason(&outcome(classify(&stdout, ""), None, "M")).contains("signal"));
}

/// TLC's stdout for an `error` followed by a 15-state trace of five
/// variables per state, too long for any cap to hold whole.
fn long_race(error: &str) -> String {
    let state = |i: usize| {
        let vars =
            ["owner", "queue", "pending", "done", "epoch"].map(|v| format!("/\\ {v} = <<\"req{i}\", {i}, {}>>", i * 7));
        format!("State {i}: <Step line {i}, col 1 to line {i}, col 40 of module Race>\n{}\n\n", vars.join("\n"))
    };
    let states: String = (1..=15).map(state).collect();
    format!("{error}\nError: The behavior up to this point is:\n{states}15 states generated\nFinished in 00s\n")
}

#[test]
fn a_violation_trace_past_the_witness_cap_keeps_the_first_state_and_the_steps_into_the_violation() {
    for (error, what) in [
        ("Error: Invariant Inv is violated.", "Invariant Inv is violated."),
        ("Error: Action property Inv is violated.", "Property Inv is violated."),
        ("Error: Temporal properties were violated.", "Temporal property Inv is violated."),
    ] {
        let CheckOutcome::Violation { trace } = outcome(classify(&long_race(error), ""), Some(12), "Inv") else {
            panic!("{error}")
        };
        assert!(trace.len() <= WITNESS_CAP, "{} bytes", trace.len());
        assert!(trace.starts_with(&format!("{what}\nState 1: <Step")), "{trace}");
        let shown: Vec<&str> =
            trace.lines().filter_map(|l| l.strip_prefix("State ")?.split_once(':')).map(|(n, _)| n).collect();
        assert!(shown.ends_with(&["13", "14", "15"]), "the steps into the violation: {trace}");
        let gap = format!("\n… {} states left out (15 in all)\nState {}: <Step", 15 - shown.len(), shown[1]);
        assert!(trace.contains(&gap), "{trace}");
        assert!(trace.ends_with("/\\ epoch = <<\"req15\", 15, 105>>"), "the last state whole: {trace}");
    }
}

#[test]
fn a_deadlock_trace_fits_the_reason_cap_and_keeps_its_last_state() {
    let why = reason(&outcome(classify(&long_race("Error: Deadlock reached."), ""), Some(11), "Inv")).to_string();
    assert!(why.len() <= 600, "{} bytes", why.len());
    assert!(why.contains("states left out (15 in all)"), "{why}");
    assert!(why.ends_with("/\\ epoch = <<\"req15\", 15, 105>>"), "the last state whole: {why}");
}

#[test]
fn a_run_that_never_finished_is_errored() {
    let t = SpawnError::TimedOut { program: "java".into(), after: Duration::from_secs(1800) };
    assert!(reason(&stopped(&t)).contains("timed out after 30 minutes"));
    let m = SpawnError::OutOfMemory { program: "java".into(), limit_bytes: 1 << 30, peak_bytes: 2 << 30 };
    assert!(reason(&stopped(&m)).contains("1024 MB") && reason(&stopped(&m)).contains("out of memory"));
}

#[test]
fn without_the_jar_check_and_score_are_errored_with_how_to_set_it() {
    let adapter = TlaAdapter::at(".").with_tool_env(vec![(OsString::from(JAR_ENV), OsString::new())]);
    let b = binding(MUTUAL_EXCLUSION);
    let check = adapter.check(&fixture(), &b, Cases::Exactly(Budget::DEFAULT), Seed(0)).expect("runs");
    assert!(reason(&check.outcome).contains("set PROOB_TLA2TOOLS"), "{:?}", check.outcome);
    let score = adapter.score(&fixture(), &b, &[]).expect("runs");
    assert!(matches!(&score.outcome, ScoreOutcome::Errored { reason } if reason.starts_with("TLC was not found")));
}

// ---------------------------------------------------------------------------
// Real TLC
// ---------------------------------------------------------------------------

/// Whether TLC resolves here; when it does not, says why, and panics under `PROOB_REQUIRE_TLC=1`.
fn tlc_here() -> bool {
    match resolve(&[]) {
        Resolution::Ready(_) => true,
        Resolution::Missing { reason, .. } if std::env::var("PROOB_REQUIRE_TLC").as_deref() == Ok("1") => {
            panic!("PROOB_REQUIRE_TLC=1 but TLC does not resolve: {reason}")
        }
        Resolution::Missing { reason, .. } => {
            eprintln!("skipped: {reason}");
            false
        }
    }
}

/// The pinned jar resolves: `resolve` compares its SHA-256 with the pin's
/// (a jar with another digest is refused, in `tla::tools`' unit tests).
#[test]
fn the_pinned_jar_resolves() {
    if !tlc_here() {
        return;
    }
    let Resolution::Ready(tools) = resolve(&[]) else { unreachable!("tlc_here resolved it") };
    assert!(tools.versions.iter().any(|(k, _)| k == "java"), "{:?}", tools.versions);
}

fn listing(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut out: Vec<(PathBuf, Vec<u8>)> = std::fs::read_dir(dir)
        .expect("dir")
        .map(|e| e.expect("entry").path())
        .map(|p| (p.clone(), std::fs::read(&p).unwrap_or_default()))
        .collect();
    out.sort();
    out
}

#[test]
fn tlc_finds_no_violation_of_the_holding_invariant_and_a_trace_for_the_others() {
    if !tlc_here() {
        return;
    }
    let before = listing(&fixture());
    let adapter = TlaAdapter::at(".");
    let holds =
        adapter.check(&fixture(), &binding(MUTUAL_EXCLUSION), Cases::Exactly(Budget::DEFAULT), Seed(0)).expect("runs");
    assert_eq!(holds.outcome, CheckOutcome::NoViolation);
    assert_eq!(holds.unchecked, ["CountBelowTwo", "SomeoneEnters"], "the cfg's other checks are named");
    let names: Vec<&str> = holds.tool_versions.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(names, ["java", "tlc"]);
    let fails =
        adapter.check(&fixture(), &binding(COUNT_BELOW_TWO), Cases::Exactly(Budget::DEFAULT), Seed(0)).expect("runs");
    let CheckOutcome::Violation { trace } = &fails.outcome else { panic!("{:?}", fails.outcome) };
    assert!(trace.starts_with("Invariant CountBelowTwo is violated.\nState 1:"), "{trace}");
    let temporal =
        adapter.check(&fixture(), &binding(SOMEONE_ENTERS), Cases::Exactly(Budget::DEFAULT), Seed(0)).expect("runs");
    assert!(
        matches!(&temporal.outcome, CheckOutcome::Violation { trace } if trace.starts_with("Temporal property SomeoneEnters"))
    );
    assert_eq!(listing(&fixture()), before, "nothing is written into the repository");
}

/// `Init == FALSE /\ ...`: TLC exits 0 with no error over no state at all.
#[test]
fn an_init_that_admits_no_state_is_errored_not_a_pass() {
    if !tlc_here() {
        return;
    }
    let copy = tempfile::tempdir().expect("tempdir");
    for entry in std::fs::read_dir(fixture()).expect("dir") {
        let path = entry.expect("entry").path();
        std::fs::copy(&path, copy.path().join(path.file_name().expect("name"))).expect("copy");
    }
    let spec = copy.path().join("Mutex.tla");
    let text = std::fs::read_to_string(&spec).expect("read");
    assert!(text.contains("Init == "), "the fixture defines Init");
    std::fs::write(&spec, text.replacen("Init == ", "Init == FALSE /\\ ", 1)).expect("write");
    let adapter = TlaAdapter::at(".");
    let b = adapter
        .discover(copy.path())
        .expect("discovery succeeds")
        .into_iter()
        .find(|b| b.id == id(MUTUAL_EXCLUSION))
        .expect("bound");
    let out = adapter.check(copy.path(), &b, Cases::Exactly(Budget::DEFAULT), Seed(0)).expect("runs");
    assert!(reason(&out.outcome).contains("0 reachable states"), "{:?}", out.outcome);
}

/// Each spec breaks its property, yet TLC completes without error and only
/// warns: a constraint cuts the step fairness needs, symmetry folds the two
/// states `turn` moves between, and a subscript without `y` lets `y` change.
#[test]
fn a_run_in_which_tlc_can_miss_a_violation_is_errored_and_safety_under_a_constraint_still_passes() {
    if !tlc_here() {
        return;
    }
    const COUNTER: &str = "VARIABLES x, done\nvars == <<x, done>>\nInit == x = 0 /\\ done = FALSE\n\
        Next == x' = (x + 1) % 5 /\\ UNCHANGED done\nSpec == Init /\\ [][Next]_vars /\\ WF_vars(Next)\n\
        Low == x < 3\nLowNext == x' < 3\n";
    const TURNS: &str = "CONSTANTS a, b\nVARIABLE turn\nPerms == Permutations({a, b})\nInit == turn \\in {a, b}\n\
        Next == turn' \\in {a, b} \\ {turn}\nSpec == Init /\\ [][Next]_turn /\\ WF_turn(Next)\n";
    const LOOSE: &str =
        "VARIABLES x, y\nInit == x = 0 /\\ y = 0\nNext == x' = 1 - x /\\ y' = y\nSpec == Init /\\ [][Next]_x\n";
    let check = |spec: &str, property: &str, cfg: &str| {
        let repo = tempfile::tempdir().expect("tempdir");
        let text = format!(
            "---- MODULE M ----\nEXTENDS Naturals, TLC\n{spec}\\* proob:{MUTUAL_EXCLUSION}\nBound == {property}\n====\n"
        );
        write(repo.path(), "M.tla", &text);
        write(repo.path(), "M.cfg", &format!("SPECIFICATION Spec\nCHECK_DEADLOCK FALSE\n{cfg}\n"));
        let adapter = TlaAdapter::at(".");
        let bound = adapter.discover(repo.path()).expect("discovery succeeds").remove(0);
        adapter.check(repo.path(), &bound, Cases::Exactly(Budget::DEFAULT), Seed(0)).expect("runs").outcome
    };
    let turns = "CONSTANTS a = a b = b\nPROPERTY Bound";
    for (spec, property, cfg) in [(COUNTER, "<>done", "PROPERTY Bound"), (TURNS, "<>[](turn = a)", turns)] {
        let out = check(spec, property, cfg);
        assert!(matches!(out, CheckOutcome::Violation { .. }), "the property is false: {out:?}");
    }
    for (spec, property, cfg, why) in [
        (COUNTER, "<>done", "CONSTRAINT Low\nPROPERTY Bound", "has a CONSTRAINT"),
        (COUNTER, "<>done", "ACTION_CONSTRAINT LowNext\nPROPERTY Bound", "or ACTION_CONSTRAINT"),
        (TURNS, "<>[](turn = a)", &format!("SYMMETRY Perms\n{turns}"), "has SYMMETRY"),
        (LOOSE, "y = 0", "INVARIANT Bound", "does not list every variable"),
    ] {
        let out = check(spec, property, cfg);
        assert!(reason(&out).contains("proves nothing") && reason(&out).contains(why), "{cfg}: {out:?}");
    }
    for (property, cfg) in [
        ("x < 5", "CONSTRAINT Low\nINVARIANT Bound"),
        ("[][x' < 5]_vars", "CONSTRAINT Low\nPROPERTY Bound"),
        ("[][x' < 5]_vars", "ACTION_CONSTRAINT LowNext\nPROPERTY Bound"),
    ] {
        assert_eq!(check(COUNTER, property, cfg), CheckOutcome::NoViolation, "{cfg}");
    }
}

/// `[][A]_v` under `PROPERTY`: TLC names the property, or the line of one conjunct.
#[test]
fn a_broken_action_property_is_a_violation_and_kills_its_mutants() {
    if !tlc_here() {
        return;
    }
    let repo = tempfile::tempdir().expect("tempdir");
    let (up, down, starts) = ("01K8V5NQ4A0F3R7Y2M9D6P1XTD", "01K8V5NQ4A0F3R7Y2M9D6P1XTE", "01K8V5NQ4A0F3R7Y2M9D6P1XTF");
    let spec = format!(
        "---- MODULE Counter ----\nEXTENDS Naturals\nVARIABLE x\nInit == x = 0\nNext == x < 3 /\\ x' = x + 1\n\
         Spec == Init /\\ [][Next]_x\n\
         \\* proob:{up}\nOnlyUp == [][x' > x]_x\n\\* proob:{down}\nOnlyDown == [][x' < x]_x\n\
         \\* proob:{starts}\nZeroThenDown == x = 0 /\\ [][x' < x]_x\n====\n"
    );
    write(repo.path(), "Counter.tla", &spec);
    let cfg = "SPECIFICATION Spec\nPROPERTIES OnlyUp OnlyDown ZeroThenDown\nCHECK_DEADLOCK FALSE\n";
    write(repo.path(), "Counter.cfg", cfg);
    let adapter = TlaAdapter::at(".");
    let bindings = adapter.discover(repo.path()).expect("discovery succeeds");
    let bound = |text: &str| bindings.iter().find(|b| b.id == id(text)).expect("bound");
    let check =
        |text| adapter.check(repo.path(), bound(text), Cases::Exactly(Budget::DEFAULT), Seed(0)).expect("runs").outcome;
    assert_eq!(check(up), CheckOutcome::NoViolation);
    for (text, what) in [(down, "Property OnlyDown is violated."), (starts, "Property ZeroThenDown is violated (line ")]
    {
        let CheckOutcome::Violation { trace } = check(text) else { panic!("{:?}", check(text)) };
        assert!(trace.starts_with(what) && trace.ends_with("x = 1"), "{trace}");
    }
    let score = adapter.score(repo.path(), bound(up), &[]).expect("runs");
    let Some(Tally { killed, .. }) = score.outcome.tally() else { panic!("{:?}", score.outcome) };
    assert!(killed >= 1, "`x' = x - 1` breaks OnlyUp: {:?}", score.outcome);
}

#[test]
fn the_score_of_the_holding_invariant_kills_a_spec_mutant() {
    if !tlc_here() {
        return;
    }
    let score = TlaAdapter::at(".").score(&fixture(), &binding(MUTUAL_EXCLUSION), &[]).expect("runs");
    let Some(Tally { killed, survived, unviable, unsampled, .. }) = score.outcome.tally() else {
        panic!("{:?}", score.outcome)
    };
    eprintln!("killed {killed}, survived {survived}, unviable {unviable}");
    assert!(killed >= 1, "dropping `lock = FALSE` from Acquire breaks mutual exclusion");
    assert_eq!(unsampled, 0);
    assert!(score.tool_versions.contains(&("spec-mutants".to_string(), "tla-spec-mutants-v1".to_string())));
    assert!(score.tool_versions.iter().any(|(k, _)| k == "tlc"));
    let errored = TlaAdapter::at(".").score(&fixture(), &binding(COUNT_BELOW_TWO), &[]).expect("runs");
    assert!(
        matches!(&errored.outcome, ScoreOutcome::Errored { reason } if reason.starts_with("baseline failed")),
        "{:?}",
        errored.outcome
    );
}

/// Every mutant here ends by itself, so no fate hangs on the machine's speed. The scored `java` logs its
/// command line, one line a run, before it becomes the real one.
#[cfg(unix)]
#[test]
fn mutants_side_by_side_give_the_sequential_score_each_with_one_worker_and_a_fixed_seed() {
    use std::os::unix::fs::PermissionsExt;
    if !tlc_here() {
        return;
    }
    let Resolution::Ready(tools) = resolve(&[]) else { unreachable!("tlc_here resolved it") };
    let repo = tempfile::tempdir().expect("tempdir");
    let spec = "---- MODULE Steps ----\nEXTENDS Naturals\nVARIABLES x, y\nInit == x = 0 /\\ y = 0\n\
         Up ==\n  /\\ x < 3\n  /\\ x' = x + 1\n  /\\ y' = y\n\
         Never ==\n  /\\ x >= 9\n  /\\ x > 8\n  /\\ x' = 0\n  /\\ y' = y\n\
         Next == Up \\/ Never\nSpec == Init /\\ [][Next]_<<x, y>>\n\
         \\* proob:01K8V5NQ4A0F3R7Y2M9D6P1XTG\nInRange == x \\in 0..3\n====\n";
    write(repo.path(), "Steps.tla", spec);
    write(repo.path(), "Steps.cfg", "SPECIFICATION Spec\nINVARIANT InRange\nCHECK_DEADLOCK FALSE\n");
    let bound = TlaAdapter::at(".").discover(repo.path()).expect("discovery succeeds").remove(0);
    let score = |jobs: u32| {
        let bin = tempfile::tempdir().expect("tempdir");
        let (java, log) = (bin.path().join("java"), bin.path().join("log"));
        let real = tools.java.display();
        write(bin.path(), "java", &format!("#!/bin/sh\necho \"$*\" >> '{}'\nexec '{real}' \"$@\"\n", log.display()));
        std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let inherited = std::env::var_os("PATH").unwrap_or_default();
        let dirs = std::iter::once(bin.path().to_path_buf()).chain(std::env::split_paths(&inherited));
        let score = TlaAdapter::at(".")
            .with_tool_env(vec![("PATH".into(), std::env::join_paths(dirs).expect("PATH"))])
            .with_limits(Limits { max_mutants: 30, jobs: Some(jobs) })
            .score(repo.path(), &bound, &[])
            .expect("runs");
        let logged = std::fs::read_to_string(&log).expect("the logging java ran");
        let runs: Vec<String> = logged.lines().filter(|l| l.contains("tlc2.TLC")).map(str::to_string).collect();
        (score, runs)
    };
    let ((one, one_runs), (three, three_runs)) = (score(1), score(3));
    let Some(Tally { killed, survived, timeout, unviable, unsampled }) = one.outcome.tally() else {
        panic!("{:?}", one.outcome)
    };
    assert!(killed > 0 && survived > 0 && unviable > 0, "every fate but a timeout: {:?}", one.outcome);
    assert_eq!((timeout, unsampled), (0, 0));
    let ScoreOutcome::Scored { mutants } = &one.outcome else { unreachable!("it has counts") };
    for action in ["Up", "Never"] {
        assert!(mutants.iter().any(|m| m.symbol.as_deref() == Some(action)), "{action}: {mutants:?}");
    }
    assert_eq!((&one.outcome, &one.tool_versions), (&three.outcome, &three.tool_versions));
    let runs = (killed + survived + unviable) as usize + 1;
    assert_eq!((one_runs.len(), three_runs.len()), (runs, runs), "the baseline and each mutant, once");
    for run in one_runs.iter().chain(&three_runs) {
        assert!(run.contains(" -workers 1 -fp 0 -seed 0 "), "{run}");
    }
    let labs = |runs: &[String]| {
        let tmp = |r: &String| r.split(' ').find(|a| a.starts_with("-Djava.io.tmpdir=")).map(str::to_string);
        runs.iter().filter_map(tmp).collect::<std::collections::BTreeSet<_>>().len()
    };
    assert_eq!(labs(&one_runs), 1);
    assert!(labs(&three_runs) > 2, "mutants ran in labs of their own: {three_runs:?}");
}

// ---------------------------------------------------------------------------
// Recorded runs: `examples/queue-trace`, changed one thing at a time
// ---------------------------------------------------------------------------

const TRACE: &str = "Queue.trace.toml";
const KNOWN_BAD: &str = "Queue.known-bad.jsonl";
const MAPPING: &str = "QueueTrace.tla";

/// A copy of the example, its recordings in `journals/`.
struct Example(tempfile::TempDir);

impl Example {
    /// The example with the recordings of `recordings-<which>`.
    fn new(which: &str) -> Example {
        let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/queue-trace");
        let example = Example(tempfile::tempdir().expect("tempdir"));
        let copy = |from: &Path, to: &Path| {
            std::fs::create_dir_all(to).expect("dir");
            for entry in std::fs::read_dir(from).expect("example").map(|e| e.expect("entry").path()) {
                if entry.is_file() {
                    std::fs::copy(&entry, to.join(entry.file_name().expect("name"))).expect("copy");
                }
            }
        };
        copy(&from, example.root());
        copy(&from.join(format!("recordings-{which}")), &example.root().join("journals"));
        example
    }

    fn root(&self) -> &Path {
        self.0.path()
    }

    fn change(self, file: &str, from: &str, to: &str) -> Example {
        let text = std::fs::read_to_string(self.root().join(file)).expect("read");
        assert!(text.contains(from), "{file} has {from}");
        write(self.root(), file, &text.replace(from, to));
        self
    }

    /// One recording, `journals/run.jsonl`, in place of the example's.
    fn recording(self, lines: &[&str]) -> Example {
        std::fs::remove_dir_all(self.root().join("journals")).expect("remove");
        write(self.root(), "journals/run.jsonl", &format!("{}\n", lines.join("\n")));
        self
    }

    fn run_with(&self, journals: Option<&Path>, witness: WitnessPolicy) -> Result<Traced, String> {
        trace::run(&TlaAdapter::at("."), self.root(), Path::new(TRACE), journals, witness)
    }

    fn run(&self) -> Result<Traced, String> {
        self.run_with(Some(&self.root().join("journals")), WitnessPolicy::Full)
    }

    fn errored(&self) -> String {
        self.run().expect_err("errored")
    }

    /// The only recording's divergence.
    fn diverged(&self) -> Divergence {
        let traced = self.run().expect("an answer");
        assert_eq!(traced.journals.len(), 1);
        traced.journals[0].diverged.clone().expect("diverges")
    }
}

const ADD_A: &str = r#"{"seq":1,"kind":"add","job":"a"}"#;

#[test]
fn a_recording_that_follows_the_design_conforms_and_nothing_is_written_beside_it() {
    if !tlc_here() {
        return;
    }
    let example = Example::new("good");
    let before = listing(example.root());
    let traced = example.run().expect("an answer");
    assert_eq!(traced.known_bad, (PathBuf::from(KNOWN_BAD), 3), "the known-bad recording is rejected");
    let journals: Vec<_> = traced.journals.iter().map(|j| (j.path.to_str(), j.events, &j.diverged)).collect();
    assert_eq!(journals, [(Some("monday.jsonl"), 7, &None)]);
    let tools: Vec<&str> = traced.tool_versions.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(tools, ["java", "tlc"]);
    assert_eq!(listing(example.root()), before);
}

#[test]
fn a_recording_that_diverges_names_the_event_the_state_and_what_would_have_fitted_every_time() {
    if !tlc_here() {
        return;
    }
    let d = Example::new("bad").diverged();
    assert_eq!((d.event, d.line, d.order, d.kind.as_str()), (4, 4, 4, "claim"));
    let detail = d.detail.clone().expect("details");
    assert_eq!(detail.recorded, r#"{"seq": 4, "kind": "claim", "job": "b"}"#);
    assert_eq!(detail.state, ["done = {}", "held = \"a\"", "waiting = <<\"b\">>"]);
    let fit = |kind: &str, like| Fit { kind: kind.into(), like };
    assert_eq!(detail.fits, Some(vec![fit("add", 1), fit("finish", 5)]));
    assert_eq!(detail.untried, Vec::<String>::new());
    assert_eq!(Example::new("bad").diverged(), d, "two runs give one report");
}

#[test]
fn the_first_and_the_last_event_can_be_the_one_that_diverges() {
    if !tlc_here() {
        return;
    }
    let first = Example::new("good")
        .recording(&[r#"{"seq":1,"kind":"claim","job":"a"}"#, r#"{"seq":2,"kind":"add","job":"a"}"#]);
    let d = first.diverged();
    let detail = d.detail.expect("details");
    assert_eq!((d.event, detail.state.len(), detail.untried), (1, 3, vec!["finish".to_string()]));
    assert_eq!(detail.fits.expect("tried").iter().map(|f| f.kind.as_str()).collect::<Vec<_>>(), ["add"]);
    let last =
        Example::new("good").recording(&[ADD_A, r#"{"seq":2,"kind":"ping"}"#, r#"{"seq":3,"kind":"claim","job":"b"}"#]);
    assert_eq!(last.diverged().event, 3);
}

/// The run is errored, whatever the other recordings did.
#[test]
fn a_known_bad_recording_that_conforms_makes_the_run_errored() {
    if !tlc_here() {
        return;
    }
    let good = Example::new("good").change(KNOWN_BAD, r#""claim", "job": "b""#, r#""claim", "job": "a""#);
    assert!(
        good.errored().contains("the known-bad recording Queue.known-bad.jsonl was accepted"),
        "{}",
        good.errored()
    );
    // A mapping that checks nothing accepts the wrong job too.
    let vacuous = Example::new("good").change(MAPPING, "Claim /\\ held' = e.job", "Claim");
    assert!(vacuous.errored().contains("make the operators in QueueTrace.tla compare"), "{}", vacuous.errored());
}

#[test]
fn a_float_is_compared_as_its_source_text() {
    if !tlc_here() {
        return;
    }
    let run = |load: &str| {
        let ping = format!(r#"{{"seq":2,"kind":"ping","load":{load}}}"#);
        Example::new("good")
            .change(TRACE, "ignore = [\"ping\"]", "ping = \"PingEv\"")
            .change(MAPPING, "FinishEv(e)", "PingEv(e) == e.load = \"0.750\" /\\ UNCHANGED vars\n\nFinishEv(e)")
            .recording(&[ADD_A, &ping])
            .run()
            .expect("an answer")
            .journals[0]
            .diverged
            .is_none()
    };
    assert!(run("0.750"));
    assert!(!run("0.75"));
}

/// In some encodings TLC reads every letter outside ASCII as the same `?`.
#[test]
fn two_different_letters_outside_ascii_stay_different() {
    if !tlc_here() {
        return;
    }
    let run = |claimed: &str| {
        let claim = format!(r#"{{"seq":2,"kind":"claim","job":"{claimed}"}}"#);
        Example::new("good")
            .change(MAPPING, "e.job \\in Jobs /\\ ", "")
            .recording(&[r#"{"seq":1,"kind":"add","job":"é"}"#, &claim])
            .run()
            .expect("an answer")
            .journals[0]
            .diverged
            .is_none()
    };
    assert!(run("é") && run("\\u00e9"));
    assert!(!run("è"));
}

/// `finish` reads a field its events lack once TLC tries it early; the divergence still stands.
#[test]
fn a_divergence_stands_when_what_would_fit_cannot_be_evaluated() {
    if !tlc_here() {
        return;
    }
    let example =
        Example::new("bad").change(MAPPING, "Finish /\\ held = e.job", "Finish /\\ held = e.job /\\ e.absent");
    let d = example.diverged();
    let detail = d.detail.expect("details");
    assert_eq!((d.event, detail.fits, detail.state.len()), (4, None, 3));
}

#[test]
fn under_seed_only_the_state_and_the_event_stay_out() {
    if !tlc_here() {
        return;
    }
    let example = Example::new("bad");
    let traced = example.run_with(Some(&example.root().join("journals")), WitnessPolicy::SeedOnly).expect("an answer");
    let d = traced.journals[0].diverged.as_ref().expect("diverges");
    assert_eq!((d.event, &d.detail), (4, &None));
}

#[test]
fn tlcs_own_errors_are_errored_never_an_answer() {
    if !tlc_here() {
        return;
    }
    let unknown = Example::new("good").change(TRACE, "\"FinishEv\"", "\"Finnish\"");
    assert!(unknown.errored().contains("Unknown operator: `Finnish'"), "{}", unknown.errored());
    let open = Example::new("good").change("Queue.tla", "/\\ UNCHANGED done", "");
    assert!(open.errored().contains("unrecognised TLC output"), "{}", open.errored());
    let empty = Example::new("good").change("Queue.tla", "Init == ", "Init == FALSE /\\ ");
    assert!(empty.errored().contains("0 reachable states"), "{}", empty.errored());
}

/// All refused before TLC starts, each by name.
#[test]
fn a_trace_check_that_could_not_check_what_it_says_is_errored_by_name() {
    let says = |example: Example, want: &str| {
        let why = example.errored();
        assert!(why.contains(want), "wanted {want:?} in {why:?}");
    };
    let good = || Example::new("good");
    says(good().change(TRACE, "known_bad = \"Queue.known-bad.jsonl\"", ""), "missing field `known_bad`");
    says(good().change(TRACE, "Queue.known-bad", "gone"), "the known-bad recording gone.jsonl does not exist");
    says(good().change(TRACE, "Queue.known-bad", "../x"), "`known_bad` = \"../x.jsonl\"");
    let none = good().run_with(None, WitnessPolicy::Full).expect_err("errored");
    assert!(none.contains("no journal directory: pass --journals <dir> or set PROOB_JOURNALS"), "{none}");
    let example = good();
    for name in ["gone", TRACE] {
        let why = example.run_with(Some(&example.root().join(name)), WitnessPolicy::Full).expect_err("errored");
        assert!(why.contains(name) && why.contains("does not exist or is not a directory"), "{why}");
    }
    says(good().change(TRACE, "[\"*.jsonl\"]", "[\"../*.jsonl\"]"), "\"../*.jsonl\"");
    says(good().change(TRACE, "[\"*.jsonl\"]", "[\"/tmp/*.jsonl\"]"), "\"/tmp/*.jsonl\"");
    says(good().change(TRACE, "[\"*.jsonl\"]", "[\"*.jsonl\", \"q/*.jsonl\"]"), "\"q/*.jsonl\": matches no file");
    says(good().change(TRACE, "[\"*.jsonl\"]", "[]"), "`journals`: is empty");
    says(good().recording(&[]), "run.jsonl: has no events");
    says(good().recording(&[r#"{"seq":1,"kind":"ping"}"#]), "run.jsonl: has only events of kinds in `ignore`");
    let unmapped = "add = \"AddEv\"\nclaim = \"ClaimEv\"\nfinish = \"FinishEv\"\n";
    says(good().change(TRACE, unmapped, ""), "`events`: maps no event kind to an operator");
    says(good().recording(&[ADD_A, r#"{"seq":2,"kind":"drop"}"#]), "run.jsonl: line 2: event kind \"drop\"");
    says(good().recording(&[ADD_A, ADD_A]), "run.jsonl: line 2: `seq` is 1, not greater than the 1 on line 1");
    says(
        good().change("QueueTrace.cfg", "INIT Init", "INIT Init\nCONSTRAINT Small"),
        "QueueTrace.cfg: has a CONSTRAINT",
    );
    says(good().change("QueueTrace.cfg", "INIT Init", "SPECIFICATION Spec"), "names no single INIT");
    says(good().change(MAPPING, "EXTENDS Queue", "EXTENDS Sequences"), "QueueTrace.tla does not extend Queue.tla");
    says(good().change("Queue.tla", "vars ==", "all =="), "`ignore` needs Queue.tla to define `vars`");
    says(good().change(TRACE, "\"AddEv\"", "\"Add /\\\\ TRUE\""), "not the name of a TLA+ operator");
}

#[cfg(unix)]
#[test]
fn a_link_that_leaves_the_journal_directory_or_hides_one_is_refused_by_name() {
    use std::os::unix::fs::symlink;
    let example = Example::new("good");
    symlink(example.root().join(KNOWN_BAD), example.root().join("journals/out.jsonl")).expect("link");
    assert!(example.errored().contains("out.jsonl: is a symbolic link that leaves"), "{}", example.errored());
    let example = Example::new("good");
    symlink(example.root(), example.root().join("journals/more")).expect("link");
    assert!(example.errored().contains("more is a symbolic link to a directory"), "{}", example.errored());
}

// Nothing the design, cfg, mapping or recording writes may look like the check's own result.

/// The names proob generates can be neither replaced nor used, in any file it hands to TLC.
#[test]
fn a_name_proob_generates_is_refused_in_the_cfg_the_modules_and_the_events() {
    let free = |e: Example| e.change("Queue.tla", "Claim ==", "Free == held = Nobody\n\nClaim ==");
    let taken = [
        free(Example::new("bad")).change("QueueTrace.cfg", "INIT", "CONSTANT proob_Unfinished <- Free\nINIT"),
        Example::new("bad").change("Queue.tla", "Nobody ==", "proob_x == 1\nNobody =="),
        Example::new("bad").change(MAPPING, "held' = e.job", "held' = e.job /\\ proob_l' = 6"),
    ];
    for example in taken {
        assert!(example.errored().contains("`proob_`"), "{}", example.errored());
    }
    let mapped = Example::new("bad").change(TRACE, "\"ClaimEv\"", "\"proob_Takes\"");
    assert!(mapped.errored().contains("not the name of a TLA+ operator"), "{}", mapped.errored());
}

/// A module beside the spec with a standard module's name would replace the arithmetic proob counts with.
#[test]
fn a_standard_module_beside_the_spec_is_refused() {
    let example = Example::new("bad").change("Queue.tla", "EXTENDS Sequences", "EXTENDS Sequences, Naturals");
    write(example.root(), "Naturals.tla", "---- MODULE Naturals ----\na + b == a\n====\n");
    assert!(example.errored().contains("Naturals.tla has the name of a module"), "{}", example.errored());
}

#[test]
fn what_a_mapping_prints_moves_neither_the_event_nor_what_would_fit() {
    if !tlc_here() {
        return;
    }
    let want = Example::new("bad").diverged();
    for print in [
        r#"PrintT(<<"proob-prefix", 1>>)"#,
        r#"PrintT(<<"proob-fits", 0, 6>>)"#,
        r#"PrintT("x\nThe depth of the complete state graph search is 2.")"#,
        r#"PrintT("x\nError: Invariant proob-Unfinished is violated.")"#,
    ] {
        let example = Example::new("bad").change(MAPPING, "EXTENDS Queue", "EXTENDS Queue, TLC").change(
            MAPPING,
            "ClaimEv(e) == ",
            &format!("ClaimEv(e) == {print} /\\ "),
        );
        assert_eq!(example.diverged(), want, "{print}");
    }
}

/// The search ends early, so neither "follows" nor "diverges" would be true.
#[test]
fn a_mapping_that_stops_tlc_early_gets_no_answer() {
    if !tlc_here() {
        return;
    }
    let example = Example::new("good").change(MAPPING, "EXTENDS Queue", "EXTENDS Queue, TLC").change(
        MAPPING,
        "FinishEv(e) == ",
        "FinishEv(e) == TLCSet(\"exit\", TRUE) /\\ ",
    );
    assert!(example.run().is_err(), "{:?}", example.run());
}

/// A cfg can replace any operator by name, those proob's harness could use included.
#[test]
fn a_cfg_that_replaces_a_standard_operator_does_not_turn_the_result() {
    if !tlc_here() {
        return;
    }
    for (name, with) in [("Len", "Zero(s) == 0"), ("TLCGet", "Zero(s) == 99"), ("PrintT", "Zero(s) == TRUE")] {
        let example = Example::new("bad")
            .change(MAPPING, "EXTENDS Queue", "EXTENDS Queue, TLC")
            .change(MAPPING, "AddEv(e) ==", &format!("{with}\n\nAddEv(e) =="))
            .change("QueueTrace.cfg", "INIT", &format!("CONSTANT {name} <- Zero\nINIT"));
        match example.run() {
            Err(_) => {}
            Ok(t) => assert_eq!(t.journals[0].diverged.as_ref().map(|d| d.event), Some(4), "{name}"),
        }
    }
}

#[cfg(unix)]
#[test]
fn a_design_file_that_is_a_link_out_of_the_repository_is_refused_by_name() {
    let outside = tempfile::tempdir().expect("tempdir");
    for name in [TRACE, "QueueTrace.cfg", "Queue.tla", MAPPING, KNOWN_BAD] {
        let example = Example::new("good");
        let to = outside.path().join(name);
        std::fs::rename(example.root().join(name), &to).expect("move");
        std::os::unix::fs::symlink(&to, example.root().join(name)).expect("link");
        let why = example.errored();
        assert!(why.contains(name) && why.contains("symbolic link that leaves"), "{name}: {why}");
    }
}

/// One known-bad recording does not try every operator; the result says which it never reached.
#[test]
fn the_kinds_the_known_bad_recording_never_reached_are_named() {
    if !tlc_here() {
        return;
    }
    assert_eq!(Example::new("good").run().expect("an answer").unreached, ["finish"]);
}

/// A spec without `Naturals` may define `<` or `+` itself; that is its own, not the harness's.
#[test]
fn a_spec_that_defines_its_own_arithmetic_changes_no_result() {
    if !tlc_here() {
        return;
    }
    let want = Example::new("bad").diverged();
    for own in ["a < b == FALSE", "a + b == a", "a .. b == {}", "PrintT(a) == TRUE"] {
        let with = |which| Example::new(which).change("Queue.tla", "Nobody ==", &format!("{own}\n\nNobody =="));
        assert_eq!(with("bad").diverged(), want, "{own}");
        assert_eq!(with("good").run().expect("an answer").journals[0].diverged, None, "{own}");
    }
}

#[test]
fn a_cfg_that_replaces_a_symbol_is_refused() {
    for symbol in ["+", "-.", "<"] {
        let example = Example::new("bad").change("QueueTrace.cfg", "INIT", &format!("CONSTANT {symbol} <- Add\nINIT"));
        assert!(example.errored().contains("replaces an operator that is a symbol"), "{}", example.errored());
    }
    let hidden = Example::new("bad").change("QueueTrace.cfg", "INIT", "TYPE_CONSTRAINT Small\nINIT");
    assert!(hidden.errored().contains("has a TYPE_CONSTRAINT"), "{}", hidden.errored());
}

/// Nothing behind a link out of the repository is opened: what is in it does not show in the error.
#[cfg(unix)]
#[test]
fn a_design_file_outside_the_repository_is_refused_before_it_is_read() {
    use std::os::unix::fs::PermissionsExt;
    let outside = tempfile::tempdir().expect("tempdir");
    for name in [TRACE, "QueueTrace.cfg", "Queue.tla", MAPPING, KNOWN_BAD] {
        let example = Example::new("good");
        let to = outside.path().join(name);
        std::fs::write(&to, b"\xff\xfe").expect("write");
        std::fs::set_permissions(&to, std::fs::Permissions::from_mode(0o000)).expect("mode");
        std::fs::remove_file(example.root().join(name)).expect("remove");
        std::os::unix::fs::symlink(&to, example.root().join(name)).expect("link");
        let why = example.errored();
        assert!(why.contains(name) && why.contains("symbolic link that leaves"), "{name}: {why}");
    }
}

#[test]
fn a_quoted_word_in_a_cfg_is_a_value_not_syntax() {
    if !tlc_here() {
        return;
    }
    let example = Example::new("good")
        .change("QueueTrace.cfg", "\"c\"}", "\"NEXT\", \"<-\", \"CONSTRAINT\"}")
        .recording(&[r#"{"seq":1,"kind":"add","job":"NEXT"}"#, r#"{"seq":2,"kind":"add","job":"<-"}"#]);
    assert_eq!(example.run().expect("an answer").journals[0].diverged, None);
}

/// TLC prints the only variable of a state, proob's own here, without `/\`.
#[test]
fn a_design_without_variables_gets_an_answer() {
    if !tlc_here() {
        return;
    }
    let example = |job: &str| {
        let add = format!(r#"{{"seq":2,"kind":"add","job":"{job}"}}"#);
        let example = Example::new("good").recording(&[ADD_A, &add]);
        write(example.root(), "Queue.tla", "---- MODULE Queue ----\nCONSTANT Jobs\nInit == TRUE\n====\n");
        write(
            example.root(),
            MAPPING,
            "---- MODULE QueueTrace ----\nEXTENDS Queue\nAddEv(e) == e.job \\in Jobs\n====\n",
        );
        write(example.root(), KNOWN_BAD, "{\"seq\":1,\"kind\":\"add\",\"job\":\"z\"}\n");
        example.change(TRACE, "claim = \"ClaimEv\"\nfinish = \"FinishEv\"\nignore = [\"ping\"]\n", "")
    };
    assert_eq!(example("b").run().expect("an answer").journals[0].diverged, None);
    let d = example("z").diverged();
    assert_eq!((d.event, d.detail.expect("details").state), (2, Vec::<String>::new()));
}
