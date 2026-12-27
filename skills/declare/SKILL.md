---
name: declare
description: Propose a rule the code must keep, as one plain-language TOML file under proob/properties/, validated with proob validate and reviewed on GitHub, where the team approves, amends, or rejects it. The road is short for one rule: write one file, validate it, then /proob:falsify labels or writes its test and lets proob run and record it. With little money or time, take one rule all the way rather than skip a step. One command for every situation, no flags: without proob/config.toml it runs proob init and proposes from the whole picture; given a requirement (free text, an issue number, or a URL) it proposes for that; on a feature branch it proposes for the new code no property covers and supersedes properties the change made wrong; otherwise it proposes from the whole picture on a new branch. Use after /proob:sense, when a new requirement lands, when the session line says changed files have no property, or when asked to propose, declare, or add properties. The agent proposes; only a merged review approves.
argument-hint: "[requirement: text, #issue, or URL]"
allowed-tools: Read Glob Grep Bash Write Edit Skill
---

# proob declare

You propose; a human approves. Every file you write here is a proposal until
the pull request that carries it merges with a review, and proob derives
that approval from GitHub's records at read time, never from anything stored
in the repository. Nothing you do in this skill can make a property read as
anything but `Proposed`.

`$ARGUMENTS` is optional. When given, it is the requirement to declare: free
text, an issue number (`#123`), or a URL.

## One rule first

Take one rule all the way before you propose a second: write it (step 4),
validate it (step 5), then run `/proob:falsify <ULID>`, which ends when proob
itself has run the check and recorded the result. A counterexample is such a
result: report it, leave the code and the rule to the human, and go on. Then
come back for the next rule, up to the cap, and last for the pull request (step
6). When money or time is short, do fewer rules, never fewer steps, and say
which ones you left out.

When the user asked only for proposals, or proob has no adapter for the
language, do not run falsify: do steps 3 to 5 for all of them, then step 6.

## Rules that hold throughout

- Write only: new files under `proob/properties/`, the files `proob init`
  writes on a first run, and `proob/.cache/`. Never edit an existing property
  file, approved or not: to change one, propose a new file and say in the PR
  body which property it supersedes and why. The reviewer approves the new
  one; deleting the old file is a separate change the gate blocks, merged past
  it the way the team's branch rules allow any other blocked change.
- Never write `reviewed`, `waiver`, or `status` into a property file.
- In your own sentences, never use "holds", "verified", "guaranteed",
  "proven", or say that anything is approved. Those words may appear only
  inside a line you quote from the binary. The words for a proposal are
  `Proposed` and, where no adapter exists, `Not checked (no adapter)`.
- Quote the binary; never restate its numbers from memory. When
  `proob status --json` reports `verification.state` other than `verified`,
  label everything taken from it "local, unverified".
- Never push to the default branch, never merge, never approve, never post
  an approving review or comment.

## 0. Decide the mode

Run step 1's snippet first, then pick the first mode that applies. The
situation decides; there is no flag.

| # | Situation | Mode |
|---|---|---|
| 1 | `proob/config.toml` is missing | **first run**: init, then the full-repository flow |
| 2 | `$ARGUMENTS` is not empty | **requirement**: propose 1 to 3 properties for it |
| 3 | the current branch is not `$default` and it, or the working tree, changes something | **branch**: propose for its uncovered code, supersede what it made wrong |
| 4 | otherwise (the default branch, nothing changed) | **full repository**: picture, rank, cap, new branch, PR |

```sh
branch=$(git branch --show-current)
changed=$(git diff --name-only "$(git merge-base "$default" HEAD 2>/dev/null || echo HEAD)" 2>/dev/null; git ls-files --others --exclude-standard)
```

Mode 3 applies when `branch` is not empty, not `$default`, and `changed` is
not empty. A detached HEAD counts as a branch other than the default.

Begin your reply with one line that names the mode and why, in plain words:

- `declare: first run on this repository; running proob init and proposing from the whole picture`
- `declare: on main with nothing changed; proposing from the whole picture`

Modes 1 and 4 continue below. For mode 2 read
[reference/requirement.md](reference/requirement.md), for mode 3
[reference/branch.md](reference/branch.md); they take the place of step 2.
Steps 1, 3, 4, and 5 are shared.

## 1. Root, binary, default branch, first run

```sh
root=$(git rev-parse --show-toplevel) && cd "$root"
proob="${CLAUDE_PLUGIN_ROOT}/scripts/proob"; [ -x "$proob" ] || proob="${PROOB_BIN:-proob}"
default=$(git symbolic-ref -q --short refs/remotes/origin/HEAD 2>/dev/null | sed 's#^origin/##')
default=${default:-$(gh repo view --json defaultBranchRef -q .defaultBranchRef.name 2>/dev/null)}
default=${default:-main}
```

If `proob/config.toml` is missing, run `"$proob" init` and keep its output.
When the picture lists a Rust, Python or Go project below the root, read
[reference/first-run.md](reference/first-run.md) before you run it. Do not edit
what `init` wrote unless the user asks. An existing `proob/config.toml` is governed content: leave it alone.

## 2. Full repository (modes 1 and 4)

### 2a. The picture

Read `proob/.cache/sense/picture.md`. If it is absent, or its `commit:` line
names a commit that is not an ancestor of `HEAD`, invoke the `proob:sense`
skill, wait for it, then read the file.

### 2b. Choose

Collect what not to propose again (step 3). Candidates are the picture's
"Invariants (candidates for declare)" blocks. Rank by severity times
evidence: severity critical 4, high 3, medium 2, low 1; evidence is the
number of distinct cited sources (name, test, comment, doc, incident,
changelog); break ties toward the larger scope. Keep at most `proposal_cap`
from `proob/config.toml` (`grep '^proposal_cap' proob/config.toml`; 5 when
absent). Fewer is fine: propose nothing rather than something the picture
does not support.

Doubts come before the ranking. A doubt is a rule the picture says the code
already seems to break: a candidate whose evidence gives an input and a wrong
result or says it does not hold today, or a law the table calls broken. An
open question whether a behaviour is intended is a doubt only when the picture
names an input and what the code gives for it; without them it is a guess.
Up to 2 doubts take the first places under the cap, those with a named input
and wrong result before the others; the ranking fills the rest. In
`rationale`, name the input and what the code gives for it. Before you propose
a doubt, read the documentation, the examples and the existing tests of the
function or type it is about, and of the functions that return that type;
`rationale` names the place that shows the behaviour, or says that none does.
Propose it either way: the reviewer decides whether it is intended.
List every doubt the cap holds back under "Not proposed", with its input.

Also treat every law in the picture's "Interfaces and their laws" table as a
candidate, and keep at least one interface-law property among the proposals
whenever that table is not empty: implementations most often keep these laws
only in part.

## 3. What not to propose again

```sh
git log --all --oneline -1 -- proob/properties; git remote; ls proob/properties 2>/dev/null
```

When this prints nothing, nothing was proposed here before: go on, and say in
the PR body that rejected statements could not be checked. Otherwise collect
every statement already proposed, approved, deleted, or rejected, with the
snippets in [reference/dedupe.md](reference/dedupe.md). A candidate that means
the same as any collected statement, in any wording, is out. When in doubt, it
is a duplicate.

## 4. Write one file per proposal

A fresh ULID for each, which is also the file name:

```sh
ulid() { python3 -c 'import os,time;A="0123456789ABCDEFGHJKMNPQRSTVWXYZ";v=(int(time.time()*1000)<<80)|int.from_bytes(os.urandom(10),"big");print("".join(A[(v>>(5*i))&31] for i in range(25,-1,-1)))' 2>/dev/null || printf '0%s\n' "$(LC_ALL=C tr -dc '0-9A-HJKMNP-TV-Z' </dev/urandom | head -c 25)"; }
```

`proob/properties/<ULID>.toml` (`mkdir -p proob/properties` first; `init`
does not create it), these keys in this order and nothing else:

```toml
id = "<ULID>"
title = "<a few words, as a reviewer would name it>"
statement = "<one sentence>"
scope = ["<glob>", "<glob>"]
severity = "<low | medium | high | critical>"
rationale = "<why it matters, citing the evidence: files, tests, notes, the requirement>"
```

- `statement`: one sentence, present tense, plain language a teammate
  without a formal-methods background reads in one pass; it names a thing
  that must never happen or must always hold; no function, type, module,
  file, or framework names. "A withdrawal never leaves an account below
  zero", not "withdraw checks that balance covers amount".
- `scope`: root-relative globs that match tracked files today (in branch
  mode, committed files of this branch count). `*` does not cross `/`, `**`
  does; no leading `/` or `-`, no `..`; only letters, digits, and
  `/ . _ - * ? [ ] { } , @ + ~`. A scope that matches nothing renders
  `Broken` once approved, so check each file with `"$proob" --json hash
  <ULID>`: `scope_files` must list at least one file. An untracked file is
  not in `scope_files`, and no run can be about it, until you `git add` it; in
  branch mode commit the code first (step 6) or `git add` it, then check.
- `severity`: the evidence's guess (the picture's, the requirement's), checked against the
  consequence classes in sense's
  [picture template](../sense/reference/picture-template.md); `rationale` names the
  consequence. It is set here, before any check runs, and never changed after a result: the
  report ranks failures by it, and editing it changes the content hash, so earlier runs stop
  counting.
- `rationale`: cites the evidence by path, test name, note, or issue number;
  never the picture file itself; never a credential or a long token. A
  superseding property's rationale begins `Supersedes <old ULID>: `.
- `kind`: leave the key out and the bound check's adapter decides, unless
  `proob/config.toml` has an adapter with `language = "kani"` or `"tla"`, or
  the user asked for the proof route: then read
  [reference/kinds.md](reference/kinds.md). Without a tla adapter, never write
  `kind = "model"`: when a scope is protocol-shaped (concurrency, retries,
  idempotency, a state machine), say in one line that a model would fit and
  that `proob init --tla` opts in.
- No `"` or `\` inside a value; rephrase instead.

## 5. Validate

```sh
"$proob" validate; rc=$?
```

Fix and rerun until it prints `proob validate: ok`, then check every new
id with `"$proob" --json hash <ULID>` for a non-empty `scope_files`.

Next command: `/proob:falsify <ULID>` with the id you just wrote, before a
second proposal and before any pull request text.

## 6. Commit, pull request

When the rules you had time for have a recorded run, or the user asked only for
proposals, read [reference/pull-request.md](reference/pull-request.md): it
commits the proposals, writes the pull request, and says what your report
lists. In shadow (the file `.proob-shadow` exists at the root): skip branch,
commit, push, and PR; print nothing about reviewers; the files stay in shadow.

## 7. Report

First run `"$proob" validate` again and read its whole output, not only the
first line. It counts the checks without a current recorded run: an edit to a
check's files puts its run out of date, and a run that errored is none. It does
not count an edit to the code they check. After any of these, run `"$proob" run check --all --record`, or say how
many runs are out of date.

End with: these are proposals; each renders `Proposed` until a reviewer merges
the pull request. For each without a current recorded run, say so and why. The next
step is `/proob:falsify`: it labels a test that fits or writes a check, and
runs it with `proob run check`. A label alone checks nothing. It can run before
the review; its results are local and approve nothing.
