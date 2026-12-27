# HarflowEngine

Experimental Rust engine foundation. HarflowMCP remains the authoritative engine and canonical wire-contract owner. No current client selects this scaffold, and no compatible engine is published.

See [architecture](docs/architecture.md) and [development](docs/development.md) for boundaries and checks. Licensed under Apache-2.0.

On Linux, `harflow-ctl` serves the offline plain `backends` command (Claude PATH presence only),
`version-info`, `state-inspect`, `state-recover` and the store-backed
reads (`list`, `status`, `task-events` and the other read paths); `run`, `resume`, `cancel`,
`register-artifact`, `task-artifacts` and `workflow-save`/`workflow-delete` are macOS arm64 only
for now. See [Linux recovery](docs/linux-recovery.md).

On macOS arm64, `harflow-ctl cancel TASK [--json]` records a durable cancellation
request; it does not acknowledge process termination. The original owner adopts
the request before signalling its direct child. `harflow-ctl resume TASK [TEXT]
[--json]` performs caller, task and liveness checks, then refuses because resume
is unavailable in this checkpoint. Both commands create no missing state root.

Full JSON status on macOS arm64 includes [sampled survivor reporting](docs/task-survivor-report.md)
when the owner recorded evidence for the task.

The Rust run path supports a durable [background requirement](docs/background-requirement.md)
declaration on macOS arm64, with a fixed 600-second incidental idle interval.
