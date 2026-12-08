"""Stored integers that a float-typed parser misreads print as python3 3.13.5 prints them.

The oracle is Python's own `json`: an integer token above `2**64 - 1`, below `-2**63`, or `-0` is an
exact `int` there, and `json.dumps(json.loads(out))` must reproduce the document byte for byte. The
stored bodies are rewritten through SQL because the seed tool stores such values as floats. The
expectedFailure tests pin separate, known defects: header and status blobs, non-finite numbers, and
integers the interface layer cannot parse at all (309 digits or more beyond the float range).
"""

import json
import unittest

import seed_support as seeds
from feeds_support import FeedsCase
from seed_support import A

STAMP = "2026-01-10T10:00:00+00:00"
LITERALS = (
    str(10 ** 30), str(-10 ** 30), "-0", "0", "18446744073709551615", "18446744073709551616",
    "-9223372036854775808", "-9223372036854775809", "-0.0", "1e16", "1.5",
)
INTEGERS = tuple(item for item in LITERALS if "." not in item and "e" not in item)


def dumps(document, indent=None):
    return json.dumps(document, sort_keys=True, indent=indent) + "\n"


class BigCase(FeedsCase):
    def setUp(self):
        super().setUp()
        self.init(seeds.task(A))

    def store(self, seq, kind, fields, token, replacement):
        """Append an event whose body holds `token` once, then store `replacement` in its place."""
        self.seed("append_event", {"task_id": A, **seeds.event(seq, kind, STAMP, **fields)})
        raw = self.reading("SELECT body FROM event_records WHERE task=? AND seq=?", (A, seq))[0][0]
        text = json.dumps(json.loads(raw))
        self.assertEqual(text.count(token), 1, text)
        self.sql("UPDATE event_records SET body=? WHERE task=? AND seq=?", (text.replace(token, replacement).encode(), A, seq))

    def events(self, *args):
        done = self.read("task-events", A, "--json", *args)
        self.assertEqual((done.returncode, done.stderr), (0, ""), done.stdout[:300])
        self.assertEqual(done.stdout, dumps(json.loads(done.stdout)))
        return done.stdout, json.loads(done.stdout)["result"]


class EventBodyTests(BigCase):
    def test_each_literal_prints_as_python_prints_it(self):
        for seq, literal in enumerate(LITERALS):
            self.store(seq, "tool_call", {"call_id": f"c{seq}", "name": "Read", "input": {"big": 0, "i": seq}}, '"big": 0', '"big": ' + literal)
        out, result = self.events("--from", "oldest")
        self.assertEqual(len(result["events"]), len(LITERALS))
        for seq, literal in enumerate(LITERALS):
            with self.subTest(literal=literal):
                self.assertIn('"input": {"big": %s, "i": %d}' % (json.dumps(json.loads(literal)), seq), out)

    def test_a_negative_big_integer_keeps_its_sign_and_digits(self):
        self.store(0, "tool_call", {"call_id": "c", "name": "Read", "input": {"big": 0}}, '"big": 0', '"big": ' + str(-10 ** 30))
        out, _ = self.events()
        self.assertIn('"big": -1000000000000000000000000000000', out)

    def test_negative_zero_prints_as_zero_and_a_float_keeps_its_spelling(self):
        self.store(0, "tool_call", {"call_id": "c", "name": "Read", "input": {"a": 0, "b": 0, "c": 0}}, '"a": 0, "b": 0, "c": 0', '"a": -0, "b": -0.0, "c": 1e16')
        out, _ = self.events()
        self.assertIn('"input": {"a": 0, "b": -0.0, "c": 1e+16}', out)

    def test_integers_inside_lists_and_nested_objects_are_exact(self):
        self.store(0, "tool_call", {"call_id": "c", "name": "Read", "input": {"l": [0, {"m": 0}]}}, '[0, {"m": 0}]', f"[{10 ** 30}, {{\"m\": -{10 ** 31}}}]")
        out, result = self.events()
        self.assertIn(f'"l": [{10 ** 30}, {{"m": -{10 ** 31}}}]', out)
        self.assertEqual(result["events"][0]["input"]["l"], [10 ** 30, {"m": -10 ** 31}])

    def test_a_float_beside_a_big_integer_keeps_python_float_spelling(self):
        self.store(0, "tool_call", {"call_id": "c", "name": "Read", "input": {"x": 0, "y": 0}}, '"x": 0, "y": 0', f'"x": {10 ** 30}, "y": 0.1')
        out, _ = self.events()
        self.assertIn(f'"input": {{"x": {10 ** 30}, "y": 0.1}}', out)


class BriefTests(BigCase):
    def lines(self, literal):
        fields = {"tool": "t", "command": 0, "path": "/p"}
        self.store(0, "tool_call", fields, '"command": 0', '"command": ' + literal)
        pretty = self.read("status", A, "--brief")
        self.assertEqual(pretty.returncode, 0, pretty.stderr)
        bare = json.loads(pretty.stdout)
        self.assertEqual(pretty.stdout, dumps(bare, indent=2))
        compact = self.good("status", A, "--brief")["task"]["recent_activity"]
        self.assertEqual(bare["recent_activity"], compact)
        return compact

    def test_a_negative_zero_command_falls_through_to_the_path(self):
        self.assertEqual(self.lines("-0"), ["tool  t  /p"])


def _brief_test(literal):
    def test(self):
        value = json.loads(literal)
        self.assertEqual(self.lines(literal), ["tool  t  " + (str(value) if value else "/p")])
    return test


for _literal in INTEGERS:
    _name = "test_a_recent_line_prints_the_exact_integer_%s_in_both_forms" % _literal.replace("-", "minus_")
    setattr(BriefTests, _name, _brief_test(_literal))


class PrettyTests(BigCase):
    """Without `--json` the history reads are refused; the pretty writer is reached by statistics."""

    def test_task_events_without_json_is_a_usage_error_that_prints_nothing(self):
        self.store(0, "tool_call", {"call_id": "c", "name": "Read", "input": {"big": 0}}, '"big": 0', '"big": ' + str(10 ** 30))
        done = self.read("task-events", A)
        self.assertEqual((done.returncode, done.stdout), (2, ""))
        self.assertIn("task-events requires --json", done.stderr)

    def test_a_retention_integer_beyond_64_bits_prints_exactly_without_json(self):
        env = {"HARFLOW_RETENTION_DAYS": str(10 ** 30)}
        args = ("statistics-page", "--since", "2026-01-01T00:00:00Z", "--before", "2027-01-01T00:00:00Z")
        pretty, compact = self.read(*args, env=env), self.read(*args, "--json", env=env)
        for done in (pretty, compact):
            self.assertEqual((done.returncode, done.stderr), (0, ""), done.stdout[:300])
        bare = json.loads(pretty.stdout)
        self.assertEqual(bare["retention"], {"state": "days", "days": 10 ** 30})
        self.assertEqual(pretty.stdout, dumps(bare, indent=2))
        enveloped = json.loads(compact.stdout)["result"]
        for document in (bare, enveloped):
            del document["observed_at"]  # the clock of each run
        self.assertEqual(enveloped, bare)
        self.assertIn('"days": %d,\n' % 10 ** 30, pretty.stdout)


class HeaderDefectTests(BigCase):
    @unittest.expectedFailure
    def test_a_header_integer_beyond_64_bits_keeps_its_digits_in_status(self):
        # Pinned defect: header and status blobs are still read with float-typed integers.
        header = json.loads(self.reading("SELECT header FROM task_headers", ())[0][0])
        header["max_turns"] = 10 ** 30
        self.sql("UPDATE task_headers SET header=?", (json.dumps(header).encode(),))
        done = self.read("status", A, "--json")
        self.assertEqual(done.returncode, 0, done.stdout[:300])
        self.assertIn('"max_turns": 1000000000000000000000000000000', done.stdout)


class UnparsedBodyDefectTests(BigCase):
    def put(self, literal):
        fields = {"call_id": "c", "name": "Read", "input": {"big": 0}}
        self.store(0, "tool_call", fields, '"big": 0', '"big": ' + literal)
        return self.read("task-events", A, "--json")

    @unittest.expectedFailure
    def test_a_stored_nan_prints_as_nan(self):
        # Pinned defect: Python writes NaN (allow_nan) and prints it; the body is rejected here.
        self.assertIn('"big": NaN', self.put("NaN").stdout)

    @unittest.expectedFailure
    def test_a_stored_overflowing_float_prints_as_infinity(self):
        self.assertIn('"big": Infinity', self.put("1E400").stdout)

    @unittest.expectedFailure
    def test_a_400_digit_integer_prints_exactly(self):
        # Pinned defect: serde cannot parse an integer above the float range; the read is refused.
        digits = "1" + "0" * 399
        self.assertIn('"big": ' + digits, self.put(digits).stdout)

    @unittest.expectedFailure
    def test_a_4301_digit_integer_is_counted_as_a_malformed_line(self):
        # Python's int limit (4300 digits) makes the line malformed, so it is skipped and counted.
        done = self.put("1" + "0" * 4300)
        result = json.loads(done.stdout)["result"]
        self.assertEqual(result["skipped"]["malformed"], 1)
        self.assertEqual(result["events"], [])
