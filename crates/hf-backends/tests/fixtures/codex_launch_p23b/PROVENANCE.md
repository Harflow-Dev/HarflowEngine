P23b Codex launch fixtures: Python reference outcomes of fresh-start argv construction, `assert_safe`,
capability record and enforcement disclosure. Generated, not hand-written (except differences.txt);
regenerate with run_corpus.sh and vendor_fixtures.py named below, then diff before updating.

HarflowMCP checkout:  /Users/Shared/Code/Harflow/HarflowMCP (read-only; nothing is written into it)
Reference commit:     3ce4b9d9f69b3ce6ac6320af549868942eb302ac (src/ extracted with `git archive 3ce4b9d src`)
Python:               3.11.15 (HarflowMCP .venv)
Command:              env -i PATH=/usr/bin:/bin HOME=<scratch home> CODEX_HOME=<scratch codex home>
                      PYTHONHASHSEED=0 PYTHONDONTWRITEBYTECODE=1 LC_ALL=C.UTF-8
                      <.venv python> -I -B p23b_probe.py <out> <extracted src> <scratch>
Driver:               /Users/Shared/Code/Harflow/.claude-work/engine/streams/c/p23b-corpus/run_corpus.sh
Scope:                no codex process is launched and no real ~/.codex is read: only
                      CodexBackend.build_start_argv, build_resume_argv (resume shapes feed the verdict table only),
                      assert_safe, enforcement (against generated scratch config.toml files) and the server.py
                      check functions are evaluated. No network.

Generator location:   OUTSIDE this repository, in /Users/Shared/Code/Harflow/.claude-work/engine/streams/c/p23b-corpus
                      (sha256 sums at the end). These fixtures cannot be regenerated from this repository alone:
                      regeneration needs that directory and a HarflowMCP checkout containing the reference commit.

Fixtures (sha256):
  ed88fbd7076b010f37d412b532f2f1ea7c557b646d8654ef3fe1b0c2a9e84bc5  cases.txt
  0c639c62655a7c5808d39b56604f54620ba8771ca3313b94ec8bad8da94c6b25  direct.txt
  99c339bac2594deb3f2b89b6545738acda384570f8ea014ce0a5da215e722a5a  verdicts.txt
  56ddc264ea54c160b73d1ac267761d62cac154171b1c6579a92f6f9241aa8c80  enforcement.txt
  ad4ae78d09bd12084aad65ff9b4ff21ee4ff177f543877117198a5d629060b7d  differences.txt  (hand-written)

cases.txt: one tab-separated line per ctl-and-builder case: id, freedom, network, model (hex or -), effort (hex or -),
    cwd (hex), prompt (`h:<hex>` or `r:<hex unit>:<count>`), session (hex or -), max_turns (or -), then
    `ctl_err <hex message>` (the ctl.py:1658-1666 gate refused) | `build_err <type> <hex message>` |
    `ok <shape> <comma-separated hex argv[1:]> <hex initial input | - | @prompt>`; `@prompt` stands for the prompt
    bytes of a long prompt. Python's argv[0] (`codex`) is dropped.
direct.txt: the same columns, for builder calls that bypass the ctl gate (session, turn cap, network, blank prompt,
    unsafe model or cwd), to pin the order of the builder's own refusals.
verdicts.txt: one line per Python `assert_safe` call on a mutated argv: id, freedom, network, model, effort, cwd, prompt,
    stdin_mode (devnull|pipe|pipe_once), initial input, env (`hexkey=hexvalue,...` or -), hex argv[1:], then
    `ok` | `err <type>` (the Python message is dropped by vendor_fixtures.py to bound the size). Base requests are valid fresh starts; mutations cover every check.
enforcement.txt: `enforcement <config> <freedom> <network> <observed roots hex list> ok <mechanism> <os_enforced>
    <writes_confined> <writable_roots> <commit_push_blocked> <direct_commit_commands_denied> <local_commit>
    <publish_attempts_allowed> <network_access> <caveats> <read-only note | ->` or `err <type> <hex message>`
    for 6 config.toml scenarios (none, roots, profile, malformed, non-string, empty-list); `capability <key>
    <value>` lines are the Python capability record (caveats as hex).
differences.txt: HAND-WRITTEN, not generated: `<mutation-name fragment>\t<ledger row>: <reason>` rules for verdict rows where Python
    accepts and Rust refuses (every rule must match at least one row; see codex_verdict_oracle.rs).

Generator sources (sha256):
  258997d517086a248b76e00a4b0e013842276ab83cfaa323b5299ad862675a81  p23b_probe.py
  c8e9d61a1e4d1dd29ab573e51ec1b49b979817739f58f79e31a0ce1d6476ded7  run_corpus.sh
  3c42b074edd1368e13410f130aba8108000f9603f789081fd2af0c9f75ac90b2  vendor_fixtures.py
