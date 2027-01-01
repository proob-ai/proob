# A TLA+ model, for a `kind = "model"` property

Read this for a `kind = "model"` property; the steps are falsify's own (`SKILL.md`). Everything
`SKILL.md` says holds here too.

## 1M. Which properties

Every `kind = "model"` property when `proob/config.toml` has an adapter with
`language = "tla"` gets a TLA+ spec (step 3M), even when the code's own language has no adapter: a
spec models code in any language. With no tla adapter it stays unbound until the human opts in
with `proob init --tla`: name it and move on.

## 3M. Write one TLA+ model

Read the convention below first. A model checks
the design the scoped code implements, not the code: TLC explores every state of your spec over
the constants in its `.cfg`, and nothing else. So the spec, its constants, and what it leaves
out are what the team approves:

- Read the scoped code until you can name its protocol: the processes or actors, the state each
  keeps, the messages or steps that change it, what can interleave, fail, or repeat. Model what
  the code does, not what the statement hopes; a spec of the intended design that the code does
  not follow checks nothing the team ships.
- Write `proob/specs/<Module>.tla` and `proob/specs/<Module>.cfg` beside it. One module per
  protocol: properties about the same protocol share it, each with its own token above its own
  definition, so the reviewer reads one model of one design. A second, unrelated protocol gets
  its own module. Say which you chose and why in the PR.
- Every action gets a TLA+ comment citing the code it models (`\* models lockd/server.py:14-22,
  handle ACQUIRE`). A step of the code you abstracted away, merged, or left out is named in a
  comment too.
- The bound definition is the statement's design invariant (`MutualExclusion == …`) or temporal
  property, written at the start of a line with no parameters, with `\* proob:<ULID>` directly
  above it. It says what the statement says and nothing weaker: an invariant implied by the
  type alone, or one no action can reach, checks nothing.
- Constants small enough for TLC to finish in minutes, large enough to reach the case the
  statement is about (two processes for mutual exclusion, at least one retry for idempotency, a
  crash for recovery). Next to each constant in the `.cfg`, a `\*` comment says why that value.
  The `.cfg` names `SPECIFICATION` (or `INIT` and `NEXT`), the constants, and the bound name
  under `INVARIANT` or, for a temporal property, `PROPERTY`.

## The convention

A line `\* proob:<ULID>` holding only the token, directly above the definition it binds: an
invariant or temporal property with no parameters, written at the start of a line
(`MutualExclusion == …`), in a `.tla` module under `proob/specs/` with a `.cfg` of the same
base name beside it. A token above an operator with parameters, a `VARIABLE` line, or nothing
is a token problem `validate` names. The property must say `kind = "model"`, and
`proob/config.toml` must carry an adapter with `language = "tla"` (`proob init --tla`).

Correct (after `tests/fixtures/tla-spec/Mutex.tla`, statement "Two clients are never inside
their critical sections at the same time", scope the lock server and its client):

```tla
---- MODULE LockService ----
\* The lock protocol of lockd/: one server grants a single lock; clients ask, retry, and release.
\* Left out: the network (a request is delivered once, whole, in order) and client crashes.
EXTENDS Naturals

CONSTANT Clients

VARIABLES pc, holder

vars == <<pc, holder>>

Init == /\ pc = [c \in Clients |-> "idle"]
        /\ holder = "none"

\* models lockd/server.py:12-17, handle ACQUIRE: grant only when no one holds the lock;
\* a denied client stays waiting and asks again (lockd/client.py:9-11).
Acquire(c) == /\ pc[c] = "idle"
              /\ holder = "none"
              /\ holder' = c
              /\ pc' = [pc EXCEPT ![c] = "crit"]

\* models lockd/server.py:19-22, handle RELEASE from the holder (lockd/client.py:14).
Release(c) == /\ pc[c] = "crit"
              /\ holder = c
              /\ holder' = "none"
              /\ pc' = [pc EXCEPT ![c] = "idle"]

Next == \E c \in Clients : Acquire(c) \/ Release(c)

Spec == Init /\ [][Next]_vars

\* proob:01K8V5NQ4A0F3R7Y2M9D6P1XTA
MutualExclusion == \A c, d \in Clients : (pc[c] = "crit" /\ pc[d] = "crit") => c = d
====
```

```
\* LockService.cfg
SPECIFICATION Spec
\* Three clients: two are the least that can collide; a third waits while the lock changes hands.
CONSTANT Clients = {c1, c2, c3}
INVARIANT MutualExclusion
```

Every action cites the code it models, the module says what it leaves out, and each constant
says why its value. `run check` keeps the cfg's specification, constants, symmetry, constraints,
and `CHECK_DEADLOCK`, and checks only the bound name: as a `PROPERTY` when the cfg lists it under
`PROPERTY`, else as an `INVARIANT`.

Narrowed: passes, and checks nothing the statement is about. With one client no two can collide,
so every spec mutant survives and the score reads `killed 0`:

```
CONSTANT Clients = {c1}    \* no: mutual exclusion needs at least two clients
```

Vacuous: passes over any constants, because it is true of the types and says nothing about who
is in the critical section:

```tla
\* proob:01K8V5NQ4A0F3R7Y2M9D6P1XTA
TypeOK == holder \in Clients \cup {"none"}
```

Forbidden in a bound spec: an invariant the statement does not say, or a weaker one; a constant
below the case the statement is about; a `CONSTRAINT` or `ACTION_CONSTRAINT` that prunes the
states the statement is about (one that only bounds an unbounded counter is fine for an
invariant, with a comment and a line in "Model-checked for"; for a liveness property any constraint,
and `SYMMETRY`, is errored, so bound the counter in the action's own condition); `CHECK_DEADLOCK FALSE` without a comment saying why the code
may stop there; an action that cites no code.

Check reference: `<module path> <Name>`, e.g. `proob/specs/LockService.tla MutualExclusion`;
`run check` prints it in its text output.

Binding set: the module, its `.cfg`, and every module beside it that it reaches through `EXTENDS`
or `INSTANCE` (standard modules such as `Naturals` live in the jar). The scoped code is not in
it; drift watches that (see "For the reviewer" below).

## 4M. Run it

The same commands as step 4. Exit codes: 0 no violation; 1 violation; 2 errored or usage. A TLC
run needs `java` on `PATH` and `PROOB_TLA2TOOLS` naming a
`tla2tools.jar`; proob copies the spec to a temporary directory and writes nothing into the
repository.

## 5. Report the outcome

- `no_violation`: "model-checked locally over the constants in the cfg: unverified until the
  default-branch run". Name the constants. Never "holds", "verified", "proved", and never say
  the code is correct or conforms to the spec: TLC checked the spec, not the code.
- `violation`: quote `outcome.trace` verbatim (the violated property and the trace's states;
  a line counts any left out), then say in one plain sentence what the trace does in the scoped code's terms.
  Give the human exactly two exits: the design is wrong (fix the code, and the spec with it, so
  the action models what the code now does), or the statement is wrong (amend it as a new PR to
  the property file, which re-enters review). That ends the work on this property, not the run: touch neither the
  code, the property nor the spec, and go on with the next one (`SKILL.md`, step 5). Until an exit is taken the gate shows the
  property as `Broken (violation on this PR)` on any PR that carries the binding. Never weaken
  the invariant, drop an action, or shrink a constant so the trace disappears.
- `errored`: quote `outcome.reason`, then read its first words:

| `outcome.reason` begins | What you do |
|---|---|
| "TLC could not parse the spec: …", "TLC rejected the spec (semantic error): …" | fix your spec's syntax or names; never by removing what the invariant reads |
| "deadlock reached: …" | read the trace: if the code really stops there (every request served, the protocol over), add `CHECK_DEADLOCK FALSE` to the cfg and say so in the PR; if the code would go on, your spec is missing an action: add it |
| "TLC timed out …", "TLC used more than … MB …", "TLC ran out of Java heap …" | the state space is too large for these constants. You may propose smaller ones, but a smaller constant is a narrower claim: say in "Model-checked for" which one shrank, from what, and what it leaves out. Never shrink one below the case the statement is about |
| "TLC was not found …" | stop and quote it: Java and the jar are the human's install, and `/proob:setup` does it with their approval |
| anything else ("TLC reported invariant … violated, but only … was checked", "unrecognised TLC output: …", "TLC was killed …", "TLC did not run: …") | stop and quote it |

A model has no fallback: if TLC cannot take the spec, say so and leave the property unbound.

## For the reviewer

For a TLA+ model the binding set is the module, its `.cfg`, and every module beside it that it
reaches through `EXTENDS` or `INSTANCE`; an edit to any of them reads `Re-approve (check
amended)`. The code the spec models is the property's scope, and it is watched differently: any
commit to a scope file after the later of the statement's and the spec's approving merges reads
`Re-approve (spec drifted: n commits to the modelled scope)`, because nothing checks that
changed code still follows the spec. A new approval of either clears it: a PR that amends the
spec when the code changed the design, or a re-affirmation of the statement (`/proob:guard`
proposes one) when it did not, each after the reviewer re-reads the spec against the code.
Merging this PR approves the spec, so drift counts from its merge. Drift is file-granular: a refactor flags it as surely as a change of
behaviour. Say this in the PR, so the team knows that touching the modelled code asks them to
re-read the spec.

A model-bound
property is `Not checked` until the PR merges and the default-branch run records `no_violation`,
then `Checked (strength pending)` until a score of spec mutants reaches the floor, then `Holds`
if the team approved it: `Holds` for the design over the constants the "Model-checked for" block
lists, never for the code. Any later commit to its scope reads `Re-approve (spec drifted)`.

## Never

- Weaken an invariant, drop an action, or shrink a constant to turn a violation into a pass; or
  say the code conforms to, implements, or is verified by a spec.
- Say a property holds, is proved, is verified, or is approved because of anything that ran
  here; a TLC result is "model-checked locally over the constants in the cfg" and nothing more.
