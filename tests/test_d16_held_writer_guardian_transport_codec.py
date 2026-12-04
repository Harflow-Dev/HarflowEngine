"""Synthetic tests for the pure guardian transport consistency codec."""

import hashlib
import json
import unittest
from copy import deepcopy

from d16_runtime.held_writer_guardian_transport_codec import (
    CodecError,
    decode,
    encode,
)


BOOT = '12345678-1234-1234-1234-123456789abc'
PACKET = 'a' * 64
ATTEMPT = 'b' * 32
LANE_NONCE = 'c' * 32
CASE_NONCE = 'd' * 32
CLAIM = 'e' * 64
DOMAIN = 'fixture-clock-v1'


def digest(value):
    return hashlib.sha256(value).hexdigest()


def identity(pid, parent, seconds, micros, path):
    return dict(pid=pid, parent=parent, uid=503, boot=BOOT,
                start_seconds=seconds, start_microseconds=micros,
                executable=path)


def fixture():
    ready_bytes = b'{"case_nonce":"' + CASE_NONCE.encode() + b'"}'
    final_bytes = b'{"case_nonce":"' + CASE_NONCE.encode() + b'","qualification_candidate":true}'
    ready_line = (b'D16-HELD-READY ' + CASE_NONCE.encode() + b' 100 '
                  + digest(ready_bytes).encode() + b'\n')
    final_line = (b'D16-HELD-FINAL ' + CASE_NONCE.encode() + b' '
                  + digest(final_bytes).encode() + b'\n')
    stdout = ready_line + final_line
    recorder = dict(device=11, inode=22, uid=503, mode=0o40700)
    inner = identity(101, 90, 1234, 567890, '/private/inner')
    guardian = identity(102, 101, 1235, 123456, '/private/guardian')
    expected = dict(packet=PACKET, attempt=ATTEMPT, lane_nonce=LANE_NONCE,
        case_nonce=CASE_NONCE, claim_sha256=CLAIM, recorder=recorder,
        inner=inner, guardian=guardian, boot=BOOT, clock_domain=DOMAIN)
    document = dict(schema='d16-held-guardian-transport-v1', packet=PACKET,
        attempt=ATTEMPT, lane_nonce=LANE_NONCE, case_nonce=CASE_NONCE,
        claim_sha256=CLAIM, recorder=dict(recorder), inner=dict(inner),
        guardian=dict(guardian), clock_domain=DOMAIN,
        spawn=dict(before_ns=90, after_ns=110),
        streams=dict(
            stdout=dict(bytes_hex=stdout.hex(), sha256=digest(stdout), eof=True, eof_ns=130),
            stderr=dict(bytes_hex='', sha256=digest(b''), eof=True, eof_ns=131)),
        frames=dict(ready_ns=100, ready_received_ns=120, final_received_ns=125,
            ready_sha256=digest(ready_line), final_sha256=digest(final_line)),
        wait=dict(pid=102, raw_status=0, exit_code=0, before_ns=140,
            after_ns=140, refusal=None),
        faults=[],
        files=dict(ready_sha256=digest(ready_bytes), final_sha256=digest(final_bytes),
                  retained_sha256='f' * 64),
        eligible=True)
    return document, expected, stdout, ready_line, final_line


class GuardianTransportCodecTests(unittest.TestCase):
    def test_positive_round_trip_and_clock_boundaries(self):
        document, expected, _, _, _ = fixture()
        # The guardian may issue ready during the spawn bracket, and the native
        # wait's before/after clocks may share one observed tick.
        document['spawn'] = dict(before_ns=95, after_ns=115)
        document['frames']['ready_ns'] = 100
        encoded = encode(document, expected=expected)
        self.assertEqual(encoded, json.dumps(document, sort_keys=True,
            separators=(',', ':'), ensure_ascii=True).encode('ascii'))
        self.assertEqual(decode(encoded, expected=expected), document)

    def test_expected_packet_and_complete_role_identity_are_independent_inputs(self):
        document, expected, _, _, _ = fixture()
        raw = encode(document, expected=expected)
        wrong_packet = dict(expected, packet='9' * 64)
        with self.assertRaises(CodecError):
            decode(raw, expected=wrong_packet)
        wrong_inner = dict(expected['inner'], start_microseconds=567891)
        with self.assertRaises(CodecError):
            decode(raw, expected=dict(expected, inner=wrong_inner))

    def test_expected_nested_integer_fields_reject_bool_and_float_equivalents(self):
        document, expected, _, _, _ = fixture()
        raw = encode(document, expected=expected)
        for replacement in (True, float(expected['recorder']['device'])):
            wrong = deepcopy(expected)
            wrong['recorder']['device'] = replacement
            with self.subTest(replacement=repr(replacement)), self.assertRaises(CodecError):
                decode(raw, expected=wrong)

    def test_frame_timestamp_and_embedded_artifact_digests_must_match_raw_lines(self):
        document, expected, stdout, _, _ = fixture()
        changed_time = b'D16-HELD-READY ' + CASE_NONCE.encode() + b' 101 '
        changed_time += document['files']['ready_sha256'].encode() + b'\n'
        document['streams']['stdout']['bytes_hex'] = (changed_time + stdout.splitlines(keepends=True)[1]).hex()
        document['streams']['stdout']['sha256'] = digest(bytes.fromhex(document['streams']['stdout']['bytes_hex']))
        document['frames']['ready_sha256'] = digest(changed_time)
        with self.assertRaises(CodecError):
            encode(document, expected=expected)

        document, expected, _, _, _ = fixture()
        document['files']['ready_sha256'] = '9' * 64
        with self.assertRaises(CodecError):
            encode(document, expected=expected)

    def test_eof_wait_order_and_status_gate_positive_eligibility(self):
        cases = []
        document, expected, _, _, _ = fixture()
        document['streams']['stderr']['eof_ns'] = document['spawn']['after_ns'] - 1
        cases.append((document, expected))
        document, expected, _, _, _ = fixture()
        document['streams']['stdout']['eof_ns'] = document['wait']['before_ns']
        cases.append((document, expected))
        document, expected, _, _, _ = fixture()
        document['wait'].update(raw_status=0x0100, exit_code=1)
        cases.append((document, expected))
        document, expected, _, _, _ = fixture()
        document['wait']['refusal'] = dict(category='wrong_pid', error_type=None,
            errno=None, pid=999, status=0, matching_reap=False)
        document['wait'].update(pid=None, raw_status=None, exit_code=None)
        cases.append((document, expected))
        for candidate, bindings in cases:
            with self.subTest(wait=candidate['wait'], streams=candidate['streams']):
                with self.assertRaises(CodecError):
                    encode(candidate, expected=bindings)

    def test_eof_timestamp_without_observed_eof_is_inconsistent(self):
        document, expected, _, _, _ = fixture()
        document['eligible'] = False
        document['streams']['stderr']['eof'] = False
        with self.assertRaises(CodecError):
            encode(document, expected=expected)

    def test_adverse_incomplete_capture_remains_adverse(self):
        document, expected, _, _, _ = fixture()
        document['eligible'] = False
        document['faults'] = ['missing_final', 'stdout_read_error']
        document['streams']['stdout'] = dict(bytes_hex='partial'.encode().hex(),
            sha256=digest(b'partial'), eof=False, eof_ns=None)
        document['frames'] = dict(ready_ns=None, ready_received_ns=None,
            final_received_ns=None, ready_sha256=None, final_sha256=None)
        document['wait'] = dict(pid=None, raw_status=None, exit_code=None,
            before_ns=None, after_ns=None, refusal=dict(category='native_error',
            error_type='OSError', errno=5, pid=None, status=None, matching_reap=False))
        document['files'] = dict(ready_sha256=None, final_sha256=None, retained_sha256=None)
        encoded = encode(document, expected=expected)
        self.assertFalse(decode(encoded, expected=expected)['eligible'])
        document['eligible'] = True
        with self.assertRaises(CodecError):
            encode(document, expected=expected)

    def test_captured_ready_frame_survives_missing_artifact_digest_as_adverse(self):
        document, expected, stdout, ready_line, _ = fixture()
        document['eligible'] = False
        document['files']['ready_sha256'] = None
        encoded = encode(document, expected=expected)
        decoded = decode(encoded, expected=expected)
        self.assertEqual(bytes.fromhex(decoded['streams']['stdout']['bytes_hex']), stdout)
        self.assertEqual(decoded['frames']['ready_sha256'], digest(ready_line))
        document['eligible'] = True
        with self.assertRaises(CodecError):
            encode(document, expected=expected)

    def test_retained_final_after_malformed_lines_does_not_invent_ready(self):
        document, expected, _, _, final_line = fixture()
        raw_stdout = b'not-a-frame\n' + final_line
        document['eligible'] = False
        document['faults'] = ['malformed']
        document['streams']['stdout'].update(bytes_hex=raw_stdout.hex(),
            sha256=digest(raw_stdout), eof=True, eof_ns=130)
        document['frames'] = dict(ready_ns=None, ready_received_ns=None,
            final_received_ns=125, ready_sha256=None, final_sha256=digest(final_line))
        document['files']['ready_sha256'] = None
        encoded = encode(document, expected=expected)
        decoded = decode(encoded, expected=expected)
        self.assertEqual(bytes.fromhex(decoded['streams']['stdout']['bytes_hex']), raw_stdout)
        self.assertIsNone(decoded['frames']['ready_sha256'])
        document['eligible'] = True
        with self.assertRaises(CodecError):
            encode(document, expected=expected)

    def test_parsed_ready_without_either_observation_time_is_retained_adversely(self):
        document, expected, _, ready_line, _ = fixture()
        document['eligible'] = False
        document['faults'] = ['clock_invalid', 'ready_invalid']
        document['streams']['stdout'].update(bytes_hex=ready_line.hex(),
            sha256=digest(ready_line), eof=False, eof_ns=None)
        document['frames'] = dict(ready_ns=None, ready_received_ns=None,
            final_received_ns=None, ready_sha256=digest(ready_line), final_sha256=None)
        document['streams']['stderr'].update(eof=False, eof_ns=None)
        encoded = encode(document, expected=expected)
        decoded = decode(encoded, expected=expected)
        self.assertEqual(bytes.fromhex(decoded['streams']['stdout']['bytes_hex']), ready_line)
        self.assertIsNone(decoded['frames']['ready_ns'])
        self.assertIsNone(decoded['frames']['ready_received_ns'])

    def test_matching_signal_wait_and_negative_returncode_stay_adverse(self):
        document, expected, _, _, _ = fixture()
        document['eligible'] = False
        document['wait'].update(raw_status=15, exit_code=-15)
        encoded = encode(document, expected=expected)
        decoded = decode(encoded, expected=expected)
        self.assertEqual((decoded['wait']['pid'], decoded['wait']['raw_status'],
                          decoded['wait']['exit_code']), (102, 15, -15))
        document['eligible'] = True
        with self.assertRaises(CodecError):
            encode(document, expected=expected)

    def test_maximum_adverse_streams_stay_within_document_cap(self):
        document, expected, _, _, _ = fixture()
        document['eligible'] = False
        raw_out, raw_err = b'x' * 16384, b'y' * 65536
        document['streams']['stdout'] = dict(bytes_hex=raw_out.hex(),
            sha256=digest(raw_out), eof=False, eof_ns=None)
        document['streams']['stderr'] = dict(bytes_hex=raw_err.hex(),
            sha256=digest(raw_err), eof=False, eof_ns=None)
        document['frames'] = dict(ready_ns=None, ready_received_ns=None,
            final_received_ns=None, ready_sha256=None, final_sha256=None)
        document['wait'] = dict(pid=None, raw_status=None, exit_code=None,
            before_ns=None, after_ns=None, refusal=None)
        document['files'] = dict(ready_sha256=None, final_sha256=None, retained_sha256=None)
        encoded = encode(document, expected=expected)
        self.assertLessEqual(len(encoded), 196608)
        self.assertEqual(len(decode(encoded, expected=expected)['streams']['stderr']['bytes_hex']), 131072)

    def test_duplicate_keys_noncanonical_json_and_unknown_fields_refuse(self):
        document, expected, _, _, _ = fixture()
        encoded = encode(document, expected=expected)
        duplicate = encoded[:-1] + b',"schema":"d16-held-guardian-transport-v1"}'
        spaced = json.dumps(document, sort_keys=True).encode('ascii')
        extra = dict(document, unexpected='value')
        for raw in (duplicate, spaced,
                    json.dumps(extra, sort_keys=True, separators=(',', ':')).encode('ascii')):
            with self.subTest(raw_prefix=raw[:24]), self.assertRaises(CodecError):
                decode(raw, expected=expected)


if __name__ == '__main__':
    unittest.main()
