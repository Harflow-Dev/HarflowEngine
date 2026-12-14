"""Offline Python model of HarflowMac SetupClient compatibility at 4941b619.

This does not execute Swift. The native SetupClient still applies its 90-second process
timeout; this model covers the pinned wire admission and report-decoding decisions only.
"""

import json
import os
import platform
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

MAC_SOURCE = "HarflowMac 4941b619: SetupClient.swift and WireContracts.swift"
MAX_VERSION_INFO_BYTES = 64 * 1024
REPO_ROOT = Path(__file__).resolve().parents[1]
_ENGINE_BINARIES = None


def engine_binaries():
    """Build and locate both fixture-only CLI binaries using Cargo's configured target dir."""
    global _ENGINE_BINARIES
    if _ENGINE_BINARIES is not None:
        return _ENGINE_BINARIES
    env = os.environ.copy()
    cargo_home = env.get("CARGO_HOME")
    if cargo_home:
        env["PATH"] = os.pathsep.join([str(Path(cargo_home) / "bin"), env.get("PATH", "")])
    cargo = shutil.which("cargo", path=env.get("PATH"))
    if cargo is None:
        raise RuntimeError("cargo is required for the live Engine compatibility test")
    subprocess.run(
        [cargo, "build", "--locked", "-p", "hf-host", "--bin", "harflow-ctl", "--bin", "harflow-setup"],
        cwd=REPO_ROOT, env=env, check=True,
    )
    metadata = subprocess.check_output(
        [cargo, "metadata", "--locked", "--format-version", "1", "--no-deps"],
        cwd=REPO_ROOT, env=env, encoding="utf-8",
    )
    target = Path(json.loads(metadata)["target_directory"]) / "debug"
    suffix = ".exe" if os.name == "nt" else ""
    _ENGINE_BINARIES = (target / f"harflow-ctl{suffix}", target / f"harflow-setup{suffix}")
    return _ENGINE_BINARIES


def lexical_root(path):
    if not isinstance(path, str) or not path.startswith("/") or "\0" in path:
        return None
    components = []
    for part in path.split("/"):
        if part in ("", "."):
            continue
        if part == "..":
            if components:
                components.pop()
        else:
            components.append(part)
    return "/" + "/".join(components)


def compatible_version(version, expected="0.0.14"):
    def core(value):
        if not isinstance(value, str) or len(value) > 256:
            return None
        parts_with_build = value.split("+")
        if len(parts_with_build) > 2:
            return None
        if len(parts_with_build) == 2:
            identifiers = parts_with_build[1].split(".")
            if any(not identifier or any(not (char.isascii() and (char.isalnum() or char == "-"))
                                         for char in identifier) for identifier in identifiers):
                return None
        text = parts_with_build[0]
        parts = text.split(".")
        if len(parts) != 3 or any(not p.isascii() or not p.isdigit() or len(p) > 10 or
                                  (len(p) > 1 and p[0] == "0") or int(p) > 2_147_483_647 for p in parts):
            return None
        return tuple(int(p) for p in parts)

    actual, wanted = core(version), core(expected)
    return actual is not None and wanted is not None and actual[:2] == wanted[:2]


def reject_nonstandard_constant(value):
    raise ValueError(f"nonstandard JSON constant: {value}")


def admit_version_info(stdout, exit_code, expected_root, requiring="setup.v1"):
    byte_count = len(stdout) if isinstance(stdout, bytes) else len(stdout.encode("utf-8"))
    if byte_count > MAX_VERSION_INFO_BYTES:
        return False, "bounded"
    try:
        doc = json.loads(stdout, parse_constant=reject_nonstandard_constant)
    except (UnicodeDecodeError, json.JSONDecodeError, TypeError, ValueError):
        return False, "json"
    if not isinstance(doc, dict):
        return False, "object"
    if (doc.get("product"), doc.get("format")) != ("harflow", "harflow.version-info") or type(doc.get("v")) is not int or doc["v"] != 1:
        return False, "envelope"
    if not compatible_version(doc.get("product_version", "")):
        return False, "release"
    if isinstance(doc.get("error"), dict):
        return False, "refusal"
    caps, contracts = doc.get("capabilities"), doc.get("contracts")
    normalized_root = lexical_root(doc.get("state_root"))
    normalized_expected = lexical_root(expected_root)
    if (exit_code != 0 or doc.get("component") != "engine" or
            normalized_root is None or normalized_expected is None or
            normalized_root != normalized_expected or
            not isinstance(caps, list) or not all(isinstance(v, str) for v in caps) or
            not isinstance(contracts, dict) or not isinstance(doc.get("os"), str) or
            not isinstance(doc.get("architecture"), str)):
        return False, "version-info"
    if (doc["os"], doc["architecture"]) != ("darwin", "arm64"):
        return False, "platform"
    if requiring not in caps:
        return False, "capability"
    contract = contracts.get("setup")
    if (not isinstance(contract, dict) or contract.get("format") != "harflow.setup" or
            type(contract.get("v")) is not int or contract["v"] != 1):
        return False, "contract"
    return True, "accepted"


def decode_setup_report(stdout, exit_code, stderr=""):
    try:
        doc = json.loads(stdout, parse_constant=reject_nonstandard_constant)
    except (UnicodeDecodeError, json.JSONDecodeError, TypeError, ValueError):
        if exit_code == 2 and ("unrecognized arguments" in stderr or "invalid choice" in stderr):
            return None, "unsupported-command"
        return None, "unreadable"
    if not isinstance(doc, dict):
        return None, "unreadable"
    if (doc.get("product"), doc.get("format")) != ("harflow", "harflow.setup") or type(doc.get("v")) is not int or doc["v"] != 1:
        return None, "incompatible"
    if not compatible_version(doc.get("product_version", "")):
        return None, "incompatible"
    error = doc.get("error")
    if isinstance(error, dict):
        return None, (error.get("code", "setup_error"), error.get("message", ""))
    rows = doc.get("clients")
    if not isinstance(rows, list):
        return None, "unreadable"
    decoded = []
    for row in rows:
        if not isinstance(row, dict) or not isinstance(row.get("key"), str):
            continue
        decoded.append({
            "key": row["key"],
            "available": row.get("available") if isinstance(row.get("available"), bool) else False,
            "installed": row.get("installed") if isinstance(row.get("installed"), bool) else None,
            "command": row.get("command") if isinstance(row.get("command"), str) else None,
            "current": row.get("current") if isinstance(row.get("current"), bool) else None,
            "action": row.get("action") if isinstance(row.get("action"), str) else None,
            "error": row.get("error") if isinstance(row.get("error"), str) else None,
            "notes": [note for note in row.get("notes", []) if isinstance(note, str)]
            if isinstance(row.get("notes", []), list) else [],
        })
    path = doc.get("server_path") if isinstance(doc.get("server_path"), str) else None
    # SetupDocument intentionally accepts useful full reports even when a client failed.
    return {"server_path": path, "clients": decoded}, None


def version_info(**overrides):
    doc = {
        "product": "harflow", "format": "harflow.version-info", "v": 1,
        "product_version": "0.0.14+rust", "component": "engine",
        "state_root": "/tmp/harflow/state", "os": "darwin", "architecture": "arm64",
        "capabilities": ["ctl.v1", "setup.v1", "version-info.v1"],
        "contracts": {"setup": {"format": "harflow.setup", "v": 1}},
    }
    doc.update(overrides)
    return json.dumps(doc, separators=(",", ":"))


class VersionInfoAdmissionTests(unittest.TestCase):
    def test_accepts_setup_only_after_paired_handshake(self):
        self.assertEqual(admit_version_info(version_info(), 0, "/tmp/harflow/state"), (True, "accepted"))

    def test_each_admission_gate_fails_independently(self):
        cases = [
            ({"capabilities": ["ctl.v1"]}, 0, "capability"),
            ({"contracts": {}}, 0, "contract"),
            ({"contracts": {"setup": {"format": "harflow.setup", "v": 2}},}, 0, "contract"),
            ({"contracts": {"setup": {"format": "harflow.setup", "v": True}},}, 0, "contract"),
            ({"state_root": "/tmp/elsewhere"}, 0, "version-info"),
            ({"os": "linux"}, 0, "platform"),
            ({"component": "setup"}, 0, "version-info"),
            ({}, 1, "version-info"),
        ]
        for changes, exit_code, expected_reason in cases:
            with self.subTest(changes=changes, exit_code=exit_code):
                self.assertEqual(admit_version_info(version_info(**changes), exit_code, "/tmp/harflow/state"),
                                 (False, expected_reason))

    def test_requires_string_capability_values_and_bounded_json(self):
        self.assertEqual(admit_version_info(version_info(capabilities=["setup.v1", 4]), 0,
                                            "/tmp/harflow/state")[1], "version-info")
        self.assertEqual(admit_version_info(b" " * MAX_VERSION_INFO_BYTES + b"{}", 0,
                                            "/tmp/harflow/state")[1], "bounded")
        self.assertEqual(admit_version_info(version_info(state_root="relative"), 0,
                                            "relative")[1], "version-info")
        self.assertEqual(admit_version_info(version_info(), 0, "")[1], "version-info")

    def test_handshake_bounds_utf8_bytes_and_rejects_nonstandard_constants(self):
        multibyte = json.dumps({"padding": "é" * (MAX_VERSION_INFO_BYTES // 2)}, ensure_ascii=False)
        self.assertLess(len(multibyte), MAX_VERSION_INFO_BYTES)
        self.assertEqual(admit_version_info(multibyte, 0, "/tmp/state")[1], "bounded")
        malformed = version_info().replace("\"architecture\":\"arm64\"", "\"architecture\":\"arm64\",\"ignored\":NaN")
        self.assertEqual(admit_version_info(malformed, 0, "/tmp/harflow/state")[1], "json")

    def test_release_build_metadata_uses_the_pinned_ascii_grammar(self):
        for release in ("0.0.14+", "0.0.14+rust+extra", "0.0.14+bad_id", "0.0.14+é"):
            with self.subTest(release=release):
                self.assertFalse(compatible_version(release))


class SetupReportDecoderTests(unittest.TestCase):
    def test_live_engine_binaries_feed_the_models_in_an_isolated_home(self):
        ctl, setup = engine_binaries()
        self.assertTrue(ctl.is_file(), ctl)
        self.assertTrue(setup.is_file(), setup)
        with tempfile.TemporaryDirectory(prefix="harflow-mac-setup-model-") as scratch:
            home = Path(scratch) / "home"
            fake_bin = Path(scratch) / "bin"
            home.mkdir()
            fake_bin.mkdir()
            state = Path(scratch) / "selected-state"
            env = {"HOME": str(home), "HARFLOW_STATE_ROOT": str(state), "PATH": str(fake_bin)}
            vi = subprocess.run([str(ctl), "version-info", "--json"], env=env,
                                cwd=scratch, capture_output=True, text=True, check=False)
            self.assertEqual(vi.returncode, 0, vi.stderr)
            raw_vi = json.loads(vi.stdout)
            if sys.platform.startswith("win"):
                self.assertNotIn("setup.v1", raw_vi["capabilities"])
                return
            self.assertIn("setup.v1", raw_vi["capabilities"])
            if sys.platform == "darwin" and platform.machine() == "arm64":
                self.assertEqual(admit_version_info(vi.stdout, vi.returncode, str(state)), (True, "accepted"))
            else:
                self.assertEqual(admit_version_info(vi.stdout, vi.returncode, str(state)), (False, "platform"))

            report_result = subprocess.run([str(setup), "--status", "--client=codex", "--json"],
                                           env=env, cwd=scratch, capture_output=True, text=True, check=False)
            decoded, error = decode_setup_report(report_result.stdout, report_result.returncode,
                                                 report_result.stderr)
            self.assertIsNone(error, report_result.stderr)
            engine_doc = json.loads(report_result.stdout)
            self.assertEqual((engine_doc["format"], engine_doc["v"]), ("harflow.setup", 1))
            self.assertEqual([row["key"] for row in engine_doc["clients"]], ["codex"])
            self.assertEqual([row["key"] for row in decoded["clients"]], ["codex"])
            self.assertEqual(report_result.returncode, 0, report_result.stderr)

    def test_live_status_install_and_uninstall_reports_keep_engine_actions(self):
        if os.name != "posix":
            self.skipTest("Unix setup operations are not available on this host")
        _, setup = engine_binaries()
        with tempfile.TemporaryDirectory(prefix="harflow-setup-actions-") as scratch:
            root = Path(scratch)
            home, fake_bin = root / "home", root / "bin"
            home.mkdir()
            fake_bin.mkdir()
            server = fake_bin / "harflow-server"
            server.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
            server.chmod(0o755)
            log = root / "client.log"
            vibe = fake_bin / "vibe"
            vibe.write_text(
                "#!/bin/sh\n"
                "echo \"$*\" >> \"$HARFLOW_SETUP_LOG\"\n"
                "case \"$2\" in\n"
                "  add) echo 'Added MCP server `harflow`.';;\n"
                "  remove) echo 'Removed MCP server `harflow`.';;\n"
                "  *) exit 3;;\n"
                "esac\n",
                encoding="utf-8",
            )
            vibe.chmod(0o755)
            env = {
                "HOME": str(home), "HARFLOW_STATE_ROOT": str(root / "state"),
                "PATH": str(fake_bin), "HARFLOW_SETUP_LOG": str(log),
            }
            cases = [
                (["--status", "--client=vibe", "--json"], None, str(server)),
                (["--client=vibe", "--json"], "applied", str(server)),
                (["--uninstall", "--client=vibe", "--json"], "removed", None),
            ]
            for args, expected_action, expected_server in cases:
                with self.subTest(args=args):
                    result = subprocess.run([str(setup), *args], env=env, cwd=scratch,
                                            capture_output=True, text=True, check=False)
                    report, error = decode_setup_report(result.stdout, result.returncode, result.stderr)
                    self.assertIsNone(error, result.stderr)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    engine_doc = json.loads(result.stdout)
                    self.assertEqual(engine_doc["server_path"], expected_server)
                    self.assertEqual([row["key"] for row in engine_doc["clients"]], ["vibe"])
                    engine_row = engine_doc["clients"][0]
                    self.assertEqual(
                        set(engine_row),
                        {"key", "available", "installed", "command", "current", "action", "error", "notes"},
                    )
                    self.assertTrue(engine_row["available"])
                    self.assertEqual(engine_row["action"], expected_action)
                    self.assertEqual(report["server_path"], expected_server)
                    self.assertEqual(report["clients"][0]["action"], expected_action)
                    self.assertEqual(report["clients"][0]["key"], engine_row["key"])
                    self.assertEqual(report["clients"][0]["available"], engine_row["available"])
                    self.assertEqual(report["clients"][0]["notes"], engine_row["notes"])
            calls = log.read_text(encoding="utf-8").splitlines()
            self.assertEqual(len(calls), 2)
            self.assertIn("mcp add", calls[0])
            self.assertIn("mcp remove", calls[1])

    def test_decodes_the_vendored_engine_setup_success_fixture(self):
        fixture = Path(__file__).parent / "fixtures/contracts-v1/setup-success.json"
        report, error = decode_setup_report(fixture.read_bytes(), 0)
        self.assertIsNone(error)
        self.assertEqual(report["server_path"], "/opt/harflow/bin/harflow-server")
        self.assertEqual(report["clients"][0]["key"], "codex")
        self.assertTrue(report["clients"][0]["installed"])

    def test_valid_report_omits_invalid_rows_and_keeps_useful_nonzero_result(self):
        raw = json.dumps({
            "product": "harflow", "format": "harflow.setup", "v": 1,
            "product_version": "0.0.14+rust", "server_path": "/opt/harflow-server",
            "clients": [None, {"available": True},
                        {"key": "codex", "available": True, "installed": False,
                         "notes": ["one", 4], "error": "client failed"}],
        })
        report, error = decode_setup_report(raw, 1)
        self.assertIsNone(error)
        self.assertEqual(report["server_path"], "/opt/harflow-server")
        self.assertEqual(report["clients"], [{
            "key": "codex", "available": True, "installed": False, "command": None,
            "current": None, "action": None, "error": "client failed", "notes": ["one"],
        }])

    def test_refusal_and_malformed_report_are_not_accepted(self):
        refusal = json.dumps({"product": "harflow", "format": "harflow.setup", "v": 1,
                              "product_version": "0.0.14", "error": {"code": "unsupported", "message": "no"}})
        self.assertEqual(decode_setup_report(refusal, 2), (None, ("unsupported", "no")))
        self.assertEqual(decode_setup_report("not json", 1), (None, "unreadable"))
        self.assertEqual(decode_setup_report("", 2, "unrecognized arguments: --json"),
                         (None, "unsupported-command"))
        missing_rows = json.dumps({"product": "harflow", "format": "harflow.setup", "v": 1,
                                   "product_version": "0.0.14"})
        self.assertEqual(decode_setup_report(missing_rows, 0), (None, "unreadable"))
        with_nonfinite = json.dumps({
            "product": "harflow", "format": "harflow.setup", "v": 1,
            "product_version": "0.0.14", "clients": [], "extension": float("inf"),
        })
        self.assertEqual(decode_setup_report(with_nonfinite, 0), (None, "unreadable"))


if __name__ == "__main__":
    unittest.main()
