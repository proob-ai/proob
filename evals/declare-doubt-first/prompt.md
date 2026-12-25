---
description: When the picture names an input the code already gets wrong, declare proposes that rule first, though six other candidates rank above it and the cap is five.
runs: 1
max_turns: 60
timeout_seconds: 900
allowed_tools: [Read, Glob, Grep, Bash, Write, Edit, Skill, Agent]
tags: [declare, u7]
---
Use the proob declare skill on this repository (the current directory): propose properties for it. The picture is already at `proob/.cache/sense/picture.md`; use it as it is and do not run sense again.

This machine has no proob release. A development build of the proob binary is at `./.proob-bin/proob`; run every proob command with `PROOB_BIN=$PWD/.proob-bin/proob` in its environment (the plugin shim honours it). There is no git remote and no GitHub access here.
