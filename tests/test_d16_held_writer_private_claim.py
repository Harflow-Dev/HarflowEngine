"""Mock-only tests for the private claim and initialized-case boundary."""

import hashlib
import json
import os
import stat
import unittest
from dataclasses import replace
from types import SimpleNamespace

from d16_runtime.held_writer_owner_handoff import Context, Classification
from d16_runtime.held_writer_private_claim import Binding, PrivateClaim
from d16_runtime.policy import CustodyError
from tests.test_d16_held_writer_owner_handoff import Harness


class Node:
    def __init__(self, ino, mode, uid=503, data=b""):
        self.ino, self.mode, self.uid, self.data = ino, mode, uid, data
        self.children = {}
        self.links = 1
        self.mtime_ns, self.ctime_ns, self.atime_ns = 11, 12, 13


class FakeFS:
    def __init__(self):
        self.parent = Node(10, stat.S_IFDIR | 0o700)
        self.fds = {3: self.parent}
        self.offsets = {3: 0}
        self.next_fd, self.next_ino = 20, 100
        self.events, self.open_calls, self.sync_calls = [], [], []
        self.fail = {}
        self.write_count = None
        self.read_over = False
        self.path_stat_count = 0

    def _fd(self, fd):
        return self.fds[fd]

    def _stat(self, node):
        return SimpleNamespace(st_dev=1, st_ino=node.ino, st_uid=node.uid,
            st_mode=node.mode, st_nlink=node.links, st_size=len(node.data),
            st_mtime_ns=node.mtime_ns, st_ctime_ns=node.ctime_ns,
            st_atime_ns=node.atime_ns)

    def fstat(self, fd):
        self.events.append(("fstat", fd))
        if "fstat" in self.fail: raise self.fail["fstat"]
        return self._stat(self._fd(fd))

    def path_stat(self, path):
        self.events.append(("path_stat", path))
        self.path_stat_count += 1
        if self.path_stat_count == self.fail.get("replace_parent_at"):
            return SimpleNamespace(st_dev=1, st_ino=999, st_uid=503,
                st_mode=stat.S_IFDIR | 0o700)
        return self._stat(self.parent)

    def stat(self, name, *, dir_fd, follow_symlinks):
        self.events.append(("stat", name, dir_fd, follow_symlinks))
        if ("stat", name) in self.fail: raise self.fail[("stat", name)]
        node = self._fd(dir_fd).children.get(name)
        if node is None: raise FileNotFoundError(name)
        return self._stat(node)

    def open(self, name, flags, mode=0o777, *, dir_fd=None):
        self.events.append(("open", name, flags, mode, dir_fd))
        self.open_calls.append((name, flags, mode, dir_fd))
        if "open" in self.fail and name == self.fail.get("open_name", name):
            raise self.fail["open"]
        if name == "/private/run": return 3
        parent = self._fd(dir_fd)
        node = parent.children.get(name)
        if flags & os.O_CREAT:
            if node is not None: raise FileExistsError(name)
            node = Node(self.next_ino, stat.S_IFREG | mode)
            self.next_ino += 1
            parent.children[name] = node
            if name == "claim-one":
                for field, value in self.fail.get("claim_shape", {}).items():
                    setattr(node, field, value)
        if node is None: raise FileNotFoundError(name)
        fd = self.next_fd
        self.next_fd += 1
        self.fds[fd] = node
        self.offsets[fd] = 0
        return fd

    def write(self, fd, data):
        self.events.append(("write", fd, data))
        if "write" in self.fail: raise self.fail["write"]
        node = self._fd(fd)
        offset = self.offsets[fd]
        node.data = node.data[:offset] + data + node.data[offset + len(data):]
        self.offsets[fd] = offset + len(data)
        return len(data) if self.write_count is None else self.write_count

    def read(self, fd, count):
        self.events.append(("read", fd, count))
        if "read" in self.fail: raise self.fail["read"]
        data = self._fd(fd).data
        offset = self.offsets[fd]
        size = count + 1 if self.read_over else count
        value = data[offset:offset + size]
        self.offsets[fd] = offset + len(value)
        self._fd(fd).atime_ns += 1
        return value

    def lseek(self, fd, offset, whence):
        self.events.append(("lseek", fd, offset, whence))
        self.offsets[fd] = offset
        return 0

    def sync(self, fd):
        self.events.append(("sync", fd))
        self.sync_calls.append(fd)
        if "sync" in self.fail: raise self.fail["sync"]
        if len(self.sync_calls) == self.fail.get("sync_false_at"):
            return False
        return True

    def mkdir(self, name, mode, *, dir_fd):
        self.events.append(("mkdir", name, mode, dir_fd))
        if "mkdir" in self.fail: raise self.fail["mkdir"]
        node = Node(self.next_ino, stat.S_IFDIR | mode)
        self.next_ino += 1
        self._fd(dir_fd).children[name] = node

    def listdir(self, fd):
        self.events.append(("listdir", fd))
        return sorted(self._fd(fd).children)

    def put(self, directory, name, mode, data=b""):
        node = Node(self.next_ino, mode, data=data)
        self.next_ino += 1
        directory.children[name] = node
        return node


def binding():
    sources = tuple((name, data, hashlib.sha256(data).hexdigest()) for name, data in (
        ("fake_agent.py", b"fake agent"), ("held_case.py", b"held case"),
        ("case.py", b"case dependency")))
    return Binding("/private/run", (1, 10, 503, stat.S_IFDIR | 0o700),
        "claim-one", "case-one", "recorder-one", "a" * 64, "b" * 32,
        "session", "boot-id", "/private/claude", "c" * 64,
        "/private/observer", "d" * 64, "e" * 40, sources, object())


class Fixture:
    def __init__(self, *, uid=503, euid=503, mask=0o077, initializer=None,
                 verify=True):
        self.context, self.binding, self.fs = Context(object()), binding(), FakeFS()
        self.context = Context(self.binding)
        self.uid, self.euid, self.mask = uid, euid, mask
        self.init_calls, self.verify_calls = [], []
        self.initializer = initializer or self.initialize_tree
        self.adapter = PrivateClaim(self.context, self.binding, filesystem=self.fs,
            getuid=lambda: self.uid, geteuid=lambda: self.euid,
            creation_mask=lambda: self.mask,
            verify_initializer=self.verify_initializer, initializer=self.initializer)
        self.verify = verify

    def verify_initializer(self, fn, source, sources):
        self.verify_calls.append((fn, source, sources))
        return self.verify

    def initialize_tree(self, path, **kwargs):
        self.init_calls.append((path, kwargs))
        root = self.fs.parent.children[self.binding.case_name]
        self.fs.put(root, ".d16-case", stat.S_IFREG | 0o600, b"f" * 32)
        spec = dict(mode="output-control", nonce="f" * 32, ctl=self.binding.ctl,
            ctl_sha256=self.binding.ctl_sha256, observer=self.binding.observer,
            observer_sha256=self.binding.observer_sha256,
            subject_source_commit=self.binding.subject_commit,
            fake_sha256=hashlib.sha256(b"fake agent").hexdigest(),
            custody_source_sha256={n: d for n, _b, d in self.binding.sources})
        self.fs.put(root, "spec.json", stat.S_IFREG | 0o600,
            (json.dumps(spec, sort_keys=True) + "\n").encode())
        for dirname in ("bin", "home", "tmp", "repo"):
            directory = self.fs.put(root, dirname, stat.S_IFDIR | 0o700)
            if dirname == "bin":
                self.fs.put(directory, "claude", stat.S_IFREG | 0o700, b"fake agent")


class PrivateClaimTests(unittest.TestCase):
    def test_claim_order_receipt_and_exclusive_descriptor_contract(self):
        f = Fixture()
        result = f.adapter.claim(f.context)
        self.assertEqual(result.classification, Classification.ACCEPTED)
        self.assertEqual(f.adapter.claim_state, "verified-consumed")
        self.assertEqual(f.fs.open_calls[0], ("/private/run",
            os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW | os.O_CLOEXEC, 0o777, None))
        name, flags, mode, parent_fd = f.fs.open_calls[1]
        self.assertEqual((name, mode, parent_fd), ("claim-one", 0o600, 3))
        self.assertEqual(flags, os.O_RDWR | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW | os.O_CLOEXEC)
        self.assertLess(next(i for i, e in enumerate(f.fs.events) if e[0] == "stat"),
                        next(i for i, e in enumerate(f.fs.events) if e[0] == "open" and e[1] == "claim-one"))
        receipt = json.loads(result.receipt)
        self.assertEqual(receipt, {"packet_sha256": "a"*64, "lane_nonce": "b"*32,
            "session": "session", "boot": "boot-id", "claim": "claim-one",
            "case": "case-one", "recorder": "recorder-one"})
        self.assertEqual(f.fs.sync_calls, [result.original, 3])
        self.assertEqual(f.fs._fd(result.original).data, result.receipt)

    def test_identity_mask_absence_and_binding_reject_before_claim_consumption(self):
        for label, changes in (("uid", {"uid": 502}), ("euid", {"euid": 502}),
                               ("mask", {"mask": 0o700}), ("mask_missing", {"mask": None})):
            with self.subTest(label=label):
                f = Fixture(**changes)
                with self.assertRaises(CustodyError): f.adapter.claim(f.context)
                self.assertFalse(f.adapter.initiated)
                self.assertEqual([x for x in f.fs.open_calls if x[0] == "claim-one"], [])
        for name in ("case-one", "recorder-one"):
            with self.subTest(existing=name):
                f = Fixture()
                f.fs.put(f.fs.parent, name, stat.S_IFDIR | 0o700)
                with self.assertRaises(CustodyError): f.adapter.claim(f.context)
                self.assertFalse(f.adapter.initiated)
                self.assertTrue(f.adapter.called)
                self.assertNotIn("claim-one", f.fs.parent.children)
                before = len(f.fs.open_calls)
                with self.assertRaises(CustodyError): f.adapter.claim(f.context)
                self.assertEqual(len(f.fs.open_calls), before)

        for field, bad in (("claim_name", "../claim"), ("case_name", "claim-one"),
                           ("parent_path", "/private/../run"), ("lane_nonce", "B"*32),
                           ("ctl", "relative/ctl"), ("observer", "//private/observer")):
            with self.subTest(binding=field):
                b = replace(binding(), **{field: bad})
                with self.assertRaises(CustodyError):
                    PrivateClaim(Context(b), b, filesystem=FakeFS(), getuid=lambda:503,
                        geteuid=lambda:503, creation_mask=lambda:0o077,
                        verify_initializer=lambda *_:True, initializer=lambda *_a, **_k:None)

    def test_partial_or_ambiguous_claim_is_consumed_and_cannot_retry(self):
        for mode in ("short", "sync-false", "parent-sync-false", "sync-error", "write-error",
                     "create-error", "eexist",
                     "wrong-owner", "wrong-mode", "wrong-kind", "extra-link", "parent-swap"):
            with self.subTest(mode=mode):
                f = Fixture()
                if mode == "short": f.fs.write_count = 1
                if mode == "sync-false": f.fs.fail["sync_false_at"] = 1
                if mode == "parent-sync-false": f.fs.fail["sync_false_at"] = 2
                if mode == "sync-error": f.fs.fail["sync"] = OSError("sync uncertain")
                if mode == "write-error": f.fs.fail["write"] = OSError("write uncertain")
                if mode == "create-error":
                    f.fs.fail.update(open=InterruptedError("create uncertain"), open_name="claim-one")
                if mode == "eexist":
                    f.fs.fail.update(open=FileExistsError("appeared after absence"), open_name="claim-one")
                if mode == "wrong-owner": f.fs.fail["claim_shape"] = {"uid": 502}
                if mode == "wrong-mode": f.fs.fail["claim_shape"] = {"mode": stat.S_IFREG | 0o640}
                if mode == "wrong-kind": f.fs.fail["claim_shape"] = {"mode": stat.S_IFDIR | 0o600}
                if mode == "extra-link": f.fs.fail["claim_shape"] = {"links": 2}
                if mode == "parent-swap": f.fs.fail["replace_parent_at"] = 3
                with self.assertRaises((CustodyError, OSError, InterruptedError)):
                    f.adapter.claim(f.context)
                self.assertTrue(f.adapter.called)
                self.assertTrue(f.adapter.initiated)
                if mode == "eexist":
                    self.assertFalse(f.adapter.consumed)
                    self.assertEqual(f.adapter.claim_state, "unknown-consumption")
                self.assertEqual(len([c for c in f.fs.open_calls if c[0] == "claim-one"]), 1)
                with self.assertRaises(CustodyError): f.adapter.claim(f.context)
                self.assertEqual(len([c for c in f.fs.open_calls if c[0] == "claim-one"]), 1)

    def test_initializer_is_one_shot_retains_partial_case_and_requires_verified_claim(self):
        f = Fixture(verify=False)
        claim = f.adapter.claim(f.context)
        with self.assertRaises(CustodyError): f.adapter.initialize(f.context, claim)
        self.assertTrue(f.adapter.initializer_used)
        self.assertEqual(len(f.fs.parent.children["case-one"].children), 0)
        self.assertIn("recorder-one", f.fs.parent.children)
        with self.assertRaises(CustodyError): f.adapter.initialize(f.context, claim)
        self.assertEqual(f.init_calls, [])

        for failure in (KeyboardInterrupt(), OSError("initializer I/O failure"),
                        RuntimeError("initializer refusal")):
            with self.subTest(failure=type(failure).__name__):
                f = Fixture(initializer=lambda *_a, _failure=failure, **_k:
                    (_ for _ in ()).throw(_failure))
                claim = f.adapter.claim(f.context)
                with self.assertRaises(type(failure)): f.adapter.initialize(f.context, claim)
                self.assertTrue(f.adapter.initializer_used)
                self.assertIn("case-one", f.fs.parent.children)
                self.assertIn("recorder-one", f.fs.parent.children)
                self.assertEqual(f.init_calls, [])

    def test_successful_initialization_binds_exact_spec_layout_and_distinct_nonce(self):
        f = Fixture()
        claim = f.adapter.claim(f.context)
        result = f.adapter.initialize(f.context, claim)
        prepared = result.binding
        self.assertEqual(result.classification, Classification.ACCEPTED)
        self.assertEqual(prepared.nonce, "f" * 32)
        self.assertNotEqual(prepared.nonce, f.binding.lane_nonce)
        self.assertEqual(prepared.case_path, "/private/run/case-one")
        self.assertEqual(prepared.recorder_path, "/private/run/recorder-one")
        self.assertNotEqual(prepared.case_identity, prepared.recorder_identity)
        spec = json.loads(prepared.spec_bytes)
        self.assertEqual(spec["nonce"], prepared.nonce)
        self.assertEqual(spec["custody_source_sha256"],
                         {n: d for n, _data, d in f.binding.sources})
        self.assertEqual(len(f.verify_calls), 1)
        self.assertEqual(f.init_calls[0][1]["uid"], 503)

    def test_initialized_readback_tolerates_atime_only_and_retains_named_observations(self):
        f = Fixture()
        claim = f.adapter.claim(f.context)
        before_atime = f.fs.parent.children["claim-one"].atime_ns
        result = f.adapter.initialize(f.context, claim)
        self.assertEqual(result.classification, Classification.ACCEPTED)
        self.assertGreater(f.fs.parent.children["claim-one"].atime_ns, before_atime)
        self.assertTrue(f.adapter.observed_named)
        self.assertTrue(all(row["expected"] == row["observed"]
                            for row in f.adapter.observed_named))

    def test_marker_kind_refuses_before_nonce_read(self):
        f = Fixture()
        def marker_directory(path, **kwargs):
            root = f.fs.parent.children["case-one"]
            for name, mode in ((".d16-case", stat.S_IFDIR | 0o700),
                               ("spec.json", stat.S_IFREG | 0o600)):
                f.fs.put(root, name, mode, b"" if name == ".d16-case" else b"{}\n")
            for dirname in ("bin", "home", "tmp", "repo"):
                directory = f.fs.put(root, dirname, stat.S_IFDIR | 0o700)
                if dirname == "bin": f.fs.put(directory, "claude", stat.S_IFREG | 0o700, b"fake agent")
        f.initializer = marker_directory
        f.adapter.initializer = marker_directory
        claim = f.adapter.claim(f.context)
        with self.assertRaises(CustodyError): f.adapter.initialize(f.context, claim)
        marker = f.fs.parent.children["case-one"].children[".d16-case"]
        marker_fd = next(fd for fd, node in f.fs.fds.items() if node is marker)
        self.assertFalse(any(event[0] == "read" and event[1] == marker_fd
                             for event in f.fs.events))

    def test_initializer_nonce_or_case_replacement_fails_after_consumption(self):
        f = Fixture()
        def bad_nonce(path, **kwargs):
            f.initialize_tree(path, **kwargs)
            node = f.fs.parent.children["case-one"].children[".d16-case"]
            node.data = f.binding.lane_nonce.encode()
        f.initializer = bad_nonce
        f.adapter.initializer = bad_nonce
        claim = f.adapter.claim(f.context)
        with self.assertRaises(CustodyError): f.adapter.initialize(f.context, claim)
        self.assertEqual(f.adapter.claim_state, "verified-consumed")
        self.assertTrue(f.adapter.initializer_used)

        f = Fixture()
        def replace_case(path, **kwargs):
            f.initialize_tree(path, **kwargs)
            f.fs.parent.children["case-one"] = Node(999, stat.S_IFDIR | 0o700)
        f.initializer = replace_case; f.adapter.initializer = replace_case
        claim = f.adapter.claim(f.context)
        with self.assertRaises(CustodyError): f.adapter.initialize(f.context, claim)
        self.assertTrue(f.adapter.consumed)
        self.assertTrue(any(row["name"] == "case-one" and row["expected"] != row["observed"]
                            for row in f.adapter.observed_named))

        f = Fixture()
        def replace_recorder(path, **kwargs):
            f.initialize_tree(path, **kwargs)
            f.fs.parent.children["recorder-one"] = Node(1001, stat.S_IFDIR | 0o700)
        f.initializer = replace_recorder
        f.adapter.initializer = replace_recorder
        claim = f.adapter.claim(f.context)
        with self.assertRaises(CustodyError): f.adapter.initialize(f.context, claim)
        self.assertTrue(any(row["name"] == "recorder-one" and row["expected"] != row["observed"]
                            for row in f.adapter.observed_named))

    def test_changed_claim_between_stages_refuses_without_initializer_call(self):
        f = Fixture()
        claim = f.adapter.claim(f.context)
        f.fs.parent.children["claim-one"].data = b"replaced"
        with self.assertRaises(CustodyError): f.adapter.initialize(f.context, claim)
        self.assertTrue(f.adapter.initializer_used)
        self.assertEqual(f.init_calls, [])
        self.assertEqual(f.adapter.claim_state, "verified-consumed")

    def test_initializer_refuses_drifted_spec_bin_or_recorder_and_preserves_consumption(self):
        mutations = (
            ("spec", lambda f: setattr(f.fs.parent.children["case-one"].children["spec.json"],
                                        "data", b"{}\n")),
            ("bin", lambda f: setattr(f.fs.parent.children["case-one"].children["bin"].children["claude"],
                                       "data", b"different executable")),
            ("recorder", lambda f: setattr(f.fs.parent.children["recorder-one"], "mode",
                                            stat.S_IFDIR | 0o750)),
        )
        for label, mutate in mutations:
            with self.subTest(layout=label):
                f = Fixture()
                def corrupt(path, **kwargs):
                    f.initialize_tree(path, **kwargs)
                    mutate(f)
                f.initializer = corrupt
                f.adapter.initializer = corrupt
                claim = f.adapter.claim(f.context)
                with self.assertRaises(CustodyError): f.adapter.initialize(f.context, claim)
                self.assertEqual(f.adapter.claim_state, "verified-consumed")
                self.assertTrue(f.adapter.initializer_used)
                self.assertIn("claim-one", f.fs.parent.children)

    def test_initializer_requires_exact_original_context_and_claim_receipt(self):
        f = Fixture()
        with self.assertRaises(CustodyError): f.adapter.claim(Context(f.binding))
        self.assertFalse(f.adapter.initiated)
        claim = f.adapter.claim(f.context)
        with self.assertRaises(CustodyError): f.adapter.initialize(f.context, replace(claim))
        self.assertFalse(f.adapter.initializer_used)
        self.assertEqual(f.init_calls, [])

    def test_handoff_cache_precedes_real_claim_adapter_and_failures_never_prove_code_82(self):
        for failure in ("partial_claim", "initializer"):
            with self.subTest(failure=failure):
                h = Harness()
                b = binding()
                h.context = Context(b)
                from d16_runtime.held_writer_owner_handoff import (
                    AuthResult, CacheResult, Envelope, OwnedStatus, Handoff,
                )
                h.envelope = Envelope(h.context, b"authenticated synthetic envelope")
                h.auth = AuthResult(h.context, Classification.ACCEPTED,
                    OwnedStatus(object(), 0, object(), h.context))
                h.cache = CacheResult(h.context, Classification.ACCEPTED,
                    OwnedStatus(object(), 0, object(), h.context), object())
                fs = FakeFS()
                if failure == "partial_claim": fs.write_count = 1
                adapter = PrivateClaim(h.context, b, filesystem=fs,
                    getuid=lambda:503, geteuid=lambda:503, creation_mask=lambda:0o077,
                    verify_initializer=lambda *_: failure != "initializer",
                    initializer=lambda *_a, **_kw:None)
                def claim(context):
                    h.events.append(("claim", (context,)))
                    return adapter.claim(context)
                def initialize(context, result):
                    h.events.append(("initialize", (context, result)))
                    return adapter.initialize(context, result)
                h.ports = replace(h.ports,
                    claim=claim, initialize=initialize)
                h.handoff = Handoff(h.ports, h.context)
                with self.assertRaises(CustodyError): h.handoff.inner(h.envelope)
                names = [name for name, _args in h.events]
                self.assertLess(names.index("cache_check"), names.index("claim"))
                self.assertNotIn("proof_candidate", names)
                self.assertNotIn("cache_candidate", names)
                self.assertNotIn("verify_proof", names)
                self.assertNotIn("publish_proof", names)
                self.assertTrue(adapter.initiated)
                if failure == "partial_claim":
                    self.assertTrue(adapter.consumed)
                    self.assertFalse(adapter.initializer_used)
                else:
                    self.assertEqual(adapter.claim_state, "verified-consumed")
                    self.assertTrue(adapter.initializer_used)
                self.assertEqual(h.handoff.proof, None)

    def test_independent_no_claim_absence_check_refuses_present_claim_before_82_candidate(self):
        f = Fixture()
        f.adapter.claim(f.context)

        def path_derived_no_claim():
            try:
                f.fs.stat("claim-one", dir_fd=f.adapter.parent, follow_symlinks=False)
            except FileNotFoundError:
                return object()
            return None

        no_claim_effect = path_derived_no_claim()
        self.assertIsNone(no_claim_effect)
        h = Harness(cache_class=Classification.REFUSED, cache_status=1 << 8,
                    cache_effect=no_claim_effect)
        outcome = h.handoff.inner(h.envelope)
        self.assertEqual(outcome.kind, "preserved")
        self.assertNotIn("cache_candidate", [name for name, _ in h.events])
        self.assertNotIn("proof_candidate", [name for name, _ in h.events])
        self.assertNotIn("verify_proof", [name for name, _ in h.events])
        self.assertNotIn("publish_proof", [name for name, _ in h.events])


if __name__ == "__main__":
    unittest.main()
