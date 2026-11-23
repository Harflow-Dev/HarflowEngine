"""Black-box tests of `state-recover` on an unmarked, non-empty root (the engine holds no store there).

A root with nothing a store of either engine could own has no owner rows to read: recovery archives it to a
sibling backup and publishes a fresh root. A root holding any name that belongs to a store (the other
engine's lock, pending marker or layout, or this engine's own reserved files) keeps the refusal
`ambiguous_owner` and is never archived. A recovery refused before it wrote anything removes only the lock
files it created.
"""

import os
import platform
import unittest
from pathlib import Path

from ctl_support import CtlCase, one_document

SUPPORTED = platform.system() == "Darwin" and platform.machine() == "arm64"
LEGACY = ("workflows", "workflow-runs", "workflow-leases", "workflow-owners")


def tree(root):
    """Every entry under the root with its inode, mode, size and content."""
    found = {}
    for current, directories, files in os.walk(root):
        for name in directories + files:
            path = os.path.join(current, name)
            info = os.lstat(path)
            body = Path(path).read_bytes() if os.path.isfile(path) and not os.path.islink(path) else b""
            found[os.path.relpath(path, root)] = (info.st_ino, info.st_mode, info.st_size, body)
    return found


@unittest.skipUnless(SUPPORTED, "public recovery is experimental macOS arm64 only")
class UnmarkedRootRecoveryTests(CtlCase):
    def private_root(self):
        os.makedirs(self.state, exist_ok=True)
        os.chmod(self.state, 0o700)

    def proposal(self):
        result = self.inspect()
        self.assertEqual((result["status"], result["reason"]), ("incompatible", "unmarked_nonempty"))
        self.assertIs(result["recovery_supported"], True)
        return result["recovery"]

    def recover(self, proposal, *extra):
        return self.ctl("state-recover", "--operation-id", proposal["operation_id"], "--confirmation-token",
                        proposal["confirmation_token"], "--json", *extra)

    def refused(self, done, code, reason):
        self.assertEqual(done.returncode, 1, done.stdout + done.stderr)
        error = one_document(done)["error"]
        self.assertEqual((error["code"], error["data"]["reason"]), (code, reason))

    def test_a_stray_root_is_archived_to_a_sibling_backup_and_replaced_by_a_fresh_root(self):
        self.private_root()
        self.write("stray.txt", b"mine")
        self.write("notes/deep/file", b"nested")
        proposal = self.proposal()
        done = self.recover(proposal)
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        value = one_document(done)["result"]
        self.assertEqual((value["status"], value["phase"]), ("completed", "completed"))
        backup = Path(value["backup_path"])
        self.assertEqual(backup.parent, Path(self.base), "a sibling of the root")
        self.assertEqual((backup / "data" / "stray.txt").read_bytes(), b"mine")
        self.assertEqual((backup / "data" / "notes" / "deep" / "file").read_bytes(), b"nested")
        self.assertFalse(os.path.exists(os.path.join(self.state, "stray.txt")))
        names = set(os.listdir(self.state))
        self.assertTrue({"store.identity", "store.sqlite3", "store.lock", "io.lock"} <= names, names)
        self.assertEqual(self.inspect()["reason"], "compatible")
        # The same confirmation is answered again, not applied again.
        again = self.recover(proposal)
        self.assertEqual(again.returncode, 0, again.stderr)
        self.assertEqual(one_document(again)["result"], value)

    def test_own_lock_files_that_were_already_there_are_kept_through_a_recovery(self):
        self.private_root()
        self.write("store.lock", b"")
        self.write("stray.txt", b"mine")
        lock = os.stat(os.path.join(self.state, "store.lock")).st_ino
        done = self.recover(self.proposal())
        self.assertEqual(done.returncode, 0, done.stdout + done.stderr)
        self.assertEqual(os.stat(os.path.join(self.state, "store.lock")).st_ino, lock)
        self.assertTrue(os.path.isfile(os.path.join(self.state, "io.lock")))

    def test_a_root_holding_any_store_name_is_never_archived_and_leaves_no_lock_file(self):
        rows = {
            "python lock": lambda: self.write(".harflow-store.lock", b""),
            "python pending marker": lambda: self.write(".harflow-store.json.pending", b"{}"),
            "legacy layout": lambda: [os.makedirs(os.path.join(self.state, name)) for name in LEGACY],
            "one legacy directory": lambda: os.makedirs(os.path.join(self.state, "workflow-runs")),
            "tasks directory": lambda: os.makedirs(os.path.join(self.state, "tasks")),
            "only the sqlite shared-memory index": lambda: self.write("store.sqlite3-shm", b""),
            "a recovery scratch file": lambda: self.write("store.recovery.tmp", b""),
            "a fence": lambda: self.write("store.fence", b""),
            "stray file beside the python lock": lambda: (self.write("stray", b"x"), self.write(".harflow-store.lock", b"")),
        }
        for label, build in rows.items():
            with self.subTest(root=label):
                self.setUp()
                try:
                    self.private_root()
                    build()
                    proposal = self.proposal()
                    before = tree(self.state)
                    self.refused(self.recover(proposal), "state_busy", "ambiguous_owner")
                    self.assertEqual(tree(self.state), before, "nothing archived, created or removed")
                    self.assertEqual(os.listdir(self.base).count("state.harflow-backup-" + proposal["operation_id"]), 0)
                    self.assertFalse(Path(proposal["backup_path"]).exists())
                finally:
                    self.cleanup()

    def test_a_refusal_before_any_journal_removes_only_the_lock_files_it_created(self):
        self.private_root()
        self.write("store.lock", b"")  # already there: kept
        self.write(".harflow-store.lock", b"")  # a store name: the refusal
        before = tree(self.state)
        self.assertNotIn("io.lock", before)
        self.refused(self.recover(self.proposal()), "state_busy", "ambiguous_owner")
        self.assertEqual(tree(self.state), before, "io.lock was created and removed; store.lock kept")

    def test_a_stale_confirmation_creates_nothing(self):
        self.private_root()
        self.write("stray.txt", b"mine")
        proposal = self.proposal()
        self.write("extra.txt", b"added after the proposal")
        before = tree(self.state)
        self.refused(self.recover(proposal), "state_recovery_stale", "stale_confirmation")
        self.assertEqual(tree(self.state), before)

    def test_a_root_changed_to_hold_a_store_name_after_the_proposal_is_refused_untouched(self):
        self.private_root()
        self.write("stray.txt", b"mine")
        proposal = self.proposal()
        self.write(".harflow-store.lock", b"")
        before = tree(self.state)
        self.refused(self.recover(proposal), "state_busy", "ambiguous_owner")
        self.assertEqual(tree(self.state), before)


if __name__ == "__main__":
    unittest.main()
