"""Bounded mocked observer protocol and deterministic registration sampling."""
import unittest
from unittest import mock

from d16_runtime import observer as observer_module
from d16_runtime import recovery_host, registration
from d16_runtime.observer import Observer
from d16_runtime.policy import CustodyError


BOOT = "12345678-1234-4234-8234-123456789abc"


class Clock:
    def __init__(self):
        self.now = 0.0
        self.sleeps = []

    def sleep(self, duration):
        self.sleeps.append(duration)
        self.now += duration


def observer_without_launch(observer_type=Observer):
    value = observer_type.__new__(observer_type)
    value.deadline = 20.0
    value.phase_deadline = 20.0
    value.output_bytes = 0
    value.requests = 0
    value.pending_helpers = set()
    value.child = mock.Mock()
    return value


class RecoveryObserverTests(unittest.TestCase):
    def test_pre_reap_requests_share_five_hz_deadline_gate(self):
        clock = Clock()
        value = observer_without_launch(recovery_host.RecoveryObserver)
        value.clock, value.sleep, value.next_sample_at = lambda: clock.now, clock.sleep, None
        value.phase_deadline = 1.0
        commands = []

        def request(_self, command, _timeout=2, *, exact_refusal=False):
            commands.append(command)
            return 'pre-reap writer pending live'

        with mock.patch.object(Observer, 'request', autospec=True, side_effect=request):
            value.request('pre-reap writer')
            value.request('pre-reap writer')
        self.assertEqual(commands, ['pre-reap writer', 'pre-reap writer'])
        self.assertEqual(clock.sleeps, [.2])
        self.assertAlmostEqual(value.next_sample_at, .4)

    def test_unrelated_records_cannot_consume_past_recovery_output_cap(self):
        value = observer_without_launch()
        value.output_cap = 20
        reads = []

        def unrelated(_stream, _deadline, cap):
            reads.append(cap)
            record = b"no marker"
            if len(record) > cap:
                raise CustodyError("record cap")
            return record

        with mock.patch.object(observer_module.time, "monotonic", return_value=1), \
             mock.patch.object(observer_module.os, "set_blocking"), \
             mock.patch.object(observer_module.os, "write", return_value=11), \
             mock.patch.object(observer_module, "read_record", side_effect=unrelated):
            with self.assertRaisesRegex(CustodyError, "helper total output cap"):
                Observer.request(value, "sample 800")
        self.assertEqual(reads, [19, 9])
        self.assertEqual(value.output_bytes, 20)
        self.assertLessEqual(value.output_bytes, value.output_cap)

    def test_close_tail_reads_only_remaining_case_output_budget(self):
        for remaining in (0, 3):
            with self.subTest(remaining=remaining):
                value = observer_without_launch()
                value.output_cap = 256 * 1024
                value.output_bytes = value.output_cap - remaining
                value.child.wait.return_value = 1
                reads = []

                def read(_fd, size):
                    reads.append(size)
                    return b"x" * size

                with mock.patch.object(observer_module.os, "set_blocking"), \
                     mock.patch.object(observer_module.os, "read", side_effect=read):
                    with self.assertRaisesRegex(CustodyError, "helper failed"):
                        value.close()
                self.assertEqual(reads, [] if remaining == 0 else [3])
                self.assertLessEqual(value.output_bytes, value.output_cap)

    def test_partial_raw_read_latches_uncertainty_and_blocks_requests_and_close_tail(self):
        value = observer_without_launch()
        value.output_cap = 256 * 1024
        value.output_accounting_uncertain = False
        value.child.wait.return_value = 1
        read = mock.Mock(side_effect=CustodyError("partial record after raw bytes"))
        with mock.patch.object(observer_module.time, "monotonic", return_value=1), \
             mock.patch.object(observer_module.os, "set_blocking") as set_blocking, \
             mock.patch.object(observer_module.os, "write", side_effect=lambda _fd, data: len(data)) as write, \
             mock.patch.object(observer_module.os, "read") as diagnostic_read, \
             mock.patch.object(observer_module, "read_record", read):
            with self.assertRaisesRegex(CustodyError, "raw read failed"):
                value.request("sample 800")
            self.assertTrue(value.output_accounting_uncertain)
            with self.assertRaisesRegex(CustodyError, "accounting uncertain"):
                value.request("observe writer")
            self.assertEqual(read.call_count, 1)
            self.assertEqual(write.call_count, 1)
            with self.assertRaisesRegex(CustodyError, "raw read accounting uncertain"):
                value.close()
        diagnostic_read.assert_not_called()
        # No unframed bytes were assigned to a complete-record byte count.
        self.assertEqual(value.output_bytes, 0)
        self.assertEqual(set_blocking.call_count, 1)

    def test_registration_sampling_is_rate_limited_and_stops_at_phase_deadline(self):
        clock = Clock()
        value = observer_without_launch(recovery_host.RecoveryObserver)
        value.clock, value.sleep, value.next_sample_at = lambda: clock.now, clock.sleep, None
        value.phase_deadline = .55
        request_times = []
        result = {}

        class CommandFactory:
            def __init__(self, argv, _env, **_options):
                self.argv = argv

            def wait(self):
                pid = int(self.argv[-1])
                return 0, f"/python __task-owner {pid}\n".encode(), b""

        def base_request(_self, command, _timeout=2, *, exact_refusal=False):
            request_times.append((command, clock.now))
            pid = int(command.split()[1])
            return f"sample {pid} 100 7 {BOOT} 1 800 800 0 2f73637261746368"

        with mock.patch.object(Observer, "request", autospec=True, side_effect=base_request):
            before = value.sample(800)
            self.assertEqual(before["path"], "/scratch")
            registration.argv(value, before, ["/python", "__task-owner", "800"],
                              .55, CommandFactory)
            with self.assertRaisesRegex(CustodyError, "sampling rate deadline"):
                registration.argv(value, before, ["/python", "__task-owner", "800"],
                                  .55, CommandFactory)

        self.assertEqual([at for _, at in request_times], [0.0, .2, .4])
        self.assertTrue(all(later - earlier >= .2
                            for (_, earlier), (_, later)
                            in zip(request_times, request_times[1:])))
        self.assertAlmostEqual(sum(clock.sleeps), .4)
        self.assertEqual(len(request_times), 3)
        self.assertAlmostEqual(value.next_sample_at, .6)


if __name__ == "__main__":
    unittest.main()
