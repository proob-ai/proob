# TLC 2.19 outputs

Captured on 2026-11-02 from `tla2tools.jar` (TLC2 Version 2.19 of 08 August
2024, rev 5a47802) under OpenJDK 25 on macOS arm64, for the classifier in
`crates/proob-facts/src/parsers/tlc.rs`. Local paths are replaced by
`/tmp/proob-tlc` (the run directory) and `/tmp/java` (Java's temporary
directory); the pid by `1`. TLC wrote nothing to stderr but in `unrecognised`, whose
Java exception is all it printed.

Four cases were added on 2026-12-25 from the same jar: `action_violated`,
`action_violated_at_a_line`, `invariant_violated_initially` and
`property_violated_initially`. The three `may_miss_*` cases were added on
2026-12-27 from the same jar.

Each case is `<case>.stdout.txt` (`<case>.stderr.txt` for `unrecognised`) and
`<case>.exit` (the exit code). The spec is
`tests/fixtures/tla-spec` (`Mutex.tla`, `Bounds.tla`); each run is

    java -XX:+UseParallelGC -cp tla2tools.jar tlc2.TLC -config <cfg> -workers 1 -metadir <fresh dir> -fp 0 -seed 0 Mutex.tla

with a cfg of `SPECIFICATION Spec`, `CONSTANT Procs = {p1, p2}`, and one line:

| case | checked | spec |
|---|---|---|
| `no_error` | `INVARIANT MutualExclusion` | as is |
| `invariant_violated` | `INVARIANT CountBelowTwo` | as is |
| `temporal_violated` | `PROPERTY SomeoneEnters` | as is (no fairness: stuttering) |
| `action_violated` | `PROPERTY StaysLocked` | `StaysLocked == [][lock']_lock` added |
| `action_violated_at_a_line` | `PROPERTY StartsFree` | `StartsFree == ~lock /\ [][lock']_lock` added: TLC names the conjunct's line, not the property |
| `invariant_violated_initially` | `INVARIANT CountBelowTwo` | `Init == ... /\ count = 2` |
| `property_violated_initially` | `PROPERTY CountBelowTwo` | `Init == ... /\ count = 2` |
| `deadlock` | `INVARIANT MutualExclusion` | `Next == \E p \in Procs : Acquire(p)` (no `Release`) |
| `parse_error` | `INVARIANT MutualExclusion` | `CountBelowTwo == count < ` |
| `semantic_error` | `INVARIANT MutualExclusion` | `CountBelowTwo == cnt < 2` |
| `unrecognised` | `INVARIANT MutualExclusion` | as is, rerun within the same second into the same `-metadir` |
| `may_miss_constraint` | `CONSTRAINT CountBelowTwo`, `PROPERTY SomeoneEnters` | `Spec == ... /\ WF_vars(Next)` |
| `may_miss_symmetry` | `SYMMETRY Perms`, `PROPERTY SomeoneEnters` | as above, and `Perms == Permutations(Procs)` added (`EXTENDS ..., TLC`) |
| `may_miss_subscript` | `INVARIANT MutualExclusion` | `Spec == Init /\ [][Next]_<<pc, lock>>` |
| `no_states` | `INVARIANT MutualExclusion` | `Init == FALSE /\ ...` (captured 2026-12-14: exit 0, no error, 0 distinct states) |
