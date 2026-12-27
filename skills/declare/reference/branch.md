# When the branch changes code (mode 3)

Step 2B of declare. Begin your reply with a line like one of these:

- `declare: this branch adds src/refunds/ with no property; proposing for it`
- `declare: this branch makes "Sorting preserves length" Broken; reading the change before proposing anything`

Read the binary's view of this branch:

```sh
"$proob" status --json > proob/.cache/declare/status.json 2>/dev/null || true
"$proob" check --base "$default" --head HEAD --json > proob/.cache/declare/check.json; rc=$?
```

(`mkdir -p proob/.cache/declare` first.) `check` exits 0 or 1 with a report;
exit 2 means it could not run (a base it cannot resolve, say): then read
`uncovered` and the rows from `status.json` instead. `check` judges commits;
`status.json`'s `uncovered` also counts uncommitted and untracked files, so
read both.

**(a) Uncovered code.** `uncovered` lists changed source files that no
property's scope matches and no bound check reads. Group them by directory or
module. For each group, read the code and the diff (`git diff
"$default"...HEAD -- <paths>`, plus the files themselves when untracked),
and propose the properties the new behaviour promises, scoped to that group.
New code with nothing worth promising (glue, wiring, a rename) gets no
proposal; say which groups you passed over and why. Respect `proposal_cap`
across all groups.

**(b) Broken properties.** For each row in `check.json` whose `affected` is
true and whose word is `Broken`, read the property's statement and the
change to its scope:

- The code is wrong: the change breaks something the team still wants. Say
  so in one line naming the property and the file, and propose nothing for it.
  The fix is the code, not the declaration.
- The requirement changed what correct means (the user, the requirement, an
  issue, or the commit messages say so): write a superseding property file
  with a new ULID whose `statement` says what is now promised and whose
  `rationale` begins `Supersedes <old ULID>: ` and says why. Never edit the
  old file, and never delete it in the same change. In the PR text, say the
  old file is retired by a separate change the gate blocks, merged past it
  the way the team's branch rules allow any other blocked change (an admin
  merge, or a temporary rule change).
- You cannot tell which: ask the user one question naming the property and
  the change, and wait.

Collect what not to propose again (step 3; a superseding property is not a
duplicate of the one it supersedes: its statement differs by design), write
(step 4), validate (step 5), run the check (step 5's next command), then
commit on the current branch (step 6, "current branch").
