# Linux retained spawn source checkpoint

This slice shares the bounded spawn specification, retained owner and capture
buffering with GNU/Linux while keeping Darwin spawn bytes and host gates intact.
The Linux adapter owns pinned executable/cwd selection and spawning-thread procfs
audit. The single new hf-sys boundary owns native GNU spawn actions, attributes
and cleanup; architecture policy pins its exact source and consumer.

The [retained-spawn design](../linux-retained-spawn.md) records the GNU symbol
baseline, descriptor policy, custody behavior and limitations. Public run/resume,
owner/writer channels and backend discovery remain on their existing gates.

Validation is pending the integrated local gate and actual hosted Linux native
fixture execution. This receipt establishes source scope only; it does not claim
runtime qualification, publication, release or migration acceptance.
