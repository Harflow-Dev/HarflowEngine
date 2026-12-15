# Ordinary Claude stderr quota diagnostics

The ordinary Claude writer checks bounded lines from its published and acknowledged stderr capture. It keeps the first recognized quota diagnostic and its source byte range. A line over 64 KiB is discarded through its newline. A final line without a newline is eligible only after exact capture endpoint and drain verification.

On a clean ordinary settlement, the existing Claude policy treats this diagnostic as a failed outcome. Terminal status and header carry the canonical category, reason, and `stderr` source. The finished event keeps its existing shape. Adopted cancellation takes precedence. Background and incomplete-capture settlements continue through their existing paths.

The terminal validator reconstructs the status and finished event from typed host-attested evidence. It compares the source range, previous committed endpoints, clean final observation, and exit code. The host passes the same proposed observation to the validator and to the owner attestation. Storage checks the attestation against the observation it writes and applies its independent status admission rules. The validator does not reread raw capture. A diagnostic that exceeds the 16,384-byte projection budget uses the exact baseline failed status with the diagnostic omitted. Baseline projections that already exceed that budget retain their refusal.

The production writer still uses the strict stdout path. This slice does not combine stdout and stderr diagnostics, qualify provider runs, publish a turn-cap status, or populate the future limit-hit index.
