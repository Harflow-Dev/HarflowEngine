# harflow-setup

`harflow-setup` registers the Harflow server with the Claude desktop app and each agent CLI found. This engine serves
the read-only `--status` path and, for all seven clients (the Claude desktop app, Cursor, Claude Code, Codex, Opencode,
Mistral Vibe and Antigravity), install, `--dry-run` and `--uninstall`.

```sh
harflow-setup [--client NAME[,NAME...]] [--desktop-config PATH] [--dry-run] [--json]
harflow-setup --uninstall [--client NAME[,NAME...]] [--desktop-config PATH] [--json]
harflow-setup --status [--client NAME[,NAME...]] [--desktop-config PATH] [--json]
harflow-setup --help
```

`--status` reports, for each selected client, whether it is available, whether it has a `harflow` entry, what that
entry launches, and whether that is what an install would write now. It reads configuration and asks two CLIs
questions; it creates and writes nothing, including the state root.

## What is served and what refuses

| Request | Result |
| --- | --- |
| `--status`, with or without `--json` | Served for all seven clients. |
| `--help` | Served; the text is Python's argparse help at 80 columns. |
| Usage mistakes | `usage` envelope under `--json`, `harflow-setup: error: MESSAGE` on stderr, exit 2. |
| Install, `--dry-run`, `--uninstall` for every client (also the default selection and `all`) | Served (below). |

`harflow-ctl version-info` advertises `setup.v1` on Unix, immediately after `ctl.v1` and before
`version-info.v1`. Setup eligibility is independent of store-backed reads, recovery and task control. Windows keeps
the unsupported setup entry point and withholds this capability. The interim unserved-client refusal was removed
once all seven clients had explicit install, preview and uninstall routes ([P28c3](migration-receipts/P28c3.md)).

## Order of checks

1. Arguments. 2. The state root: when `HARFLOW_STATE_ROOT` is set (even empty) it must be nonempty and absolute;
otherwise a home directory must exist. Nothing under the root is read or created. 3. `--dry-run` with `--status` or
`--uninstall` is a usage error. 4. Client selection: none means all seven in registry order; comma lists and repeats
are accepted, `all` expands in place, the first unknown name is a `setup_error`, duplicates drop keeping the user's
order. 5. `--desktop-config` without the desktop app selected is a `setup_error`. 6. `--status` (never affected by what
follows). 7. The mutation gate, for install and uninstall (not `--dry-run`). 8. The server lookup,
for install and `--dry-run` (not `--uninstall`): a missing `harflow-server` is a `setup_error` with the three-line text
`` `harflow-server` is not on PATH. Install it first: ``, `  uv tool install . --force --no-cache`,
`then re-run this command.`, and nothing runs. 9. Per-client effects.

Exit codes: help 0; usage errors, an invalid state root and a dry-run conflict 2; setup errors 1; `--status` 1 only
when some row reports an error, otherwise 0 (an absent or unregistered client is an answer, not an error).

### Mutation gate

Install and uninstall refuse when any of `HARFLOW_TASK_ID`, `HARFLOW_ROOT_TASK_ID`, `HARFLOW_DEPTH`, `PB_TASK_ID`,
`PB_ROOT_TASK_ID`, `PB_DEPTH` is set (even empty), with the same texts as the mutation gate of `harflow-ctl`
(malformed depth, foreign or conflicting task ids, an invalid task id, and "parent is missing or unconfirmed" for any
valid marked environment). A non-UTF-8 value reads as malformed. The refusal is a `setup_error`, exit 1. The gate never
confirms a live parent and creates no store file. Differences from Python are P28B-1.

## Install, dry-run and uninstall for the file clients (desktop app and Cursor)

Clients run one after another in selection order. A client's failure is its own row; the others still run, and
nothing is rolled back. Install always re-applies: it never decides an entry is already current.

- **Availability.** The desktop app is available wherever its config location is known. Cursor is available when
  `cursor-agent` (else `agent`) prints a version line. An unavailable client is `skipped`, or `failed` when it was named
  in `--client` (not through `all`) or when finding out failed.
- **Claude desktop app and Cursor** edit one JSON file: `claude_desktop_config.json` (`--desktop-config`, else the
  platform default) and `~/.cursor/mcp.json`. A symlinked file is written through to its resolved target, never
  replaced. The file is read, the `harflow` entry in `mcpServers` is set to `{"command": SERVER, "env": {"PATH": PATH}}`
  (key order and every other value kept, an existing entry replaced in place, `mcpServers` appended when new), the file
  is read again, and a different content (or a vanished file) refuses the write as a concurrent edit. Then an existing
  file is copied to `NAME.bak-YYYYmmdd-HHMMSS` (local time; `.1` to `.99` after a collision; never overwritten), and the
  new text (`json.dumps(indent=2)` plus a newline, ASCII escapes) replaces the file through a temporary file beside it
  (synced, mode of the old file kept, `0600` for a new file, then renamed). Missing parent directories are created.
  A refused or unparsable file is never touched.
- **Cursor** probes its binary again at install, then runs `<cursor> mcp enable harflow` from the home directory with
  stdin closed (60 s). A failure of that step is a `failed` row `wrote PATH, but enabling the server failed` with the
  output tail; the written file stays. Uninstall edits the file and never runs `mcp disable`.
- **Uninstall** drops only the `harflow` entry (`removed`, with a backup), or reports `not_installed` without writing
  or backing up; it never needs the server binary.
- **Dry-run** reads the same files, reports `previewed` rows with the would-be JSON beneath, and writes, backs up and
  runs nothing but the Cursor version probe. An unavailable client is still previewed, with a `note:` line.

Residual race: between the second read and the rename the file can still change; the check narrows the window and does
not close it, as in Python. A file recreated with identical bytes is not detected. Durability matches Python's (the
temporary file is synced; the directory and the backup are not), and the file sync is stricter on macOS.

Exit codes: install and `--dry-run` exit 1 when any row is `failed` or `unknown`, or when no row is `applied` or
`previewed`; uninstall exits 1 only for a `failed` or `unknown` row.

## Install, dry-run and uninstall for Claude Code, Codex, Opencode, Mistral Vibe and Antigravity

These clients keep their own configuration, so setup runs their own `mcp add` and `mcp remove` and writes no file.
Each command runs from the home directory with stdin at end of file, a 60 s limit and 1 MiB of output per stream;
the combined output is stdout followed by stderr. The client must be on `PATH` (`claude`, `codex`, `opencode`, `vibe`, `agy`), otherwise
the row is `skipped`, or `failed` when the client was named in `--client`. This holds for Opencode's uninstall too,
although it never runs `opencode`.

| Client | `mcp add` | `mcp remove` |
| --- | --- | --- |
| Claude Code | `claude mcp add harflow -s user -e PATH=P -- SERVER` | `claude mcp remove harflow -s user` |
| Codex | `codex mcp add harflow --env PATH=P -- SERVER` | `codex mcp remove harflow` |
| Opencode | `opencode mcp add harflow --env PATH=P -- SERVER` | none: never run (below) |
| Mistral Vibe | `vibe mcp add harflow --transport stdio --command SERVER --env PATH=P` (no `--`) | `vibe mcp remove harflow` |
| Antigravity | `agy mcp add --env PATH=P harflow -- SERVER` (flags before the name) | `agy mcp remove harflow` |

- **Install judge.** Exit 0 is `applied` (`add command succeeded (HINT)`: the file the client keeps its entry in).
  A timeout is `unknown`. Any other exit, a signal (negative) and a launch failure (`exit None`, the diagnostic is
  `could not run NAME: ...`) are `failed` (`add command failed (exit N)`), with the last 600 characters of the output
  as a diagnostic when there is any. The `ran:` steps show every command that was run.
- **Claude Code replaces.** Its `add` refuses an existing entry. When the first `add` exits 1 and its output (either
  stream, case-insensitive) holds `mcp server harflow already exists in`, setup runs `remove` and then `add` again. A
  `remove` that exits 1 with `no mcp server named "harflow"` counts as already gone; a `remove` that fails stops with a
  `failed` row and the old entry untouched; a second `add` that fails is `failed` and says to assume nothing is
  registered. Every doubtful row carries the exact `claude mcp add ...` command that restores the entry.
- **Uninstall.** Claude Code: exit 0 `removed`; exit 1 with the not-found text `not_installed`; timeout `unknown`;
  otherwise `failed`. Codex: a failing exit is `failed`; at exit 0 a whole output line (stripped, case-insensitive)
  `removed global mcp server 'harflow'.` is `removed`, `no mcp server named 'harflow' found.` is `not_installed`,
  anything else is `unknown`. Antigravity: at exit 0 the whole line `removed mcp server "harflow"` is `removed`, any other
  exit 0 is `unknown`; at exit 1 the whole line `error: mcp server "harflow" not found` is `not_installed`; any other
  exit is `failed`. Whole-line matching uses Python's `splitlines()`, so a longer name or a sentence that merely holds
  the text does not match.
- **Opencode** installs with the shared judge. It has no `mcp remove`: uninstall reads `config.json`, `opencode.json`
  and `opencode.jsonc` in its config directory (as `--status` does; an unreadable or unparsable file is a `failed` row)
  and never starts `opencode`. No file carrying `mcp.harflow` is `not_installed` (`nothing registered`); otherwise the
  row is `skipped` and says to remove `mcp.harflow` by hand from the listed files. `skipped` is a success exit, and the
  post-action JSON row still reports `installed: true`.
- **Mistral Vibe** trusts neither the exit code nor silence. Its `add` skips an identical entry at exit 0 and rejects a
  differing one at exit 2, so only a whole output line `Added MCP server `harflow`.` (stripped, case-insensitive, at
  exit 0) is `applied`; exit 0 without it is `unknown`. When the add says `MCP server `harflow` is already configured.`
  (exit 0) or fails with the line `vibe mcp: error: MCP server name `harflow` is already configured.` (any failing
  exit), setup runs `vibe mcp remove harflow` and adds again. That removal needs the whole line `Removed MCP server
  `harflow`.` or `MCP server `harflow` is not configured in the user config.` at exit 0; anything else stops the
  replacement without adding. Every doubtful row carries the `vibe mcp add ...` command that restores the entry, and
  the replacement inside an install makes no backup.
- **Vibe uninstall** copies `$VIBE_HOME/config.toml` (else `~/.vibe/config.toml`) to `NAME.bak-YYYYmmdd-HHMMSS` first,
  because `vibe mcp remove` rewrites the file and drops its comments. The backup is made on every uninstall, even when
  nothing is registered, and not at all when the config does not exist. A backup that fails fails the row and vibe is
  not run. The row names the backup (`backed up PATH to BACKUP first (vibe mcp remove strips comments)`) beneath every
  decoded outcome. If Vibe's output is not UTF-8, the row fails without the backup note even if a backup was made, as
  in Python. Exit 0 with the removed line is `removed`, with the not-configured line `not_installed`, anything else at
  exit 0 `unknown`; a failing exit is `failed`.
- **Dry-run** previews `would run: COMMAND` for each client, runs no command and writes nothing, even when the client
  is absent (then with a `note:` line). With `--json`, the post-action inspection still runs (`codex mcp list --json`); Vibe and Opencode inspections only read files, so a dry run starts nothing and makes no backup.
- **Untrusted runs.** When a command ran but its end or output cannot be relied on (a process it left behind could not
  be cleaned up, a pipe could not be read or never closed, or more than 1 MiB of output), the row is `unknown` with the
  text `... could not be confirmed ...` and the reason as a diagnostic. Its output is never read for a confirmation or
  a collision, and no further destructive step runs (no `remove` after such an `add`, no second `add` after such a
  `remove`). Cursor keeps `failed` for the same faults (P28B-6); the difference is P28C1-2.
- **Undecodable output** (not UTF-8) fails the row with Python's decode text, as in Python; in the middle of Claude
  Code's replacement the row also carries the restore command (P28C1-4; Vibe's replacement likewise, P28C2-3).

The Mac client allows 90 s per call. One Claude Code or Vibe replacement can run three 60 s commands plus inspection, so a slow client can
exceed it, in which case the Mac discards the output, including the restore guidance (inherited from Python; P28C1-6).
The native caller sends `--client=KEY --json` for install and adds `--uninstall` for uninstall; it never sends
`--dry-run`. The offline [P28c3 compatibility model](migration-receipts/P28c3.md) checks its version-info admission
separately from setup-report decoding; it does not execute Swift or qualify the native timeout path.

### Output

Without `--json`, install and `--dry-run` print `server:  S`, `PATH:    P` and a blank line, then one row per client
(`  LABEL  STATUS  DETAIL`, columns padded to the longest label and status), the `ran:` steps beneath a `failed` or
`unknown` row, and every diagnostic beneath its row. For `applied` and `removed` rows, closing notes follow, grouped by
identical advice and each after a blank line (the desktop app: restart it; Cursor: a long note on approvals and login).
Uninstall prints the table and the notes, with no header.

`--json` prints one `harflow.setup` document and only that on stdout: `server_path`, then `clients`, one row per
selected client from a fresh inspection after the action, with `action` set to the row's status. For an action that
`failed` or is `unknown`, `error` is its detail and the notes hold the `ran:` steps, the inspection's error as
`inspect: ...`, then the diagnostics; otherwise `error` is the inspection's and the notes hold the detail, the
diagnostics, the closing note and the inspection's notes. Uninstall documents have a null `server_path` and null
`current` on every row. Human output does no post-action inspection.

Install and `--dry-run` also print, to stderr after the report, a virtualenv warning when the server's path holds a
`.venv` or `site-packages` component, and a warning that lists the agent CLIs (`claude`, `codex`, `opencode`, `vibe`,
`agy`, `cursor-agent`) that are not on `PATH`. Warnings never change the exit code.

### Test-only write confinement

When `HARFLOW_SETUP_TEST_CONFINE_ROOT` is set, every file write is refused, writing nothing, unless it lies beneath the
canonical root. Missing directories are made through handles (`mkdirat`, re-opened without following links and checked
before descending), and the target's mode, the backup, the temporary file and the rename are relative to the opened
parent handle, whose canonical path is what is checked, so a symlink retargeted later cannot redirect them. An unusable root refuses every write. The
variable only restricts; production never sets it, and tests always do, with `HOME`, every override and
`HARFLOW_STATE_ROOT` inside the same temporary root.

## Output of `--status`

`--json` prints one `harflow.setup` v1 document, indented by two spaces with ASCII-only escapes and members in
insertion order: `server_path`, then `clients` (rows of `key`, `available`, `installed`, `command`, `current`,
`action` (null for `--status`), `error`, `notes`), then `product`, `format`, `v` and `product_version`. Usage and setup
errors are `{"error": {"code", "message"}}` in the same envelope. Without `--json`, a `server:` line, a blank line and
one row per client with its notes beneath. `product_version` is this engine's own (`0.0.13+rust`).

## Where each client is read

| Client | Source | Notes |
| --- | --- | --- |
| Claude desktop app | `--desktop-config`, else macOS `$HOME/Library/Application Support/Claude/claude_desktop_config.json`, Linux `$HOME/.config/Claude/claude_desktop_config.json` | Always available where the location is known; other platforms are unavailable. A symlinked file is read through its target. |
| Claude Code | `$CLAUDE_CONFIG_DIR/.claude.json` (a relative value is taken against `$HOME`), else `$HOME/.claude.json` | Top-level `mcpServers` only. Needs `claude` on `PATH`. |
| Codex | `codex mcp list --json`, run from `$HOME` with stdin closed, 60 s | Needs `codex` on `PATH`. |
| Opencode | `config.json`, `opencode.json`, `opencode.jsonc` in `$XDG_CONFIG_HOME/opencode` (absolute only) or `$HOME/.config/opencode` | Comments and trailing commas are read. Entries that differ between files report no single command. |
| Mistral Vibe | `$VIBE_HOME/config.toml`, else `$HOME/.vibe/config.toml` | `[[mcp_servers]]` entries named `harflow`. |
| Google Antigravity CLI | `$HOME/.gemini/config/mcp_config.json` | Needs `agy`. |
| Cursor | `$HOME/.cursor/mcp.json` | Available only when `cursor-agent`, or `agent`, prints a version line (`YYYY.MM.DD-hex`) for `--version` (15 s, inherited working directory and stdin). |

The expected registration is `harflow-server` as found on `PATH` (made absolute, symlinks not resolved) with a
`PATH` of its directory, the directories of the found CLIs (`claude`, `codex`, `opencode`, `vibe`, `agy`,
`cursor-agent`) and `git`, then `/opt/homebrew/bin`, `/usr/local/bin`, `/usr/bin`, `/bin`, `/usr/sbin` and `/sbin`,
duplicates dropped. With no `harflow-server`, `server_path` is null and every `current` is null.

## Bounded probes

The two status probes (and Cursor's `mcp enable`, which runs the same bounded runner) run in their own process group with stdin as described, output drained on two threads into
buffers of 1 MiB each. A stream past the cap is an explicit error row (Codex) or "not Cursor" (the version probe);
truncated output is never parsed. A timeout kills the group and reaps the child with a bounded poll. After the child
is gone the pipes get a grace period to close; a descendant still holding one is killed with the group and the pipes
get a second grace period. If one is still open (the descendant left the group), the capture is incomplete: Codex
reports the row error "output did not finish" and Cursor an errored availability, and the output is never parsed. A
read error other than end of file is reported the same way ("output could not be read"), and a failed kill or reap is
a cleanup error (a Codex timeout row also names it). A run therefore returns within its timeout plus three grace
periods (2 s each); status never waits on a pipe or a child without a deadline. The Codex 60 s and Cursor 15 s
budgets can together approach the Mac client's 90 s limit.

## Parity with the Python reference

The reference is HarflowMCP `setup_client.py` and `clients/*.py`. Deliberate differences are in the P28a receipt
([P28a](migration-receipts/P28a.md), [P28b](migration-receipts/P28b.md)) with their ledger rows: decoder message text,
Python's JSON leniency, argparse abbreviations, non-UTF-8 handling, the mutation gate and the platform refusal above.
