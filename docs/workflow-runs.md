# Workflow runs

The private run document codec qualifies the persisted JSON envelope and its
ordered run payload before storage and again on read-back. It preserves additive
JSON fields. Each document is bounded to 4 MiB and 80 levels of JSON containers,
including its envelope. The codec has no storage or runtime effects.

Deferred sections are refused during qualification with their location in the run.

| Section | Slice |
|---|---|
| `caller_record` | Managed start |
| Run and invocation `inherited_context` | P19 |
| `interaction_handover` | P18b |
| Result snapshot enforcement, outcome, Git baseline and nonempty writable path grants | P18b |
| Steering schema 2, ledger extensions and ledger rows | P22 |
| Poststart state, markers, settlement and normal progress receipts | P22 |
