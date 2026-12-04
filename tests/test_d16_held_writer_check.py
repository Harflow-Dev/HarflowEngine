"""Synthetic integrity cases for the inert held-writer packet checker."""

import copy
import hashlib
import json
import unittest
from unittest import mock

from d16_runtime import held_writer_check as packet_api
from d16_runtime.held_writer_check import validate_check


def packet_fixture():
    tools = {}
    artifacts = {}
    roles = ("ctl", "observer", "python", "fake_python", "sudo", "fs_usage",
             "ps", "lsof", "sysctl")
    fixed = {"sudo": "/usr/bin/sudo", "fs_usage": "/usr/bin/fs_usage",
             "ps": "/bin/ps", "lsof": "/usr/sbin/lsof",
             "sysctl": "/usr/sbin/sysctl"}
    for index, role in enumerate(roles):
        path = fixed.get(role, f"/usr/local/lib/{role}")
        data = ("synthetic tool " + role).encode("ascii")
        tools[role] = {"path": path, "sha256": hashlib.sha256(data).hexdigest()}
        artifacts[path] = data
    sources = []
    for index in range(2):
        path = f"/src/engine/module_{index}.py"
        data = f"synthetic source {index}".encode("ascii")
        sources.append({"path": path, "sha256": hashlib.sha256(data).hexdigest()})
        artifacts[path] = data
    packet = {
        "schema": "d16-held-writer-check-v1", "selector": "check", "uid": 503,
        "engine_head": "a" * 40,
        "scope": {"layout": "ordinary-private", "mode": "output-control",
                  "output_gate": "held", "result_gate": "held",
                  "stop": "guardian-input-eof"},
        "budgets": {"collector_start": 30, "held_evidence": 60,
                    "cooperative_eof": 70, "guardian_input": 90,
                    "guardian_lifetime": 300, "outer_lifetime": 305, "trace": 5},
        "tools": tools, "sources": sources,
    }
    return packet, artifacts


def check(packet, artifacts):
    raw = json.dumps(packet, separators=(",", ":"), ensure_ascii=True).encode("ascii")
    return validate_check(raw, expected_sha256=hashlib.sha256(raw).hexdigest(),
                          artifacts=artifacts)


class HeldWriterCheckTests(unittest.TestCase):
    def test_documented_size_caps_match_reviewed_defaults(self):
        self.assertEqual(packet_api._PACKET_CAP, 65_536)
        self.assertEqual(packet_api._TOOL_CAP, 128 * 1024 * 1024)
        self.assertEqual(packet_api._SOURCE_CAP, 1024 * 1024)
        self.assertEqual(packet_api._TOTAL_CAP, 256 * 1024 * 1024)

    def test_equal_packet_and_artifact_size_caps_are_accepted(self):
        packet, artifacts = packet_fixture()
        raw = json.dumps(packet, separators=(",", ":"), ensure_ascii=True).encode("ascii")
        tool_cap = max(len(data) for path, data in artifacts.items()
                       if path in {item["path"] for item in packet["tools"].values()})
        source_paths = {item["path"] for item in packet["sources"]}
        source_cap = max(len(data) for path, data in artifacts.items() if path in source_paths)
        with mock.patch.object(packet_api, "_PACKET_CAP", len(raw)), \
                mock.patch.object(packet_api, "_TOOL_CAP", tool_cap), \
                mock.patch.object(packet_api, "_SOURCE_CAP", source_cap), \
                mock.patch.object(packet_api, "_TOTAL_CAP", sum(map(len, artifacts.values()))):
            result = validate_check(raw, expected_sha256=hashlib.sha256(raw).hexdigest(),
                                    artifacts=artifacts)
        self.assertFalse(result["launch_authorized"])

    def test_one_over_packet_cap_refuses_before_any_hash(self):
        packet, artifacts = packet_fixture()
        raw = json.dumps(packet, separators=(",", ":"), ensure_ascii=True).encode("ascii") + b" "
        expected = hashlib.sha256(raw).hexdigest()
        real_sha256 = hashlib.sha256
        with mock.patch.object(packet_api, "_PACKET_CAP", len(raw) - 1), \
                mock.patch.object(packet_api.hashlib, "sha256", wraps=real_sha256) as digest:
            with self.assertRaisesRegex(ValueError, "^packet$"):
                validate_check(raw, expected_sha256=expected, artifacts=artifacts)
        digest.assert_not_called()

    def test_one_over_artifact_and_aggregate_caps_refuse_before_artifact_hash(self):
        packet, artifacts = packet_fixture()
        tool_paths = {item["path"] for item in packet["tools"].values()}
        source_paths = {item["path"] for item in packet["sources"]}
        tool_cap = max(len(data) for path, data in artifacts.items() if path in tool_paths)
        source_cap = max(len(data) for path, data in artifacts.items() if path in source_paths)
        total = sum(map(len, artifacts.values()))

        cases = []
        tool_path = next(iter(tool_paths))
        changed_artifacts = dict(artifacts)
        changed_artifacts[tool_path] = b"t" * (tool_cap + 1)
        changed_packet = json.loads(json.dumps(packet))
        changed_packet["tools"][next(role for role, pin in packet["tools"].items()
                                     if pin["path"] == tool_path)]["sha256"] = hashlib.sha256(
                                         changed_artifacts[tool_path]).hexdigest()
        tool_total_cap = total + len(changed_artifacts[tool_path]) - len(artifacts[tool_path])
        cases.append((changed_packet, changed_artifacts, {"_TOOL_CAP": tool_cap,
                                                            "_SOURCE_CAP": source_cap,
                                                            "_TOTAL_CAP": tool_total_cap}, "artifacts"))

        source_path = next(iter(source_paths))
        changed_artifacts = dict(artifacts)
        changed_artifacts[source_path] = b"s" * (source_cap + 1)
        changed_packet = json.loads(json.dumps(packet))
        next(pin for pin in changed_packet["sources"] if pin["path"] == source_path)["sha256"] = hashlib.sha256(
            changed_artifacts[source_path]).hexdigest()
        source_total_cap = total + len(changed_artifacts[source_path]) - len(artifacts[source_path])
        cases.append((changed_packet, changed_artifacts, {"_TOOL_CAP": tool_cap,
                                                            "_SOURCE_CAP": source_cap,
                                                            "_TOTAL_CAP": source_total_cap}, "artifacts"))

        cases.append((packet, artifacts, {"_TOOL_CAP": tool_cap,
                                          "_SOURCE_CAP": source_cap,
                                          "_TOTAL_CAP": total - 1}, "artifacts"))
        for candidate, supplied, limits, reason in cases:
            raw = json.dumps(candidate, separators=(",", ":"), ensure_ascii=True).encode("ascii")
            expected = hashlib.sha256(raw).hexdigest()
            real_sha256 = hashlib.sha256
            with self.subTest(limits=limits), mock.patch.object(packet_api, "_PACKET_CAP", len(raw)), \
                    mock.patch.object(packet_api, "_TOOL_CAP", limits["_TOOL_CAP"]), \
                    mock.patch.object(packet_api, "_SOURCE_CAP", limits["_SOURCE_CAP"]), \
                    mock.patch.object(packet_api, "_TOTAL_CAP", limits["_TOTAL_CAP"]), \
                    mock.patch.object(packet_api.hashlib, "sha256", wraps=real_sha256) as digest:
                with self.assertRaisesRegex(ValueError, f"^{reason}$"):
                    validate_check(raw, expected_sha256=expected, artifacts=supplied)
            self.assertEqual(digest.call_count, 1, "only the packet may be hashed before size refusal")

    def test_valid_packet_returns_only_inert_static_summary(self):
        packet, artifacts = packet_fixture()
        result = check(packet, artifacts)
        self.assertEqual(result, {
            "scope": "held-writer-read-only-check",
            "packet_sha256": hashlib.sha256(json.dumps(
                packet, separators=(",", ":"), ensure_ascii=True).encode("ascii")).hexdigest(),
            "engine_head": "a" * 40, "source_count": 2, "artifact_count": 11,
            "launch_authorized": False,
        })
        self.assertNotIn("authorized", result)

    def test_exact_digest_checked_before_json_schema(self):
        packet, artifacts = packet_fixture()
        raw = json.dumps(packet, separators=(",", ":")).encode("ascii")
        for expected in ("A" * 64, "x" * 64, "0" * 63):
            with self.subTest(expected=expected), self.assertRaisesRegex(ValueError, "^digest$"):
                validate_check(raw, expected_sha256=expected, artifacts=artifacts)
        with self.assertRaisesRegex(ValueError, "^digest$"):
            validate_check(raw + b" ", expected_sha256=hashlib.sha256(raw).hexdigest(),
                           artifacts=artifacts)

    def test_artifact_mismatch_missing_extra_and_container_types_refuse(self):
        packet, artifacts = packet_fixture()
        cases = []
        changed = dict(artifacts)
        changed[packet["sources"][0]["path"]] = b"changed"
        cases.append((changed, "artifacts"))
        missing = dict(artifacts)
        del missing[packet["tools"]["ctl"]["path"]]
        cases.append((missing, "artifacts"))
        cases.append(({**artifacts, "/tmp/extra": b"extra"}, "artifacts"))
        cases.append(([], "artifacts"))
        for supplied, reason in cases:
            with self.subTest(reason=reason, kind=type(supplied).__name__), \
                    self.assertRaisesRegex(ValueError, f"^{reason}$"):
                check(packet, supplied)

    def test_closed_selector_scope_tools_and_source_shapes_refuse(self):
        packet, artifacts = packet_fixture()
        mutations = []
        changed = copy.deepcopy(packet); changed["selector"] = "launch"; mutations.append((changed, "selector"))
        changed = copy.deepcopy(packet); changed["launch"] = True; mutations.append((changed, "schema"))
        changed = copy.deepcopy(packet); changed["action"] = "run"; mutations.append((changed, "schema"))
        changed = copy.deepcopy(packet); changed["scope"]["mode"] = "fault"; mutations.append((changed, "scope"))
        changed = copy.deepcopy(packet); changed["scope"]["command"] = "run"; mutations.append((changed, "scope"))
        changed = copy.deepcopy(packet); changed["tools"]["ps"]["path"] = "/tmp/ps"; mutations.append((changed, "pins"))
        changed = copy.deepcopy(packet); changed["tools"]["ctl"]["unexpected"] = "x"; mutations.append((changed, "pins"))
        changed = copy.deepcopy(packet); changed["sources"].append(changed["sources"][0]); mutations.append((changed, "pins"))
        for candidate, reason in mutations:
            with self.subTest(reason=reason, packet=candidate), \
                    self.assertRaisesRegex(ValueError, f"^{reason}$"):
                check(candidate, artifacts)

    def test_strict_json_duplicate_keys_floats_constants_and_oversized_integer(self):
        packet, artifacts = packet_fixture()
        base = json.dumps(packet, separators=(",", ":")).encode("ascii")
        duplicate = base.replace(b'"uid":503', b'"uid":503,"uid":503')
        invalids = (duplicate, base.replace(b'"uid":503', b'"uid":5.0'),
                    base.replace(b'"uid":503', b'"uid":NaN'),
                    base.replace(b'"uid":503', b'"uid":12345678901234567890'))
        for raw in invalids:
            with self.subTest(raw=raw[-40:]), self.assertRaisesRegex(ValueError, "^packet$"):
                validate_check(raw, expected_sha256=hashlib.sha256(raw).hexdigest(),
                               artifacts=artifacts)

        nested_duplicate = base.replace(
            b'"layout":"ordinary-private"',
            b'"layout":"ordinary-private","layout":"ordinary-private"')
        with self.assertRaisesRegex(ValueError, "^packet$"):
            validate_check(nested_duplicate, expected_sha256=hashlib.sha256(
                nested_duplicate).hexdigest(), artifacts=artifacts)

    def test_builtin_types_boolean_budgets_and_bounds_refuse(self):
        packet, artifacts = packet_fixture()
        invalid = []
        changed = copy.deepcopy(packet); changed["uid"] = True; invalid.append((changed, "schema"))
        changed = copy.deepcopy(packet); changed["budgets"]["trace"] = True; invalid.append((changed, "budgets"))
        changed = copy.deepcopy(packet); changed["budgets"]["trace"] = 6; invalid.append((changed, "budgets"))
        changed = copy.deepcopy(packet); changed["sources"] = {"pin": changed["sources"][0]}; invalid.append((changed, "pins"))
        changed = copy.deepcopy(packet); changed["sources"][0]["path"] = "/src/../escape"; invalid.append((changed, "pins"))
        changed = copy.deepcopy(packet); changed["sources"][0]["path"] = "/src/file/"; invalid.append((changed, "pins"))
        changed = copy.deepcopy(packet); changed["sources"] = []; invalid.append((changed, "pins"))
        changed = copy.deepcopy(packet)
        changed["sources"] = []
        over_limit_artifacts = {path: data for path, data in artifacts.items()
                                if path not in {pin["path"] for pin in packet["sources"]}}
        for index in range(129):
            path = f"/src/engine/extra_{index}.py"
            data = f"synthetic extra source {index}".encode("ascii")
            changed["sources"].append({"path": path, "sha256": hashlib.sha256(data).hexdigest()})
            over_limit_artifacts[path] = data
        invalid.append((changed, "pins", over_limit_artifacts))
        for invalid_path in ("/src/café.py", "/src/control\x01.py", "/src//module.py",
                             "/src/./module.py"):
            changed = copy.deepcopy(packet); changed["sources"][0]["path"] = invalid_path
            invalid.append((changed, "pins"))
        invalid.append((packet, "artifacts"))
        for entry in invalid:
            candidate, reason = entry[:2]
            candidate_artifacts = dict(entry[2]) if len(entry) == 3 else dict(artifacts)
            if candidate is packet:
                candidate_artifacts[next(iter(candidate_artifacts))] = "not bytes"
            with self.subTest(reason=reason), self.assertRaisesRegex(ValueError, f"^{reason}$"):
                check(candidate, candidate_artifacts)

    def test_python_and_fake_python_may_share_one_matching_pin(self):
        packet, artifacts = packet_fixture()
        candidate = copy.deepcopy(packet)
        old_fake_path = candidate["tools"]["fake_python"]["path"]
        candidate["tools"]["fake_python"] = copy.deepcopy(candidate["tools"]["python"])
        supplied = dict(artifacts)
        del supplied[old_fake_path]
        result = check(candidate, supplied)
        self.assertEqual(result["artifact_count"], 10)

    def test_conflicting_duplicate_tool_path_and_pathlike_keys_refuse(self):
        packet, artifacts = packet_fixture()
        changed = copy.deepcopy(packet)
        changed["tools"]["observer"]["path"] = changed["tools"]["ctl"]["path"]
        changed["tools"]["observer"]["sha256"] = "0" * 64
        with self.assertRaisesRegex(ValueError, "^pins$"):
            check(changed, artifacts)
        with self.assertRaisesRegex(ValueError, "^artifacts$"):
            check(packet, {**artifacts, 7: b"invalid key"})


if __name__ == "__main__":
    unittest.main()
