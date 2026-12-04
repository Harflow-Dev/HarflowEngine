"""Fake-only custody tests for the original guardian receipt sink."""

import hashlib
import os
import stat
import unittest
from dataclasses import replace
from unittest.mock import patch

from d16_runtime.held_writer_guardian_transport_codec import CodecError, encode
from d16_runtime.held_writer_guardian_transport_sink import NAME, Original
from d16_runtime.policy import CustodyError
from test_d16_held_writer_guardian_transport_codec import fixture as codec_fixture
from test_d16_held_writer_private_claim import Fixture as ClaimFixture
import test_d16_held_writer_private_claim as claim_test_module
from test_d16_held_writer_owner_handoff import Harness
from d16_runtime.held_writer_owner_handoff import Handoff


ATTEMPT = 'f' * 32
INNER = dict(pid=101, parent=90, uid=503, boot='12345678-1234-1234-1234-123456789abc',
             start_seconds=1234, start_microseconds=567890, executable='/private/inner')
GUARDIAN = dict(pid=102, parent=101, uid=503, boot=INNER['boot'], start_seconds=1235,
                start_microseconds=123456, executable='/private/guardian')


class SinkFixture:
    def __init__(self):
        original_binding = claim_test_module.binding
        def valid_binding():
            return replace(original_binding(),
                           boot='12345678-1234-1234-1234-123456789abc')
        with patch.object(claim_test_module, 'binding', valid_binding):
            self.claim_owner = ClaimFixture()
        self.context = self.claim_owner.context
        self.binding = self.claim_owner.binding
        self.private = self.claim_owner.adapter
        self.claim = self.private.claim(self.context)
        self.initialized = self.private.initialize(self.context, self.claim)
        owner = Harness()
        self.handoff = Handoff(owner.ports, self.context)
        self.handoff.used = True
        self.handoff.validated_context = True
        self.handoff.claimed = self.claim
        self.handoff.initialized = self.initialized

        document, expected, stdout, _, _ = codec_fixture()
        ready_line, final_line = stdout.splitlines(keepends=True)
        ready_fields = ready_line.split(b' ')
        final_fields = final_line.split(b' ')
        ready_line = b' '.join((ready_fields[0], self.initialized.binding.nonce.encode(),
                                 ready_fields[2], ready_fields[3]))
        final_line = b' '.join((final_fields[0], self.initialized.binding.nonce.encode(),
                                final_fields[2]))
        recorder = dict(device=1, inode=self.initialized.binding.recorder_identity[1],
                        uid=503, mode=0o40700)
        document.update(packet=self.binding.packet_sha256,
                        attempt=ATTEMPT,
                        lane_nonce=self.binding.lane_nonce,
                        case_nonce=self.initialized.binding.nonce,
                        claim_sha256=hashlib.sha256(self.claim.receipt).hexdigest(),
                        recorder=recorder, inner=dict(INNER), guardian=dict(GUARDIAN))
        expected.update(packet=self.binding.packet_sha256,
                        attempt=ATTEMPT,
                        lane_nonce=self.binding.lane_nonce,
                        case_nonce=self.initialized.binding.nonce,
                        claim_sha256=hashlib.sha256(self.claim.receipt).hexdigest(),
                        recorder=dict(recorder), inner=dict(INNER), guardian=dict(GUARDIAN),
                        boot=self.binding.boot)
        captured = ready_line + final_line
        document['streams']['stdout'].update(bytes_hex=captured.hex(),
            sha256=hashlib.sha256(captured).hexdigest())
        document['frames'].update(ready_sha256=hashlib.sha256(ready_line).hexdigest(),
            final_sha256=hashlib.sha256(final_line).hexdigest())
        # The fake parent device is 1 and the initialized recorder inode comes
        # from the original PrivateClaim-created descriptor.
        document['recorder']['device'] = expected['recorder']['device'] = 1
        self.expected = expected
        self.raw = encode(document, expected=expected)
        self.sink = Original(self.context, self.handoff, self.initialized,
                             self.private, expected=expected, attempt=ATTEMPT,
                             filesystem=self.claim_owner.fs)
        self.fs = self.claim_owner.fs


class GuardianTransportSinkTests(unittest.TestCase):
    def test_publishes_exact_bytes_to_exclusive_private_leaf_and_syncs_both_objects(self):
        f = SinkFixture()
        result = f.sink.publish(f.context, f.raw)

        self.assertEqual(f.sink.state, 'verified')
        self.assertIs(result.context, f.context)
        self.assertEqual(result.recorder_fd, f.private.recorder)
        self.assertEqual(result.file_fd, f.sink.fd)
        self.assertEqual(result.sha256, hashlib.sha256(f.raw).hexdigest())
        name, flags, mode, directory_fd = next(
            call for call in f.fs.open_calls if call[0] == NAME)
        self.assertEqual(name, NAME)
        self.assertEqual(flags, os.O_RDWR | os.O_CREAT | os.O_EXCL
                         | os.O_NOFOLLOW | os.O_CLOEXEC)
        self.assertEqual((mode, directory_fd), (0o600, f.private.recorder))
        self.assertEqual(f.fs._fd(result.file_fd).data, f.raw)
        self.assertEqual(f.sink.sync_receipts, {'file': True, 'recorder': True})
        self.assertEqual(f.fs.sync_calls[-2:], [result.file_fd, f.private.recorder])
        with self.assertRaises(CustodyError):
            f.sink.publish(f.context, f.raw)

    def test_foreign_attempt_or_context_binding_refuses_before_creating_leaf(self):
        f = SinkFixture()
        foreign = Original(f.context, f.handoff, f.initialized, f.private,
                           expected=dict(f.expected, attempt='0' * 32),
                           attempt=ATTEMPT, filesystem=f.fs)
        before = len(f.fs.open_calls)
        with self.assertRaises(CustodyError):
            foreign.publish(f.context, f.raw)
        self.assertEqual(foreign.state, 'not-attempted')
        self.assertFalse(any(call[0] == NAME for call in f.fs.open_calls[before:]))

        wrong_context = type(f.context)(f.binding)
        before_events = len(f.fs.events)
        with self.assertRaises(CustodyError):
            f.sink.publish(wrong_context, f.raw)
        self.assertEqual(len(f.fs.events), before_events)
        self.assertEqual(f.sink.receipt, f.raw)
        self.assertIsNotNone(f.sink.refusal)

    def test_canonical_foreign_case_or_claim_receipt_cannot_publish_under_local_attempt(self):
        for field, value in (('case_nonce', '9' * 32),
                             ('claim_sha256', '8' * 64)):
            with self.subTest(field=field):
                f = SinkFixture()
                foreign_expected = dict(f.expected)
                foreign_expected[field] = value
                document = __import__('json').loads(f.raw)
                document[field] = value
                if field == 'case_nonce':
                    lines = bytes.fromhex(document['streams']['stdout']['bytes_hex']).splitlines(keepends=True)
                    revised = []
                    for line in lines:
                        pieces = line.split(b' ')
                        pieces[1] = value.encode('ascii')
                        revised.append(b' '.join(pieces))
                    captured = b''.join(revised)
                    document['streams']['stdout']['bytes_hex'] = captured.hex()
                    document['streams']['stdout']['sha256'] = hashlib.sha256(captured).hexdigest()
                    document['frames']['ready_sha256'] = hashlib.sha256(revised[0]).hexdigest()
                    document['frames']['final_sha256'] = hashlib.sha256(revised[1]).hexdigest()
                    document['frames']['ready_ns'] = int(revised[0].split(b' ')[2])
                foreign_raw = encode(document, expected=foreign_expected)
                foreign_sink = Original(f.context, f.handoff, f.initialized, f.private,
                    expected=foreign_expected, attempt=ATTEMPT, filesystem=f.fs)
                before = len(f.fs.open_calls)
                with self.assertRaises(CustodyError):
                    foreign_sink.publish(f.context, foreign_raw)
                self.assertEqual(foreign_sink.receipt, foreign_raw)
                self.assertEqual(foreign_sink.state, 'not-attempted')
                self.assertFalse(any(call[0] == NAME for call in f.fs.open_calls[before:]))

    def test_wrong_original_initialized_or_claim_object_refuses_before_filesystem_read(self):
        for change in ('initialized', 'claim'):
            with self.subTest(change=change):
                f = SinkFixture()
                if change == 'initialized':
                    f.handoff.initialized = replace(f.initialized)
                else:
                    f.handoff.claimed = replace(f.claim)
                before = len(f.fs.events)
                with self.assertRaises(CustodyError):
                    f.sink.publish(f.context, f.raw)
                self.assertEqual(len(f.fs.events), before)
                self.assertFalse(any(call[0] == NAME for call in f.fs.open_calls))

    def test_parent_and_recorder_name_substitution_preserve_adverse_custody(self):
        f = SinkFixture()
        f.fs.fail['replace_parent_at'] = f.fs.path_stat_count + 1
        before = len(f.fs.open_calls)
        with self.assertRaises(CustodyError):
            f.sink.publish(f.context, f.raw)
        self.assertFalse(any(call[0] == NAME for call in f.fs.open_calls[before:]))
        self.assertIsNone(f.sink.fd)

        f = SinkFixture()
        original_stat = f.fs.stat

        def replacing_recorder(name, *, dir_fd, follow_symlinks):
            if name == NAME and NAME in f.fs._fd(dir_fd).children:
                f.fs.put(f.fs._fd(dir_fd), NAME, stat.S_IFREG | 0o600, b'foreign')
            return original_stat(name, dir_fd=dir_fd, follow_symlinks=follow_symlinks)

        f.fs.stat = replacing_recorder
        with self.assertRaises(CustodyError):
            f.sink.publish(f.context, f.raw)
        self.assertEqual(f.sink.state, 'unknown-consumption')
        self.assertIsNotNone(f.sink.fd)
        self.assertIn(NAME, f.fs._fd(f.private.recorder).children)
        self.assertIsNone(f.sink.publication)
        self.assertFalse(any(event[0] in ('unlink', 'rmdir') for event in f.fs.events))

    def test_readback_mismatch_after_creation_retains_original_without_sync(self):
        f = SinkFixture()
        original_read = f.fs.read

        def corrupt_read(fd, count):
            value = original_read(fd, count)
            if fd == f.sink.fd and value:
                return b'X' + value[1:]
            return value

        f.fs.read = corrupt_read
        with self.assertRaises(CustodyError):
            f.sink.publish(f.context, f.raw)
        self.assertEqual(f.sink.state, 'unknown-consumption')
        self.assertIsNotNone(f.sink.fd)
        self.assertIn(NAME, f.fs._fd(f.private.recorder).children)
        self.assertFalse(f.sink.sync_receipts)
        self.assertFalse(any(event[0] in ('unlink', 'rmdir') for event in f.fs.events))

    def test_short_write_preserves_created_original_without_retry_or_cleanup(self):
        f = SinkFixture()
        f.fs.write_count = 1
        with self.assertRaises(CustodyError):
            f.sink.publish(f.context, f.raw)
        self.assertEqual(f.sink.state, 'unknown-consumption')
        self.assertIsNotNone(f.sink.fd)
        self.assertEqual(f.fs._fd(f.sink.fd).data, f.raw)
        before = len(f.fs.events)
        with self.assertRaises(CustodyError):
            f.sink.publish(f.context, f.raw)
        self.assertEqual(len(f.fs.events), before)
        self.assertIn(NAME, f.fs.parent.children[f.binding.recorder_name].children)
        self.assertFalse(any(event[0] in ('unlink', 'rmdir') for event in f.fs.events))

    def test_sync_refusal_retains_file_identity_and_completed_sync_receipt(self):
        f = SinkFixture()
        f.fs.fail['sync_false_at'] = len(f.fs.sync_calls) + 1
        with self.assertRaises(CustodyError):
            f.sink.publish(f.context, f.raw)
        self.assertEqual(f.sink.state, 'unknown-consumption')
        self.assertIsNotNone(f.sink.file_identity)
        self.assertEqual(f.sink.sync_receipts, {'file': False})
        self.assertIn(NAME, f.fs.parent.children[f.binding.recorder_name].children)

    def test_adverse_raw_receipt_is_preserved_without_namespace_effect(self):
        f = SinkFixture()
        raw = b'not a canonical transport receipt'
        before = len(f.fs.events)
        with self.assertRaises(CodecError):
            f.sink.publish(f.context, raw)
        self.assertEqual(f.sink.receipt, raw)
        self.assertEqual(f.sink.state, 'not-attempted')
        self.assertEqual(len(f.fs.events), before)

    def test_interrupt_latched_by_open_keeps_returned_descriptor_and_stops_before_stat(self):
        f = SinkFixture()
        original_open = f.fs.open
        interrupt = KeyboardInterrupt('after-open')

        def opening(name, flags, mode=0o777, *, dir_fd=None):
            fd = original_open(name, flags, mode, dir_fd=dir_fd)
            if name == NAME:
                f.handoff.interruption = interrupt
            return fd

        f.fs.open = opening
        before_events = len(f.fs.events)
        before_syncs = list(f.fs.sync_calls)
        with self.assertRaises(KeyboardInterrupt) as caught:
            f.sink.publish(f.context, f.raw)
        self.assertIs(caught.exception, interrupt)
        self.assertIs(f.handoff.interruption, interrupt)
        self.assertIsNotNone(f.sink.fd)
        self.assertIn(f.sink.fd, f.sink.handles)
        after_open = next(i for i, event in enumerate(f.fs.events[before_events:], before_events)
                          if event[0] == 'open' and event[1] == NAME)
        self.assertFalse(any(event[0] == 'fstat' for event in f.fs.events[after_open + 1:]))
        self.assertEqual(f.fs.sync_calls, before_syncs)

    def test_interrupt_latched_by_sync_stops_before_second_sync_and_keeps_receipts(self):
        f = SinkFixture()
        original_sync = f.fs.sync
        interrupt = KeyboardInterrupt('after-file-sync')

        def syncing(fd):
            result = original_sync(fd)
            if fd == f.sink.fd:
                f.handoff.interruption = interrupt
            return result

        f.fs.sync = syncing
        before_syncs = list(f.fs.sync_calls)
        with self.assertRaises(KeyboardInterrupt) as caught:
            f.sink.publish(f.context, f.raw)
        self.assertIs(caught.exception, interrupt)
        self.assertEqual(f.sink.sync_receipts, {'file': True})
        self.assertIsNotNone(f.sink.fd)
        self.assertEqual(f.fs.sync_calls, before_syncs + [f.sink.fd])


if __name__ == '__main__':
    unittest.main()
