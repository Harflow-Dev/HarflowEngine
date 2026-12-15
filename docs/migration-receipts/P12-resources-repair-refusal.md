# Resource ledger repair refusal

`resources-repair [--json]` is a refusal-only entry on every platform. Its
explicit parsed variant uses the existing bounded direct-caller gate, before
any resource lookup. Leaf help states that repair is unavailable. Root help,
invalid-choice command lists and advertised capabilities remain unchanged.

Syntax is checked before caller observation, including when the selected root
is lexically invalid, matching the existing launch-settlement and cleanup
preflight exception. Any set task or depth marker, including an empty value,
returns `agent_caller` before root resolution or observation. Otherwise the
existing gate requires an available root and complete caller evidence; agent
and undecidable evidence return their distinct refusals. The messages use
`Only a verified human may repair the resource ledger: `, matching the
HarflowMCP `3ce4b9d` command prefix. Observed caller details retain the existing
Rust generic summaries rather than Python's individual diagnostic reasons.

An admitted direct caller receives `invalid_params` with `Resource ledger
repair is unavailable.`. Refusals exit 1, write the normal stderr diagnostic,
and add the standard `harflow.ctl` v1 error envelope when JSON is requested.
Unsupported hosts retain marker-first refusal and fail closed without caller
evidence. This entry creates no root, touches no resource ledger, performs no
repair and adds no repair authority. Validation is recorded by the integrating
lane; no live process or provider qualification follows from this change.
