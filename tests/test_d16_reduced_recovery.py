"""Focused tests for reduced D16 recovery-refusal scoring."""

import unittest
import sqlite3
import tempfile
from pathlib import Path

from ctl_support import identity_text, storage_constants, watermark_bytes
from d16_runtime.reduced_recovery import score_refusal
from d16_runtime.reduced_store_checks import snapshot_store


ROOT = "/private/tmp/d16-case/state"
GENERATION = "a" * 32


def refusal_document(**data):
    return {"error": {
        "code": "state_busy",
        "data": {
            "state_root": ROOT,
            "reason": "ambiguous_owner",
            "recovery_supported": True,
            **data,
        },
    }}


class RecoveryRefusalScoringTests(unittest.TestCase):
    def test_accepts_exact_ambiguous_owner_refusal_without_progress(self):
        self.assertIsNone(score_refusal(1, refusal_document(), ROOT))

    def test_rejects_wrong_or_incomplete_public_outcomes(self):
        cases = (
            (0, refusal_document()),
            (True, refusal_document()),
            (1, {"result": {"status": "completed"}}),
            (1, {"error": {"code": "state_recovery_failed", "data": {}}}),
            (1, refusal_document(reason="active_owner")),
            (1, refusal_document(state_root=ROOT + "-other")),
            (1, refusal_document(recovery_supported=False)),
        )
        for code, document in cases:
            with self.subTest(code=code, document=document):
                with self.assertRaises(ValueError):
                    score_refusal(code, document, ROOT)

    def test_rejects_any_published_recovery_progress(self):
        for key, value in (("operation_id", "a" * 32),
                           ("backup_id", "a" * 32),
                           ("backup_path", "/private/tmp/backup"),
                           ("phase", "planned")):
            with self.subTest(field=key):
                with self.assertRaises(ValueError):
                    score_refusal(1, refusal_document(**{key: value}), ROOT)


class MainOnlySnapshotTests(unittest.TestCase):
    def test_checkpointed_missing_wal_is_read_from_host_copy(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary) / "state"
            root.mkdir()
            database = root / "store.sqlite3"
            with sqlite3.connect(database) as connection:
                connection.execute("PRAGMA journal_mode=WAL")
                connection.execute("PRAGMA wal_autocheckpoint=0")
                connection.execute(
                    "CREATE TABLE store_identity(singleton INTEGER PRIMARY KEY, generation TEXT)"
                )
                connection.execute(
                    "CREATE TABLE commit_sequence(singleton INTEGER PRIMARY KEY, value INTEGER)"
                )
                connection.execute("CREATE TABLE task_headers(id TEXT PRIMARY KEY)")
                connection.execute("INSERT INTO store_identity VALUES (1, ?)", (GENERATION,))
                connection.execute("INSERT INTO commit_sequence VALUES (1, 4)")
                connection.execute("INSERT INTO task_headers VALUES ('confirmed-task')")
                connection.commit()
                self.assertEqual(
                    connection.execute("PRAGMA wal_checkpoint(TRUNCATE)").fetchone(),
                    (0, 0, 0),
                )

            for suffix in ("-wal", "-shm"):
                (root / (database.name + suffix)).unlink(missing_ok=True)
            (root / "store.identity").write_text(
                identity_text(storage_constants(), GENERATION), encoding="ascii"
            )
            (root / "store.watermark").write_bytes(watermark_bytes(GENERATION, 4, 4))
            names_before = sorted(path.name for path in root.iterdir())
            bytes_before = database.read_bytes()

            snapshot = snapshot_store(
                root, Path(temporary) / "snapshot", immutable_main_only=True
            )

            self.assertEqual(snapshot["integrity"], "ok")
            self.assertEqual(snapshot["generation"], GENERATION)
            self.assertEqual(snapshot["sequence"], 4)
            self.assertEqual(snapshot["watermark"], 4)
            self.assertIn("('confirmed-task',)", snapshot["rows"]["task_headers"])
            self.assertEqual(sorted(path.name for path in root.iterdir()), names_before)
            self.assertEqual(database.read_bytes(), bytes_before)
            self.assertFalse((root / "store.sqlite3-wal").exists())

    def test_immutable_main_only_snapshot_refuses_any_wal_sidecar(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary) / "state"
            root.mkdir()
            (root / "store.sqlite3").write_bytes(b"database")
            for value in (b"pending frames", b""):
                with self.subTest(wal=value):
                    wal = root / "store.sqlite3-wal"
                    wal.write_bytes(value)
                    with self.assertRaises(ValueError):
                        snapshot_store(
                            root,
                            Path(temporary) / f"snapshot-{len(value)}",
                            immutable_main_only=True,
                        )
                    self.assertEqual(wal.read_bytes(), value)
                    wal.unlink()


if __name__ == "__main__":
    unittest.main()
