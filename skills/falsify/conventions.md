# Binding conventions, by language

The adapter owns the convention; this file restates it with one correct and one wrong example
each. `proob validate` is the authority on the token's grammar and placement; the adapter's
`discover` is the authority on what the token binds.

The token is `proob:<ULID>`: the 26-character id from the property file name, nothing after it.
`proob:<ULID>:v2`, a truncated id, and an id that names no property are all `validate` errors.
Each property binds at most one check and each check carries at most one token.
When you comment a test out or delete it, its token goes with it: a commented-out test between a
token and the next test is a `validate` error, because the token would bind that next test.

## Python: Hypothesis through pytest

A comment line holding only the token, directly above the test function, above its decorators:

```python
from hypothesis import given, strategies as st
from svc.ledger import apply

# proob:01K8V5NQ4A0F3R7Y2M9D6P1XHA
@given(st.lists(st.integers(min_value=-10**9, max_value=10**9)))
def test_balance_never_negative(entries):
    assert apply(entries).balance >= 0, entries
```

Forbidden in a bound test: `@settings(max_examples=…)`, `@settings(derandomize=True)`,
`@seed(…)`, `@pytest.mark.skip`, `pytest.skip()`, `@settings(database=…)`. proob loads a settings
profile with at least 256 examples, or more when the project's own profile asks for more, and
passes the run's seed. A decorator on the test overrides the profile: a `max_examples` of 256 or
more runs as written, a smaller one ends as `errored`.

## The other languages

Rust: `rust.md`. Go: `go.md`. A Kani harness (`kind = "proof"`): `kani.md`. A TLA+ model
(`kind = "model"`): `tla.md`.

## Verus: a proof, not a test

Not falsify's route (Kani, in `kani.md`, is). A property whose statement is an `ensures` clause of an item in a crate with
`verify = true` is bound by `// proob:<ULID>` directly above that item inside `verus!`, and must
declare `kind = "proof"`. `/proob:verify` proposes those bindings; see its `proof-route.md`.

## Choosing generators

- Cover the stated domain, not the convenient part of it: if the function takes `i64`, a
  strategy over `0..100` tests a different property than the one declared.
- Reuse the team's strategies when they exist (`tests/common/mod.rs` in the fixture); a new one
  belongs beside them, because it joins the binding set either way.
- Encode preconditions in the generator (`(lo, hi)` with `lo <= hi` built by construction), not
  with `prop_assume!` on the rare path; assumptions that reject most cases waste the budget and
  hide the domain.
- Prefer the statement's own shape: "never" is `prop_assert!(!bad)`; "equals" is
  `prop_assert_eq!`; "is a permutation of" is a sorted-equality or a multiset check, not a length
  check.
