//! One Go property from its pull request to a breaking change, over a copy of
//! `tests/fixtures/go-repo`, with real execute jobs (`go test`, rapid) and
//! judges. Its strength is not measured, so the scheduled run, which scores
//! every other language, leaves it at `strength pending`.
use crate::github::{ALICE, BOB};
use crate::lifecycle::{EVIDENCE_YML, GATE_YML, Step, merge, publish_blobs};
use crate::verdicts::Truth::{Unknown, Violated};
use crate::verdicts::{Expect, Log, Observed, observe, run_steps};
use crate::world::{Ctx, DAY, EVIDENCE_WORKFLOW, Event, Fallible, GATE_WORKFLOW, NOW, World, copy_tree};

/// "Merged intervals are disjoint and lose nothing".
const A: &str = "01K8V5NQ4A0F3R7Y2M9D6P1XGA";
const PROPERTY: &str = "proob/properties/01K8V5NQ4A0F3R7Y2M9D6P1XGA.toml";
const CODE: &str = "interval/interval.go";
const INTRODUCED: [&str; 6] = [
    "proob/config.toml",
    PROPERTY,
    "interval/interval_test.go",
    "interval/gen_test.go",
    GATE_WORKFLOW,
    EVIDENCE_WORKFLOW,
];

pub const STEPS: [(Expect, Step); 3] = [
    (Expect::status("a push run checks the Go property", "Checked (tested, strength pending)", Unknown), pushed),
    (Expect::status("a scheduled run measures no strength", "Checked (tested, strength pending)", Unknown), scheduled),
    (
        Expect::blocks("a PR that breaks the Go code", "Broken", Violated).because("counterexample on this PR"),
        breaking_pr,
    ),
];

pub fn run(ctx: &Ctx, log: &Log) -> Fallible<Vec<String>> {
    let mut world = World::new(ctx)?;
    declared(&mut world)?;
    run_steps("go", log, &mut world, &STEPS)
}

/// The code on main, then alice's PR #1 with the property, merged with bob's approval.
fn declared(w: &mut World) -> Fallible<()> {
    w.repo.commit("start", &ALICE, NOW - 20 * DAY)?;
    w.repo.checkout(&["-b", "declare"])?;
    copy_tree(&w.ctx.root.join("tests/fixtures/go-repo"), &w.repo.dir)?;
    w.repo.write(GATE_WORKFLOW, GATE_YML)?;
    w.repo.write(EVIDENCE_WORKFLOW, EVIDENCE_YML)?;
    w.repo.commit("declare: merging loses nothing", &ALICE, NOW - 10 * DAY)?;
    let parent = w.repo.rev("main")?;
    let sha = merge(w, "declare")?;
    w.github.merged_pr(1, &ALICE, &sha, &parent, &INTRODUCED).review(1, 101, &BOB, &sha);
    publish_blobs(w, &sha, &INTRODUCED)
}

fn pushed(w: &mut World) -> Fallible<Observed> {
    w.evidence_run(&Event::push(&w.repo.rev("main")?, NOW - 5 * DAY), 201)?;
    observe(&w.status()?, A)
}

fn scheduled(w: &mut World) -> Fallible<Observed> {
    w.evidence_run(&Event::schedule(&w.repo.rev("main")?, NOW - 4 * DAY), 202)?;
    observe(&w.status()?, A)
}

fn breaking_pr(w: &mut World) -> Fallible<Observed> {
    let base = w.repo.rev("main")?;
    w.repo.checkout(&["-b", "break"])?;
    let code = w.repo.read(CODE)?;
    w.repo.write(CODE, &code.replace("max(out[last].Hi, next.Hi)", "next.Hi"))?;
    let head = w.repo.commit("Merge: keep the later end", &ALICE, NOW - 3 * DAY - 3600)?;
    w.github.open_pr(2, &ALICE, &head, &base, &[CODE]);
    let (judge, _) = w.workflow_run(&Event::pull_request(2, &base, &head, NOW - 3 * DAY), 203)?;
    observe(&judge, A)
}
