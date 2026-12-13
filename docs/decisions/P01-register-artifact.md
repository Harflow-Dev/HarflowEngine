# P01: artifact registration by a lineage-verified task

## Decision

Owner decision, 2026-12-13: a lineage-verified standalone task identity may authorize registering
artifacts for that task only, behind the named switch
`LINEAGE_AUTHORIZES_OWN_ARTIFACT_REGISTRATION` (`hf_domain::ctl::caller`), next to
`REFUSE_UNRESOLVED_AGENTS`. All of the reference's caller checks apply. Lineage stays deny-side evidence
everywhere else; D17 and D8 are unchanged.

## What the switch authorizes

- `harflow-ctl register-artifact` only, and only for the task the calling process descends from.
- The caller is decided from the process's own ancestry (the nearest recorded ancestor wins), never from
  `HARFLOW_TASK_ID` alone: a hint that differs, several matches, or any related identity that cannot be
  confirmed alive or dead refuse the request.
- The decision is made again inside the write transaction, from that transaction's own view, with every
  liveness probe bounded by the request deadline.
- Path authority is the task's recorded repository, minus protected names and backend configuration
  namespaces, along the lexical and the canonical spelling.

## Not authorized

- Registering for any other task, reading artifacts as an agent (D18 stays), and any other mutation.
- Scratch, chain and group folders and `extra_writable_paths` grants: the Rust projection records none, so
  they are deferred (ledger P-P01-4).
- Workflow-bound registration: deferred to E6-A (P18).
