# P05b Claude decoder completion

## Scope and authority

This candidate completes the tolerant recorded-stream decoder on stream-b
baseline `155ce45`, following the approved decoder completion plan. It changes
no host wiring, schema, provider runtime or published contract. Synthetic and
vendored recorded streams are offline evidence, not live adapter qualification.

## Transaction and resource bounds

The decoder stages small scalar replacements, evidence-map upserts/removals and
indexed denial replacements/appends. Commit applies those deltas; rollback or
any subsequent decode discards them, including malformed, empty and unparsable
lines. A same-line tool result sees preceding tool input. Projection reads the
staged scalar state without changing it. The renderer disclosure counter stays
outside the line transaction.

Retained byte accounting includes ID/key copies, compact JSON payloads and cached
serialized denial records. It is a serialized-evidence budget, not a measured
allocator/RSS limit. Committed entries and their bounded undecided replacements
can coexist until commit/rollback. The input line remains independently limited
to 8 MiB.

| Evidence | Count | Accounted bytes | Detail rule |
| --- | --- | --- | --- |
| Tool context | 65536 | 1 MiB | Input up to 8192 serialized bytes retained compactly; otherwise retain command/file_path/notebook_path/path each at most 1024 UTF-8 bytes and mark incomplete. Tool names at most 256 bytes. |
| Denial body plus typed index | 256 | 512 KiB | Charge twice the serialized body, twice the index key and fixed entry overhead. Keep prior body if its replacement cannot fit. |
| Refusal text | 256 | 1 MiB | Complete text only, at most 4096 Unicode characters; larger text invalidates prior exact text authority. Existing IDs may update at the entry cap. |
| Result witness IDs | 256 | 64 KiB | Only admitted denial bodies can promote IDs; rejected bodies/replacements cannot. IDs are at most 4096 bytes. |
| Denial work per line | N/A | 1 MiB | Charge incoming compact JSON and replacement-copy work before cloning. Coalesce duplicate fields before constructing a replacement body. |

The persistent typed index preserves first-seen order and distinguishes tool IDs
from compact-JSON keys. Later duplicate fields win in admitted shallow merges.
Unchanged denial bodies are not reserialized when another denial arrives.
Tool-context budget failure invalidates prior same-ID context. A new tool-use
observation invalidates older refusal text. A same-ID error result with unusable
non-string content also stages text invalidation; commit removes the older text
and rollback preserves it. Harness prefix attribution also
requires the retained denial context to equal current complete tool context.
Incomplete/truncated command context cannot establish a denied-command prefix.
Provider-supplied `harflow_access_deny` is removed before classification and
restored only when the local classifier proves the attribution; unrelated vendor
fields retain their shallow-merge behavior.

The first denial body, witness or work overflow stages one lifetime flag and
`Permission denial details exceeded the decoder limit.` notice. If no real
bodies were admitted, the neutral denial replacement contains a fixed no-ID
summary with `reason` and unclassified `classification_basis.reason` equal to
`denial_evidence_limit`. This summary has internal provenance, never enters the
vendor-key index, and cannot promote a witness. Provider fields cannot grant it
internal provenance. Real admitted denials replace the fallback. Rollback drops
an undecided overflow flag and notice. Nonempty denial evidence blocks automatic
turn-cap continuation; turn-cap exit zero still classifies as `timed_out`.

## Parity reconciliation

The external parity ledger records P-P05B-2, 3, 5, 9, 10 and 13 through 18. In
particular, the dotless-i matcher difference, unsupported JSON numerics and
bounded evidence are deliberate differences. Empty MCP server normalization in
the oracle is display normalization, not proof of identical raw accumulator
representation. Host overlay/validator and unrendered-event terminal disclosure
remain pending in the subsequent host slice.

## Validation status

Scoped verification passed format, all-target clippy in hf-domain and
hf-interfaces, both crates' tests, and the host continuation-policy integration
test. The 1,220 scoped Rust tests passed, including the recorded oracle with
its documented fixture differences. The architecture guard identified the
previous 734-row generated word-table file. The split preserves the table's
type and all 734 ordered ranges. After the split, format, scoped clippy, all
101 hf-domain tests, the architecture guard and the legacy-name guard passed.

The full rebased workspace gate remains required before main publication.
The neutral accumulator's lifetime background-task set remains a separate bounds
check before host wiring.
