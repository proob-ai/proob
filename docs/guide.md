# proob guide

Everything the [README](../README.md) leaves out: installing, the skills, the status words, team setup, and why a verdict can be trusted. Benchmark details are in [benchmark.md](benchmark.md).

## Install

In Claude Code (for a git hook, a CI script or a terminal, see [the program alone](#the-program-alone)):

```text
/plugin marketplace add proob-ai/proob
/plugin install proob@proob
```

Or in one step, on Claude Code 2.1.275 or later:

```text
/plugin install proob --marketplace proob-ai/proob
```

The first time a skill runs, the plugin downloads the `proob` binary for your platform from this repository's GitHub Releases. It checks the SHA-256 against the published `.sha256` file, checks the Sigstore attestation when the release carries one and `gh` is signed in (releases made while this repository is private do not), and caches the binary under `~/.proob/bin/`. A file whose checksum differs is never run. Hooks never download anything. To use a local build instead, set `PROOB_BIN`.

### The program alone

The rules, their tests and `proob run` need no Claude Code. Every [release](https://github.com/proob-ai/proob/releases) has one archive per platform and its checksum. In a script, keep the version pinned, as here.

macOS and Linux:

```sh
version=0.2.6
case "$(uname -sm)" in
  "Darwin arm64")  target=aarch64-apple-darwin ;;
  "Darwin x86_64") target=x86_64-apple-darwin ;;
  "Linux aarch64") target=aarch64-unknown-linux-musl ;;
  "Linux x86_64")  target=x86_64-unknown-linux-musl ;;
esac
archive="proob-$target.tar.xz"
url="https://github.com/proob-ai/proob/releases/download/v$version/$archive"
curl -fsSLO "$url" && curl -fsSLO "$url.sha256" &&
  { shasum -a 256 -c "$archive.sha256" || sha256sum -c "$archive.sha256"; } &&
  tar -xJf "$archive" &&
  mkdir -p "$HOME/.local/bin" &&
  mv "proob-$target/proob" "$HOME/.local/bin/proob" &&
  "$HOME/.local/bin/proob" --version
```

A line saying `OK` is the checksum; a warning about an improperly formatted line is harmless. Unpacking needs `xz` on Linux. Put `~/.local/bin` on your `PATH` if it is not there.

Windows, in PowerShell:

```powershell
$ErrorActionPreference = "Stop"
$version = "0.2.6"
$archive = "proob-x86_64-pc-windows-msvc.zip"
$url = "https://github.com/proob-ai/proob/releases/download/v$version/$archive"
Invoke-WebRequest $url -OutFile $archive -UseBasicParsing
Invoke-WebRequest "$url.sha256" -OutFile "$archive.sha256" -UseBasicParsing
$expected = ((Get-Content "$archive.sha256" -TotalCount 1) -split '\s+')[0]
if ((Get-FileHash $archive -Algorithm SHA256).Hash -ne $expected) { throw "checksum mismatch for $archive" }
Expand-Archive $archive -DestinationPath "$HOME\.proob\program" -Force
& "$HOME\.proob\program\proob.exe" --version
```

Put `$HOME\.proob\program` on your `PATH`. What runs on Windows is under [Limits](#limits).

The checksum comes from the same place as the archive, so it catches a damaged download, not a replaced one. For that, `gh attestation verify <archive> -R proob-ai/proob` checks that this repository's release workflow built it.

A release also has two installer scripts. `proob-installer.sh` checks the archive against a checksum it carries, but skips that when the machine has no `sha256sum`. `proob-installer.ps1` does not check a checksum.

### Requirements

- **GitHub read access**, for a verified status: `gh auth login`, or `GITHUB_TOKEN` in the environment. Without it every status is marked `unverified`, nothing reads `Holds`, and `proob check` cannot pass (see [Team use](#team-use)). proob reads approvals only from the GitHub repository `origin` points to, and `proob status` names it; when `origin` is on another server, every property on the default branch stays unverified, and `proob run` still works. If proob does not recognise your GitHub remote, set `GITHUB_REPOSITORY=owner/name`; for GitHub Enterprise, also set `GITHUB_API_URL`.
- **Python projects:** pytest 9.1.1, Hypothesis 6.169.4, and mutmut 3.8.0 ([`tools/python-tools.txt`](../tools/python-tools.txt)), with your project and its test dependencies. proob uses its own virtual environment, `proob/.cache/python` (gitignored), whenever it exists, so your Python and your `.venv` stay untouched; otherwise it uses `python3` from `PATH`. In a shadow, `proob shadow open` makes that environment and installs the pinned tools, your project and its requirement files into it, and names each extra and dependency group of `pyproject.toml` it did not install, with the command that does; elsewhere a missing tool's message gives the command that makes it.
- **Rust projects:** cargo-nextest 0.9.150 and cargo-mutants 27.1.0. proob looks in its own `~/.proob/tools/rust/bin` before `PATH` (and uses `~/.proob/tools/kani` as `KANI_HOME` when you have not set one), so installing the pinned versions there leaves your own `~/.cargo/bin` and `~/.kani` as they are; a missing tool's message gives that command. For the proof route, the pinned Verus release, which [`tools/get-verus.sh`](../tools/get-verus.sh) fetches, or Kani at the version in [`tools/kani.toml`](../tools/kani.toml).
- **Go projects:** Go, and [rapid](https://pgregory.net/rapid) v1.3.0 or later in the project's `go.mod`; an older rapid ignores the count and the seed proob gives it. proob runs the `go` on your `PATH` with your own settings and caches. A `toolchain` line in `go.mod` can make Go download that version, in `proob doctor` too, as any `go` command there does.
- **TLA+ models:** Java 11 or later, and `tla2tools.jar` of the TLA+ release in [`tools/tla.toml`](../tools/tla.toml), named by `PROOB_TLA2TOOLS`.

A check runs your test with every variable of your shell, API keys included, in every language: a test that would send an email or charge a card can really do it, so clear such keys in the test or run the check without them.

`proob doctor` reports, for each adapter `proob/config.toml` lists, whether this machine has its tools at the versions proob accepts, and the exact command for anything missing; it installs nothing. `/proob:setup` runs it and installs what is missing, one step at a time, each only after you say yes. The workflows `proob init` writes install their own pinned tools in CI.

## Usage

### Try it without touching your repository

```text
/proob:try
```

One command in Claude Code reads your code, proposes properties, writes a test for each, runs them, measures whether each test can fail, and prints a report. All of it happens in a private copy under `~/.proob/shadow/`: your files, your `.git`, and `git status` stay exactly as they were. The copy uses your last commit, so commit anything you want included.

The report ends with the steps to make it real, written out for your repository:

1. `proob shadow adopt` puts the properties, their tests, the config, and the two workflows on a new branch. It never switches your checkout.
2. Push the branch and open a pull request. A teammate's review is the approval.
3. Make the `proob gate` check required on your default branch.

Until then every property reads `Proposed`, because nobody has approved anything. `proob shadow clean` removes the copy.

### Adopt it

Open your repository in Claude Code and run the skills in order:

```text
/proob:sense      read the code; write proob's picture of it to a local cache
/proob:declare    propose properties and open a pull request for your team
/proob:falsify    label a test that fits each property, or write one, and run it
/proob:verify     measure whether each test can fail; explain the survivors
/proob:guard      show where the team stands and what is missing
```

The first `/proob:declare` also runs `proob init`, so its pull request carries `proob/config.toml` and the two workflows that run the checks. `proob init` finds a Rust, Python or Go project at the repository root. In a monorepo, name each project below the root with `--project python:<dir>`, `--project rust:<dir>` or `--project go:<dir>` (repeatable; `proob shadow open` takes the same flag): the skills read the repository and pass it, and proob then picks the adapter, the runner, and the install steps from what is at that directory. A config or workflow that already exists is kept, and the adapter block and the workflow steps to add are printed. Reviewers approve with GitHub alone:

1. Merging approves every file in this pull request as its current content. Only a review by someone other than the author counts as a team approval; a merge without one is self-signed, and proob says so.
2. To change wording, use GitHub's "suggest" on the line and let the author commit the suggestion. You may push your own edit instead, knowing that a file you edited then needs someone else's approval.
3. To reject one proposal without rejecting the rest, reply `reject <ULID>` on this pull request with that proposal's id, or delete the file in the pull request.

Every status uses one of seven words:

| Word | Meaning | What to do |
|---|---|---|
| Holds | approved statement, check, and config; a proof or model verified; check proven able to fail | nothing |
| Checked | as above, but tested rather than proved, strength not yet measured, or self-signed | for a test, nothing; otherwise wait for the nightly run, or get a second reviewer |
| Not checked | approved, but no check, no adapter, no recent evidence, a check that tried nothing on this pull request, or GitHub unreachable | bind a check, or wait for the next run; if the check tried nothing, see [A test that tried nothing](#a-test-that-tried-nothing); if GitHub was unreachable, re-run |
| Re-approve | statement, check, config, or workflow changed since approval, and no check failed on this pull request | review the amendment; the gate blocks it when the property's code changes in the same pull request |
| Broken | on this pull request a counterexample, a failed proof, or a check that errored, left no result, passed on other file contents, or is of another kind than the property; an empty scope; or an expired waiver | fix the code or the runner, or amend the statement |
| Proposed | never approved | review and merge, or reject |
| Waived until d | approved and failing, with a human waiver and an open issue | track the issue |

A walk-through on a real service, with every line the binary printed: [`examples/python-service/`](../examples/python-service/).

### Without Claude Code

Everything here is done by hand, with [the program alone](#the-program-alone) and git. The skills do the same work for you. `proob new` and `proob run check --all` need v0.2.6 or later.

**1. Set up.** At the root of your repository:

```sh
proob init
proob doctor
```

`proob init` writes `proob/config.toml` for the Rust, Python or Go project it finds there, and adds proob's cache to `.gitignore`. It knows a project by one of these files at the root, so add one first if you have none:

- Rust: `Cargo.toml`
- Python: `pyproject.toml`, `setup.py` or `requirements.txt` (for `split.py` below, a `requirements.txt` that lists `hypothesis`)
- Go: `go.mod` or `go.work`

For a project below the root, name it: `proob init --project python:<dir>` (see [Adopt it](#adopt-it)). If you ran `proob init` too early, run it again: it keeps your files and prints what to add to them.

`proob init` also writes:

- two GitHub workflows, unless `origin` is on a server that is not GitHub, where they could never run;
- `.claude/settings.json`, which recommends the plugin to teammates who use Claude Code. Nothing else reads it, so you can delete it.

`proob doctor` names each tool that is missing, with the command that installs it. cargo-mutants and mutmut are only for `proob run score`. It does not look at the libraries your own tests import, proptest and rapid: add those to your project, as shown in step 3.

**2. Write the rule.** `proob new` makes an empty rule file with a fresh id, and prints its path and the label for its test:

```sh
proob new
```

Fill it in. This is a complete one, for a function that splits a bill:

```toml
id = "01KDAXQ2ZB6T0R4W8M3N5P7Q9S"
title = "A split bill adds up"
statement = "The shares of a split bill always add up to the bill."
scope = ["src/lib.rs"]
severity = "high"
rationale = "A share lost to rounding is money nobody pays."
```

- `id` is a [ULID](https://github.com/ulid/spec): 26 characters that no other rule has. Keep the one `proob new` wrote, never copy another rule's, and don't change it later: approvals and results belong to it. The file name is the same id.
- `scope` lists the files the rule is about, as globs from the repository root. In the examples below it is `["src/lib.rs"]` for Rust, `["split.py"]` for Python and `["split.go"]` for Go. It must match a file git knows, so `git add` new code first.
- `severity` is `low`, `medium`, `high` or `critical`.
- `kind` is optional for a test. A rule checked by a proof or a model needs `kind = "proof"` or `kind = "model"`.

**3. Write its test**, with the label `proob:<id>` in a comment on the line directly above it. The test makes its own inputs, so it can find the case nobody thought of. One label per rule.

Rust, in `tests/split.rs`, with `proptest` 1.7 or later under `[dev-dependencies]`:

```rust
use bill::split;
use proptest::prelude::*;

proptest! {
    // proob:01KDAXQ2ZB6T0R4W8M3N5P7Q9S
    #[test]
    fn shares_add_up(total in 0..1_000_000u64, people in 1..50u64) {
        prop_assert_eq!(split(total, people).iter().sum::<u64>(), total);
    }
}
```

```rust
// src/lib.rs of the crate `bill`
pub fn split(total: u64, people: u64) -> Vec<u64> {
    (0..people).map(|i| total / people + u64::from(i < total % people)).collect()
}
```

Python, in `tests/test_split.py`:

```python
from hypothesis import given, strategies as st

from split import split


# proob:01KDAXQ2ZB6T0R4W8M3N5P7Q9S
@given(st.integers(0, 1_000_000), st.integers(1, 50))
def test_shares_add_up(total, people):
    assert sum(split(total, people)) == total
```

```python
# split.py
def split(total, people):
    return [total // people + (i < total % people) for i in range(people)]
```

Go, in `split_test.go`, after `go get pgregory.net/rapid@v1.3.0`:

```go
package bill

import (
	"testing"

	"pgregory.net/rapid"
)

// proob:01KDAXQ2ZB6T0R4W8M3N5P7Q9S
func TestSharesAddUp(t *testing.T) {
	rapid.Check(t, func(t *rapid.T) {
		total := rapid.IntRange(0, 1_000_000).Draw(t, "total")
		people := rapid.IntRange(1, 50).Draw(t, "people")
		sum := 0
		for _, share := range Split(total, people) {
			sum += share
		}
		if sum != total {
			t.Fatalf("Split(%d, %d) adds up to %d", total, people, sum)
		}
	})
}
```

```go
// split.go
package bill

func Split(total, people int) []int {
	shares := make([]int, people)
	for i := range shares {
		shares[i] = total / people
		if i < total%people {
			shares[i]++
		}
	}
	return shares
}
```

**4. Run every rule:**

```sh
git add .
proob validate
proob run check --all
```

```text
passed     A split bill adds up (01KDAXQ2ZB6T0R4W8M3N5P7Q9S)
           passed 256 inputs
proob run check --all: 1 passed (local run, unverified)
```

Run them at the root of the repository, where `proob/` is. `proob validate` finds what is wrong with the files, such as a label no rule has, and names the rules without a check. `proob run check --all` runs the rules one after the other, goes on after a failure, and ends with:

| Exit code | Meaning |
|---|---|
| 0 | every rule has a check, and each one passed |
| 1 | a rule failed; the list shows the input that breaks it, and how to replay it |
| 2 | no rule failed, but one errored, [tried nothing](#a-test-that-tried-nothing) or has no check, or there was nothing to run |

A rule without a check is not a pass: when somebody deletes a test, its label goes too, and this run is what notices. `--kind test` leaves out proofs and models, which can take minutes (`--kind` also takes `proof` and `model`, and can be repeated). `--json` prints one document at the end instead of the list.

**5. Run them in a git hook or in CI.** For a hook, put this in `.git/hooks/pre-push` and make it executable (`chmod +x .git/hooks/pre-push`):

```sh
#!/bin/sh
proob validate && proob run check --all --kind test
```

It checks the files as they are in your working tree, committed or not. Git does not share `.git/hooks`, so every teammate needs the hook: commit it as `.githooks/pre-push` instead, and each of you runs `git config core.hooksPath .githooks` once (git then ignores `.git/hooks`).

A CI job runs the install commands above, installs the tools `proob doctor` asks for, and then:

```sh
proob validate && proob run check --all
```

These runs say whether the code keeps the rules, not whether your team approved them. Approval, and the words in the table [above](#adopt-it), need GitHub; so do the gate and the nightly run.

### When a requirement changes

Run `/proob:declare` on the branch where you build the feature. It works out what is needed from where you are:

- On a feature branch, it reads the branch's changes. For new code that no property covers, it proposes properties and commits them on the same branch, so your reviewers approve the feature and its properties together.
- If your change breaks an existing property because the requirement itself changed, it writes a replacement property and says which one it supersedes. The reviewer approves the new one. Deleting the old file is a separate change the gate blocks; merge it the way your branch rules allow any other blocked change (see [Team use](#team-use)). If the code is wrong instead, it says so and proposes nothing.
- Given text, an issue number, or a URL, as in `/proob:declare refunds never exceed the original charge`, it proposes properties for that requirement.

You do not have to remember to run it. When a pull request adds code that no property covers, the proob gate check lists it under "New code without a property" and suggests `/proob:declare`; it never blocks. Go test files (`_test.go`) are not listed. The session line says the same while you work. To leave paths out of that list, add globs to `uncovered_ignore` in `proob/config.toml`.

### Proofs on ordinary Rust (Kani)

For a Rust crate, proob can prove a property instead of testing it, with no proof language to learn. Opt in once:

```sh
proob init --kani
```

It adds the Kani adapter to `proob/config.toml` and a pinned, cached Kani install to both workflows, then checks that Kani can build the crate at all. In a repository already set up for proob it changes nothing and prints the block and steps to add. When that check passes, `/proob:declare` proposes Rust properties as proofs, and `/proob:falsify` writes a Kani harness for each: a function that gives the code symbolic inputs and asserts the statement for every input it admits.

A crate that builds only with a cargo feature (a `build.rs` that stops with `compile_error!` unless one is on) fails that check. Set the feature on the kani adapter as on the rust one, `features = ["sqlite"]` (or `all_features = true`, `no_default_features = true`), and run `proob init --kani` again to recheck. Every `cargo kani` and `cargo mutants` call of the adapter then carries it. `proob init` leaves a commented hint in both blocks when it sees such a crate. The config is governed, so a change to it reads `Re-approve (config amended)` until it is approved.

A Kani proof holds only within the harness's bounds: the input ranges it assumes, the collection sizes it fixes, and the loop bounds it unwinds. The falsify pull request lists every bound in a "Proved for" block, with the words of the statement it comes from, and flags any bound that narrows the statement. Approving the pull request approves those bounds. The property reaches `Holds` only after that approval, a default-branch run that verifies, and a mutation score at the floor: proob changes the code under proof and reruns the harness, and only a failed assertion of the harness's own counts as a catch.

When Kani cannot take a property (code it does not support, a loop it cannot bound, a timeout, running out of memory), falsify binds a property-based test instead, changes the property's `kind` from `proof` to `test`, and quotes Kani's reason in the pull request; that property reads `Checked (tested)` at best. A counterexample is never a reason to fall back: it is a bug, and the property reads `Broken`.

What a Kani proof does not cover:

- inputs outside the harness's bounds;
- concurrency: Kani compiles threads sequentially;
- aliasing rules (Stacked Borrows) and other undefined behaviour Kani does not check;
- the build itself: Kani compiles with its own nightly toolchain, not yours, and ignores the `rustflags` in `.cargo/config.toml`. A `--cfg` you set there is off in the proof.

Kani runs on Linux and macOS, not Windows. It downloads CBMC, whose BSD-style licence has an advertising clause.

Kani is heavy. On indexmap, one CBMC process used 6 to 13 GB of memory per harness, and a harness over maps of 4 entries ran past the adapter's 30-minute limit ([Kani results](../bench/results/kani-v1.md)). proob does not yet check free memory before a run or cap CBMC's memory, so run one Kani job at a time on a machine with memory to spare, and keep harness bounds small.

### Models of a design (TLA+)

For a protocol, a retry loop, or a state machine, a property can be a model: an invariant or temporal property of a TLA+ spec, checked by TLC. Opt in once:

```sh
proob init --tla
```

It adds the TLA+ adapter to `proob/config.toml` (`language = "tla"`, `runner = "tlc"`, `mutation_tool = "spec-mutants"`). TLC runs on Java 11 or later, from the `tla2tools.jar` that `PROOB_TLA2TOOLS` names. proob never looks for the jar anywhere else: with the variable unset, or naming no file or a jar other than the pinned release, or with no `java` on `PATH`, a check is errored and says how to set it. The workflows `proob init` writes download the jar of the release pinned in [`tools/tla.toml`](../tools/tla.toml) (TLA+ 1.7.4), refuse it unless its SHA-256 matches, and set `PROOB_TLA2TOOLS`; a workflow that already exists is kept, and `proob init --tla` prints the steps to add. On your machine, `/proob:setup` does the same with your approval, and `proob doctor` reports a jar other than the pinned release as not ready: TLC's output is what the adapter parses, it is tested against that release, and a result records that release.

A model property declares `kind = "model"` and binds one definition. Write `\* proob:<ULID>` on the line directly above the invariant or property it checks, a definition without parameters at the start of a line (`MutualExclusion == …`), in a `.tla` module whose `.cfg` sits beside it with the same base name. The binding set is the module, its `.cfg`, and every module beside it that it reaches through `EXTENDS` or `INSTANCE`; standard modules such as `Naturals` live in the jar, whose TLC release each result records. `proob validate` rejects a TLA+ token on a property of another kind.

`proob run check` copies those modules into a temporary directory and runs TLC there with one worker, a fixed fingerprint and seed, and a cfg that keeps the original's specification, constants, symmetry, constraints, and `CHECK_DEADLOCK`, but checks only the bound name: as a `PROPERTY` when the cfg lists it under `PROPERTY`, else as an `INVARIANT`. Nothing is written into the repository. TLC's output decides, not its exit code: no violation needs TLC's "No error has been found" after exploring every reachable state, and at least one (a model whose `Init` or `CONSTRAINT` admits no state is errored: the property held over nothing), and no warning from TLC that it can have missed a violation: a liveness property (one with `<>`, `~>` or fairness) checked under a `CONSTRAINT`, `ACTION_CONSTRAINT` or `SYMMETRY`, and a spec `[][Next]_vars` whose `vars` leaves out a variable, are errored, while an invariant under a constraint still passes; a violation reports every state of the error trace in order, or, when they do not fit the witness's 2048 bytes, the first state, a line saying how many were left out, and as many of the last states, the steps into the violation, as fit (run TLC yourself to see them all); a deadlock (unless the cfg says `CHECK_DEADLOCK FALSE`), a parse or semantic error, a timeout (30 minutes), running out of memory, and anything proob does not recognise are errored, never a pass.

`Holds` on a model means: the approved spec, model-checked by TLC over the approved constants, satisfies the approved property, and mutating the spec shows the property can fail. It is a claim about the design, not about the code. The constants in the `.cfg` are the bounds of that claim, so approving the pull request approves them, as approving a Kani harness approves its bounds.

Strength is measured on the spec, not the code (`tla-spec-mutants-v1`). proob changes the definitions the cfg's `NEXT` or `SPECIFICATION` reaches, never the bound property, the initial predicate, or the cfg: `=` and `#` swapped where nothing is assigned, `<` and `<=`, `>` and `>=`, `+ 1` and `- 1`, one conjunct of a `/\` list dropped, `TRUE` and `FALSE`. A mutant that violates the bound property is killed; one TLC passes survived; one that runs out of time or memory is a timeout; one that does not parse, or deadlocks, says nothing about the property and is excluded. The unmutated spec must pass first, or nothing is scored. Mutants run side by side, each in its own TLC process with one worker: `jobs` in the adapter's config sets how many, by default half the CPUs and no more than fit in the memory budget if each uses as much as the unmutated spec did. Each mutant is stopped past an equal share of the budget, so setting `jobs` too high for a large model makes the score slower. A mutant that runs out of time or memory beside others runs again alone, so the counts are those of one run after another, and a mutant that never ends still costs its full time limit.

Code that moves away from its spec flags the spec for re-approval: an approved model property whose scope has commits since approval reads `Re-approve (spec drifted: n commits to the modelled scope)`. Drift is file-granular and over-approximate. It cannot miss a change to the scope, and it cannot tell a refactor from a change of behaviour. No method checks that arbitrary code conforms to a TLA+ spec, so proob does not claim one; it can check [recorded runs](#recorded-runs-against-a-design).

What a model does not cover:

- the code: TLC checks the spec, and whether the code follows it is the reviewer's judgement, renewed on every drift;
- states beyond the constants in the `.cfg`, or that its `CONSTRAINT`, `VIEW` or `SYMMETRY` leaves out of an invariant's check: TLC gives no warning there;
- definitions written other than at the start of a line, such as infix operators: they are never mutated.

#### Recorded runs against a design

A model says the design is right; it says nothing about the code. If your system records its events, proob can check one recording against the spec: could the design have done these steps, in this order?

```sh
proob run check specs/Queue.trace.toml --journals <dir>
```

The recording is JSON lines, one event per line, each with a `kind` and an integer that strictly increases. The `.trace.toml` file names the spec, a cfg with the constants for the run, and a mapping module beside the spec that extends it and says, in TLA+, what each kind of event means; paths are relative to the TLA+ adapter's root. [`examples/queue-trace`](../examples/queue-trace/README.md) is a complete one to run and copy. `--journals`, or `PROOB_JOURNALS`, is the directory of the recordings, outside the repository or not.

proob exits 0 when every recording follows the design and 1 when one does not. It then names the first event that does not fit, what was recorded, the design's state before it, and which other events of the recording would have fitted there. Every trace check also names a known-bad recording, kept beside the `.trace.toml` file. If the check accepts it, or anything else stops an answer (a recording without events, a kind of event the file does not map, a missing file), the run is errored and exits 2, never a pass.

- This is a local result, not evidence: it has no property, no approval, and no place in the gate yet.
- It speaks for the recorded runs only, up to where each recording stops. It never checks a temporal property.
- **The mapping and its cfg are trusted.** proob takes the steps your operators describe and does not check that each one is a step of the spec's `Next`. An operator that compares nothing accepts anything: with `FinishEv(e) == UNCHANGED vars`, a finish fits everywhere, even as the first event. One known-bad recording cannot rule that out, because it tries only the operators it reaches before it is rejected. The output names the kinds of event it never reached; the others were reached, not proven. The same goes for a cfg that replaces an operator, such as `FinishEv <- Accept`: it changes the mapping, so read it as part of the mapping. Build every operator from the spec's own actions, as the example does, and review the mapping as part of the design.
- The spec, the mapping, the cfg and the known-bad recording must be files of the repository, not links that leave it. None of the modules or the cfg may contain `proob_`, which starts the names proob generates, none may have the name of a standard module such as `Naturals`, and the cfg may not replace a symbol such as `+`.
- One order per recording: one writer or one clock. Logs of separate machines merged by time can put a receive before its send, and proob cannot see that.
- A float is compared as its text (`0.75` is the string `"0.75"`), a `null` field is left out, and a character outside printable ASCII is written `\u{e9}` in a string. An integer past 2147483647, such as a time in milliseconds, is refused: record it as a string, or leave it out.

### CLI

The skills drive the `proob` binary, which you can also run directly:

```sh
proob doctor                # what this machine lacks to run each adapter (installs nothing)
proob new                   # write an empty rule file with a fresh id, to fill in
proob validate              # check proob's files and binding tokens
proob status                # derive every property's status
proob check --base main --head HEAD   # the gate: status plus policy for this change
proob run check <id>        # run one property's bound check locally
proob run check --all       # run every property's check; exit 0 only when each one passed
proob run check <file>.trace.toml --journals <dir>   # do recorded runs follow a TLA+ spec?
proob run score <id>        # measure whether that check can fail, and list the changes it missed
proob shadow open           # make or refresh the private copy /proob:try uses, at your last commit
proob shadow open --uncommitted   # the same with your uncommitted changes and untracked files; no result there counts for a commit
proob shadow report         # what was tried, what failed, how to make it real
proob shadow adopt          # put the shadow's work on a new branch of your repository
proob --shadow <command>    # run any command above against the private copy
```

#### How many cases a test runs

`proob run check`, the gate, the evidence run on a push, and a private copy all run a property-based test at the count the test sets for itself, and never below 256. The scheduled run does the same with `scheduled_cases` (2000 unless you change it) as its minimum. A test that asks for 3000 cases therefore takes longer in the gate than one that asks for none. In detail:

- **Rust (proptest).** proob first runs the test at its own count, which proptest prints, and runs it again at the minimum when its own count is lower.
- **Python (Hypothesis).** The larger of the minimum and `max_examples` in the profile your project loads applies. A test's own `@settings(max_examples=N)` wins over both: a larger N runs in full, and an N below 256 ends as `errored`. The scheduled run accepts any N from 256 up, even below `scheduled_cases`.
- **Go (rapid).** The larger of the minimum and `RAPID_CHECKS` in the environment applies. A count the test sets in its own code (`flag.Set("rapid.checks", "N")`) wins over both, and over `--budget`: an N of 256 or more runs in full, also in the scheduled run, and an N below 256 ends as `errored`. proob does not see a `-rapid.checks` in a Makefile. The count shown is the one rapid printed; for a test with several `rapid.Check` calls, the lowest. Don't set `rapid.seed` in code: every run then repeats the same cases, and the seed proob prints was not used. Inside `rapid.Check`, use the inner `t` for everything, also for testify: with the outer one rapid neither shrinks nor prints the example.

A label or a rule file that proob cannot read stops `run check --all`, `check`, `status`, `hash` and the Action, because it can hide which checks exist. `proob validate` lists each one. The exception is a run of one named property: `proob run check <id>` and `proob run score <id>` print the problem as a warning and go on. They still stop when the problem may be about that property: its own rule file or label cannot be read, it has two of either, a file with a problem contains its id, or proob could not read a whole project (a broken `Cargo.toml`, for example).

`proob run check <id> --budget N` runs exactly N cases, whatever the test sets (except a count set in the code of a Go test). A failure prints the seed and the count that bring it back, as the whole command to run: `replay with proob run check <id> --seed 7 --budget 3000`.

Some Rust tests ignore the count proob gives: one that calls `TestRunner` itself, one written with `#[property_test]`, and any test on proptest before 1.2. They run the number they set, with `--budget` too. proob cannot read that number, so it says so and leaves the count out of the record. To let proob read it, write the test with the `proptest!` macro. The count is also left out when one test holds several `proptest!` blocks with different counts.

A plain Rust `#[test]` or Go test that generates no inputs runs once. It counts as a pass, and proob says `passed, fixed examples only`. When it fails, proob says the same and prints no seed, because a seed does nothing there. A Python test without Hypothesis ends as `errored`: bind a `@given` test.

#### A test that tried nothing

A test that ran and tried nothing is not a pass. The "This PR" column and `proob run check` then say one of these:

| proob says | What happened | What to do |
|---|---|---|
| `not tested: the test skipped itself` | the runner reports the test as skipped (`t.Skip`, `pytest.skip`) | run it where nothing is skipped, or remove the skip |
| `not tested: the test skipped a part of itself` | a Go test skipped one of its subtests | the same, or move the subtests that can be skipped into a test of their own |
| `not tested: the test is marked #[ignore]` | nextest leaves an ignored Rust test out | remove the attribute |
| `not tested: the test generated no inputs` | the test calls rapid or proptest, but ended before the library tried any input, for example at `if os.Getenv("DB_URL") == "" { return }` or in a loop over an empty table | run it where it generates inputs, or let it fail instead of returning early |

The status is then `Not checked`. If the pull request touches the rule, this blocks as a runner error does.

proob reads only the source of the bound test itself for the last row. It does not see a call to rapid or proptest in a helper function, a dot import of rapid, a plain test that returns early, or an early return inside the property. Those pass as before. A Rust test that sets up its own `TestRunner` and then never runs it also passes, as a test whose count proob could not read.

proptest before 1.7 ignores the seed proob gives it, so there a printed seed does not bring a failure back. Upgrade proptest to replay.

A Go failure can also come from a file rapid stored under `testdata/rapid` earlier. The example then names that file: the seed does not find the failure where the file is missing.

`proob run score` asks for 256 cases per mutant and does not raise that to the test's own count: a check that notices a change with fewer cases is at least that strong. A Python test's own `@settings`, and the Rust tests that ignore proob's count, keep their number there too.

#### What a score tells you

After a passing check that has no current score, `proob run check` prints the command that scores it, and stops once that score is recorded:

```text
strength  not scored yet: proob run score <id> --record
```

`proob run score` then says whether the check can fail, and names what it let through: the surviving changes, at most 20 with a count for each function or TLA+ action, and where the changes it did not try are.

| proob says | What it means |
|---|---|
| `test can fail: killed K of M viable mutants` | the check caught at least `kill_floor` of the changes |
| `test cannot fail: killed 0 of M viable mutants` | every change in scope ran to an end, and the check noticed none |
| `not shown able to fail` | it noticed none, but some were not run or timed out, so it may still be able to |
| `below kill_floor` | it noticed some, fewer than `kill_floor` in `proob/config.toml` |
| `no viable mutants` | no change built, so the score says nothing about the check |

A survivor is not always a fault: it may lie in code the rule is not about. proob does not judge that. `--json` adds `mutants`, a list of every change with its file, function, line, edit and result; on a large scope it is long, so send it to a file. Python's mutmut reports no line and no edit, so those are left out. `--record` keeps the counts only.

## Team use

`proob init` commits a `.claude/settings.json` that recommends the plugin to everyone who opens the repository in Claude Code. A teammate trusts the folder, installs the plugin once (`/plugin install proob@proob`), and from then on sees a one-line status at the start of each session. Reviewing and approving needs no plugin at all. More: [`skills/guard/reference/team-install.md`](../skills/guard/reference/team-install.md).

On your default branch, we recommend you:

- require the `proob gate` check, and require branches to be up to date before merging (proob does not run in a merge queue yet);
- require one approving review before merging, so nothing reaches the branch unreviewed;
- add a `CODEOWNERS` entry for `proob/` and the two proob workflow files.

`/proob:guard` reports which of these are in place.

The gate reads its properties from the change's head, so a change that deletes a property file the base declares has no row for it. `proob check` names each such file under **Deleted properties or config** and blocks (exit 1), with or without GitHub. Changing a property's `id` counts as deleting it, and deleting `proob/config.toml` blocks too.

A change also blocks when a property had a check on the base and has none on the head, whether the `proob:<id>` token, the test file or the adapter went, or when an edited `scope` matched a file before and matches none now. The gate names these under **Removed checks**. To find them it reads the base's files from git and scans them; it runs none of them, and reads nothing but that commit. A check or an `id` that the base branch itself changed since your branch left it is not held against you. Moving or renaming a check, or replacing a test with a proof, passes as long as the token is on the new check. A scope that matches nothing any more blocks; how to move the code a property covers is below.

That scan can miss a check in two cases: the base cannot be scanned at all, say because its `Cargo.toml` does not parse, or a symbolic link in it leads out of the repository, and the scan does not follow it. The gate then searches the base commit for the text `proob:<id>` of each property that has no check on the head. If the text is there:

- and the base could not be scanned, the property counts as having lost its check, and blocks. A pull request that repairs the base passes as long as it keeps the checks.
- and there are such links, it blocks only when the change touches a file with that text or one of the links. Otherwise a note names the property.

The text may never have been a check, say when it only stands in a document. The gate cannot tell, and a note says what to do: bind a check to the property, or, with such links, leave those files as they are. Replacing the links with the real files, in a pull request that touches none of those files, ends this for good.

proob refuses a symbolic link in place of `proob/`, `proob/properties`, `proob/config.toml`, or a property file: git reports a change behind a link under another path, where proob would not see it. A repository that has such a link replaces it with the real files in a pull request. The gate judges that pull request with the built-in defaults if the config was the link, and a note says when it cannot tell whether the change also deletes a property.

A change also blocks when it edits the plan and the code of one approved property together. The plan is what the approval is about: the property file, a setting in `proob/config.toml`, and the check. The code is every file the `scope` matches, before or after the change. This holds whoever wrote the change, and also after somebody approved the new plan in the same pull request, so that code which does not fit the plan cannot come with a plan bent to fit it. The gate names the files under **Plan and code changed together**.

A check shares its files with other tests, so proob compares the check itself. The rule is short:

- The check is the labelled test or proof with its attributes, the blocks around it, and each item it names itself: a helper, a generator, a constant or an import, in the same module or at the top of another file the approval covers, such as `tests/common/mod.rs` or `conftest.py`.
- Comments, layout and visibility (`pub`) do not count. A string does, because it can be a strategy, but a word inside one names nothing, not even in `"{MAX}"` or an f-string. Nor does a variable of the check, such as `result` in `let result = …`.
- It goes one level. What a helper uses in turn does not count, nor does anything that acts without being named: a glob import, a pytest hook, a statement at the top of a Python file, Go's `init`, or an entry in a Go `import` or `var` group.
- Settings count when they change how the check runs: pytest's own section, the default profile of `.config/nextest.toml` without its `overrides`, `.cargo/mutants.toml`, and Kani's tables in `Cargo.toml`. A TLA+ specification counts whole, with its `.cfg`.
- In a Rust file with the code and its unit tests, the check can use items of its own module only, and the rest of the file, less the modules under `#[cfg(test)]` or `#[cfg(kani)]`, is the code. An edit of the check alone is then a change of the plan alone.

Any other edit to a file the approval covers does not block. It reads `Re-approve (check amended)`, which warns, so a reviewer still has to look. An edit to a file the approval does not cover, such as `Cargo.toml` for a Rust test or a helper module of the code, changes neither. For a Verus proof nothing tells the check from its code: it warns, and a note says so. If the check could not be compared, because the base cannot be scanned or a file cannot be read as source, it counts as changed: the gate blocks and says what it could not read.

What to do when the gate blocks:

- Move the plan change to its own pull request, get it approved, merge it, and update the branch with the code.
- If the new plan fails on the old code, its own pull request reads `Broken`. Then merge four pull requests in this order: a waiver for the property together with its new wording, the new check, the code, and the removal of the waiver.
- To move or rename code a property covers, first merge a `scope` that lists the old and the new path, then move the code, then drop the old path.

It does not block a property that is new in the pull request or that nobody ever approved, or the first check of an approved property. In `proob/config.toml`, comments and `uncovered_ignore` do not count.

No flag overrides any of these: to retire a property or its check, merge the removal past the gate the way your branch rules allow any other blocked change (an admin merge, or a temporary rule change), and let the review of that change be the record.

The gate also blocks (exit 1) when a property the change affects is unverified: GitHub could not be read, because there is no remote or token, `origin` is on another server, it was unreachable or rate-limited, or the run spent its `call_budget`. Without those facts no verdict exists, so the gate cannot say the change is safe, and the headline says `cannot pass: N affected properties unverified`. An unverified property the change does not affect only warns. Re-run the job once GitHub answers; if the budget ran out, raise `call_budget` in `proob/config.toml`. Apart from the cases above, only a Broken property the change affects blocks.

A check that runs for a pull request and fails blocks it, also when the pull request edits the property, or when the property was already waiting for re-approval. Only two kinds of property may fail and pass: one nobody has ever approved, and one whose approved waiver is in force on the base. A waiver added in the same pull request excuses nothing yet, so merge the waiver first, in a pull request of its own. The same goes for any other edit to a waived property. Merge an approved edit to its wording in a pull request of its own, before a change that re-runs the failing check: approval on the open pull request alone does not put the edited waiver in force.

A gate that could not judge is red, never green:

- When the execute job fails, times out or is cancelled, the `proob gate` job still runs and fails, and says which of these happened. Fix the cause and re-run all jobs.
- A check that should have run for this change and left no result counts as a runner error, so its property reads `Broken`. This does not apply to a property that binds no check, one nobody has approved yet, or one whose approved waiver is in force. A tool missing on the runner was a runner error already.
- A pass counts only for the file contents the judge job sees. If a file of the check or of the rule's scope differed where the check ran, the pass counts as no result, and a note says so. Line endings do not count as a difference. Usual causes are a setup step in the execute job that regenerates a tracked file, and Git LFS or git-crypt set up in only one of the two jobs. Commit what the step generates, or set up both jobs alike.
- A result counts only when it is of the property's own kind. A property that names no `kind` is read as a test, so the result of a proof or a model bound to it counts as no result and blocks, whether it passed or failed. A note names the line to add, `kind = "proof"` or `kind = "model"`. That edit needs a new approval: merge it alone, in a pull request of its own, then update the blocked one. `proob validate` finds such properties before the gate does.
- `proob check` on your machine judges results only when you pass them with `--results`; without it, no check is expected to have run.

The gate runs only on pull requests into the default branch, and again when a pull request's base branch changes. GitHub keeps a check on the commit, so a pass against another branch would still count after a change of base. A pull request into another branch has no `proob gate` check: do not require one there. GitHub also runs the gate when someone edits a pull request's title or description, because one event covers all three.

These rules live in `.github/workflows/proob-gate.yml`, which a new version of the Action does not change. If the `judge` job in yours has no `if: always()`, make the edits under v0.2.5, "How to upgrade", in the [changelog](../CHANGELOG.md).

## proob on itself

proob guards its own code with the rules in [`proob/properties/`](../proob/properties/). This page keeps no copy of their status, because a copy goes stale. To see the current one, run `proob status` in an up-to-date clone of this repository, signed in to GitHub (`gh auth login`).

The latest run of [the evidence workflow](https://github.com/proob-ai/proob/actions/workflows/proob-evidence.yml) on `master` shows in its summary what each check found. The status table in that summary is one step behind, because a run cannot count its own results.

This repository has one maintainer, so every approval here is self-signed: the maintainer's own merge, with no second reviewer. The rules checked by a proof can therefore read `Checked (self-signed)` at best, and those checked by a test `Checked (tested, self-signed)`; a rule whose strength has no fresh nightly score also says `strength pending`. `Holds` needs a second maintainer, and no rule here reads it until one exists. An approved rule still blocks: a pull request that breaks one it affects cannot merge.

Only a merged pull request approves a rule. A commit pushed straight to `master` approves nothing, and a rule nobody has approved reads `Proposed` and does not block.

## Why a verdict can be trusted

No code path in the plugin or the Action can make a property render as approved because an agent acted. Approval is derived at read time from GitHub's review records. Evidence comes only from Action runs on the default branch, in a job that holds no token. The Action holds no write permission. The hooks are feedback on top of that, and they fail open.

The function that decides is `verdict`, in the crate `proob-core`. The crate that decides is verified with Verus under `--no-cheating`; here is the trusted base: [`crates/proob-trusted/README.md`](../crates/proob-trusted/README.md), two functions, `sha256` and `now_secs`. Six assertions define `Holds`, and each is an `ensures` clause checked on every pull request ([`ASSERTIONS.md`](../crates/proob-core/ASSERTIONS.md)):

1. `Holds` only when the property's current content was approved by an eligible review; a self-signed merge never counts.
2. `Holds` only when the bound check, `proob/config.toml`, and the evidence workflow are each approved by an eligible review.
3. `Holds` only when the property's kind is `proof` or `model`, the scope matches a file, and the latest default-branch evidence is fresh at the current hashes and positive; a test's passing run earns `Checked (tested)`, never `Holds`.
4. `Holds` only when a fresh score shows the check kills at least the floor of mutants.
5. `Waived` only with an approved waiver, an open issue, and an unexpired window.
6. Eligibility is sound, a direct push is never approved, and no verdict is ever an input.

For a proof, strength is measured by mutation under proof: proob changes the code under the proof and runs the verifier (Verus) or the harness (Kani) again. A change the proof still accepts is a specification that cannot tell right from wrong.

`cargo xtask sim` runs the whole lifecycle against local stand-ins for GitHub, the release server, and Claude Code's hooks, and checks that a set of adversarial cases never renders `Holds`.

## Limits

- A pull request re-checks a property only when it changes one of that property's files: the files its `scope` matches (before or after the change, so a file moved out of the scope counts), or the files its check is made of (its binding set; for Verus, the whole verified crate and the verified crates it reaches by path; see the Verus limit below for what is left out). It misses a break from anywhere else, such as a helper the scoped code calls or, for a test, an upgraded dependency: the gate passes and names the properties it did not re-check. The run right after the merge runs every check on your default branch, and so does the nightly run. That run warns about a failure but stays green; the property then reads `Broken`, and it blocks only a later pull request that changes its files without fixing it. To have a helper re-checked before the merge, include it in the property's `scope`.
- proob finds a check inside a git submodule when the submodule is checked out, but it does not compare such checks with the base, so the gate does not report one that a change removes.
- This repository has one maintainer, so its own properties can read `Checked (self-signed)` at best; its test-backed ones, `Checked (tested, self-signed)`.
- The evals that test the skills need an API key, and their scores vary between runs, so they are not a required check.
- GitHub disables scheduled workflows on a public repository after 60 days without activity. When the nightly run stops, scores go stale: `Holds` drops to `Checked (strength pending)`, and `Checked (tested)` to `Checked (tested, strength pending)`.
- mutmut needs `os.fork`, so Python checks are scored on Linux and macOS only.
- On Windows, only Python checks are tested. Rust checks fail there: nextest makes a directory named after proob's profile, `@tool:proob:check`, and Windows allows no `:` in a name. Use WSL, or let the workflows check them on Linux.
- proob does not measure yet whether a Go test can fail, so a Go property reads `Checked (tested, strength pending)` at best, and `/proob:verify` cannot score it.
- A Go check covers one build: the code for one operating system and processor and one set of build tags. Code in `x_linux.go` is checked only where the check runs on Linux, and code behind a tag only when `GOFLAGS=-tags=<tag>` is set, in the workflows' `execute` job too.
- A Go property is one top-level test function that uses rapid. testify suites and native fuzzing (`go test -fuzz`) are not supported, and a test that skips one of its subtests counts as not tested.
- A `TestMain` written to print a false result deceives `go test` itself. It is part of every check in its directory that your team approves, so review it there.
- A Go check is made of the file with the labelled test, rapid's saved examples for that test under `testdata/rapid`, and the other `_test.go` files of its directory that can change what the test does: those that declare a name used in a file already counted, and those that act without being named, such as one with `TestMain`, an `init`, a package-level `var` set by a call, or a method on a type of your code. Rapid follows symbolic links when it finds saved examples; proob stops discovery and asks you to replace a link in `testdata/rapid` or its path with a regular file or directory inside the project, rather than read an unbound file outside it. Rapid turns `/` and other punctuation in a subtest name into `_`, so the saved examples for `TestX/sub` cannot be distinguished by name from an independent `TestX_sub`; proob conservatively binds both to `TestX`, asking for unnecessary re-approval rather than missing a replay. An edit to any other test file asks for no new approval. Three things can change the test and are not part of the check: other files it reads (including other files under `testdata` and `//go:embed`), helpers in another package, and what a package does on import when only an uncounted test file imports it by name.
- A check that ends as `errored` can quote the end of the test runner's raw output, which can hold what your program printed, private data included.
- The workflows' `execute` job holds no credentials, so a Go project with private modules must vendor them.
- The code a proof covers can differ from the code you ship. Kani compiles with `cfg(kani)` on and Verus with `cfg(verus_only)` on, so a function with one body under that `cfg` and another without it is proved in the first form only. Any other `cfg`, such as a feature, can do the same when it decides what the module around a proof holds: `super::clamp` in the proof is then the `clamp` of that build. Look for a `cfg` on the code a proof names and on the modules around it.
- A Kani proof holds only within its harness's bounds, and Kani cannot run on Windows (see [Proofs on ordinary Rust](#proofs-on-ordinary-rust-kani)).
- A Verus proof trusts what its dependencies assume. `--no-cheating` covers only the crate the property is in: an `assume`, `admit`, `external_body` or `assume_specification` in a path dependency is accepted without a word. A change to a verified crate the proof reaches by path asks for re-approval; read it for new assumptions then. Some files a proof can depend on are not watched: `build.rs`, a crate on the way that is not itself verified, a file pulled in with `include!`, a crate reached through a symbolic link, one named by a `[patch]` in `.cargo/config.toml`, and, when the adapter's root is below the workspace's, a `vstd` version set in the workspace's `Cargo.toml`.
- A Verus check is errored when a macro that is not Rust's or Verus's own is on the labelled function or around it: such a macro can swap the function for another at the same source position, and Verus's log shows no difference. A macro in a `cfg_attr` counts even when its condition is off; put instrumentation on a wrapper that calls the function. proob knows macros by name, so a macro that is imported under one of theirs passes; look for one in the `use` lines (`use twin::verus;`, `use twin as clippy;`) and among the dependencies.
- Neither Kani nor Verus checks that an `unsafe impl` (such as `unsafe impl Send`) is sound, and proob does not report a new one.
- A TLA+ model holds for its spec over the constants in its `.cfg`, not for the code; a change to the modelled code only flags the spec for re-approval (see [Models of a design](#models-of-a-design-tla)). Alloy is not supported yet.
- Every runner proob starts (a test runner, Verus, Kani and CBMC, TLC) is held to a memory budget: once its process group's resident memory passes `PROOB_MEMORY_LIMIT_MB` megabytes, proob kills the group. The default is half the machine's physical memory; `0` turns the budget off. Spec mutants that run side by side share one budget. A run stopped for memory is reported as errored with the limit it passed, and a mutant stopped for memory counts as a timeout, never killed or survived. A score, or a Kani check, does not start when the volume it builds on has under 2 GB free.
