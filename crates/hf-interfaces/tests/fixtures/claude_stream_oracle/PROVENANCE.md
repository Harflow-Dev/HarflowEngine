P05b Claude stream oracle: Python reference outcomes of ingest, normalize, denial classification and classify
over the recorded and synthetic fixtures. Generated, not hand-written; regenerate with run_oracle.sh and
vendor_p05b.py (named in PROVENANCE.json), then diff before updating.

HarflowMCP checkout:  /Users/Shared/Code/Harflow/HarflowMCP
Reference commit:     3ce4b9d9f69b3ce6ac6320af549868942eb302ac (src/ extracted with `git archive`)
Command:              env -i HOME=<scratch home> HARFLOW_STATE_ROOT=<scratch root> PYTHONHASHSEED=0 PYTHONPATH=<extracted src>
                      PATH=/usr/bin:/bin LC_ALL=C.UTF-8 <.venv python> -s -P gen_oracle.py --fixtures ... --out expected.jsonl
Driver:               /Users/Shared/Code/Harflow/.claude-work/engine/streams/stream-b/p05b-oracle/run_oracle.sh

One JSON object per line, sorted keys: fixture, stdout_sha256, exit_code, freedom (write_in_repo), events
([{line, event}]), acc (selected Accumulator fields), claude_code_version, classified_denials,
denial_categories, status, continuation_reason. Stdout is replayed first, stderr second.
