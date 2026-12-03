"""Read-only packet checks preserve the validate-only authorization boundary."""

import copy
import hashlib
import unittest

from d16_runtime.pid_trace_host import Refusal
from d16_runtime import pid_trace_packet as packet_api
from d16_runtime.pid_trace_packet import validate


def packet_fixture():
    names = (
        "__init__.py", "pid_trace_calibration.py", "pid_trace_retention.py",
        "pid_trace_streams.py", "pid_trace_host.py", "pid_trace_helper.py",
        "pid_trace_binding.py", "pid_trace_decode.py", "pid_trace_evidence.py",
        "pid_trace_transport.py", "pid_trace_metadata.py", "pid_trace_observations.py",
        "pid_trace_packet.py", "pid_trace_observer.py", "pid_trace_kernel.py",
        "pid_trace_capture.py",
    )
    contents = {name: ("pinned:" + name).encode() for name in names}
    root = "/src/HarflowEngine"
    manifest = {name: hashlib.sha256(data).hexdigest() for name, data in contents.items()}
    paths = {"fs_usage": "/usr/bin/fs_usage", "ps": "/bin/ps",
             "sysctl": "/usr/sbin/sysctl", "lsof": "/usr/sbin/lsof"}
    roles = ("python", "python_framework", "fs_usage", "ps", "sysctl", "lsof",
             "kernel_reader", "lane", "entry")
    tools = {name: dict(path=paths.get(name, "/usr/local/bin/" + name),
                        sha256=hashlib.sha256(("tool:" + paths.get(
                            name, "/usr/local/bin/" + name)).encode()).hexdigest())
             for name in roles}
    parent = dict(path="/private/tmp", device=7, inode=9, uid=503, mode=0o700)
    sudo = dict(path="/usr/bin/sudo", device=1, inode=2, size=3, mtime_ns=4,
                uid=0, gid=0, mode=0o4511)
    host = dict(uid=503, arch="arm64", release="25.6.0", build="25G83",
                boot="34b11da5-8cfc-4f92-a0c0-ae2720af621a")
    packet = dict(version=1, host=host, source_commit="b" * 40, source_root=root,
                  source_manifest=manifest, tools=tools, sudo_stat=sudo,
                  environment=copy.deepcopy(packet_api.ENVIRONMENT), parent=parent,
                  case_name="pid-cal-a1b2c3d4", budgets=copy.deepcopy(packet_api.BUDGETS),
                  trace_prefix=list(packet_api.TRACE_PREFIX),
                  identity_provider=packet_api.PROVIDER,
                  format_profile="source-candidate-1042.120.1")
    context = dict(host=copy.deepcopy(host), **host, source_commit=packet["source_commit"],
                   environment=copy.deepcopy(packet_api.ENVIRONMENT),
                   identity_provider=packet_api.PROVIDER, sudo_stat=copy.deepcopy(sudo))

    def read_file(path):
        name = path.removeprefix(root + "/")
        return contents[name] if name in contents else ("tool:" + path).encode()

    def inspect_parent(path):
        return dict(parent, path=path)

    return packet, context, read_file, inspect_parent


class PacketTests(unittest.TestCase):
    def test_validated_descriptor_cannot_claim_or_authorize_launch(self):
        packet, context, read_file, inspect_parent = packet_fixture()
        observations = []

        def read(path):
            observations.append(("read_file", path))
            return read_file(path)

        def parent(path):
            observations.append(("inspect_parent", path))
            return inspect_parent(path)

        result = validate(packet, context=context, read_file=read,
                          inspect_parent=parent)
        self.assertTrue(result["validated"])
        self.assertFalse(result["launch_authorized"])
        self.assertEqual(result["claim"], "not_created")
        self.assertEqual(result["authentication"],
                         "required_in_same_uid503_controlling_terminal")
        self.assertTrue(observations)
        self.assertTrue(all(kind in {"read_file", "inspect_parent"}
                            for kind, _path in observations))

    def test_environment_uid_pin_and_parent_changes_refuse(self):
        packet, context, read_file, inspect_parent = packet_fixture()
        for changed in (dict(context, uid=502),
                        dict(context, environment={"PATH": "/tmp"}),
                        dict(context, source_commit="c" * 40)):
            with self.subTest(context=changed), self.assertRaises(Refusal):
                validate(packet, context=changed, read_file=read_file,
                         inspect_parent=inspect_parent)
        with self.assertRaises(Refusal):
            validate(packet, context=context, read_file=lambda _path: b"changed",
                     inspect_parent=inspect_parent)
        with self.assertRaises(Refusal):
            validate(packet, context=context, read_file=read_file,
                     inspect_parent=lambda path: dict(packet["parent"], inode=10))

    def test_closed_shape_and_hostile_parent_refuse(self):
        packet, context, read_file, inspect_parent = packet_fixture()
        with self.assertRaises(Refusal):
            validate(dict(packet, launch=True), context=context, read_file=read_file,
                     inspect_parent=inspect_parent)
        changed = copy.deepcopy(packet)
        changed["parent"]["uid"] = 0
        with self.assertRaises(Refusal):
            validate(changed, context=context, read_file=read_file,
                     inspect_parent=inspect_parent)


if __name__ == "__main__":
    unittest.main()
