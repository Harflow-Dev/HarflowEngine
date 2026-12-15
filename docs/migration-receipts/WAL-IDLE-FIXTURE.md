# Deterministic WAL idle interruption policy tests

The external 10 ms checkpoint tests relied on filesystem speed and
watchdog scheduling. A copy can complete before an effective
interrupt, even after the nominal budget. The real storage path accepts
a completed copy.

Three policy tests now use real due WAL stores and a thread-local unit
test hook that injects the SQLite interrupt result after the actual
maintenance entry bookkeeping. The store still classifies configured
and shortened budgets and updates backoff through its existing path.
The hook is bounded, reset on scope exit and absent from production
builds. These tests use the existing unit-test flush. The physical
PASSIVE watchdog, scan-deadline tests and external completed-checkpoint
tests retain independent real-interruption and flush coverage.

The shorter-budget test checks repeated ignored cuts and recovery.
The full-budget tests check recovery after earlier interruptions and
entry-count suppression during backoff. Seeded values provide readback
controls. No store schema, deadline, checkpoint or release behavior
changes.
