# Design: trace conformance, and the TLA+ binding changes that go with it

Status: proposal. Nothing here is built. The owner answered four of the open questions on
2026-12-13 and two more on 2026-12-25 (see "Decided by the owner"); one is deferred.

Scope: the field report's P8 (trace conformance), P2 (several cfgs per module), P3 (expected
violations), P4 option B (unchecked names in evidence), and P9 and P12 only as far as they fall
out of the trace design. The report came from one project: a multi-actor async queue that
journals every event to SQLite, a TLA+ spec of it with several cfgs (buggy variants that
reproduce known defects, the fixed protocol, a larger bound), and a hand-written validator that
replays the journals through a second encoding of the spec's state machine.

**Location.** This doc is in `docs/design/`, not `docs/plans/` where the repository's dated plans
live, because `/docs/plans/` is in `.gitignore`: plans there are private and never pushed. A
design the owner reviews on a pushed branch has to be tracked, and `git add -f` into an ignored
directory would contradict that choice. If the owner wants it beside the plans, it can be copied
there privately as `2026-12-12-001-feat-trace-conformance-design.md`.

## What proob must keep

- **It never guesses.** Every mapping, file, and name is written down by a person and approved.
- **One approved claim per binding.** A token binds one property to one check.
- **Evidence is reproducible and hashed.** The inputs a verdict rests on are in a hash the core
  compares.
- **Nothing writes to the user's repository except `adopt`.** Checks run in a temporary lab.

Where a proposal strains one of these, the section says so under **Strain**.

## Summary of decisions

| # | Decision | Core change (verified crate) | Evidence record change |
|---|---|---|---|
| 1 | Trace conformance as `kind = "trace"`, checked by TLC on a generated trace spec, the mapping written in TLA+ | `Kind::Trace`, never `Holds`; best verdict is the tested one, shown as `Checked (traced)` | new `kind = "trace"` records, which older proobs already skip |
| 2 | Several cfgs and expected violations as words on the token line: `cfg=` and `expect=violation` | `positive` takes the binding's expectation | none |
| 3 | Unchecked cfg names stay out of evidence; the PR comment derives them from the repository, only when asked (`unbound_cfg_names = true` in `proob/config.toml`; off by default) | none | none |
| 4 | P9: two properties, grouped in the comment by exact `(module, name)`; P12: optional code paths per event, informational | none | none |
| 5 | Journals are existing files outside the repository, in a directory the evidence workflow fills and names with `--journals` (or `PROOB_JOURNALS`); proob never runs a command to produce them, and journals are not in the binding set | none | each trace record lists every journal it read, with sha256 and event count |
| 6 | A commit to the scope after the journal set last changed reads `Re-record` | none (drift is computed from git and the records, as for models) | none |
| 7 | Trace checks run in the scheduled evidence run only, at first, not in pull-request checks | none | none |

## 1. Trace conformance (P8)

### The claim

A trace property states: *every recorded run in these journals is a behaviour of this spec.* It
is a claim about recorded runs, not about the code. The guide's sentence "No method checks that
arbitrary code conforms to a TLA+ spec, so proob does not claim one" stays true and stays in
the guide. A finite set of runs speaks for those runs only, as a property-based test speaks for
its sampled inputs, so a trace property never reads `Holds`, under any condition: `Holds` means
"for every run", and a trace check covers only the runs that were recorded. Its best verdict is
the tested one, rendered `Checked (traced)`.

What it adds over a model: the model is checked inside the cfg's small bounds; the journals come
from the real system, at real sizes, through code paths the spec abstracts. In the field report
the journals were what showed the spec matched the code (every journal of the test suite accepted,
one deliberately malformed one rejected, a model counterexample reproduced on the original code).

### Options for the checker

| Option | How it works | Verdict |
|---|---|---|
| **A. TLC on a generated trace spec** (the standard method: Cirstea, Kuppe, Merz, Loillier, *Validating Traces of Distributed Programs Against TLA+ Specifications*, 2024; the `tlaplus/Examples` trace specs) | The trace is a constant sequence of event records. A variable `l` counts consumed events. `TraceNext` is `Next` constrained so that each step either consumes event `l+1` through the action it maps to, or takes a hidden step. TLC explores every spec path consistent with the trace (breadth first). The trace conforms if some path consumes every event. | **Recommended.** Complete over the spec's nondeterminism, so a divergence is real. Same jar, same pinned release, same flags as the model check. |
| B. TLC `-simulate` on the same trace spec | Random walks of `TraceNext`, seeded. | Rejected. With hidden state (a mode the journal never records, an update with no event) a random walk takes a wrong branch and dead-ends, which reads as a divergence that is not there. A false `Broken` is worse than a slow check. Reproducible with a seed, but not complete. |
| C. Apalache | Symbolic: the trace length bounds the unrolling, an SMT solver finds an assignment. | Deferred. Handles large unconstrained hidden state better than TLC, but needs type annotations on the user's spec, supports a different subset of TLA+, and adds a second pinned toolchain (Apalache and Z3). Revisit only if a real trace explodes under TLC. |
| D. A hand-written replay (what the field report did) | A program re-encodes the spec's state machine. | Rejected. Two encodings of one design drift apart, which is the problem proob exists to stop. The report's validator also had to infer state the journal never recorded, and marked one check it could not see as unverifiable. Option A handles both without guessing: hidden state stays unconstrained and TLC tries every value. |

### The binding

A trace binding is a TOML file with a fixed suffix, `<name>.trace.toml`, under the TLA adapter's
root. Its first line is the token, `# proob:<ULID>`, so discovery stays what it is today: scan
files of one known extension for tokens. No journal, query, or mapping is ever inferred.

```toml
# proob:01KD2W7X8Y9Z0A1B2C3D4E5F6G
spec = "specs/Queue.tla"            # the spec module, root-relative
cfg = "specs/Queue_Trace.cfg"       # constants for the trace run (see "Bounds" below)
mapping = "specs/QueueTrace.tla"    # the user's mapping module, written in TLA+
journals = ["queue/*.sqlite"]       # relative to the journal directory, never a repo path

[source]
format = "sqlite"                   # or "jsonl"
query = "SELECT seq, run, kind, body FROM events"
order = "seq"                       # strictly increasing within a trace, else errored
instance = "run"                    # optional: one trace per value, checked separately
json = ["body"]                     # columns parsed as JSON

[events]                            # event kind (column `kind`) -> mapping operator
claim = "ClaimEv"
settle = "SettleEv"
ignore = ["ping"]                                 # consumed with every spec variable unchanged

hidden = ["Tick"]                   # spec actions that happen with no event
max_hidden = 2                      # at most this many hidden steps between two events
final = "Finished"                  # optional: the last state must satisfy this
```

For JSONL, `format = "jsonl"`, each line is one row, and `order` and `instance` name fields.

**Where the files are.** Journals live outside the repository (decision 5). The `journals` globs
are relative to a journal directory that proob is given at run time, with `--journals <dir>` or
the `PROOB_JOURNALS` environment variable, and never resolve outside it: a glob with `..`, an
absolute path, or a symlink that leaves the directory is refused by name. In the scheduled
evidence run, a step the user writes before the proob step fills the directory (downloads an
artifact, copies from a bucket, checks out a journals repository) and passes it on, for example
`journals: ${{ runner.temp }}/proob-journals` to the action. That step is part of the evidence
workflow, which is approved like any other, so changing *where* journals come from needs a review;
changing *which* journals are there does not. Alternatives, rejected for v1:

- A URL in `.trace.toml` that proob fetches: proob gains network access, credentials, and a
  download to pin, for what one workflow step already does.
- A GitHub Actions artifact name that proob reads: ties proob to one CI and its retention window;
  the workflow step can download the same artifact into the directory.
- A separate journals repository pinned by commit in the binding: journal changes would move the
  binding again, which the owner declined; a workflow step can still check one out into the
  directory.

**Why the mapping is TLA+, not TOML.** The spec abstracts the code: a real item id becomes
one of two model values, a free-text result becomes one of three outcomes. A TOML field-path language cannot express
that without growing into a second expression language, which proob would then have to define,
test, and explain. Instead each event kind names an operator of one argument, written in a
mapping module that `EXTENDS` the spec:

```tla
ClaimEv(e)  == Claim /\ held' = e.body.item
SettleEv(e) == \E o \in Results : Settle(o) /\ o = ResultOf(e.body)
```

The operator is an action: the spec's action plus constraints on the primed variables. A
variable the operator does not mention is unconstrained, which is how partial state works.
TLC checks the mapping with the same semantics as the spec, so a mapping error is a TLC error,
never a silent mismatch. This is the method of the paper above, with proob generating the
plumbing (the trace constant, `l`, the hidden-step counter, the acceptance check) and the user
writing only the operators.

### Where journals come from

The system under test writes the journal; proob only reads it. A system that logs nothing has
no journal, and a trace check cannot run on it. Three sources, best first:

1. **An event log the system already keeps.** The field case's SQLite queue table is one;
   event-sourced stores, audit tables, and outbox tables are others. The rows exist because the
   system needs them, so they are written where the state changes.
2. **Log calls added where each spec action happens**, usually switched on only in tests. The
   test suite, or a Hypothesis state machine, runs the system and writes journals, which are
   then kept outside the repository (a CI artifact, a bucket) and handed to the evidence run as
   files. v1 reads only existing journal files (decision 5).
3. **Ordinary application logs.** Usually too weak: free text, lines dropped or reordered under
   load, and not one line per state change.

**Lab and field.** A conforming journal shows only that the recorded runs followed the spec;
runs nobody recorded are not covered. Journals from tests are the lab. A journal copied from a
real run is closer to the field, but it is still that run only. This is why a trace property
never reads `Holds`.

**The log call is itself a claim.** A log call in the wrong place, for example `settled` written
before the database commit that then fails, makes the journal conform while the code is wrong.
So the log points and the mapping need review like the spec. Spec-mutant scoring catches a
mapping that constrains nothing; it does not catch a misplaced log call.

Trace checking fits systems that already journal, or whose owners will add log points. For the
rest, model checking plus tests stays the answer.

### What proob generates in the lab

1. Read each journal (in path order) with the declared query or line format, on a read-only
   copy in the lab. Split by `instance` when given. Refuse, as errored: a row whose `order`
   value is not strictly greater than the last; an event kind that is neither mapped nor in
   `ignore` (naming the kind and its first journal and row); an object key that is not a TLA+
   identifier; an integer outside TLC's range; a SQLite journal with a `-wal` or `-shm` file
   beside it (see "SQLite journals" below); no journal directory (neither `--journals` nor
   `PROOB_JOURNALS` given), or one that does not exist or is not a directory, named, never read
   as "no journals"; a glob that leaves the directory; an empty `journals` list, or a glob
   matching no file; a trace with no events (an empty JSONL file, or a query returning no rows), and a trace
   whose events are all of `ignore` kinds, each naming the journal and instance; an `[events]`
   table that maps no kind to an operator (only `ignore`, or nothing). An unmapped event is a gap
   in the mapping, not a divergence. The empty cases are refused because each would conform
   with nothing checked: an empty trace is accepted by any `Init`, and an all-ignored trace by
   any `Init` that leaves the variables alone, so each would be a silent pass.
2. Convert each row to a TLA+ record (objects to records, arrays to sequences, strings,
   integers, booleans; floats and `null` as below) and write a module `ProobTrace` holding the trace as a constant
   `Trace == << ... >>`. A constant, not TLC's JSON reader: the JSON reader lives in the
   Community Modules jar, a second tool to pin.
3. Write a harness module, `EXTENDS` the mapping module and `ProobTrace`:

   ```tla
   VARIABLES l, h
   TraceInit == Init /\ l = 0 /\ h = 0
   Event(op) == l < Len(Trace) /\ Trace[l+1].kind = op /\ l' = l + 1 /\ h' = 0
   TraceNext ==
     \/ Event("claim") /\ ClaimEv(Trace[l+1])
     \/ ...                                           \* one line per mapped kind
     \/ Event("ping") /\ UNCHANGED vars               \* each ignored kind
     \/ h < 2 /\ Tick /\ h' = h + 1 /\ UNCHANGED l
   Unfinished == l < Len(Trace) \/ ~Finished          \* checked as an INVARIANT
   ASSUME TLCSet(1, 0)                                \* registers start undefined
   Longest == IF l > TLCGet(1) THEN TLCSet(1, l) /\ PrintT(<<"k", l>>) ELSE TRUE
   ```

4. Run TLC with today's flags (`-workers 1 -fp 0 -seed 0`, fresh `-metadir`, its own
   `java.io.tmpdir`, the 30-minute limit, the memory budget), a cfg made from the trace cfg's
   constants with `INIT TraceInit`, `NEXT TraceNext`, `INVARIANT Unfinished`, `CONSTRAINT
   Longest` (proob's own, always true; the user's trace cfg still may not carry one), and
   `CHECK_DEADLOCK FALSE`.

**Reading the result, inverted on purpose.** TLC reporting `Unfinished` violated means some
spec path consumed every event (and reached `final`): the trace **conforms**. TLC finishing with
no error means no path got to the end: the trace **diverges**. Every other TLC outcome (parse or
semantic error, timeout, out of memory, unrecognised output) is errored, as today. Breadth-first
search with one worker makes all of it deterministic.

**Floats and nulls.** Real payloads carry timestamps and scores, so a float does not refuse the
journal: it becomes a TLA+ string holding its source text verbatim (`0.75` becomes `"0.75"`;
a SQLite `REAL` column, which has no source text, is written with Rust's shortest round-trip
form). Chosen over requiring the query to project floats away with `json_extract`, because a
JSONL journal has no query, and because TLC has no real numbers: nothing a mapping could do with
the value is lost. A mapping that needs a float's size decides it in the query, for SQLite
journals:

```sql
SELECT seq, run, kind, json_extract(body, '$.score') >= 0.8 AS confident FROM events
```

A `null` leaves its field out of the record; a mapping that reads that field gets TLC's error
naming it, which is errored, never a pass.

**SQLite journals.** A journal in WAL mode with an uncheckpointed `<name>-wal` beside it holds
rows that the main file alone does not show, so a copy of the main file would check a different
journal than the one on disk. proob refuses a journal whose `-wal` or `-shm` file exists, naming
it and saying to checkpoint (`PRAGMA wal_checkpoint(TRUNCATE)`) before handing the file over.
Rejected: copying the sidecars too, because then the bytes of the main file, which the record
hashes, are not the rows. Refusing keeps one rule: the file is the journal.

proob reads SQLite with `rusqlite` and its `bundled` feature, in `proob-adapters` only. The
trade-off against shelling out to the `sqlite3` command-line tool:

| | `rusqlite`, bundled | `sqlite3` CLI |
|---|---|---|
| Build cost | compiles the SQLite C amalgamation once (`cc` is already in the graph): tens of seconds on a clean build, roughly 1 to 2 MB in the binary (to be measured in slice 5) | none |
| Pinning | the SQLite release is fixed by `Cargo.lock` (`libsqlite3-sys`), the same on every machine | whatever is on `PATH`: macOS, Linux distributions and CI images ship different releases, and JSON functions need 3.38 or later; pinning it would mean a download and a checksum per platform, as for the TLC jar |
| Output | typed values, no parsing | text or `-json` output for proob to parse, one more classifier |
| `tool_versions` | `"sqlite"`: the linked library's version (`rusqlite::version()`), recorded on every trace record | `"sqlite"`: whatever `sqlite3 --version` printed |

The bundled library wins on reproducibility, which is the point of the evidence. Its cost is the
first new C dependency of the adapters, so it must pass `tools/crate-graph-check.sh` and be
approved in its own pull request. JSONL journals need neither.

**Locating a divergence.** The first diverging event is event `k+1`, where `k` is the most events
any path consumed. The first run already tracks `k`: `Longest` is a constraint that is always
true and prints on each new maximum (`TLCGet`/`TLCSet` registers, set to 0 by the `ASSUME`);
with one worker the last line printed is `k`. A second run, only for a diverging trace, has one
invariant, `AtK == IF l = k THEN PrintT(<<"enabled", Enabled>>) /\ FALSE ELSE TRUE`, where
`Enabled` is a record of `ENABLED` of each mapped operator applied to event `k+1` and of each
hidden action under its `h` bound. It stops at the first state in breadth-first order that
consumed `k` events, prints which actions are enabled there, and returns the shortest path to
it. With one worker, a fixed fingerprint and seed, and the same spec and trace, that state is
the same on every run: it is the one reported. Not an `ALIAS`: TLC 1.7.4 has no `ALIAS` (see
"Spike results"). The report:

```
diverged: queue/run-07.sqlite, instance run=7f3a…, event 41 of 118
  (seq 2207, kind "claim", mapped to ClaimEv)
  40 events matched; spec state after event 40 (first of the states TLC reached, breadth-first):
    /\ held = "i1"  /\ queue = << "i2" >>  /\ open = TRUE
  enabled there: SettleEv; hidden: Tick.  ClaimEv is not enabled.
```

TLC may reach the `k`-event prefix through several states. The report names the first of them in
breadth-first order, says so ("first of the states TLC reached"), and never claims it is the
only one. Under `witness = "seed_only"` the record keeps
the location line (journal, instance, event index, seq, kind) and withholds the state and the
event's payload, since journals can hold user data.

**Bounds.** A trace run explores only the paths the trace allows, so it can use constants far
larger than the model's: a real run has ten queued items where the model's cfg has two. The
trace cfg must not carry a state `CONSTRAINT` that the real system exceeds, or a conforming run
is cut off and reads as divergent. proob refuses a trace cfg with `CONSTRAINT` or
`ACTION_CONSTRAINT`, naming them, rather than guess which bound is safe. This is why the trace
binding names its own cfg: decision 2 and the trace design need the same schema change.

**Liveness.** A finite journal says nothing about liveness. A trace check checks that each
journal is a prefix of a behaviour, plus `final` when given. Temporal properties are never
checked on traces, and the guide must say so.

**Cost.** One TLC run per trace (per journal, or per instance), two for a diverging one,
sequential, at about a second each (JVM start dominates up to 10 000 events; see "Spike results"): a suite of a few hundred journals takes several minutes. So trace checks run in the
scheduled evidence run only, at first; pull-request checks do not run them (decision 7).
Batching all traces into one TLC run (an `Init` that picks the trace) is a later optimisation,
not part of the first slice.

### Evidence

**Journals are outside the binding set.** The binding set is the `.trace.toml` (with its
`journals` globs), the spec and every module beside it that it reaches, the mapping module, and
the trace cfg. Those move the binding hash and need re-approval; a journal's bytes do not. Adding,
changing, or deleting a journal needs no review (decision 5).

**Every record lists its journals.** The risk the owner accepted is that a failing journal can
disappear without review. The record carries it instead: each trace record lists every journal it
read, by its path in the journal directory, with its sha256 (`proob-content-v1`: JSONL normalised
as text, SQLite as raw bytes) and its event count. The run compares that list with the last trace
record of the same binding and says, by name, in its output, the PR comment, and `proob status`:

```
journals changed since the last run (2026-12-24, a1b2c3d):
  missing   queue/run-07.sqlite   sha256 9f2e…, 118 events, diverged last run
  changed   queue/run-03.sqlite   sha256 41c0… -> 7d88…
  2 of 14 journals, fewer than last run (16)
```

A journal that is new is listed too, as informational. The property's verdict carries the notice
(`Checked (traced, journals changed)`), so it never reads as a quiet pass. One case is stronger:
a journal that **diverged** in the last record and is missing now keeps the property `Broken`.
This run's record lists the journal as `missing`, with no outcome for it, and writes no
`Violation`: nothing was measured on it. The property stays `Broken` because the latest
measurement of that journal is the earlier divergence, and the verdict cites that record (its id
and commit). It renders `Broken (diverging journal missing: queue/run-07.sqlite)`, and clears when
a run reads the journal again and it conforms, or when the binding is re-approved. That closes the case the old design put journals in the
binding for: deleting the one journal that diverges.

What this does **not** catch: a journal deleted, or never handed over, before any run saw it; a
conforming journal that goes missing reads as a notice for the run that finds it, and after that
the smaller set is the new baseline, so the record history, not the verdict, is where it shows;
and a journal directory filled from a source the reviewer never sees. Review of the evidence
workflow's fetch step is the only guard on the last.

**Strain.** "The inputs a verdict rests on are in a hash the core compares" holds for the binding
only: journals are hashed in the record, but the core never compares them against an approved
value. The comparison above is an adapter-side check on top of the core, not part of the proof.
Journals no longer sit in the repository, so their size and any user data in them stay out of it;
the user decides where they are kept, proob only reads them. SQLite bytes change on `VACUUM` with
the same rows, which reads as `changed`; that errs on the safe side.

**The record.** A new evidence kind, `trace`, with two new outcomes:

```json
{"kind": "trace", "outcome": {"result": "conforms", "traces": 412, "events": 50318}, "journals": [{"path": "queue/run-01.sqlite", "sha256": "…", "events": 97}, …], "spec_hash": "…", …}
{"kind": "trace", "outcome": {"result": "diverged", "witness": "diverged: queue/run-07.sqlite …"}, "journals": […], …}
```

Compatibility: `parse_line` reads `kind` before deserialising and keeps a kind it does not know as
`UnknownKind`, so an older proob skips every trace record and never meets the new outcomes.
`deny_unknown_fields` stays as it is. No field is added to existing kinds, and `schema_version`
stays 1.

**In the core.** `Kind::Trace` joins `Test`, `Proof`, `Model`. `conforms` becomes `NoViolation` and
`diverged` becomes `Violation`, so `PrimaryOutcome` is unchanged. `verified_kind` keeps excluding
it, so assertion 3 still forbids `Holds`; the verdict is `Checked { tested: true, .. }` with its policy
row (no new `Verdict` variant, no new policy row); `positive` and `negative` gain the `Trace` rows, and the renderer says "traced" instead of "tested" for this
kind. A `diverged` record makes the property `Broken`. Journals do not arrive through pull
requests, and pull-request checks do not run traces, so a divergence is found by the scheduled
run that first reads the journal; from then on the existing `broken_affected` row blocks pull
requests that touch the property's scope. A diverging journal that is missing from a later run
keeps the property `Broken` (see "Every record lists its journals"): the verdict rests on the
earlier record that measured the divergence, and the later record writes no `Violation`. The alternative, mapping trace to
`Kind::Test` with no core change, is rejected: the type would then say a trace is a test, and the
score below is not a test's score.

**Strength.** Scoring mutates the spec with the existing `tla-spec-mutants-v1` mutator (never the
mapping module or the cfg) and runs the trace check on each mutant: a mutant some journal no
longer conforms to is killed; one every journal still conforms to survived. A survivor means no
journal exercises that part of the spec, which is the right question to ask of a set of
recordings.

**Drift.** Recorded journals do not change when the code does, so a re-run on the default branch
re-checks old recordings against new code without noticing. So the model's drift rule applies
(decision 6). Journals are not in git, so the count starts at the commit of the first trace
record whose journal list (paths and sha256s) equals the current one: the run at which proob
first saw this journal set. A trace property whose scope has commits since then reads
`Re-record (code changed since the journals: n commits)`, as a model asks for re-approval on
drift. New journals, or changed bytes, reset the count; the same files handed over again do not.
Computable from git and the records, no guessing.

### Reproducibility

Same jar and release as the model check (recorded in `tool_versions`), the SQLite library version
recorded beside it, journals read in path order, rows in the declared strictly increasing order,
the query run with `PRAGMA query_only` on a copy opened read-only, TLC breadth-first with one
worker, fixed fingerprint and seed. Two runs on the same binding set and the same journals (the
sha256s in the record) give the same outcome and the same report.

**Strain.** The query is user SQL run by proob. It runs on a copy, read-only, in the lab, so it
cannot change the repository; it can still be slow. It is bounded by the run's time limit.

### Expected divergence

The field report's other half: a journal replayed on the original code must be *rejected*. This
uses decision 2's `expect` word: a trace binding whose token line reads `# proob:<ULID>
expect=violation` is positive when the trace diverges (P3 for traces).

## 2. Several cfgs per module (P2) and expected violations (P3)

Both are about what TLC runs for a bound name, so they are one change to the token line.

### Options

| Option | Syntax | Verdict |
|---|---|---|
| **A. Words on the token line** | `\* proob:<ULID> cfg=Queue_Stock.cfg expect=violation` | **Recommended.** |
| B. Fields in the property file | `model = "Queue_Stock.cfg"`, `expect = "violation"` in `proob/properties/<id>.toml` | Rejected: the property file is the language-neutral statement; what a check runs belongs with the check, inside the binding set the binding hash covers. |
| C. A list of cfgs per token | `cfg=A.cfg,B.cfg` | Rejected: several claims under one binding. |

### Syntax

```tla
\* proob:01KD...A                                       (today: Queue.cfg, must hold)
\* proob:01KD...B cfg=Queue_V2.cfg                      (must hold under Queue_V2.cfg)
\* proob:01KD...C cfg=Queue_Stock.cfg expect=violation  (must be violated under Queue_Stock.cfg)
SafeRelease == released => settled
```

- Words after the token are `key=value`. Keys: `cfg`, `expect`. `cfg` is a file name beside the
  module (no `/`), ending `.cfg`, that exists. `expect` has one value, `violation`. An unknown key,
  a repeated key, or a bad value is a token problem that refuses discovery, as a malformed token
  does today; it is never ignored.
- Several tokens may stand above one definition, each with its own ULID, so each is its own
  property, binding, and claim. One approved claim per binding holds.
- A bare token means exactly what it means today. Its check reference stays `<module> <Name>`,
  its binding set and binding hash are unchanged, and no approved property needs re-approval when
  this ships.
- With `cfg=`, the check reference is `<module> <Name> <cfg>`, and the binding set holds that cfg
  instead of `<Module>.cfg`, which then need not exist.

### Expected violation

The claim: *under these constants, TLC finds a violation of this name.* It is how a found design
bug becomes a regression check: the buggy variant must keep failing, so a later refactor of the
spec that hides the bug is caught.

- Positive outcome: `Violation` of the bound name. `NoViolation` is negative (`Broken`: the bug no
  longer reproduces). A violation of another name, a deadlock, and every errored case stay errored.
- **In the core:** the binding carries its expectation (`Holds` or `Violated`), read from the
  token at read time, and `positive` and `negative` (`proob-core/src/specs.rs`) take it as a third
  argument: for `Violated`, `Violation` is positive and `NoViolation` negative.
  Assertion 3 becomes: positive is *verified* for a proof; for a model, *no violation*, or, when
  the approved binding expects one, *a violation of the bound name*. The proof obligation changes
  with it, and `cargo xtask sim` gains a case: an expect-violation binding with a no-violation
  record never reads `Holds`.
- **Evidence:** unchanged. The record says what TLC found (`violation` with its trace). The
  expectation is not in the record; it is in the token, and the binding hash ties the record to
  that token. So the record never says anything TLC did not.
- **The counterexample as regression artifact.** TLC breadth-first with one worker returns the
  same shortest counterexample on every run, so the counterexample is reproducible from the
  binding alone: the binding is the regression artifact. The record keeps the capped trace it
  keeps today; the evidence workflow also uploads TLC's full trace as a plain file in the same
  artifact, outside the records file, for a reader who wants all of it. Pinning the trace's hash
  was rejected: any edit to the spec changes the shortest path while the bug is still there.
- **Rendering.** `Holds` next to an invariant's name reads as "the invariant holds", the opposite
  of this claim. The core verdict stays `Holds`; every surface that shows the verdict of an
  `expect=violation` binding (the PR comment, `proob status`, `proob run`, the shadow report)
  renders it `Violation reproduced (expected)`, and its negative `Broken` as `Broken (violation no
  longer reproduced)`. The same for a trace binding: `Divergence reproduced (expected)`.
- **Strength:** a spec mutant is killed when the bound name is no longer violated (the mutation
  removed the bug's path). Same mutator, outcome inverted.

### What re-approval each change triggers

| Change | Binding hash changes for | Re-approval |
|---|---|---|
| Ship the new token grammar | nobody | none |
| Add a token with `cfg=` or `expect=` | every property bound in that module (its text changed) | those bindings, as for any edit to a `.tla` file today. **And an older proob breaks:** see below |
| Add a property with `kind = "trace"` | none (new property) | the new property and binding. **An older proob refuses the property file:** see below |
| Edit a cfg named by `cfg=` | the properties naming it | those bindings |
| Add, change, or delete a journal | nobody (journals are outside the binding) | none; the next trace record lists it by name, and a missing diverging journal keeps `Broken` |
| Change where the evidence workflow gets journals | nobody | the evidence workflow, as any edit to it |
| Edit the mapping module or `.trace.toml` | that trace property | that binding |
| Edit the spec | model and trace properties that reach it | those bindings |
| Commit to the modelled scope | none | model: spec drift, as today; trace: `Re-record` |

**Older proobs.** "Re-approval: nobody" is true, but adopting the new words is not free for a
repository whose gate or evidence workflow pins an older proob. An older TLA adapter reads
everything after `proob:` as the ULID, so `\* proob:<ULID> cfg=X.cfg` fails to decode
(`binding token ... is not proob:<ULID>`). That token problem refuses discovery, and today a
refused discovery stops every command in the repository, not only the TLA+ ones (the report's
P5). An older proob also refuses a property file with `kind = "trace"`, since `kind` is a closed
enum; it never reads `.trace.toml` files at all. So the rule for users, which the guide and the
release notes must state: upgrade the pinned proob in the gate and the evidence workflow (in a
pull request of its own, approved, merged) before the first token with words or the first trace
property lands. `proob validate` in the new release says so when it sees the words and the
repository's workflows pin an older release. Nothing in a new proob can make an old one accept
the words; making old tokens tolerant would have needed a grammar slot that does not exist.

## 3. Unchecked names in evidence (P4, option B)

Today a model check runs only the bound name, and since v0.2.3 `proob run` prints the cfg's other
names after the outcome by default (`no violation; not checked here: TypeOK, Live`,
`crates/proob/src/cli/run.rs:432`), text only. Whether that line should become opt-in too is a
separate question to the owner; this design does not change it.

| Option | Verdict |
|---|---|
| A. Text output only (shipped in v0.2.3) | Keep. |
| B. An `unchecked` field in the evidence record, shown in the PR comment | Rejected. |
| **C. The PR comment derives the list from the repository** | **Recommended**, on top of A. |

Why not B: a record says what was measured, and these names were not measured. Adding a field to
`model` records also breaks every older proob that reads them, because `EvidenceRecord` refuses
unknown fields; it would need a reader release before the writer release. And the list is not a
fact about a run: it follows from the cfg and the tokens, both in the repository at the head
commit.

C: the gate already lists code with no property. When asked, it adds, informationally and never
changing a verdict, each cfg's `INVARIANT` and `PROPERTY` names that no token binds: `Queue.cfg checks names
no property covers: TypeOK, Live`. That answers the report's worry (a property reads `no
violation` while a sibling invariant fails) by pointing at the sibling until someone binds it,
which is how a sibling gets checked. The owner decided it is off by default and shown only when
asked: `unbound_cfg_names = true` in `proob/config.toml`, beside `uncovered_ignore`, which already
shapes the gate's "New code without a property" list. A `check = "all"` option was rejected: it
would be several claims under one binding.

## 4. One property on a model and on the implementation (P9), and actions to code (P12)

**P9.** The report wanted one property bound to a model check and a test (`checks = [model,
test]`). That is two claims under one property, which proob does not allow, and each has a
different best verdict (`Holds` and `Checked (traced)`), so one verdict could not report both
honestly. What falls out of the trace design instead: a trace binding may name one invariant of
the spec, `invariant = "SafeRelease"` in the `.trace.toml`, checked on every state of
every trace. The claim stays one sentence: *recorded runs are behaviours of the spec in which
SafeRelease holds.* This adds information the model cannot give: the traces run past the
model's bounds. The PR comment groups properties that name the same `(module, definition)`,
an exact match, never a guess:

```
SafeRelease (specs/Queue.tla)
  model, Queue_V2.cfg          Holds
  model, Queue_Stock.cfg       Violation reproduced (expected)
  412 recorded runs            Checked (traced)
```

The report's property-based tests that re-encode the invariant are not replaced by this: v1
reads only existing journal files (decision 5), and journals produced by proob running a command
remain a possible later step.

**P12.** Each event kind in `[events]` may carry the source files that emit it, as paths, not
lines (lines move with every edit):

```toml
[events]
claim = { op = "ClaimEv", code = ["src/queue/worker.py"] }
```

proob checks that each path exists and matches the property's scope, and the divergence report
names it ("event 41 `claim`, emitted by src/queue/worker.py"). The paths are informational: they
are part of the `.trace.toml`, so the binding hash covers them, but no verdict depends on them.
Having `/proob:declare` propose a mapping is fine: a proposal is reviewed like any other.

## Staged implementation plan

Each slice ships alone, behind nothing, with its test.

0. **Spike, not merged. Done 2026-12-12; see "Spike results".** On the pinned TLC 1.7.4, confirm
   the pieces the trace design leans on: the inverted acceptance invariant, `TLCGet`/`TLCSet`
   registers for the longest prefix, enabled actions at the divergence, and how TLC handles a
   10 000-event trace constant. *Test:* a three-action fixture spec and three hand traces
   (conforms; diverges at event 4; conforms only through one hidden step), each giving the
   expected outcome and prefix.
1. **`cfg=` on the token (P2).** Adapter only: grammar, check reference, binding set. *Test:* two
   tokens on one definition with two cfgs give two bindings with different binding sets; a bare
   token's check reference and binding hash equal a golden value from before the change; unknown
   key, repeated key, `/` in a cfg name, missing cfg are each refused by name.
2. **`expect=violation` (P3).** Core `positive` with the expectation, its proof, the assertion text,
   the sim case; adapter judging and the inverted score. *Test:* the Verus proof; sim: no-violation
   record on an expect-violation binding never `Holds`; adapter: the fixture's buggy cfg is
   positive, its fixed cfg negative.
3. **Unbound cfg names in the PR comment (P4, C).** Land the text-only branch, then the derived
   comment line, off by default. *Test:* a cfg with three names, one bound, lists nothing by
   default and the other two with `unbound_cfg_names = true`; never changes a verdict.
4. **Trace check, JSONL, a journal directory.** `.trace.toml` discovery, mapping operators, the
   generated harness, one TLC run per trace, `conforms` and `diverged` with the location report,
   `Kind::Trace` in the core with the tested verdict, evidence kind `trace` with its journal list,
   `--journals` and `PROOB_JOURNALS`. *Test:* fixtures for conforms, diverges at a known event
   (golden report), no journal directory errored by name, a missing directory errored by name, a
   glob with `..` refused, the record's journal list golden (paths, sha256s, event counts),
   unmapped kind errored, empty glob errored,
   a journal with zero events errored by name, a journal of only `ignore` kinds errored, an
   `[events]` table with no mapped kind errored, non-increasing order errored, a float in a JSONL payload checked as its string;
   an older-proob golden that skips a trace record.
5. **SQLite source.** A read-only copy, `query_only`, declared `order`, `instance` split, SQLite
   version in `tool_versions`. *Test:* a two-instance SQLite fixture gives two traces; a write
   statement in `query` is errored; a query returning no rows is errored by name; a journal
   with a `-wal` file beside it is refused by name; a
   `REAL` column and a JSON float both become the expected strings; the journal file's bytes are unchanged after the run.
6. **Hidden actions, `final`, and `expect=violation` for traces.** *Test:* the hidden-step fixture
   conforms only with `max_hidden >= 1`; a truncated journal fails `final`; a known-bad journal
   with `expect=violation` is positive.
7. **Trace score, `Re-record` drift, journal-set comparison, `invariant =`, grouping, code
   paths.** *Test:* a spec mutant the journals never exercise survives and one they do is killed;
   a scope commit after the journal set last changed reads `Re-record`, and the same set handed
   over again does not reset it; a missing and a changed journal are each named in the output and
   the comment golden; a diverging journal missing from the next run keeps `Broken`; the grouped
   comment golden.
8. **Later, not planned:** journals produced by proob running a command (not v1, decision 5),
   trace checks in pull-request checks (decision 7), batching traces into one TLC run, Apalache.

## What this guards against

Hillel Wayne's [Formal Methods Theater](https://buttondown.com/hillelwayne/archive/formal-methods-theater/)
(2026-12-10) lists signs of performative verification, among them not knowing what properties
were proved and having no answer to "what if the spec doesn't match the code?" ("what if the AI
mistranslated the code into the spec/proof language?"). Trace conformance is one answer to that
question; four mechanisms keep its result, and the model's, from claiming more than they show:

- **The `Checked (traced)` ceiling.** A trace property never reads `Holds`, whatever passes, so a
  finite set of recordings is never reported as a proof (assertion 3, `verified_kind`).
- **Naming unbound cfg names.** `no violation; not checked here: TypeOK, Live` in the text output
  (v0.2.3) and the derived PR-comment line, when asked for, stop `no violation` of one name
  being read as the cfg, or the spec, holding.
- **`Re-record` on scope drift.** Journals recorded before the code changed no longer speak for
  it; the property says so instead of keeping a verdict about code that is gone.
- **The journal list in every record.** Journals sit outside review, so each record names every
  journal it read, with its hash, and a missing or changed journal is named in the next run
  instead of disappearing quietly; a missing diverging journal keeps `Broken`.
- **Spec-mutant scoring of traces.** A mapping that constrains nothing (`ClaimEv(e) == Claim`),
  or journals that never reach part of the spec, let mutants
  survive. Hand-written or AI-written, a vacuous mapping shows up as a low score, not as a pass.

What none of them catches: a spec and mapping that are wrong together in a way the journals agree
with. That is what review of the binding is for.

## Spike results

Slice 0, run 2026-12-12 on `tla2tools.jar` 1.7.4 (sha256 `936a2620…0e88`, matching
`tools/tla.toml`; banner `TLC2 Version 2.19 of 08 August 2024 (rev: 5a47802)`), OpenJDK 25,
`-workers 1 -fp 0 -seed 0`, a fresh `-metadir` per run. Fixture: two variables, three actions
(`Inc` and `Fire` journalled, `Arm` hidden), the harness above with `max_hidden = 1`.

| Check | Result | TLC output it rests on |
|---|---|---|
| a. Conforming trace (5 events, one `ping`) | pass: conforms | `Error: Invariant Unfinished is violated.` |
| a. Diverging at event 4 | pass: diverges | `Model checking completed. No error has been found.` |
| a. Needs one hidden step, `max_hidden = 1` / `0` | pass: conforms / diverges | the error trace has the `Arm` step between events 2 and 3; with `0`, `No error has been found.` |
| b. Longest prefix | pass, after a fix: k = 3 (diverge-at-4) and 2 (hidden, `max_hidden = 0`), same output on a re-run | last line `<<"k", 3>>`. Without the `ASSUME`: `Error: TLCGet(1) was undefined.` |
| b. Shortest path to the k-state | pass: 4 states (`l` = 0..3), the first k-state in breadth-first order | `Error: Invariant AtK is violated.` |
| c. `ALIAS` | **fail: not in 1.7.4** | `TLC found an error in the configuration file at line 3` (the `ALIAS` line); `ModelConfig` lists no `ALIAS` keyword |
| c. `ENABLED` in the locating invariant (replaces `ALIAS`) | pass, no extra run | `<<"enabled", [IncEv \|-> FALSE, FireEv \|-> FALSE, Arm \|-> TRUE]>>` |
| d. 10 000 events, conforming (309 KB module) | pass: parses; 29 998 distinct states, 1.2 s wall, 357 MB peak RSS | `Invariant Unfinished is violated` |
| d. 10 000 events, diverging at 9 990 | pass: 29 969 distinct states, 0.9 s, 292 MB; prefix run k = 9 989, 1.0 s; locating run 1.3 s, 363 MB | `<<"k", 9989>>` |
| d. 10 000 events with a five-field payload (1.25 MB module) | pass: 1.7 s, 667 MB peak RSS | `Invariant Unfinished is violated` |

Consequences, already folded in above: the registers need `ASSUME TLCSet(1, 0)`; the prefix is
tracked in the acceptance run itself, so a diverging trace costs two runs, not three; enabled
actions come from `ENABLED` in the locating invariant, not `ALIAS`, and the per-action fallback
is not needed. Two notes for slice 4: the locating run's error trace holds every state up to the
divergence (9 990 states, 1.4 MB of output at k = 9 989), so proob reads only its last state; and
`Longest` prints one line per new maximum (k lines), harmless but worth printing once at the end
if it ever shows in run time. Peak memory grew with the module's size at the same state count (357 MB at
309 KB, 667 MB at 1.25 MB): the memory budget, not the event count, is the limit to watch.

## Decided by the owner (2026-12-13)

1. **A trace property never reads `Holds`.** At best it reads `Checked (traced)`. `Holds` means
   "for every run", and a trace check covers only the runs that were recorded. (Decision 1.)
2. **proob does not run a command to produce journals, in v1.** It reads existing journal files
   only. Running the test suite or a Hypothesis machine to write journals stays a possible later
   step. (Decision 5; where the files live was decided on 2026-12-25, below.)
3. **Code changes after the journals were recorded ask for new recordings:** the property reads
   `Re-record`, as a model asks for re-approval on drift. (Decision 6.)
4. **Trace checks run in the scheduled evidence run only, at first.** They do not run in
   pull-request checks. (Decision 7.)

## Decided by the owner (2026-12-25)

5. **Journals stay outside the repository.** They are not committed and not in the binding set;
   the evidence workflow hands them to proob as a directory (decision 5, "Where the files are").
   The owner accepted that a failing journal can then disappear without review; each trace record
   lists the journals it read, and a missing or changed one is named, never a quiet pass ("Every
   record lists its journals").
6. **The comment line for unbound cfg names is shown only when asked:** off by default,
   `unbound_cfg_names = true` in `proob/config.toml` turns it on (decision 3). Whether `proob
   run`'s own "not checked here" line becomes opt-in is asked separately.

## Open questions for the owner

1. **Is `.trace.toml` under the TLA adapter's root the right home**, or should trace bindings live
   under `proob/`? **Deferred by the owner.** The design keeps them beside the spec, so the binding
   set is local, as the working assumption.
