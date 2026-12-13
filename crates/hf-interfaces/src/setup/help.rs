//! The `--help` text, as Python's argparse prints it at 80 columns.

pub const HELP: &str = "usage: harflow-setup [-h] [--client NAME] [--desktop-config DESKTOP_CONFIG]
                     [--dry-run] [--status | --uninstall] [--json]

Register HarflowMCP with the Claude desktop app and each agent CLI found.

options:
  -h, --help            show this help message and exit
  --client NAME         which client to register with; repeatable or comma-
                        separated. One of claude-desktop, claude-code, codex,
                        opencode, vibe, antigravity, cursor, or 'all'.
                        Defaults to the desktop app plus each agent CLI found.
  --desktop-config DESKTOP_CONFIG
                        config file for the Claude desktop app (defaults to
                        its usual location)
  --dry-run             install only: print what would be written or run,
                        without changing anything
  --status              report whether each client has HarflowMCP registered;
                        changes nothing
  --uninstall           remove HarflowMCP from each client (opencode has to be
                        edited by hand)
  --json                print one Harflow setup v1 document, including
                        usage/setup_error envelopes

State root: HARFLOW_STATE_ROOT, otherwise Path.home()/.harflow. Invalid
overrides refuse before setup actions.
";
