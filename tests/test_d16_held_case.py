"""Scratch-only tests for the inert held-case initializer."""

import hashlib
import json
import os
from pathlib import Path
import stat
import tempfile
import unittest
from types import SimpleNamespace
from unittest.mock import patch

from d16_runtime import case as case_reader
from d16_runtime import held_case
from d16_runtime.policy import CustodyError
from d16_runtime.held_writer_verified_loader import VerifiedClosure


SUBJECT = "a" * 40
FAKE_BYTES = b"#!/usr/bin/python3 -IS\n# inert test fixture; never execute\n"
EXTRA_BYTES = b"# imported fixture\n"


class CaseFixture:
    def __init__(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="d16-held-case-", dir="/private/tmp")
        self.parent = Path(self.temporary.name)
        os.chmod(self.parent, 0o700)
        self.base = self.parent / "case"
        self.base.mkdir(mode=0o700)
        os.chmod(self.base, 0o700)
        self.ctl = self.parent / "harflow-ctl"
        self.observer = self.parent / "observer"
        self.ctl.write_bytes(b"mock ctl executable bytes\n")
        self.observer.write_bytes(b"mock observer executable bytes\n")
        self.ctl.chmod(0o700)
        self.observer.chmod(0o700)
        self.source_bytes = {"fake_agent.py": FAKE_BYTES, "support.py": EXTRA_BYTES}
        self.source_hashes = {name: hashlib.sha256(data).hexdigest()
                              for name, data in self.source_bytes.items()}
        info = self.parent.stat()
        self.parent_device = info.st_dev
        self.parent_inode = info.st_ino

    def cleanup(self):
        self.temporary.cleanup()

    def initialize(self, **overrides):
        arguments = dict(parent_device=self.parent_device, parent_inode=self.parent_inode,
                         uid=os.getuid(), ctl=self.ctl,
                         ctl_sha256=hashlib.sha256(self.ctl.read_bytes()).hexdigest(),
                         observer=self.observer,
                         observer_sha256=hashlib.sha256(self.observer.read_bytes()).hexdigest(),
                         subject_commit=SUBJECT, source_bytes=self.source_bytes,
                         source_hashes=self.source_hashes)
        arguments.update(overrides)
        return held_case.prepare_held_case(self.base, **arguments)


class HeldCaseTests(unittest.TestCase):
    def setUp(self):
        self.fixture = CaseFixture()
        self.addCleanup(self.fixture.cleanup)

    def test_initializes_exact_files_manifest_and_modes(self):
        base, spec_path = self.fixture.initialize()
        self.assertEqual(base, self.fixture.base)
        self.assertEqual(spec_path, base / "spec.json")
        loaded = case_reader.load_spec(spec_path)
        healthy = held_case.load_healthy_spec(spec_path)
        self.assertEqual(healthy, loaded)
        encoded = json.loads(spec_path.read_text())
        self.assertEqual(set(encoded), {
            "mode", "nonce", "ctl", "ctl_sha256", "observer", "observer_sha256",
            "subject_source_commit", "fake_sha256", "custody_source_sha256",
        })
        self.assertEqual(encoded["mode"], "output-control")
        self.assertEqual(encoded["subject_source_commit"], SUBJECT)
        self.assertEqual(encoded["custody_source_sha256"], self.fixture.source_hashes)
        self.assertEqual(encoded["fake_sha256"], self.fixture.source_hashes["fake_agent.py"])
        self.assertEqual(set(loaded["custody_source_sha256"]), set(self.fixture.source_bytes))
        nonce = (base / ".d16-case").read_text()
        self.assertEqual(encoded["nonce"], nonce)
        self.assertRegex(nonce, r"\A[0-9a-f]{32}\Z")
        self.assertEqual((base / "bin" / "claude").read_bytes(), FAKE_BYTES)
        self.assertEqual((base / "bin" / "claude").read_bytes(), self.fixture.source_bytes["fake_agent.py"])
        self.assertEqual({path.name for path in base.iterdir()},
                         {"bin", "home", "tmp", "repo", ".d16-case", "spec.json"})
        for name in ("bin", "home", "tmp", "repo"):
            self.assertEqual(stat.S_IMODE((base / name).lstat().st_mode), 0o700)
        self.assertEqual(stat.S_IMODE((base / "bin" / "claude").lstat().st_mode), 0o700)
        self.assertEqual(stat.S_IMODE((base / ".d16-case").lstat().st_mode), 0o600)
        self.assertEqual(stat.S_IMODE(spec_path.lstat().st_mode), 0o600)
        self.assertNotIn("mounted_layout", loaded)

    def test_wrong_parent_uid_from_descriptor_is_refused(self):
        real_fstat = os.fstat

        def wrong_uid(descriptor):
            info = real_fstat(descriptor)
            return SimpleNamespace(st_dev=info.st_dev, st_ino=info.st_ino,
                                   st_uid=info.st_uid + 1, st_mode=info.st_mode)

        with patch.object(held_case.os, "fstat", side_effect=wrong_uid):
            with self.assertRaises(CustodyError):
                self.fixture.initialize()
        self.assertEqual(list(self.fixture.base.iterdir()), [])

    def test_wrong_parent_path_device_inode_and_mode_are_refused(self):
        with self.subTest("device"):
            with self.assertRaises(CustodyError):
                self.fixture.initialize(parent_device=self.fixture.parent_device + 1)
        with self.subTest("inode"):
            with self.assertRaises(CustodyError):
                self.fixture.initialize(parent_inode=self.fixture.parent_inode + 1)
        with self.subTest("mode"):
            os.chmod(self.fixture.parent, 0o710)
            try:
                with self.assertRaises(CustodyError):
                    self.fixture.initialize()
            finally:
                os.chmod(self.fixture.parent, 0o700)
        alias = self.fixture.parent / "alias"
        alias.symlink_to(self.fixture.parent, target_is_directory=True)
        alias_base = alias / self.fixture.base.name
        with self.assertRaises(CustodyError):
            held_case.prepare_held_case(
                alias_base, parent_device=self.fixture.parent_device,
                parent_inode=self.fixture.parent_inode, uid=os.getuid(),
                ctl=self.fixture.ctl,
                ctl_sha256=hashlib.sha256(self.fixture.ctl.read_bytes()).hexdigest(),
                observer=self.fixture.observer,
                observer_sha256=hashlib.sha256(self.fixture.observer.read_bytes()).hexdigest(),
                subject_commit=SUBJECT, source_bytes=self.fixture.source_bytes,
                source_hashes=self.fixture.source_hashes)
        self.assertEqual(list(self.fixture.base.iterdir()), [])

    def test_nonempty_case_and_reserved_output_name_are_refused_without_changes(self):
        sentinel = self.fixture.base / "spec.json"
        sentinel.write_bytes(b"preserve")
        with self.assertRaises(CustodyError):
            self.fixture.initialize()
        self.assertEqual(sentinel.read_bytes(), b"preserve")
        sentinel.unlink()

        bad_sources = dict(self.fixture.source_bytes, **{"spec.json": b"reserved"})
        bad_hashes = dict(self.fixture.source_hashes,
                          **{"spec.json": hashlib.sha256(b"reserved").hexdigest()})
        with self.assertRaises(CustodyError):
            self.fixture.initialize(source_bytes=bad_sources, source_hashes=bad_hashes)
        self.assertEqual(list(self.fixture.base.iterdir()), [])

    def test_missing_or_extra_manifest_keys_and_fake_source_are_refused(self):
        mismatch_hashes = dict(self.fixture.source_hashes)
        mismatch_hashes.pop("support.py")
        with self.assertRaises(CustodyError):
            self.fixture.initialize(source_hashes=mismatch_hashes)
        mismatch_sources = dict(self.fixture.source_bytes)
        mismatch_sources["extra.py"] = EXTRA_BYTES
        with self.assertRaises(CustodyError):
            self.fixture.initialize(source_bytes=mismatch_sources)
        absent_fake = {"support.py": EXTRA_BYTES}
        with self.assertRaises(CustodyError):
            self.fixture.initialize(source_bytes=absent_fake,
                                     source_hashes={"support.py": self.fixture.source_hashes["support.py"]})
        self.assertEqual(list(self.fixture.base.iterdir()), [])

    def test_mismatched_fake_bytes_uppercase_digest_and_invalid_source_name_refuse(self):
        altered = dict(self.fixture.source_bytes)
        altered["fake_agent.py"] = FAKE_BYTES + b"changed"
        with self.assertRaises(CustodyError):
            self.fixture.initialize(source_bytes=altered)
        uppercase = dict(self.fixture.source_hashes,
                         **{"support.py": self.fixture.source_hashes["support.py"].upper()})
        with self.assertRaises(CustodyError):
            self.fixture.initialize(source_hashes=uppercase)
        malformed = dict(self.fixture.source_hashes, **{"support.py": "g" * 64})
        with self.assertRaises(CustodyError):
            self.fixture.initialize(source_hashes=malformed)
        invalid_name = dict(self.fixture.source_bytes)
        invalid_name["FakeAgent.py"] = FAKE_BYTES
        invalid_hashes = dict(self.fixture.source_hashes,
                              **{"FakeAgent.py": hashlib.sha256(FAKE_BYTES).hexdigest()})
        with self.assertRaises(CustodyError):
            self.fixture.initialize(source_bytes=invalid_name, source_hashes=invalid_hashes)
        self.assertEqual(list(self.fixture.base.iterdir()), [])

    def test_partial_fake_write_is_preserved_and_loader_refuses_missing_spec(self):
        real_write = os.write
        writes = 0

        def fail_after_one_byte(descriptor, data):
            nonlocal writes
            writes += 1
            if writes == 1:
                return real_write(descriptor, memoryview(data)[:1])
            raise OSError("injected write failure")

        with patch.object(held_case.os, "write", side_effect=fail_after_one_byte):
            with self.assertRaisesRegex(OSError, "injected write failure"):
                self.fixture.initialize()
        partial_fake = self.fixture.base / "bin" / "claude"
        self.assertEqual(partial_fake.read_bytes(), FAKE_BYTES[:1])
        self.assertEqual(stat.S_IMODE(partial_fake.lstat().st_mode), 0o700)
        self.assertFalse((self.fixture.base / "spec.json").exists())
        with self.assertRaises((OSError, ValueError)):
            case_reader.load_spec(self.fixture.base / "spec.json")

    def test_fake_growth_and_truncation_between_spec_checks_are_detected(self):
        original_load = held_case.load_healthy_spec
        for change in ("growth", "truncation"):
            with self.subTest(change=change):
                fixture = CaseFixture()
                self.addCleanup(fixture.cleanup)

                def load_then_change(path):
                    loaded = original_load(path)
                    fake_path = Path(path).parent / "bin" / "claude"
                    if change == "growth":
                        with fake_path.open("ab") as output:
                            output.write(b"extra")
                    else:
                        fake_path.write_bytes(FAKE_BYTES[:-1])
                    return loaded

                with patch.object(held_case, "load_healthy_spec", side_effect=load_then_change):
                    with self.assertRaises(CustodyError):
                        fixture.initialize()
                fake_path = fixture.base / "bin" / "claude"
                self.assertNotEqual(fake_path.read_bytes(), FAKE_BYTES)
                self.assertTrue((fixture.base / "spec.json").exists())

    def test_authentic_case_initializer_closure_selects_only_the_pinned_functions(self):
        package = Path(held_case.__file__).parent
        names = ("__init__.py", "held_case.py", "held_case_spec.py", "policy.py")
        sources = {name: (package / name).read_bytes() for name in names}
        allowed = ["dataclasses", "hashlib", "json", "os", "pathlib", "re",
                   "secrets", "stat", "uuid"]
        manifest = dict(version=1, package="d16_runtime",
            entries={"outer": "held_case:prepare_held_case",
                     "guardian": "held_case_spec:load_healthy_spec"},
            sources={name: hashlib.sha256(data).hexdigest()
                     for name, data in sorted(sources.items())},
            allowed_stdlib=allowed)
        raw = json.dumps(manifest, sort_keys=True, separators=(",", ":"),
                         ensure_ascii=True).encode("ascii")
        closure = VerifiedClosure(raw, hashlib.sha256(raw).hexdigest(), sources,
            registry={}, finders=[], thread_ids=lambda: (100,),
            python_version=(3, 13), synthetic=True)

        self.assertEqual(set(closure.sources), set(names))
        self.assertEqual(closure.entries, manifest["entries"])
        self.assertEqual(closure.pins["held_case_spec.py"],
                         "836e2a1cea7e73a87222bbd310b6abb24b1c0186e7162259f789ae3130db142f")
        self.assertEqual(closure.pins["held_case.py"],
                         hashlib.sha256(sources["held_case.py"]).hexdigest())


if __name__ == "__main__":
    unittest.main()
