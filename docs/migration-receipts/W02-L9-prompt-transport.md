# W02 L9: Claude child prompt transport

The host selects a typed `ClaudePromptPolicy` independently of backend discovery.
`RecordedMac` preserves the recorded macOS layouts. `LinuxStdin` sends every
capped prompt as exact UTF-8 bytes through `PipeOnce`, followed by EOF, with
`--input-format text` and no positional prompt or prompt index. Uncapped input
retains the canonical JSONL live pipe. Other backend planners are unchanged.

Dispatcher planning binds the selected policy into the declaration. The original
owner compares the admitted policy to its own trusted selection before writer
startup, derives the command and checks metadata, then passes that same selection
to backend preparation. Tests can inject a policy through the dispatcher and
owner constructors without changing platform selection or reading environment
configuration as transport authority.

## Encoding and compatibility

macOS and historical configuration, invitation and metadata bytes omit the
extension and retain their existing encodings. Linux declarations append one
length-prefixed `claude-prompt-linux-stdin-v1` token to the existing v2
configuration. The nested invitation policy appends
`/claude-prompt-linux-stdin-v1`; v2 launch metadata adds the same token as
`launch.prompt_policy`. Configuration and metadata remain bound by the existing
digests and storage columns. Strict decoding re-encodes and compares bytes,
rejecting unknown, repeated or noncanonical extensions. Linux positional shapes,
declaration/metadata policy disagreement, and legacy evidence presented to a
Linux-selected owner are refused. No database schema or public wire contract
changes are introduced.

## Qualification boundary

Linux public run, resume and cancel remain gated. This slice prepares the policy
and encoding boundary; it does not qualify Linux runtime launch. L10 must observe
actual fake-child argv, exact stdin bytes and EOF on Linux before enabling that
runtime. No live-provider qualification, hosted CI success, publication or release
is established by this receipt. Validation results are recorded by the integrating
coordinator after the scoped tests and full gate complete.
