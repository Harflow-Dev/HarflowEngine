# Ordinary Claude quota error envelopes

The strict ordinary writer recognizes a bounded root `type:error` envelope only when the existing Claude classifier identifies quota. The writer requires a validated init for the capture. If the envelope has a session field, it must be a valid exact match. An absent field can supply the quota diagnostic without assigning a session to the record. Nested, effect-bearing, malformed and non-quota errors retain strict refusal. The session exception applies only to the ordinary production decoder.

The admitted line stages the diagnostic with its exact stdout range and adds no normalized event or result witness. The normal acknowledged capture still closes input after this error. The writer latches the first positive only after publishing and acknowledging the capture, with the same cancellation and clean settlement guards as the existing quota sources.

The failed terminal projection uses `stream:error` and the existing bounded reset representation. The validator checks the committed stdout range and reconstructs the status and finished event. The 16,384-byte bound still applies. A strict refusal records an observation gap, prevents admission of later lines and preserves an already admitted result. This can differ from Python for a non-quota error before a success or a related quota error outside the admitted correlation rules.

Remaining parity work includes timed process intervention, generic error tolerance and turn-cap classification.
