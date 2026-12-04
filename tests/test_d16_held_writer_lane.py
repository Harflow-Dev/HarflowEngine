"""Mock-only tests for conditional shared-lane release."""
import unittest
from dataclasses import replace

from d16_runtime.held_writer_lane import (
    BoundLock, ClaimState, Disposition, FileIdentity, LaneBinding,
    OriginalWait, Outcome, Probe, ProcessIdentity, ReleaseProof,
    run_lane,
)


PACKET = "a" * 64
NONCE = "b" * 32
BOOT = "c0000000-0000-4000-8000-000000000000"
DIGEST = "d" * 64


def identity(pid, *, uid=503, start=None, boot=BOOT):
    return ProcessIdentity(pid, uid, str(start if start is not None else 1000 + pid), boot)


class Ports:
    def __init__(self):
        self.wrapper = identity(500)
        self.child = identity(501)
        self.fake = identity(502)
        self.writer = identity(503)
        self.binding = LaneBinding(
            PACKET, NONCE, self.wrapper, FileIdentity(9, 70),
            FileIdentity(9, 71), b"healthy-run 2026-12-04T00:00:00Z pid=500 uid=503\n",
        )
        self.lock = BoundLock(self.binding, object(), object())
        self.probes = [Probe.IDLE]
        self.verify_results = [True, True]
        self.acquire_result = self.lock
        self.child_wait = OriginalWait(self.child, Disposition.SETTLED_HEALTHY.value << 8)
        self.originals = (self.child, self.fake, self.writer)
        self.waits = (self.child_wait, OriginalWait(self.fake, 0), OriginalWait(self.writer, 0))
        self.disposition = Disposition.SETTLED_HEALTHY
        self.claim = ClaimState.VERIFIED_CONSUMED
        self.proof_mutator = None
        self.audit_ok = True
        self.unlink_ok = True
        self.remove_ok = True
        self.events = []

    def probe(self):
        self.events.append("probe")
        return self.probes.pop(0) if self.probes else Probe.IDLE

    def acquire(self, packet, nonce, wrapper):
        self.events.append(("acquire", packet, nonce, wrapper))
        return self.acquire_result

    def verify_lock(self, lock):
        self.events.append(("verify", lock))
        return self.verify_results.pop(0) if self.verify_results else True

    def sleep(self, seconds):
        self.events.append(("sleep", seconds))

    def start(self, lock):
        self.events.append(("start", lock))
        return self.child

    def wait_original(self, child):
        self.events.append(("wait", child))
        return self.child_wait

    def read_verified_proof(self, lock, child):
        self.events.append(("proof", lock, child))
        waits = tuple(OriginalWait(self.child, self.child_wait.raw_status)
                      if wait.identity == self.child else wait for wait in self.waits)
        proof = ReleaseProof(
            lock.binding, self.child, self.disposition, self.claim,
            self.originals, waits, DIGEST,
        )
        return self.proof_mutator(proof) if self.proof_mutator else proof

    def persist_audit(self, audit):
        self.events.append(("audit", audit))
        return self.audit_ok

    def unlink_holder(self, lock):
        self.events.append(("unlink", lock))
        return self.unlink_ok

    def remove_directory(self, lock):
        self.events.append(("rmdir", lock))
        return self.remove_ok


def run(ports):
    return run_lane(ports, PACKET, NONCE, ports.wrapper)


def event_names(ports):
    return [event[0] if isinstance(event, tuple) else event for event in ports.events]


class HeldWriterLaneTests(unittest.TestCase):
    def test_all_three_authenticated_dispositions_release_in_order(self):
        cases = (
            (Disposition.SETTLED_HEALTHY, ClaimState.VERIFIED_CONSUMED),
            (Disposition.SETTLED_FAILED, ClaimState.VERIFIED_CONSUMED),
            (Disposition.PRE_EFFECT_REFUSAL, ClaimState.ABSENT_UNCONSUMED),
        )
        for disposition, claim in cases:
            with self.subTest(disposition=disposition):
                ports = Ports()
                ports.disposition = disposition
                ports.claim = claim
                ports.child_wait = OriginalWait(ports.child, disposition.value << 8)
                self.assertEqual(run(ports), Outcome.RELEASED)
                names = event_names(ports)
                self.assertLess(names.index("audit"), names.index("unlink"))
                self.assertLess(names.index("unlink"), names.index("rmdir"))
                self.assertEqual(names.count("unlink"), 1)
                self.assertEqual(names.count("rmdir"), 1)
                audit = next(event[1] for event in ports.events
                             if isinstance(event, tuple) and event[0] == "audit")
                self.assertEqual(audit.binding, ports.binding)
                self.assertEqual(audit.child_wait, ports.child_wait)
                self.assertEqual(audit.proof.disposition, disposition)

    def test_post_acquisition_busy_waits_in_order_without_starting_inner(self):
        ports = Ports()
        ports.probes = [Probe.IDLE, Probe.BUSY, Probe.BUSY, Probe.IDLE]
        self.assertEqual(run(ports), Outcome.RELEASED)
        sleeps = [event[1] for event in ports.events
                  if isinstance(event, tuple) and event[0] == "sleep"]
        self.assertEqual(sleeps, [30, 30])
        self.assertEqual(sum(event[0] == "start" for event in ports.events
                             if isinstance(event, tuple)), 1)
        names = event_names(ports)
        self.assertLess(names.index("sleep"), names.index("start"))

    def test_busy_or_unknown_before_acquisition_refuses_without_mutation(self):
        for probe in (Probe.BUSY, Probe.UNKNOWN):
            ports = Ports(); ports.probes = [probe]
            self.assertEqual(run(ports), Outcome.REFUSED)
            self.assertFalse(any(isinstance(event, tuple) and event[0] in
                                 ("acquire", "start", "unlink", "rmdir")
                                 for event in ports.events))

    def test_invalid_packet_nonce_or_wrapper_refuses_before_probe_or_acquisition(self):
        for packet, nonce, wrapper in (
            ("x", NONCE, identity(500)),
            (PACKET, "x", identity(500)),
            (PACKET, NONCE, identity(500, uid=0)),
        ):
            ports = Ports()
            self.assertEqual(run_lane(ports, packet, nonce, wrapper), Outcome.REFUSED)
            self.assertEqual(ports.events, [])

    def test_foreign_or_changed_lock_and_holder_are_retained(self):
        cases = (
            (replace(Ports().lock, binding=replace(Ports().binding, packet="e" * 64)), False),
            (replace(Ports().lock, binding=replace(Ports().binding, nonce="f" * 32)), False),
            (replace(Ports().lock, binding=replace(Ports().binding, lock=FileIdentity(9, 99))), True),
            (replace(Ports().lock, binding=replace(Ports().binding, holder=FileIdentity(9, 99))), True),
            (replace(Ports().lock, binding=replace(Ports().binding,
                holder_bytes=b"foreign holder\n")), True),
            (replace(Ports().lock, binding=replace(Ports().binding,
                wrapper=identity(500, boot="e0000000-0000-4000-8000-000000000000"))), False),
        )
        for lock, verify_fails in cases:
            ports = Ports(); ports.acquire_result = lock
            if verify_fails:
                ports.verify_results[0] = False
            self.assertEqual(run(ports), Outcome.RETAINED)
            self.assertFalse(any(isinstance(event, tuple) and event[0] in
                                 ("start", "audit", "unlink", "rmdir")
                                 for event in ports.events))
        ports = Ports(); ports.acquire_result = None
        self.assertEqual(run(ports), Outcome.REFUSED)

        ports = Ports(); ports.verify_results[0] = False  # foreign lock or extra entry
        self.assertEqual(run(ports), Outcome.RETAINED)
        self.assertNotIn("start", event_names(ports))
        self.assertNotIn("unlink", event_names(ports))

    def test_bad_child_or_original_wait_refuses_to_release(self):
        cases = (
            (lambda p: setattr(p, "child", identity(0)), "child"),
            (lambda p: setattr(p, "child", identity(501, boot="e0000000-0000-4000-8000-000000000000")), "child"),
            (lambda p: setattr(p, "child_wait", OriginalWait(identity(600), 80 << 8)), "child wait identity"),
            (lambda p: setattr(p, "child_wait", OriginalWait(p.child, 2)), "native signal death"),
            (lambda p: setattr(p, "child_wait", OriginalWait(p.child, 0x10001)), "malformed status"),
            (lambda p: setattr(p, "child_wait", object()), "malformed wait"),
        )
        for configure, label in cases:
            with self.subTest(label=label):
                ports = Ports(); configure(ports)
                self.assertEqual(run(ports), Outcome.RETAINED)
                self.assertNotIn("unlink", event_names(ports))
                self.assertNotIn("rmdir", event_names(ports))

    def test_release_proof_rejects_mismatched_or_incomplete_rosters(self):
        mutations = (
            lambda p, proof: replace(proof, binding=replace(proof.binding, packet="e" * 64)),
            lambda p, proof: replace(proof, binding=replace(proof.binding, nonce="f" * 32)),
            lambda p, proof: replace(proof, binding=replace(proof.binding,
                                                             lock=FileIdentity(9, 99))),
            lambda p, proof: replace(proof, binding=replace(proof.binding,
                                                             holder_bytes=b"changed")),
            lambda p, proof: replace(proof, binding=replace(proof.binding,
                wrapper=identity(proof.binding.wrapper.pid, start="changed"))),
            lambda p, proof: replace(proof, child=identity(600)),
            lambda p, proof: replace(proof, disposition=Disposition.SETTLED_FAILED),
            lambda p, proof: replace(proof, digest="bad"),
            lambda p, proof: replace(proof, claim=ClaimState.ABSENT_UNCONSUMED),
            lambda p, proof: replace(proof, required_originals=proof.required_originals[:-1]),
            lambda p, proof: replace(proof, original_waits=proof.original_waits[:-1]),
            lambda p, proof: replace(proof, original_waits=proof.original_waits + (proof.original_waits[0],)),
            lambda p, proof: replace(proof, original_waits=proof.original_waits[:-1] +
                                      (OriginalWait(identity(proof.original_waits[-1].identity.pid,
                                          start="changed"), proof.original_waits[-1].raw_status),)),
            lambda p, proof: replace(proof, original_waits=proof.original_waits +
                                      (OriginalWait(identity(700, boot="e0000000-0000-4000-8000-000000000000"), 0),)),
            lambda p, proof: replace(proof, original_waits=proof.original_waits +
                                      (OriginalWait(identity(700), 0),)),
        )
        for index, mutate in enumerate(mutations):
            with self.subTest(proof_mutation=index):
                ports = Ports(); ports.proof_mutator = lambda proof, m=mutate: m(ports, proof)
                self.assertEqual(run(ports), Outcome.RETAINED)
                self.assertNotIn("unlink", event_names(ports))
                self.assertNotIn("rmdir", event_names(ports))

        ports = Ports(); ports.disposition = Disposition.PRE_EFFECT_REFUSAL
        ports.claim = ClaimState.VERIFIED_CONSUMED
        ports.child_wait = OriginalWait(ports.child, 82 << 8)
        self.assertEqual(run(ports), Outcome.RETAINED)

        # The pre-effect claim is correctly absent, but the credential-check
        # original is missing from the authenticated wait roster.
        ports = Ports(); ports.disposition = Disposition.PRE_EFFECT_REFUSAL
        ports.claim = ClaimState.ABSENT_UNCONSUMED
        ports.child_wait = OriginalWait(ports.child, 82 << 8)
        ports.proof_mutator = lambda proof: replace(
            proof, original_waits=tuple(wait for wait in proof.original_waits
                                        if wait.identity != ports.writer))
        self.assertEqual(run(ports), Outcome.RETAINED)

    def test_rejects_non_exit_child_statuses_and_bad_original_wait_statuses(self):
        child_statuses = (0, True, 80 << 8 | 2, 80 << 8 | 127, 80 << 8 | 128)
        for status in child_statuses:
            with self.subTest(child_status=status):
                ports = Ports(); ports.child_wait = OriginalWait(ports.child, status)
                self.assertEqual(run(ports), Outcome.RETAINED)
                self.assertNotIn("unlink", event_names(ports))

        original_statuses = (True, -1, 0x137F, 0x80)
        for status in original_statuses:
            with self.subTest(original_status=status):
                ports = Ports()
                ports.proof_mutator = lambda proof, value=status: replace(
                    proof, original_waits=tuple(
                        OriginalWait(wait.identity, value) if wait.identity == ports.fake else wait
                        for wait in proof.original_waits))
                self.assertEqual(run(ports), Outcome.RETAINED)
                self.assertNotIn("unlink", event_names(ports))

    def test_audit_unlink_and_directory_failures_retain_without_retry(self):
        ports = Ports(); ports.audit_ok = False
        self.assertEqual(run(ports), Outcome.RETAINED)
        self.assertNotIn("unlink", event_names(ports))
        self.assertNotIn("rmdir", event_names(ports))

        ports = Ports(); ports.unlink_ok = False
        self.assertEqual(run(ports), Outcome.RETAINED)
        self.assertEqual(sum(e[0] == "unlink" for e in ports.events if isinstance(e, tuple)), 1)
        self.assertNotIn("rmdir", event_names(ports))

        ports = Ports(); ports.remove_ok = False
        self.assertEqual(run(ports), Outcome.RETAINED)
        self.assertEqual(sum(e[0] == "rmdir" for e in ports.events if isinstance(e, tuple)), 1)

    def test_acquisition_and_original_wait_interruptions_preserve_lock(self):
        for stage in ("acquire", "wait"):
            ports = Ports()
            if stage == "acquire":
                def interrupt(*_args):
                    ports.events.append(("acquire-interrupted",))
                    raise KeyboardInterrupt
                ports.acquire = interrupt
            else:
                def interrupt(_child):
                    ports.events.append(("wait-interrupted",))
                    raise KeyboardInterrupt
                ports.wait_original = interrupt
            with self.subTest(stage=stage), self.assertRaises(KeyboardInterrupt):
                run(ports)
            self.assertFalse(set(event_names(ports)) & {"unlink", "rmdir"})

    def test_interruption_at_proof_audit_and_cleanup_never_retries(self):
        for stage in ("proof", "audit", "final-verify", "unlink", "rmdir"):
            ports = Ports()
            if stage == "proof":
                def interrupt(lock, child):
                    ports.events.append(("proof-interrupted", lock, child))
                    raise KeyboardInterrupt
                ports.read_verified_proof = interrupt
            elif stage == "audit":
                def interrupt(audit):
                    ports.events.append(("audit-interrupted", audit))
                    raise KeyboardInterrupt
                ports.persist_audit = interrupt
            elif stage == "final-verify":
                count = 0
                def interrupt(lock):
                    nonlocal count
                    count += 1
                    ports.events.append(("verify", lock))
                    if count == 3:
                        raise KeyboardInterrupt
                    return True
                ports.verify_lock = interrupt
            elif stage == "unlink":
                def interrupt(lock):
                    ports.events.append(("unlink-interrupted", lock))
                    raise KeyboardInterrupt
                ports.unlink_holder = interrupt
            else:
                def interrupt(lock):
                    ports.events.append(("rmdir-interrupted", lock))
                    raise KeyboardInterrupt
                ports.remove_directory = interrupt
            with self.subTest(stage=stage), self.assertRaises(KeyboardInterrupt):
                run(ports)
            names = event_names(ports)
            if stage == "final-verify":
                self.assertEqual(names.count("verify"), 3)
            else:
                self.assertEqual(names.count(stage + "-interrupted"), 1)
            if stage == "rmdir":
                self.assertEqual(names.count("unlink"), 1)
                self.assertNotIn("rmdir", names)
                self.assertEqual(names.count("rmdir-interrupted"), 1)
            else:
                self.assertFalse(set(names) & {"unlink", "rmdir"})
            self.assertLessEqual(names.count("unlink") + names.count("unlink-interrupted"), 1)
            self.assertLessEqual(names.count("rmdir") + names.count("rmdir-interrupted"), 1)


if __name__ == "__main__":
    unittest.main()
