"""Independent fixture constants and projection for collector-child joins."""

from dataclasses import replace

from d16_runtime.held_writer_lane import OriginalWait, ProcessIdentity


SUPERVISOR_PID = 700
SUPERVISOR_BIRTH = (2000, 1)
COLLECTOR_PID = 20000
COLLECTOR_BIRTH = (50000, 2)
COLLECTOR_STATUS = 0


def claimed_collector_wait(boot, *, pid=COLLECTOR_PID, birth=COLLECTOR_BIRTH,
                           status=COLLECTOR_STATUS):
    identity = ProcessIdentity(pid, 0, f"{birth[0]}.{birth[1]:06d}", boot)
    return OriginalWait(identity, status)


def expected_from_agreement(base, agreement):
    """Replace only collector authority with the independent authenticated join."""
    wait = agreement.collector_wait
    guardian = base.guardian_original
    waits = tuple(item for item in base.payload.original_waits
                  if item.identity == guardian) + (wait,)
    payload = replace(base.payload, original_waits=waits)
    originals = (guardian, wait.identity)
    statuses = tuple((identity, values)
                     for identity, values in base.allowed_raw_statuses
                     if identity == guardian) + ((wait.identity, (wait.raw_status,)),)
    return replace(base, payload=payload, required_originals=originals,
        allowed_raw_statuses=statuses, collector=agreement.trace.collector.result,
        collector_original=wait.identity,
        collector_chain_original=agreement.collector_chain)


def assert_exact_join(testcase, log, boot):
    """Check the observed child and collector projection through the bridge."""
    observation = log.provider[0][1]
    testcase.assertEqual((observation.child_wait.identity.pid,
        observation.child_wait.identity.start, observation.child_wait.identity.uid,
        observation.child_wait.identity.boot), (SUPERVISOR_PID, '2000.000001', 503, boot))
    agreement, expected = log.agreement, log.expected
    wait, chain = agreement.collector_wait, agreement.collector_chain
    testcase.assertEqual((wait.identity.pid, wait.identity.start, wait.identity.uid,
        wait.identity.boot, wait.raw_status), (20000, '50000.000002', 0, boot, 0))
    testcase.assertEqual((chain.pid, chain.start, chain.uid, chain.parent,
        chain.boot, chain.path),
        (20000, '50000.000002', 0, SUPERVISOR_PID, boot, '/usr/bin/sudo'))
    testcase.assertEqual(expected.collector, agreement.trace.collector.result)
    testcase.assertEqual(expected.collector_original, wait.identity)
    testcase.assertEqual(expected.collector_chain_original, chain)
    testcase.assertIn(wait.identity, expected.required_originals)
    testcase.assertIn((wait.identity, (wait.raw_status,)), expected.allowed_raw_statuses)
    testcase.assertIn(wait, expected.payload.original_waits)


def assert_claim_mismatches(testcase, harness, evidence, boot):
    claims = (claimed_collector_wait(boot, pid=20001),
              claimed_collector_wait(boot, birth=(50000, 3)),
              claimed_collector_wait(boot, status=256))
    for claim in claims:
        with testcase.subTest(claim=claim):
            harness.assert_refused(evidence, 'expected_binding', claimed_wait=claim,
                error_prefix='lane_proof_', expected_events=('agreement',))
