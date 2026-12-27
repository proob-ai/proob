## proob gate: block (4 affected of 8); 1 checked, 2 not checked, 1 re-approve, 2 broken, 1 proposed, 1 waived; changes both the plan and the code of 4 properties (`proob/properties/01J9Z3W1V8Q4K7N2M5R8T1X4A1.toml`, `proob/properties/01J9Z3W1V8Q4K7N2M5R8T1X4C3.toml`, `proob/properties/01J9Z3W1V8Q4K7N2M5R8T1X4E5.toml`, `proob/properties/01J9Z3W1V8Q4K7N2M5R8T1X4J9.toml`)

**Plan and code changed together** (each blocks, also when somebody approved the new plan here). Move the plan change to its own pull request and merge it first. [What counts as the plan, and how to split](https://github.com/proob-ai/proob/blob/master/docs/guide.md#team-use)

- `proob/properties/01J9Z3W1V8Q4K7N2M5R8T1X4A1.toml`: plan: `proob/config.toml`; code: `src/lib.rs`
- `proob/properties/01J9Z3W1V8Q4K7N2M5R8T1X4C3.toml`: plan: `proob/config.toml`; code: `src/lib.rs`
- `proob/properties/01J9Z3W1V8Q4K7N2M5R8T1X4E5.toml`: plan: `proob/config.toml`; code: `src/lib.rs`
- `proob/properties/01J9Z3W1V8Q4K7N2M5R8T1X4J9.toml`: plan: `proob/config.toml`; code: `src/lib.rs`

Inputs: head pr against base main; config from the approved base config; GitHub review records and default-branch evidence; this PR's own results.

| Property | Status | Reason | This PR |
|---|---|---|---|
| A holds `01J9Z3W1V8Q4K7N2M5R8T1X4A1` | Broken **blocks** | _counterexample on this PR_ | counterexample |
| C has no check `01J9Z3W1V8Q4K7N2M5R8T1X4C3` | Not checked (warn) | _no check bound_ | not run |
| E was amended `01J9Z3W1V8Q4K7N2M5R8T1X4E5` | Re-approve (warn) | _statement amended_ | not run |
| J is proved `01J9Z3W1V8Q4K7N2M5R8T1X4J9` | Not checked (warn) | _evidence stale_ | verified |

**If merged now** (governed files in this change)

| File | Approval if merged now | Remedy |
|---|---|---|
| `proob/config.toml` | unreviewed: the approval predates the file's last change | re-approve the latest commit |
| `proob/properties/01J9Z3W1V8Q4K7N2M5R8T1X4H8.toml` | unreviewed: the approval predates the file's last change | re-approve the latest commit |

- note: 1 property not re-checked, because this change touches none of its files: "B is checked". The run after the merge runs every check.

- approvals verified via GitHub reviews: yes
- default branch requires review: yes
- proob gate required: yes
- CODEOWNERS covers proob: yes
- scheduled evidence last ran: 1 day ago

Legend: Holds (approved, proved, shown able to fail) · Checked (tested, strength pending, or self-signed) · Not checked (approved, nothing checked yet) · Re-approve (changed since approval) · Broken (negative result, empty scope, or expired waiver) · Proposed (never approved) · Waived until d (failing, human-waived)
