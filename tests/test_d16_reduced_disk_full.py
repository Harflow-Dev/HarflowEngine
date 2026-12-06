"""Focused tests for reduced D16's independent watermark reader."""

import unittest
import sqlite3
import tempfile
from pathlib import Path

from ctl_support import identity_text, storage_constants, watermark_bytes
from d16_runtime.reduced_store_checks import assert_unchanged, decode_watermark, snapshot_store

GENERATION = "a" * 32


def damage_slot(raw, offset):
    changed = bytearray(raw)
    changed[offset + 40] ^= 0xFF
    return bytes(changed)


class WatermarkDecodeTests(unittest.TestCase):
    def test_returns_highest_valid_sequence(self):
        self.assertEqual(decode_watermark(watermark_bytes(GENERATION, 7, 9), GENERATION), 9)

    def test_uses_remaining_valid_slot_when_other_slot_is_torn(self):
        raw = damage_slot(watermark_bytes(GENERATION, 7, 9), 4096)
        self.assertEqual(decode_watermark(raw, GENERATION), 7)

    def test_rejects_wrong_length_and_no_valid_slots(self):
        cases = (
            b"short",
            bytes(8192),
            damage_slot(damage_slot(watermark_bytes(GENERATION, 7, 9), 0), 4096),
        )
        for raw in cases:
            with self.subTest(length=len(raw)):
                with self.assertRaises(ValueError):
                    decode_watermark(raw, GENERATION)

    def test_rejects_foreign_generation_even_when_other_slot_matches(self):
        raw = (watermark_bytes("b" * 32, 9, None)[:4096]
               + watermark_bytes(GENERATION, 7, None)[4096:])
        with self.assertRaises(ValueError):
            decode_watermark(raw, GENERATION)


class SettledStoreSnapshotTests(unittest.TestCase):
    def test_snapshot_includes_committed_wal_rows_for_integrity_check(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary) / "root"
            root.mkdir()
            destination = Path(temporary) / "snapshot"
            connection = sqlite3.connect(root / "store.sqlite3")
            try:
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
                connection.execute("INSERT INTO commit_sequence VALUES (1, 3)")
                connection.execute("INSERT INTO task_headers VALUES ('confirmed-task')")
                connection.commit()
                self.assertTrue((root / "store.sqlite3-wal").exists())
                (root / "store.watermark").write_bytes(watermark_bytes(GENERATION, 3, 2))
                (root / "store.identity").write_text(
                    identity_text(storage_constants(), GENERATION), encoding="ascii"
                )

                snapshot = snapshot_store(root, destination)
                self.assertEqual(snapshot["integrity"], "ok")
                self.assertEqual(snapshot["watermark"], 3)
                self.assertEqual(snapshot["sequence"], 3)
                self.assertIn("('confirmed-task',)", snapshot["rows"]["task_headers"])
                self.assertTrue((destination / "store.sqlite3-wal").is_file())
                self.assertIsNone(assert_unchanged(snapshot, dict(snapshot)))
                changed = dict(snapshot, sequence=4)
                with self.assertRaisesRegex(ValueError, "changed settled store"):
                    assert_unchanged(snapshot, changed)
            finally:
                connection.close()


if __name__ == "__main__":
    unittest.main()
