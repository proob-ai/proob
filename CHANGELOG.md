# Changelog

All notable changes to proob are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions follow
[Semantic Versioning](https://semver.org/). The `v0` tag moves to the latest
release; customer workflows pin the Action to a full commit SHA with the
version as a comment.

## Unreleased

### Added

- `proob run check <file>.trace.toml --journals <dir>` checks recorded runs of
  your system against a TLA+ spec. It says whether the design allows the
  recorded events in their order, and if not, names the first one that does not
  fit and what the design allowed there. It reads JSON lines, and every check
  names a known-bad recording it must reject. The result is local, not evidence.
  See `examples/queue-trace`.
- `proob shadow open --uncommitted` puts what you are editing in the private
  copy: your last commit plus your uncommitted changes and your untracked files.
  Files git ignores, and changes inside submodules or nested repositories, are
  not included. The report, `status` and each run then say `HEAD + uncommitted
  changes`, and `report.json` has a new field, `checked_tree`. Such a result
  never counts for a commit: results do not carry over to or from it, and
  `proob shadow adopt` refuses until you commit. Without the flag the private
  copy still holds your last commit only.

- `proob run score` names the mutants a check let through: file, line, function
  or TLA+ action, and edit, at most 20, with a count for each function, and the
  functions whose mutants it did not run. `--json` adds `mutants`, a list of
  every mutant in scope and its result. Paths start at the repository's root,
  whatever the adapter's `root`. What `--record` writes, and evidence, are
  unchanged.
- `proob run score` says in words whether the check can fail, and warns when it
  killed nothing, killed fewer than `kill_floor`, or had no mutant that built.
- `proob run check` prints the command that scores a passing check with no
  current score, or says that its last score could not run. `run check --all`
  says how many there are.

### Changed

- Scoring a TLA+ property runs its spec mutants side by side, each still in a
  TLC of its own with one worker and a fixed fingerprint and seed. By default
  half the CPUs, and no more than fit in one memory budget together; the
  adapter's `jobs` setting, refused before, sets another number. The counts are
  those of a sequential run: a mutant that runs out of time or memory beside
  others runs again alone.
- `proob check --results` ignores a result that names a commit other than the
  one checked, and says so, as the Action already did.
- **The gate blocks a pull request that changes an approved plan and its code
  together.** Before, such a property read `Re-approve`, which only warns, so
  code that did not fit the plan could come with a plan bent to fit it. The plan
  is the property file, a setting in `proob/config.toml`, and the check: the
  labelled test or proof and what it names itself. The code is what the `scope`
  matches, before or after the change. An approval in the same pull request does
  not lift the block. **This can newly block honest work**, also in open pull
  requests:

  | What you did in one pull request | What to do |
  |---|---|
  | Edited a rule, its check or a setting in `proob/config.toml`, and the code | Move the plan change to its own pull request, merge it, then update the branch. |
  | Moved or renamed covered code, and the `scope` with it | Merge a `scope` with both paths first, then move the code. |
  | Changed what the code must do, so that the new check fails on the old code | Merge a waiver with the new wording first, then the new check, then the code, then take the waiver out. |

  Any other edit to a file the approval covers, such as another test beside the
  check, reads `Re-approve` and does not block, as before. So does an edit to a
  Verus proof, which proob cannot tell from its code; a note says so. A check
  that could not be compared, for example because the base has a manifest that
  does not parse, counts as changed and blocks. Rules that are new in
  the pull request, or that nobody ever approved, are not blocked. There is no
  setting to turn this off. See the [guide](docs/guide.md#team-use).
- `/proob:declare` proposes what looks broken first. Up to two of its proposals
  are now rules the code already seems to break, each with the input and the
  result it gives. Before, such a rule could fall off the list when five others
  ranked higher, without being mentioned. Expect more failing checks on the
  first day; when a document, an example or a test shows the behaviour, the
  proposal names the place, so you can reject it if it is intended.
- `proob validate` says how many labelled checks have no recorded run on this
  machine as they are now, and prints the command that runs and records them.
  Before, it said only "ok" once every property had a label, although a label
  alone checks nothing. The first line has the number too: `proob validate: ok
  (6 property files; 5 checks without a current recorded run)`. Without such
  checks it is as before. A check whose latest run errored, for example because
  pytest is missing, counts too, also after an earlier pass, until a retry gives
  a result. A counterexample is a result. This is a hint: the exit code and
  `--json` stay as they were.
- `/proob:declare` names `/proob:falsify` as the next step, and
  `/proob:falsify` says that it also takes properties nobody has approved yet.
  It always did. A check approves nothing: a proposal stays `Proposed`.
- `/proob:declare` and `/proob:falsify` take one rule all the way to a recorded
  check before the next one, and write the pull request last. With little time
  or money they do fewer rules, not fewer steps. If you ask only for proposals,
  you still get only proposals. A counterexample ends the work on its rule, not
  the run: it is reported, and the agent goes on. `/proob:falsify` now uses a
  test you already have when it fits the rule: it reads the test against the
  statement, labels it, and lets proob run it. Before its report,
  `/proob:declare` runs again the checks whose recorded run is out of date, or
  says how many there are. What only some runs need (Kani, TLA+, Rust and Go
  details, the pull request) moved to files read only then.

- `proob run check <id>` and `proob run score <id>` go on when another label or
  rule file cannot be read, such as a TLA+ spec you have not finished. They
  print each problem as a warning, with its file and line. They still stop when
  the problem may be about that property, for example when the file with the
  problem contains its id. They now also stop when two rule files have that id;
  before, the first one was used. `run check --all`, `check`, `status`, `hash`
  and the Action stop at any such problem, as before.
- `proob validate` lists every label it cannot read. Before, it stopped at the
  first one in each language, and did not report a property bound in two
  languages at all. A rule file that is not UTF-8 is now one problem in the
  list; before, it ended the command.

- A Rust score whose per-mutant results do not match cargo-mutants' own counts,
  or name a result proob does not know, is an error that gives those counts.
- In the shadow's `report.json`, `strength` has the new state
  `none_killed_with_timeouts` (`mutants`, `timeout`) and new fields:
  `survived` and `kill_floor` on `can_fail`, `timeout` on
  `none_killed_in_sample`, `unviable` and `unsampled` on `nothing_to_mutate`.

### Fixed

- A score recorded after a failing check no longer hides the failure in
  `proob check --results` and the gate, and a score alone no longer counts as
  the missing check result.
- Rust and Python generator aborts (`proptest`'s `Test aborted: ...` such as
  too many global or local rejects from `prop_assume!` or `prop_filter`, and
  Hypothesis's `FailedHealthCheck` and `Unsatisfiable` without a failing
  example) now report `errored` (exit 2) instead of `counterexample` (exit 1),
  matching Go `rapid`. Genuine property failures with a failing input still
  report `counterexample`.
- A TLC trace too long for the witness now keeps the steps that lead into the
  violation: the first state, a line counting the states left out, and as many
  of the last states as fit. It used to fill up from the start and keep only
  the last state of the end, so the step that broke the rule was often missing.
  It also no longer says that TLC's raw output has the full trace: proob does
  not keep that output.
- `proob shadow report` no longer says "test cannot fail" when mutants timed
  out: a timeout is no verdict, so it says "not shown able to fail". It also no
  longer counts a score of code that changed since.
- `proob run check` now says how to recover when a property's scope matches no
  tracked file: stage only intended new files, or correct the scope or ignore
  rule. It warns not to force-add an ignored file solely for proob.
- `/proob:sense` saves its picture again. It ran in Claude Code's read-only
  Explore agent, which may not create files, so it printed the picture and left
  the saving to you. It now runs in an agent that can write that one file; the
  tools that edit files or start other agents stay blocked, and it tells you if
  anything else in the working tree changed meanwhile. Its answer also says
  where the plugin's `proob` is, because a plain `proob` is usually not on PATH.
- A TLA+ `.cfg` whose constants contain a quoted keyword, such as
  `Words = {"NEXT"}`, is read correctly. Before, proob cut the string in two.
- One source file that is not UTF-8 no longer stops proob for the whole
  repository. `proob validate` and `proob run check` ended with "stream did not
  contain valid UTF-8" when, say, a single test file declared
  `coding: windows-1251`. proob now finds labels in such files too, and any
  changed byte still changes the binding hash. One case stays an error: a
  Shift-JIS, GBK or Big5 file where proob cannot tell where a string ends, and
  so which labels count. Save that file as UTF-8.
- A label on the first line of a file that starts with a byte order mark is
  found. Before, it was ignored without a message.
- A `tox.ini`, `setup.cfg` or `pyproject.toml` with pytest settings that is not
  UTF-8 now counts as part of the check, so a change to it is noticed.
- A change to `pytest.toml` or `.pytest.toml` (pytest 9) now changes the binding
  hash, and `proob run score` uses those files. Before, a new `addopts` there
  could change what a check runs while its approval stayed valid. The same goes
  for a second pytest configuration that only some pytest versions read, and for
  a `tox.ini` or `setup.cfg` with a comment behind the section header. **You must
  approve again** the Python properties whose tests use such a file.
- For a Python project below the repository root, a pytest configuration above
  the project, and each `conftest.py` from there down, now counts as part of the
  check when pytest uses it. **You must approve again** the properties of such a
  project if it has no pytest configuration of its own.
- A `.hypothesis` folder, which any plain pytest run with a Hypothesis test
  leaves behind, no longer stops `proob run check` in a project that treats
  warnings as errors and sets `norecursedirs` itself.
- A symbolic link that points to nothing no longer stops `proob run score` for
  Python, Verus and Kani properties. The copy the score works in leaves it out.
- `proob run score` gives the true reason when a Python property is not scored.
  When the sampled mutants all miss the code the test runs, it says so, with how
  many were sampled and how many exist, and that `max_mutants` raises the sample.
  When the test runs none of the mutated code, it names the possible causes and
  what to change. Before, both had one message, which was wrong for the first.
- `proob validate` also reports malformed labels in text files that are not
  UTF-8. Before, it skipped those files.
- A TLA+ check no longer passes when TLC warns that it can miss a violation. It
  is errored, and says what to change, in three cases: a liveness property, such
  as `<>done`, whose `.cfg` has a `CONSTRAINT` or `ACTION_CONSTRAINT`; one whose
  `.cfg` has `SYMMETRY`; and a spec `[][Next]_vars` whose `vars` does not list
  every variable. Before, a false property could pass in each. An invariant
  under a constraint passes as before. **A TLA+ property that passed until now
  can be errored**; the edit that fixes it needs a new approval.
- A Verus check no longer passes when an attribute macro replaces the labelled
  function. A macro on the function, or on an `impl` or `mod` around it, could
  hide it from Verus and add a correct one with the same name at the same source
  position, and proob took that proof for the labelled one. The check is now
  errored and names the macro, for any macro that is not Rust's or Verus's own.
  **A proof under another macro, such as `#[tracing::instrument]`, is errored
  too**, also in a `cfg_attr` whose condition is off: take the function out of
  the macro, and put instrumentation on a wrapper that calls it.
- `proob shadow open` no longer says the Python environment is set up when it
  left out something the project declares. It now names each extra and
  dependency group in `pyproject.toml` that it did not install, with the command
  that installs it. Before, the next check failed with `ModuleNotFoundError`.

## v0.2.6 (2026-12-25)

Upgrade from v0.2.5 if you rely on the gate with Kani or Verus: it can pass
broken code there. A setting in `Cargo.toml` could switch off part of a Kani
check, another proof of the same name could run instead of the labelled one, and
a change to a helper crate that a Verus proof trusts could go unchecked.

**Go is new, with limits.** proob checks Go properties written with rapid
v1.3.0 or later. It cannot measure yet whether a Go test is able to fail, so a
Go property reads `Checked (tested, strength pending)` at best and never
`Holds`. testify suites and native fuzzing are not supported, and a check covers
one operating system, processor and set of build tags. The
[guide](docs/guide.md#limits) has the full list.

### Upgrading from v0.2.5

1. Change the four `uses: proob-ai/proob@…` lines to the new commit: two in
   `.github/workflows/proob-gate.yml`, two in
   `.github/workflows/proob-evidence.yml`. Nothing else in the two files changes.

   ```yaml
           uses: proob-ai/proob@<commit> # v0.2.6
   ```

   This command prints the commit:

   ```sh
   git ls-remote https://github.com/proob-ai/proob 'refs/tags/v0.2.6^{}'
   ```

2. Everyone who uses the plugin runs these two commands and restarts Claude
   Code:

   ```sh
   claude plugin marketplace update proob
   claude plugin update proob@proob
   ```

3. Merge the pull request the way you approve other changes to `proob/`, and
   update the branch of every open pull request. As with v0.2.5, statuses read
   `Re-approve (workflow amended)` until the merge and `strength pending` until
   the next nightly run.

4. Add Go only after that: v0.2.5 cannot read a `proob/config.toml` that lists a
   Go project.

From v0.2.4, make the edits under v0.2.5, "How to upgrade", as well, and pin
v0.2.6 instead.

### What can newly block

These can happen in a project where nobody did anything wrong.

| What you see | What to do |
|---|---|
| A Kani check is errored and names a table and a key of `Cargo.toml` | Remove the key. Cargo features go in `features` on the kani adapter in `proob/config.toml`. A harness that needs `cbmc-args`, `loop-contracts`, `function-contracts` or `stubbing` cannot back a proof: bind a test instead. |
| A Kani or Verus check is errored and names two places | Another proof of the same name ran. Rename one, or move the label to the one that is built. |
| A Kani check is errored because something else starts on the lines from the label to its `fn` | Put each item on lines of its own, as rustfmt does. |
| A Kani check says `harness not found` | The crate that holds the label does not build the harness. Move it to one that does. |
| A Verus crate is errored because of its workspace or a `[replace]` | Follow the message, or use `[patch]` instead of `[replace]`. |
| `not tested: the test generated no inputs` | The Rust test ended before proptest tried anything. Run it where it generates inputs, or let it fail instead of returning early. |
| A label is refused because the test below it is commented out | Remove the label with its test, or move it to the test that checks the rule. |
| A property in a Rust project with `b'"'`, `b'{'` or `b'}'` has a check for the first time, and it fails | proob did not see that check before. Fix the code or the check. |
| proob refuses `scheduled_cases = 0` in `proob/config.toml` | Set it to 1 or more. |
| `proob validate` refuses an empty title, statement or rationale | Fill it in. |

### Who needs a new approval

Most properties keep their approval. One new approval is needed for

- a property proved with Verus, if a verified crate it uses reaches another one
  by path in one of the ways listed under Security;
- a property in Rust, Kani or Verus whose check proob now finds to be made of
  other files, because of a byte literal such as `b'"'` or `b'{'`.

Until then such a property reads `Re-approve`, which warns and does not block.

The details are in the entries below.

### Security

- **Kani: a setting in `Cargo.toml` could switch off part of the check.** Kani
  reads `[package.metadata.kani]`, `[workspace.metadata.kani]` and `[kani]` from
  the manifest at the kani adapter's root, and proob never looked there. With
  `no-unwinding-checks`, a loop cut short passed; with
  `no-assertion-reach-checks`, a harness whose assertions never run passed; with
  `stubbing`, a stand-in for the code was proved. Once such a setting was
  approved, later broken code passed without a word. A Kani check or score under
  a setting that can weaken it is now errored, which blocks, and names the table
  and the key. Allowed are the flags `default-unwind`, `extra-pointer-checks`,
  `fail-fast`, `harness-timeout`, `tests` and `solver` (one Kani knows by name),
  and the unstable features `async-lib`, `concrete-playback`, `float-lib`,
  `ghost-state`, `mem-predicates`, `quantifiers`, `uninit-checks`,
  `unstable-options` and `valid-value-checks`. Any other key blocks, so an honest
  project can newly block: remove the key, and put cargo features in `features`
  on the kani adapter in `proob/config.toml`. `cbmc-args` and
  `no-assert-overrides` are refused too. A harness that needs one of those, or
  `loop-contracts`, `function-contracts` or `stubbing`, cannot back a proof in
  proob; bind a test instead. No approval is reopened.
- **Kani and Verus: another proof of the same name stood in for the labelled
  one.** Both tools pick a proof by name. When the labelled harness or function
  was not compiled (behind a `cfg` that is off, or replaced by a second `mod`
  line with another `path`), another one of that name ran instead, and its pass
  counted: broken code passed. For Verus a function whose name only contains the
  labelled one (`clamp_wide` for `clamp`) could stand in too. proob now compares
  the place of what ran with the place of the label. If they differ, or proob
  cannot tell, the check is errored and blocks, and names both places: rename
  one of the two, or move the label to the one that is built. A pair behind
  opposite `cfg`s stays green while the label is on the built one.

  A Kani run now builds only the crate the label is in, the library or one
  binary. Before, a harness of the same name in `tests/` or `src/main.rs` could
  stand in, or the labelled file itself, built there around other code. If the
  label's own crate does not build it, the check says `harness not found`.

  Kani gives a line and no column, so nothing else may start on the lines from
  the label to its `fn`: a second item there is errored too. Put each on lines of
  its own, as rustfmt does.

  This rests on the refused Kani settings above: proob now passes
  `-Z unstable-options`, with which Kani takes more settings from `Cargo.toml`.

  Labelling one of several Verus methods of the same name no longer fails with
  "more than one match found". Its score still does, so such a property cannot
  reach `Holds` yet.
- **Rust, Kani and Verus: a byte literal could hide a label.** proob read the
  quote in `b'"'` as the start of a string, and the brace in `b'{'` or `b'}'` as
  code. After a quote, labels and `mod` lines could go unseen, so a check there
  never ran, and a label written inside a later string could count. After a
  brace, a check could get the wrong module name, and a file the wrong place in
  the tree. In a project that has such a literal, a property can newly have a
  check, which blocks if it fails, or lose one that sat in a string. A binding
  whose files were found wrongly covers more files or fewer now, and needs one
  new approval. No other approval is reopened.
- **Verus: a change to a helper crate the proof trusts did not run the check.**
  This happened when a verified crate the proof reaches by path was
  - listed under `[target.<…>.dependencies]`;
  - at a path that goes up with `..`, as in `path = "../helper"`, in any table;
  - listed with `workspace = true` when the adapter's root is below the
    workspace's, or in another workspace;
  - named by a `[patch]` in the workspace's `Cargo.toml`, or in the crate's own
    when no workspace has it;
  - reached through a crate that is not verified.

  A false lemma added there reached the default branch with no request to
  re-approve, and later let broken code pass. Such a change now runs the check
  and asks for re-approval. If a verified crate has a dependency of one of these
  kinds, itself or through another one, each property its proofs carry needs one
  new approval after upgrading, because the files that approval covers changed.
  Other bindings keep theirs. A `workspace = true` whose workspace proob cannot
  find is now an error instead of being skipped, and so is a `[replace]` with a
  path: use `[patch]`. With one workspace inside another, or below a package that
  names another in `package.workspace`, a verified crate that the nearest one
  does not list is an error too, because cargo may take the other one; the
  message says how to settle it. The guide lists what is still not watched.

### Added

- Go: `proob run check`, the gate and the evidence run check properties written
  with [rapid](https://pgregory.net/rapid) v1.3.0 or later. A `// proob:<ULID>`
  line above a `func TestXxx(t *testing.T)` binds it; `proob init` finds
  `go.mod` and `go.work`, and `--project go:<dir>` names a project below the
  root. Only a pass of exactly the labelled test counts: one that was skipped,
  left out by a build tag, or did not run is errored. The approval covers the
  test's file and the test files beside it that can change what it does, so an
  edit to an unrelated test asks for no new approval. A counterexample shows
  what the test logged, not what the program itself printed, and Go test files
  are not listed as new code without a property. proob does not measure
  yet whether a Go test can fail, so a Go property reads `Checked (tested,
  strength pending)` at best, and `proob run score` says so.
- `proob run check --all` checks every property with one command, for a git hook
  or a CI job without GitHub's gate. It goes on after a failure and names each
  property with its result. It ends with 0 only when every property has a check
  that passed, with 1 when one failed, and otherwise with 2: a check errored or
  tried nothing, a property has none, or there was nothing to run. `--kind
  test`, `proof` or `model` narrows the run, and `--json` prints one document.
- `proob new` writes an empty property file with a fresh id, to fill in by hand.
- The guide says how to use proob without Claude Code: installing the program
  alone with a pinned version and a checked checksum, a complete first rule for
  Rust, Python and Go, and a git hook.

### Changed

- **A test that tried nothing is not a pass.** A Rust or Go test that calls
  proptest or rapid itself, but ends before any input is generated, passed
  before. An example is a test that returns early because `DB_URL` is not set.
  It is now errored with `not tested: the test generated no inputs`, and blocks
  a pull request that touches its rule. After the upgrade, such a check can
  turn a green pull request red: run it where it generates inputs, or let it
  fail instead of returning early. A plain test that generates no inputs stays
  a pass. The guide lists what proob cannot see.
- **The words for a result say what ran.** "This PR" says `passed 256 inputs`
  (before: `passed 256 examples`), `passed, fixed examples only`, or
  `not tested: …` with the cause, for a test that was skipped, is marked
  `#[ignore]` or generated no inputs. The status of such a row is
  `Not checked` instead of `Broken`; it blocks as before. `proob run check`
  uses the same words, and prints no seed for a test that generates no inputs.
- A result record of a test that generates no inputs has `"budget": 0` and no
  `replay`. v0.2.5 can read it and shows `passed 0 examples`; it shows a check
  that is not tested as `runner error`. A record from v0.2.5 without a count
  reads `passed, input count unknown`.
- `proob validate` refuses a property file whose title, statement or rationale
  is empty. It also names the properties without a check; that alone still ends
  with 0.
- `proob init` no longer writes the two GitHub workflows when `origin` is on a
  server that is not GitHub, where they could never run, and says so. It also
  says what `.claude/settings.json` is for and that it can be left out, how to
  name a project below the root, and what to do next without Claude Code.
- Run below the root of a repository, proob names the directory that has
  `proob/`, or the root to run `proob init` in, instead of offering a second
  setup where you are.
- A result ends with the whole command that replays it, such as
  `replay with proob run check <id> --seed 7 --budget 256`, with `--shadow` or
  `--repo` when you gave them. Before, it named only the arguments.
- When `proob init` finds no project, it names the files it looks for in each
  language and how to name a project below the root. It still writes its files.
  `proob doctor` says the same instead of "run `proob init`", and `--json` has
  it as `advice`.

### Fixed

- **A commented-out test no longer hands its label to the next test.** With
  the label left above it, `proob` ran the next test and reported that result
  for the rule. In every language, a label is now refused when a comment
  between it and its test declares another test, and the message names both.
  Remove the label together with its test, or move it to the test that checks
  the rule. Other comments, blank lines and an old version of the same test
  may stay. A deleted test that leaves only its label behind is not noticed.
- **A run of no cases is refused.** `proob run check --budget 0` passed with
  "no counterexample in 0 cases"; it is now a usage error, and
  `scheduled_cases = 0` in `proob/config.toml` is refused.
- **`proob init` says what a kept file lacks for a project at the root.** When
  `Cargo.toml`, `requirements.txt` or `go.mod` came after the first
  `proob init`, a second one kept the config and printed nothing to add. It now
  prints the adapter block and the workflow steps, as for `--project`, and
  `proob doctor` prints the block. A config that proob cannot read is now an
  error of `proob init`.
- The README no longer says that proob found 14 of 15 known bugs "with no hint
  that anything was wrong". The agent was not told about the bug, but its
  working folder was named after it, and a list of the bugs was probably within
  its reach. The counts stay as measured; without these hints they might be
  lower. The benchmark page, its method and the reports for v0.0.1, v0.1.0-rc1
  and v0.1.0 say so too.

## v0.2.5 (2026-12-25)

Upgrade from v0.2.4 if your team relies on the `proob gate` check. v0.2.4 can
pass where it should not:

- **The gate.** It could end green or be skipped, which GitHub counts as
  passed. This happened when the job that runs the checks failed, when a check
  left no result, when a pull request removed a check or edited its property,
  and when GitHub could not be read.
- **Too few cases.** A test that asks for more than 256 cases could run only
  256, so a bug that shows later was missed.
- **Approvals from the wrong repository.** On your machine, with `origin` on
  another server, `proob status` and `proob check` could read the approvals of a
  GitHub repository that only has the same name.

More fixes to the gate follow in v0.2.6.

### How to upgrade

**A new version of the Action does not change the workflow files you already
have.** Make these edits by hand, all in one pull request. They are for the
files that `proob init` of v0.2.4 wrote.

**1. Pin the new version in both workflow files.** There are four
`uses: proob-ai/proob@…` lines: two in `.github/workflows/proob-gate.yml` and two
in `.github/workflows/proob-evidence.yml`. Change all four to

```yaml
        uses: proob-ai/proob@<commit> # v0.2.5
```

This command prints the commit:

```sh
git ls-remote https://github.com/proob-ai/proob 'refs/tags/v0.2.5^{}'
```

`proob-evidence.yml` needs nothing else.

**2. Edit your gate workflow**, `.github/workflows/proob-gate.yml`, in three
places.

Replace

```yaml
on:
  pull_request:
```

with the lines below, where `main` is your default branch:

```yaml
on:
  pull_request:
    types: [opened, synchronize, reopened, edited]
    branches: [main]
```

In the `judge` job, add the second of these lines below the first:

```yaml
    needs: execute
    if: always()
```

In the `judge` job, make this the first entry under `steps:`:

```yaml
      - name: Stop if the checks did not finish
        if: always() && needs.execute.result != 'success'
        env:
          EXECUTE_RESULT: ${{ needs.execute.result }}
        run: |
          message="this pull request was not judged: the proob execute job ended as '$EXECUTE_RESULT', so its results are missing. Open that job's log, fix what stopped it, then re-run all jobs."
          echo "::error title=proob gate::$message"
          echo "## proob gate: $message" >> "$GITHUB_STEP_SUMMARY"
          exit 1
```

Everything else that v0.2.5 writes differently is a comment or the name of a
step.

**3. Update the `proob` command at the same time.** v0.2.4 stops with an error
when it reads a v0.2.5 record that has no case count. Everyone who uses the
plugin runs these two commands and restarts Claude Code:

```sh
claude plugin marketplace update proob
claude plugin update proob@proob
```

**4. Merge the pull request the way you approve other changes to `proob/`.** The
evidence workflow is a file proob wants approved. Until the merge, statuses read
`Re-approve (workflow amended)`, which does not block. After it, results from the
old workflow no longer count. The run on the merge makes new ones, and each
status says `strength pending` until the next nightly run. To have that sooner,
start the `proob evidence` workflow by hand.

**5. Update the branch of every open pull request.** It uses the new gate from
its next push or branch update on.

If you require `proob gate` on a branch other than the default one, remove that
requirement: the check no longer appears there.

### What can newly block or take longer

These can happen in a project where nobody did anything wrong.

| What you see | What to do |
|---|---|
| The gate is red because GitHub was down or limited the requests | Re-run the job. If `call_budget` ran out, raise it in `proob/config.toml`. |
| `proob check` on your machine ends with exit 1 and `cannot pass` | Sign in with `gh auth login`, or set `GITHUB_TOKEN`. If your GitHub remote is not recognised, set `GITHUB_REPOSITORY=owner/name`. |
| The gate is red because the execute job failed, timed out or was cancelled | Fix the cause its log shows, then re-run all jobs. |
| A proof or a model blocks because its property names no `kind` | Run `proob validate` before you upgrade; it names each one. Add `kind = "proof"` or `kind = "model"`, and merge that in a pull request of its own first. |
| A passing check counts as no result, because a file differed between the two jobs | Commit what your setup step generates, or set up Git LFS or git-crypt in both jobs. |
| A failing check blocks, although the pull request edits the property or adds a waiver to it | Merge the waiver, or the approved edit of a waived property, first, in a pull request of its own. |
| Code moved, and its property now blocks because the `scope` matches nothing | Update the `scope` in the same pull request. |
| You removed a check, a property or `proob/config.toml` on purpose | Merge it past the gate the way your branch rules allow, for example as an administrator. |
| proob refuses a symbolic link at `proob/`, `proob/properties`, `proob/config.toml` or a property file | Put the real files there. |
| A test that asks for more than 256 cases takes longer, or now fails | If it fails, it found a counterexample: replay it with the command it prints. If it takes too long, lower the test's own count. That changes the check, so it needs a new approval. |
| The first Rust, Kani or Verus check after the upgrade is slow | Nothing: it builds from cold once. |
| The gate runs again when somebody edits a pull request's title or description | Nothing: GitHub sends the same event for a change of base branch. |

The details are in the entries below.

### Changed

- `proob check` and the gate's judge job no longer say `pass` when a property
  is unverified, meaning GitHub's records could not be read (no remote or
  token, GitHub unreachable or rate-limited, or `call_budget` spent). An
  unverified property the change affects blocks (exit 1), and the headline
  says `cannot pass: N affected properties unverified`; one it does not affect
  warns (exit 0). Before, the gate ignored these properties and passed, even
  when this pull request's own results held a counterexample. A required gate
  now goes red while GitHub is down: re-run the job. `proob status`, the
  session line and the evidence job still exit 0.

### Fixed

- proob ran fewer cases than a property-based test asks for, and did not say so.
  Rust tests on proptest 1.2 or later ran 256 cases whatever their
  `proptest_config` said, and a Hypothesis profile of the project's own was cut
  to 256 examples, so a bug that shows only later was reported as "no
  counterexample". `proob run check`, the gate, the evidence runs and private
  copies now run the test's own count, and at least 256 (`scheduled_cases` in
  the scheduled run). **The gate takes longer for tests that ask for more than
  256.** `--budget N` still runs exactly N, now in Python too, and says so.
- The number of cases proob prints and records is the number that ran. When a
  Rust test sets its count where proob cannot read it (`TestRunner`,
  `#[property_test]`, proptest before 1.2), `budget` is left out of the record
  and the text says so; the same goes for a plain `#[test]`, which generates no
  cases. Before, the record said 256. An older proob cannot read
  a record without `budget`: update the pinned Action and the CLI together.
- Python: a test with its own `@settings(max_examples=N)` of 256 or more no
  longer ends as errored in the scheduled run, and its record holds the number
  of examples that ran instead of 256.
- A failure prints the seed and the count that bring it back (`replay with
  --seed 7 --budget 3000`). The seed alone stopped at 256 cases, short of a
  failure the scheduled run found later.
- `proob run score` says how many cases per mutant it asked for: still 256.
- Rust and Kani: with one build directory shared by several copies of a
  repository (`CARGO_TARGET_DIR`, or `build.target-dir` or `build.build-dir` in
  a cargo config), `proob run check` could run the binary built from another
  copy and report its verdict, so broken code passed or was "verified", and
  `proob run score` counted kills the bound test cannot make. Every build
  proob starts, Verus included, now goes to `proob-<tree>` inside the directory
  you chose, one per checked tree, and each cargo-mutants copy builds inside
  itself. The first check after upgrading builds from cold; later ones are
  incremental. Kani and Verus now follow `build.target-dir` too.
- The published bug counts no longer include two results that are not clear bugs:
  rich's `chop_cells("\x1f", 1)` returning `[]`, which rich's own tests expect,
  and the hash of attrs' `VersionInfo`, which is now marked disputed. The README
  now says 10 bugs and 46 of 59 reported failures (was 12 and 50 of 59); the
  target benchmark says 5 distinct bugs and 7 of 15 (was 7 and 11 of 15). The
  README also gives the date of the run and says which bugs were fixed since.
- Windows: the plugin script and the GitHub Action install proob from Git Bash.
  Both stopped with "cannot extract", because Git for Windows has no `unzip`.
- The README and the guide no longer say that every rule is re-checked on every
  change. A pull request re-checks the properties whose scope or check files it
  changes; one broken from outside them, for example in a helper, passes the
  gate and is reported by the run after the merge. `proob check` and the gate
  now say which approved properties they did not re-check, at most ten by name,
  as a note in the summary and in `--json`. The note changes no verdict or exit
  code, nor which checks run.
- Windows: `proob run check` works on a Python project. It refused every bound
  test in a subdirectory, because the adapters wrote the test's path with
  backslashes; and pytest, started in the `\\?\` form of the project's path,
  named its results so that proob did not find them. The paths also go into
  binding hashes, so a hash made on Windows differed from the one made on Linux:
  every adapter now writes them with forward slashes. Hashes made on Linux and
  macOS do not change. Rust checks still do not run on Windows, and the guide's
  limits now say so.
- The guide no longer advises a merge queue. The gate has no `merge_group`
  trigger, so a queue that requires it would wait for a check that never comes.
- The gate no longer blocks a pull request because it asked GitHub the same
  questions over and over. In GitHub Actions it kept no answer, so properties
  that came in with one commit each asked for that commit's pull request, review
  and authors again. With about nine affected properties a run could spend its
  `call_budget` of 200, and the rest read `Unverified (rate limited)`, which
  blocks. Each run now asks once and keeps the answers in a temporary directory
  of its own until it ends. A cache in the checkout is still ignored there.
- TLA+: a broken action property (`[][A]_v` under `PROPERTY`) is a violation
  with its trace. It was `errored: unrecognised TLC output`, which blamed the
  tool, and `proob run score` left the mutants that broke one out of the score
  as unviable; they are now killed. The same goes for an invariant or a property
  the initial state breaks, and for a property of several conjuncts, where TLC
  gives the line of the broken conjunct instead of the property's name.
- Rust: stopping proob, or a run that reached its time or memory limit, left
  the bound test running, because cargo-nextest starts each test in a process
  group of its own and proob killed only nextest. proob now asks the tool to
  stop first, waits up to 13 seconds for it to end its tests, then kills it.

### Security

Earlier versions could show a green or a skipped `proob gate`, and so let a
pull request merge, in most of the cases below. An entry says so when its case
is only a precaution, or did not affect the gate.

The fixes for a failed execute job and for another base branch are in your
workflow file, which a new version of the Action does not change: see "Edit your
gate workflow" above.

- **The execute job failed, timed out or was cancelled.** GitHub skipped the
  `proob gate` job, and counts a skipped required check as passed. The job now
  always runs, and ends red with the reason.
- **An affected property's check left no result.** The gate warned and passed.
  The property now reads `Broken` (runner error) and blocks, and a note names
  it. A property with no check, one never approved, and one with an approved
  waiver in force do not block for this. A judge job that finds no results of
  its own run at all now ends with an error.
- **An affected property's check passed on other file contents.** A pass made
  while a file of the check or of the scope differed from this pull request was
  dropped without a word, and the gate passed. It now counts as no result and
  blocks in the same cases. A pull request can newly block for this without
  anyone cheating: a setup step in the execute job regenerates a tracked file,
  or Git LFS or git-crypt is set up in only one of the two jobs. Commit what the
  step generates, or set up both jobs alike. Line endings do not count as a
  difference.
- **A property that names no `kind`, but whose check is a proof or a model.** The
  gate read such a property as a test and dropped the result, so it passed even
  when the proof had failed. The result now counts as none and blocks in the same
  cases, also when the proof passed: such a pull request newly blocks. Add the
  line the note gives, `kind = "proof"` or `kind = "model"`, to the property
  file. That edit needs a new approval, so merge it alone, in a pull request of
  its own, and then update the pull request that was blocked. `proob validate`
  already named such properties.
- **The gate passed against another base branch.** GitHub keeps a check on the
  commit, so the pass still counted after the pull request was pointed at the
  default branch. The gate now runs only on pull requests into the default
  branch, and again when the base branch changes. If you require `proob gate`
  on another branch too, remove that requirement: the check no longer appears
  there.
- **As a precaution, the gate reads the base from GitHub's merge commit.** It
  used the base commit the event names. We have not seen that commit lag behind
  the default branch, but if it did, the gate would compare with an old tree.
- **A failing check was hidden by an edit to its property.** When a pull request
  broke the code and also changed one word of the property, or added a waiver to
  it, the property read `Re-approve`, which only warns. The same happened to a
  property already waiting for re-approval. The failure now wins: the property
  reads `Broken` and blocks. A waiver excuses a failure once it is approved and
  merged, so merge it before the change that needs it; approval on the open pull
  request alone does not put it in force. A waiver in force on the
  base still excuses the failure, and a property never approved still does not
  block. A pull request that edits an already waived property while its check
  fails now blocks: merge the approved edit in a pull request of its own first. An
  edit to the property file alone does not run the check, also when the
  property's scope covers its own file.
- **A pull request could take away what guards a property.** Deleting a property
  file already blocked. These did not, and passed even with broken code: removing
  the `proob:<id>` token or the test file; removing the adapter, or pointing it
  at another project; declaring another test target or binary with the name of
  the one that holds the test, so that Cargo built the other file; editing the
  `scope` so that it no longer matches anything; and deleting `proob/config.toml`, after
  which the next pull request had no gate at all. All of them now block, and so
  does changing a property's `id`. The gate names the property under "Removed checks" or "Deleted
  properties or config", and in `--json` as `unbound` or `deleted`. Moving or
  renaming a check, or replacing a test with a proof, still passes while the
  token is on the new check. If the base cannot be scanned, or has links that
  lead out of the repository, the gate looks for the text `proob:<id>` there
  instead. That can block a property whose text never was on a check; a note
  then says what to do. To remove a check on purpose, merge it past the
  gate as you would a property's deletion.
- **Code moved out of a property's scope was not checked.** Moving the scoped
  file, or editing the scope so that it no longer covered the broken file, kept
  the check from running. A change now affects a property when it touches a file
  the scope matched before or after it. If you move or delete the only file a
  scope matches, update the `scope` in the same pull request; otherwise the
  property reads `Broken` (scope matches nothing) and blocks. A pull request that
  repairs a scope with an invalid pattern runs the property's check.
- **A symbolic link could hide a property from the gate.** With `proob/` or
  `proob/properties` replaced by a link, a property could be deleted without any
  change under `proob/`. A linked `proob/config.toml` was let in, and then
  every later run failed, also for the pull request that repaired it. Every
  command now refuses a link at `proob/`, `proob/properties`,
  `proob/config.toml`, or a property file, and replacing one passes.
- **A declared test or binary target could lose its check.** With
  `autotests = false`, a `[[test]]` without a `path` whose code is in
  `tests/<name>/main.rs` read as having no check, although Cargo builds it. The
  same held for `autobins = false` and `src/bin/<name>/main.rs`.
- **Approvals could come from somebody else's repository.** Outside GitHub
  Actions, proob took `owner/name` from `origin` and asked GitHub about it,
  even when `origin` was on another server. `proob status` and `proob check`
  could then report the approvals of a GitHub repository that only has the same
  name. proob now asks GitHub only when `origin` is there (an ssh alias and
  `insteadOf` are followed); for any other server it says so, and every property
  on the default branch is unverified. Both commands name the repository they
  read, in the text and as `inputs.repository` in `--json`. Answers that earlier
  versions saved in `proob/.cache/facts` are no longer used. The gate in GitHub
  Actions was not affected.

## v0.2.4 (2026-12-14)

Fail-closed hardening: each case below used to end in a pass, and now ends
in a non-zero exit that names the cause.

### Changed

- Python: a bound test that is not a Hypothesis `@given` test (a plain
  `def test_x(): assert ...`, including a plain `@pytest.mark.parametrize`
  test) is errored, not "no counterexample in 256 cases": it runs one fixed
  example, not proob's budget. Bind a `@given` property test.
- Python: a passing bound test must have run proob's example budget. proob's
  pytest plugin records the examples Hypothesis actually ran for the bound
  test; fewer than the budget without a counterexample is errored, naming
  the budget, the count, and the test's own `@settings(max_examples=N)` when
  that is what overrode the budget. A test whose whole search space is
  smaller than the budget (`@given(st.booleans())`) passes when Hypothesis
  has tried every input, and the record claims the count it ran, not the
  budget.
- `proob check --base <a> --head <b>` blocks (exit 1) when `<b>` deletes a
  `proob/properties/*.toml` file that `<a>` has, and names each one in the
  headline, under **Deleted properties**, and in the JSON (`deleted`), with
  or without GitHub. The gate reads its properties from the head, so a
  deleted property had no row and the gate printed `pass (0 affected of
  0)`. No flag overrides it: retiring a property is a blocked change your
  branch rules must let through. The changed-path list no longer applies
  git's rename detection, so a property moved out of `proob/properties/`
  counts as deleted.
- `/proob:declare` no longer asks the reviewer to delete a superseded
  property in the same pull request: the reviewer approves the new one, and
  the old file is retired by a separate change the gate blocks.

### Fixed

- TLA+: TLC's "No error has been found." over zero distinct states (an
  unsatisfiable `Init`, or a `CONSTRAINT` that excludes every state) is
  errored, not "no violation": the property held over nothing. A spec
  mutant that leaves no state counts as unviable in a score, never as a
  survivor.
- A JUnit `<error>` (a fixture, setup, teardown or collection error) is its
  own status, so a bound test that could not run is errored instead of
  recorded as a counterexample, in the Python and Rust adapters.

## v0.2.3 (2026-12-14)

### Added

- `proob --version` names the commit the binary was built from, as
  `proob <version> (<commit>)`, with `-dirty` when tracked files had
  uncommitted changes. A build from a crates.io package or a source tarball
  prints `proob <version>` as before.

### Changed

- A TLA+ check runs the model's cfg with only the bound invariant or
  property, and `proob run` now says which of the cfg's other `INVARIANT` and
  `PROPERTY` names it did not check, after the outcome: `no violation; not
  checked here: TypeOK, Live` (on stderr with `--json`). The evidence record
  and the PR comment are unchanged.
- The README links proob.ai.

### Fixed

- A Python check or score whose runner crashed (`Fatal Python error:
  Segmentation fault`) now names the cause: the error keeps the fatal line
  and the first stack frames, then the end of the output. It used to keep
  only the end, which is faulthandler's list of extension modules.
- A TLC violation shows every state of its error trace in order, not only the
  first and last: the middle states are the interleaving that explains a race.
  A trace too long for the witness keeps the first states that fit, a line
  counting the rest, and the last state.
- The TLA+ adapter checks the SHA-256 of the jar `PROOB_TLA2TOOLS` names
  before every check and score, and errors naming both digests when it is not
  the pinned release. Before, only `proob doctor` compared it, so a run with
  another jar recorded a result as if TLC were the pinned release.
- Python: a bound test is found when the adapter root is reached through a
  symlink (such as macOS's `/var`); pytest named its case with an empty
  classname there, so `check` reported "bound test not found".
- Python: a test bound with `@pytest.mark.parametrize` is found; pytest names
  each case `name[<id>]`, so `check` reported "bound test not found" although
  every case passed. The check passes only if every case passed; the first
  failed case is the counterexample, and a skipped case is an error naming it.

## v0.2.2 (2026-11-13)

### Added

- Monorepos: `proob init` and `proob shadow open` take `--project
  <language>:<dir>` (`rust` or `python`, repeatable) for a project below the
  repository root. proob still looks for a project by itself at the root
  only; `/proob:try`, `/proob:sense`, and `/proob:declare` now read where the
  projects are and pass the flag, and proob then picks the adapter, the
  runner, the mutation tool, and the workflows' install steps from what is at
  the named directory. Existing files are kept: `init` prints the adapter
  block and the workflow steps to add. `shadow open` adds the block to the
  shadow's config and renders again the workflows it wrote itself; a workflow
  the repository committed, or one edited in the shadow since, is left as it
  is.
- `proob shadow open` sets up proob's own Python environment in the shadow
  (`proob/.cache/python`) for a Python project: the pinned tools, then the
  project's requirement files (`requirements.txt`, `requirements-test.txt`,
  and the like) and the project itself when it is a package. It is made with
  Python 3.12 (the gate's) from `PATH` or from uv, else another `python3`
  the pins install on; a `python3` that already has every pinned tool is
  used as it is. The environment is kept across commits and filled again
  when the pins or a requirement file change. `/proob:try` no longer
  installs anything before a check.

### Changed

- A missing Python tool on a Python older than 3.11, which the pinned
  Hypothesis does not install on, now gets the command that makes proob's own
  environment with a newer Python; the command it gave before could not work
  there.
- `shadow open`'s line for a repository with no project at its root now says
  how to name one in a subdirectory.

## v0.2.1 (2026-11-12)

### Fixed

- `proob shadow open` (and so `/proob:try`) no longer stops with
  `shadow: git add failed: The following paths are ignored by one of your
  .gitignore files:` in a repository whose `.gitignore` ignores `.claude/`,
  `.claude/settings.json`, or `.gitignore` itself.

## v0.2.0 (2026-11-10)

### Added

- `proob doctor`: for each adapter in `proob/config.toml`, whether this
  machine has its tools at the versions proob accepts, with the exact
  install command for the first one missing; free disk; the memory budget.
  It installs nothing, exits 1 when anything is not ready, and takes
  `--json`. A TLC jar other than the pinned release is not ready.
- `/proob:setup`: runs `proob doctor` and installs what is missing, one step
  at a time, each after the user approves it, with its source and size
  shown first; never `sudo`, never a script piped from the network, and no
  shell profile edited without asking.
- TLC is pinned: `tools/tla.toml` names TLA+ 1.7.4, its URL, and its
  SHA-256. The workflows `proob init --tla` writes download that jar, refuse
  it on a digest mismatch, and set `PROOB_TLA2TOOLS`; a kept workflow gets
  the steps printed. This repository's CI runs the real TLC tests on it.
- Models of a design with TLA+: a `tla` adapter binds a `\* proob:<ULID>`
  line above an invariant or temporal property of a `.tla` module (its
  `.cfg` beside it) as a `model`, and runs TLC on a temporary copy with only
  that name checked, one worker, and a fixed fingerprint and seed. TLC's
  output decides: no violation only after "No error has been found"; a
  violation carries the error trace's first and last states; a deadlock, a
  parse or semantic error, a timeout, out of memory, or anything
  unrecognised is errored. Strength is measured on the spec
  (`tla-spec-mutants-v1`). TLC comes only from the jar `PROOB_TLA2TOOLS`
  names, on Java from `PATH`. `proob init --tla` adds the adapter, and `proob validate` rejects a TLA+
  token on a property whose kind is not `model`.
- Skills for the model route: with a `tla` adapter, `/proob:declare` may
  propose `kind = "model"` for a protocol-shaped scope, and `/proob:falsify`
  writes a TLA+ spec under `proob/specs/` citing the code each action
  models, runs TLC, and lists the constants and what the model leaves out
  in the pull request's "Model-checked for" block.
- A memory budget for every runner proob starts: while it runs, proob reads
  the resident memory of its process group every half second and kills the
  group once it passes `PROOB_MEMORY_LIMIT_MB` (default: half the physical
  memory; `0` turns the watch off). A run stopped for memory is errored, and
  a mutant stopped for memory counts as a timeout, never killed or survived.
  CBMC under Kani took 6 to 13 GB per harness (`bench/results/kani-v1.md`).
- A score, and a Kani check, refuse to start with an errored reason when the
  volume they build on has under 2 GB free.
- Proofs on ordinary Rust with Kani 0.68.0: a `kani` adapter binds a
  `#[kani::proof]` harness as a `proof`, so a property on plain Rust code
  can reach `Holds` with no proof language. A run that verifies is reported
  within the harness's bounds; a counterexample is `Broken`; anything Kani
  cannot complete is errored with its reason, never positive, and so is a
  harness whose own assertions are unreachable or absent. Strength is
  measured by mutation under Kani, where only a failed assertion of the
  harness's own is a kill. `proob init --kani` opts a repository in (the
  adapter, a pinned and cached Kani install in both workflows, and a build
  probe); `/proob:declare` proposes proofs when the probe passed, and
  `/proob:falsify` writes the harness, lists its bounds in the pull request,
  and falls back to a property-based test, quoting Kani's reason, only when
  Kani cannot take the property. CI runs the real Kani route in its own job.
- Contributor standards: `CONTRIBUTING.md` (one `master` branch with
  releases as tags, Conventional Commits, the core and detection rules, adapters,
  releases), `CODE_OF_CONDUCT.md` (Contributor Covenant 2.1), `SECURITY.md`,
  issue forms, a pull request template, CODEOWNERS, and Dependabot.
- Labels as code (`.github/labels.yml`), synced on push to `master`, and area
  labels on pull requests from their changed paths.
- `cargo xtask fmt`, `cargo xtask clippy`, and `cargo xtask commit-lint`, run
  by `cargo xtask ci` and by CI's new `lint` job; pull requests have every
  commit subject and their title checked.

### Changed

- `proob shadow report` ranks what it found. Failures come first, most
  severe first, and every line starts with the property's severity;
  `report.json` adds `severity` and `rationale` to each property. Severity
  is set at declare, before any check runs, by the consequence of a
  violation (money or an irreversible action, a security boundary, or lost
  data is critical), and the try summary lists failures in that order.

- **Breaking:** `Holds` is reserved for a property of kind `proof` or
  `model`: approved, proved, shown able to fail. A property-based test
  reaches `Checked (tested)` at best, and every `Checked` on a test-kind
  property carries the `tested` modifier, first:
  `Checked (tested, strength pending, self-signed)`. `status --json` gains a
  boolean `tested` on a `checked` verdict. Test-backed properties now count
  under `checked`, not `holds`, in the status counts, the headline, and the
  Action's outputs (a new `checked` output). A test-backed property that
  passes is gated by the new `[policy] tested` row (default `pass`), so a
  config that left `holds` at its default gates it as before; one that set
  `holds` to `warn` should set `tested` to match. `[policy] checked` keeps covering a
  `Checked` with a defect pending (strength pending or self-signed). The
  soundness simulation now has 480 worlds, every one of them crossed for a
  test-kind and a proof-kind property, and CI's `verify` job reaches `Holds`
  through the real Verus adapter.
- README rewritten around what proob is, the evidence, and a three-command
  quick start; the full usage guide and benchmark tables moved to
  `docs/guide.md` and `docs/benchmark.md`. The README's GIF is recorded by
  `tools/demo/record.sh`.
- **Breaking for older readers:** a proof's evidence record (`verified`)
  gains an optional `checks` field for Kani, beside Verus's `rlimit`; a
  record carries exactly one of them, and a Verus record is unchanged on the
  wire. A proob older than this release cannot read a Kani `verified` record
  and fails the whole retrieval, so once a repository uses Kani the gate, the
  evidence workflow, and the local shim must run this release or newer.

### Fixed

- Release archives carry a signed GitHub build record again. v0.1.0 was
  built while the repository was private, without one, so the launcher
  refused it ("attestation verification failed") for anyone whose `gh` is
  logged in; every v0.2.0 archive has one, which `gh attestation verify`
  checks.

- The Python adapter no longer tells you to install into your own Python.
  It uses its own virtual environment, `proob/.cache/python` (gitignored),
  whenever it exists, and a missing tool's message gives the one command that
  makes it with the pinned tools and your project. The old message pointed at
  `tools/python-tools.txt`, a file only proob's own repository has.

- The Rust and Kani adapters no longer tell you to install into your own
  `~/.cargo/bin`, where a pinned cargo-nextest, cargo-mutants, or Kani would
  replace the version you use. proob looks in its own `~/.proob/tools/rust/bin`
  first and uses `~/.proob/tools/kani` as `KANI_HOME` when you set none, and
  a missing tool's message installs there.

- `/proob:try` fails loudly when it can check nothing. `proob shadow open`
  exits 2 with "proob cannot check this repository" when it finds no Python or
  Rust project at the repository root, before any property is written. When
  properties were written but none has a check result, `proob shadow report`
  leads with "nothing was checked", offers nothing to adopt, and exits 1; a
  property with no check result also blocks adopting the rest. The try skill
  reports only what a check recorded: a bug noticed while reading the code is
  not a finding. On a Go and TypeScript repository the try wrote five Go
  properties it could not check, then reported bugs found by reading, and
  its steps still offered to adopt them.

- The Kani adapter takes cargo features. `features`, `all_features`, and
  `no_default_features` in a kani `[[adapters]]` row go on every cargo call it
  makes (the build probe, `cargo kani` for the check and each mutant, and the
  mutant listing); before, a kani row refused them. On vaultwarden, whose
  `build.rs` refuses to build without a database feature, the probe failed and
  every property fell back to a test, with no way to set `features =
  ["sqlite"]` for Kani. `proob init --kani` probes with the row's features and adds the same
  commented hint as the rust block.

- The shadow report no longer says "test cannot fail" when only a sample of
  the mutants ran and none was killed. The unsampled mutants may be the ones
  the test reads (on vaultwarden, 17 of a file's 160 ran against a test of
  two small functions). Such a score now reads "not shown able to fail",
  says to raise `max_mutants` and rescore, and has the new JSON state
  `none_killed_in_sample` (`mutants`, `unsampled`); `cannot_fail` now means
  every mutant in scope ran.
- Every missing-tool message now names a pinned install command that works
  from any repository: `cargo install --locked cargo-nextest --version
  0.9.150` (and cargo-mutants 27.1.0), and the full pinned set for Python,
  where it used to point at `tools/python-tools.txt`, a file only proob's
  own repository has.
- A runner that timed out is killed with everything it started. Before,
  only the direct child was killed: a grandchild that held its output open
  (CBMC under `cargo kani`, a test binary under `cargo test`) kept running,
  so the timeout never returned and the grandchild kept its memory. On Unix
  each runner now leads its own process group, and a timeout, or SIGINT,
  SIGTERM, or SIGHUP sent to proob, kills the whole group.
- The shadow report no longer shows a property as passing when a later run
  with another seed passed after a counterexample on the same code and
  test; the counterexample is reported.

## v0.1.0 (2026-10-30)

### Added

- Mutation scoring samples at most `max_mutants` mutants per property (default
  30, chosen by the property id) and runs them in parallel; output says
  "killed K of N sampled (M in scope)". indexmap: 700 s to 66 s per property.
- Verdict soundness, scored the SV-COMP way over 240 generated worlds plus the
  scripted simulations (`cargo xtask bench soundness`); a wrong `Holds` fails CI.
- Rust adapter cargo features: `features = [..]`, `all_features`, and
  `no_default_features` in a rust `[[adapters]]` row go on every cargo call
  (check, mutant listing, mutation run). Other languages reject them. They live
  in the governed config, so changing them reads `Re-approve (config amended)`
  until approved. `proob init` adds a commented hint when a `build.rs`
  `compile_error!` or a `[[test]]` `required-features` shows a crate needs them.
- Parallel mutant jobs are sized from a measured copy (the tree plus its
  `target/debug`; 1.5 GB if unmeasured): `min(cpus / 2, 80% of free / copy)`.
  `proob run score` prints the chosen jobs and why.
- Bug set v2: 10 real bugs fixed after the agent model's training cutoff.
- The regression corpus replays every catch (84) with no model, in CI.
- `/proob:try` shows every check's result before any strength score.
- Faster strength scores on real repositories. The rust (cargo-mutants) and
  python (mutmut) adapters list every mutant in scope, then run at most
  `max_mutants` (default 30) chosen from the property id, so a rerun on the
  same tree runs the same sample. The rest are reported as `unsampled`, and
  `proob run score` and `proob shadow report` say "killed K of M sampled
  (S in scope)": the kill floor applies to the sample. Mutants run in
  parallel (`jobs`; default half the CPUs, bounded by free space).
  `/proob:try` shows the check results before it starts any score.
- Shadow mode: `/proob:try` and `proob shadow open|report|adopt|clean`,
  plus the `--shadow` flag. proob works in a private copy under
  `~/.proob/shadow/`; the repository is untouched until `proob shadow adopt`
  creates a branch, and the report shows the steps to make it real.
- `/proob:declare` infers its mode: first run, a requirement given as text or
  an issue, a feature branch (properties for new code on the same branch, a
  superseding property when a requirement changed), or the whole repository.
- The PR check and the session line list new code that no property covers
  ("New code without a property"); informational, never blocking.
  `uncovered_ignore` in `proob/config.toml` leaves paths out.
- The benchmark: method in `bench/README.md` (real-bug detection with
  fix-commit ground truth, time to bug over 30 seeds, SV-COMP verdict
  scoring), the harness and bug set version 1 in `bench/`, and the first
  results in `bench/results/v0.0.1.md`.
- `cargo xtask sim`: the whole lifecycle and a set of adversarial
  never-`Holds` cases against local stand-ins for GitHub, the release
  server, Claude Code's hooks, and (with Docker) GitHub Actions.
- README in English, Simplified Chinese, and Japanese, in standard-readme
  order; `cargo xtask readme-sync` fails when a translation is stale.
- The five skills: `/proob:sense` (the picture of a repository, one cache
  file), `/proob:declare` (plain-language proposals as files, validated,
  opened as a pull request that carries the init files on a first run),
  `/proob:falsify` (one property-based test per property, run through the
  adapter, opened as a pull request whose merge approves the check),
  `/proob:verify` (mutation score, survivors, the proof route for Rust under
  Verus), `/proob:guard` (counts, verification, governance footer, drift and
  re-affirmation).
- Plugin hooks: a one-line status at session start and schema feedback on
  writes under `proob/`; both fail open and never download.
- Team install: the committed `.claude/settings.json` recommendation and the
  teammate walk-through in `skills/guard/reference/team-install.md`.
- The Python adapter: Hypothesis through pytest for `check`, mutmut for
  `score`, bound by `# proob:<ULID>` above the test function. Tool pins:
  pytest 9.1.1, hypothesis 6.169.4, mutmut 3.8.0 (`tools/python-tools.txt`;
  any other mutmut is refused).
- `cargo xtask ci`, the one local command that runs what CI runs.
- The README and the Python demo under `examples/python-service/`.
- The evals workflow (`.github/workflows/evals.yml`): every skill's
  `claude plugin eval` cases on push to `master` and on dispatch; not a
  required check.

### Fixed

- A Python check whose project configures pytest with a plugin that is not
  installed (`addopts = --cov ...` without pytest-cov) now says which plugin
  and how to proceed, instead of "pytest produced no report".

- Rust: a `[[test]]` target declared at the path of an inferred one replaces
  it, as in cargo, so `time`'s `tests/integration/main.rs` binds as binary
  `time::tests`, not `time::integration` (nextest exited 94: no binary matched).

- CI on GitHub runners: tests no longer inherit the runner's `GITHUB_*`
  variables; the action self-test no longer greps another step's summary;
  the dogfood execute jobs can check out a private repository; `evals.yml`
  is valid and skips without `ANTHROPIC_API_KEY`.
- Python witnesses no longer include Hypothesis's explain-phase comments.

## v0.0.1

Pre-release for self-application: proob running on its own repository
before any customer-facing skill.

### Added

- The Cargo workspace and its layering rule (`tools/crate-graph-check.sh`):
  `proob-trusted`, `proob-core`, `proob-facts`, `proob-spawn`,
  `proob-effects`, `proob-adapters`, `proob`.
- The verified core (`proob-core`), checked by Verus under `--no-cheating`
  on every pull request, and its six assertions as `ensures` clauses
  (`crates/proob-core/ASSERTIONS.md`): a statement nobody else approved never
  holds; an unapproved check, config, or workflow never holds; stale evidence
  never holds; the strength floor and the model drift rule; a waiver lapses
  with its issue or its window; eligibility is sound and no verdict is an
  input. The trusted base is two functions (`crates/proob-trusted/README.md`).
- The facts, spawn, and effects crates: file and payload types with no
  verdict among them, child processes with property-derived arguments after
  `--`, GitHub facts, the fact cache, and evidence retrieval from
  default-branch runs.
- The CLI (`validate`, `hash`, `status`, `check`, `run`, `init`, `hook`,
  `action`) and the session hook.
- The Rust adapter (proptest through cargo-nextest, scored with
  cargo-mutants) and the Verus adapter (proof as evidence, mutation-under-proof
  as strength).
- The composite GitHub Action with its `execute` (no token) and `judge`
  (read-only token, no repository code) jobs; the two workflow templates
  `proob init` renders; the release pipeline (cargo-dist, SHA-256 checksums,
  GitHub artifact attestations) and the shim that downloads and verifies the
  binary.
- proob's own declaration: thirteen properties under `proob/properties/`,
  nine proof-backed and four test-backed, with the gate and evidence
  workflows on this repository.
- Verus pin: `release/0.2026.10.26.d17fbd0`, vstd `0.0.0-2026-10-25-0158`,
  Z3 4.16.0, Rust 1.99.1.
