//! `proob action`: the execute and judge jobs of both modes, driven by a
//! fixture Actions environment (event payload, run id, commit, summary and
//! output files) over the same fixture repositories the CLI tests use.
//!
//! The judge never runs repository code: every judge here runs with a PATH
//! that holds only `git`, including the one over the real Rust fixture whose
//! bindings come from the adapter's source scan.
mod common;

use common::scenarios::*;
use common::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use tempfile::TempDir;

const REPOSITORY: &str = "acme/widgets";
const RUN_ID: u64 = 4242;
const CONFIG: &str = "proob/config.toml";
const GATE_WORKFLOW: &str = ".github/workflows/proob-gate.yml";
const EVIDENCE_WORKFLOW: &str = ".github/workflows/proob-evidence.yml";

// ---------------------------------------------------------------------------
// A fixture Actions environment
// ---------------------------------------------------------------------------

struct Actions {
    dir: TempDir,
    vars: Vec<(&'static str, String)>,
}

impl Actions {
    fn new(event: &str, payload: Value, sha: &str, git_ref: &str, run_id: u64, workflow: &str) -> Actions {
        let dir = tempfile::tempdir().expect("tempdir");
        let event_path = dir.path().join("event.json");
        std::fs::write(&event_path, payload.to_string()).expect("event payload");
        let s = |p: &Path| p.display().to_string();
        let vars = vec![
            ("GITHUB_ACTIONS", "true".to_string()),
            ("GITHUB_EVENT_NAME", event.to_string()),
            ("GITHUB_EVENT_PATH", s(&event_path)),
            ("GITHUB_REPOSITORY", REPOSITORY.to_string()),
            ("GITHUB_SHA", sha.to_string()),
            ("GITHUB_REF", git_ref.to_string()),
            ("GITHUB_RUN_ID", run_id.to_string()),
            ("GITHUB_RUN_ATTEMPT", "1".to_string()),
            ("GITHUB_WORKFLOW_REF", format!("{REPOSITORY}/{workflow}@{git_ref}")),
            ("GITHUB_STEP_SUMMARY", s(&dir.path().join("summary.md"))),
            ("GITHUB_OUTPUT", s(&dir.path().join("output.txt"))),
            ("RUNNER_TEMP", s(dir.path())),
        ];
        Actions { dir, vars }
    }

    /// A `pull_request` event: PR `number` from `pr` into `main`, the checkout at `head_sha`.
    fn pull_request(number: u64, base_sha: &str, head_sha: &str, run_id: u64) -> Actions {
        Actions::merged_pull_request(number, base_sha, head_sha, head_sha, run_id)
    }

    /// As GitHub runs it: the checkout at `sha`, the merge commit of `head_sha`.
    fn merged_pull_request(number: u64, base_sha: &str, head_sha: &str, sha: &str, run_id: u64) -> Actions {
        let payload = json!({
            "action": "synchronize", "number": number,
            "pull_request": { "number": number, "base": { "ref": "main", "sha": base_sha }, "head": { "ref": "pr", "sha": head_sha } },
            "repository": { "full_name": REPOSITORY, "default_branch": "main" }
        });
        let mut a =
            Actions::new("pull_request", payload, sha, &format!("refs/pull/{number}/merge"), run_id, GATE_WORKFLOW);
        a.vars.push(("GITHUB_BASE_REF", "main".to_string()));
        a.vars.push(("GITHUB_HEAD_REF", "pr".to_string()));
        a
    }

    fn default_branch_event(event: &str, sha: &str, run_id: u64) -> Actions {
        let payload = json!({ "ref": "refs/heads/main", "after": sha, "repository": { "full_name": REPOSITORY, "default_branch": "main" } });
        Actions::new(event, payload, sha, "refs/heads/main", run_id, EVIDENCE_WORKFLOW)
    }

    fn push(sha: &str, run_id: u64) -> Actions {
        Actions::default_branch_event("push", sha, run_id)
    }

    fn schedule(sha: &str, run_id: u64) -> Actions {
        Actions::default_branch_event("schedule", sha, run_id)
    }

    fn var(mut self, name: &'static str, value: &str) -> Actions {
        self.vars.retain(|(k, _)| *k != name);
        self.vars.push((name, value.to_string()));
        self
    }

    fn without(mut self, name: &str) -> Actions {
        self.vars.retain(|(k, _)| *k != name);
        self
    }

    fn apply<'a>(&self, cmd: &'a mut Command) -> &'a mut Command {
        for (k, v) in &self.vars {
            cmd.env(k, v);
        }
        cmd
    }

    fn summary(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("summary.md")).unwrap_or_default()
    }

    /// `name=value` lines of GITHUB_OUTPUT (every value written here is one line).
    fn outputs(&self) -> BTreeMap<String, String> {
        std::fs::read_to_string(self.dir.path().join("output.txt"))
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.split_once('=').map(|(k, v)| (k.to_string(), v.to_string())))
            .collect()
    }
}

fn action(cmd: &mut Command, mode: &str, job: &str) -> Run {
    run(cmd.args(["action", "--mode", mode, "--job", job]))
}

fn rows_by_id(report: &Value) -> BTreeMap<String, Value> {
    report["properties"]
        .as_array()
        .expect("properties")
        .iter()
        .map(|r| (r["id"].as_str().expect("id").to_string(), r.clone()))
        .collect()
}

// ---------------------------------------------------------------------------
// The raw results artifact, as the execute job leaves it
// ---------------------------------------------------------------------------

fn manifest(run_id: u64, head_sha: &str, mode: &str, event: &str, attempted: &[(&str, &str, &str)]) -> Value {
    let attempted: Vec<Value> =
        attempted.iter().map(|(id, what, outcome)| json!({ "id": id, "what": what, "outcome": outcome })).collect();
    json!({
        "schema_version": 1, "mode": mode, "event": event, "repository": REPOSITORY,
        "run_id": run_id, "run_attempt": 1, "head_sha": head_sha, "created_at": NOW,
        "attempted": attempted, "skipped": [], "notes": []
    })
}

fn write_artifact(repo: &TempRepo, manifest: &Value, lines: &str) {
    repo.write("proob/.cache/results/manifest.json", &manifest.to_string());
    repo.write("proob/.cache/results/results.jsonl", lines);
}

fn results_dir(repo: &TempRepo) -> PathBuf {
    repo.root().join("proob/.cache/results")
}

/// `with_pr` plus this PR's result for A, under a manifest naming `run_id` at `head`.
fn pr_with_result(outcome: Value, run_id: u64, head_override: Option<&str>) -> (Checked, Actions) {
    let k = with_pr();
    let line = k.results(outcome.clone());
    let head = head_override.map_or(k.c4.clone(), str::to_string);
    write_artifact(
        &k.c.repo,
        &manifest(
            run_id,
            &head,
            "check",
            "pull_request",
            &[(PROP_A, "check", outcome["result"].as_str().expect("result"))],
        ),
        &line,
    );
    let actions = Actions::pull_request(8, &k.c.c2, &k.c4, RUN_ID);
    (k, actions)
}

/// `with_pr` with both affected checks passing.
fn pr_that_passes() -> (Checked, Actions) {
    pr_with_result(json!({ "result": "no_counterexample", "budget": 256 }), RUN_ID, None)
}

// ---------------------------------------------------------------------------
// check / judge
// ---------------------------------------------------------------------------

#[test]
fn check_judge_blocks_an_affected_counterexample_with_summary_annotations_and_outputs() {
    let (k, actions) = pr_with_result(json!({ "result": "counterexample", "witness": "f(0)" }), RUN_ID, None);
    let out = action(actions.apply(&mut k.c.proob()), "check", "judge");
    assert_eq!(out.code, 1, "stdout: {}\nstderr: {}", out.stdout, out.stderr);
    let row = format!("| A holds `{PROP_A}` | Broken **blocks** | _counterexample on this PR_ | counterexample |");
    assert!(out.stdout.contains(&row), "{}", out.stdout);
    assert!(out.stdout.contains("::notice title=proob::proob gate: block (4 affected of 8)"), "{}", out.stdout);
    assert!(
        out.stdout.contains(&format!(
            "::error file={},title=proob gate::A holds: Broken (counterexample on this PR); this PR: counterexample",
            property_path(PROP_A)
        )),
        "{}",
        out.stdout
    );
    let summary = actions.summary();
    assert!(summary.starts_with("## proob gate: block (4 affected of 8)"), "{summary}");
    assert!(summary.contains(&row), "{summary}");
    let outputs = actions.outputs();
    assert_eq!(outputs["verdict"], "block");
    assert_eq!(outputs["blocked"], "true");
    assert_eq!(outputs["mode"], "check");
    assert_eq!(outputs["affected"], "4");
    assert_eq!(outputs["broken"], "2");
    assert!(outputs["headline"].starts_with("proob gate: block"), "{outputs:?}");

    // JSON mode: the same report; the head relaxed the gate, the approved base config still blocks.
    let json = action(actions.apply(k.c.proob().arg("--json")), "check", "judge");
    assert_eq!(json.code, 1, "{}", json.stderr);
    let report = json.json();
    assert_eq!(report["config"]["in_force"], "approved");
    let rows = rows_by_id(&report);
    assert_eq!(rows[PROP_A]["verdict"]["why"]["source"], "this_pr");
    assert_eq!(rows[PROP_A]["outcome"], "block");
    assert!(!json.stdout.contains("::error"), "no annotations in JSON mode");
}

#[test]
fn check_judge_blocks_a_runner_error_on_an_affected_property() {
    let (k, actions) = pr_with_result(json!({ "result": "errored", "reason": "nextest did not run" }), RUN_ID, None);
    let out = action(actions.apply(k.c.proob().arg("--json")), "check", "judge");
    assert_eq!(out.code, 1, "{}", out.stderr);
    let rows = rows_by_id(&out.json());
    assert_eq!(rows[PROP_A]["verdict"]["why"]["kind"], "runner_errored");
    assert_eq!(rows[PROP_A]["reason"], "runner error on this PR");
    assert_eq!(rows[PROP_A]["this_pr"], "runner error");
    assert_eq!(actions.outputs()["verdict"], "block");
}

#[test]
fn check_judge_says_what_a_check_really_ran() {
    let judged = |outcome: Value| {
        let (k, actions) = pr_with_result(outcome, RUN_ID, None);
        let out = action(actions.apply(k.c.proob().arg("--json")), "check", "judge");
        (out.code, rows_by_id(&out.json())[PROP_A].clone(), actions.outputs())
    };
    let reason = "not tested: the test skipped itself; bound test `x` was skipped";
    let (code, row, outputs) = judged(json!({ "result": "errored", "reason": reason }));
    assert_eq!((code, &row["outcome"]), (1, &json!("block")), "it blocks as a runner error does");
    assert_eq!(row["this_pr"], "not tested: the test skipped itself");
    assert_eq!((&row["word"], &row["reason"]), (&json!("Not checked"), &json!("not tested on this PR")));
    assert_eq!(outputs["broken"], "1", "the other property only: {outputs:?}");
    let (_, fixed, _) = judged(json!({ "result": "no_counterexample", "budget": 0 }));
    assert_eq!(fixed["this_pr"], "passed, fixed examples only");
    let (_, unknown, _) = judged(json!({ "result": "no_counterexample" }));
    assert_eq!(unknown["this_pr"], "passed, input count unknown", "a record of v0.2.5");
}

/// The judge with a token and a GitHub that refuses connections.
fn github_down<'a>(cmd: &'a mut Command, actions: &Actions) -> &'a mut Command {
    actions
        .apply(cmd)
        .env_remove("PROOB_FIXTURE_DIR")
        .env("GITHUB_TOKEN", "ghp_simulatedsimulatedsimulatedsimula")
        .env("GITHUB_API_URL", "http://127.0.0.1:1")
}

#[test]
fn check_judge_blocks_affected_properties_while_github_is_unreachable() {
    let (k, actions) = pr_with_result(json!({ "result": "counterexample", "witness": "f(0)" }), RUN_ID, None);
    let out = action(github_down(&mut k.c.proob(), &actions), "check", "judge");
    assert_eq!(out.code, 1, "stdout: {}\nstderr: {}", out.stdout, out.stderr);
    assert!(out.stdout.contains("[unverified: GitHub unreachable"), "{}", out.stdout);
    let error =
        format!("::error file={},title=proob gate::A holds: Not checked (GitHub unreachable", property_path(PROP_A));
    assert!(out.stdout.contains(&error), "{}", out.stdout);
    let outputs = actions.outputs();
    assert_eq!(outputs["verdict"], "block");
    assert_eq!(outputs["blocked"], "true");
    assert_eq!(outputs["broken"], "0", "unverified is not Broken");
}

#[test]
fn evidence_judge_exits_zero_while_github_is_unreachable() {
    let c = composite();
    let actions = Actions::push(&c.c2, RUN_ID);
    let exec = action(actions.apply(&mut c.proob()), "evidence", "execute");
    assert_eq!(exec.code, 0, "{}", exec.stderr);
    let out = action(github_down(&mut c.proob(), &actions), "evidence", "judge");
    assert_eq!(out.code, 0, "stdout: {}\nstderr: {}", out.stdout, out.stderr);
    assert!(out.stdout.contains("[unverified: GitHub unreachable"), "{}", out.stdout);
}

#[test]
fn check_judge_passes_an_unaffected_default_branch_failure_and_counts_it_in_the_headline() {
    let (mut k, _) = pr_that_passes();
    // A newer push run on main found a counterexample for B, whose scope this PR does not touch.
    let b = hashes_of(&k.c.repo, &k.c.fixture, PROP_B);
    let blob = k.c.repo.blob("main", EVIDENCE_WORKFLOW);
    let c2 = k.c.c2.clone();
    let meta = RunMeta { run_id: 102, head_sha: &c2, workflow_blob: &blob, at: NOW - DAY / 2 };
    let records = vec![record(PROP_B, "check", &b, json!({ "result": "counterexample", "witness": "g(7)" }), &meta)];
    k.c.scenario.evidence_run(102, &c2, "push", "2026-10-27T12:00:00Z", records);
    k.c.fixture.write_scenario(&k.c.scenario.build());
    let actions = Actions::pull_request(8, &k.c.c2, &k.c4, RUN_ID);
    let out = action(actions.apply(k.c.proob().arg("--json")), "check", "judge");
    assert_eq!(out.code, 0, "{}", out.stderr);
    let report = out.json();
    let rows = rows_by_id(&report);
    assert_eq!(rows[PROP_B]["verdict"]["word"], "broken");
    assert_eq!(rows[PROP_B]["verdict"]["why"]["source"], "default_branch");
    assert_eq!(rows[PROP_B]["affected"], false);
    assert_eq!(rows[PROP_B]["outcome"], "pass");
    assert_eq!(rows[PROP_F]["verdict"]["why"]["kind"], "scope_empty");
    assert_eq!(report["counts"]["broken"], 2);
    assert!(report["headline"].as_str().expect("headline").contains("2 broken"), "{}", report["headline"]);
    assert_eq!(actions.outputs()["verdict"], "warn", "re-approve and stale evidence warn; nothing blocks");
}

#[test]
fn check_judge_passes_drift_re_approve_and_unbound_after_grace_alone() {
    let (k, actions) = pr_that_passes();
    let out = action(actions.apply(k.c.proob().arg("--json")), "check", "judge");
    assert_eq!(out.code, 0, "{}", out.stderr);
    let rows = rows_by_id(&out.json());
    assert_eq!(rows[PROP_E]["verdict"]["word"], "re_approve");
    assert_eq!(rows[PROP_E]["outcome"], "warn");
    assert_eq!(rows[PROP_C]["verdict"]["reason"], "no_check");
    assert_eq!(rows[PROP_C]["grace"], "after");
    assert_eq!(rows[PROP_A]["status"]["decl"]["drift"]["commits"], 1, "drift is counted, never gated");
    assert_eq!(rows[PROP_A]["verdict"]["reason"], "evidence_stale");
    let outputs = actions.outputs();
    assert_eq!(outputs["verdict"], "warn");
    assert_eq!(outputs["blocked"], "false");
}

#[test]
fn check_judge_is_silent_about_an_unbound_property_within_its_grace_window() {
    // main: PR #7 (approved by bob two days ago) introduced proob and P, which binds no check.
    let repo = TempRepo::new();
    repo.write("src/lib.rs", "pub fn f() {}\n");
    repo.write("proob/config.toml", CONFIG_TOML);
    repo.write(GATE_WORKFLOW, GATE_YML);
    repo.write(EVIDENCE_WORKFLOW, EVIDENCE_YML);
    repo.write(&property_path(PROP_A), &property_toml(PROP_A, "P has no check yet", &["src/lib.rs"], "test"));
    let c1 = repo.commit("introduce proob (PR #7)", NOW - 2 * DAY);
    repo.branch("pr");
    repo.write("src/lib.rs", "pub fn f() -> u8 { 1 }\n");
    let c2 = repo.commit("touch lib", NOW - DAY);
    let governed = ["proob/config.toml", GATE_WORKFLOW, EVIDENCE_WORKFLOW, &property_path(PROP_A)];
    let mut scenario = ScenarioBuilder::new();
    scenario
        .merged_pr(7, ALICE, &c1, &governed)
        .review(7, 501, BOB, "APPROVED", &c1)
        .governance(true, true, true, true);
    for path in governed {
        scenario.blob(&c1, path, Some(&repo.blob(&c1, path)));
    }
    scenario.open_pr(8, ALICE, &c2).pr_commit(8, ALICE, &c2, &["src/lib.rs"], &[&c1]);
    // An adapter that found no binding: the property is unbound, not adapterless.
    let fixture = Fixture::new(&scenario.build(), Some(&serde_json::Map::new()));
    let actions = Actions::pull_request(8, &c1, &c2, RUN_ID);
    write_artifact(&repo, &manifest(RUN_ID, &c2, "check", "pull_request", &[]), "");
    let out =
        action(actions.apply(repo.proob().env("PROOB_FIXTURE_DIR", fixture.path()).arg("--json")), "check", "judge");
    assert_eq!(out.code, 0, "{}", out.stderr);
    let rows = rows_by_id(&out.json());
    assert_eq!(rows[PROP_A]["affected"], true);
    assert_eq!(rows[PROP_A]["verdict"]["reason"], "no_check");
    assert_eq!(rows[PROP_A]["grace"], "within");
    assert_eq!(rows[PROP_A]["outcome"], "pass");
    assert_eq!(actions.outputs()["verdict"], "pass");
}

#[test]
fn check_judge_applies_defaults_and_says_re_approve_when_the_base_config_is_unapproved() {
    let (mut k, actions) = pr_with_result(json!({ "result": "counterexample", "witness": "f(0)" }), RUN_ID, None);
    // bob's review was on a config blob that later changed: the base config is not approved.
    k.c.scenario.blob(&k.c.c1.clone(), "proob/config.toml", Some(&"9".repeat(40)));
    k.c.fixture.write_scenario(&k.c.scenario.build());
    let out = action(actions.apply(k.c.proob().arg("--json")), "check", "judge");
    assert_eq!(out.code, 1, "the defaults still block an affected counterexample: {}", out.stderr);
    let report = out.json();
    assert_eq!(report["config"]["in_force"], "defaults");
    assert_eq!(report["config"]["why"], "unapproved");
    assert!(
        report["headline"].as_str().expect("headline").contains("Re-approve (config amended)"),
        "{}",
        report["headline"]
    );
    assert!(actions.summary().contains("Re-approve (config amended)"));
}

#[test]
fn check_judge_renders_the_bootstrap_summary_and_exits_zero() {
    let repo = TempRepo::new();
    repo.write("src/lib.rs", "pub fn f() {}\n");
    let base = repo.commit("bare", NOW - 3 * DAY);
    repo.branch("pr");
    repo.write("proob/config.toml", CONFIG_TOML);
    repo.write(&property_path(PROP_A), &property_toml(PROP_A, "A is proposed", &["src/lib.rs"], "test"));
    let head = repo.commit("introduce proob", NOW - DAY);
    let actions = Actions::pull_request(8, &base, &head, RUN_ID);
    // The execute job of a bootstrap PR runs nothing and says why.
    let exec = action(actions.apply(&mut repo.proob()), "check", "execute");
    assert_eq!(exec.code, 0, "{}", exec.stderr);
    let m: Value = serde_json::from_str(&repo.read("proob/.cache/results/manifest.json")).expect("manifest");
    assert_eq!(m["attempted"], json!([]));
    assert!(m["notes"][0].as_str().expect("note").starts_with("bootstrap:"), "{m}");
    let out = action(actions.apply(&mut repo.proob()), "check", "judge");
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert!(
        out.stdout.contains("::notice title=proob::proob gate takes effect after this PR merges"),
        "{}",
        out.stdout
    );
    // The summary file is appended to: execute's block, then the judge's.
    assert!(actions.summary().contains("\n## proob gate takes effect after this PR merges"), "{}", actions.summary());
    let outputs = actions.outputs();
    assert_eq!(outputs["mode"], "bootstrap");
    assert_eq!(outputs["verdict"], "pass");
    assert_eq!(outputs["proposed"], "1");
}

#[test]
fn check_judge_if_merged_now_rows_name_reason_and_remedy_including_an_edited_evidence_workflow() {
    let mut k = with_pr();
    // A third commit edits the evidence workflow; bob's approval at c3 predates it.
    k.c.repo.write(EVIDENCE_WORKFLOW, &format!("{EVIDENCE_YML}# edited\n"));
    let c5 = k.c.repo.commit("edit the evidence workflow", NOW - DAY / 2);
    let h = property_path(PROP_H);
    let c3 = k.c3.clone();
    k.c.scenario.open_pr(8, ALICE, &c5).pr_commit(8, ALICE, &c5, &[EVIDENCE_WORKFLOW], &[&k.c4.clone()]);
    for path in [h.as_str(), "proob/config.toml", EVIDENCE_WORKFLOW] {
        k.c.scenario.blob(&c5, path, Some(&k.c.repo.blob(&c5, path)));
    }
    k.c.scenario.blob(&c3, EVIDENCE_WORKFLOW, Some(&k.c.repo.blob(&c3, EVIDENCE_WORKFLOW)));
    k.c.fixture.write_scenario(&k.c.scenario.build());
    let results = k.results(json!({ "result": "no_counterexample", "budget": 256 }));
    write_artifact(&k.c.repo, &manifest(RUN_ID, &c5, "check", "pull_request", &[]), &results);
    let actions = Actions::pull_request(8, &k.c.c2, &c5, RUN_ID);
    let out = action(actions.apply(&mut k.c.proob()), "check", "judge");
    assert_eq!(out.code, 0, "{}", out.stderr);
    let summary = actions.summary();
    assert!(summary.contains("**If merged now** (governed files in this change)"), "{summary}");
    for path in [h.as_str(), "proob/config.toml", EVIDENCE_WORKFLOW] {
        let row = format!(
            "| `{path}` | unreviewed: the approval predates the file's last change | re-approve the latest commit |"
        );
        assert!(summary.contains(&row), "missing row for {path}:\n{summary}");
    }
    let report = action(actions.apply(k.c.proob().arg("--json")), "check", "judge").json();
    let rows = rows_by_id(&report);
    // The PR's own workflow edit changes nothing about evidence: it is read from main's approved blob.
    assert_ne!(rows[PROP_A]["status"]["binding"]["primary"]["state"], "fresh");
    assert_eq!(report["governance"]["evidence_workflow"]["state"], "approved", "main's workflow stays approved");
}

/// A judge that has no results of its own run cannot say pass, whatever the
/// change affects: it ends red and says what happened and what to do.
#[test]
fn check_judge_fails_without_this_runs_own_results() {
    let passed = json!({ "result": "no_counterexample", "budget": 256 });
    let other = "a".repeat(40);
    // Another run's results, and this run's id over another commit.
    for (run_id, head) in [(999, None), (RUN_ID, Some(other.as_str()))] {
        let (k, actions) = pr_with_result(passed.clone(), run_id, head);
        let out = action(actions.apply(&mut k.c.proob()), "check", "judge");
        assert_eq!(out.code, 2, "{}", out.stdout);
        assert!(out.stderr.contains("raw results from another run were ignored"), "{}", out.stderr);
        assert!(out.stderr.contains("re-run all jobs"), "{}", out.stderr);
    }
    // Results without a manifest are not this run's either.
    let (k, actions) = pr_that_passes();
    k.c.repo.remove("proob/.cache/results/manifest.json");
    let out = action(actions.apply(&mut k.c.proob()), "check", "judge");
    assert_eq!(out.code, 2, "{}", out.stdout);
    assert!(out.stderr.contains("without a manifest.json"), "{}", out.stderr);
    // No artifact at all, also when the change affects nothing.
    std::fs::remove_dir_all(results_dir(&k.c.repo)).expect("clear");
    let docs = Actions::pull_request(8, &k.c4, &k.c4, RUN_ID);
    for actions in [actions, docs] {
        let out = action(actions.apply(&mut k.c.proob()), "check", "judge");
        assert_eq!(out.code, 2, "{}", out.stdout);
        assert!(out.stderr.contains("the execute job left no results"), "{}", out.stderr);
        assert!(out.stderr.contains("re-run all jobs"), "{}", out.stderr);
    }
}

/// The execute job ran and left nothing for a bound check it should have run.
#[test]
fn an_affected_check_that_left_no_result_blocks() {
    let k = with_pr();
    let mut m = manifest(RUN_ID, &k.c4, "check", "pull_request", &[]);
    m["skipped"] = json!([{ "id": PROP_A, "what": "check", "reason": "kind = proof but the bound check is a test" }]);
    write_artifact(&k.c.repo, &m, "");
    let actions = Actions::pull_request(8, &k.c.c2, &k.c4, RUN_ID);
    let out = action(actions.apply(k.c.proob().arg("--json")), "check", "judge");
    assert_eq!(out.code, 1, "{}\n{}", out.stdout, out.stderr);
    let report = out.json();
    let rows = rows_by_id(&report);
    for id in [PROP_A, PROP_J] {
        assert_eq!(rows[id]["affected"], true);
        assert_eq!(rows[id]["verdict"]["why"]["kind"], "runner_errored", "{}", rows[id]);
        assert_eq!(rows[id]["outcome"], "block");
        assert_eq!(rows[id]["this_pr"], "not run");
    }
    // No check to run is not a missing result: C binds none and is long past its grace window.
    assert_eq!(rows[PROP_C]["verdict"]["reason"], "no_check");
    assert_eq!(rows[PROP_C]["outcome"], "warn");
    // Nor is a check this change does not affect.
    assert_eq!(rows[PROP_B]["affected"], false);
    assert_ne!(rows[PROP_B]["outcome"], "block");
    let notes = report["notes"].to_string();
    assert!(notes.contains("2 affected checks left no result") && notes.contains("A holds"), "{notes}");
    assert!(notes.contains("kind = proof but the bound check is a test"), "the reason is passed on: {notes}");
}

/// A pass says nothing about this pull request when the check ran on other
/// contents, say after a setup step that regenerates a tracked file. Line
/// endings are not contents.
#[test]
fn a_pass_recorded_for_other_contents_blocks() {
    let ran_with = |path: &str, change: fn(&str) -> String| {
        let (k, actions) = pr_that_passes();
        let committed = k.c.repo.read(path);
        k.c.repo.write(path, &change(&committed));
        let lines = k.results(json!({ "result": "no_counterexample", "budget": 256 }));
        k.c.repo.write(path, &committed);
        k.c.repo.write("proob/.cache/results/results.jsonl", &lines);
        action(actions.apply(k.c.proob().arg("--json")), "check", "judge")
    };
    // J has src/lib.rs in its scope as well; tests/prop_a.rs is A's check alone.
    for (path, blocked) in [("src/lib.rs", vec![PROP_A, PROP_J]), ("tests/prop_a.rs", vec![PROP_A])] {
        let out = ran_with(path, |text| format!("{text}// generated\n"));
        assert_eq!(out.code, 1, "{path}: {}\n{}", out.stdout, out.stderr);
        let report = out.json();
        let rows = rows_by_id(&report);
        for (id, row) in &rows {
            assert_eq!(row["outcome"] == "block", blocked.contains(&id.as_str()), "{path}: {row}");
        }
        assert_eq!(rows[PROP_A]["verdict"]["why"]["kind"], "runner_errored", "{}", rows[PROP_A]);
        let notes = report["notes"].to_string();
        for part in ["passed on other file contents", "A holds", "regenerates a tracked file", "Git LFS", "git-crypt"] {
            assert!(notes.contains(part), "{path}: {part}: {notes}");
        }
        assert!(!notes.contains("left no result"), "{notes}");
    }
    for path in ["src/lib.rs", "tests/prop_a.rs"] {
        let out = ran_with(path, |text| text.replace('\n', "\r\n"));
        assert_eq!(out.code, 0, "{path}: {}\n{}", out.stdout, out.stderr);
    }
}

/// Who may lack a result, or bring a pass for other contents: a rule nobody
/// approved yet, and one whose approved waiver is in force. Neither could block
/// with a failing result.
#[test]
fn a_missing_result_does_not_block_a_draft_or_a_waived_rule() {
    let repo = TempRepo::new();
    let waiver = "\n[waiver]\nuntil = 2026-12-31\nissue = \"#12\"\nreason = \"known gap\"\n";
    let toml = |id, title| property_toml(id, title, &["src/lib.rs"], "test");
    repo.write("src/lib.rs", "pub fn f() {}\n");
    repo.write("tests/g.rs", "// the check of G\n");
    repo.write("proob/config.toml", CONFIG_TOML);
    repo.write(&property_path(PROP_G), &format!("{}{waiver}", toml(PROP_G, "G is waived")));
    let c1 = repo.commit("introduce proob (PR #7)", NOW - 20 * DAY);
    repo.branch("pr");
    repo.write("src/lib.rs", "pub fn f() -> u8 { 1 }\n");
    repo.write("tests/h.rs", "// the check of H\n");
    repo.write(&property_path(PROP_H), &toml(PROP_H, "H is a draft"));
    let c2 = repo.commit("touch lib, draft H", NOW - DAY);
    let g = property_path(PROP_G);
    let governed = ["proob/config.toml", g.as_str(), "tests/g.rs"];
    let mut scenario = ScenarioBuilder::new();
    scenario
        .governance(true, true, true, true)
        .issue(12, true)
        .merged_pr(7, ALICE, &c1, &governed)
        .review(7, 701, BOB, "APPROVED", &c1)
        .open_pr(8, ALICE, &c2)
        .pr_commit(8, ALICE, &c2, &["src/lib.rs", &property_path(PROP_H)], &[&c1]);
    for path in governed {
        scenario.blob(&c1, path, Some(&repo.blob(&c1, path)));
    }
    let bindings = json!({ PROP_G: { "files": ["tests/g.rs"] }, PROP_H: { "files": ["tests/h.rs"] } });
    let fixture = Fixture::new(&scenario.build(), bindings.as_object());
    let elsewhere = Hashes { content: "a".repeat(64), binding: "a".repeat(64), scope: "a".repeat(64) };
    let passed = json!({ "result": "no_counterexample", "budget": 256 });
    let stale = [PROP_G, PROP_H].map(|id| result_line(id, "check", &elsewhere, passed.clone())).join("\n");
    for lines in ["", stale.as_str()] {
        write_artifact(&repo, &manifest(RUN_ID, &c2, "check", "pull_request", &[]), lines);
        let actions = Actions::pull_request(8, &c1, &c2, RUN_ID);
        let mut cmd = repo.proob();
        let out = action(actions.apply(cmd.env("PROOB_FIXTURE_DIR", fixture.path()).arg("--json")), "check", "judge");
        assert_eq!(out.code, 0, "{}\n{}", out.stdout, out.stderr);
        let rows = rows_by_id(&out.json());
        assert_eq!(rows[PROP_G]["verdict"]["word"], "waived", "{}", rows[PROP_G]);
        assert_eq!(rows[PROP_H]["verdict"]["word"], "proposed", "{}", rows[PROP_H]);
        assert!(rows.values().all(|r| r["affected"] == true));
    }
}

/// Rule J in PR #8, which touches the scoped file. `toml` is the rule, approved
/// on main or new in the pull request; its check left `outcome` as a `kind`.
fn judge_rule_j(toml: &str, approved: bool, kind: &str, outcome: Value) -> (i32, Value) {
    let (repo, path) = (TempRepo::new(), property_path(PROP_J));
    repo.write("src/lib.rs", "pub fn f() {}\n");
    repo.write("tests/j.rs", "// the check of J\n");
    repo.write(CONFIG, CONFIG_TOML);
    if approved {
        repo.write(&path, toml);
    }
    let c1 = repo.commit("introduce proob (PR #7)", NOW - 20 * DAY);
    repo.branch("pr");
    repo.write(&path, toml);
    repo.write("src/lib.rs", "pub fn f() -> u8 { 1 }\n");
    let c2 = repo.commit("touch lib", NOW - DAY);
    let governed = [CONFIG, "tests/j.rs", path.as_str()];
    let governed = &governed[..if approved { 3 } else { 2 }];
    let mut scenario = ScenarioBuilder::new();
    scenario
        .governance(true, true, true, true)
        .issue(12, true)
        .merged_pr(7, ALICE, &c1, governed)
        .review(7, 701, BOB, "APPROVED", &c1)
        .open_pr(8, ALICE, &c2)
        .pr_commit(8, ALICE, &c2, &["src/lib.rs"], &[&c1]);
    for path in governed {
        scenario.blob(&c1, path, Some(&repo.blob(&c1, path)));
    }
    let fixture = Fixture::new(&scenario.build(), json!({ PROP_J: { "files": ["tests/j.rs"] } }).as_object());
    let line = result_line(PROP_J, kind, &hashes_of(&repo, &fixture, PROP_J), outcome);
    write_artifact(&repo, &manifest(RUN_ID, &c2, "check", "pull_request", &[]), &line);
    let actions = Actions::pull_request(8, &c1, &c2, RUN_ID);
    let mut cmd = repo.proob();
    let out = action(actions.apply(cmd.env("PROOB_FIXTURE_DIR", fixture.path()).arg("--json")), "check", "judge");
    (out.code, out.json())
}

/// A rule that names no kind is read as a test, so the result of its proof or
/// model says nothing about it, be it a pass or a failure.
#[test]
fn a_result_of_another_kind_than_the_rule_blocks() {
    let rule =
        |kind: &str| property_toml(PROP_J, "J is proved", &["src/lib.rs"], "test").replace("kind = \"test\"\n", kind);
    let waiver = "\n[waiver]\nuntil = 2026-12-31\nissue = \"#12\"\nreason = \"known gap\"\n";
    let cases = [
        ("proof", json!({ "result": "verified", "rlimit": 10 }), 0),
        ("proof", json!({ "result": "proof_failed", "diagnostics": "x" }), 1),
        ("proof", json!({ "result": "errored", "reason": "x" }), 1),
        ("model", json!({ "result": "no_violation" }), 0),
    ];
    for (kind, outcome, named) in cases {
        let line = format!("kind = \"{kind}\"");
        let (code, report) = judge_rule_j(&rule(""), true, kind, outcome.clone());
        assert_eq!((code, &report["properties"][0]["outcome"]), (1, &json!("block")), "{outcome}: {report:#}");
        let notes = report["notes"].to_string().replace("\\\"", "\"");
        for part in ["J is proved", &property_path(PROP_J), &line, "new approval", "in a pull request of its own"] {
            assert!(notes.contains(part), "{outcome}: {part}: {notes}");
        }
        assert!(!notes.contains("other file contents"), "{notes}");
        // With the line, the result counts for what it is.
        let (code, report) = judge_rule_j(&rule(&format!("{line}\n")), true, kind, outcome.clone());
        assert_eq!(code, named, "{outcome}: {report:#}");
        assert!(!report["notes"].to_string().contains("new approval"), "{report:#}");
        // A draft and a waiver in force stand as they do beside a failing check.
        for (toml, approved, word) in [(rule(""), false, "proposed"), (rule("") + waiver, true, "waived")] {
            let (code, report) = judge_rule_j(&toml, approved, kind, outcome.clone());
            assert_eq!((code, &report["properties"][0]["verdict"]["word"]), (0, &json!(word)), "{outcome}: {report:#}");
        }
    }
}

/// Everything in `repo` approved in PR #7, then `change` in PR #8: both gate
/// jobs with the real tools. `None` when `tool` is not on this machine, which
/// is a failure where `require` is set.
fn real_gate(repo: TempRepo, change: impl Fn(&TempRepo), tool: &str, require: &str) -> Option<(i32, Value)> {
    repo.write(GATE_WORKFLOW, GATE_YML);
    repo.write(EVIDENCE_WORKFLOW, EVIDENCE_YML);
    let c1 = repo.commit("introduce proob (PR #7)", NOW - 9 * DAY);
    let tracked = repo.git(&["ls-files"]);
    let files: Vec<&str> = tracked.lines().collect();
    let mut scenario = ScenarioBuilder::new();
    scenario.governance(true, true, true, true).merged_pr(7, ALICE, &c1, &files).review(7, 701, BOB, "APPROVED", &c1);
    for path in &files {
        scenario.blob(&c1, path, Some(&repo.blob(&c1, path)));
    }
    repo.branch("pr");
    change(&repo);
    let head = repo.commit("the change", NOW - DAY);
    let changed = repo.git(&["diff", "--name-only", &c1, &head]);
    scenario.open_pr(8, ALICE, &head).pr_commit(8, ALICE, &head, &changed.lines().collect::<Vec<_>>(), &[&c1]);
    let r = RustRepo { repo, fixture: Fixture::new(&scenario.build(), None) };
    let pr = Actions::pull_request(8, &c1, &head, 102);
    let mut cmd = r.proob_with_tools();
    if let Some(jar) = std::env::var_os("PROOB_TLA2TOOLS") {
        cmd.env("PROOB_TLA2TOOLS", jar);
    }
    let exec = action(pr.apply(&mut cmd), "check", "execute");
    assert_eq!(exec.code, 0, "{}\n{}", exec.stdout, exec.stderr);
    // A change that affects no rule leaves no results file.
    let ran = results_dir(&r.repo).join("results.jsonl").is_file();
    for result in if ran { r.results() } else { Vec::new() } {
        let reason = result["outcome"]["reason"].as_str().unwrap_or_default();
        if reason.contains(&format!("{tool} was not found")) {
            assert!(std::env::var_os(require).is_none(), "{require} is set but {reason}");
            eprintln!("skipped: {reason}");
            return None;
        }
    }
    let judge = action(pr.apply(r.proob().arg("--json")), "check", "judge");
    Some((judge.code, judge.json()))
}

const KIND_LINE: &str = "kind = \"proof\"\n";

/// The Kani fixture with rule KB alone, the harness in a file apart from the code.
fn kani_repo(kind: &str) -> TempRepo {
    const KB: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XKB";
    let repo = TempRepo::new();
    copy_tree(&fixture_dir().join("../kani-crate"), repo.root());
    std::fs::remove_dir_all(repo.root().join("tests")).expect("only the harness");
    let rule = repo.read(&property_path(KB)).replace(KIND_LINE, kind).replace("src/lib.rs", "src/clamp.rs");
    std::fs::remove_dir_all(repo.root().join("proob/properties")).expect("only one rule");
    repo.write(&property_path(KB), &rule);
    let kani = "[[adapters]]\nroot = \".\"\nlanguage = \"kani\"\nrunner = \"kani\"\nmutation_tool = \"cargo-mutants\"\n\n[policy]";
    edit(&repo, CONFIG, "[policy]", kani);
    repo.write("src/lib.rs", "pub mod clamp;\n#[cfg(kani)]\nmod proofs;\n");
    repo.write(
        "src/clamp.rs",
        "pub fn clamp(x: i32, lo: i32, hi: i32) -> i32 {\n    if x < lo { lo } else if x > hi { hi.max(lo) } else { x }\n}\n",
    );
    repo.write(
        "src/proofs.rs",
        &format!(
            "// proob:{KB}\n#[kani::proof]\nfn clamp_stays_within_bounds() {{\n    let (x, lo, hi) = (kani::any(), kani::any(), kani::any());\n    kani::assume(lo <= hi);\n    let y = crate::clamp::clamp(x, lo, hi);\n    assert!(lo <= y && y <= hi);\n}}\n"
        ),
    );
    repo
}

/// Broken code and a real failed proof. The way out, adding the line in a pull
/// request of its own, passes.
#[test]
fn real_kani_a_failed_proof_blocks_also_when_the_rule_names_no_kind() {
    let break_clamp = |r: &TempRepo| edit(r, "src/clamp.rs", "hi.max(lo)", "x");
    let gate =
        |kind, change: &dyn Fn(&TempRepo)| real_gate(kani_repo(kind), change, "Kani toolchain", "PROOB_REQUIRE_KANI");
    let Some((code, report)) = gate(KIND_LINE, &break_clamp) else { return };
    let row = &report["properties"][0];
    assert_eq!((code, &row["reason"]), (1, &json!("proof failed on this PR")), "{report:#}");
    let (code, report) = gate("", &break_clamp).expect("Kani is here");
    assert_eq!((code, &report["properties"][0]["this_pr"]), (1, &json!("proof failed")), "{report:#}");
    assert!(report["notes"].to_string().contains("kind = \\\"proof\\\""), "{report:#}");
    let add_the_line = |r: &TempRepo| {
        let rule = r.git(&["ls-files", "proob/properties"]).trim().to_string();
        r.write(&rule, &format!("{KIND_LINE}{}", r.read(&rule)));
    };
    let (code, report) = gate("", &add_the_line).expect("Kani is here");
    assert_eq!(code, 0, "{report:#}");
}

/// The rule on main names its kind. A pull request that breaks the code gains
/// nothing by taking that line out or by naming another kind.
#[test]
fn real_kani_a_failed_proof_blocks_also_when_the_pull_request_edits_the_kind() {
    for kind in ["", "kind = \"test\"\n", "kind = \"model\"\n"] {
        let change = |r: &TempRepo| {
            edit(r, "src/clamp.rs", "hi.max(lo)", "x");
            let rule = r.git(&["ls-files", "proob/properties"]).trim().to_string();
            edit(r, &rule, KIND_LINE, kind);
        };
        let gate = real_gate(kani_repo(KIND_LINE), change, "Kani toolchain", "PROOB_REQUIRE_KANI");
        let Some((code, report)) = gate else { return };
        assert_eq!((code, &report["properties"][0]["outcome"]), (1, &json!("block")), "{kind:?}: {report:#}");
        let notes = report["notes"].to_string();
        let why = if kind.is_empty() { "put it back" } else { "the bound check" };
        assert!(notes.contains(why), "{kind:?}: {notes}");
    }
}

/// A real model that holds (TA) and one that does not (TB), for rules that name no kind.
#[test]
fn real_tlc_a_result_blocks_when_the_rule_names_no_kind() {
    for (id, kind, code) in [
        ("01K8V5NQ4A0F3R7Y2M9D6P1XTA", "kind = \"model\"\n", 0),
        ("01K8V5NQ4A0F3R7Y2M9D6P1XTA", "", 1),
        ("01K8V5NQ4A0F3R7Y2M9D6P1XTB", "", 1),
    ] {
        let repo = TempRepo::new();
        copy_tree(&fixture_dir().join("../tla-spec"), repo.root());
        for other in ["TA", "TB", "TC"].map(|t| format!("01K8V5NQ4A0F3R7Y2M9D6P1X{t}")).iter().filter(|o| *o != id) {
            edit(&repo, "Mutex.tla", &format!("\\* proob:{other}\n"), "\n");
        }
        repo.write("src/lock.rs", "pub fn acquire() {}\n");
        repo.write(CONFIG, &std::fs::read_to_string(fixture_dir().join("proob/config.toml")).expect("config"));
        for (rust, tla) in
            [("\"rust\"", "\"tla\""), ("\"nextest\"", "\"tlc\""), ("\"cargo-mutants\"", "\"spec-mutants\"")]
        {
            edit(&repo, CONFIG, rust, tla);
        }
        let rule = property_toml(id, "The lock", &["src/lock.rs"], "model").replace("kind = \"model\"\n", kind);
        repo.write(&property_path(id), &rule);
        let change = |r: &TempRepo| append(r, "src/lock.rs", "// a comment\n");
        let Some(gate) = real_gate(repo, change, "TLC", "PROOB_REQUIRE_TLC") else { return };
        assert_eq!(gate.0, code, "{id} {kind:?}: {:#}", gate.1);
        assert_eq!(gate.1["notes"].to_string().contains("kind = \\\"model\\\""), code == 1, "{:#}", gate.1);
    }
}

/// A precaution: whatever commit the event names, the base is the one GitHub's
/// merge commit was made on. Here the event is older than proob on main.
#[test]
fn the_base_is_the_merge_commits_first_parent_in_both_jobs() {
    let repo = TempRepo::new();
    repo.write("src/lib.rs", "pub fn f() {}\n");
    let old = repo.commit("bare", NOW - 5 * DAY);
    repo.branch("pr");
    repo.write("README.md", "hi\n");
    let head = repo.commit("a note", NOW - 4 * DAY);
    repo.checkout("main");
    repo.write("proob/config.toml", CONFIG_TOML);
    repo.write(&property_path(PROP_A), &property_toml(PROP_A, "A", &["src/lib.rs"], "test"));
    let main = repo.commit("introduce proob", NOW - 3 * DAY);
    repo.git(&["checkout", "-q", "--detach", "main"]);
    repo.git(&["-c", "user.name=x", "-c", "user.email=x@x", "merge", "-q", "--no-ff", "-m", "merge", "pr"]);
    let merge = repo.rev("HEAD");
    let base_seen = |event_head: &str| {
        let actions = Actions::merged_pull_request(8, &old, event_head, &merge, RUN_ID);
        let exec = action(actions.apply(&mut repo.proob()), "check", "execute");
        assert_eq!(exec.code, 0, "{}", exec.stderr);
        let m: Value = serde_json::from_str(&repo.read("proob/.cache/results/manifest.json")).expect("manifest");
        let report = action(actions.apply(repo.proob().arg("--json")), "check", "judge").json();
        (m["base_sha"].clone(), report["inputs"]["base"].clone(), report["mode"].clone())
    };
    assert_eq!(base_seen(&head), (json!(main), json!(main), json!("check")));
    // A checkout that is not this pull request's merge commit keeps the event's base.
    assert_eq!(base_seen(&main), (json!(old), json!(old), json!("bootstrap")));
}

// ---------------------------------------------------------------------------
// parity
// ---------------------------------------------------------------------------

#[test]
fn parity_the_judge_and_the_cli_print_the_same_json_from_the_same_inputs() {
    // Evidence judge against `status --json` on the composite fixture.
    let c = composite();
    let status = run(c.proob().args(["status", "--json"])).json();
    let actions = Actions::push(&c.c2, RUN_ID);
    let exec = action(actions.apply(&mut c.proob()), "evidence", "execute");
    assert_eq!(exec.code, 0, "{}", exec.stderr);
    let judge = action(actions.apply(c.proob().arg("--json")), "evidence", "judge");
    assert_eq!(judge.code, 0, "{}", judge.stderr);
    assert_eq!(judge.json(), status, "the session view and the CI view are one function");

    // Check judge against `check --json` with the same base, head, PR, and results.
    let (k, actions) = pr_with_result(json!({ "result": "counterexample", "witness": "f(0)" }), RUN_ID, None);
    let results = results_dir(&k.c.repo).join("results.jsonl");
    let mut cli = k.c.proob();
    cli.args(["check", "--base", &k.c.c2, "--head", &k.c4, "--pr", "8", "--results"]).arg(&results).arg("--json");
    let check = run(&mut cli).json();
    let judge = action(actions.apply(k.c.proob().arg("--json")), "check", "judge").json();
    assert_eq!(judge, check);
}

// ---------------------------------------------------------------------------
// The Rust fixture: real adapter runs in execute, none in judge
// ---------------------------------------------------------------------------

fn fixture_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/rust-repo").canonicalize().expect("fixture")
}

fn edit(repo: &TempRepo, path: &str, from: &str, to: &str) {
    let text = repo.read(path);
    assert!(text.contains(from), "{path} has no {from}");
    repo.write(path, &text.replace(from, to));
}

fn append(repo: &TempRepo, path: &str, text: &str) {
    repo.write(path, &(repo.read(path) + text));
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

const RA: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XHA";
const RB: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XHB";
const RC: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XHC";
const RD: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XHD";

impl RustRepo {
    /// The fixture plus both workflow files, committed to main; a GitHub that
    /// knows no pull requests, so every property is Proposed.
    fn new(keep: &[&str]) -> RustRepo {
        let repo = TempRepo::new();
        copy_tree(&fixture_dir(), repo.root());
        for id in [RA, RB, RC, RD] {
            if !keep.contains(&id) {
                repo.remove(&property_path(id));
            }
        }
        repo.write(GATE_WORKFLOW, GATE_YML);
        repo.write(EVIDENCE_WORKFLOW, EVIDENCE_YML);
        repo.commit("the rust fixture", NOW - 10 * DAY);
        let scenario = ScenarioBuilder::new().governance(true, true, true, true).build();
        RustRepo { repo, fixture: Fixture::new(&scenario, None) }
    }

    /// The binary with the sandbox PATH (git only): what a judge gets.
    fn proob(&self) -> Command {
        let mut cmd = self.repo.proob();
        cmd.env("PROOB_FIXTURE_DIR", self.fixture.path());
        cmd
    }

    /// The binary with the real PATH and a build directory: what an execute job gets.
    fn proob_with_tools(&self) -> Command {
        let mut cmd = self.proob();
        cmd.env("PATH", std::env::var_os("PATH").expect("PATH"));
        cmd.env("CARGO_TARGET_DIR", self.repo.build.path());
        cmd
    }

    fn results(&self) -> Vec<Value> {
        self.repo
            .read("proob/.cache/results/results.jsonl")
            .lines()
            .map(|l| serde_json::from_str(l).expect("record"))
            .collect()
    }

    fn manifest(&self) -> Value {
        serde_json::from_str(&self.repo.read("proob/.cache/results/manifest.json")).expect("manifest")
    }

    fn hashes(&self, id: &str) -> Value {
        run(self.proob().args(["hash", id, "--json"])).json()
    }
}

#[test]
fn evidence_execute_on_push_writes_records_at_the_current_hashes_and_judge_repackages_them_without_cargo() {
    let r = RustRepo::new(&[RA, RB, RC, RD]);
    let head = r.repo.rev("HEAD");
    let actions = Actions::push(&head, RUN_ID);
    let exec = action(actions.apply(&mut r.proob_with_tools()), "evidence", "execute");
    assert_eq!(exec.code, 0, "{}\n{}", exec.stdout, exec.stderr);
    let records = r.results();
    let by_id: BTreeMap<&str, &Value> = records.iter().map(|v| (v["id"].as_str().expect("id"), v)).collect();
    assert_eq!(by_id.keys().copied().collect::<Vec<_>>(), vec![RA, RB, RD], "every bound property, once");
    for (id, record) in &by_id {
        let h = r.hashes(id);
        assert_eq!(record["kind"], "check");
        assert_eq!(record["content_hash"], h["content_hash"], "{id}");
        assert_eq!(record["binding_hash"], h["binding_hash"], "{id}");
        assert_eq!(record["scope_hash"], h["scope_hash"], "{id}");
        assert_eq!(record["head_sha"], head, "{id}");
        assert!(record.get("run_id").is_none(), "a raw result carries no provenance");
    }
    assert_eq!(by_id[RA]["outcome"]["result"], "no_counterexample");
    assert_eq!(by_id[RB]["outcome"]["result"], "counterexample");
    assert_eq!(by_id[RA]["replay"]["cases"], 256, "the push run uses the adapter's default budget");
    let m = r.manifest();
    assert_eq!(m["run_id"], RUN_ID);
    assert_eq!(m["head_sha"], head);
    assert_eq!(m["event"], "push");
    assert_eq!(m["mode"], "evidence");
    assert_eq!(m["attempted"].as_array().expect("attempted").len(), 3);
    assert_eq!(m["skipped"], json!([]));
    assert_eq!(actions.outputs()["attempted"], "3");

    // The judge: PATH holds only git, bindings come from the adapter's source scan.
    let judge = action(actions.apply(&mut r.proob()), "evidence", "judge");
    assert_eq!(judge.code, 0, "{}\n{}", judge.stdout, judge.stderr);
    let evidence = r.repo.read("proob/.cache/evidence/evidence.jsonl");
    let lines: Vec<Value> = evidence.lines().map(|l| serde_json::from_str(l).expect("evidence line")).collect();
    assert_eq!(lines.len(), 3);
    let blob = r.repo.blob("HEAD", EVIDENCE_WORKFLOW);
    for line in &lines {
        proob_facts::evidence::parse_evidence(&line.to_string()).expect("a well-formed evidence record");
        assert_eq!(line["run_id"], RUN_ID);
        assert_eq!(line["head_sha"], head);
        assert_eq!(line["workflow_blob"], blob);
        assert_eq!(line["at"], NOW);
        assert_eq!(line["schema_version"], 1);
    }
    let a = lines.iter().find(|l| l["id"] == RA).expect("A");
    assert_eq!(a["content_hash"], by_id[RA]["content_hash"]);
    assert_eq!(a["tool_versions"], by_id[RA]["tool_versions"]);
    let summary = actions.summary();
    assert!(
        summary.contains(&format!("negative outcome on the default branch: `{RB}` check counterexample")),
        "{summary}"
    );
    assert!(summary.contains("3 records packaged for run 4242"), "{summary}");
    assert!(
        summary.contains("| Property | Status | Reason | This PR |"),
        "the status of the default branch follows:\n{summary}"
    );
    assert!(
        judge.stdout.contains("::warning title=proob evidence::negative outcome on the default branch"),
        "{}",
        judge.stdout
    );
    let outputs = actions.outputs();
    assert_eq!(outputs["records"], "3");
    assert_eq!(outputs["negative"], "1");
    assert_eq!(outputs["mode"], "status");
}

#[test]
fn evidence_execute_on_schedule_adds_scores_and_uses_the_large_budget() {
    let r = RustRepo::new(&[RD]);
    let head = r.repo.rev("HEAD");
    let actions = Actions::schedule(&head, RUN_ID);
    let exec = action(actions.apply(&mut r.proob_with_tools()), "evidence", "execute");
    assert_eq!(exec.code, 0, "{}\n{}", exec.stdout, exec.stderr);
    let records = r.results();
    assert_eq!(records.len(), 2, "{records:?}");
    assert_eq!(records[0]["kind"], "check");
    assert_eq!(records[0]["outcome"], json!({ "result": "no_counterexample", "budget": 2000 }));
    assert_eq!(records[0]["replay"]["cases"], 2000, "the scheduled run uses the large budget");
    assert_eq!(records[1]["kind"], "score");
    assert_eq!(records[1]["outcome"]["result"], "scored");
    assert!(records[1]["tool_versions"]["cargo-mutants"].is_string(), "{}", records[1]);
    let m = r.manifest();
    assert_eq!(m["event"], "schedule");
    assert_eq!(
        m["attempted"],
        json!([{ "id": RD, "what": "check", "outcome": "no_counterexample" }, { "id": RD, "what": "score", "outcome": "scored" }])
    );
}

#[test]
fn check_execute_runs_exactly_the_affected_bound_properties() {
    let r = RustRepo::new(&[RA, RB, RC, RD]);
    let base = r.repo.rev("HEAD");
    r.repo.branch("pr");
    r.repo.write("src/ordering.rs", &format!("{}\n// touched\n", r.repo.read("src/ordering.rs")));
    let head = r.repo.commit("touch ordering", NOW - DAY);
    let actions = Actions::pull_request(8, &base, &head, RUN_ID);
    let exec = action(actions.apply(&mut r.proob_with_tools()), "check", "execute");
    assert_eq!(exec.code, 0, "{}\n{}", exec.stdout, exec.stderr);
    let records = r.results();
    assert_eq!(records.len(), 1, "only A's scope changed: {records:?}");
    assert_eq!(records[0]["id"], RA);
    let m = r.manifest();
    assert_eq!(m["pull_request"], 8);
    assert_eq!(m["base_sha"], base);
    assert_eq!(m["notes"][0], "1 changed path affects 1 of 4 properties; 1 of those bind a check");
    // The judge reads it back without cargo and shows the column.
    let judge = action(actions.apply(r.proob().arg("--json")), "check", "judge");
    assert_eq!(judge.code, 0, "{}\n{}", judge.stdout, judge.stderr);
    let rows = rows_by_id(&judge.json());
    assert_eq!(rows[RA]["this_pr"], "passed 256 inputs");
    assert_eq!(rows[RA]["affected"], true);
    assert_eq!(rows[RB]["affected"], false);
}

/// The note names only approved properties that have a check, and at most ten;
/// `--json` carries the same note, and nothing about the verdicts moves.
#[test]
fn check_names_the_approved_checks_it_skipped_briefly() {
    let repo = TempRepo::new();
    repo.write("src/lib.rs", "pub fn f() {}\n");
    repo.write("proob/config.toml", CONFIG_TOML);
    let ids: Vec<String> = (10..24).map(|i| format!("{}{i}", &PROP_A[..24])).collect();
    for (i, id) in ids.iter().enumerate() {
        repo.write(&property_path(id), &property_toml(id, &format!("rule {i:02}"), &["src/lib.rs"], "test"));
    }
    let c1 = repo.commit("introduce proob (PR #7)", NOW - 2 * DAY);
    repo.branch("pr");
    repo.write("src/helper.rs", "pub fn g() {}\n");
    repo.write(&property_path(PROP_A), &property_toml(PROP_A, "a proposal", &["src/lib.rs"], "test"));
    let c2 = repo.commit("add a helper and a proposal", NOW - DAY);
    let paths: Vec<String> = ids.iter().map(|id| property_path(id)).collect();
    let governed: Vec<&str> = paths.iter().map(String::as_str).chain(["proob/config.toml"]).collect();
    let mut scenario = ScenarioBuilder::new();
    scenario
        .governance(true, true, true, true)
        .merged_pr(7, ALICE, &c1, &governed)
        .review(7, 701, BOB, "APPROVED", &c1)
        .open_pr(8, ALICE, &c2)
        .pr_commit(8, ALICE, &c2, &[&property_path(PROP_A)], &[&c1]);
    for path in &governed {
        scenario.blob(&c1, path, Some(&repo.blob(&c1, path)));
    }
    // Every property but the last binds a check; the proposal binds one too.
    let bindings: serde_json::Map<String, Value> = ids[..13]
        .iter()
        .map(String::as_str)
        .chain([PROP_A])
        .map(|id| (id.to_string(), json!({ "files": ["tests/props.rs"] })))
        .collect();
    let fixture = Fixture::new(&scenario.build(), Some(&bindings));
    let mut cmd = repo.proob();
    cmd.env("PROOB_FIXTURE_DIR", fixture.path());
    cmd.args(["check", "--base", "main", "--head", "pr", "--pr", "8", "--json"]);
    let out = run(&mut cmd);
    assert_eq!(out.code, 0, "{}\n{}", out.stdout, out.stderr);
    let report = out.json();
    let names: Vec<String> = (0..10).map(|i| format!("\"rule {i:02}\"")).collect();
    let note = format!(
        "13 properties not re-checked, because this change touches none of their files: {} and 3 more. The run after the merge runs every check.",
        names.join(", ")
    );
    assert!(report["notes"].as_array().expect("notes").contains(&json!(note)), "{}", report["notes"]);
}

/// One run of a mode's two jobs, as its workflow makes them; the judge's output.
fn both_jobs(r: &RustRepo, actions: &Actions, mode: &str) -> Run {
    let exec = action(actions.apply(&mut r.proob_with_tools()), mode, "execute");
    assert_eq!(exec.code, 0, "{}\n{}", exec.stdout, exec.stderr);
    action(actions.apply(&mut r.proob()), mode, "judge")
}

const SORT: &str = "src/ordering.rs";
const PROPS: &str = "tests/props.rs";
const WAIVER: &str = "\n[waiver]\nuntil = 2026-12-31\nissue = \"#12\"\nreason = \"known gap\"\n";

/// Rule A says a sort keeps every element; this drops the first.
fn break_sort(repo: &TempRepo) {
    edit(repo, SORT, "v.to_vec()", "v.iter().skip(1).copied().collect::<Vec<u32>>()");
}

/// The real Rust fixture with rule A, `base` applied to it, approved by bob in
/// PR #7; then PR #8 by alice makes `change`. The gate's JSON report after both jobs.
fn gate_after(base: impl Fn(&TempRepo), change: impl Fn(&TempRepo)) -> (i32, Value) {
    gate_after_push(base, None, |_| {}, change)
}

/// `gate_after`, with a direct push to main after PR #7 that nobody reviewed,
/// and `facts` to add to what GitHub says.
fn gate_after_push(
    base: impl Fn(&TempRepo),
    push: Option<&dyn Fn(&TempRepo)>,
    facts: impl Fn(&mut ScenarioBuilder),
    change: impl Fn(&TempRepo),
) -> (i32, Value) {
    let r = RustRepo::new(&[RA]);
    base(&r.repo);
    // One commit introduces everything, so PR #7 approved it all.
    r.repo.git(&["checkout", "-q", "--orphan", "introduced"]);
    let c1 = r.repo.commit("introduce proob (PR #7)", NOW - 9 * DAY);
    r.repo.git(&["branch", "-f", "main", &c1]);
    let a = property_path(RA);
    let governed = ["proob/config.toml", GATE_WORKFLOW, EVIDENCE_WORKFLOW, &a, PROPS, "tests/common/mod.rs"];
    let mut scenario = ScenarioBuilder::new();
    scenario
        .governance(true, true, true, true)
        .issue(12, true)
        .merged_pr(7, ALICE, &c1, &governed)
        .review(7, 701, BOB, "APPROVED", &c1);
    for path in governed {
        scenario.blob(&c1, path, Some(&r.repo.blob(&c1, path)));
    }
    for path in r.repo.git(&["ls-files", "proob/properties"]).lines() {
        scenario.blob(&c1, path, Some(&r.repo.blob(&c1, path)));
    }
    facts(&mut scenario);
    let c1 = push.map_or(c1, |push| {
        push(&r.repo);
        r.repo.commit("pushed to main", NOW - 5 * DAY)
    });
    r.repo.branch("pr");
    change(&r.repo);
    let head = r.repo.commit("the change", NOW - DAY);
    let changed = r.repo.git(&["diff", "--name-only", &c1, &head]);
    let files: Vec<&str> = changed.lines().collect();
    scenario.open_pr(8, ALICE, &head).pr_commit(8, ALICE, &head, &files, &[&c1]);
    r.fixture.write_scenario(&scenario.build());
    let pr = Actions::pull_request(8, &c1, &head, 102);
    let exec = action(pr.apply(&mut r.proob_with_tools()), "check", "execute");
    assert_eq!(exec.code, 0, "{}\n{}", exec.stdout, exec.stderr);
    let judge = action(pr.apply(r.proob().arg("--json")), "check", "judge");
    (judge.code, if judge.stdout.is_empty() { json!(judge.stderr) } else { judge.json() })
}

/// The gate runs rule A's check on the broken code; whatever else the pull
/// request does to the rule, the failure blocks.
fn blocks_on_the_failing_check(change: impl Fn(&TempRepo)) {
    let (code, report) = gate_after(|_| {}, |r| (break_sort(r), change(r)).1);
    let row = &report["properties"][0];
    assert_eq!(row["this_pr"], "counterexample", "{report:#}");
    assert_eq!(row["reason"], "counterexample on this PR", "{row:#}");
    assert_eq!((code, &row["outcome"]), (1, &json!("block")), "{row:#}");
}

#[test]
fn a_failing_check_blocks_although_the_statement_was_edited() {
    blocks_on_the_failing_check(|r| edit(r, &property_path(RA), "never adds or drops", "rarely adds or drops"));
}

#[test]
fn a_waiver_added_by_the_same_pull_request_does_not_excuse_its_break() {
    blocks_on_the_failing_check(|r| append(r, &property_path(RA), WAIVER));
}

#[test]
fn a_waiver_in_force_on_the_base_excuses_a_failing_check() {
    let (code, report) = gate_after(|r| append(r, &property_path(RA), WAIVER), break_sort);
    let row = &report["properties"][0];
    assert_eq!(row["this_pr"], "counterexample", "{report:#}");
    assert_eq!(row["verdict"]["word"], "waived", "{row:#}");
    assert_eq!(code, 0, "{row:#}");
}

/// A rule's file is what the rule says, not what it covers: with a scope of
/// the whole tree, the waiver can still merge first, as the guide advises.
#[test]
fn a_waiver_can_merge_first_when_the_scope_covers_its_own_file() {
    let whole_tree = |r: &TempRepo| {
        break_sort(r);
        edit(r, &property_path(RA), SORT, "**/*");
    };
    let (code, report) = gate_after(whole_tree, |r| append(r, &property_path(RA), WAIVER));
    let row = &report["properties"][0];
    assert_eq!((code, &row["affected"]), (0, &json!(false)), "{row:#}");
    let (code, report) = gate_after(whole_tree, |r| {
        append(r, &property_path(RA), WAIVER);
        append(r, SORT, "// a comment\n");
    });
    assert_eq!((code, &report["properties"][0]["this_pr"]), (1, &json!("counterexample")), "{report:#}");
}

#[test]
fn an_edited_statement_with_a_passing_check_only_asks_for_approval() {
    let (code, report) = gate_after(
        |_| {},
        |r| {
            append(r, SORT, "// a comment\n");
            edit(r, &property_path(RA), "never adds or drops", "never ever adds or drops");
        },
    );
    let row = &report["properties"][0];
    assert_eq!(row["this_pr"], "passed 256 inputs", "{report:#}");
    assert_eq!((code, &row["reason"]), (0, &json!("statement amended")), "{row:#}");
}

/// Rule B's check exists on the base, but nobody ever approved a rule B.
#[test]
fn a_new_never_approved_rule_with_a_failing_check_does_not_block() {
    let b = property_path(RB);
    let draft = std::fs::read_to_string(fixture_dir().join(&b)).expect("rule B");
    let (code, report) = gate_after(
        |_| {},
        |r| {
            r.write(&b, &draft);
            r.write("src/bounds.rs", "pub fn clamp_to(x: i64, _lo: i64, _hi: i64) -> i64 {\n    x\n}\n");
        },
    );
    let row = &rows_by_id(&report)[RB];
    assert_eq!(row["this_pr"], "counterexample", "{report:#}");
    assert_eq!((code, &row["verdict"]["word"]), (0, &json!("proposed")), "{row:#}");
}

/// Rule A's check is gone from the head, however that was done: named and blocked.
fn blocks_as_a_removed_check(change: impl Fn(&TempRepo)) {
    let (code, report) = gate_after(|_| {}, |r| (break_sort(r), change(r)).1);
    assert_eq!(code, 1, "{report:#}");
    assert_eq!(report["unbound"], json!([property_path(RA)]), "{report:#}");
    let headline = report["headline"].as_str().expect("headline");
    assert!(headline.contains("block") && headline.contains("removes the check of 1 property"), "{headline}");
}

#[test]
fn removing_the_binding_token_blocks() {
    blocks_as_a_removed_check(|r| edit(r, PROPS, &format!("// proob:{RA}\n"), "\n"));
}

#[test]
fn deleting_the_test_file_blocks() {
    blocks_as_a_removed_check(|r| r.remove(PROPS));
}

#[test]
fn removing_the_adapter_blocks() {
    blocks_as_a_removed_check(|r| {
        let config = r.read(CONFIG);
        let (before, rest) = config.split_once("[[adapters]]").expect("adapters");
        let (_, policy) = rest.split_once("[policy]").expect("policy");
        r.write(CONFIG, &format!("{before}[policy]{policy}"));
    });
}

#[test]
fn pointing_the_adapter_at_another_project_blocks() {
    blocks_as_a_removed_check(|r| {
        r.write("sub/Cargo.toml", "[package]\nname = \"sub\"\nversion = \"0.1.0\"\nedition = \"2021\"\n");
        r.write("sub/src/lib.rs", "\n");
        edit(r, CONFIG, "root = \".\"", "root = \"sub\"");
    });
}

#[test]
fn hiding_the_test_from_cargo_blocks() {
    blocks_as_a_removed_check(|r| edit(r, "Cargo.toml", "[package]\n", "[package]\nautotests = false\n"));
}

#[test]
fn a_scope_edited_to_match_nothing_blocks() {
    blocks_as_a_removed_check(|r| edit(r, &property_path(RA), SORT, "src/none.rs"));
}

#[test]
fn a_scope_moved_off_the_broken_file_does_not_stop_the_check() {
    blocks_on_the_failing_check(|r| edit(r, &property_path(RA), SORT, "src/bounds.rs"));
}

#[test]
fn a_broken_file_moved_out_of_the_scope_blocks() {
    let (code, report) = gate_after(
        |_| {},
        |r| {
            break_sort(r);
            r.git(&["mv", SORT, "src/order.rs"]);
            edit(r, "src/lib.rs", "mod ordering;", "mod order;\npub use order as ordering;");
        },
    );
    let row = &report["properties"][0];
    assert_eq!((code, &row["reason"]), (1, &json!("scope matches nothing")), "{row:#}");
}

/// Breaks the sort and moves it to a file rule A does not cover.
fn move_broken_code_out(r: &TempRepo) {
    break_sort(r);
    r.git(&["mv", SORT, "src/order.rs"]);
    edit(r, "src/lib.rs", "mod ordering;", "mod order;\npub use order as ordering;");
}

fn reword(r: &TempRepo) {
    edit(r, &property_path(RA), "never adds or drops", "never ever adds or drops");
}

/// The rule awaits re-approval already on main, by a direct push or because its
/// reviewer lost access, and the pull request leaves the rule alone.
#[test]
fn a_broken_file_moved_out_of_the_scope_of_a_rule_awaiting_approval_blocks() {
    let revoked = |s: &mut ScenarioBuilder| {
        s.permission(BOB, "read");
    };
    let pushed = gate_after_push(|_| {}, Some(&reword), |_| {}, move_broken_code_out);
    let revoked = gate_after_push(|_| {}, None, revoked, move_broken_code_out);
    for (name, reason, (code, report)) in
        [("pushed", "statement amended", pushed), ("revoked", "reviewer access revoked", revoked)]
    {
        assert_eq!(report["properties"][0]["reason"], reason, "{name}: {report:#}");
        assert_eq!((code, &report["unbound"]), (1, &json!([property_path(RA)])), "{name}: {report:#}");
    }
}

/// Git lists a link to nothing and a submodule at the scoped path; there is no
/// code to read in either. The first counts as an emptied scope, the second
/// stops proob with an error.
#[test]
#[cfg(unix)]
fn a_scoped_path_without_a_file_behind_it_blocks() {
    let link = |r: &TempRepo| std::os::unix::fs::symlink("nowhere.rs", r.root().join(SORT)).expect("symlink");
    let (code, report) = gate_after(|_| {}, |r| (move_broken_code_out(r), reword(r), link(r)).2);
    assert_eq!((code, &report["unbound"]), (1, &json!([property_path(RA)])), "{report:#}");

    let r = RustRepo::new(&[RA]);
    r.repo.branch("pr");
    move_broken_code_out(&r.repo);
    reword(&r.repo);
    std::fs::create_dir(r.repo.root().join(SORT)).expect("mkdir");
    r.repo.git(&["update-index", "--add", "--cacheinfo", &format!("160000,{},{SORT}", r.repo.rev("HEAD"))]);
    r.repo.commit("a submodule at the scoped path", NOW - DAY);
    assert!(r.repo.git(&["ls-tree", "HEAD", SORT]).starts_with("160000 "), "the submodule is committed");
    let out = run(r.proob().args(["check", "--base", "main", "--head", "pr"]));
    assert_eq!(out.code, 2, "{}\n{}", out.stdout, out.stderr);
    assert!(out.stderr.contains(SORT), "{}", out.stderr);
}

/// Ordinary work beside a rule without a check and notes that hold both labels.
#[test]
fn ordinary_changes_pass() {
    let base = |r: &TempRepo| {
        draft_without_a_check(r);
        r.write("NOTES.md", &format!("planned: proob:{RZ}, done: proob:{RA}\n"));
    };
    let moved_check = format!(
        "mod common;\nuse proptest::prelude::*;\nproptest! {{\n    // proob:{RA}\n    #[test]\n    fn keeps(v in common::small_vec()) {{\n        prop_assert_eq!(rust_repo::ordering::sorted(&v).len(), v.len());\n    }}\n}}\n"
    );
    let cases: [(&str, Change<'_>); 8] = [
        ("a comment in the scoped file", &|r| append(r, SORT, "// a comment\n")),
        ("the notes that hold the labels", &|r| r.write("NOTES.md", "nothing\n")),
        ("the scoped file becomes a directory module", &|r| {
            r.write("src/ordering/mod.rs", &r.read(SORT));
            r.remove(SORT);
            edit(r, &property_path(RA), SORT, "src/ordering/**");
        }),
        ("the check moves to a new file", &|r| {
            r.write("tests/order.rs", &moved_check);
            unbind(r);
        }),
        ("the draft gets its check", &|r| {
            r.write("tests/z.rs", &format!("// proob:{RZ}\n#[test]\nfn z() {{}}\n"));
        }),
        ("the project moves into a directory", &|r| {
            std::fs::create_dir(r.root().join("core")).expect("mkdir");
            for f in ["Cargo.toml", "Cargo.lock", "src", "tests"] {
                r.git(&["mv", f, &format!("core/{f}")]);
            }
            edit(r, CONFIG, "root = \".\"", "root = \"core\"");
            edit(r, &property_path(RA), SORT, "core/src/ordering.rs");
            edit(r, &property_path(RZ), "src/parity.rs", "core/src/parity.rs");
        }),
        ("declared tests without autotests", &|r| {
            edit(r, "Cargo.toml", "[package]\n", "[package]\nautotests = false\n");
            append(r, "Cargo.toml", "\n[[test]]\nname = \"props\"\n[[test]]\nname = \"vacuous\"\n");
        }),
        ("a wider scope", &|r| {
            edit(r, &property_path(RA), "scope = [\"src/ordering.rs\"]", "scope = [\"src/**\"]");
        }),
    ];
    for (name, change) in cases {
        let (code, report) = gate_after(base, change);
        assert_eq!((code, &report["unbound"]), (0, &Value::Null), "{name}: {report:#}");
    }
}

#[test]
fn a_new_id_on_an_old_property_file_blocks_as_a_deletion() {
    // Also when a new file, which nobody approved, takes over the old id and its check.
    for takeover in [false, true] {
        let (code, report) = gate_after(
            |_| {},
            |r| {
                break_sort(r);
                if takeover {
                    r.write("proob/properties/new.toml", &r.read(&property_path(RA)));
                }
                edit(r, &property_path(RA), RA, RC);
            },
        );
        assert_eq!((code, &report["deleted"]), (1, &json!([property_path(RA)])), "{takeover}: {report:#}");
    }
}

#[test]
fn deleting_the_config_blocks() {
    let (code, report) = gate_after(|_| {}, |r| r.remove(CONFIG));
    assert_eq!((code, &report["deleted"]), (1, &json!([CONFIG])), "{report:#}");
    assert!(report["headline"].as_str().expect("headline").contains("deletes `proob/config.toml`"), "{report:#}");
}

#[test]
fn deleting_the_whole_proob_directory_blocks() {
    let (code, report) = gate_after(
        |_| {},
        |r| {
            std::fs::remove_dir_all(r.root().join("proob")).expect("remove proob/");
        },
    );
    assert_eq!((code, &report["deleted"]), (1, &json!([CONFIG, property_path(RA)])), "{report:#}");
}

/// The check moves to another file under another name, and the code with it,
/// the scope following: rule A is still checked, so nothing blocks.
#[test]
fn moving_and_renaming_the_check_and_the_code_passes() {
    let (code, report) = gate_after(
        |_| {},
        |r| {
            r.git(&["mv", PROPS, "tests/rules.rs"]);
            edit(r, "tests/rules.rs", "fn sorted_preserves_length", "fn a_sort_keeps_every_element");
            r.git(&["mv", SORT, "src/order.rs"]);
            edit(r, "src/lib.rs", "mod ordering;", "mod order;\npub use order as ordering;");
            edit(r, &property_path(RA), SORT, "src/order.rs");
        },
    );
    assert_eq!(report["properties"][0]["this_pr"], "passed 256 inputs", "{report:#}");
    assert_eq!((code, &report["unbound"], &report["deleted"]), (0, &Value::Null, &Value::Null), "{report:#}");
}

/// A Kani proof takes the test's place. Discovery reads the source alone, so
/// this needs no Kani; without `--results` no run is expected.
#[test]
fn replacing_the_test_with_a_proof_is_not_a_removed_check() {
    let r = RustRepo::new(&[RA]);
    r.repo.branch("pr");
    edit(&r.repo, PROPS, &format!("// proob:{RA}\n"), "\n");
    edit(&r.repo, &property_path(RA), "kind = \"test\"", "kind = \"proof\"");
    let adapter = "[[adapters]]\nroot = \".\"\nlanguage = \"kani\"\nrunner = \"kani\"\nmutation_tool = \"cargo-mutants\"\n\n[policy]\n";
    edit(&r.repo, CONFIG, "[policy]\n", adapter);
    let harness = format!(
        "\n#[cfg(kani)]\nmod proofs {{\n    // proob:{RA}\n    #[kani::proof]\n    fn sorted_keeps_length() {{}}\n}}\n"
    );
    append(&r.repo, "src/lib.rs", &harness);
    r.repo.commit("prove it", NOW - DAY);
    let out = run(r.proob().args(["check", "--base", "main", "--head", "pr", "--json"]));
    assert_eq!(out.code, 0, "{}\n{}", out.stdout, out.stderr);
    assert_eq!(out.json()["unbound"], Value::Null, "{}", out.stdout);
}

/// Only a check this change took away counts: not one the base never had, and
/// not one the base branch gained after this branch left it.
#[test]
fn a_property_that_never_had_a_check_here_is_not_a_removed_check() {
    let r = RustRepo::new(&[RA]);
    let token = format!("// proob:{RA}\n");
    let bound = r.repo.read(PROPS);
    edit(&r.repo, PROPS, &token, "\n");
    r.repo.commit("rule A without a check", NOW - 3 * DAY);
    r.repo.branch("pr");
    append(&r.repo, SORT, "// a comment\n");
    r.repo.commit("touch the sort", NOW - DAY);
    let check = || run(r.proob().args(["check", "--base", "main", "--head", "pr", "--json"]));
    let behind = |when: &str| {
        let out = check();
        assert_eq!(out.code, 0, "{when}: {}\n{}", out.stdout, out.stderr);
        assert_eq!(out.json()["unbound"], Value::Null, "{when}: {}", out.stdout);
    };
    behind("never bound");
    r.repo.checkout("main");
    r.repo.write(PROPS, &bound);
    r.repo.commit("bind rule A on main", NOW - DAY);
    r.repo.checkout("pr");
    behind("bound on main since");
}

const RZ: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XHZ";

/// A second rule, with no check: it makes the gate scan the base for checks.
fn draft_without_a_check(r: &TempRepo) {
    r.write(&property_path(RZ), &property_toml(RZ, "Z has no check", &["src/parity.rs"], "test"));
}

/// A second test with rule A's token.
fn bind_twice(r: &TempRepo) {
    r.write("tests/dup.rs", &format!("// proob:{RA}\n#[test]\nfn dup() {{}}\n"));
}

fn unbind(r: &TempRepo) {
    edit(r, PROPS, &format!("// proob:{RA}\n"), "\n");
}

#[test]
fn a_gitattributes_line_does_not_blind_the_scan_of_the_base() {
    blocks_as_a_removed_check(|r| {
        r.remove(PROPS);
        r.write(".gitattributes", "tests/props.rs working-tree-encoding=UTF-16LE\n");
    });
}

/// Cargo builds the declared target, never the labelled file of the same name.
#[test]
fn a_declared_test_target_of_the_same_name_blocks() {
    blocks_as_a_removed_check(|r| {
        append(r, "Cargo.toml", "\n[[test]]\nname = \"props\"\npath = \"tests/quick/props.rs\"\n");
        r.write("tests/quick/props.rs", "#[test]\nfn sorted_preserves_length() {}\n");
    });
}

#[test]
fn a_scope_edited_to_match_nothing_blocks_without_a_code_change() {
    let empty = |r: &TempRepo| edit(r, &property_path(RA), SORT, "src/none.rs");
    let (code, report) = gate_after(|_| {}, empty);
    assert_eq!((code, &report["unbound"]), (1, &json!([property_path(RA)])), "{report:#}");
    // Another edit to a rule whose scope already matched nothing is not this
    // change's doing, nor is correcting that scope for code still to come.
    let reword = |r: &TempRepo| edit(r, &property_path(RA), "never adds", "never ever adds");
    let respell = |r: &TempRepo| edit(r, &property_path(RA), "src/none.rs", "src/planned.rs");
    for change in [&reword as &dyn Fn(&TempRepo), &respell] {
        let (code, report) = gate_after(empty, change);
        assert_eq!((code, &report["unbound"]), (0, &Value::Null), "{report:#}");
    }
}

/// Behind a link, a rule could be deleted without a change under `proob/`.
#[test]
#[cfg(unix)]
fn a_symlink_in_place_of_a_rule_or_its_directories_is_refused() {
    let a = property_path(RA);
    let links =
        [("proob", "gov"), ("proob/properties", "../rules"), (a.as_str(), "../../rule.toml"), (CONFIG, "../gate.toml")];
    for (path, target) in links {
        let r = RustRepo::new(&[RA]);
        let link = r.repo.root().join(path);
        std::fs::rename(&link, link.parent().expect("parent").join(target)).expect("move away");
        std::os::unix::fs::symlink(target, &link).expect("symlink");
        for command in [&["status"][..], &["validate"], &["run", "check", RA]] {
            let out = run(r.proob().args(command));
            assert_eq!(out.code, 2, "{path} {command:?}: {}", out.stdout);
            assert!(out.stderr.contains(&format!("{path} is a symbolic link")), "{path}: {}", out.stderr);
        }
    }
}

/// `autotests = false` stops cargo from looking for test files, not from
/// building a declared one at its usual place.
#[test]
fn a_declared_directory_target_keeps_its_check_without_autotests() {
    let base = |r: &TempRepo| {
        let (test, common) = (r.read(PROPS), r.read("tests/common/mod.rs"));
        r.remove(PROPS);
        r.write("tests/props/main.rs", &test);
        r.write("tests/props/common/mod.rs", &common);
    };
    let change = |r: &TempRepo| {
        edit(r, "Cargo.toml", "[package]\n", "[package]\nautotests = false\n");
        append(r, "Cargo.toml", "\n[[test]]\nname = \"props\"\n");
    };
    let r = RustRepo::new(&[RA]);
    base(&r.repo);
    r.repo.commit("a directory target", NOW - 3 * DAY);
    r.repo.branch("pr");
    change(&r.repo);
    r.repo.commit("declare it", NOW - DAY);
    let out = run(r.proob().args(["check", "--base", "main", "--head", "pr", "--json"]));
    assert_eq!((out.code, &out.json()["unbound"]), (0, &Value::Null), "{}", out.stdout);
}

type Change<'a> = &'a dyn Fn(&TempRepo);

/// Moves `path` to `real/<path>` and leaves a link that leads out of the
/// checkout and back into it: the checkout follows it, an export cannot.
#[cfg(unix)]
fn link_out_and_back(r: &TempRepo, path: &str) {
    let name = r.root().file_name().expect("name").to_str().expect("utf-8").to_string();
    let up = "../".repeat(path.split('/').count());
    r.write(&format!("real/{path}"), &r.read(path));
    r.remove(path);
    std::os::unix::fs::symlink(format!("{up}{name}/real/{path}"), r.root().join(path)).expect("symlink");
}

fn lose_check_and_break(r: &TempRepo) {
    r.remove(PROPS);
    break_sort(r);
}

/// The base scan cannot see these checks, but their label is in the commit.
#[test]
#[cfg(unix)]
fn a_check_the_base_scan_cannot_see_is_found_by_its_label() {
    let conflict = "\n<<<<<<< HEAD\n";
    let cases: [(&str, Change<'_>, Change<'_>); 3] = [
        ("the manifest is a link", &|r| link_out_and_back(r, "Cargo.toml"), &lose_check_and_break),
        ("the test file is a link", &|r| link_out_and_back(r, PROPS), &lose_check_and_break),
        ("the repair takes the check along", &|r| append(r, "Cargo.toml", conflict), &|r| {
            edit(r, "Cargo.toml", conflict, "\n");
            lose_check_and_break(r);
        }),
    ];
    for (name, base, change) in cases {
        let (code, report) = gate_after(base, change);
        assert_eq!((code, &report["unbound"]), (1, &json!([property_path(RA)])), "{name}: {report:#}");
        let notes = report["notes"].to_string();
        assert!(notes.contains(&format!("proob:{RA}")) && notes.contains("props.rs"), "{name}: {notes}");
    }
}

/// A repository with a link that leads out, and a label that never was a
/// check. A change that touches neither passes; one that touches the label
/// cannot be told from a removed check, so it blocks and says what to do.
#[test]
#[cfg(unix)]
fn a_label_that_never_was_a_check_does_not_block_every_change() {
    let base = |r: &TempRepo| {
        draft_without_a_check(r);
        r.write("NOTES.md", &format!("planned: proob:{RZ}\n"));
        std::os::unix::fs::symlink("/etc/hosts", r.root().join("hosts")).expect("symlink");
    };
    let (code, report) = gate_after(base, |r| append(r, SORT, "// a comment\n"));
    assert_eq!((code, &report["unbound"]), (0, &Value::Null), "{report:#}");
    assert!(report["notes"].to_string().contains("NOTES.md"), "{report:#}");
    let (code, report) = gate_after(base, |r| append(r, "NOTES.md", "more\n"));
    assert_eq!((code, &report["unbound"]), (1, &json!([property_path(RZ)])), "{report:#}");
    assert!(report["notes"].to_string().contains("If it never was a check"), "{report:#}");
}

/// Earlier versions let a linked config in, and then every run failed.
#[test]
#[cfg(unix)]
fn a_linked_config_on_the_base_can_be_repaired() {
    let link = |r: &TempRepo| {
        r.write("gate.toml", &r.read(CONFIG));
        r.remove(CONFIG);
        std::os::unix::fs::symlink("../gate.toml", r.root().join(CONFIG)).expect("symlink");
    };
    let repair = |r: &TempRepo| {
        r.remove(CONFIG);
        r.write(CONFIG, &r.read("gate.toml"));
        r.remove("gate.toml");
    };
    let (code, report) = gate_after(link, repair);
    assert_eq!((code, &report["unbound"]), (0, &Value::Null), "{report:#}");
    assert!(report["notes"].to_string().contains("proob/config.toml is a symbolic link on the base"), "{report:#}");
    // The repair is judged like any other change.
    let (code, report) = gate_after(link, |r| (repair(r), break_sort(r)).1);
    assert_eq!((code, &report["properties"][0]["this_pr"]), (1, &json!("counterexample")), "{report:#}");
    let (code, report) = gate_after(link, |r| (repair(r), lose_check_and_break(r)).1);
    assert_eq!((code, &report["unbound"]), (1, &json!([property_path(RA)])), "{report:#}");
}

/// Behind a link on the base, no rule can be seen, so none can be missed.
#[test]
#[cfg(unix)]
fn a_link_in_place_of_the_rules_on_the_base_is_noted() {
    for (path, away, target) in [("proob/properties", "rules", "../rules"), ("proob", "gov", "gov")] {
        let r = RustRepo::new(&[RA]);
        // With no config to be found at the base this is a first pull request, which must be valid.
        edit(&r.repo, PROPS, &format!("// proob:{RB}\n"), "\n");
        r.repo.remove("tests/vacuous.rs");
        let (at, real) = (r.repo.root().join(path), r.repo.root().join(away));
        std::fs::rename(&at, &real).expect("move away");
        std::os::unix::fs::symlink(target, &at).expect("symlink");
        r.repo.commit("a link", NOW - 3 * DAY);
        r.repo.branch("pr");
        std::fs::remove_file(&at).expect("unlink");
        std::fs::rename(&real, &at).expect("move back");
        r.repo.commit("the real files again", NOW - DAY);
        let out = run(r.proob().args(["check", "--base", "main", "--head", "pr", "--json"]));
        assert_eq!(out.code, 0, "{path}: {}\n{}", out.stdout, out.stderr);
        let notes = out.json()["notes"].to_string();
        assert!(notes.contains(&format!("{path} is a symbolic link on the base")), "{path}: {notes}");
    }
}

/// Main holds two checks for one rule, or a manifest that does not parse. The
/// pull request that repairs it passes, with a note when the base is unreadable.
#[test]
fn a_pull_request_that_repairs_a_broken_base_passes() {
    let (code, report) = gate_after(|r| (draft_without_a_check(r), bind_twice(r)).1, |r| r.remove("tests/dup.rs"));
    assert_eq!(code, 0, "{report:#}");
    assert!(!report["notes"].to_string().contains("could not be scanned"), "{report:#}");
    let conflict = "\n<<<<<<< HEAD\n";
    let (code, report) = gate_after(
        |r| (draft_without_a_check(r), append(r, "Cargo.toml", conflict)).1,
        |r| edit(r, "Cargo.toml", conflict, "\n"),
    );
    assert_eq!(code, 0, "{report:#}");
    assert!(report["notes"].to_string().contains("could not be scanned"), "{report:#}");
}

/// Two checks on the base still count as one the change must not take away.
#[test]
fn removing_both_of_two_duplicate_checks_blocks() {
    let (code, report) = gate_after(bind_twice, |r| (r.remove("tests/dup.rs"), unbind(r), break_sort(r)).2);
    assert_eq!((code, &report["unbound"]), (1, &json!([property_path(RA)])), "{report:#}");
}

#[test]
fn repairing_an_invalid_scope_runs_the_check() {
    let bad = "src/[ordering.rs";
    let invalid = |r: &TempRepo| edit(r, &property_path(RA), SORT, bad);
    let repair = |r: &TempRepo| edit(r, &property_path(RA), bad, SORT);
    let (code, report) = gate_after(invalid, repair);
    assert_eq!((code, &report["properties"][0]["this_pr"]), (0, &json!("passed 256 inputs")), "{report:#}");
    let (code, report) = gate_after(invalid, |r| (repair(r), break_sort(r)).1);
    assert_eq!((code, &report["properties"][0]["this_pr"]), (1, &json!("counterexample")), "{report:#}");
    // Nobody can tell what it covered before, so a repair must find a file.
    let (code, report) = gate_after(invalid, |r| edit(r, &property_path(RA), bad, "src/none.rs"));
    assert_eq!((code, &report["unbound"]), (1, &json!([property_path(RA)])), "{report:#}");
}

/// `proob check` on a branch that main has moved past: what main itself
/// changed or retired since is not charged to the branch.
#[test]
fn a_branch_is_not_charged_for_what_main_did_since() {
    let new_id = |r: &TempRepo| (edit(r, &property_path(RA), RA, RZ), edit(r, PROPS, RA, RZ)).1;
    let note = |r: &TempRepo| r.write("NOTES.md", "a note\n");
    let typo = |r: &TempRepo| edit(r, &property_path(RA), "never adds", "never ever adds");
    let cases: [(&str, Change<'_>, Change<'_>, i32); 4] = [
        ("both retired the check", &|r| (unbind(r), note(r)).1, &unbind, 0),
        ("main changed the id", &typo, &new_id, 0),
        ("only the branch retired it", &unbind, &note, 1),
        ("only the branch changed the id", &new_id, &note, 1),
    ];
    for (name, branch, main, code) in cases {
        let r = RustRepo::new(&[RA]);
        r.repo.branch("pr");
        branch(&r.repo);
        r.repo.commit("the branch", NOW - DAY);
        r.repo.checkout("main");
        main(&r.repo);
        r.repo.commit("main moved", NOW - DAY);
        r.repo.checkout("pr");
        let out = run(r.proob().args(["check", "--base", "main", "--head", "pr", "--json"]));
        assert_eq!(out.code, code, "{name}: {}\n{}", out.stdout, out.stderr);
    }
}

/// On GitHub's merge commit, with an event that names an older base: main
/// retired the check itself, and the pull request only adds a note.
#[test]
fn an_old_event_base_does_not_charge_a_check_main_retired() {
    let r = RustRepo::new(&[RA]);
    let old = r.repo.rev("HEAD");
    r.repo.branch("pr");
    r.repo.write("NOTES.md", "a note\n");
    let head = r.repo.commit("a note", NOW - DAY);
    r.repo.checkout("main");
    unbind(&r.repo);
    r.repo.commit("retire the check", NOW - DAY);
    r.repo.git(&["-c", "user.name=x", "-c", "user.email=x@x", "merge", "-q", "--no-ff", "-m", "merge", "pr"]);
    let pr = Actions::merged_pull_request(8, &old, &head, &r.repo.rev("HEAD"), 102);
    let judge = both_jobs(&r, &pr, "check");
    assert_eq!(judge.code, 0, "{}\n{}", judge.stdout, judge.stderr);
}

/// What a pull request does not re-check: an approved rule whose scoped file
/// calls a helper outside the scope. The pull request that breaks the helper
/// passes the gate, which names the rule it skipped; the push run after the
/// merge finds the counterexample, and the rule then reads Broken.
#[test]
fn a_helper_broken_outside_the_scope_passes_the_gate_and_the_push_run_reports_it() {
    let r = RustRepo::new(&[RA]);
    let c1 = r.repo.rev("HEAD");
    r.repo.write("src/lib.rs", &format!("{}mod buffer;\n", r.repo.read("src/lib.rs")));
    r.repo.write("src/buffer.rs", "pub fn copy(v: &[u32]) -> Vec<u32> {\n    v.to_vec()\n}\n");
    r.repo.write("src/ordering.rs", &r.repo.read("src/ordering.rs").replace("v.to_vec()", "crate::buffer::copy(v)"));
    let base = r.repo.commit("sort through a helper", NOW - 9 * DAY);

    // bob approved everything the verdict reads in PR #7, and the base's own push run passed.
    let a = property_path(RA);
    let governed = [
        "proob/config.toml",
        GATE_WORKFLOW,
        EVIDENCE_WORKFLOW,
        &a,
        "tests/props.rs",
        "tests/common/mod.rs",
        "Cargo.toml",
        "Cargo.lock",
    ];
    let mut scenario = ScenarioBuilder::new();
    scenario
        .governance(true, true, true, true)
        .merged_pr(7, ALICE, &c1, &governed)
        .review(7, 701, BOB, "APPROVED", &c1);
    for path in governed {
        scenario.blob(&c1, path, Some(&r.repo.blob(&c1, path)));
    }
    let evidence = |r: &RustRepo| -> Vec<Value> {
        let text = r.repo.read("proob/.cache/evidence/evidence.jsonl");
        text.lines().map(|l| serde_json::from_str(l).expect("evidence")).collect()
    };
    r.fixture.write_scenario(&scenario.build());
    let earlier = Actions::push(&base, 101).var("PROOB_NOW", &(NOW - 2 * DAY).to_string());
    assert_eq!(both_jobs(&r, &earlier, "evidence").code, 0);
    scenario.evidence_run(101, &base, "push", "2026-10-26T12:00:00Z", evidence(&r));

    // The pull request changes the helper alone: no check runs, and the gate passes.
    r.repo.branch("pr");
    r.repo.write("src/buffer.rs", "pub fn copy(v: &[u32]) -> Vec<u32> {\n    v.iter().skip(1).copied().collect()\n}\n");
    let head = r.repo.commit("break the helper", NOW - DAY);
    scenario.open_pr(8, ALICE, &head).pr_commit(8, ALICE, &head, &["src/buffer.rs"], &[&base]);
    r.fixture.write_scenario(&scenario.build());
    let gate = both_jobs(&r, &Actions::pull_request(8, &base, &head, 102), "check");
    assert_eq!(r.manifest()["attempted"], json!([]), "the broken rule's check never ran");
    assert_eq!(gate.code, 0, "{}\n{}", gate.stdout, gate.stderr);
    assert!(gate.stdout.starts_with("## proob gate: pass (0 affected of 1); 1 checked\n"), "{}", gate.stdout);
    let note = "- note: 1 property not re-checked, because this change touches none of its files: \"Sorting preserves length\". The run after the merge runs every check.\n";
    assert!(gate.stdout.contains(note), "{}", gate.stdout);

    // Merged: the push run checks every rule, and the next status reads Broken.
    r.repo.checkout("main");
    r.repo.git(&["merge", "-q", "--ff-only", "pr"]);
    let push = both_jobs(&r, &Actions::push(&head, 103), "evidence");
    assert_eq!(push.code, 0, "the run after merge warns and stays green: {}", push.stderr);
    let warning =
        format!("::warning title=proob evidence::negative outcome on the default branch: `{RA}` check counterexample");
    assert!(push.stdout.contains(&warning), "{}", push.stdout);
    scenario.evidence_run(103, &head, "push", "2026-10-27T12:00:00Z", evidence(&r));
    r.fixture.write_scenario(&scenario.build());
    let status = run(r.proob().args(["status", "--json"])).json();
    let row = &rows_by_id(&status)[RA];
    assert_eq!(row["verdict"]["word"], "broken", "{row}");
    assert_eq!(row["verdict"]["why"]["source"], "default_branch", "{row}");
}

// ---------------------------------------------------------------------------
// Refusals and the closed environment
// ---------------------------------------------------------------------------

#[test]
fn an_execute_job_with_a_token_in_its_environment_fails_with_one_line() {
    for name in ["GITHUB_TOKEN", "GH_TOKEN"] {
        let k = with_pr();
        let actions = Actions::pull_request(8, &k.c.c2, &k.c4, RUN_ID).var(name, "ghp_notatoken");
        let out = action(actions.apply(&mut k.c.proob()), "check", "execute");
        assert_eq!(out.code, 2, "{name}: {}", out.stdout);
        assert_eq!(out.stderr.lines().count(), 1, "{}", out.stderr);
        assert!(out.stderr.contains(&format!("must hold no token, but {name} is set")), "{}", out.stderr);
        assert!(!out.stderr.contains("notatoken"), "the value is never printed");
        assert!(!results_dir(&k.c.repo).exists(), "nothing ran");
        // The judge takes it.
        let passed = k.results(json!({ "result": "no_counterexample", "budget": 256 }));
        write_artifact(&k.c.repo, &manifest(RUN_ID, &k.c4, "check", "pull_request", &[]), &passed);
        let out = action(actions.apply(&mut k.c.proob()), "check", "judge");
        assert_eq!(out.code, 0, "{}", out.stderr);
    }
}

#[test]
fn the_environment_is_closed_and_every_gap_is_named() {
    let k = with_pr();
    let pr = || Actions::pull_request(8, &k.c.c2, &k.c4, RUN_ID);
    let out = action(pr().without("GITHUB_RUN_ID").apply(&mut k.c.proob()), "check", "judge");
    assert_eq!(out.code, 2);
    assert!(out.stderr.contains("GITHUB_RUN_ID is not set"), "{}", out.stderr);
    let out = action(pr().var("GITHUB_EVENT_NAME", "pull_request_target").apply(&mut k.c.proob()), "check", "judge");
    assert_eq!(out.code, 2);
    assert!(out.stderr.contains("refuses pull_request_target"), "{}", out.stderr);
    let out = action(pr().var("GITHUB_EVENT_NAME", "push").apply(&mut k.c.proob()), "check", "judge");
    assert_eq!(out.code, 2);
    assert!(out.stderr.contains("mode check judges pull requests"), "{}", out.stderr);
    let out = action(pr().apply(&mut k.c.proob()), "evidence", "judge");
    assert_eq!(out.code, 2);
    assert!(out.stderr.contains("mode evidence runs on push, schedule, or workflow_dispatch"), "{}", out.stderr);
    let out = action(pr().var("GITHUB_SHA", &k.c3).apply(&mut k.c.proob()), "check", "judge");
    assert_eq!(out.code, 2);
    assert!(out.stderr.contains("the checkout is at"), "{}", out.stderr);
    let out = action(pr().var("GITHUB_WORKFLOW_REF", "nope").apply(&mut k.c.proob()), "check", "judge");
    assert_eq!(out.code, 2);
    assert!(out.stderr.contains("GITHUB_WORKFLOW_REF"), "{}", out.stderr);
}

#[test]
fn evidence_judge_refuses_results_that_are_not_this_runs() {
    let c = composite();
    let actions = Actions::push(&c.c2, RUN_ID);
    write_artifact(&c.repo, &manifest(999, &c.c2, "evidence", "push", &[]), "");
    let out = action(actions.apply(&mut c.proob()), "evidence", "judge");
    assert_eq!(out.code, 2, "{}", out.stdout);
    assert!(out.stderr.contains("another run") && out.stderr.contains("no evidence is produced"), "{}", out.stderr);
    assert!(!c.repo.root().join("proob/.cache/evidence/evidence.jsonl").exists());
    std::fs::remove_dir_all(results_dir(&c.repo)).expect("clear");
    let out = action(actions.apply(&mut c.proob()), "evidence", "judge");
    assert_eq!(out.code, 2);
    assert!(out.stderr.contains("no raw results under proob/.cache/results"), "{}", out.stderr);
}

#[test]
fn without_a_proob_directory_both_jobs_pass_and_say_so() {
    let repo = TempRepo::new();
    repo.write("src/lib.rs", "pub fn f() {}\n");
    let base = repo.commit("bare", NOW - 3 * DAY);
    repo.branch("pr");
    repo.write("src/lib.rs", "pub fn f() -> u8 { 1 }\n");
    let head = repo.commit("touch lib", NOW - DAY);
    let actions = Actions::pull_request(8, &base, &head, RUN_ID);
    let exec = action(actions.apply(&mut repo.proob()), "check", "execute");
    assert_eq!(exec.code, 0, "{}", exec.stderr);
    let m: Value = serde_json::from_str(&repo.read("proob/.cache/results/manifest.json")).expect("manifest");
    assert_eq!(m["attempted"], json!([]));
    assert!(m["notes"][0].as_str().expect("note").contains("no proob/ directory"), "{m}");
    let judge = action(actions.apply(&mut repo.proob()), "check", "judge");
    assert_eq!(judge.code, 0, "{}", judge.stderr);
    assert!(judge.stdout.contains("::notice title=proob::proob check: no proob/ directory at"), "{}", judge.stdout);
    let outputs = actions.outputs();
    assert_eq!(outputs["verdict"], "pass");
    assert_eq!(outputs["mode"], "none");
    assert!(actions.summary().contains("no proob/ directory"), "{}", actions.summary());
    // Evidence mode on the default branch: an empty evidence file, so the upload step has something to upload.
    repo.checkout("main");
    let actions = Actions::push(&base, RUN_ID + 1);
    assert_eq!(action(actions.apply(&mut repo.proob()), "evidence", "execute").code, 0);
    let judge = action(actions.apply(&mut repo.proob()), "evidence", "judge");
    assert_eq!(judge.code, 0, "{}", judge.stderr);
    assert_eq!(repo.read("proob/.cache/evidence/evidence.jsonl"), "");
    assert_eq!(actions.outputs()["records"], "0");
}

// ---------------------------------------------------------------------------
// The templates
// ---------------------------------------------------------------------------

const GATE_TEMPLATE: &str = include_str!("../../../templates/workflows/proob-gate.yml");
const EVIDENCE_TEMPLATE: &str = include_str!("../../../templates/workflows/proob-evidence.yml");

/// The lines of one job's block: from `  <name>:` up to the next job key or
/// top-level key (the `@@SETUP_STEPS@@` placeholder sits at column 0 inside
/// the execute job and belongs to it).
fn job_block(workflow: &str, name: &str) -> String {
    let header = format!("  {name}:");
    let mut lines = workflow.lines().skip_while(|l| *l != header);
    let first = lines.next().unwrap_or_else(|| panic!("no job {name}"));
    let another_key = |l: &str| {
        (l.starts_with("  ") && !l.starts_with("   "))
            || (!l.is_empty() && !l.starts_with(' ') && l != "@@SETUP_STEPS@@")
    };
    let body: Vec<&str> = lines.take_while(|l| !another_key(l)).collect();
    format!("{first}\n{}\n", body.join("\n"))
}

fn count(haystack: &str, needle: &str) -> usize {
    haystack.matches(needle).count()
}

/// GitHub counts a skipped required check as passed, and keeps a check on the
/// commit when the pull request is pointed at another base branch. So the
/// judge always runs, ends red first thing when the execute job did not
/// succeed, and the workflow runs only for the default branch, again on
/// `edited`. A run its `branches` filter leaves out stays pending, which blocks.
#[test]
fn a_gate_that_could_not_judge_never_looks_like_a_pass() {
    let own = include_str!("../../../.github/workflows/proob-gate.yml");
    for (wf, branch) in [(GATE_TEMPLATE, "@@DEFAULT_BRANCH@@"), (own, "master")] {
        let (_, on) = wf.split_once("\non:\n  pull_request:\n").expect("the pull_request trigger");
        let on = on.split("\n\n").next().expect("its filters");
        assert!(on.contains("\n    types: [opened, synchronize, reopened, edited]\n"), "{on}");
        assert!(on.ends_with(&format!("\n    branches: [{branch}]")), "{on}");
        assert!(!job_block(wf, "execute").contains("\n    if:"), "a job an `if:` skips counts as passed");
        let judge = job_block(wf, "judge");
        assert!(judge.contains("\n    needs: execute\n    if: always()\n"), "{judge}");
        let (_, steps) = judge.split_once("\n    steps:\n").expect("steps");
        let first = steps.split("\n      - ").next().expect("a first step");
        assert!(first.contains("if: always() && needs.execute.result != 'success'\n"), "{first}");
        assert!(first.contains("::error title=proob gate::") && first.contains("re-run all jobs"), "{first}");
        assert!(first.trim_end().ends_with("exit 1"), "{first}");
    }
}

#[test]
fn the_templates_hold_the_two_job_contract() {
    for (name, wf) in [("gate", GATE_TEMPLATE), ("evidence", EVIDENCE_TEMPLATE)] {
        assert!(!wf.lines().any(|l| l.trim_end().ends_with(": write")), "{name}: no write permission anywhere");
        assert!(wf.contains("\npermissions: {}\n"), "{name}: the workflow's own permissions are empty");
        let execute = job_block(wf, "execute");
        let judge = job_block(wf, "judge");
        assert!(execute.contains("    permissions: {}\n"), "{name}: execute holds no token:\n{execute}");
        assert!(!execute.contains("GITHUB_TOKEN"), "{name}: execute never receives the token");
        assert_eq!(
            count(&judge, "GITHUB_TOKEN: ${{ github.token }}"),
            1,
            "{name}: the judge step alone takes the token"
        );
        assert!(judge.contains("    needs: execute\n"));
        for job in [execute.as_str(), judge.as_str()] {
            assert_eq!(count(job, "actions/checkout@"), 1);
            assert_eq!(count(job, "\n          fetch-depth: 0\n"), 1, "{name}: full history on every checkout");
            assert_eq!(
                count(job, "\n          persist-credentials: false\n"),
                1,
                "{name}: no credential left in .git/config"
            );
            assert_eq!(
                count(job, "uses: @@ACTION_PIN@@ @@ACTION_PIN_COMMENT@@"),
                1,
                "{name}: the pinned action in each job"
            );
        }
        assert!(
            execute.contains("          name: proob-results\n          path: proob/.cache/results/\n"),
            "{name}: execute uploads the raw results"
        );
        assert!(
            judge.contains("          name: proob-results\n          path: proob/.cache/results/\n"),
            "{name}: judge downloads them to the same place"
        );
        for line in wf.lines().filter(|l| l.contains("uses: actions/") || l.contains("uses: taiki-e/")) {
            let sha = line.split('@').nth(1).and_then(|s| s.split_whitespace().next()).expect("sha");
            assert_eq!(sha.len(), 40, "{line}");
            assert!(line.contains("# v"), "{line}");
        }
    }
    assert!(
        GATE_TEMPLATE.contains("mode: check\n          job: execute\n")
            && GATE_TEMPLATE.contains("mode: check\n          job: judge\n")
    );
    assert!(job_block(GATE_TEMPLATE, "judge").contains("    name: proob gate\n"), "the required check's name");
    assert!(EVIDENCE_TEMPLATE.contains("\non:\n  push:\n    branches: [@@DEFAULT_BRANCH@@]\n  schedule:\n"));
    assert!(EVIDENCE_TEMPLATE.contains("    - cron: \"17 3 * * *\"\n"), "a nightly schedule at a fixed minute");
    assert!(EVIDENCE_TEMPLATE.contains("\n  workflow_dispatch:\n"));
    assert!(
        EVIDENCE_TEMPLATE.contains("mode: evidence\n          job: execute\n")
            && EVIDENCE_TEMPLATE.contains("mode: evidence\n          job: judge\n")
    );
    let judge = job_block(EVIDENCE_TEMPLATE, "judge");
    assert!(judge.contains("          name: proob-evidence\n          path: proob/.cache/evidence/\n          if-no-files-found: error\n          retention-days: 90\n"), "{judge}");

    // Rendered by `init`: no placeholder survives, and the action pin is a SHA whenever the build knew one.
    let repo = TempRepo::new();
    repo.write("Cargo.toml", "[package]\nname = \"x\"\n");
    assert_eq!(run(repo.proob().arg("init")).code, 0);
    let gate = repo.read(GATE_WORKFLOW);
    assert!(!gate.contains("@@"), "{gate}");
    assert_eq!(count(&gate, "persist-credentials: false"), 2);
    let pin = env!("PROOB_ACTION_PIN");
    assert_eq!(count(&gate, &format!("uses: {pin}")), 2);
    if env!("PROOB_ACTION_PINNED_BY_SHA") == "true" {
        let (_, sha) = pin.split_once('@').expect("owner/repo@sha");
        assert_eq!(sha.len(), 40, "{pin}");
    }
    assert!(repo.read("proob/config.toml").contains("scheduled_cases = 2000"), "the large budget is a config knob");
}
