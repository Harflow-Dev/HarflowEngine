"""Bounded byte framing for private custody pipes."""
import json
import math
import os
import selectors
import time
from .policy import CustodyError


def packed(value):
    return json.dumps(value, sort_keys=True, separators=(',', ':'), ensure_ascii=True).encode('ascii')


def read_record(stream, deadline, cap=8192):
    data = bytearray()
    with selectors.DefaultSelector() as selector:
        selector.register(stream, selectors.EVENT_READ)
        while time.monotonic() < deadline:
            if not selector.select(max(0, deadline - time.monotonic())):
                break
            chunk = os.read(stream.fileno(), 1)
            if not chunk:
                raise CustodyError("control EOF")
            if chunk == b"\n":
                return bytes(data)
            data.extend(chunk)
            if len(data) > cap:
                raise CustodyError("record cap")
    raise CustodyError("record deadline")


def finite_json(data, cap=8192):
    if not isinstance(data, bytes) or len(data) > cap:
        raise CustodyError("JSON cap")
    try:
        value = json.loads(data, parse_constant=_refuse_constant,
                           parse_float=_finite_float, object_pairs_hook=_unique_object)
    except (ValueError, UnicodeError, RecursionError) as exc:
        raise CustodyError("invalid JSON") from exc
    if not isinstance(value, dict):
        raise CustodyError("object required")
    return value


def _refuse_constant(_):
    raise ValueError("nonfinite constant")


def _finite_float(text):
    value = float(text)
    if not math.isfinite(value):
        raise ValueError("nonfinite float")
    return value


def _unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate key")
        result[key] = value
    return result
