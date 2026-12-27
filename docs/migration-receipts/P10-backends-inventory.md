# Backend inventory

The reference is HarflowMCP `3ce4b9d`, `src/harflow_mcp/ctl.py:838-855`.
On Unix, plain `backends` reports one advisory Claude presence row and exits 0.
`--json` is refused with a structured usage error. Structured inventory,
`qualify`, `backend-models`, and the other five backends remain open; P10 stays
open.

The inventory starts no subprocess, opens no store, creates no root and adds
no capability token. The shared lookup drops non-UTF-8 PATH entries, unlike
Python. Presence follows `shutil.which` rules and can report installed where
launch discovery refuses the same PATH, including unset PATH, relative or empty
entries, or size bounds. The row is advisory and does not feed run admission.
