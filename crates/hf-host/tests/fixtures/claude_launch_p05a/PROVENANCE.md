P05a Claude launch fixtures: Python reference outcomes of argv construction, capability checks and
enforcement disclosure. Generated, not hand-written; regenerate with run_corpus.sh and vendor_fixtures.py
named below, then diff before updating.

HarflowMCP checkout:  /Users/Shared/Code/Harflow/HarflowMCP
Reference commit:     3ce4b9d9f69b3ce6ac6320af549868942eb302ac (src/ extracted with `git archive 3ce4b9d src`)
Python:               3.11.15 (HarflowMCP .venv)
Command per step:     env -i HOME=<scratch home> HARFLOW_STATE_ROOT=<scratch root> PYTHONHASHSEED=0
                      PYTHONPATH=<extracted src> PATH=/usr/bin:/bin LC_ALL=C.UTF-8
                      <.venv python> -s -P <probe.py | -c 'from harflow_mcp.ctl import main; ...'>
Driver:               /Users/Shared/Code/Harflow/.claude-work/engine/streams/stream-b/p05a-corpus/run_corpus.sh
Scratch:              .../p05a-corpus/scratch (nothing else is written)
Scope:                no backend is launched: only ClaudeBackend.build_start_argv, with_system_guidance,
                      enforcement and the server.py/ctl.py check functions are evaluated; the argparse
                      lines run `harflow-ctl run` only for inputs argparse refuses before any registry call.

Generator location:   OUTSIDE this repository, in /Users/Shared/Code/Harflow/.claude-work/engine/streams/stream-b/p05a-corpus
                      (its sha256 sums are listed at the end). These fixtures cannot be regenerated from this
                      repository alone: regeneration needs that directory and a HarflowMCP checkout at the
                      reference commit.

Fixtures (sha256):
  89291e2e0520ae382d27700e06b75efce9a15a7042eb3eadd8efde0fdcab6ea9  enforcement.txt
  c80442a23ed388a322c4512199769b8f3ffb43f45180088d89659f01e462a927  refusals.txt
  d91e42fd1fd63f811a930103389d7461e40cbe0147d7ab912d9288296fce7ee2  argparse.txt

enforcement.txt: `enforcement <freedom> <network>` sorted-key JSON of Enforcement.as_dict(); `notice` hex of the
    uncontrolled-network notice; `capabilities` JSON; `guidance` lines: argv after with_system_guidance (P-P05-1).
refusals.txt: `ref` lines: the ctl.py:1658-1666 check sequence for (prompt, freedom, max_turns, effort, model,
    network) -> `ok` or the hex message; `int` lines: Python `int(text)` of a `--max-turns` text.
argparse.txt: `argparse <flag> <hex value> <exit code> <hex stderr>`: the real `harflow-ctl run` argparse refusal.

Generator sources (sha256):
  29a5cea33e25b1342bda1c9e8c9eb8d115b4a93389e3ac8fed86d537ab2c6852  gen_p05a_corpus.py
  0054a76d6c268a4e9ad73f134afe98519f12b38b3ac55d8ecfb4b4914e508e40  p05a_probe.py
  9fefe21043b871db15f40474ede9e6bc4c1538e39eef0c766fcbf04ea6ff1c62  run_corpus.sh
  34a52fd8fdc5becd4c64631e50867d2f1aa2e9529043ca628cebb7fa905916c1  vendor_fixtures.py
