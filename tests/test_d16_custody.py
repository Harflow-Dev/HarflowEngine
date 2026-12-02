"""Full-identity value validation used by D16 test support."""
import unittest

from d16_runtime.policy import CustodyError, Identity


BOOT = "12345678-1234-4234-8234-123456789abc"


def identity(pid, *, start=10, micros=20, boot=BOOT):
    return Identity(pid, start, micros, boot)


class IdentityTests(unittest.TestCase):
    def test_identity_requires_complete_canonical_full_identity(self):
        for args in ((1, 10, 20, BOOT), (101, 0, 20, BOOT),
                     (101, 10, 1_000_000, BOOT), (101, 10, 20, "unknown")):
            with self.subTest(args=args), self.assertRaises(CustodyError):
                Identity(*args)

    def test_identity_value_compares_every_process_and_boot_component(self):
        original = identity(101)
        self.assertEqual(original, identity(101))
        for changed in (identity(102), identity(101, start=11),
                        identity(101, micros=21),
                        identity(101, boot="aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee")):
            with self.subTest(changed=changed):
                self.assertNotEqual(original, changed)


if __name__ == "__main__":
    unittest.main()
