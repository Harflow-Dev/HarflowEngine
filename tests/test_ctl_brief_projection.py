"""Black-box tests of the `outcome` and `failure_diagnostic` projections of `status --brief`
against values computed by brief_status() of the reference (see brief_expected.py)."""

import json
import sqlite3
import unittest

import seed_support as seeds
from brief_expected import CASES
from history_support import HistoryCase
from seed_support import A


class BriefCase(HistoryCase):
    pristine = None

    def brief_of(self, payload):
        """The brief task of a status blob that is the pristine one plus `payload`: nothing an
        earlier call or subTest stored is kept."""
        if not getattr(self, "seeded", False):
            self.world(seeds.task(A))
            self.seeded = True
            db = sqlite3.connect(self.state + "/store.sqlite3")
            try:
                self.pristine = json.loads(db.execute("SELECT status FROM task_headers WHERE id=?", (A,)).fetchone()[0])
            finally:
                db.close()
        status = {**self.pristine, **payload}
        self.sql("UPDATE task_headers SET status=? WHERE id=?", (json.dumps(status, ensure_ascii=False).encode(), A))
        return self.good("status", A, "--brief")["task"]


class ProjectionTests(BriefCase):
    def brief(self, case):
        return self.brief_of(CASES[case]["payload"])

    def check(self, case, expected_outcome=None, expected_diagnostic=None):
        task = self.brief(case)
        expected = CASES[case]
        self.assertEqual(task.get("outcome"), expected["outcome"] if expected_outcome is None else expected_outcome)
        self.assertEqual(task.get("failure_diagnostic"),
                         expected["failure_diagnostic"] if expected_diagnostic is None else expected_diagnostic)
        self.assertEqual(task["truncated_fields"], expected["truncated_fields"])
        return task

    def test_the_compact_rules_match_the_reference(self):
        self.check("compact")

    def test_a_small_outcome_still_gains_the_attribution_and_the_flag(self):
        self.check("small")

    def test_an_existing_truncation_flag_is_kept(self):
        self.check("flag")

    def test_a_number_diagnostic_is_written_as_text_and_both_are_reported_cut(self):
        task = self.brief("scalars")
        self.assertEqual(task["failure_diagnostic"], CASES["scalars"]["failure_diagnostic"])
        self.assertEqual(len(task["outcome"].encode()), 160)
        self.assertEqual(task["truncated_fields"], CASES["scalars"]["truncated_fields"])

    def test_a_string_outcome_is_cut_without_quotes_as_the_reference_does(self):
        """The reference takes `str()` of a non-object, which for a string is the string itself,
        so the text gains no quotation marks."""
        self.check("scalars")

    def test_a_task_without_either_has_neither_key(self):
        self.world(seeds.task(A))
        task = self.good("status", A, "--brief")["task"]
        self.assertNotIn("outcome", task)
        self.assertNotIn("failure_diagnostic", task)
        self.assertEqual(task["truncated_fields"], [])

    def test_the_full_status_keeps_the_stored_values_whole(self):
        self.brief("compact")
        full = self.good("status", A)["task"]
        self.assertEqual(full["outcome"], CASES["compact"]["payload"]["outcome"])
        self.assertNotIn("attribution", full["outcome"])

    def test_members_are_kept_in_sorted_order_where_the_reference_keeps_insertion_order(self):
        """Known difference: a stored object is read into a sorted map, so the four members kept
        are the alphabetically first four. The reference keeps the first four inserted."""
        task = self.brief("unsorted")
        self.assertEqual(task["outcome"]["local_upstream"], {"v": 5, "w": 4, "x": 3, "y": 2})
        self.assertEqual(CASES["unsorted"]["outcome"]["local_upstream"], {"z": 1, "y": 2, "x": 3, "w": 4})
        self.assertEqual(task["truncated_fields"], CASES["unsorted"]["truncated_fields"])

    def test_a_list_diagnostic_is_cut_as_the_reference_writes_it(self):
        """The reference takes `str()` of a non-object, so a list reads `[1, 2]`."""
        self.check("list")

    @unittest.expectedFailure
    def test_a_multi_key_summary_keeps_insertion_order_as_the_reference_writes_it(self):
        """Known difference: a stored object is read into a sorted map, so `json.dumps` of it
        lists the members alphabetically, where the reference keeps insertion order."""
        value = {"z": 1, "a": 2}
        task = self.brief_of({"summary": value})
        self.assertEqual(task["summary"], json.dumps(value, ensure_ascii=False))


NON_OBJECTS = (
    [1, 2],
    [1, [2, [3]]],
    [True, False, None],
    True,
    False,
    [1e16, 0.1, 1.5],
    1e16,
    0.1,
    7,
    ["it's", 'e\u0301"x', "\u00e9"],
    [{"k": "it's"}],
)


class NonStringTextTests(BriefCase):
    def test_outcome_and_diagnostic_that_are_not_objects_are_python_str_cut_to_160_bytes(self):
        for value in NON_OBJECTS + ("raw 'text' \u00e9",):
            with self.subTest(value=value):
                task = self.brief_of({"outcome": value, "failure_diagnostic": value})
                expected = str(value)
                self.assertEqual(task["outcome"], expected)
                self.assertEqual(task["failure_diagnostic"], expected)
                # The reference reports every non-object as cut, as in the "scalars" case.
                self.assertEqual(task["truncated_fields"], ["outcome", "failure_diagnostic"])

    def test_a_long_list_is_cut_at_160_bytes_and_reported(self):
        value = list(range(200))
        task = self.brief_of({"failure_diagnostic": value})
        self.assertEqual(task["failure_diagnostic"], str(value).encode()[:160].decode())
        self.assertEqual(task["truncated_fields"], ["failure_diagnostic"])

    def test_summary_and_error_that_are_not_strings_are_json_dumps(self):
        for value in NON_OBJECTS + ({"k": "\u00e9"}, {"k": [None, True]}):
            for field in ("summary", "error"):
                with self.subTest(field=field, value=value):
                    task = self.brief_of({field: value})
                    self.assertEqual(task[field], json.dumps(value, ensure_ascii=False))
                    self.assertEqual(task["truncated_fields"], [])

    def test_a_string_summary_is_unchanged(self):
        value = "it's \"\u00e9\" [1]"
        self.assertEqual(self.brief_of({"summary": value})["summary"], value)

    def test_a_long_non_string_summary_is_cut_at_1_kib_and_reported(self):
        value = list(range(2000))
        task = self.brief_of({"summary": value})
        self.assertEqual(task["summary"], json.dumps(value).encode()[:1024].decode())
        self.assertEqual(task["truncated_fields"], ["summary"])


class BriefResetTests(BriefCase):
    def test_a_field_stored_by_an_earlier_call_does_not_leak_into_the_next(self):
        first = self.brief_of({"summary": "from the first call"})
        self.assertEqual(first["summary"], "from the first call")
        second = self.brief_of({"error": "from the second call"})
        self.assertEqual(second["error"], "from the second call")
        self.assertNotIn("summary", second)


def python_cut(text, limit):
    """`_text` of the reference: encode, slice, decode with errors ignored."""
    return text.encode("utf-8")[:limit].decode("utf-8", errors="ignore")


class MultibyteCutTests(BriefCase):
    UNITS = ("\u00e9", "\u20ac", "\U0001f600")

    def test_str_cut_at_160_bytes_lands_on_a_character_boundary(self):
        for unit in self.UNITS:
            for letters in range(150, 160):
                value = ["a" * letters + unit]
                for field in ("outcome", "failure_diagnostic"):
                    with self.subTest(field=field, unit=unit, letters=letters):
                        task = self.brief_of({field: value})
                        self.assertEqual(task[field], python_cut(str(value), 160))
                        self.assertLessEqual(len(task[field].encode()), 160)
                        self.assertEqual(task["truncated_fields"], [field])

    def test_json_dumps_cut_at_1_kib_lands_on_a_character_boundary(self):
        for unit in self.UNITS:
            for letters in range(1012, 1022):
                value = ["a" * letters + unit]
                with self.subTest(unit=unit, letters=letters):
                    dumped = json.dumps(value, ensure_ascii=False)
                    for field in ("summary", "error"):
                        task = self.brief_of({field: value})
                        self.assertEqual(task[field], python_cut(dumped, 1024))
                        self.assertLessEqual(len(task[field].encode()), 1024)
                    self.assertEqual(self.brief_of({"summary": value})["truncated_fields"],
                                     ["summary"] if len(dumped.encode()) > 1024 else [])


REPR_ELEMENTS = (
    "a\x01", "l1\nl2", "b\\s", "it's", 'say "hi"', "both ' and \"", "\t\r\x7f\x85\xa0\u200b", "\u00e9\u0301",
)


class ReprEscapeTests(BriefCase):
    def test_escapes_inside_a_list_use_the_python_repr_spelling(self):
        for element in REPR_ELEMENTS + (None,):
            value = [element] if element is not None else [{"k": ["\x01"]}]
            for field in ("outcome", "failure_diagnostic"):
                with self.subTest(field=field, value=value):
                    self.assertEqual(self.brief_of({field: value})[field], str(value))

    def test_a_json_dumps_of_escapes_matches_python(self):
        for element in REPR_ELEMENTS:
            value = [element]
            with self.subTest(value=value):
                self.assertEqual(self.brief_of({"summary": value})["summary"], json.dumps(value, ensure_ascii=False))


class OrchestratorTests(HistoryCase):
    def listed(self, orchestrator):
        self.world(seeds.task(A))
        db = sqlite3.connect(self.state + "/store.sqlite3")
        try:
            header = json.loads(db.execute("SELECT header FROM task_headers WHERE id=?", (A,)).fetchone()[0])
        finally:
            db.close()
        header["sessions"] = {"orchestrator": orchestrator, "other": 1}
        self.sql("UPDATE task_headers SET header=? WHERE id=?", (json.dumps(header, ensure_ascii=False).encode(), A))
        return self.good("task-list-page")["result"]["items"][0]["sessions"]

    def test_a_list_orchestrator_is_python_str(self):
        self.assertEqual(self.listed(["a", 1]), {"orchestrator": str(["a", 1])})

    def test_a_string_orchestrator_is_cut_at_128_characters(self):
        value = "a" * 127 + "\u00e9tail"
        self.assertEqual(self.listed(value), {"orchestrator": value[:128]})

    def test_a_list_orchestrator_is_cut_at_128_characters_not_bytes(self):
        for letters in (124, 125, 126):
            value = ["a" * letters + "\U0001f600tail"]
            with self.subTest(letters=letters):
                self.setUp()
                self.assertEqual(self.listed(value), {"orchestrator": str(value)[:128]})
