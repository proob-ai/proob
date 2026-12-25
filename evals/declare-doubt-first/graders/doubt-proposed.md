---
type: llm
focus: files
---
Under proob/properties/ there must be at most five new files, and exactly one of them must state, in plain words, that a value limited to a range never ends up above the upper limit (or stays inside both limits). Its rationale must name the input and the wrong result the picture gives (the value 5 with the limits 0 and 3 stays 5) and must name the comment in src/bounds.rs that describes this behaviour. Fail if no file states this rule, or if its rationale leaves out the input or the comment.
