---
name: falsify
description: Give one property, approved or still only proposed, a check that proob itself runs and records. The road is short for one rule: when a fitting test exists, label it, run two commands and read the result; else write one property-based test (Hypothesis for Python, proptest for Rust, rapid for Go) first. A label alone, or a test you ran yourself, is no result. A kind = "proof" Rust property gets a Kani harness with its bounds traced to the statement, a kind = "model" property an invariant of a TLA+ spec of the design the code implements. Ends in a PR whose merge approves the check. Use when a property reads "Not checked (no check bound)", when the user asks to write, bind, or falsify a property test, or as the step after /proob:declare, before or after its pull request merges. A check never approves a property: a proposal stays Proposed whatever the result.
argument-hint: "[id ...|all]"
allowed-tools: Read Grep Glob
---

# /proob:falsify

Arguments: `$ARGUMENTS` (one or more property ids, or `all`; nothing means every property no check binds).

You write the check; the binary runs it; the team approves it. You never approve anything, never
flip a status, and never make a check pass by weakening it or by editing the property it binds.
The one edit you may make to a property file is a Kani fallback's `kind` (`kani.md`, step 5K).

The binary is `"${CLAUDE_PLUGIN_ROOT}/scripts/proob"` (a shim that honours `PROOB_BIN`). Call it
that way in every command below; if it prints a line starting `proob:` and exits 1, stop and show
the human that line. Every result from this session is a local run: proob's own text calls it
"local run, unverified (not evidence)", and so do you.

Take one property all the way to a recorded run (steps 1 to 5) before the next one. When money or
time is short, do fewer properties, never fewer steps: a label alone checks nothing, and a test
you ran yourself is not a run proob recorded.

## 1. Select the properties

```
"${CLAUDE_PLUGIN_ROOT}/scripts/proob" validate
"${CLAUDE_PLUGIN_ROOT}/scripts/proob" hash <id> --json
```

- When you come straight from declare's step 5, both are done for this id: do not run
  them again.
- `validate` must pass before you start; a problem it names is the human's to fix unless it is a
  token you wrote in this session.
- `binding_hash: null` and an empty `binding_files` mean no check binds the property.
- With no argument or `all`, first run `status --json`: it lists every property under
  `.properties[]` (`id`, `path`, `title`, `kind`, `word`, `reason`). Take every property with
  `binding_hash: null` whose `kind` is absent or `"test"`. Rows carry a derived `status` only when
  GitHub was reachable; offline they read `Not checked` with reason `no GitHub token` and
  `status: null`, which says nothing about bindings.
- `kind = "proof"`: read `kani.md` in this directory now. `kind = "model"`: read `tla.md`. Each says
  which of them get a check here, and takes the place of step 3. Kani is Rust only: never write a
  harness, or claim a proof, for Python or Go.
- An explicit id that is already bound gets no second test: skip to step 4 and run its check. When
  you wrote its label yourself in this session, read the test against step 3 first.
- If `proob/config.toml` lists no adapter for the repo's language, every property renders
  `Not checked (no adapter)`; say so and stop. Do not fake a check in another language. Only a
  `kind = "model"` property with a tla adapter goes on.

## 2. Read before writing

For each property, read in this order: the property file (statement, scope, rationale, kind);
`scope_files` from `hash --json` and the source they name; the tests that already sit next to the
scoped module (layout, naming, shared strategy helpers such as `tests/common/mod.rs`); the adapter
block of `proob/config.toml` (`language`, `root`). A statement is one plain sentence; your test is
its translation, so understand the code's actual domain (types, ranges, invariants the callers rely
on) before choosing generators.

## 3. Label a test that fits, or write one

### A test that exists already

The test is often there before the rule. Look for one beside the scoped code. Read it, and use it
only when all of this is true:

- It calls the code in the scope, and one violation of the statement would make it fail.
- It says what the statement says and nothing weaker, for every input the statement speaks of.
- It generates its inputs. A test of fixed examples is no property test yet.
- It carries no other label, no skip marker and no fixed seed. In Python it is a function of the
  module, not a method of a class, and sets no `max_examples` below 256: that ends as `errored`.

Where it falls short, make the test stronger (wider inputs, a stricter assertion, the setting
removed) or write a new one beside it; never narrow the statement to what the test does. Then put
the label on the line above it, as the first rule below says, and go to step 4. In your report, say
which assertion states the rule and which inputs it generates.

### A new test

For a new test, read `conventions.md` in this directory for the exact binding convention and an
example; for Rust also `rust.md`, for Go also `go.md`. The rules that hold in every language:

- One property, one test, one token: the line `// proob:<ULID>` (Rust, Go) or `# proob:<ULID>`
  (Python) directly above the test's attributes, decorators or `func` line, holding that id and nothing else.
- The test encodes the statement and nothing weaker. If the statement says "never", the assertion
  must fail on one violation; if it quantifies over a domain, the generators cover that domain
  (negative numbers, empty collections, equal bounds, the full range the types admit) rather than
  the comfortable middle of it.
- The test reads the code in its scope. A test that cannot fail when the scoped code is wrong is
  vacuous; verify will score it `killed 0` and the property will never leave
  `Checked (tested, strength pending)`.
- No seed, no case count, no `ProptestConfig`, no `@settings(max_examples=…)`, no `derandomize`,
  no `rapid.checks`, no `#[ignore]`, no skip marker. proob passes the seed and at least 256 cases to the runner itself. A
  count you hard-code sets how long every gate run takes, and a hard-coded seed always tries the
  same inputs.
- Place it where the team places tests of that module (the same `tests/` crate or `#[cfg(test)]`
  module, the same pytest package, the same Go package), reusing their strategy helpers. Do not create a new test
  layout for proob.
- Assertion messages name the inputs and the observed value, so the shrunk witness reads on its
  own.

## 4. Run it

```
"${CLAUDE_PLUGIN_ROOT}/scripts/proob" validate
"${CLAUDE_PLUGIN_ROOT}/scripts/proob" run check <id> --json --record
```

`validate` catches a malformed or misplaced token (`binding token … is not proob:<ULID>`, `names
no property`, `is already bound at`); fix the token, not the property. `run check` compiles and
runs the one bound test through the language runner with the adapter's seed, at the test's own
case count and at least 256, prints one JSON line, and with `--record` appends the same line to
`proob/.cache/results/results.jsonl` (an untracked file). Keep the line verbatim; quote from it
rather than retyping numbers. Exit codes: 0 passed; 1 counterexample; 2 errored or usage. "the
scope matches no tracked file" means git does not track the scoped code yet: `git add` it and run
again.

The result that counts is the one `run check` gives from `proob/config.toml` as it will be
committed: the gate and the evidence run replay that and nothing else. When a Rust check does not
compile, or is not found, for lack of a cargo feature, `rust.md` names the one setting to add.
Never run the check in a scratch copy, or with flags of your own, and report that as its result.

After the run, `validate` again: this step is done when it counts no check without a current
recorded run. An edit to a check's `binding_files`, such as its test file or a `conftest.py` above
it, puts the run out of date: run that id again and report the new run. To avoid it, finish the
edits first, or put the next test in a file outside them, where the team's layout allows.

## 5. Report the outcome, in proob's words

Quote the JSON `outcome` and `replay` fields. The wording per `outcome.result`:

- `no_counterexample`: "passed locally (seed `replay.seed`, `outcome.budget` cases): unverified
  until the default-branch run". When `outcome.budget` is absent, write "no case count". When it
  is 0, write "passed locally, fixed examples only": the test generated no inputs, so it is no
  property test yet, and there is no `replay`.
  Not "holds", not "verified", not "proven". A local pass is a reason to open the PR, nothing more.
- `counterexample`: give `outcome.witness` and `replay.seed` verbatim, the replay command
  `proob run check <id> --seed <seed> --budget <replay.cases>` (no `--budget` when `replay.cases` is
  absent; without a `replay`, the test generated no inputs, so give the command with no seed), and exactly two exits for the human: fix the code, or amend
  the statement as a new PR to the property file, which re-enters review. That ends the work on this property, not the run. You do not
  pick an exit, do not edit the code or the property file, do not loosen the generators or the
  assertion, and do not add `#[ignore]`. Until an exit is taken the gate will show this property as
  `Broken (counterexample on this PR)` on any PR that carries the binding.
  Then say, in one plain sentence, whether the input is one the code meets in real use. When it
  only fails on an extreme input (a timestamp near 2^53, an infinity or NaN, a megabyte-long
  string, a count no caller can reach), say "fails only on an extreme input" and name the
  realistic range the callers or the docs imply; the human decides whether that range belongs in
  the statement. Do not narrow the generator yourself: an unexpected input is exactly what a
  property test is for.
- `errored`: quote `outcome.reason`. A missing tool, a wrong toolchain, or a test that did not
  compile is an environment or syntax problem you may fix; the test's strength is not. A reason
  that begins "not tested: …" means the test ran and tried nothing (a skip, `#[ignore]`, an early
  return, an empty table): never report it as a pass; make the test generate inputs.

Next command, after a counterexample too, while there is time and money: `/proob:falsify <id>` for
the next property without a check, or `/proob:declare` when the user asked for more rules. After
the last one, step 6. Your final report lists every open counterexample first, each with its two
exits.

## 6. Open the pull request

In shadow (the file `.proob-shadow` exists at the root): skip branch, commit, push, and PR; print
nothing about reviewers; the files stay in shadow.

Otherwise read `pull-request.md` in this directory and follow it. The next command is
`/proob:verify <id>`: it measures whether the check can fail.

## Words

Verdicts are only: Holds, Checked, Not checked, Re-approve, Broken, Proposed, Waived until d, with
modifiers in parentheses (`Checked (tested, strength pending)`, `Not checked (no check bound)`). A
property you bound today is `Not checked` until the PR merges with an eligible review and the
default-branch run produces evidence, then `Checked (tested, strength pending)` until a score run
shows the test can fail, then `Checked (tested)`. That is as far as a test goes: it samples inputs
and cannot prove, so `tested` is not a defect. `Holds` is the proof route's word, earned by a proof
or a model on the default branch, never yours for a local run.

## Never

- Edit a file under `proob/properties/`, except a fallback's `kind` (`kani.md`, step 5K), or write a waiver.
- Weaken a test, narrow a generator, or skip a case to turn a counterexample into a pass.
- Hard-code a seed, a case count, or a settings profile in a bound test.
- Bind one property to two tests, or two properties to one test.
- Report a check's result from a scratch copy or from cargo flags the committed config does not
  set, or change anything in `proob/config.toml` but an adapter's `features`.
- Say a property holds, is proved, is verified, or is approved because of anything that ran
  here.
