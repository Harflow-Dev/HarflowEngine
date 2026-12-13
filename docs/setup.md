# harflow-setup

`harflow-setup` registers the Harflow server with the Claude desktop app and each agent CLI found. This engine serves
the read-only path, and nothing else.

```sh
harflow-setup --status [--client NAME[,NAME...]] [--desktop-config PATH] [--json]
harflow-setup --help
```

It reports, for each selected client, whether it is available, whether it has a `harflow` entry, what that entry
launches, and whether that is what an install would write now. It reads configuration and asks two CLIs
questions; it creates and writes nothing, including the state root.

## What is served and what refuses

| Request | Result |
| --- | --- |
| `--status`, with or without `--json` | Served. |
| `--help` | Served; the text is Python's argparse help at 80 columns. |
| Usage mistakes | `usage` envelope under `--json`, `harflow-setup: error: MESSAGE` on stderr, exit 2. |
| Install (no action flag), `--dry-run`, `--uninstall` | Parsed and validated, then refused as a `setup_error`: `install and uninstall are not available in this engine yet`, exit 1. The state-root check, the `--dry-run` conflict check, client selection and the `--desktop-config` check run first, so their errors win. |

`setup.v1` is not advertised by `harflow-ctl version-info`: its capability covers install and uninstall, which are
refused here. Until they land, a client must not select this binary for setup actions other than `--status`.

## Order of checks

1. Arguments. 2. The state root: when `HARFLOW_STATE_ROOT` is set (even empty) it must be nonempty and absolute;
otherwise a home directory must exist. Nothing under the root is read or created. 3. `--dry-run` with `--status` or
`--uninstall` is a usage error. 4. Client selection: none means all seven in registry order; comma lists and repeats
are accepted, `all` expands in place, the first unknown name is a `setup_error`, duplicates drop keeping the user's
order. 5. `--desktop-config` without the desktop app selected is a `setup_error`. 6. The action.

Exit codes: help 0; usage errors, an invalid state root and a dry-run conflict 2; setup errors 1; `--status` 1 only
when some row reports an error, otherwise 0 (an absent or unregistered client is an answer, not an error).

## Output

`--json` prints one `harflow.setup` v1 document, indented by two spaces with ASCII-only escapes and members in
insertion order: `server_path`, then `clients` (rows of `key`, `available`, `installed`, `command`, `current`,
`action` (always null here), `error`, `notes`), then `product`, `format`, `v` and `product_version`. Usage and setup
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

The two child processes run in their own process group with stdin as described, output drained on two threads into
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
([P28a](migration-receipts/P28a.md)) with their ledger rows: decoder message text, Python's JSON leniency, argparse
abbreviations, non-UTF-8 handling, and the refusals above.
