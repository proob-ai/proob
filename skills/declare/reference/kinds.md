# The `kind` key: proof, test, or model

Read this when `proob/config.toml` has an adapter with `language = "kani"` or
`language = "tla"`, or when the user asked for the proof route.

- `kind`: when `proob/config.toml` has an adapter with `language = "kani"`,
  every property whose scope is Rust code gets `kind = "proof"` if
  `proob/.cache/kani-probe.toml` reads `kani_probe = "passed"`
  (`/proob:falsify` then writes a Kani harness, and falls back to a test only
  for a reason it shows the reviewer), and `kind = "test"` otherwise: the file
  is missing, or reads `kani_probe = "failed: …"`. Say why in one line in the
  report and in the PR body, quoting that `kani_probe` line or saying the file
  is missing (`proob init --kani` writes it). When the failed line shows the
  crate needs a cargo feature (a `compile_error!` asking for one), name the
  fix too: `features = ["<name>"]` on the kani adapter block, then `proob
  init --kani` again to re-probe; this skill does not make it. Kani is Rust only: a Python
  property never gets `kind = "proof"` from this rule. Without a kani adapter,
  `kind = "proof"` only when the user asked for the proof route; otherwise
  omit the key and the bound check's adapter decides.
- `kind = "model"`: only when `proob/config.toml` has an adapter with
  `language = "tla"`, and only for a protocol-shaped scope: concurrency,
  retries, idempotency, leader election, a state machine, distributed
  coordination; behaviour that lives in how steps interleave, repeat, or fail
  rather than in one function's inputs. This rule comes before the kani rule
  for such a scope. `/proob:falsify` then writes a TLA+ spec of the design
  the scoped code implements and binds the statement to its invariant. The
  statement is a design invariant in plain words ("A payment is charged at
  most once, however many times the client resends it"), and the scope is
  the code files that implement the protocol: those are what a later commit
  must touch to flag the spec for re-approval, so leave out files the design
  does not describe. Say in the report and the PR body that a model checks
  the design over small constants, not the code. Without a tla adapter, never
  write `kind = "model"`: when a scope is protocol-shaped, say in one line
  that a model would fit and that `proob init --tla` opts in, and give the
  property the kind the rules above give it.
