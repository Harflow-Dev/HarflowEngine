# Run background requirement

On macOS arm64 the Rust `harflow-ctl run` command accepts
`--background-requirement required|incidental`. Omission records `required`.
Other values, missing values and repeated options are usage errors (exit 2).
The existing backend and launch admission checks still apply. The capability
`run-background-requirement.v1` is advertised through the existing platform gate.
The canonical contract remains in HarflowMCP; its Python command does not implement
this Rust option. The shared vendored contract bundle remains 0.0.13.

Both declarations are durable before launch in the production HFTI v4 namespace,
separate from the private HFTI v3 fixture namespace. Required retains the existing
execution behavior: background tracking and idle cutoff are disabled. Incidental
authorizes the existing background tracking and a fixed quiet interval of
600,000 milliseconds. There is no caller-supplied idle duration. Configuration
bytes include the declaration and, for incidental, the resolved fixed interval;
their SHA-256 digest is bound to both invitation and metadata.

Historical HFTI v2 records have no declaration. They remain conservative and
cannot acquire a declaration from the current engine version or launch option.
Production validation accepts historical and declared records independently in
mixed inventories. It refuses fixture bytes, unrecognized namespaces,
noncanonical configuration and declaration-stripped invitations. Historical
production configurations must retain their original canonical digest.

The dispatcher retains the prepared invitation bytes, the original owner validates
them against the stored preparation, and the HFTW v2 writer bootstrap carries
those same bytes. The original writer validates its stored intent and retains the
same prepared request through transfer and publication. HFTW v1 remains a distinct
historical codec and is not selected by the production writer entry.

After the fixed quiet interval, an incidental candidate with exactly one open
background task may receive one stop request. Its operation identifier comes from
the OS randomness adapter. Zero or several open tasks select no stop. A previous
attempt is never retried. Cancellation observation, current stream frontiers,
exact input accounting, writer registration and confirmation, and settled result
witnesses remain necessary. An ambiguous or unqualified outcome uses the existing
conservative terminal path. Successful result publication after a qualified stop
does not establish descendant containment or resource release.

Offline codec, parser and fake-process tests are separate from live provider
qualification. This implementation does not authorize a provider probe, a fresh
S3/S4 qualification run, a release or an engine-contract ownership transfer.

Declared incidental runs also retain ordinary successful completion when their
current successful root result is last in the lossless stream and every observed
background obligation completed successfully, including an empty inventory.
This natural path requires no registered stop attempt, no open or incomplete
activity, no earlier failed root result and no ambiguous task binding. Its separate
terminal admission validates an all-success witness and checks pending and adopted
cancellation in the same publication transaction. A bounded summary must match the
qualified current result. The selective-stop path keeps its separate exactly-one-
failed-obligation rule.
