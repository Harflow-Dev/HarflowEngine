"""Pure checkpoint grammar and A/B wait ordering regressions."""
import unittest
from unittest import mock

from d16_runtime.recovery_coordinator import Rehearsal
from d16_runtime.policy import CustodyError


class Clock:
    def __init__(self):
        self.now = 0.0

    def sleep(self, amount):
        self.now += amount


class Audit:
    def __init__(self):
        self.events = []

    def write(self, event, **fields):
        self.events.append((event, fields))


class ReapObserver:
    phase_deadline = 10.0

    def __init__(self, replies):
        self.replies = iter(replies)
        self.commands = []
        self.trace = []

    def signal(self, _role, _action):
        self.trace.append('signal')
        return 'signal sent'

    def observe(self, role):
        self.trace.append(f'observe:{role}')
        return 'dead' if role == 'fake' else 'matching'

    def request(self, command, **_kwargs):
        self.commands.append(command)
        return next(self.replies)


class PreReapTests(unittest.TestCase):
    def make(self, replies):
        clock, audit = Clock(), Audit()
        observer = ReapObserver(replies)
        rehearsal = Rehearsal(observer, object(), audit, 10.0,
                              clock=lambda: clock.now, sleep=clock.sleep)
        return rehearsal, observer, audit, clock

    def test_pending_repeats_until_exact_zombie_and_audits_raw_reply(self):
        rehearsal, observer, audit, clock = self.make([
            'pre-reap writer pending live',
            'pre-reap writer pending transition',
            'pre-reap writer exited zombie',
        ])
        self.assertEqual(rehearsal.pre_reap('writer', 2.0), 'exited')
        self.assertEqual(observer.commands, ['pre-reap writer'] * 3)
        self.assertAlmostEqual(clock.now, .4)
        raw = [fields['reply'] for event, fields in audit.events if event == 'pre-reap-raw']
        self.assertEqual([item['value'] for item in raw], [
            'pre-reap writer pending live', 'pre-reap writer pending transition',
            'pre-reap writer exited zombie'])

    def test_each_a_b_role_signals_then_pre_reap_without_generic_reap_probe(self):
        for role, waits in (('writer', {'fake': 0}),
                            ('owner', {'fake': 0, 'writer': -15})):
            with self.subTest(role=role):
                rehearsal, observer, _, _ = self.make([f'pre-reap {role} exited zombie'])
                rehearsal.waits = waits
                self.assertEqual(rehearsal.signal_role(role), 'exited')
                self.assertEqual(observer.trace, [f'observe:{role}', 'signal'])
                self.assertEqual(observer.commands, [f'pre-reap {role}'])

    def test_unknown_and_malformed_or_wrong_role_replies_preserve(self):
        bad_replies = [
            'pre-reap writer unknown identity',
            'pre-reap writer dead exited',
            'pre-reap owner exited zombie extra',
            'pre-reap  writer exited zombie',
            b'pre-reap writer exited zombie',
        ]
        for reply in bad_replies:
            with self.subTest(reply=reply):
                rehearsal, observer, _, _ = self.make([reply])
                with self.assertRaises(CustodyError):
                    rehearsal.pre_reap('writer', 2.0)
                self.assertEqual(observer.commands, ['pre-reap writer'])
        rehearsal, observer, _, _ = self.make([])
        with self.assertRaisesRegex(CustodyError, 'original role'):
            rehearsal.pre_reap('fake', 2.0)
        self.assertEqual(observer.commands, [])

    def test_pending_never_advances_after_deadline_or_request_cap(self):
        rehearsal, observer, _, clock = self.make(['pre-reap owner pending live'])
        with self.assertRaisesRegex(CustodyError, 'deadline'):
            rehearsal.pre_reap('owner', 0.2)
        self.assertEqual(observer.commands, ['pre-reap owner'])
        self.assertEqual(clock.now, .2)

        rehearsal, observer, _, _ = self.make(['pre-reap owner pending live'] * 3)
        rehearsal.requests = 128
        with self.assertRaisesRegex(CustodyError, 'request budget'):
            rehearsal.pre_reap('owner', 2.0)
        self.assertEqual(observer.commands, [])

    def test_a_b_writer_and_owner_each_pre_reap_before_their_original_wait(self):
        for case, signal_exit in (('A', -15), ('B', -9)):
            with self.subTest(case=case):
                clock, audit = Clock(), Audit()
                trace = []

                class Observer(ReapObserver):
                    writer_reaped = False
                    owner_reaped = False

                    def signal(self, role, action):
                        trace.append(('signal', role, action))
                        return 'signal sent'

                    def request(self, command, **_kwargs):
                        trace.append(('pre-reap', command.split()[1]))
                        return f'pre-reap {command.split()[1]} exited zombie'

                    def observe(self, role):
                        trace.append(('observe', role))
                        if role == 'fake' or (role == 'writer' and self.writer_reaped) \
                                or (role == 'owner' and self.owner_reaped):
                            return 'dead'
                        return 'matching'

                class Owner:
                    nonce = 'nonce'

                    def command(self, action, _deadline):
                        trace.append(('owner-command', action))
                        if action == 'finish-fake':
                            return dict(nonce='nonce', event='waits', action=action,
                                        waits={'fake': 0})
                        if action == 'reap-writer':
                            observer.writer_reaped = True
                            return dict(nonce='nonce', event='waits', action=action,
                                        waits={'fake': 0, 'writer': signal_exit})
                        raise AssertionError(action)

                    def wait(self, _deadline):
                        trace.append(('owner-wait',))
                        observer.owner_reaped = True
                        return signal_exit

                observer = Observer([])
                rehearsal = Rehearsal(observer, Owner(), audit, 40.0,
                                      clock=lambda: clock.now, sleep=clock.sleep)
                rehearsal.run_case(case)
                events = [event for event in trace if event[0] in
                          {'signal', 'pre-reap', 'owner-command', 'owner-wait'}]
                expected = [
                    ('owner-command', 'finish-fake'),
                    ('signal', 'writer', 'term'), ('pre-reap', 'writer'),
                    ('owner-command', 'reap-writer'),
                    ('signal', 'owner', 'term'), ('pre-reap', 'owner'),
                    ('owner-wait',),
                ]
                if case == 'B':
                    expected = [
                        ('owner-command', 'finish-fake'),
                        ('signal', 'writer', 'term'), ('signal', 'writer', 'kill'),
                        ('pre-reap', 'writer'), ('owner-command', 'reap-writer'),
                        ('signal', 'owner', 'term'), ('signal', 'owner', 'kill'),
                        ('pre-reap', 'owner'), ('owner-wait',),
                    ]
                self.assertEqual(events, expected)
                writer_pre = trace.index(('pre-reap', 'writer'))
                writer_wait = trace.index(('owner-command', 'reap-writer'))
                owner_pre = trace.index(('pre-reap', 'owner'))
                owner_wait = trace.index(('owner-wait',))
                self.assertLess(writer_pre, writer_wait)
                self.assertLess(owner_pre, owner_wait)

    def test_c_and_d_cases_do_not_issue_pre_reap_commands(self):
        for case in ('C', 'D'):
            with self.subTest(case=case):
                rehearsal, observer, _, _ = self.make([])
                def owner_command(action, _deadline=None):
                    if action == 'finish-fake':
                        rehearsal.waits = {'fake': 0}
                    elif action == 'finish-writer':
                        rehearsal.waits = {'fake': 0, 'writer': 0}
                    elif action == 'finish':
                        rehearsal.waits = {'fake': 0, 'writer': 0, 'extra': 0}
                    elif action == 'abandon':
                        rehearsal.waits = {'fake': 0}
                    return rehearsal.waits

                with mock.patch.object(rehearsal, 'phase', return_value=2.0), \
                     mock.patch.object(rehearsal, 'owner_command', side_effect=owner_command), \
                     mock.patch.object(rehearsal, 'wait_state'), \
                     mock.patch.object(rehearsal, 'refusal'), \
                     mock.patch.object(rehearsal, 'owner_wait'), \
                     mock.patch.object(rehearsal, 'pre_reap',
                                       side_effect=AssertionError('C/D must not pre-reap')):
                    rehearsal.run_case(case)
                self.assertEqual(observer.commands, [])


if __name__ == '__main__':
    unittest.main()
