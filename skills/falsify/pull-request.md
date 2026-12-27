# Open the pull request

Step 6 of falsify. When the proposals these checks bind are not committed yet, commit them first
(`/proob:declare`, step 6) and branch from that branch.

A check with a counterexample, a failed proof or a violation goes into the pull request like the
others: its row says so, and the gate shows the property as `Broken` until an exit is taken.

Branch `proob/falsify-<YYYY-MM-DD>`; commit only the test, harness, and spec files (a model's
`.tla` modules and `.cfg` under `proob/specs/`), plus a fallback's
property file and a `features` line you added to `proob/config.toml` (step 4; nothing else in
that file, never any other file under `proob/properties/`, never `proob/.cache/`). Use
`gh pr create` with the body in `pr-template.md` in this directory: one row per binding with the
statement, the check reference from the run's text output, the local result labelled unverified,
and the binding set, plus the reviewer note that merging approves the check and its binding set;
a "Proved for" block per Kani harness, a "Model-checked for" block per TLA+ module, a "Fell back
to a test" block per fallback, and a "Config change" block when you set `features`. If the
human asked for no PR, print the body instead.

## The binding set, explained to the reviewer

Approval attaches to content hashes. For a Rust test the binding set is the test file, every file
its `mod` declarations reach (the shared `tests/common/mod.rs` included), and
`.config/nextest.toml` and `.cargo/mutants.toml` when they exist; `Cargo.toml` and `Cargo.lock` are
not members, so a dependency bump does not reopen the approval. `hash <id> --json` lists the exact
members under `binding_files`. After the PR merges, any edit to a member changes the binding hash
and the property renders `Re-approve (check amended)` until a reviewer approves the amendment;
the statement's own approval is untouched. Say this in the PR so nobody edits a strategy helper
expecting nothing to move.

For a Kani harness or a TLA+ model, take the binding set from "For the reviewer" in `kani.md` or
`tla.md`, and say it in the PR too.
