---- MODULE QueueTrace ----
\* What each recorded event means in the design. `e` is one line of a recording.
EXTENDS Queue

AddEv(e) == e.job \in Jobs /\ Add(e.job)

\* The job the system says it took must be the job the design takes.
ClaimEv(e) == Claim /\ held' = e.job

FinishEv(e) == Finish /\ held = e.job
====
