"""Mock-only ordering, refusal, and bounded escalation checks."""
import unittest
from unittest import mock

from d16_runtime import recovery_coordinator
from d16_runtime.observer import ExactRefusal
from d16_runtime.policy import CustodyError


class Clock:
    def __init__(self):
        self.value = 0.0

    def now(self):
        return self.value

    def sleep(self, seconds):
        self.value += seconds


class RecoveryCoordinatorTests(unittest.TestCase):
    def rehearsal(self, observer=None, owner=None, *, deadline=50, clock=None, census=None):
        clock = clock or Clock()
        observer = observer or mock.Mock()
        owner = owner or mock.Mock(nonce="n" * 32)
        audit = mock.Mock()
        subject = recovery_coordinator.Rehearsal(
            observer, owner, audit, deadline, clock=clock.now,
            sleep=clock.sleep, census=census)
        return subject, observer, owner, audit, clock

    def test_owner_term_requires_both_original_child_waits_before_signal(self):
        subject, observer, _, _, _ = self.rehearsal()
        subject.waits = {"fake": 0, "writer": -15}
        observer.observe.return_value = "matching"
        observer.signal.return_value = "signal sent"
        observer.request.return_value = "pre-reap owner exited zombie"
        subject.wait_state = mock.Mock(return_value="dead")
        subject.owner_wait = mock.Mock()
        subject.signal_role("owner")
        self.assertEqual(observer.signal.call_args_list,
                         [mock.call("owner", "term")])

        subject.waits = {"fake": 0}
        observer.signal.reset_mock()
        with self.assertRaisesRegex(CustodyError, "original child waits"):
            subject.signal_role("owner")
        observer.signal.assert_not_called()

    def test_cases_a_and_b_keep_writer_reap_before_owner_signal(self):
        for case in ("A", "B"):
            with self.subTest(case=case):
                subject, _, _, _, _ = self.rehearsal()
                order = []

                def owner_command(action, deadline=None):
                    order.append(action)
                    if action == "finish-fake":
                        subject.waits = {"fake": 0}
                    elif action == "reap-writer":
                        subject.waits = {"fake": 0, "writer": -15 if case == "A" else -9}
                    return subject.waits

                def signal_role(role, resistant=False):
                    order.append(("signal", role, resistant))
                    if role == "writer":
                        return "exited"

                subject.owner_command = owner_command
                subject.wait_state = lambda role, *_: order.append(("observe", role)) or "dead"
                subject.signal_role = signal_role
                subject.owner_wait = lambda code: order.append(("owner-wait", code))
                subject.run_case(case)
                self.assertLess(order.index(("signal", "writer", case == "B")),
                                order.index("reap-writer"))
                self.assertLess(order.index("reap-writer"),
                                order.index(("signal", "owner", case == "B")))
                self.assertEqual(order[-1], ("owner-wait", -15 if case == "A" else -9))

    def test_cases_c_and_d_keep_refusal_after_their_case_specific_waits(self):
        for case in ("C", "D"):
            with self.subTest(case=case):
                subject, _, _, _, _ = self.rehearsal()
                order = []

                def owner_command(action, deadline=None):
                    order.append(("command", action))
                    if action == "finish-fake":
                        subject.waits = {"fake": 0}
                    elif action == "finish-writer":
                        subject.waits = {"fake": 0, "writer": 0}
                    elif action == "finish":
                        subject.waits = {"fake": 0, "writer": 0, "extra": 0}
                    return subject.waits

                subject.owner_command = owner_command
                subject.wait_state = lambda role, _allowed, _deadline, **kw: (
                    order.append(("observe", role, kw.get("interval"))) or "dead")
                subject.refusal = lambda role: order.append(("refusal", role))
                subject.owner_wait = lambda code: order.append(("owner-wait", code))
                subject.run_case(case)
                if case == "C":
                    self.assertLess(order.index(("observe", "writer", None)),
                                    order.index(("refusal", "owner")))
                    self.assertLess(order.index(("refusal", "owner")),
                                    order.index(("command", "finish")))
                    self.assertEqual(order[-1], ("owner-wait", 0))
                else:
                    self.assertLess(order.index(("command", "abandon")),
                                    order.index(("owner-wait", 0)))
                    self.assertLess(order.index(("owner-wait", 0)),
                                    order.index(("refusal", "writer")))
                    self.assertEqual(order[-1], ("observe", "writer", .5))

    def test_writer_kill_waits_two_seconds_after_receipt_and_fresh_matching(self):
        clock = Clock()
        subject, observer, _, audit, _ = self.rehearsal(clock=clock)
        subject.waits = {"fake": 0}
        observer.observe.return_value = "matching"
        observer.request.return_value = "pre-reap writer exited zombie"
        sent_at = []

        def signal(role, action):
            if action == "term":
                sent_at.append(clock.value)
            if action == "kill":
                self.assertGreaterEqual(clock.value - sent_at[0], 2)
            return "signal sent"

        observer.signal.side_effect = signal
        subject.wait_state = mock.Mock(return_value="dead")
        subject.signal_role("writer", resistant=True)
        self.assertEqual(observer.signal.call_args_list,
                         [mock.call("writer", "term"), mock.call("writer", "kill")])
        self.assertGreaterEqual(clock.value - sent_at[0], 2)
        self.assertGreaterEqual(observer.observe.call_count, 3)
        audit.write.assert_any_call("signal-result", role="writer", action="term",
                                    result="signal sent")

    def test_late_term_reply_preserves_without_kill(self):
        clock = Clock()
        subject, observer, _, _, _ = self.rehearsal(deadline=10, clock=clock)
        subject.waits = {"fake": 0}
        observer.observe.return_value = "matching"
        observer.request.return_value = "pre-reap writer exited zombie"

        def delayed(*_):
            clock.value = 10.1
            return "signal sent"

        observer.signal.side_effect = delayed
        with self.assertRaisesRegex(CustodyError, "reply unknown or late"):
            subject.signal_role("writer", resistant=True)
        observer.signal.assert_called_once_with("writer", "term")

    def test_exhausted_two_second_hold_never_sends_kill(self):
        clock = Clock()
        subject, observer, _, _, _ = self.rehearsal(deadline=1.5, clock=clock)
        subject.waits = {"fake": 0}
        observer.observe.return_value = "matching"
        observer.request.return_value = "pre-reap writer exited zombie"
        observer.signal.return_value = "signal sent"
        with self.assertRaisesRegex(CustodyError, "recovery request budget"):
            subject.signal_role("writer", resistant=True)
        self.assertGreaterEqual(clock.value, 1.5)
        observer.signal.assert_called_once_with("writer", "term")

    def test_hold_observation_crossing_two_seconds_skips_sleep_and_rechecks_before_kill(self):
        clock = Clock()
        subject, observer, _, _, _ = self.rehearsal(clock=clock)
        subject.waits = {"fake": 0}
        observations, signals, sleeps = [], [], []

        def observe(role):
            observations.append(clock.value)
            if len(observations) > 1 and clock.value >= 1.8:
                clock.value = 2.1
            return "matching"

        def sleep(seconds):
            self.assertGreater(seconds, 0, "hold must not request a negative sleep")
            sleeps.append(seconds)
            clock.sleep(seconds)

        def signal(role, action):
            signals.append((action, clock.value))
            return "signal sent"

        observer.observe.side_effect = observe
        observer.signal.side_effect = signal
        subject.sleep = sleep
        subject.wait_state = mock.Mock(return_value="dead")
        observer.request.return_value = "pre-reap writer exited zombie"
        self.assertEqual(subject.signal_role("writer", resistant=True), "exited")
        self.assertEqual([action for action, _ in signals], ["term", "kill"])
        self.assertGreaterEqual(signals[1][1] - signals[0][1], 2)
        self.assertEqual(observations[-1], signals[1][1])
        self.assertTrue(all(value > 0 for value in sleeps))

    def test_owner_wait_is_an_actual_handle_result_and_dead_observation(self):
        subject, observer, owner, audit, _ = self.rehearsal()
        owner.wait.return_value = 0
        observer.observe.return_value = "dead"
        subject.owner_wait(0)
        owner.wait.assert_called_once()
        observer.observe.assert_called_once_with("owner")
        audit.write.assert_any_call("guardian-owned-actual-owner-wait", code=0)
        owner.wait.return_value = -9
        with self.assertRaisesRegex(CustodyError, "owner wait differs"):
            subject.owner_wait(0)

    def test_owner_wait_frame_rejects_guessed_or_changed_child_status(self):
        subject, _, owner, _, _ = self.rehearsal()
        subject.waits = {"fake": 0}
        owner.command.return_value = {
            "nonce": owner.nonce, "event": "waits", "action": "reap-writer",
            "waits": {"fake": 0, "writer": -15},
        }
        self.assertEqual(subject.owner_command("reap-writer"),
                         {"fake": 0, "writer": -15})
        owner.command.return_value["waits"]["fake"] = 73
        with self.assertRaisesRegex(CustodyError, "actual wait frame differs"):
            subject.owner_command("finish")

    def test_case_c_and_d_accept_only_exact_policy_refusal_with_valid_census(self):
        for target, states in (
                ("owner", {"fake": "dead", "writer": "dead", "owner": "matching"}),
                ("writer", {"fake": "dead", "writer": "matching", "owner": "dead"})):
            with self.subTest(target=target):
                observer = mock.Mock()
                observer.observe.side_effect = lambda role, states=states: states[role]
                observer.request.return_value = ExactRefusal()
                census = mock.Mock()
                subject, _, _, audit, _ = self.rehearsal(
                    observer=observer, census=census)
                subject.refusal(target)
                census.assert_called_once_with(target, mock.ANY)
                observer.request.assert_called_once_with(
                    f"signal {target} term", timeout=mock.ANY, exact_refusal=True)
                audit.write.assert_any_call("exact-refusal", role=target,
                                            observer_reason_reported=False,
                                            blocker_proven=False)

    def test_transport_and_nonexact_refusal_do_not_count_as_policy_refusal(self):
        for result in (CustodyError("helper refused pending-helper 8"),
                       CustodyError("observer timeout"), "refused pending-helper 8"):
            observer = mock.Mock()
            observer.observe.side_effect = lambda role: {
                "fake": "dead", "writer": "dead", "owner": "matching"}[role]
            observer.request.side_effect = result if isinstance(result, Exception) else None
            if not isinstance(result, Exception):
                observer.request.return_value = result
            subject, _, _, audit, _ = self.rehearsal(
                observer=observer, census=mock.Mock())
            if isinstance(result, Exception):
                with self.assertRaises(CustodyError):
                    subject.refusal("owner")
            else:
                with self.assertRaisesRegex(CustodyError, "exact policy refusal"):
                    subject.refusal("owner")
            self.assertFalse(any(call.args[0] == "exact-refusal"
                                 for call in audit.write.call_args_list))

    def test_refusal_requires_case_specific_preconditions_before_request(self):
        observer = mock.Mock()
        observer.observe.side_effect = lambda role: {
            "fake": "dead", "writer": "matching", "owner": "matching"}[role]
        subject, _, _, _, _ = self.rehearsal(observer=observer, census=mock.Mock())
        with self.assertRaisesRegex(CustodyError, "preconditions differ"):
            subject.refusal("owner")
        observer.request.assert_not_called()

    def test_refusal_raw_signal_reply_is_preserved_and_never_retried(self):
        observer = mock.Mock()
        observer.observe.side_effect = lambda role: {
            "fake": "dead", "writer": "dead", "owner": "matching"}[role]
        observer.request.return_value = "signal sent"
        subject, _, _, audit, _ = self.rehearsal(observer=observer, census=mock.Mock())
        with self.assertRaisesRegex(CustodyError, "exact policy refusal"):
            subject.refusal("owner")
        observer.request.assert_called_once_with(
            "signal owner term", timeout=mock.ANY, exact_refusal=True)
        audit.write.assert_any_call("refusal-raw", role="owner", action="term",
                                    reply={"type": "builtins.str", "value": "signal sent"})
        audit.write.assert_any_call("unexpected-signal-sent", role="owner", action="term",
                                    source="refusal-probe")

    def test_refusal_transport_error_is_audited_without_retry(self):
        observer = mock.Mock()
        observer.observe.side_effect = lambda role: {
            "fake": "dead", "writer": "dead", "owner": "matching"}[role]
        observer.request.side_effect = CustodyError("framing EOF")
        subject, _, _, audit, _ = self.rehearsal(observer=observer, census=mock.Mock())
        with self.assertRaisesRegex(CustodyError, "framing EOF"):
            subject.refusal("owner")
        observer.request.assert_called_once()
        audit.write.assert_any_call("refusal-error", role="owner", action="term",
                                    error_type="CustodyError", error="framing EOF")
        self.assertFalse(any(call.args[0] == "unexpected-signal-sent"
                             for call in audit.write.call_args_list))

    def test_unknown_or_replaced_role_identity_cannot_be_observed_as_settled(self):
        subject, observer, _, _, _ = self.rehearsal()
        observer.phase_deadline = 50
        observer.observe.return_value = "changed"
        with self.assertRaisesRegex(CustodyError, "unknown or changed original identity"):
            subject.observe("writer")
        observer.signal.assert_not_called()


if __name__ == "__main__":
    unittest.main()
