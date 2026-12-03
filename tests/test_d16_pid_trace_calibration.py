"""Focused tests for the inert PID-only trace calibration supervisor."""

import json
import time
import unittest
from datetime import datetime
from unittest.mock import patch

from d16_runtime.pid_trace_calibration import Calibration
from d16_runtime.pid_trace_evidence import classify_rows
from d16_runtime.pid_trace_host import Control, Framer, Refusal, fd_bookend, tracer_chain
from d16_runtime.pid_trace_binding import case_paths


TARGET = "/private/tmp/case/target"
MARKER = "/private/tmp/case/marker"
LEASE = "/private/tmp/case/lease"
PID = 456
TRACE_PID = 500
BOOT = "34b11da5-8cfc-4f92-a0c0-ae2720af621a"


class FakeTime:
    def __init__(self):
        self.value = 10.0

    def monotonic(self):
        return self.value

    def wall(self):
        return self.value + 1_765_000_000

    def advance(self, amount=0.01):
        self.value += amount


def stamp(epoch):
    value = datetime.fromtimestamp(epoch).astimezone()
    return value.strftime("%H:%M:%S.") + f"{value.microsecond:06}"


def row(epoch, operation, detail=""):
    return f"{stamp(epoch)}  {operation:<17} {detail} 0.000001 Python.12345\n"


def identity():
    fds = {}
    for name, fd, path in (
        ("A", 3, TARGET), ("B", 4, TARGET), ("C", 5, TARGET), ("L", 6, LEASE),
    ):
        fds[name] = dict(fd=fd, access="r" if name == "C" else "u",
                         path=path, device=16777233, inode=710 if name == "L" else 709)
    return dict(boot=BOOT, pid=PID, uid=503, birth="born-helper",
                path="/usr/bin/python3", alive=True, fds=fds)


class FakeTransport:
    def __init__(self, mode="pass"):
        self.time = FakeTime()
        self.mode = mode
        self.events = []
        self.commands = []
        self.journal_rows = []
        self.helper_started = False
        self.trace_started = False
        self.helper_closed = False
        self.helper_wait = None
        self.trace_wait = None
        self.samples = []
        self.marker_epoch = None
        self.workload_epoch = None
        self.after_identity = None
        self.original_helper = identity()

    def report(self, name, **values):
        return json.dumps(dict(probe=name, **values, wall=self.time.wall(),
                              monotonic=self.time.monotonic()),
                          separators=(",", ":")).encode() + b"\n"

    def start_helper(self):
        self.helper_started = True
        self.events.append(dict(stream="helper_stdout", data=self.report(
            "prepared", pid=PID, control=dict(stdin=0, stdout=1),
            fds=dict(A=3, B=4, C=5, L=6),
        )))
        return dict(pid=PID)

    def start_trace(self, argv):
        self.trace_started = True
        self.trace_argv = argv
        return dict(pid=TRACE_PID)

    def sample(self, stage, deadline):
        self.samples.append(stage)
        helper = identity()
        if stage == "ready" and self.mode == "fd_mismatch":
            helper["fds"]["A"]["inode"] += 1
        if stage in ("after", "settled"):
            helper["fds"]["D"] = dict(helper["fds"]["B"], fd=7)
        absent = [dict(self.chain[-1])]
        if self.mode == "tracer_present" and stage in ("ready", "after", "settled", "retention"):
            absent = []
        sample = dict(helper=helper, chain=[dict(item) for item in self.chain],
                      boot=BOOT, absent=absent, custody_complete=True,
                      helper_absent=self.original_helper if stage == "settled" else None,
                      inventory=dict(
                          target=dict(path=TARGET, device=16777233, inode=709, regular=True),
                          lease=dict(path=LEASE, device=16777233, inode=710, regular=True),
                      ))
        return sample

    @property
    def chain(self):
        return [dict(pid=TRACE_PID, ppid=PID, uid=0, boot=BOOT,
                     birth="born-tracer", alive=True, path="/usr/bin/fs_usage")]

    def command_helper(self, command):
        self.commands.append(command)
        if command == b"arm\n":
            if self.mode != "missing_ready":
                self.marker_epoch = self.time.wall() + 0.001
                self.events.append(dict(stream="trace_stdout", data=row(
                    self.marker_epoch, "open", f"F=8 {MARKER}",
                ).encode()))
        elif command == b"go\n":
            self.workload_epoch = self.time.wall() + 0.001
            if self.mode == "stale_rows":
                self.events.append(dict(stream="trace_stdout", data=b"unparseable\n"))
            else:
                self.events.append(dict(stream="trace_stdout", data=self.workload_rows()))
            self.events.append(dict(stream="helper_stdout", data=self.workload_reports()))
            self.events.extend((
                dict(stream="trace_stdout", eof=True),
                dict(stream="trace_stderr", eof=True),
            ))
            self.trace_wait = 0
        elif command == b"finish\n":
            self.helper_closed = True
            self.events.extend((
                dict(stream="helper_stdout", data=self.report("finished")),
                dict(stream="helper_stdout", eof=True),
                dict(stream="helper_stderr", eof=True),
            ))
            self.helper_wait = 0

    def _time(self, delta):
        return self.workload_epoch + delta

    def workload_rows(self):
        times = [self._time(value) for value in
                 (0.001, 0.002, 0.003, 0.004, 0.005, 0.006, 0.007, 0.008)]
        return "".join((
            row(times[0], "write", "F=3 B=0xc"),
            row(times[1], "write", "F=5 [  9]"),
            row(times[2], "fcntl", "F=3 <FULLFSYNC>"),
            row(times[3], "fcntl", "F=6 <SETLK>"),
            row(times[4], "close", "F=3"),
            row(times[5], "open", f"F=3 {TARGET}"),
            row(times[6], "dup2", "F=4  F=3"),
            row(times[7], "fcntl", "F=4 <DUPFD>"),
        )).encode()

    def workload_reports(self):
        names = ("write", "ebadf", "fullfsync", "setlk", "reopen", "dup2", "dupfd")
        payloads = (dict(fd=3, result=12), dict(fd=5, errno=9),
                    dict(fd=3, result=0), dict(fd=6, result=0),
                    dict(fd=3, result=3), dict(source=4, target=3, result=3),
                    dict(source=4, result=7))
        return b"".join(self.report(name, **value) for name, value in zip(names, payloads))

    def poll(self, deadline):
        self.time.advance()
        if self.events:
            return [self.events.pop(0)]
        self.time.value = max(self.time.value, deadline)
        return []

    def close_helper_input(self):
        self.helper_closed = True
        if self.helper_started:
            self.helper_wait = 0
            self.events.extend((
                dict(stream="helper_stdout", eof=True),
                dict(stream="helper_stderr", eof=True),
            ))
        if self.trace_started:
            self.trace_wait = 0
            self.events.extend((
                dict(stream="trace_stdout", eof=True),
                dict(stream="trace_stderr", eof=True),
            ))

    def journal(self, value):
        self.journal_rows.append(value)

    def waits(self):
        return dict(helper=self.helper_wait, trace=self.trace_wait)

    def pause(self, seconds):
        self.time.advance(seconds)


class CalibrationTests(unittest.TestCase):
    def test_framer_retains_split_lines_and_refuses_incomplete_or_excess(self):
        framer = Framer(byte_cap=32, row_cap=2, line_cap=12)
        self.assertEqual(framer.feed(b"one"), [])
        self.assertEqual(framer.feed(b"\ntwo\n"), ["one", "two"])
        framer.finish()
        self.assertEqual(framer.rows, ["one", "two"])
        self.assertTrue(framer.eof)

        partial = Framer()
        partial.feed(b"whole")
        partial.finish()
        self.assertEqual(partial.failed, "incomplete_line")

        over = Framer(byte_cap=4)
        over.feed(b"12345")
        self.assertEqual(over.failed, "byte_cap")

    def test_control_rejects_duplicate_and_partial_commands(self):
        writes = []
        control = Control(9, writer=lambda fd, raw: writes.append(raw) or len(raw))
        with patch("d16_runtime.pid_trace_host.os.set_blocking"):
            control.send(b"arm\n")
        with self.assertRaises(Refusal):
            control.send(b"arm\n")
        self.assertEqual(writes, [b"arm\n"])

        partial = Control(9, writer=lambda fd, raw: 1)
        with patch("d16_runtime.pid_trace_host.os.set_blocking"):
            with self.assertRaises(Refusal):
                partial.send(b"arm\n")
        with self.assertRaises(Refusal):
            partial.send(b"finish\n")

    def test_fd_bookend_requires_same_registered_files_and_access(self):
        original = identity()
        self.assertTrue(fd_bookend(original, identity(), ("A", "B", "C", "L")))
        changed = identity()
        changed["fds"]["A"]["inode"] += 1
        self.assertFalse(fd_bookend(original, changed, ("A", "B", "C", "L")))
        wrong_mode = identity()
        wrong_mode["fds"]["C"]["access"] = "u"
        self.assertFalse(fd_bookend(original, wrong_mode, ("A", "B", "C", "L")))

    def test_tracer_chain_requires_one_connected_root_tool_on_same_boot(self):
        chain = [dict(pid=10, ppid=1, uid=0, boot=BOOT, birth="sudo",
                      alive=True, path="/usr/bin/sudo"),
                 dict(pid=20, ppid=10, uid=0, boot=BOOT, birth="trace",
                      alive=True, path="/usr/bin/fs_usage")]
        self.assertEqual(tracer_chain(chain, 10, BOOT), chain[-1])
        self.assertIsNone(tracer_chain(chain + [dict(chain[-1])], 10, BOOT))
        changed = [dict(chain[0]), dict(chain[1], boot="other")]
        self.assertIsNone(tracer_chain(changed, 10, BOOT))

    def test_happy_path_has_one_ordered_gate_and_distinct_settlement(self):
        transport = FakeTransport()
        clock = transport.time
        result = Calibration(transport, clock=clock.monotonic, wall=clock.wall).run(
            target=TARGET, marker=MARKER, lease=LEASE,
        )
        self.assertEqual(result["verdict"], "pass")
        self.assertEqual(result["feasibility"]["status"], "pass")
        self.assertEqual(result["settlement"]["direct_waits"], dict(helper=0, trace=0))
        self.assertEqual(transport.commands, [b"arm\n", b"go\n", b"finish\n"])
        self.assertLessEqual(transport.commands.count(b"go\n"), 1)
        self.assertEqual(transport.samples, ["before", "ready", "after", "settled"])

    def test_readiness_or_bookend_mismatch_never_releases_workload(self):
        for mode in ("missing_ready", "fd_mismatch"):
            with self.subTest(mode=mode):
                transport = FakeTransport(mode)
                clock = transport.time
                calibration = Calibration(transport, clock=clock.monotonic, wall=clock.wall)
                calibration.paths = case_paths(TARGET, MARKER, LEASE)
                calibration.prepare(MARKER)
                with self.assertRaises(Refusal):
                    calibration.release(MARKER)
                self.assertNotIn(b"go\n", transport.commands)
                self.assertEqual(transport.waits(), dict(helper=None, trace=None))

    def test_unparseable_trace_rows_fail_feasibility_without_losing_waits(self):
        transport = FakeTransport("stale_rows")
        clock = transport.time
        result = Calibration(transport, clock=clock.monotonic, wall=clock.wall).run(
            target=TARGET, marker=MARKER, lease=LEASE,
        )
        self.assertEqual(result["verdict"], "fail")
        self.assertEqual(result["settlement"]["direct_waits"], dict(helper=0, trace=0))

    def test_unknown_tracer_presence_keeps_settlement_unresolved(self):
        transport = FakeTransport("tracer_present")
        clock = transport.time
        calibration = Calibration(transport, clock=clock.monotonic, wall=clock.wall)
        calibration.paths = case_paths(TARGET, MARKER, LEASE)
        calibration.prepare(MARKER)
        calibration.release(MARKER)
        calibration.collect()
        with self.assertRaises(Refusal):
            calibration.finish()

    def test_operation_classifier_distinguishes_all_discriminators(self):
        sample = FakeTransport()
        sample.marker_epoch = sample.time.wall() + 0.1
        sample.workload_epoch = sample.marker_epoch + 0.05
        ready = row(sample.marker_epoch, "open", f"F=8 {MARKER}")
        rows = [ready.rstrip()]
        rows.extend(line.rstrip() for line in sample.workload_rows().decode().splitlines())
        fds = dict(A=3, B=4, C=5, L=6)
        result = classify_rows(rows, fds, TARGET, MARKER,
                               go_wall=sample.workload_epoch,
                               end_wall=sample.workload_epoch + 2,
                               ready_index=0)
        self.assertEqual(result["feasibility"]["status"], "pass")
        self.assertEqual(
            {name for name, value in result["operations"].items() if value["status"] == "visible"},
            {"ready", "write", "ebadf", "fullfsync", "setlk", "close", "reopen", "dup2", "dupfd"},
        )


if __name__ == "__main__":
    unittest.main()
