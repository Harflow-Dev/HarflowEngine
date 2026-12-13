"""Mounted volume identity, inventory, and initialized host-root checks."""
import sqlite3
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from d16_runtime import mounted_layout
from d16_runtime.policy import CustodyError

import d16_owner


def setUpModule():
    d16_owner.use_current_owner()


class MountedLayoutTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        self.mount = self.root / "payload-volume"
        self.mount.mkdir()

    def test_mount_mapping_requires_one_exact_image_and_device_entry(self):
        backing = self.root / "healthy.dmg"
        entity = {"mount-point": str(self.mount), "dev-entry": "/dev/disk10s1"}
        info = {"images": [{"image-path": str(backing), "system-entities": [entity]}]}
        self.assertEqual(mounted_layout.validate_mapping(info, backing, self.mount), "/dev/disk10s1")
        for rows in ([], [info["images"][0], info["images"][0]]):
            with self.subTest(rows=len(rows)), self.assertRaisesRegex(CustodyError, "mapping missing or ambiguous"):
                mounted_layout.validate_mapping({"images": rows}, backing, self.mount)
        wrong = {"images": [{"image-path": str(backing), "system-entities": [
            {"mount-point": str(self.mount), "dev-entry": "/dev/disk10"}]}]}
        with self.assertRaisesRegex(CustodyError, "mount mapping missing or ambiguous"):
            mounted_layout.validate_mapping(wrong, backing, self.mount)

    def test_apfs_volume_identity_is_bound_to_device_mount_and_uuid(self):
        device = "/dev/disk10s1"
        volume = {"DeviceNode": device, "MountPoint": str(self.mount),
                  "FilesystemType": "apfs", "Mounted": True,
                  "VolumeUUID": "12345678-abcd-1234-abcd-123456789abc"}
        self.assertEqual(mounted_layout.validate_volume(volume, device, self.mount),
                         "12345678-ABCD-1234-ABCD-123456789ABC")
        absent_mounted = dict(volume)
        del absent_mounted["Mounted"]
        self.assertEqual(mounted_layout.validate_volume(absent_mounted, device, self.mount),
                         "12345678-ABCD-1234-ABCD-123456789ABC")
        for key, value in (("DeviceNode", "/dev/disk11s1"),
                           ("MountPoint", str(self.root)), ("FilesystemType", "hfs"),
                           ("Mounted", False), ("VolumeUUID", "unknown")):
            changed = dict(volume, **{key: value})
            with self.subTest(key=key), self.assertRaisesRegex(CustodyError, "APFS volume identity differs"):
                mounted_layout.validate_volume(changed, device, self.mount)

    def test_healthy_capacity_requires_headroom_and_at_most_one_gib_volume(self):
        enough = mock.Mock(f_bavail=600 * 1024 * 1024, f_frsize=1,
                           f_blocks=1024 ** 3, f_bsize=1)
        with mock.patch.object(mounted_layout.os, "statvfs", return_value=enough):
            self.assertEqual(mounted_layout.capacity(self.mount), {
                "available": 600 * 1024 * 1024, "total": 1024 ** 3})
        low = mock.Mock(f_bavail=512 * 1024 * 1024 - 1, f_frsize=1,
                        f_blocks=1024 ** 3, f_bsize=1)
        with mock.patch.object(mounted_layout.os, "statvfs", return_value=low), \
             self.assertRaisesRegex(CustodyError, "healthy mounted capacity"):
            mounted_layout.capacity(self.mount)
        oversized = mock.Mock(f_bavail=600 * 1024 * 1024, f_frsize=1,
                              f_blocks=1024 ** 3 + 1, f_bsize=1)
        with mock.patch.object(mounted_layout.os, "statvfs", return_value=oversized), \
             self.assertRaisesRegex(CustodyError, "healthy mounted capacity"):
            mounted_layout.capacity(self.mount)

    def test_inventory_allows_named_os_metadata_and_exact_engine_files(self):
        binding = {"generation": "a" * 32, "task": "task-1", "attempt": "b" * 32}
        (self.mount / ".fseventsd").mkdir()
        (self.mount / ".Spotlight-V100").mkdir()
        payload = self.mount / binding["generation"] / binding["task"] / binding["attempt"]
        payload.mkdir(parents=True)
        for name in mounted_layout.RAW_NAMES:
            (payload / name).write_bytes(b"")
        result = mounted_layout.inventory(self.mount, binding)
        self.assertEqual(result["os_metadata"], [".Spotlight-V100", ".fseventsd"])
        self.assertEqual(result["product_binding"], binding)
        (self.mount / "unexpected").mkdir()
        with self.assertRaisesRegex(CustodyError, "unexpected mounted root paths"):
            mounted_layout.inventory(self.mount, binding)

    def test_inventory_refuses_unlisted_os_metadata_and_crossed_subtree(self):
        (self.mount / ".private-os-file").mkdir()
        with self.assertRaisesRegex(CustodyError, "unexpected mounted root paths"):
            mounted_layout.inventory(self.mount)

        (self.mount / ".private-os-file").rmdir()
        self.mount.rmdir()
        self.mount.mkdir()
        binding = {"generation": "a" * 32, "task": "task-1", "attempt": "b" * 32}
        generation = self.mount / binding["generation"]
        generation.mkdir()
        task = generation / binding["task"]
        task.mkdir()
        attempt = task / binding["attempt"]
        attempt.mkdir()
        for name in mounted_layout.RAW_NAMES:
            (attempt / name).write_bytes(b"")
        original = Path.stat
        with mock.patch.object(mounted_layout.Path, "stat", autospec=True) as path_stat:

            def foreign_payload(path, *args, **kwargs):
                result = original(path, *args, **kwargs)
                if path == generation:
                    return mock.Mock(st_dev=result.st_dev + 1, **{
                        field: getattr(result, field) for field in
                        ("st_mode", "st_uid", "st_ino", "st_size")})
                return result

            path_stat.side_effect = foreign_payload
            with self.assertRaisesRegex(CustodyError, "crossed payload directory"):
                mounted_layout.inventory(self.mount, binding)

    def test_inventory_refuses_raw_file_on_another_device(self):
        binding = {"generation": "a" * 32, "task": "task-1", "attempt": "b" * 32}
        payload = self.mount / binding["generation"] / binding["task"] / binding["attempt"]
        payload.mkdir(parents=True)
        for name in mounted_layout.RAW_NAMES:
            (payload / name).write_bytes(b"")
        with mock.patch.object(mounted_layout, "file_identity",
                               return_value=(self.mount.stat().st_dev + 1, 99)):
            with self.assertRaisesRegex(CustodyError, "crossed raw file"):
                mounted_layout.inventory(self.mount, binding)

    def test_layout_checkpoint_rejects_host_device_payload_and_database_identity_drift(self):
        from d16_runtime.mounted_packet import identity, private_directory
        from d16_runtime.output_capture import file_identity

        state = self.root / "state"
        state.mkdir(mode=0o700)
        state.chmod(0o700)
        database = state / "store.sqlite3"
        database.write_bytes(b"fixture")
        payload = state / "private-payload"
        payload.mkdir(mode=0o700)
        layout = {"version": 1, "root": identity(state),
                  "database": list(file_identity(self.root, database)),
                  "payload": private_directory(payload)}
        with self.assertRaisesRegex(CustodyError, "mounted layout identity differs"):
            mounted_layout.layout_checkpoint(self.root, layout)

        separated = dict(layout, payload={"device": layout["root"]["device"] + 1,
                                          "inode": layout["payload"]["inode"]})
        with mock.patch.object(mounted_layout, "private_directory", return_value=separated["payload"]):
            bad_database = dict(separated, database=[separated["root"]["device"] + 1,
                                                     layout["database"][1]])
            with self.assertRaisesRegex(CustodyError, "mounted layout identity differs"):
                mounted_layout.layout_checkpoint(self.root, bad_database)

    def test_initialized_state_checks_marker_schema_metadata_and_empty_catalogs(self):
        state = self.root / "state"
        state.mkdir(mode=0o700)
        state.chmod(0o700)
        generation = "c" * 32
        (state / "store.identity").write_text(
            f"harflow-storage-2\n9\n{generation}\n", encoding="ascii")
        database = state / "store.sqlite3"
        connection = sqlite3.connect(database)
        try:
            connection.execute("PRAGMA user_version=9")
            connection.execute("PRAGMA application_id=1212560210")
            connection.execute("PRAGMA journal_mode=WAL")
            connection.executescript("""
                CREATE TABLE store_identity(singleton INTEGER, generation TEXT);
                CREATE TABLE ownership_meta(singleton INTEGER, version INTEGER, generation TEXT);
                CREATE TABLE task_facts(id TEXT);
                CREATE TABLE task_processes(id TEXT);
                CREATE TABLE task_prompts(id TEXT);
                CREATE TABLE artifact_manifests(id TEXT);
                CREATE TABLE artifact_items(id TEXT);
                CREATE TABLE capture_records(id TEXT);
                CREATE TABLE capture_events(id TEXT);
                CREATE TABLE task_headers(id TEXT);
                CREATE TABLE lifecycle_records(task TEXT);
                CREATE TABLE lifecycle_acceptance(task TEXT);
                CREATE TABLE lifecycle_intents(task TEXT);
                CREATE TABLE launch_attempts(name TEXT);
                CREATE TABLE ownership_records(operation TEXT);
            """)
            connection.execute("INSERT INTO store_identity VALUES(1, ?)", (generation,))
            connection.execute("INSERT INTO ownership_meta VALUES(1, 1, ?)", (generation,))
            connection.commit()
        finally:
            connection.close()
        (state / "store.sqlite3-wal").touch()
        for name in ("io.lock", "store.lock", "store.watermark"):
            (state / name).touch()
        result = mounted_layout.initialized_state(self.root)
        self.assertEqual(result["generation"], generation)
        self.assertEqual(result["database_identity"][0], self.root.stat().st_dev)
        self.assertEqual(result["wal_identity"][0], self.root.stat().st_dev)

        (state / "store.sqlite3-wal").unlink()
        with self.assertRaisesRegex(CustodyError, "unexpected initialized state artifacts"):
            mounted_layout.initialized_state(self.root)

        (state / "store.sqlite3-wal").touch()
        (state / "store.sqlite3-shm").unlink(missing_ok=True)
        (state / "stranger").write_text("foreign", encoding="ascii")
        with self.assertRaisesRegex(CustodyError, "unexpected initialized state artifacts"):
            mounted_layout.initialized_state(self.root)


if __name__ == "__main__":
    unittest.main()
