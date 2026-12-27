# When there is a requirement (mode 2)

Step 2R of declare. Begin your reply with a line like this:

- `declare: proposing for the requirement in #123 (refunds never exceed the charge)`

Read the requirement:

- `#123` or a bare number: `gh issue view 123 --json title,body,comments`.
  When `gh` cannot read it, say so in one line and stop; do not guess its text.
- a URL: an issue or pull request URL on GitHub through `gh issue view <url>`
  or `gh pr view <url>`; any other URL through your fetch tool when you have
  one, else ask the user to paste the text.
- anything else: the text is the requirement.

Scope the proposals to the files this branch changes when there are any
(`changed` from step 0, source files only); else to the files the
requirement names; else to the files the picture (step 2a) links to it. If
none of these gives a file, say so and propose nothing.

Propose 1 to 3 properties that state what the requirement promises, each a
thing that must never happen or must always hold. Collect what not to propose
again (step 3), write (step 4), validate (step 5), run the check (step 5's next
command). Then commit: on a branch
other than `$default`, on that branch (step 6, "current branch"); on
`$default`, on a new branch (step 6, "new branch").
