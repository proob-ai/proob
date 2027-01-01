//! `proob run`, and discovery through the CLI, on a committed copy of the
//! Rust fixture: status shows Bound and Unbound from real discovery, validate
//! rejects a versioned token, and `run check|score` print and record
//! `RunResultRecord`s as local, unverified results.
mod common;

use common::*;
use serde_json::Value;
use std::path::{Path, PathBuf};

const A: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XHA";
const B: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XHB";
const C: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XHC";
const D: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XHD";

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/rust-repo").canonicalize().expect("fixture")
}

fn copy_tree(from: &Path, to: &Path) {
    for entry in std::fs::read_dir(from).expect("read_dir").filter_map(Result::ok) {
        let name = entry.file_name();
        if name == "target" {
            continue;
        }
        let (src, dst) = (entry.path(), to.join(&name));
        if src.is_dir() {
            std::fs::create_dir_all(&dst).expect("mkdir");
            copy_tree(&src, &dst);
        } else {
            std::fs::copy(&src, &dst).expect("copy");
        }
    }
}

struct RustRepo {
    repo: TempRepo,
    fixture: Fixture,
}

impl RustRepo {
    /// The fixture, committed to main by a direct push, with a GitHub that
    /// knows no pull requests: every property is Proposed, and the binding
    /// axis comes from discovery alone.
    fn new() -> RustRepo {
        let repo = TempRepo::new();
        copy_tree(&fixture_dir(), repo.root());
        repo.commit("the rust fixture", NOW - 10 * DAY);
        let scenario = ScenarioBuilder::new().governance(true, true, true, true).build();
        RustRepo { repo, fixture: Fixture::new(&scenario, None) }
    }

    fn proob(&self) -> std::process::Command {
        let mut cmd = self.repo.proob();
        // Tool processes need the real PATH; the sandbox PATH holds only git.
        cmd.env("PATH", std::env::var_os("PATH").expect("PATH"));
        cmd.env("PROOB_FIXTURE_DIR", self.fixture.path());
        cmd.env("CARGO_TARGET_DIR", self.repo.build.path());
        cmd
    }
}

fn rows(report: &Value) -> std::collections::BTreeMap<String, Value> {
    report["properties"]
        .as_array()
        .expect("properties")
        .iter()
        .map(|r| (r["id"].as_str().expect("id").to_string(), r.clone()))
        .collect()
}

#[test]
fn status_shows_bound_and_unbound_from_real_discovery() {
    let r = RustRepo::new();
    let out = run(r.proob().args(["status", "--json"]));
    assert_eq!(out.code, 0, "{}", out.stderr);
    let rows = rows(&out.json());
    for id in [A, B, D] {
        let binding = &rows[id]["status"]["binding"];
        assert_eq!(binding["state"], "bound", "{id}: {binding}");
        assert_eq!(binding["binding_hash"].as_str().map(str::len), Some(64));
        assert_ne!(binding["primary"]["state"], "fresh", "no evidence run exists");
    }
    assert_eq!(rows[C]["status"]["binding"]["state"], "unbound");
    assert_eq!(rows[C]["status"]["binding"]["why"], "no_check");
    assert!(rows.values().all(|r| r["word"] == "Proposed"), "a direct push is never approved: {rows:?}");
    let hash = run(r.proob().args(["hash", A, "--json"])).json();
    assert_eq!(hash["binding_files"], serde_json::json!(["tests/common/mod.rs", "tests/props.rs"]));
    assert_eq!(hash["scope_files"], serde_json::json!(["src/ordering.rs"]));
}

/// A label alone checks nothing, and `validate` says so until the check ran as it is now.
#[test]
fn validate_counts_the_labelled_checks_without_a_recorded_run() {
    let r = RustRepo::new();
    let validate = || {
        let out = run(r.proob().arg("validate"));
        assert_eq!(out.code, 0, "a hint, not an error: {}{}", out.stdout, out.stderr);
        out.stdout
    };
    let json = || run(r.proob().args(["validate", "--json"])).stdout;
    let ok = |s: &str| s.lines().next().unwrap_or_default().to_string();
    let (first, before) = (validate(), json());
    assert_eq!(ok(&first), "proob validate: ok (4 property files; 3 checks without a current recorded run)");
    assert!(
        first.contains(
            "\nlabelled, but no recorded run here of the check as it is now: 3. A label alone checks nothing"
        ),
        "{first}"
    );
    assert!(first.ends_with(" run check --all --record\n"), "{first}");

    // B fails: a check that ran and found something has run.
    let out = run(r.proob().args(["run", "check", "--all", "--record"]));
    assert_eq!(out.code, 1, "{}{}", out.stdout, out.stderr);
    assert!(!validate().contains("no recorded run here"), "{}", validate());
    assert_eq!(ok(&validate()), "proob validate: ok (4 property files)");
    assert_eq!(json(), before, "--json does not change with the runs");

    // A pass, then a run that finds no cargo (the sandbox PATH holds only git), then a retry.
    let out = run(r.repo.proob().args(["run", "check", A, "--record"]));
    assert_eq!(out.code, 2, "{}{}", out.stdout, out.stderr);
    assert_eq!(ok(&validate()), "proob validate: ok (4 property files; 1 check without a current recorded run)");
    assert_eq!(run(r.proob().args(["run", "check", A, "--record"])).code, 0);
    assert_eq!(ok(&validate()), "proob validate: ok (4 property files)");

    let test = r.repo.read("tests/props.rs");
    r.repo.write("tests/props.rs", &format!("{test}\n// edited\n"));
    let after = validate();
    // A and B are in this file, D is in another.
    assert!(after.contains("as it is now: 2."), "a run of an older test does not count: {after}");
    // Read alone, as `validate | head -1` does, the first line says it too.
    assert_eq!(ok(&after), "proob validate: ok (4 property files; 2 checks without a current recorded run)");
}

#[test]
fn run_with_an_empty_scope_explains_how_to_make_new_files_visible() {
    let r = RustRepo::new();
    r.repo.write("src/untracked.rs", "pub fn new_code() {}\n");
    r.repo.write(&property_path(A), &property_toml(A, "New code stays valid", &["src/untracked.rs"], "test"));

    let out = run(r.proob().args(["run", "check", A]));
    assert_eq!(out.code, 2, "{}{}", out.stdout, out.stderr);
    assert!(out.stderr.contains("scope matches no tracked file"), "{}", out.stderr);
    assert!(out.stderr.contains("stage only those files with `git add -- <path>`"), "{}", out.stderr);
    assert!(out.stderr.contains("do not force-add an ignored file solely for proob"), "{}", out.stderr);
    assert!(out.stderr.contains("Otherwise correct `scope`"), "{}", out.stderr);
}

#[test]
fn validate_rejects_a_versioned_token_and_a_token_without_a_property() {
    let r = RustRepo::new();
    let out = run(r.proob().arg("validate"));
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    let (ok, named) = out.stdout.split_once('\n').expect("two parts");
    assert_eq!(ok, "proob validate: ok (4 property files; 3 checks without a current recorded run)");
    assert!(named.starts_with("without a check: 1. Write the label"), "{named}");
    assert!(named.contains(" run check <id> --record`:\n"), "{named}");
    assert!(named.contains(&format!(":\n  proob:{C}  Counting evens never exceeds the length\n")), "{named}");
    let json = run(r.proob().args(["validate", "--json"])).json();
    assert_eq!(json["without_check"].as_array().map(Vec::len), Some(1), "{json}");
    r.repo.write(
        "tests/props.rs",
        &r.repo.read("tests/props.rs").replace(&format!("// proob:{A}"), &format!("// proob:{A}:v2")),
    );
    let out = run(r.proob().arg("validate"));
    assert_eq!(out.code, 1, "{}", out.stdout);
    assert!(
        out.stdout.contains(&format!("tests/props.rs:12: binding token `proob:{A}:v2` is not `proob:<ULID>`")),
        "{}",
        out.stdout
    );
    r.repo.write(
        "tests/props.rs",
        &r.repo.read("tests/props.rs").replace(&format!("// proob:{A}:v2"), "// proob:01K8V5NQ4A0F3R7Y2M9D6P1XZZ"),
    );
    let out = run(r.proob().arg("validate"));
    assert_eq!(out.code, 1, "{}", out.stdout);
    assert!(
        out.stdout.contains("tests/props.rs:12: binding token `proob:01K8V5NQ4A0F3R7Y2M9D6P1XZZ` names no property"),
        "{}",
        out.stdout
    );
    // The amended tree still derives: status refuses nothing it can explain.
    let out = run(r.proob().args(["status", "--json"]));
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(rows(&out.json())[A]["status"]["binding"]["state"], "unbound");
}

/// The bug is the 1369th case of seed 7, so the seed alone would stop short of it at 256.
#[test]
fn the_printed_command_replays_a_failure_found_beyond_the_default_count() {
    let r = RustRepo::new();
    r.repo.write(
        "tests/props.rs",
        &format!(
            "use proptest::prelude::*;\n\nproptest! {{\n    #![proptest_config(ProptestConfig::with_cases(3000))]\n    // proob:{B}\n    #[test]\n    fn rare(x in 0..2000u32) {{ prop_assert!(x != 777); }}\n}}\n"
        ),
    );
    let at_root = || {
        let mut cmd = proob(r.repo.gh_config.path());
        cmd.current_dir(r.repo.root()).env("PATH", std::env::var_os("PATH").expect("PATH"));
        cmd.env("CARGO_TARGET_DIR", r.repo.build.path());
        cmd
    };
    let first = run(at_root().args(["run", "check", B, "--seed", "7"]));
    assert_eq!(first.code, 1, "{}{}", first.stdout, first.stderr);
    let replay = first.stdout.lines().find_map(|l| l.split_once("replay with ")).expect("a replay command").1;
    assert_eq!(replay, format!("proob run check {B} --seed 7 --budget 3000"));
    let again = run(at_root().args(replay.split_whitespace().skip(1)));
    assert_eq!((again.code, again.stdout), (1, first.stdout));
    let short = run(r.proob().args(["run", "check", B, "--seed", "7", "--budget", "256"]));
    assert_eq!(short.code, 0, "{}{}", short.stdout, short.stderr);
    assert!(short.stdout.contains("passed 256 inputs (set with --budget;"), "{}", short.stdout);
}

#[test]
fn run_check_and_score_print_and_record_local_unverified_results() {
    let r = RustRepo::new();
    let results = r.repo.root().join("proob/.cache/results/results.jsonl");
    let before = rows(&run(r.proob().args(["status", "--json"])).json());

    let out = run(r.proob().args(["run", "check", A, "--json", "--budget", "40", "--seed", "9", "--record"]));
    assert_eq!(out.code, 0, "{}", out.stderr);
    let record = out.json();
    assert_eq!(record["kind"], "check");
    assert_eq!(record["outcome"], serde_json::json!({ "result": "no_counterexample", "budget": 40 }));
    assert_eq!(record["replay"], serde_json::json!({ "seed": "9", "cases": 40 }));
    assert_eq!(record["binding_hash"].as_str().map(str::len), Some(64));
    assert_eq!(record["head_sha"].as_str().map(str::len), Some(40));
    assert!(record["tool_versions"]["cargo-nextest"].is_string(), "{record}");
    assert!(record.get("run_id").is_none(), "a run result is not evidence");
    let recorded = std::fs::read_to_string(&results).expect("results.jsonl");
    assert_eq!(recorded.trim(), out.stdout.trim());

    let out = run(r.proob().args(["run", "check", B, "--seed", "9"]));
    assert_eq!(out.code, 1, "a counterexample exits 1: {}", out.stderr);
    assert!(out.stdout.starts_with("proob run check: local run, unverified"), "{}", out.stdout);
    assert!(
        out.stdout.contains("counterexample: ")
            && out.stdout.contains("; replay with proob --repo ")
            && out.stdout.contains(&format!(" run check {B} --seed 9 --budget 256")),
        "{}",
        out.stdout
    );
    assert!(out.stdout.contains("tests/props.rs:18"), "{}", out.stdout);

    let out = run(r.proob().args(["run", "check", C]));
    assert_eq!(out.code, 2);
    assert!(out.stderr.contains(&format!("no check carries `proob:{C}`")), "{}", out.stderr);

    let out = run(r.proob().args(["run", "score", D, "--json", "--record"]));
    assert_eq!(out.code, 0, "{}", out.stderr);
    let record = out.json();
    assert_eq!(record["kind"], "score");
    assert_eq!(record["outcome"]["result"], "scored");
    assert_eq!(record["outcome"]["killed"], 0, "{record}");
    assert!(record["outcome"]["survived"].as_u64().unwrap_or(0) >= 3, "{record}");
    assert!(record["tool_versions"]["cargo-mutants"].is_string(), "{record}");
    let recorded = std::fs::read_to_string(&results).expect("results.jsonl");
    assert_eq!(recorded.lines().count(), 2);
    // Every mutant is printed, and the record stays what an older proob reads.
    let mut printed = record;
    let mutants = printed.as_object_mut().and_then(|o| o.remove("mutants")).expect("a score prints its mutants");
    let kept: Value = serde_json::from_str(recorded.lines().last().expect("a line")).expect("json");
    assert_eq!(kept, printed, "the record is the printed line without `mutants`");
    let mutants = mutants.as_array().expect("an array");
    let survived = mutants.iter().filter(|m| m["status"] == "survived").count();
    assert_eq!(Some(survived as u64), printed["outcome"]["survived"].as_u64());
    for m in mutants {
        assert_eq!((&m["file"], &m["symbol"]), (&"src/parity.rs".into(), &"count_evens".into()), "{m}");
        assert!(m["line"].is_u64() && m["column"].is_u64() && m["edit"].is_string() && m["name"].is_string(), "{m}");
    }

    // Local results never become evidence: status is byte-for-byte what it was.
    let after = rows(&run(r.proob().args(["status", "--json"])).json());
    assert_eq!(after, before);
    assert_ne!(after[A]["status"]["binding"]["primary"]["state"], "fresh");
}

/// The hint is the command that answers it: run as printed, it names every
/// survivor, and the next check has nothing left to hint at until the code changes.
#[test]
fn the_score_hint_goes_away_once_followed_and_returns_when_the_code_changes() {
    let r = RustRepo::new();
    let at_root = |args: &[&str]| {
        let mut cmd = proob(r.repo.gh_config.path());
        cmd.current_dir(r.repo.root()).env("PATH", std::env::var_os("PATH").expect("PATH"));
        run(cmd.env("CARGO_TARGET_DIR", r.repo.build.path()).args(args))
    };
    let hint = || {
        let out = at_root(&["run", "check", D]);
        assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
        out.stdout.lines().find_map(|l| l.strip_prefix("strength  ")).map(str::to_string)
    };
    let unscored = Some(format!("not scored yet: proob run score {D} --record"));
    assert_eq!(hint(), unscored);
    let json = at_root(&["run", "check", D, "--json"]);
    assert!(!format!("{}{}", json.stdout, json.stderr).contains("not scored"), "{}{}", json.stdout, json.stderr);
    assert!(json.json().get("mutants").is_none(), "a check has no mutants: {}", json.stdout);
    let failed = at_root(&["run", "check", B, "--seed", "9"]);
    assert!(failed.code == 1 && !failed.stdout.contains("\nstrength  "), "{}", failed.stdout);

    let command = hint().and_then(|h| h.split_once(": ").map(|(_, c)| c.to_string())).expect("a command");
    let score = at_root(&command.split_whitespace().skip(1).collect::<Vec<_>>());
    assert_eq!(score.code, 0, "{}{}", score.stdout, score.stderr);
    for line in [
        "\nwarning   test cannot fail: killed 0 of 5 viable mutants; make it look at the code\n",
        "\nsurvived  5: count_evens (5)\n",
        "\n  src/parity.rs:3 [count_evens] replace count_evens -> usize with 0\n",
    ] {
        assert!(score.stdout.contains(line), "{line}: {}", score.stdout);
    }
    assert_eq!(hint(), None, "the printed command cleared it");

    let results = r.repo.root().join("proob/.cache/results/results.jsonl");
    let recorded = std::fs::read_to_string(&results).expect("recorded");
    let mut errored: Value = serde_json::from_str(recorded.lines().last().expect("a line")).expect("json");
    errored["outcome"] = serde_json::json!({ "result": "errored", "reason": "no cargo-mutants" });
    std::fs::write(&results, format!("{recorded}{errored}\n")).expect("write");
    let retry = format!("score could not run: no cargo-mutants; retry: proob run score {D} --record");
    assert_eq!(hint(), Some(retry), "never `not scored yet`");

    std::fs::write(&results, format!("{recorded}not a record\n")).expect("write");
    assert_eq!(hint(), None, "a broken line hides no other");
    let code = r.repo.read("src/parity.rs");
    r.repo.write("src/parity.rs", &format!("{code}\n// edited\n"));
    assert_eq!(hint(), unscored, "the score was of the code before the edit");
}

// ---------------------------------------------------------------------------
// Proof-backed properties: the Verus fixture through the CLI
// ---------------------------------------------------------------------------

const VA: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XVA";
const VB: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XVB";

fn verus_fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/verus-crate").canonicalize().expect("fixture")
}

struct VerusRepo {
    repo: TempRepo,
    fixture: Fixture,
}

impl VerusRepo {
    /// The Verus fixture, committed to main by a direct push, with a GitHub
    /// that knows no pull requests.
    fn new() -> VerusRepo {
        let repo = TempRepo::new();
        copy_tree(&verus_fixture_dir(), repo.root());
        repo.commit("the verus fixture", NOW - 10 * DAY);
        let scenario = ScenarioBuilder::new().governance(true, true, true, true).build();
        VerusRepo { repo, fixture: Fixture::new(&scenario, None) }
    }

    fn proob(&self) -> std::process::Command {
        let mut cmd = self.repo.proob();
        // The toolchain is found through PATH, PROOB_VERUS_DIR, or the cache
        // under HOME; the sandbox PATH holds only git, so hand the real one over.
        cmd.env("PATH", std::env::var_os("PATH").expect("PATH"));
        cmd.env("PROOB_FIXTURE_DIR", self.fixture.path());
        // Share one build directory across copies, so each run
        // builds vstd under Verus at most once per machine.
        cmd.env("CARGO_TARGET_DIR", self.repo.build.path());
        cmd
    }
}

/// `None` when this machine has no `tool` (Verus or Kani) toolchain: the
/// run's record says so. `PROOB_REQUIRE_VERUS` (CI's verify job) or
/// `PROOB_REQUIRE_KANI` (its kani job) turns that skip into a failure, so the
/// one job meant to exercise a real proof route cannot pass vacuously.
fn verified_or_skipped(out: &Run, tool: &str) -> Option<Value> {
    let record = out.json();
    let reason = record["outcome"]["reason"].as_str().unwrap_or("");
    if record["outcome"]["result"] == "errored" && reason.contains(&format!("{tool} toolchain was not found")) {
        let require = format!("PROOB_REQUIRE_{}", tool.to_uppercase());
        assert!(std::env::var_os(&require).is_none(), "{require} is set but {reason}");
        eprintln!("skipped: {reason}");
        return None;
    }
    Some(record)
}

#[test]
fn status_and_hash_show_proof_bindings_from_verus_discovery() {
    let r = VerusRepo::new();
    let out = run(r.proob().args(["status", "--json"]));
    assert_eq!(out.code, 0, "{}", out.stderr);
    let rows = rows(&out.json());
    for id in [VA, VB] {
        assert_eq!(rows[id]["kind"], "proof", "{id}");
        let binding = &rows[id]["status"]["binding"];
        assert_eq!(binding["state"], "bound", "{id}: {binding}");
        assert_eq!(binding["binding_hash"].as_str().map(str::len), Some(64));
        assert_ne!(binding["primary"]["state"], "fresh", "no evidence run exists");
    }
    assert_eq!(
        rows[VA]["status"]["binding"]["binding_hash"], rows[VB]["status"]["binding"]["binding_hash"],
        "one verified crate, one binding set"
    );
    let hash = run(r.proob().args(["hash", VA, "--json"])).json();
    assert_eq!(
        hash["binding_files"],
        serde_json::json!(["Cargo.toml", "clamp/Cargo.toml", "clamp/src/lib.rs", "rust-toolchain.toml"])
    );
    assert_eq!(hash["scope_files"], serde_json::json!(["clamp/src/lib.rs"]));
    let out = run(r.proob().arg("validate"));
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
}

#[test]
fn validate_wants_kind_proof_on_a_proof_binding_and_rejects_a_token_outside_verus() {
    let r = VerusRepo::new();
    r.repo.write(&property_path(VA), &r.repo.read(&property_path(VA)).replace("kind = \"proof\"", "kind = \"test\""));
    let out = run(r.proob().arg("validate"));
    assert_eq!(out.code, 1, "{}", out.stdout);
    assert!(
        out.stdout.contains(&format!("{}: bound to a verus! item at clamp/src/lib.rs:10", property_path(VA))),
        "{}",
        out.stdout
    );
    assert!(out.stdout.contains("add `kind = \"proof\"`"), "{}", out.stdout);
    // And `run check` refuses the mismatch before running anything.
    let out = run(r.proob().args(["run", "check", VA]));
    assert_eq!(out.code, 2);
    assert!(out.stderr.contains("kind = test but the bound check at clamp/src/lib.rs:10 is a proof"), "{}", out.stderr);

    let r = VerusRepo::new();
    r.repo.write(
        "clamp/src/lib.rs",
        &format!(
            "{}\n// proob:{VB}\npub fn plain() {{}}\n",
            r.repo.read("clamp/src/lib.rs").replace(&format!("// proob:{VB}\n"), "")
        ),
    );
    let out = run(r.proob().arg("validate"));
    assert_eq!(out.code, 1, "{}", out.stdout);
    assert!(out.stdout.contains("outside every `verus!` block"), "{}", out.stdout);
}

#[test]
fn a_crate_without_verify_true_renders_not_checked_no_adapter() {
    let r = VerusRepo::new();
    r.repo.write("clamp/Cargo.toml", &r.repo.read("clamp/Cargo.toml").replace("verify = true", "verify = false"));
    let out = run(r.proob().args(["status", "--json"]));
    assert_eq!(out.code, 0, "{}", out.stderr);
    let rows = rows(&out.json());
    for id in [VA, VB] {
        assert_eq!(rows[id]["status"]["binding"]["state"], "unbound", "{id}");
        assert_eq!(rows[id]["status"]["binding"]["why"], "no_adapter", "{id}");
    }
    let out = run(r.proob().args(["run", "check", VA]));
    assert_eq!(out.code, 2);
    assert!(out.stderr.contains("Not checked (no adapter)") && out.stderr.contains("verify = true"), "{}", out.stderr);
}

/// Two verifier runs on a warm build directory, a few seconds each; the
/// first on a machine builds vstd under Verus (around a minute).
#[test]
fn run_check_on_a_proof_records_verified_then_a_bug_fails_it() {
    let r = VerusRepo::new();
    let out = run(r.proob().args(["run", "check", VA, "--json", "--record"]));
    let Some(record) = verified_or_skipped(&out, "Verus") else { return };
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(record["kind"], "proof");
    assert_eq!(record["outcome"], serde_json::json!({ "result": "verified", "rlimit": 10 }), "{record}");
    assert!(record.get("replay").is_none(), "a proof has no seed");
    assert!(record["tool_versions"]["verus"].is_string() && record["tool_versions"]["z3"].is_string(), "{record}");
    assert!(record.get("run_id").is_none(), "a run result is not evidence");
    let recorded =
        std::fs::read_to_string(r.repo.root().join("proob/.cache/results/results.jsonl")).expect("results.jsonl");
    assert_eq!(recorded.trim(), out.stdout.trim());

    r.repo.write(
        "clamp/src/lib.rs",
        &r.repo.read("clamp/src/lib.rs").replace("    if x < lo {\n        lo\n", "    if x < lo {\n        hi\n"),
    );
    let out = run(r.proob().args(["run", "check", VA]));
    assert_eq!(out.code, 1, "a failed proof exits 1: {}", out.stderr);
    assert!(out.stdout.starts_with("proob run proof: local run, unverified"), "{}", out.stdout);
    assert!(
        out.stdout.contains("proof failed: ") && out.stdout.contains("postcondition not satisfied"),
        "{}",
        out.stdout
    );
    assert!(out.stdout.contains("clamp/src/lib.rs:"), "{}", out.stdout);
}

/// Mutation-under-proof on the weak item: a baseline and three mutants (two
/// comparison flips and the branch swap), none of which `ensures true` kills.
#[test]
fn run_score_on_the_weak_spec_records_zero_kills() {
    let r = VerusRepo::new();
    let out = run(r.proob().args(["run", "score", VB, "--json"]));
    let Some(record) = verified_or_skipped(&out, "Verus") else { return };
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(record["kind"], "score");
    assert_eq!(
        record["outcome"],
        serde_json::json!({ "result": "scored", "killed": 0, "survived": 3, "timeout": 0, "unviable": 0 }),
        "{record}"
    );
    assert_eq!(record["tool_versions"]["mutants-under-proof"], "mutants-under-proof-v2", "{record}");
}

/// The proof route to Holds with nothing fabricated: the verifier's own proof
/// and mutation-under-proof records on the Verus fixture, repackaged as one
/// evidence run on main the way the evidence job does it, under a team
/// approval. The same records with the proof turned to `proof_failed` render
/// Broken. One verifier run and one score run (five mutants under proof).
#[test]
fn real_verus_records_under_a_team_approval_hold_and_a_failed_proof_is_broken() {
    let repo = TempRepo::new();
    copy_tree(&verus_fixture_dir(), repo.root());
    repo.write(".github/workflows/proob-gate.yml", GATE_YML);
    repo.write(".github/workflows/proob-evidence.yml", EVIDENCE_YML);
    let c1 = repo.commit("the verus fixture (PR #7)", NOW - 10 * DAY);
    let blobs: Vec<(String, String)> =
        repo.git(&["ls-files"]).lines().map(|path| (path.to_string(), repo.blob(&c1, path))).collect();
    let workflow_blob = repo.blob(&c1, ".github/workflows/proob-evidence.yml");
    // Alice's PR #7 introduces everything; Bob, another writer, approves it.
    let governed = || {
        let files: Vec<&str> = blobs.iter().map(|(path, _)| path.as_str()).collect();
        let mut scenario = ScenarioBuilder::new();
        scenario
            .merged_pr(7, ALICE, &c1, &files)
            .review(7, 501, BOB, "APPROVED", &c1)
            .governance(true, true, true, true);
        for (path, blob) in &blobs {
            scenario.blob(&c1, path, Some(blob));
        }
        scenario
    };
    let r = VerusRepo { repo, fixture: Fixture::new(&governed().build(), None) };

    let out = run(r.proob().args(["run", "check", VA, "--json"]));
    let Some(proof) = verified_or_skipped(&out, "Verus") else { return };
    assert_eq!(proof["outcome"]["result"], "verified", "{proof}");
    let out = run(r.proob().args(["run", "score", VA, "--json"]));
    assert_eq!(out.code, 0, "{}", out.stderr);
    let mut score = out.json();
    // `--record` leaves the mutants out, so the evidence job never sees them.
    assert!(score.as_object_mut().expect("an object").remove("mutants").is_some_and(|m| m.is_array()));
    assert_eq!(score["outcome"]["result"], "scored", "{score}");
    assert!(score["outcome"]["killed"].as_u64().unwrap_or(0) >= 1, "the default kill floor is one: {score}");

    // What the evidence job adds to a run result: the run, its head, the
    // workflow blob, and when.
    let evidence = |result: &Value| {
        let mut record = result.clone();
        record["run_id"] = 101.into();
        record["head_sha"] = c1.as_str().into();
        record["workflow_blob"] = workflow_blob.as_str().into();
        record["at"] = (NOW - DAY).into();
        record
    };
    let word = |proof: &Value| {
        let mut scenario = governed();
        scenario.evidence_run(101, &c1, "schedule", "2026-10-27T00:00:00Z", vec![evidence(proof), evidence(&score)]);
        r.fixture.write_scenario(&scenario.build());
        let out = run(r.proob().args(["status", "--json"]));
        assert_eq!(out.code, 0, "{}", out.stderr);
        rows(&out.json())[VA]["word"].clone()
    };
    assert_eq!(word(&proof), "Holds");
    let mut failed = proof.clone();
    failed["outcome"] = serde_json::json!({ "result": "proof_failed", "diagnostics": "postcondition not satisfied" });
    assert_eq!(word(&failed), "Broken");
}

// ---------------------------------------------------------------------------
// Kani harnesses as proofs: the Kani fixture through the CLI
// ---------------------------------------------------------------------------

const KB: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XKB";
/// `clamp_is_identity_planted_failure`: Kani finds a counterexample.
const KF: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XKF";

fn kani_fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/kani-crate").canonicalize().expect("fixture")
}

/// The Kani fixture with a `kani` adapter beside its `rust` one, uncommitted.
fn kani_tree() -> TempRepo {
    let repo = TempRepo::new();
    copy_tree(&kani_fixture_dir(), repo.root());
    let kani = "[[adapters]]\nroot = \".\"\nlanguage = \"kani\"\nrunner = \"kani\"\nmutation_tool = \"cargo-mutants\"\n\n[policy]";
    repo.write("proob/config.toml", &repo.read("proob/config.toml").replace("[policy]", kani));
    repo
}

/// The Kani fixture with its `kani` adapter, committed; discovery needs no
/// Kani toolchain.
fn kani_repo() -> TempRepo {
    let repo = kani_tree();
    repo.commit("the kani fixture", NOW - 10 * DAY);
    repo
}

#[test]
fn validate_and_run_name_kani_for_a_proof_bound_to_a_kani_harness() {
    let repo = kani_repo();
    let out = run(repo.proob().arg("validate"));
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);

    repo.write(&property_path(KB), &repo.read(&property_path(KB)).replace("kind = \"proof\"", "kind = \"test\""));
    let out = run(repo.proob().arg("validate"));
    assert_eq!(out.code, 1, "{}", out.stdout);
    assert!(
        out.stdout.contains(&format!("{}: bound to a Kani harness at src/lib.rs:19", property_path(KB))),
        "{}",
        out.stdout
    );
    let out = run(repo.proob().args(["run", "check", KB]));
    assert_eq!(out.code, 2);
    assert!(
        out.stderr.contains("kind = test but the bound check at src/lib.rs:19 is a proof, a Kani harness"),
        "{}",
        out.stderr
    );
}

#[test]
fn run_on_an_unbound_proof_in_a_kani_repository_says_how_to_bind_a_harness() {
    let repo = kani_repo();
    repo.write("src/lib.rs", &repo.read("src/lib.rs").replace(&format!("// proob:{KB}\n"), ""));
    let out = run(repo.proob().args(["run", "check", KB]));
    assert_eq!(out.code, 2);
    assert!(out.stderr.contains(&format!("no check carries `proob:{KB}`")), "{}", out.stderr);
    assert!(
        out.stderr.contains(&format!("bind a Kani harness by writing `// proob:{KB}`"))
            && out.stderr.contains("#[kani::proof]"),
        "{}",
        out.stderr
    );
}

/// The Kani twin of the real-Verus test: Kani's own `verified` check and
/// mutation score for a harness, and its `proof_failed` check for the planted
/// failure, all from real runs on a copy of the Kani fixture, repackaged as one
/// evidence run on main under a team approval. The harness Holds; the planted
/// failure is Broken. Two Kani checks and one score.
#[test]
fn real_kani_records_under_a_team_approval_hold_and_a_counterexample_is_broken() {
    let repo = kani_tree();
    repo.write(".github/workflows/proob-gate.yml", GATE_YML);
    repo.write(".github/workflows/proob-evidence.yml", EVIDENCE_YML);
    let c1 = repo.commit("the kani fixture (PR #7)", NOW - 10 * DAY);
    let blobs: Vec<(String, String)> =
        repo.git(&["ls-files"]).lines().map(|path| (path.to_string(), repo.blob(&c1, path))).collect();
    let workflow_blob = repo.blob(&c1, ".github/workflows/proob-evidence.yml");
    // Alice's PR #7 introduces everything; Bob, another writer, approves it.
    let files: Vec<&str> = blobs.iter().map(|(path, _)| path.as_str()).collect();
    let mut scenario = ScenarioBuilder::new();
    scenario.merged_pr(7, ALICE, &c1, &files).review(7, 501, BOB, "APPROVED", &c1).governance(true, true, true, true);
    for (path, blob) in &blobs {
        scenario.blob(&c1, path, Some(blob));
    }
    let fixture = Fixture::new(&scenario.build(), None);
    let proob = || {
        let mut cmd = repo.proob();
        // cargo-kani comes from the real PATH, its bundle from HOME or KANI_HOME.
        cmd.env("PATH", std::env::var_os("PATH").expect("PATH"));
        cmd.env("PROOB_FIXTURE_DIR", fixture.path());
        cmd.env("CARGO_TARGET_DIR", repo.build.path());
        cmd
    };

    let out = run(proob().args(["run", "check", KB, "--json"]));
    let Some(proof) = verified_or_skipped(&out, "Kani") else { return };
    assert_eq!(proof["outcome"]["result"], "verified", "{proof}");
    let out = run(proob().args(["run", "score", KB, "--json"]));
    assert_eq!(out.code, 0, "{}", out.stderr);
    let mut score = out.json();
    // `--record` leaves the mutants out, so the evidence job never sees them.
    assert!(score.as_object_mut().expect("an object").remove("mutants").is_some_and(|m| m.is_array()));
    assert_eq!(score["outcome"]["result"], "scored", "{score}");
    assert!(score["outcome"]["killed"].as_u64().unwrap_or(0) >= 1, "the default kill floor is one: {score}");
    let out = run(proob().args(["run", "check", KF, "--json"]));
    assert_eq!(out.code, 1, "a failed proof exits 1: {}", out.stderr);
    let failed = out.json();
    assert_eq!(failed["outcome"]["result"], "proof_failed", "{failed}");

    // What the evidence job adds to a run result: the run, its head, the
    // workflow blob, and when.
    let evidence = |result: &Value| {
        let mut record = result.clone();
        record["run_id"] = 101.into();
        record["head_sha"] = c1.as_str().into();
        record["workflow_blob"] = workflow_blob.as_str().into();
        record["at"] = (NOW - DAY).into();
        record
    };
    scenario.evidence_run(
        101,
        &c1,
        "schedule",
        "2026-10-27T00:00:00Z",
        vec![evidence(&proof), evidence(&score), evidence(&failed)],
    );
    fixture.write_scenario(&scenario.build());
    let out = run(proob().args(["status", "--json"]));
    assert_eq!(out.code, 0, "{}", out.stderr);
    let rows = rows(&out.json());
    assert_eq!(rows[KB]["word"], "Holds", "{}", rows[KB]);
    assert_eq!(rows[KF]["word"], "Broken", "{}", rows[KF]);
}

// ---------------------------------------------------------------------------
// TLA+ models: the TLA+ fixture through the CLI
// ---------------------------------------------------------------------------

/// `MutualExclusion`: holds.
const TA: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XTA";

/// The Mutex spec with a `tla` adapter and its three properties as models
/// over a stand-in source file, committed; discovery needs no TLC.
fn tla_repo() -> TempRepo {
    let repo = TempRepo::new();
    copy_tree(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/tla-spec"), repo.root());
    repo.write("src/lock.rs", "pub fn acquire() {}\n");
    repo.write(
        "proob/config.toml",
        "schema_version = 1\nallow_self_signed = true\n\n[[adapters]]\nroot = \".\"\nlanguage = \"tla\"\nrunner = \"tlc\"\nmutation_tool = \"spec-mutants\"\n\n[policy]\nholds = \"pass\"\nchecked = \"pass\"\nproposed = \"pass\"\nwaived = \"pass\"\nnot_checked_within_grace = \"pass\"\nnot_checked_after_grace = \"warn\"\nre_approve = \"warn\"\nbroken_affected = \"block\"\nbroken_unaffected = \"pass\"\n",
    );
    let models = [
        (TA, "One process holds the lock"),
        ("01K8V5NQ4A0F3R7Y2M9D6P1XTB", "The counter stays below two"),
        ("01K8V5NQ4A0F3R7Y2M9D6P1XTC", "Someone enters"),
    ];
    for (id, title) in models {
        repo.write(
            &property_path(id),
            &format!(
                "id = \"{id}\"\ntitle = \"{title}\"\nstatement = \"{title}.\"\nscope = [\"src/lock.rs\"]\nseverity = \"medium\"\nrationale = \"The lock's design.\"\nkind = \"model\"\n"
            ),
        );
    }
    repo.commit("the tla fixture", NOW - 10 * DAY);
    repo
}

#[test]
fn validate_and_run_want_kind_model_on_a_tla_binding() {
    let repo = tla_repo();
    let out = run(repo.proob().arg("validate"));
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);

    repo.write(&property_path(TA), &repo.read(&property_path(TA)).replace("kind = \"model\"", "kind = \"test\""));
    let out = run(repo.proob().arg("validate"));
    assert_eq!(out.code, 1, "{}", out.stdout);
    assert!(
        out.stdout.contains(&format!("{}: bound to a TLA+ definition at Mutex.tla:30", property_path(TA)))
            && out.stdout.contains("set `kind = \"model\"`"),
        "{}",
        out.stdout
    );
    let out = run(repo.proob().args(["run", "check", TA]));
    assert_eq!(out.code, 2);
    assert!(out.stderr.contains("kind = test but the bound check at Mutex.tla:30 is a model"), "{}", out.stderr);
}

/// With TLC here (`PROOB_TLA2TOOLS`), the holding invariant runs to `no_violation`.
#[test]
fn run_check_on_a_holding_model_records_no_violation() {
    let Some(jar) = std::env::var_os("PROOB_TLA2TOOLS") else {
        eprintln!("skipped: PROOB_TLA2TOOLS is not set");
        return;
    };
    let repo = tla_repo();
    let mut cmd = repo.proob();
    cmd.env("PATH", std::env::var_os("PATH").expect("PATH")).env("PROOB_TLA2TOOLS", jar);
    let out = run(cmd.args(["run", "check", TA, "--json"]));
    assert_eq!(out.code, 0, "{}", out.stderr);
    let record = out.json();
    assert_eq!(record["kind"], "model", "{record}");
    assert_eq!(record["outcome"]["result"], "no_violation", "{record}");
}

/// A repository without `proob/` that holds `examples/queue-trace`, and the example itself.
fn trace_example() -> (TempRepo, PathBuf) {
    let example = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/queue-trace");
    let repo = TempRepo::new();
    copy_tree(&example, repo.root());
    (repo, example)
}

/// The example people run, through the CLI: exit 0, 1 and 2, as text and as JSON.
#[test]
fn real_tlc_run_check_reads_recorded_runs_against_the_example_spec() {
    let Some(jar) = std::env::var_os("PROOB_TLA2TOOLS") else {
        eprintln!("skipped: PROOB_TLA2TOOLS is not set");
        return;
    };
    let (repo, example) = trace_example();
    let check = |args: &[&str], which: &str| {
        let mut cmd = repo.proob();
        cmd.args(["run", "check", "Queue.trace.toml"]).args(args);
        cmd.env("PATH", std::env::var_os("PATH").expect("PATH")).env("PROOB_TLA2TOOLS", &jar);
        run(cmd.env("PROOB_JOURNALS", example.join(which)))
    };
    let good = check(&[], "recordings-good");
    assert_eq!(good.code, 0, "{}", good.stderr);
    assert!(good.stdout.contains("\nfollows    monday.jsonl: the design allows all 7 events"), "{}", good.stdout);
    let bad = check(&[], "recordings-bad");
    assert_eq!(bad.code, 1, "{}", bad.stderr);
    // The README shows this report; only the tools line differs by machine.
    let report = bad.stdout.split("tools ").next().expect("report");
    let readme = std::fs::read_to_string(example.join("README.md")).expect("README");
    assert!(readme.contains(report), "{report}");
    let json = check(&["--json"], "recordings-bad").json();
    assert_eq!(json["known_bad"]["rejected_at"], 3, "{json}");
    assert_eq!(json["journals"][0]["result"], "diverged", "{json}");
    assert_eq!(json["journals"][0]["divergence"]["event"], 4, "{json}");
}

#[test]
fn run_check_on_a_trace_file_errors_by_name_and_takes_no_other_flag() {
    let (repo, _) = trace_example();
    let refused = |args: &[&str], want: &str| {
        let out = run(repo.proob().arg("run").args(args));
        assert_eq!(out.code, 2, "{args:?}: {}", out.stdout);
        assert!(out.stderr.contains(want), "{args:?}: {}", out.stderr);
    };
    refused(&["check", "Queue.trace.toml"], "errored: no journal directory: pass --journals <dir>");
    refused(
        &["check", "Queue.trace.toml", "--journals", "/no/such"],
        "errored: the journal directory /no/such does not",
    );
    refused(&["check", "gone.trace.toml", "--journals", "."], "errored: gone.trace.toml: cannot be read");
    refused(&["check", "../Queue.trace.toml", "--journals", "."], "../Queue.trace.toml: not a root-relative path");
    refused(&["score", "Queue.trace.toml"], "takes only `run check` and --journals");
    refused(&["check", "Queue.trace.toml", "--seed", "1"], "takes only `run check` and --journals");
    refused(&["check", TA, "--journals", "."], "--journals goes with a `.trace.toml` file");
}

// ---------------------------------------------------------------------------
// Two copies of one repository, and a build directory the user shares
// ---------------------------------------------------------------------------

const TWIN: &str = "pub fn double(x: i64) -> i64 {\n    x * 2\n}\npub fn far(x: i64) -> i64 {\n    x * 3 + 1\n}\npub fn away(x: i64) -> i64 {\n    x * 5 + 7\n}\n";
const TWIN_TEST: &str = "#[test]\nfn doubles() {\n    assert_eq!(twin::double(3), 6);\n}\n";
const TWIN_HARNESS: &str = "#[cfg(kani)]\nmod proofs {\n    // proob:ID\n    #[kani::proof]\n    fn doubles() {\n        let x: i64 = kani::any();\n        kani::assume(-9 < x && x < 9);\n        assert!(super::double(x) == x + x);\n    }\n}\n";

/// A crate with no dependencies whose one property holds of `lib`'s `x * 2`.
fn twin(lib: &str, kani: bool) -> TempRepo {
    let repo = TempRepo::new();
    let fixture = |rel: &str| std::fs::read_to_string(fixture_dir().join(rel)).expect("fixture");
    let (config, property) = (fixture("proob/config.toml"), fixture(&format!("proob/properties/{A}.toml")));
    let property = property.replace("src/ordering.rs", "src/lib.rs");
    repo.write(
        "Cargo.toml",
        "[package]\nname = \"twin\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[workspace]\n[lints.rust]\nunexpected_cfgs = \"allow\"\n",
    );
    repo.write("Cargo.lock", "version = 4\n\n[[package]]\nname = \"twin\"\nversion = \"0.1.0\"\n");
    if kani {
        repo.write("src/lib.rs", &format!("{lib}{}", TWIN_HARNESS.replace("ID", A)));
        let config = config.replace("\"rust\"", "\"kani\"").replace("\"nextest\"", "\"kani\"");
        repo.write("proob/config.toml", &config);
        repo.write(&format!("proob/properties/{A}.toml"), &property.replace("\"test\"", "\"proof\""));
    } else {
        repo.write("src/lib.rs", lib);
        repo.write("tests/props.rs", &format!("// proob:{A}\n{TWIN_TEST}"));
        repo.write("proob/config.toml", &config);
        repo.write(&format!("proob/properties/{A}.toml"), &property);
    }
    repo.commit("twin", NOW - DAY);
    repo
}

/// proob in `repo` with cargo itself first on `PATH` and no target directory
/// inherited from the `cargo test` running this.
fn proob_in(repo: &TempRepo) -> std::process::Command {
    let cargo = PathBuf::from(std::env::var_os("CARGO").expect("CARGO"));
    let path = std::env::var_os("PATH").expect("PATH");
    let dirs = std::iter::once(cargo.parent().expect("a dir").to_path_buf()).chain(std::env::split_paths(&path));
    let mut cmd = repo.proob();
    cmd.env("PATH", std::env::join_paths(dirs).expect("PATH")).env_remove("CARGO_TARGET_DIR");
    cmd
}

/// Both trees are older than the first build, so to cargo the second is fresh.
#[test]
fn a_build_directory_the_user_shares_never_lends_one_copys_verdict_to_another() {
    for shared_by in ["CARGO_TARGET_DIR", "target-dir", "build-dir"] {
        let (good, bad) = (twin(TWIN, false), twin(&TWIN.replace("x * 2", "x * 2 + 1"), false));
        let shared = good.build.path();
        let cargo_home = tempfile::tempdir().expect("tempdir");
        let config = format!("[build]\n{shared_by} = {:?}\n", shared.display().to_string());
        let check = |repo: &TempRepo| {
            let mut cmd = proob_in(repo);
            if shared_by == "CARGO_TARGET_DIR" {
                cmd.env(shared_by, shared);
            } else {
                std::fs::write(cargo_home.path().join("config.toml"), &config).expect("write");
                cmd.env("CARGO_HOME", cargo_home.path());
            }
            run(cmd.args(["run", "check", A]))
        };
        let (first, second, again) = (check(&good), check(&bad), check(&good));
        assert_eq!(first.code, 0, "{shared_by}: {}{}", first.stdout, first.stderr);
        assert_eq!(second.code, 1, "{shared_by}: the broken copy is judged on its own code: {}", second.stdout);
        assert_eq!(again.code, 0, "{shared_by}: {}{}", again.stdout, again.stderr);
    }
}

/// Only `double`'s five mutants are within the bound test's reach; jobs that
/// build in one directory run each other's binaries and count more.
#[test]
fn a_shared_build_directory_never_counts_a_kill_the_bound_test_cannot_make() {
    let repo = twin(TWIN, false);
    let out = run(proob_in(&repo).env("CARGO_TARGET_DIR", repo.build.path()).args(["run", "score", A, "--json"]));
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(out.json()["outcome"]["killed"], 5, "{}", out.stdout);
}

#[test]
fn a_shared_build_directory_never_lends_one_copys_proof_to_another() {
    let (good, bad) = (twin(TWIN, true), twin(&TWIN.replace("x * 2", "x * 2 + 1"), true));
    let check = |repo: &TempRepo| {
        run(proob_in(repo).env("CARGO_TARGET_DIR", good.build.path()).args(["run", "check", A, "--json"]))
    };
    if verified_or_skipped(&check(&good), "Kani").is_none() {
        return;
    }
    let second = check(&bad);
    assert_eq!(second.json()["outcome"]["result"], "proof_failed", "{}{}", second.stdout, second.stderr);
}

// ---------------------------------------------------------------------------
// run check --all
// ---------------------------------------------------------------------------

#[test]
fn run_all_goes_on_after_a_failure_and_names_what_has_no_check() {
    let r = RustRepo::new();

    // B fails, C has no check, and D after both still runs.
    let out = run(r.proob().args(["run", "check", "--all"]));
    assert_eq!(out.code, 1, "{}{}", out.stdout, out.stderr);
    let entries: Vec<&str> = out.stdout.lines().filter(|l| !l.starts_with(' ')).collect();
    assert_eq!(
        entries,
        [
            format!("passed     Sorting preserves length ({A})"),
            format!("FAILED     Clamping stays within its bounds ({B})"),
            format!("no check   Counting evens never exceeds the length ({C})"),
            format!("passed     Evens are counted ({D})"),
            "proob run check --all: 2 passed, 1 failed, 1 without a check (local run, unverified)".to_string(),
            format!(
                "hint: 2 passing checks are not scored yet; to see whether one can fail: proob --repo {} run score <id> --record",
                r.repo.root().display()
            ),
        ]
    );
    assert!(out.stdout.contains("           counterexample: "), "{}", out.stdout);
    assert!(out.stdout.contains(&format!(" run check {B} --seed ")), "{}", out.stdout);

    // The command names the repository as it was given, as one word of the shell.
    let elsewhere = tempfile::tempdir().expect("tempdir");
    std::os::unix::fs::symlink(r.repo.root(), elsewhere.path().join("it's here")).expect("symlink");
    let mut cmd = proob(r.repo.gh_config.path());
    cmd.env("PATH", std::env::var_os("PATH").expect("PATH")).env("CARGO_TARGET_DIR", r.repo.build.path());
    let out = run(cmd.current_dir(elsewhere.path()).args(["run", "check", "--all", "--repo", "it's here"]));
    let command = format!(r"; replay with proob --repo 'it'\''s here' run check {B} --seed ");
    assert!(out.stdout.contains(&command), "{}{}", out.stdout, out.stderr);
}

#[test]
fn run_all_passes_only_when_every_property_has_a_check_that_passed() {
    let r = RustRepo::new();
    let all = |args: &[&str]| run(r.proob().args(["run", "check", "--all"]).args(args));
    r.repo.write(
        "src/bounds.rs",
        "pub fn clamp_to(x: i64, lo: i64, hi: i64) -> i64 {\n    if x < lo { lo } else { x.min(hi) }\n}\n",
    );
    let out = all(&["--json"]);
    assert_eq!(out.code, 2, "{}{}", out.stdout, out.stderr);
    let report = out.json();
    assert_eq!(report["exit"], 2);
    let results: Vec<&Value> = report["rules"].as_array().expect("rules").iter().map(|r| &r["result"]).collect();
    assert_eq!(results, ["passed", "passed", "no_check", "passed"]);
    assert_eq!(report["rules"][1]["record"]["outcome"]["result"], "no_counterexample", "{report}");
    assert!(report["rules"][2].get("record").is_none());

    std::fs::remove_file(r.repo.root().join(format!("proob/properties/{C}.toml"))).expect("remove");
    let out = all(&["--kind", "test"]);
    assert_eq!(out.code, 0, "{}{}", out.stdout, out.stderr);
    assert!(
        out.stdout.contains("\nproob run check --all: 3 passed (local run, unverified)\nhint: 3 passing checks are"),
        "{}",
        out.stdout
    );

    // A test that is left out tried nothing, and a file nobody filled in is an error of that
    // property, not a property without a test.
    let vacuous = r.repo.read("tests/vacuous.rs");
    r.repo.write("tests/vacuous.rs", &vacuous.replace("#[test]\n", "#[test]\n#[ignore]\n"));
    let made = run(r.proob().args(["new", "--json"])).json();
    let out = all(&[]);
    assert_eq!(out.code, 2, "{}{}", out.stdout, out.stderr);
    let unfilled = format!("errored    (no title) ({})", made["id"].as_str().expect("id"));
    assert!(
        out.stdout.contains(&unfilled) && out.stdout.contains("2 passed, 1 not tested, 1 errored"),
        "{}",
        out.stdout
    );
    let left_out = format!("not tested Evens are counted ({D})\n           not tested: the test is marked #[ignore]");
    assert!(out.stdout.contains(&left_out), "{}", out.stdout);
}

#[test]
fn run_all_never_passes_when_nothing_ran() {
    let r = RustRepo::new();
    let refused = |args: &[&str], why: &str| {
        let out = run(r.proob().arg("run").args(args));
        assert_eq!((out.code, out.stdout.as_str()), (2, ""), "{args:?}: {}", out.stderr);
        assert!(out.stderr.contains(why), "{args:?}: {}", out.stderr);
    };
    refused(&["check"], "--all");
    refused(&["check", "--all", A], "cannot be used with");
    refused(&["check", "--all", "--seed", "7"], "cannot be used with");
    refused(&["score", "--all"], "takes one property's id");
    refused(&["check", "--all", "--kind", "proof"], "no check ran: no property of that kind");

    // One label proob cannot read hides which checks exist.
    let props = r.repo.read("tests/props.rs");
    r.repo.write("tests/props.rs", &props.replace(&format!("// proob:{A}"), &format!("// proob:{A}:v2")));
    refused(&["check", "--all"], "no check ran: tests/props.rs:12: binding token");

    // Without an adapter no property can have a check.
    let config = r.repo.read("proob/config.toml");
    let policy = &config[config.find("[policy]").expect("a policy")..];
    let before = config.split("[[adapters]]").next().expect("text");
    r.repo.write("proob/config.toml", &format!("{}\n{policy}", before.split("[policy]").next().expect("text")));
    let out = run(r.proob().args(["run", "check", "--all"]));
    assert_eq!(out.code, 2, "{}{}", out.stdout, out.stderr);
    assert!(out.stdout.contains("4 without a check"), "{}", out.stdout);
    assert!(out.stdout.contains("lists no adapters; `proob doctor` says what to add"), "{}", out.stdout);

    std::fs::remove_dir_all(r.repo.root().join("proob/properties")).expect("remove");
    refused(&["check", "--all"], "no check ran: there is no property");
}

#[test]
fn run_check_reports_rust_proptest_rejects_as_errored_exit_2() {
    let r = RustRepo::new();
    r.repo.write(
        "tests/props.rs",
        &format!(
            "use proptest::prelude::*;\n\nproptest! {{\n    // proob:{A}\n    #[test]\n    fn all_rejected(x in 0..100u32) {{ prop_assume!(false); prop_assert!(x < 100); }}\n\n    // proob:{B}\n    #[test]\n    fn assume_then_fail(x in 0..100u32) {{ prop_assume!(x > 0); prop_assert!(x < 10); }}\n}}\n"
        ),
    );

    let rejected = run(r.proob().args(["run", "check", A, "--json", "--budget", "32", "--seed", "7"]));
    assert_eq!(rejected.code, 2, "proptest abort must exit 2: {}{}", rejected.stdout, rejected.stderr);
    let record = rejected.json();
    assert_eq!(record["outcome"]["result"], "errored", "{record}");
    assert!(record["outcome"]["reason"].as_str().unwrap_or("").contains("Too many global rejects"), "{record}");

    let failing = run(r.proob().args(["run", "check", B, "--json", "--budget", "32", "--seed", "7"]));
    assert_eq!(failing.code, 1, "genuine property failure must exit 1: {}{}", failing.stdout, failing.stderr);
    let record = failing.json();
    assert_eq!(record["outcome"]["result"], "counterexample", "{record}");
    assert!(record["outcome"]["witness"].as_str().unwrap_or("").contains("x = 10"), "{record}");
}

#[test]
fn run_check_reports_python_hypothesis_exhaustion_as_errored_exit_2() {
    let py_fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/py-repo").canonicalize().expect("fixture");
    let repo = TempRepo::new();
    copy_tree(&py_fixture, repo.root());
    repo.write(
        "tests/test_props.py",
        "from hypothesis import HealthCheck, assume, given, settings, strategies as st\n\n\
         # proob:01K8V5NQ4A0F3R7Y2M9D6P1XPA\n\
         @given(st.integers())\n\
         def test_health_check_rejects(x):\n    assume(False)\n\n\
         # proob:01K8V5NQ4A0F3R7Y2M9D6P1XPB\n\
         @settings(suppress_health_check=[HealthCheck.filter_too_much])\n\
         @given(st.integers())\n\
         def test_unsatisfiable_rejects(x):\n    assume(False)\n\n\
         # proob:01K8V5NQ4A0F3R7Y2M9D6P1XPD\n\
         @given(st.integers(0, 100))\n\
         def test_assume_then_fail(x):\n    assume(x > 0)\n    assert x < 10\n",
    );
    std::fs::remove_file(repo.root().join("tests/test_vacuous.py")).expect("token D moved");
    repo.commit("hypothesis assume regression tests", NOW - 10 * DAY);

    let run_py = |args: &[&str]| {
        let mut cmd = repo.proob();
        cmd.env("PATH", std::env::var_os("PATH").expect("PATH"));
        run(cmd.args(args))
    };

    for (id, expected) in
        [("01K8V5NQ4A0F3R7Y2M9D6P1XPA", "FailedHealthCheck"), ("01K8V5NQ4A0F3R7Y2M9D6P1XPB", "Unsatisfiable")]
    {
        let out = run_py(&["run", "check", id, "--json", "--budget", "32", "--seed", "7"]);
        assert_eq!(out.code, 2, "{id} must exit 2: {}{}", out.stdout, out.stderr);
        let record = out.json();
        assert_eq!(record["outcome"]["result"], "errored", "{record}");
        assert!(record["outcome"]["reason"].as_str().unwrap_or("").contains(expected), "{record}");
    }

    let out = run_py(&["run", "check", "01K8V5NQ4A0F3R7Y2M9D6P1XPD", "--json", "--budget", "64", "--seed", "7"]);
    assert_eq!(out.code, 1, "genuine property failure must exit 1: {}{}", out.stdout, out.stderr);
    let record = out.json();
    assert_eq!(record["outcome"]["result"], "counterexample", "{record}");
    assert!(record["outcome"]["witness"].as_str().unwrap_or("").contains("x=10"), "{record}");
}
