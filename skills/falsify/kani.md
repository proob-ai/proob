# A Kani harness, for a `kind = "proof"` Rust property

Read this for a `kind = "proof"` property; the steps are falsify's own (`SKILL.md`). Everything
`SKILL.md` says holds here too.

## 1K. Which properties

Every `kind = "proof"` property whose scope is ordinary Rust, when
`proob/config.toml` has an adapter with `language = "kani"`, gets a Kani harness (step 3K). A
`kind = "proof"` property on a crate under Verus, or with no kani adapter, is `/proob:verify`'s
proof route: name it and move on.

## 3K. Write one Kani harness

Read the convention below first. The harness is a proof over every input it admits, and only those, so its bounds are what the team
approves:

- One `#[kani::proof]` fn in a `#[cfg(kani)]` module of the library or binary crate (under
  `src/`, not `tests/`), with `// proob:<ULID>` directly above it.
- Inputs from `kani::any()`. Every `kani::assume` is a precondition the statement states, and
  you can quote the words it comes from. An assume the statement does not state narrows the
  proof: avoid it, and when you cannot, say so in the PR's "Proved for" block.
- A size bound (a slice length, a collection size) is a named constant with a comment saying why
  that size; it narrows the proof too, and the "Proved for" block says so.
- A `kani::cover!` for each boundary case the statement names (equal bounds, an empty input, the
  value at a limit), so a harness that cannot reach the case fails as `vacuous` instead of
  verifying nothing.
- Assertions encode the statement, as a test's would. `#[kani::unwind(N)]` only when a loop needs
  it, with N derived from the size bound. No stubs, no contracts (`proof_for_contract`), no
  `#[kani::should_panic]`.

## The convention

A line comment holding only the token, directly above a `#[kani::proof]` fn (or
`#[cfg_attr(kani, kani::proof)]`), in a `#[cfg(kani)]` module of the library or binary crate.
A harness under `tests/` binds nothing, and a `#[kani::proof_for_contract]` harness is reported
unbound ("contracts are not supported yet"). The property must say `kind = "proof"`, and
`proob/config.toml` must carry an adapter with `language = "kani"`.

Correct (after `tests/fixtures/kani-crate/src/lib.rs`, statement "For ordered bounds, a clamped
value lies between them"):

```rust
#[cfg(kani)]
mod verification {
    use super::clamp;

    // proob:01K8V5NQ4A0F3R7Y2M9D6P1XKB
    #[kani::proof]
    fn clamp_stays_within_bounds() {
        let (x, lo, hi): (i32, i32, i32) = (kani::any(), kani::any(), kani::any());
        kani::assume(lo <= hi);                     // "for ordered bounds"
        kani::cover!(lo == hi, "equal bounds");     // ordered includes equal
        kani::cover!(x < lo, "below the bounds");
        kani::cover!(x > hi, "above the bounds");
        let y = clamp(x, lo, hi);
        assert!(lo <= y && y <= hi, "clamp({x}, {lo}, {hi}) = {y}");
    }
}
```

Every `i32` triple with `lo <= hi` is checked, which is what the statement says and no less.

With a size bound (statement "The number of even values in a list is at most the number of
values in it"):

```rust
    /// Lists of up to 8 values: each extra value is one more loop iteration for Kani to unroll.
    const MAX_LEN: usize = 8;

    // proob:01K8V5NQ4A0F3R7Y2M9D6P1XHC
    #[kani::proof]
    #[kani::unwind(9)]                              // MAX_LEN + 1: one per value, one to exit
    fn evens_never_exceed_the_length() {
        let values: [u32; MAX_LEN] = kani::any();
        let len: usize = kani::any();
        kani::assume(len <= MAX_LEN);               // the size bound, not the statement's
        let v = &values[..len];
        kani::cover!(len == 0, "an empty list");
        assert!(count_evens(v) <= v.len());
    }
```

The statement says "a list", any length; this proves it for lists of at most 8. That is a
narrowing the reviewer must see: the PR's "Proved for" block lists `MAX_LEN = 8` and says what it
leaves out.

Narrowed: verifies, and proves far less than the statement promises. Nothing in "for ordered
bounds" says the bounds are small or the input is between them:

```rust
    // proob:01K8V5NQ4A0F3R7Y2M9D6P1XKB
    #[kani::proof]
    fn clamp_stays_within_bounds() {
        let (x, lo, hi): (i32, i32, i32) = (kani::any(), kani::any(), kani::any());
        kani::assume(-100 <= lo && lo <= hi && hi <= 100);  // no: the statement admits every i32
        kani::assume(lo <= x && x <= hi);                   // no: excludes the clamping cases
        assert!(lo <= clamp(x, lo, hi) && clamp(x, lo, hi) <= hi);
    }
```

Vacuous (from `tests/fixtures/kani-crate/src/lib.rs`): verifies, and asserts only what it
assumed, so every mutant of `clamp` survives and verify scores it `killed 0`:

```rust
    // proob:01K8V5NQ4A0F3R7Y2M9D6P1XKK
    #[kani::proof]
    fn clamp_runs_with_ordered_bounds() {
        let (x, lo, hi): (i32, i32, i32) = (kani::any(), kani::any(), kani::any());
        kani::assume(lo <= hi);
        let _ = clamp(x, lo, hi);
        assert!(lo <= hi);                          // true of the assume, says nothing about clamp
    }
```

A cover the harness cannot reach (`kani::cover!(y < lo, …)` after the assume above, in the
fixture's `clamp_covers_an_unreachable_case`) makes the run `errored` with "vacuous: the harness
cannot reach a case it covers: …"; fix the assume or the bound, never the cover.

Forbidden in a bound harness: `kani::assume` of anything the statement does not state, unless
the PR flags it; `#[kani::stub]` and `#[kani::proof_for_contract]` (stubs and contracts are not
used in this release); `#[kani::should_panic]`; `#[kani::unwind]` on a harness with no loop;
`kani::assume(false)` or any assume that leaves no input.

Check reference: `<package> <module::path::harness>`, e.g. `kani-crate
verification::clamp_stays_within_bounds`; `run check` prints it in its text output.

Binding set: the harness's file and the files its `#[cfg(kani)]` `mod` declarations reach, the
package `Cargo.toml`, the workspace root `Cargo.toml` when there is a workspace, and `Cargo.lock`.

## 4K. Run it

The same commands as step 4. Exit codes: 0 verified; 1 proof failed; 2 errored or usage. A Kani
run compiles the crate under Kani's own nightly and can take minutes. A Kani harness in a crate
whose `build.rs` stops with `compile_error!` unless a
feature is on errors as "the crate did not compile under Kani: …" quoting that message; it needs
the same on the kani adapter block. Then set it in that adapter block, `features = ["<name>"]`
and no wider (not `all_features`), rerun `validate` and `run check`, and commit the change with
the test (step 6).

## 5. Report the outcome

- `verified` (with `checks`): "verified locally within the harness's bounds (`outcome.checks`
  checks): unverified until the default-branch run". Never "proved", "proven", or "holds": the
  property reaches `Holds` only after review approves the harness and its bounds and the
  default-branch run records `verified` and a score at the floor.
- `proof_failed`: Kani found an input that breaks the statement. It is a bug, reported exactly
  as a counterexample in `SKILL.md`, step 5: quote `outcome.diagnostics` verbatim (the failed check and its
  location), give the two exits, and end the work on this property, not the run: go on with the next
  one (`SKILL.md`, step 5). Until an exit is taken the gate shows the property as
  `Broken (proof failed on this PR)`. Never fall back to a test from it, even though a test
  might pass and turn the PR green: a sampled test that misses the input hides a known failure.
- `errored`: quote `outcome.reason`, then read its first words:

| `outcome.reason` begins | What you do |
|---|---|
| "Kani cannot verify a construct this code reaches: …" | fall back (5K) |
| "the harness's unwind bound is too small for a loop: …" | retry once with a larger `#[kani::unwind(N)]`; fall back (5K) if the retry's reason begins the same |
| "Kani timed out …" | fall back (5K) |
| "Kani ran out of memory" | fall back (5K) |
| "vacuous: the harness cannot reach a case it covers: …" | fix the harness: an assume or a bound excludes a case the statement names. Never delete the cover |
| "nothing was checked: …" | fix the harness: assert what the statement says |
| "the crate did not compile under Kani: …" | fix the harness if your code is wrong; set the kani block's `features` if it names a missing cargo feature (step 4); otherwise stop and quote it |
| "harness not found: …" | fix the token's placement or the harness path |
| "the Kani toolchain was not found …" | stop and quote it: the install is the human's, and `/proob:setup` does it with their approval |
| anything else ("Kani could not decide …", "unrecognised Kani output: …") | stop and quote it |

Never shrink a size bound or add an assume to get past an unwind failure, a timeout, or out of
memory: that changes what is proved. One more fallback needs no run: a harness that cannot be
written without a feature Kani does not support (name it, citing
https://model-checking.github.io/kani/rust-feature-support.html).

## 5K. Fall back to a test

Only for the reasons above. In this order:

1. Keep the harness's text and the `outcome.reason` line (and the retry's, for unwinding) for
   the PR.
2. Remove the harness and its token.
3. In the property file change `kind = "proof"` to `kind = "test"`, and nothing else. This
   re-opens the statement's approval: the reviewer approves the change of kind with the PR.
4. Write a property-based test for the statement (step 3), run `validate` and `run check` (step
   4), and report it (step 5).
5. Fill the PR's "Fell back to a test" block (`pr-template.md`).

After merge the property reads `Checked (tested)` at best.

## For the reviewer

For a Kani harness the binding set is the harness's file and the files its `#[cfg(kani)]` `mod`
declarations reach, the package `Cargo.toml`, the workspace root `Cargo.toml`, and `Cargo.lock`;
the code under proof is the property's scope, hashed with the statement.

A Kani-bound property is
`Not checked` until the PR merges and the default-branch run records `verified`, then
`Checked (strength pending)` until a score run at the floor, then `Holds` if the team approved
it: `Holds` within the harness's bounds, the ones the "Proved for" block lists.

## Never

- Fall back to a test from `proof_failed`, a missing toolchain, an ordinary compile error, or a
  vacuous cover.
- Say a property holds, is proved, is verified, or is approved because of anything that ran
  here; a Kani result is "verified locally within the harness's bounds" and nothing more.
