# Ordinary Claude stdout quota diagnostics

The ordinary Claude writer recognizes a positive root `rate_limit_event` after the strict stream has admitted the complete line for the current session and attempt. It stages the diagnostic with its exact stdout range. The first positive from either pipe wins after capture publication and raw acknowledgement, in the order the writer handles those operations. The owner exchanges stdout first when both are in one capture batch. A newline-free stderr tail becomes eligible at clean finish if the slot is empty.

A positive root rate-limit event can follow the admitted result without changing the result witness or adding a normalized event. Nested metadata has its existing stream behavior and supplies no diagnostic. An observation gap or known loss before terminal settlement suppresses the diagnostic. Adopted cancellation, background runs and non-ordinary settlement retain their existing paths.

The failed terminal status carries category, reason and either `stream:rate_limit_event` or `stderr`. Valid stream reset values retain their JSON type and use the existing compact projection encoding. An absent or invalid reset is omitted. The terminal validator checks the committed range on the corresponding pipe and reconstructs the same status and finished event. It checks the shared previous and proposed observation and preserves the 16,384-byte projection budget. If the diagnostic would exceed that budget, the failed baseline is published without the diagnostic.

The remaining parity work includes generic stream error envelopes, tolerant production admission, provider reset notices, early usage-limit settlement, turn-cap status and live qualification.
