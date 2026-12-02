"""Schema-pinned test oracle for one disposable root, never a product client API."""
import re
import sqlite3
from pathlib import Path
from .policy import CustodyError, Identity


def _identity(text):
    parts = text.split(":")
    if len(parts) != 4:
        raise CustodyError("binding identity format")
    return Identity(int(parts[0]), int(parts[1]), int(parts[2]), parts[3])


def corroborate(database, scratch_root, task, owner, fake):
    """Read one same-snapshot task binding. SQLite may rebuild scratch SHM.

    Caller records SHM inventory before/after; no mutation/recovery is retried.
    """
    database, scratch_root = Path(database), Path(scratch_root)
    if (not database.is_absolute() or not scratch_root.is_absolute()
            or database.is_symlink() or scratch_root.is_symlink()
            or not database.is_relative_to(scratch_root)
            or not database.is_file() or not isinstance(task, str) or len(task) > 64):
        raise CustodyError("not a scratch database")
    connection = None
    try:
        connection = sqlite3.connect(database.as_uri() + "?mode=ro", uri=True, timeout=0.2)
        connection.execute("PRAGMA query_only=ON")
        connection.execute("BEGIN")
        version = connection.execute("PRAGMA user_version").fetchone()[0]
        if version != 9:
            raise CustodyError("scratch schema pin")
        rows = connection.execute(
            "SELECT l.generation,l.attempt,l.operation,o.owner_process,o.child,s.generation "
            "FROM lifecycle_records l JOIN ownership_records o ON o.operation=l.operation "
            "JOIN store_identity s ON s.singleton=1 WHERE l.task=? LIMIT 2", (task,)).fetchall()
        if len(rows) != 1:
            raise CustodyError("missing or ambiguous binding")
        generation, attempt, operation, encoded_owner, encoded_fake, actual = rows[0]
        if (generation != actual or not re.fullmatch("[0-9a-f]{32}", generation)
                or not isinstance(attempt, str) or not attempt or len(attempt) > 64
                or _identity(encoded_owner) != owner or _identity(encoded_fake) != fake):
            raise CustodyError("incoherent binding")
        return {"task": task, "generation": generation, "attempt": attempt,
                "operation": operation, "oracle": "scratch-query-only-schema9",
                "shared_memory_rebuild_possible": True}
    except (sqlite3.Error, ValueError, TypeError, AttributeError) as exc:
        raise CustodyError("scratch binding unavailable") from exc
    finally:
        if connection is not None:
            connection.close()
