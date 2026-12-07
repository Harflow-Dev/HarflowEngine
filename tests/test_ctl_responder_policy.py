"""The responding_server comparison rules reject what they must and replace only valid identities.

Two consumers share `bytes_support.responder_problem`: the fixture byte comparison (`responder`) and
the sandbox file-access normaliser (`normalised`). These tests run no binary.
"""

import unittest

import bytes_support as policy
from test_ctl_sandbox_file_access import RESPONDER, normalised

GOOD = {"pid": 4243, "start_time": "2026-10-15T00:00:00.000123+00:00"}
FIXTURE = {"pid": 4242, "start_time": "fixture"}
PATH = ("task", "responding_server")
BAD_VALUES = {
    "missing member": {"pid": 4243},
    "extra member": {**GOOD, "extra": 1},
    "bool pid": {**GOOD, "pid": True},
    "string pid": {**GOOD, "pid": "4243"},
    "float pid": {**GOOD, "pid": 4243.0},
    "pid below range": {**GOOD, "pid": 1},
    "pid above range": {**GOOD, "pid": 2**31},
    "non-string start": {**GOOD, "start_time": 5},
    "malformed start": {**GOOD, "start_time": "yesterday"},
    "non-UTC start": {**GOOD, "start_time": "2026-10-15T00:00:00.000123+02:00"},
    "trailing newline": {**GOOD, "start_time": GOOD["start_time"] + "\n"},
    "impossible date": {**GOOD, "start_time": "2026-02-30T00:00:00.000123+00:00"},
    "impossible time": {**GOOD, "start_time": "2026-10-15T25:00:00.000123+00:00"},
    "missing fraction": {**GOOD, "start_time": "2026-10-15T00:00:00+00:00"},
    "not an object": [4243, GOOD["start_time"]],
}


def apply(document, expected):
    rule = policy.responder(PATH)
    rule(unittest.TestCase(), document, expected)


class ResponderRuleTests(unittest.TestCase):
    def test_a_valid_identity_is_replaced_by_the_fixtures(self):
        document = {"task": {"responding_server": dict(GOOD), "other": 1}}
        apply(document, {"task": {"responding_server": FIXTURE, "other": 1}})
        self.assertEqual(document["task"]["responding_server"], FIXTURE)
        self.assertEqual(document["task"]["other"], 1)

    def test_null_matches_only_a_null_fixture_value(self):
        document = {"task": {"responding_server": None}}
        apply(document, {"task": {"responding_server": None}})
        self.assertIsNone(document["task"]["responding_server"])
        with self.assertRaises(AssertionError):
            apply({"task": {"responding_server": None}}, {"task": {"responding_server": FIXTURE}})
        with self.assertRaises(AssertionError):
            apply({"task": {"responding_server": dict(GOOD)}}, {"task": {"responding_server": None}})

    def test_a_missing_key_is_not_null(self):
        with self.assertRaises(AssertionError):
            apply({"task": {}}, {"task": {"responding_server": None}})
        with self.assertRaises(AssertionError):
            apply({"task": {}}, {"task": {"responding_server": FIXTURE}})

    def test_every_malformed_identity_fails(self):
        for name, value in BAD_VALUES.items():
            with self.subTest(case=name):
                self.assertIsNotNone(policy.responder_problem(value))
                with self.assertRaises(AssertionError):
                    apply({"task": {"responding_server": value}}, {"task": {"responding_server": FIXTURE}})

    def test_an_unrelated_difference_still_fails_the_comparison(self):
        document = {"task": {"responding_server": dict(GOOD), "mode": "owner"}}
        expected = {"task": {"responding_server": FIXTURE, "mode": "unknown"}}
        apply(document, expected)
        self.assertNotEqual(policy.canonical(document), policy.canonical(expected))


class SandboxNormaliserTests(unittest.TestCase):
    def test_identities_become_one_marker_at_every_level(self):
        other = {**GOOD, "pid": 99}
        one = normalised({"observed_at": "a", "tasks": [{"responding_server": GOOD, "id": 1}]})
        two = normalised({"observed_at": "b", "tasks": [{"responding_server": other, "id": 1}]})
        self.assertEqual(one, two)
        self.assertEqual(one["tasks"][0]["responding_server"], RESPONDER)

    def test_null_and_missing_stay_distinct_from_each_other_and_from_an_identity(self):
        present = normalised({"responding_server": GOOD})
        null = normalised({"responding_server": None})
        missing = normalised({})
        self.assertEqual(len({repr(present), repr(null), repr(missing)}), 3)

    def test_every_malformed_identity_raises(self):
        for name, value in BAD_VALUES.items():
            with self.subTest(case=name):
                with self.assertRaises(AssertionError):
                    normalised({"tasks": [{"responding_server": value}]})

    def test_an_unrelated_field_difference_is_kept(self):
        one = normalised({"responding_server": GOOD, "status": "running"})
        two = normalised({"responding_server": GOOD, "status": "failed"})
        self.assertNotEqual(one, two)


if __name__ == "__main__":
    unittest.main()
