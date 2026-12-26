---- MODULE Queue ----
\* Jobs wait in line. One worker takes the first job in line, and finishes it
\* before it takes the next.
EXTENDS Sequences

CONSTANT Jobs

VARIABLES waiting, held, done

vars == <<waiting, held, done>>

Nobody == "none"

Init == waiting = <<>> /\ held = Nobody /\ done = {}

Add(job) == /\ waiting' = Append(waiting, job)
            /\ UNCHANGED <<held, done>>

Claim == /\ held = Nobody
         /\ waiting # <<>>
         /\ held' = Head(waiting)
         /\ waiting' = Tail(waiting)
         /\ UNCHANGED done

Finish == /\ held # Nobody
          /\ done' = done \cup {held}
          /\ held' = Nobody
          /\ UNCHANGED waiting

Next == (\E job \in Jobs : Add(job)) \/ Claim \/ Finish

Spec == Init /\ [][Next]_vars
====
