# Commit, pull request, report

Steps 6 and 7 of declare.

First run `"$proob" status --json` and keep `headline`, `verification`, and the
`word` of each new id (expected: `Proposed`) for the PR body and the report.
In branch mode also keep `uncovered` from `status --json`: the paths still
without a property after your proposals.

## 6. Commit, pull request

In shadow (the file `.proob-shadow` exists at the root): skip branch, commit,
push, and PR; print nothing about reviewers; the files stay in shadow.

A rule whose check found a counterexample is proposed like the others: the
reviewer decides whether the code or the rule is wrong.

Write the PR body (or, on the current branch, the PR-body section) to
`proob/.cache/declare/pr-body.md` from
[pr-body.md](pr-body.md): read that file first and keep
its three numbered reviewer instructions word for word.

### New branch (modes 1, 4, and 2 on the default branch)

```sh
new="proob/declare-$(date +%F)"
git rev-parse -q --verify "$new" >/dev/null 2>&1 && new="$new-$(date +%H%M)"
git switch -c "$new"
git add proob/properties/
# only when init ran in this invocation; leave out the workflows if it printed "not written" for them
# (origin is not on GitHub):
git add proob/config.toml .github/workflows/proob-gate.yml .github/workflows/proob-evidence.yml .claude/settings.json .gitignore
git commit -m "proob: propose <N> properties"
git push -u origin "$new" && gh pr create --base "$default" --title "proob: <N> property proposals" --body-file proob/.cache/declare/pr-body.md
```

If there is no remote, the push fails, or `gh` is missing or unauthenticated:
keep the branch and the body file, print the whole body in your reply, and
give the user those two commands. Do not try other remotes or tokens.

### Current branch (modes 3, and 2 on a feature branch)

The proposals belong to the feature: commit them on the branch you are on,
so the same pull request carries the code and its declaration.

```sh
git add proob/properties/<ULID>.toml ...   # only the files you wrote
git commit -m "proob: propose <N> properties for <what the branch adds>"
```

Do not create a branch. Do not push unless the user asked. Print the
PR-body section (the template's table, "How to review", "Status now", and
"Supersedes" when there is one) for the user to paste into the feature's
pull request description, and say that if the pull request is already open,
the gate's next run will list the proposals as `Proposed`.

## 7. Report

In this order: the mode line (step 0); every open counterexample, with its two
exits; the `proob validate` line; the
`headline` from `proob status --json` with its verification state ("local,
unverified" when it is not `verified`); each proposal as `<ULID> —
<statement> — <severity> — <scope>`, with its `kind` when it has one (and,
with a kani adapter, the `kani_probe` line behind it; for a model, what makes
the scope protocol-shaped), and for a superseding
one `(supersedes <old ULID>: retire the old file in a separate change the gate blocks)`; in branch mode, each
`Broken` property you judged a code bug, and the uncovered paths still
without a property, with why; the PR URL, or the body and the commands, or
on the current branch the commit and the PR-body section; the statements left
out as duplicates, or for lack of time or money, and why; the init files, when init ran. End with step 7 of `SKILL.md`.
