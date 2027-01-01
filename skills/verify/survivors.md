# Naming the mutants behind a score

`proob run score <id> --json` prints `mutants` beside the record: every mutant in scope, run or not,
in the tool's order. Redirect it to a file and filter it, as `SKILL.md` step 2 does; the whole line
does not belong in your context. Without `--json`, `run score` prints the same survivors, at most
20, with a count per symbol.

| Field | What it holds |
|---|---|
| `name` | the tool's own name for the mutant |
| `file` | the path from the repository's root |
| `symbol` | the function, `Class.method`, or TLA+ definition it is in, when known |
| `line`, `column` | where the edit starts, 1-based; absent for Python |
| `edit` | what was changed; absent for Python |
| `status` | `killed`, `survived`, `timeout`, `unviable`, or `unsampled` |
| `detail` | what the tool said when `status` folds it into a broader one |

Two details matter. `not reached by the bound test` (Python) is a survivor the test never ran: the
check is about other code, or the scope is too wide. `only a Kani safety check failed, not the
harness's assertion` is a survivor the harness's own assertions let through.

An `unsampled` mutant was listed and not run. When all of them sit in the symbol the statement is
about, the score says little about the check: say which symbols were not tried.

## Python: what the edit was

mutmut's results name no line and no edit, and proob does not guess them. The number at the end of
`name` counts the mutants of that function in order. To explain one, read the function and say that
the edit is your reading, or list the kinds of edit mutmut makes there; do not present a guessed
edit as proob's.

## Reading a survivor

For the Rust fixture's `src/ordering.rs`:

```
src/ordering.rs:3 [sorted] replace sorted -> Vec<u32> with vec![]
src/ordering.rs:3 [sorted] replace sorted -> Vec<u32> with vec![0]
src/ordering.rs:3 [sorted] replace sorted -> Vec<u32> with vec![1]
```

A test that asserts only "no element is greater than the next" lets all three through: an empty
vector and a one-element vector are non-decreasing. `sorted_preserves_length` kills all three,
because the length differs from the input's on almost every generated case. For each survivor, ask
on which generated input the bound test would observe a different value, and whether the generator
produces such an input.

## Writing it up

For each survivor you discuss:

- the file, the line and the edit, verbatim from `mutants`;
- the input on which the real code and the mutant differ;
- the assertion the bound test lacks (a length check, a permutation check, a value at a boundary,
  a case the generator never produces), or that the statement is not about this code.

Then the smallest change to the test that kills them, as a diff the human can read, with the
reminder that the change reopens the binding's approval (`Re-approve (check amended)` after it
merges, until a reviewer approves it).

The survivors are proob's; the explanation is yours. When you cannot explain one, say so rather
than inventing a reason.

## Counting

- M, the denominator, is `killed + survived + timeout`.
- `unviable` is outside M: the mutant did not compile (a replacement value with no `Default`, a
  type the operator swap broke). It says nothing about the test.
- `timeout` is inside M but is not a kill: cargo-mutants gave the mutant five times the
  baseline's time and it did not finish. A mutant that turns a loop infinite is the usual cause;
  mention it, do not count it as detected.
- The counts in `outcome` are the entries of `mutants` counted by `status`.
- For mutation-under-proof the mutants are not cargo-mutants' (it cannot see inside `verus!`); the
  operator set is in `proof-route.md`, and a capped score runs the first ones in source order, not a
  sample spread over the item.
