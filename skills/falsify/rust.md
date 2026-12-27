# Rust tests

Read `conventions.md` first: what it says of the token and of generators holds here too.

## Rust: proptest through cargo-nextest

A line comment holding only the token, directly above the test's attributes. Blank lines, other
comments, and attributes may stand between the token and the `fn`; the attributes must include
`#[test]` (or `#[…::test]`, `#[proptest]`). Inside a `proptest!` block, or on a `#[proptest]`
function from the `test-strategy` crate: either way.

Correct (from `tests/fixtures/rust-repo/tests/props.rs`):

```rust
mod common;                       // shared strategies: a member of the binding set

use proptest::prelude::*;
use rust_repo::ordering::sorted;

proptest! {
    // proob:01K8V5NQ4A0F3R7Y2M9D6P1XHA
    #[test]
    fn sorted_preserves_length(v in common::small_vec()) {
        prop_assert_eq!(sorted(&v).len(), v.len());
    }
}
```

Vacuous (from `tests/fixtures/rust-repo/tests/vacuous.rs`): bound correctly, runs green, and
never reads the code in its scope, so every mutant of `src/parity.rs` survives it and verify
scores it `killed 0`:

```rust
proptest! {
    // proob:01K8V5NQ4A0F3R7Y2M9D6P1XHD
    #[test]
    fn evens_are_counted_vacuously(v in common::small_vec()) {
        prop_assert!(v.len() <= 8);   // true of the generator, says nothing about count_evens
    }
}
```

Forbidden inside a bound test:

```rust
proptest! {
    #![proptest_config(ProptestConfig { cases: 1000, .. ProptestConfig::default() })]  // no, in a new test
    // proob:…
    #[test]
    #[ignore]                                                                           // no
    fn …
}
```

Why: `#[ignore]` makes nextest skip the test, which the adapter reports as `errored` with
"not tested: the test is marked #[ignore]".

Case count: a new test sets none. When a test the team already has sets one in
`#![proptest_config(…)]`, leave it: `run check` runs the test at that count, and never below 256,
so every gate run takes that much longer. Keep to the `proptest!` macro. A test that calls
`TestRunner` itself or uses `#[property_test]` ignores proob's count, so proob records no number
for it. `run check` fixes the seed through `PROPTEST_RNG_SEED` (proptest 1.7 or later) and
disables failure persistence, so `replay.seed` and `replay.cases` in the JSON reproduce a run.

Check reference: nextest's own name, `<binary id> <test path>`, e.g.
`rust-repo::props sorted_preserves_length`; `run check` prints it in its text output.

Binding set: for a test in an integration-test crate (`tests/x.rs` or `tests/x/main.rs`), every
file of that crate (the root plus everything its `mod` declarations reach, transitively, `#[path]`
included); for a test in a `src/` file, that file plus the files its `#[cfg(test)]` `mod`
declarations reach; plus `.config/nextest.toml` and `.cargo/mutants.toml` at the adapter root when
present. Not `Cargo.toml`, not `Cargo.lock`. Hashed as `proob-binding-v1`.

A crate whose `Cargo.toml` says `[package.metadata.verus] verify = true` belongs to the Verus
adapter: its `src/` holds proofs and is not scanned for tests; its `tests/` crates still are.

## A test that needs a cargo feature

A Rust test that compiles only with a cargo feature (a `#![cfg(feature = "…")]` file, a `[[test]]` with
`required-features`, an optional `proptest` dependency; `proob init` leaves a comment in the
adapter block when it sees one) errors as "bound test not found" until the adapter turns that
feature on. Then set it in that adapter block, `features = ["<name>"]`
and no wider (not `all_features`), rerun `validate` and `run check`, and commit the change with
the test (step 6).
