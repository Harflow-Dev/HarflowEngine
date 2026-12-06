"""Independent settled-store oracle for reduced disk-space cases."""
import hashlib
import re
import shutil
import sqlite3
import struct
import zlib
from contextlib import closing
from pathlib import Path


def decode_watermark(raw: bytes, generation: str) -> int:
    if len(raw) != 8192 or not re.fullmatch(r"[0-9a-f]{32}", generation):
        raise ValueError("invalid watermark length or generation")
    values = []
    for offset in (0, 4096):
        block = raw[offset:offset + 4096]
        valid = (block[:8] == b"HFWMARK1" and not any(block[48:60])
                 and not any(block[64:])
                 and struct.unpack("<I", block[60:64])[0] == zlib.crc32(block[:60]))
        if valid:
            if block[8:40] != generation.encode("ascii"):
                raise ValueError("foreign watermark generation")
            values.append(struct.unpack("<Q", block[40:48])[0])
    if not values:
        raise ValueError("no valid watermark slot")
    return max(values)


def snapshot_store(root, destination, *, immutable_main_only=False):
    """Copy a settled database and WAL to host storage before read-only SQLite use."""
    root, destination = Path(root), Path(destination)
    wal = root / "store.sqlite3-wal"
    if immutable_main_only and (wal.exists() or wal.is_symlink()):
        raise ValueError("immutable main-only snapshot requires absent WAL")
    destination.mkdir(mode=0o700)
    for name in ("store.sqlite3", "store.sqlite3-wal", "store.watermark", "store.identity"):
        source = root / name
        if source.exists():
            shutil.copyfile(source, destination / name)
    database = destination / "store.sqlite3"
    query = "?mode=ro&immutable=1" if immutable_main_only else "?mode=ro"
    with closing(sqlite3.connect(database.as_uri() + query, uri=True)) as connection:
        integrity = connection.execute("PRAGMA integrity_check").fetchall()
        if integrity != [("ok",)]:
            raise ValueError(f"integrity_check failed: {integrity}")
        generation = connection.execute("SELECT generation FROM store_identity WHERE singleton=1").fetchone()[0]
        sequence = connection.execute("SELECT value FROM commit_sequence WHERE singleton=1").fetchone()[0]
        tables = connection.execute("SELECT name FROM sqlite_schema WHERE type='table' ORDER BY name").fetchall()
        rows = {}
        for (name,) in tables:
            quoted = '"' + name.replace('"', '""') + '"'
            rows[name] = sorted(repr(row) for row in connection.execute(f"SELECT * FROM {quoted}"))
    mark = decode_watermark((destination / "store.watermark").read_bytes(), generation)
    identity = (destination / "store.identity").read_text().splitlines()
    if len(identity) != 3 or identity[0] != "harflow-storage-2" or identity[2] != generation:
        raise ValueError("database and store identity generations differ")
    if mark > sequence:
        raise ValueError("acknowledged watermark exceeds database sequence")
    return dict(generation=generation, sequence=sequence, watermark=mark,
                rows=rows, integrity="ok", logical_sha256=hashlib.sha256(repr(rows).encode()).hexdigest())


def assert_unchanged(before, after):
    if before != after:
        raise ValueError("preflight refusal changed settled store")
