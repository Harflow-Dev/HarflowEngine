"""Restoration phase deadlines and command admission are immutable."""
import unittest
from unittest import mock

from d16_runtime.apfs_budget import Budget, Commands, PHASES
from d16_runtime.policy import CustodyError


class _Clock:
    def __init__(self):
        self.value = 10.0

    def __call__(self):
        return self.value


class ApfsBudgetTests(unittest.TestCase):
    def test_phase_deadline_is_not_restarted_on_reentry(self):
        clock = _Clock()
        budget = Budget(clock=clock, overall=1000)
        deadline = budget.enter('restoration')
        clock.value += 5
        with self.assertRaisesRegex(CustodyError, 'phase repeat/reorder'):
            budget.enter('restoration')
        self.assertEqual(budget.phases['restoration'], deadline)
        clock.value = deadline
        with self.assertRaisesRegex(CustodyError, 'immutable phase deadline'):
            budget.check()

    def test_expired_current_phase_cannot_transition(self):
        clock = _Clock()
        budget = Budget(clock=clock, overall=1000)
        deadline = budget.enter('pressure')
        clock.value = deadline
        with self.assertRaisesRegex(CustodyError, 'immutable phase deadline'):
            budget.enter('restoration')

    def test_stop_and_unknown_phase_fail_before_work(self):
        budget = Budget(clock=_Clock(), stop=lambda: True)
        with self.assertRaisesRegex(CustodyError, 'stop/immutable phase deadline'):
            budget.enter('setup')
        with self.assertRaisesRegex(CustodyError, 'unknown APFS phase'):
            Budget(clock=_Clock()).enter('detach')

    def test_command_requires_timeout_and_observation_window(self):
        clock = _Clock()
        budget = Budget(clock=clock, overall=1000)
        deadline = budget.enter('restoration')
        budget.command(deadline - clock.value - 6)
        with self.assertRaisesRegex(CustodyError, 'timeout plus observation'):
            budget.command(deadline - clock.value - 5)

    def test_deadline_is_rechecked_after_durable_intent_before_spawn(self):
        clock = _Clock()
        budget = Budget(clock=clock, overall=50)
        budget.enter('setup')
        spawn = mock.Mock()
        host = Commands(None, {}, budget=budget, popen=spawn, clock=clock)
        journal = host.journal

        def delayed_intent(event, **values):
            journal(event, **values)
            if event == 'intent':
                clock.value = 46

        host.journal = delayed_intent
        with self.assertRaises(CustodyError):
            host.run(['/bin/true'], 30)
        spawn.assert_not_called()

    def test_phase_caps_match_reviewed_policy(self):
        self.assertEqual(PHASES, {
            'setup': 240, 'pressure': 90, 'restoration': 30, 'settlement': 220,
        })


if __name__ == '__main__':
    unittest.main()
