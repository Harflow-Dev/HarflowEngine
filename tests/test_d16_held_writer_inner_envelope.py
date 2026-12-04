"""Pure synthetic tests for the original-inner envelope codec."""

import hashlib
import json
import unittest

from d16_runtime.held_writer_inner_envelope import (
    Refusal, decode_inner, encode_inner,
)
from d16_runtime.held_writer_lane import BoundLock, FileIdentity, LaneBinding
from d16_runtime.held_writer_owner_handoff import (
    AuthResult, Classification, Context, Envelope, InnerSpec, OwnedStatus,
)
from d16_runtime.held_writer_owner_session import (
    InnerInput, KernelIdentity, OwnerSample, Terminal, lane_process_identity,
)


PACKET = "a" * 64
NONCE = "b" * 32
BOOT = "boot-1234"
LABEL = "Harflow-UID503"


class Fixture:
    def __init__(self):
        self.context = Context(object())
        self.outer = OwnerSample(Terminal(42, 50, 60),
            KernelIdentity(101, 90, 503, 1234, 567890, BOOT))
        wrapper = lane_process_identity(self.outer.identity)
        self.binding = LaneBinding(PACKET, NONCE, wrapper,
            FileIdentity(1, 2), FileIdentity(1, 3), b"label=Harflow-UID503\n")
        self.bound = BoundLock(self.binding, object(), object())
        self.stage_one = b"authenticated stage-one envelope bytes\x00opaque"
        self.predecessor = hashlib.sha256(self.stage_one).hexdigest()
        self.envelope = Envelope(self.context, self.stage_one)
        self.original, self.receipt = object(), object()
        self.status = OwnedStatus(self.original, 0, self.receipt, self.context)
        self.authentication = AuthResult(self.context, Classification.ACCEPTED, self.status)
        self.spec = InnerSpec(self.context, self.authentication, self.envelope)

    def encode(self, **changes):
        args = dict(outer=self.outer, registered_boot=BOOT, label=LABEL,
            expected_packet_sha256=PACKET, expected_lane_nonce=NONCE,
            context=self.context)
        args.update(changes)
        return encode_inner(self.spec, self.bound, **args)

    def decode(self, raw, **changes):
        args = dict(context=self.context, expected_packet_sha256=PACKET,
            expected_lane_nonce=NONCE, expected_pre_acquisition_sha256=self.predecessor,
            expected_boot=BOOT, expected_label=LABEL)
        args.update(changes)
        return decode_inner(raw, **args)


class InnerEnvelopeTests(unittest.TestCase):
    def test_stage_one_is_opaque_unchanged_and_stage_two_round_trips_bound_data(self):
        f = Fixture()
        encoded = f.encode()
        self.assertEqual(f.spec.envelope.binding, f.stage_one)
        envelope, decoded = f.decode(encoded)
        self.assertIs(type(envelope), Envelope)
        self.assertIs(envelope.context, f.context)
        self.assertEqual(envelope.binding, encoded)
        self.assertIs(f.spec.authentication, f.authentication)
        self.assertIs(f.spec.authentication.status.original, f.original)
        self.assertIs(type(decoded), InnerInput)
        self.assertEqual(decoded.outer, f.outer)
        self.assertEqual(decoded.lane, f.binding)
        self.assertEqual(decoded.registered_boot, BOOT)
        self.assertEqual(decoded.label, LABEL)
        self.assertEqual((decoded.lock_mode, decoded.holder_mode), (0o755, 0o644))
        self.assertEqual(decoded.packet_sha256, PACKET)
        self.assertEqual(decoded.nonce, NONCE)
        self.assertEqual(hashlib.sha256(f.stage_one).hexdigest(), f.predecessor)
        self.assertEqual(len(encoded), len(encoded.decode("ascii").encode("ascii")))

    def test_decoder_requires_independent_packet_nonce_predecessor_boot_and_label(self):
        f = Fixture()
        encoded = f.encode()
        for field, value in (("expected_packet_sha256", "d"*64),
                             ("expected_lane_nonce", "e"*32),
                             ("expected_pre_acquisition_sha256", "f"*64),
                             ("expected_boot", "other-boot"),
                             ("expected_label", "Other-UID503")):
            with self.subTest(field=field), self.assertRaises(Refusal):
                f.decode(encoded, **{field: value})

    def test_decoder_rejects_duplicate_noncanonical_extra_and_oversized_data(self):
        f = Fixture()
        raw = f.encode()
        obj = json.loads(raw)
        duplicate = raw[:-1] + b',"label":"Harflow-UID503"}'
        spaced = json.dumps(obj, sort_keys=True).encode("ascii")
        extra = dict(obj, unexpected="value")
        extra_raw = json.dumps(extra, sort_keys=True, separators=(",", ":")).encode("ascii")
        for candidate in (duplicate, spaced, extra_raw, b" " * 4097):
            with self.subTest(length=len(candidate)), self.assertRaises(Refusal):
                f.decode(candidate)

        for key, bad in (("outer", dict(obj["outer"], uid=True)),
                         ("outer", dict(obj["outer"], start_seconds=1.5)),
                         ("terminal", dict(obj["terminal"], device=False)),
                         ("lock_mode", 0o700), ("holder_mode", 0o600),
                         ("lane", dict(obj["lane"], holder_bytes_hex="0"))):
            malformed = dict(obj)
            if key in ("outer", "terminal", "lane"):
                malformed[key] = bad
            else:
                malformed[key] = bad
            candidate = json.dumps(malformed, sort_keys=True,
                                   separators=(",", ":")).encode("ascii")
            with self.subTest(field=key, bad=bad), self.assertRaises(Refusal):
                f.decode(candidate)

    def test_encode_requires_exact_local_context_spec_and_acquired_lock_binding(self):
        f = Fixture()
        other_context = Context(object())
        wrong_spec = InnerSpec(other_context, f.spec.authentication,
                               Envelope(other_context, f.stage_one))
        with self.assertRaises(Refusal):
            encode_inner(wrong_spec, f.bound, outer=f.outer, registered_boot=BOOT,
                label=LABEL, expected_packet_sha256=PACKET,
                expected_lane_nonce=NONCE, context=f.context)
        wrong_envelope = InnerSpec(f.context, f.spec.authentication,
                                   Envelope(other_context, f.stage_one))
        with self.assertRaises(Refusal):
            encode_inner(wrong_envelope, f.bound, outer=f.outer, registered_boot=BOOT,
                label=LABEL, expected_packet_sha256=PACKET,
                expected_lane_nonce=NONCE, context=f.context)
        with self.assertRaises(Refusal):
            encode_inner(f.spec, replace_bound(f.binding, packet="d"*64),
                outer=f.outer, registered_boot=BOOT, label=LABEL,
                expected_packet_sha256=PACKET, expected_lane_nonce=NONCE,
                context=f.context)
        with self.assertRaises(Refusal):
            encode_inner(f.spec, replace_bound(f.binding, nonce="e"*32),
                outer=f.outer, registered_boot=BOOT, label=LABEL,
                expected_packet_sha256=PACKET, expected_lane_nonce=NONCE,
                context=f.context)
        changed_wrapper = LaneBinding(PACKET, NONCE,
            type(f.binding.wrapper)(999, 503, f.binding.wrapper.start, BOOT),
            f.binding.lock, f.binding.holder, f.binding.holder_bytes)
        with self.assertRaises(Refusal):
            encode_inner(f.spec, BoundLock(changed_wrapper, object(), object()),
                outer=f.outer, registered_boot=BOOT, label=LABEL,
                expected_packet_sha256=PACKET, expected_lane_nonce=NONCE,
                context=f.context)
        changed_start = LaneBinding(PACKET, NONCE,
            type(f.binding.wrapper)(101, 503, "999.000001", BOOT),
            f.binding.lock, f.binding.holder, f.binding.holder_bytes)
        with self.assertRaises(Refusal):
            encode_inner(f.spec, BoundLock(changed_start, object(), object()),
                outer=f.outer, registered_boot=BOOT, label=LABEL,
                expected_packet_sha256=PACKET, expected_lane_nonce=NONCE,
                context=f.context)

    def test_encode_requires_accepted_original_raw_zero_owned_authentication(self):
        f = Fixture()
        bad_auth = (
            object(),
            AuthResult(Context(object()), Classification.ACCEPTED, f.status),
            AuthResult(f.context, Classification.REFUSED, f.status),
            AuthResult(f.context, Classification.ACCEPTED,
                       OwnedStatus(f.original, 0, f.receipt, Context(object()))),
            AuthResult(f.context, Classification.ACCEPTED,
                       OwnedStatus(None, 0, f.receipt, f.context)),
            AuthResult(f.context, Classification.ACCEPTED,
                       OwnedStatus(f.original, 0, None, f.context)),
            AuthResult(f.context, Classification.ACCEPTED,
                       OwnedStatus(f.original, 0x0100, f.receipt, f.context)),
            AuthResult(f.context, Classification.ACCEPTED,
                       OwnedStatus(f.original, True, f.receipt, f.context)),
        )
        for auth in bad_auth:
            with self.subTest(auth=auth), self.assertRaises(Refusal):
                encode_inner(InnerSpec(f.context, auth, f.envelope), f.bound,
                    outer=f.outer, registered_boot=BOOT, label=LABEL,
                    expected_packet_sha256=PACKET, expected_lane_nonce=NONCE,
                    context=f.context)

    def test_stage_two_bytes_cannot_substitute_for_the_pinned_stage_one_digest(self):
        f = Fixture()
        stage_two = f.encode()
        self.assertNotEqual(hashlib.sha256(stage_two).hexdigest(), f.predecessor)
        nested_spec = InnerSpec(f.context, f.authentication, Envelope(f.context, stage_two))
        nested = encode_inner(nested_spec, f.bound, outer=f.outer,
            registered_boot=BOOT, label=LABEL, expected_packet_sha256=PACKET,
            expected_lane_nonce=NONCE, context=f.context)
        with self.assertRaises(Refusal):
            f.decode(nested)

    def test_outer_terminal_identity_modes_and_holder_bounds_are_checked(self):
        f = Fixture()
        cases = (
            (OwnerSample(f.outer.terminal, KernelIdentity(101, 90, 502, 1234, 567890, BOOT)), BOOT, LABEL, f.binding),
            (OwnerSample(f.outer.terminal, KernelIdentity(101, 0, 503, 1234, 567890, BOOT)), BOOT, LABEL, f.binding),
            (OwnerSample(f.outer.terminal, KernelIdentity(102, 90, 503, 1234, 567890, BOOT)), BOOT, LABEL, f.binding),
            (OwnerSample(f.outer.terminal, KernelIdentity(101, 90, 503, 1235, 567890, BOOT)), BOOT, LABEL, f.binding),
            (OwnerSample(f.outer.terminal, KernelIdentity(101, 90, 503, 1234, 567891, BOOT)), BOOT, LABEL, f.binding),
            (OwnerSample(Terminal(0, 50, 60), f.outer.identity), BOOT, LABEL, f.binding),
            (OwnerSample(Terminal(42, 0, 60), f.outer.identity), BOOT, LABEL, f.binding),
            (f.outer, "different-boot", LABEL, f.binding),
            (f.outer, BOOT, "bad label", f.binding),
            (f.outer, BOOT, LABEL, replace_binding(f.binding, holder_bytes=b"x"*129)),
            (f.outer, BOOT, LABEL, replace_binding(f.binding, lock=FileIdentity(1, 0))),
            (f.outer, BOOT, LABEL, replace_binding(f.binding, wrapper=type(f.binding.wrapper)(101, 503, "bad", BOOT))),
        )
        for outer, boot, label, binding in cases:
            with self.subTest(outer=outer, boot=boot, label=label), self.assertRaises(Refusal):
                encode_inner(f.spec, BoundLock(binding, object(), object()), outer=outer,
                    registered_boot=boot, label=label, expected_packet_sha256=PACKET,
                    expected_lane_nonce=NONCE, context=f.context)

    def test_decoder_returns_data_with_receiver_context_and_no_action_authority(self):
        f = Fixture()
        raw = f.encode()
        receiver = Context(object())
        envelope, decoded = decode_inner(raw, context=receiver,
            expected_packet_sha256=PACKET, expected_lane_nonce=NONCE,
            expected_pre_acquisition_sha256=f.predecessor,
            expected_boot=BOOT, expected_label=LABEL)
        self.assertIs(envelope.context, receiver)
        self.assertIsNot(envelope.context, f.context)
        self.assertFalse(callable(decoded))
        self.assertFalse(callable(envelope))
        self.assertEqual(decoded.lane.wrapper, f.binding.wrapper)

        value = json.loads(raw)
        value["lane"]["holder"] = {"device": 9, "inode": 999}
        value["lane"]["holder_bytes_hex"] = b"substituted holder".hex()
        substituted = json.dumps(value, sort_keys=True, separators=(",", ":")).encode("ascii")
        _envelope, untrusted_data = f.decode(substituted)
        self.assertEqual(untrusted_data.lane.holder, FileIdentity(9, 999))
        self.assertEqual(untrusted_data.lane.holder_bytes, b"substituted holder")
        self.assertFalse(callable(untrusted_data))


def replace_bound(binding, **changes):
    from dataclasses import replace
    return BoundLock(replace(binding, **changes), object(), object())


def replace_binding(binding, **changes):
    from dataclasses import replace
    return replace(binding, **changes)


if __name__ == "__main__":
    unittest.main()
