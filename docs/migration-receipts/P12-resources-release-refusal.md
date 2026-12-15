# Resource reservation release refusal

`resources-release --reservation-id RESERVATION_ID --confirm-uncertain
[--also-release-session] [--json]` is a refusal-only entry on every platform.
The explicit parsed variant reuses launch settlement's argument scanner and
resource repair's bounded direct-caller gate. The reservation ID is required
by presence only: empty and malformed values are not validated or resolved.
Required-flag diagnostics list `--reservation-id` before `--confirm-uncertain`.
Leaf help documents all options and states that release is unavailable. Root
help, invalid-choice lists and advertised capabilities remain unchanged.

Syntax precedes caller observation, including for a lexically invalid state
root. Any set task or depth marker, including an empty value, returns
`agent_caller` before root resolution or observation. Otherwise the existing
snapshot gate requires an available root and complete caller evidence. Agent
and undecidable observations retain distinct refusals and generic observed
caller summaries. The canonical HarflowMCP `3ce4b9d` prefix is
`Only a verified human may release a resource reservation: `.

An admitted direct caller receives `invalid_params` with `Resource reservation
release is unavailable.` Refusals exit 1, emit the ordinary stderr diagnostic,
and include the standard `harflow.ctl` v1 error envelope when JSON is requested.
Unsupported hosts preserve marker-first refusal and fail closed without caller
evidence. `--also-release-session` changes neither routing nor result. This
entry creates no root, reads no resource ledger, changes no reservation or
session, invokes no provider and adds no release authority. Validation belongs
to the integrating lane; no live or provider qualification is claimed here.
