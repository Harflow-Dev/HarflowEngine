"""Exact helper FD correspondence to independently injected case inventory."""

import copy
import unittest

from d16_runtime.pid_trace_binding import bound_sample, case_paths
from test_d16_pid_trace_calibration import BOOT, LEASE, MARKER, TARGET, identity


PATHS = case_paths(TARGET, MARKER, LEASE)


def inventory():
    return dict(
        target=dict(path=TARGET, device=16777233, inode=709, regular=True),
        lease=dict(path=LEASE, device=16777233, inode=710, regular=True),
    )


def sample():
    return dict(helper=identity(), boot=BOOT, inventory=inventory())


class BindingTests(unittest.TestCase):
    def test_exact_target_and_distinct_lease_inventory_binds(self):
        self.assertTrue(bound_sample(sample(), PATHS))

    def test_aliased_lease_identity_refuses(self):
        value = sample()
        value["inventory"]["lease"]["device"] = value["inventory"]["target"]["device"]
        value["inventory"]["lease"]["inode"] = value["inventory"]["target"]["inode"]
        self.assertFalse(bound_sample(value, PATHS))

    def test_stable_wrong_path_inode_or_mode_refuses(self):
        mutations = (
            lambda value: value["helper"]["fds"]["A"].update(path="/private/tmp/case/other"),
            lambda value: value["helper"]["fds"]["B"].update(inode=711),
            lambda value: value["helper"]["fds"]["C"].update(access="u"),
            lambda value: value["helper"]["fds"]["L"].update(device=16777234),
        )
        for mutate in mutations:
            with self.subTest(mutate=mutate):
                value = sample()
                mutate(value)
                self.assertFalse(bound_sample(value, PATHS))

    def test_each_bookend_requires_same_independent_inventory(self):
        before = sample()
        for role, field, replacement in (
            ("target", "path", "/private/tmp/case/other"),
            ("target", "inode", 712),
            ("lease", "device", 9),
            ("lease", "inode", 713),
        ):
            with self.subTest(role=role, field=field):
                after = copy.deepcopy(before)
                after["inventory"][role][field] = replacement
                self.assertFalse(bound_sample(after, PATHS, original=before))

    def test_bool_numeric_values_and_control_fd_collisions_refuse(self):
        mutations = (
            lambda value: value["inventory"]["target"].update(device=True),
            lambda value: value["helper"]["fds"]["A"].update(fd=True),
            lambda value: value["helper"]["fds"]["B"].update(fd=0),
            lambda value: value["helper"]["fds"]["C"].update(fd=1),
            lambda value: value["helper"]["fds"]["L"].update(fd=2),
        )
        for mutate in mutations:
            with self.subTest(mutate=mutate):
                value = sample()
                mutate(value)
                self.assertFalse(bound_sample(value, PATHS))

    def test_fresh_duplicate_must_alias_b_with_reported_result(self):
        before = sample()
        after = copy.deepcopy(before)
        after["helper"]["fds"]["D"] = dict(after["helper"]["fds"]["B"], fd=7)
        self.assertTrue(bound_sample(after, PATHS, original=before, dupfd=7))

        for duplicate in (dict(after["helper"]["fds"]["B"], fd=7, inode=999),
                          dict(after["helper"]["fds"]["B"], fd=4)):
            invalid = copy.deepcopy(after)
            invalid["helper"]["fds"]["D"] = duplicate
            self.assertFalse(bound_sample(invalid, PATHS, original=before, dupfd=7))

    def test_case_paths_must_be_distinct_canonical_siblings(self):
        with self.assertRaises(ValueError):
            case_paths(TARGET, TARGET, LEASE)
        with self.assertRaises(ValueError):
            case_paths(TARGET + "/..", MARKER, LEASE)


if __name__ == "__main__":
    unittest.main()
