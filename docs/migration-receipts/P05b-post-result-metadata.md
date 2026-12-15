# Inert ordinary Claude metadata around a result

The ordinary strict decoder recognizes a bounded root `system:task_summary`
for the initialized session and attempt. The allowed envelope carries
optional detail and UUID fields, with strict field, type and size validation.
The writer records the raw bytes before and after a result. The envelope
does not emit a normalized event or supply a task result, task summary, quota
diagnostic or control action.

A root `rate_limit_event` with exact status `allowed` can follow an admitted
result. That metadata preserves the recorded result and summary and emits
no normalized event. The existing rejected-event path still stages a quota
diagnostic only through acknowledged capture. The first acknowledged
positive across the capture pipes still controls a clean settlement.

The synthetic `post_result_metadata` fixture supplies the allowed-event tail.
The r06 tool-use and r07 permission-denial recordings supply task-summary
envelopes on both sides of the result. Remaining r07 parity work includes
permission-denial and thinking metadata. Strict refusal of unrelated
post-result records records a gap and retains the earlier result witness.
