"""Independent task-list watcher wire checks; cursors remain opaque."""
from .oracles import ConformanceError, strict_json, validate_envelope

MAX_DOCUMENT_BYTES = 16384
MAX_CURSOR_BYTES = 2048


def validate_watch_result(result, raw_bytes):
    if not isinstance(raw_bytes, bytes) or len(raw_bytes) > MAX_DOCUMENT_BYTES:
        raise ConformanceError('watch success exceeds whole-document byte bound')
    document = strict_json(raw_bytes)
    validate_envelope(document, 'harflow.ctl', None)
    if 'error' in document or document.get('result') != result or not isinstance(result, dict):
        raise ConformanceError('watch success/result mismatch')
    state = result.get('state')
    if state not in ('baseline', 'changed', 'timeout', 'reset', 'unavailable'):
        raise ConformanceError('invalid watch state')
    cursor = result.get('cursor')
    try:
        valid = isinstance(cursor, str) and 0 < len(cursor.encode('utf-8')) <= MAX_CURSOR_BYTES
        reason = result.get('reason')
        valid_reason = isinstance(reason, str) and 0 < len(reason.encode('utf-8')) <= MAX_DOCUMENT_BYTES
    except UnicodeError as exc:
        raise ConformanceError('watch string is not UTF-8') from exc
    if state == 'unavailable':
        if 'cursor' not in result or cursor is not None:
            raise ConformanceError('unavailable watch requires explicit null cursor')
    elif not valid:
        raise ConformanceError('watch cursor is empty or exceeds UTF-8 byte bound')
    if state in ('reset', 'unavailable'):
        if not valid_reason:
            raise ConformanceError('watch state requires nonempty bounded reason')
    elif 'reason' in result:
        raise ConformanceError('healthy watch state carries reason')
    return result
