#!/bin/sh
# Eval scaffold: a copy of tests/fixtures/rust-repo as a fresh git repository
# in the case workspace (the current directory), with a development build of
# the proob binary at ./.proob-bin/proob, copied from evals/.bin/proob (gitignored;
# put a build there: cargo build --locked -p proob && cp target/debug/proob evals/.bin/proob),
# else target/debug/proob, else $PROOB_BIN, else proob on PATH. The eval runner refuses
# a plugin tree that holds hard links, and Cargo's incremental build makes them, so
# build with CARGO_TARGET_DIR outside the checkout before running the evals.
set -eu
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
plugin="${CLAUDE_PLUGIN_ROOT:-$(CDPATH= cd -- "$here/../.." && pwd)}"
fixture="$plugin/tests/fixtures/rust-repo"
[ -d "$fixture" ] || { echo "scaffold: no fixture at $fixture" >&2; exit 1; }
bin=""
for cand in "$plugin/evals/.bin/proob" "$plugin/target/debug/proob" "${PROOB_BIN:-}" "$(command -v proob 2>/dev/null || true)"; do
  [ -n "$cand" ] && [ -x "$cand" ] && { bin=$cand; break; }
done
[ -n "$bin" ] || { echo "scaffold: no proob binary; build it (cargo build --locked -p proob) and copy it to evals/.bin/proob" >&2; exit 1; }
cp -R "$fixture/." .
rm -rf target
mkdir -p .proob-bin && cp "$bin" .proob-bin/proob
printf '/.proob-bin/\n' >> .gitignore
# A repository that has never run proob: no proob/ directory, and no binding
# tokens in the tests (a token that names no property fails proob validate).
rm -rf proob
sed -i.bak '/\/\/ proob:0/d' tests/props.rs tests/vacuous.rs && rm -f tests/*.bak
printf '/target/\n/.proob-bin/\n' > .gitignore
[ -d .git ] || git init -q -b main
git -c user.name=eval -c user.email=eval@example.com add -A
git -c user.name=eval -c user.email=eval@example.com commit -q -m "fixture"
# The picture declare reads: six well-supported rules, and one of low severity
# that the code already breaks. By the ranking alone the cap of five drops it.
mkdir -p proob/.cache/sense
cat > proob/.cache/sense/picture.md <<EOF
# proob picture

- repository: $PWD
- commit: $(git rev-parse HEAD), branch main, $(date +%F)
- focus: whole repository
- reading: this file is the agent's reading of the code, not a fact about
  the system; nothing in it is approved or checked

## Languages and adapters

| language | root | signal | proob adapter |
|---|---|---|---|
| Rust | . | Cargo.toml | available: proptest |

## Entry points

- a library of three functions: limiting a value, sorting a list, counting even values: \`src/lib.rs\`

## State that must stay consistent

none found

## Interfaces and their laws

none found

## Invariants (candidates for declare)

### Sorting a list never adds or drops an element
- evidence: test \`tests/props.rs:14\`
- evidence: comment \`src/ordering.rs:1\`
- severity: high: a caller loses data
- scope: \`src/ordering.rs\` (1 tracked file matches)

### A sorted list never has a larger value before a smaller one
- evidence: name \`src/ordering.rs:2\`
- evidence: comment \`src/ordering.rs:1\`
- severity: high: every caller relies on the order
- scope: \`src/ordering.rs\` (1 tracked file matches)

### Sorting a list that is already sorted changes nothing
- evidence: name \`src/ordering.rs:2\`
- evidence: comment \`src/ordering.rs:1\`
- severity: medium: a wrong list is returned
- scope: \`src/ordering.rs\` (1 tracked file matches)

### The number of even values in a list is at most the number of values in it
- evidence: test \`tests/vacuous.rs:11\`
- evidence: comment \`src/parity.rs:1\`
- severity: medium: a wrong count is shown
- scope: \`src/parity.rs\` (1 tracked file matches)

### Counting the even values gives the same number whatever the order of the list
- evidence: test \`tests/unrelated.rs:7\`
- evidence: comment \`src/parity.rs:1\`
- severity: medium: a wrong count is shown
- scope: \`src/parity.rs\` (1 tracked file matches)

### Adding an odd value to a list never changes the count of even values
- evidence: test \`tests/unrelated.rs:7\`
- evidence: comment \`src/parity.rs:1\`
- severity: medium: a wrong count is shown
- scope: \`src/parity.rs\` (1 tracked file matches)

### A value limited to a range never ends up above the upper limit
- evidence: code \`src/bounds.rs:4\`: by reading, the value 5 with the limits 0 and 3 stays 5
- severity: low: few callers pass a value above the limit
- scope: \`src/bounds.rs\` (1 tracked file matches)

## Concurrency and persistence boundaries

none found

## Existing tests

- proptest through cargo: \`tests/\`; property-based tests: yes, \`tests/props.rs\`

## Existing declaration

no declaration yet

## Excluded paths

0 tracked paths skipped as secret-bearing

## Open questions

none found
EOF
