"""Synthetic safe-source tests for the D16 captured verified loader."""

import builtins
import hashlib
import json
import unittest
from types import ModuleType

from d16_runtime.held_writer_verified_loader import ClosureError, VerifiedClosure


def sources_default():
    return {
        "__init__.py": b"",
        "outer.py": b"from . import a\ndef main():\n    return a.value\n",
        "guardian.py": b"def run():\n    return 'guardian'\n",
        "a.py": b"from . import b\nvalue = 'a' + getattr(b, 'value', '')\n",
        "b.py": b"from . import a\nvalue = 'b'\n",
    }


def manifest_for(sources=None, *, entries=None, allowed=None):
    sources = sources_default() if sources is None else sources
    return dict(version=1, package="d16_runtime",
        entries=entries or {"outer": "outer:main", "guardian": "guardian:run"},
        sources={name: hashlib.sha256(data).hexdigest()
                 for name, data in sorted(sources.items())},
        allowed_stdlib=[] if allowed is None else allowed)


def manifest_bytes(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"),
                      ensure_ascii=True).encode("ascii")


class SyntheticImportHarness:
    """Use loader methods and a private registry; never touch sys.modules."""
    def __init__(self, closure):
        self.closure = closure
        self.original_import = builtins.__import__

    def import_module(self, fullname):
        existing = self.closure.registry.get(fullname)
        if existing is not None:
            return existing
        spec = self.closure.find_spec(fullname, [] if fullname == "d16_runtime" else [])
        module = ModuleType(fullname)
        module.__loader__ = self.closure
        module.__spec__ = spec
        module.__package__ = fullname if fullname == "d16_runtime" else "d16_runtime"
        module.__builtins__ = dict(vars(builtins), __import__=self.import_call)
        self.closure.registry[fullname] = module
        if fullname == "d16_runtime":
            module.__path__ = []
        else:
            parent = self.import_module("d16_runtime")
            setattr(parent, fullname.rsplit(".", 1)[1], module)
        try:
            self.closure.exec_module(module)
        except BaseException:
            # Match importlib's removal of the module whose execution failed.
            if self.closure.registry.get(fullname) is module:
                del self.closure.registry[fullname]
            raise
        return module

    def import_call(self, name, globals=None, locals=None, fromlist=(), level=0):
        if level:
            package = globals.get("__package__", "d16_runtime")
            fullname = package + ("." + name if name else "")
            module = self.import_module(fullname)
            for item in fromlist or ():
                if item != "*" and not hasattr(module, item):
                    self.import_module(fullname + "." + item)
            return module if fromlist else self.import_module(package)
        if name == "d16_runtime" or name.startswith("d16_runtime."):
            module = self.import_module(name)
            return module
        return self.original_import(name, globals, locals, fromlist, level)

    def install_resolver(self):
        # Only the loader instance is patched; actual interpreter import state is untouched.
        import d16_runtime.held_writer_verified_loader as module
        module.__dict__["__import__"] = self.import_call

    def restore_resolver(self):
        import d16_runtime.held_writer_verified_loader as module
        module.__dict__.pop("__import__", None)


class VerifiedLoaderTests(unittest.TestCase):
    def make_closure(self, sources=None, *, manifest=None, registry=None,
                     finders=None, thread_ids=None, python_version=(3, 13)):
        sources = sources_default() if sources is None else sources
        manifest = manifest_for(sources) if manifest is None else manifest
        raw = manifest_bytes(manifest)
        return VerifiedClosure(raw, hashlib.sha256(raw).hexdigest(), sources,
            registry={} if registry is None else registry,
            finders=[] if finders is None else finders,
            thread_ids=(lambda: (100,)) if thread_ids is None else thread_ids,
            python_version=python_version, synthetic=True)

    def test_manifest_pins_exact_sources_and_captured_bytes_are_immutable(self):
        sources = sources_default()
        sources["outer.py"] = bytearray(sources["outer.py"])
        closure = self.make_closure(sources)
        original = bytes(sources["outer.py"])
        sources["outer.py"][0] = ord("#")
        self.assertEqual(closure.sources["outer.py"], original)
        self.assertIs(type(closure.sources["outer.py"]), bytes)
        self.assertTrue(closure.resolve is not None)
        with self.assertRaises(TypeError):
            closure.sources["extra.py"] = b""

    def test_exact_manifest_digest_closure_names_and_entry_tokens_are_required(self):
        sources = sources_default()
        raw = manifest_bytes(manifest_for(sources))
        with self.assertRaises(ClosureError):
            VerifiedClosure(raw, "0" * 64, sources, synthetic=True,
                registry={}, finders=[], thread_ids=lambda: (1,), python_version=(3, 13))
        with self.assertRaises(ClosureError):
            self.make_closure({**sources, "unexpected.py": b"x=1\n"},
                              manifest=manifest_for(sources))
        with self.assertRaises(ClosureError):
            self.make_closure({name: value for name, value in sources.items()
                               if name != "b.py"}, manifest=manifest_for(sources))
        for entries in (
            {"outer": "ambient:main", "guardian": "guardian:run"},
            {"outer": "outer:__dict__", "guardian": "guardian:run"},
            {"outer": "outer:main", "guardian": "missing:run"},
        ):
            with self.subTest(entries=entries), self.assertRaises(ClosureError):
                self.make_closure(manifest=manifest_for(sources, entries=entries))
        incomplete_pins = manifest_for(sources)
        del incomplete_pins["sources"]["b.py"]
        with self.assertRaises(ClosureError):
            self.make_closure(sources, manifest=incomplete_pins)

    def test_canonical_manifest_schema_version_parser_and_injection_scope(self):
        sources = sources_default()
        base = manifest_for(sources)
        variants = []
        bad_version = dict(base, version=2)
        variants.append(manifest_bytes(bad_version))
        extra = dict(base, unexpected=True)
        variants.append(manifest_bytes(extra))
        variants.append(manifest_bytes(base).replace(b'"version":1', b'"version":1.0'))
        variants.append(manifest_bytes(base).replace(b'"version":1', b'"version":NaN'))
        duplicate = manifest_bytes(base)[:-1] + b',"version":1}'
        self.assertEqual(json.loads(duplicate)["version"], 1)
        variants.append(duplicate)
        for raw in variants:
            with self.subTest(raw=raw[:80]), self.assertRaises(ClosureError):
                VerifiedClosure(raw, hashlib.sha256(raw).hexdigest(), sources,
                    synthetic=True, registry={}, finders=[], thread_ids=lambda: (1,),
                    python_version=(3, 13))
        raw = manifest_bytes(base)
        with self.assertRaises(ClosureError):
            VerifiedClosure(raw, hashlib.sha256(raw).hexdigest(), sources,
                synthetic=True, registry={}, finders=[], thread_ids=lambda: (1,),
                python_version=(3, 12))
        with self.assertRaises(ClosureError):
            VerifiedClosure(raw, hashlib.sha256(raw).hexdigest(), sources,
                registry={}, synthetic=False)
        with self.assertRaises(ClosureError):
            VerifiedClosure(raw, hashlib.sha256(raw).hexdigest(), sources,
                synthetic=True, registry={}, finders=[], thread_ids=lambda: (1,))

    def test_encoding_import_and_dynamic_code_restrictions_fail_closed(self):
        cases = (
            ("BOM", b"\xef\xbb\xbfvalue = 1\n"),
            ("cookie", b"# coding: latin-1\nvalue = 1\n"),
            ("absolute", b"import os\n"),
            ("dynamic", b"def main():\n    return __import__('os')\n"),
            ("eval", b"eval('1')\n"),
            ("file", b"value = __file__\n"),
            ("missing_relative", b"from .missing import x\n"),
            ("dotted_relative", b"from .a.b import x\n"),
            ("parent_relative", b"from .. import x\n"),
            ("relative_init", b"from . import __init__\n"),
            ("relative_star", b"from . import *\n"),
        )
        for name, body in cases:
            with self.subTest(name=name):
                sources = sources_default()
                sources["guardian.py"] = body
                with self.assertRaises(ClosureError):
                    self.make_closure(sources)

    def test_init_package_attribute_cannot_shadow_manifest_submodule(self):
        for body in (b"a = object()\n", b"def a(): return None\n",
                     b"from . import b as a\n"):
            with self.subTest(body=body):
                sources = sources_default()
                sources["__init__.py"] = body
                with self.assertRaises(ClosureError):
                    self.make_closure(sources)

    def test_safe_stdlib_re_compile_remains_available(self):
        sources = sources_default()
        sources["guardian.py"] = b"import re\nRX = re.compile('x')\ndef run():\n    return bool(RX.match('x'))\n"
        closure = self.make_closure(sources,
            manifest=manifest_for(sources, allowed=["re"]))
        closure.install()
        harness = SyntheticImportHarness(closure)
        harness.install_resolver()
        try:
            self.assertTrue(closure.resolve("guardian")())
        finally:
            harness.restore_resolver()
        closure.retire()

    def test_install_and_pinned_entry_support_safe_cycle_without_location(self):
        closure = self.make_closure()
        closure.install()
        harness = SyntheticImportHarness(closure)
        harness.install_resolver()
        try:
            target = closure.resolve("outer")
            self.assertEqual(target(), "ab")
            self.assertEqual(closure.resolve("guardian")(), "guardian")
            self.assertEqual(closure.entries["outer"], "outer:main")
            outer = closure.owned["d16_runtime.outer"]
            self.assertNotIn("__file__", outer.__dict__)
            self.assertEqual(outer.__spec__.origin, "<d16_runtime.outer>")
            self.assertFalse(outer.__spec__.has_location)
            with self.assertRaises(ClosureError):
                closure.resolve("arbitrary")
            with self.assertRaises(ClosureError):
                closure.find_spec("d16_runtime.__init__")
        finally:
            harness.restore_resolver()
        closure.retire()
        self.assertTrue(closure.retired)
        self.assertIs(closure.finders[0], closure.guard)
        with self.assertRaises(ClosureError):
            closure.guard.find_spec("d16_runtime.outer")
        class AmbientFallback:
            def __init__(self): self.calls = 0
            def find_spec(self, fullname, path=None):
                self.calls += 1
                return None
        fallback = AmbientFallback()
        with self.assertRaises(ClosureError):
            for finder in (closure.guard, fallback):
                finder.find_spec("d16_runtime.outer")
        self.assertEqual(fallback.calls, 0)

    def test_missing_extra_and_foreign_package_occupancy_refuse_install(self):
        for name in ("d16_runtime", "d16_runtime.foreign"):
            registry = {name: object()}
            closure = self.make_closure(registry=registry)
            with self.subTest(name=name), self.assertRaises(ClosureError):
                closure.install()

        class OccupyingFinder:
            def find_spec(self, fullname, path=None):
                if fullname == "d16_runtime.outer": return object()
                return None
        finder = OccupyingFinder()
        finders = [finder]
        closure = self.make_closure(finders=finders)
        with self.assertRaises(ClosureError):
            closure.install()
        self.assertEqual(finders, [finder])

        closure = self.make_closure()
        closure.install()
        closure.finders.append(object())
        with self.assertRaises(ClosureError):
            closure.retire()
        self.assertTrue(closure.installed)
        self.assertFalse(closure.retired)

    def test_partial_import_failure_clears_only_owned_modules_and_preserves_error(self):
        sources = sources_default()
        sources["outer.py"] = (b"from . import a\ndef main(): return None\n"
                                b"raise LookupError('original import failure')\n")
        closure = self.make_closure(sources)
        closure.install()
        harness = SyntheticImportHarness(closure)
        harness.install_resolver()
        try:
            with self.assertRaisesRegex(LookupError, "original import failure"):
                closure.resolve("outer")
            self.assertEqual(closure.registry, {})
            self.assertEqual(set(closure.owned), {
                "d16_runtime", "d16_runtime.outer", "d16_runtime.a", "d16_runtime.b"})
        finally:
            harness.restore_resolver()
        closure.retire()
        self.assertIs(closure.finders[0], closure.guard)

    def test_rehash_before_execution_rejects_mutated_captured_bytes(self):
        closure = self.make_closure()
        closure.install()
        harness = SyntheticImportHarness(closure)
        harness.install_resolver()
        try:
            closure.sources = dict(closure.sources)
            closure.sources["outer.py"] = b"def main(): return 'tampered'\n"
            with self.assertRaises(ClosureError):
                harness.import_module("d16_runtime.outer")
            self.assertNotIn("d16_runtime.outer", closure.registry)
        finally:
            harness.restore_resolver()
        closure.retire()

    def test_foreign_replacement_thread_and_active_entry_prevent_retirement(self):
        registry = {}
        finders = []
        thread = [100]
        closure = self.make_closure(registry=registry, finders=finders,
                                    thread_ids=lambda: tuple(thread))
        closure.install()
        harness = SyntheticImportHarness(closure)
        harness.install_resolver()
        try:
            module = harness.import_module("d16_runtime.outer")
            registry["d16_runtime.outer"] = object()
            with self.assertRaises(ClosureError):
                closure.retire()
            self.assertIn("d16_runtime.outer", registry)
            self.assertIs(finders[0], closure)
        finally:
            harness.restore_resolver()

        # A fresh closure demonstrates thread refusal without importing modules.
        thread[:] = [100]
        closure = self.make_closure(thread_ids=lambda: tuple(thread))
        closure.install()
        thread.append(101)
        with self.assertRaises(ClosureError):
            closure.retire()
        self.assertIs(closure.finders[0], closure)

    def test_run_preserves_entry_exception_and_retirement_failure_note(self):
        sources = sources_default()
        sources["outer.py"] = b"def main():\n    raise RuntimeError('entry failure')\n"
        closure = self.make_closure(sources)
        closure.install()
        harness = SyntheticImportHarness(closure)
        harness.install_resolver()
        try:
            with self.assertRaisesRegex(RuntimeError, "entry failure") as caught:
                closure.run("outer")
            self.assertEqual(closure.finders[0], closure.guard)
            self.assertTrue(closure.retired)
            self.assertEqual(getattr(caught.exception, "__notes__", []), [])
        finally:
            harness.restore_resolver()

        sources["outer.py"] = b"def main():\n    raise KeyboardInterrupt('original interrupt')\n"
        thread = [100]
        calls = [0]
        def changing_threads():
            calls[0] += 1
            return (100,) if calls[0] <= 2 else (100, 101)
        closure = self.make_closure(sources, thread_ids=changing_threads)
        closure.install()
        harness = SyntheticImportHarness(closure)
        harness.install_resolver()
        try:
            with self.assertRaisesRegex(KeyboardInterrupt, "original interrupt") as caught:
                closure.run("outer")
            self.assertEqual(len(caught.exception.__notes__), 1)
            self.assertIn("finder retained", caught.exception.__notes__[0])
            self.assertIs(closure.finders[0], closure)
            self.assertFalse(closure.retired)
        finally:
            harness.restore_resolver()

    def test_external_dunder_and_alias_callables_are_not_valid_entries(self):
        sources = sources_default()
        sources["outer.py"] = (b"def main(): return 'ok'\n"
                                b"def helper(): return 'helper'\n"
                                b"alias = helper\n")
        closure = self.make_closure(sources)
        closure.install()
        harness = SyntheticImportHarness(closure)
        harness.install_resolver()
        try:
            outer = harness.import_module("d16_runtime.outer")
            original = outer.main
            outer.main = builtins.print
            with self.assertRaises(ClosureError):
                closure.resolve("outer")
            outer.main = outer.__getattribute__
            with self.assertRaises(ClosureError):
                closure.resolve("outer")
            outer.main = outer.helper
            with self.assertRaises(ClosureError):
                closure.resolve("outer")
            outer.main = outer.alias
            with self.assertRaises(ClosureError):
                closure.resolve("outer")
            outer.main = original
            self.assertEqual(closure.resolve("outer")(), "ok")
        finally:
            harness.restore_resolver()
        closure.retire()

        for token in ("outer:__dict__", "__init__:main"):
            with self.subTest(token=token), self.assertRaises(ClosureError):
                self.make_closure(manifest=manifest_for(sources,
                    entries={"outer": token, "guardian": "guardian:run"}))


if __name__ == "__main__":
    unittest.main()
