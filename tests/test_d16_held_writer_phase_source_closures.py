"""Synthetic verified-source checks for the three fixed phase modules.

This bounded test manifest pins the real branch and shared-core sources while
using inert placeholders for their unrelated implementation dependencies. It
is not the complete host launcher closure or evidence of deployed loading.
"""

import ast
import hashlib
import json
from pathlib import Path
import unittest

from d16_runtime.held_writer_verified_loader import VerifiedClosure


PACKAGE = Path(__file__).parent / 'd16_runtime'
REAL_SOURCE_SHA256 = {
    '__init__.py': '5cc811bffcfc9a5292463f3b0aacb3dbd91615a515e351264dd58ce942e74b15',
    'held_writer_wrapper_phase.py': '3e7a90637160006df9b07fd7d7f557fd6c367ec386254195807642f6183f40c6',
    'held_writer_inner_phase.py': '06bcc7faa77b93243ce6b14ee20f8d33e6497455bc0e5fd6bdae1d872493fecc',
    'held_writer_guardian_phase.py': 'e32738f22d650f75340ccdba47c25ee23ccb50171a0b23d47aa99d7c71f4a34d',
    'held_writer_phase_core.py': 'b6e7aa9a6910e16a4bfb4d8c40121327e87789e4eb893a1ea5fd98dd2a1c6198',
}
BRANCHES = ('held_writer_wrapper_phase', 'held_writer_inner_phase',
            'held_writer_guardian_phase', 'held_writer_phase_core')
GUARDIAN_CORE_SHA256 = {
    'held_guardian_system_core.py': '549268b5af72b2e07497e9f297feef3254bdf053a2a4890430f74a88f135694e',
    'held_output_capture_core.py': '2cb4526551e814a3d01edc7ff28b6e451d47756166962c9f47d5b324e9073ddb',
    'held_case_spec.py': '836e2a1cea7e73a87222bbd310b6abb24b1c0186e7162259f789ae3130db142f',
}


def source_closure(entry_outer):
    sources = {'__init__.py': (PACKAGE / '__init__.py').read_bytes()}
    for name in BRANCHES:
        sources[name + '.py'] = (PACKAGE / (name + '.py')).read_bytes()

    # Validate every real branch source and derive only its direct imports.
    modules = set(BRANCHES)
    allowed_stdlib = set()
    for name in BRANCHES + ('__init__',):
        tree = ast.parse(sources[name + '.py'])
        for node in ast.walk(tree):
            if isinstance(node, ast.Import):
                allowed_stdlib.update(alias.name.split('.')[0] for alias in node.names)
            elif isinstance(node, ast.ImportFrom):
                if node.level == 1:
                    if node.module:
                        modules.add(node.module)
                    else:
                        modules.update(alias.name for alias in node.names)
                elif node.module:
                    allowed_stdlib.add(node.module.split('.')[0])

    # Dependencies outside the phase branch are inert AST placeholders; each
    # actual phase/core source above remains byte-pinned and fully parsed.
    for name in modules - set(BRANCHES):
        sources.setdefault(name + '.py', b'')
    manifest = dict(version=1, package='d16_runtime',
        entries={'outer': entry_outer, 'guardian': 'held_writer_guardian_phase:guardian'},
        sources={name: hashlib.sha256(value).hexdigest()
                 for name, value in sorted(sources.items())},
        allowed_stdlib=sorted(allowed_stdlib))
    raw = json.dumps(manifest, sort_keys=True, separators=(',', ':'),
                     ensure_ascii=True).encode('ascii')
    closure = VerifiedClosure(raw, hashlib.sha256(raw).hexdigest(), sources,
        registry={}, finders=[], thread_ids=lambda: (100,),
        python_version=(3, 13), synthetic=True)
    return closure, manifest


def guardian_source_closure():
    sources_root = PACKAGE
    modules = {'__init__'}
    pending = ['held_writer_guardian_phase']
    allowed_stdlib = set()
    while pending:
        module = pending.pop()
        if module in modules:
            continue
        modules.add(module)
        source = (sources_root / (module + '.py')).read_bytes()
        tree = ast.parse(source)
        for node in ast.walk(tree):
            if isinstance(node, ast.Import):
                allowed_stdlib.update(alias.name.split('.')[0] for alias in node.names)
            elif isinstance(node, ast.ImportFrom):
                if node.level == 1:
                    if node.module:
                        pending.append(node.module)
                    else:
                        pending.extend(alias.name for alias in node.names
                            if (sources_root / (alias.name + '.py')).exists())
                elif node.module:
                    allowed_stdlib.add(node.module.split('.')[0])
    captured = {('__init__.py' if module == '__init__' else module + '.py'):
                (sources_root / ('__init__.py' if module == '__init__' else module + '.py')).read_bytes()
                for module in sorted(modules)}
    manifest = dict(version=1, package='d16_runtime',
        entries={'outer': 'held_writer_guardian_phase:outer',
                 'guardian': 'held_writer_guardian_phase:guardian'},
        sources={name: hashlib.sha256(data).hexdigest()
                 for name, data in sorted(captured.items())},
        allowed_stdlib=sorted(allowed_stdlib))
    raw = json.dumps(manifest, sort_keys=True, separators=(',', ':'),
                     ensure_ascii=True).encode('ascii')
    closure = VerifiedClosure(raw, hashlib.sha256(raw).hexdigest(), captured,
        registry={}, finders=[], thread_ids=lambda: (100,),
        python_version=(3, 13), synthetic=True)
    return closure, modules, allowed_stdlib


class FixedPhaseSourceClosureTests(unittest.TestCase):
    def test_branch_bytes_are_pinned_and_exact_role_entries_validate(self):
        self.assertEqual(len(REAL_SOURCE_SHA256), 5)
        for name, expected in REAL_SOURCE_SHA256.items():
            with self.subTest(source=name):
                self.assertEqual(hashlib.sha256((PACKAGE / name).read_bytes()).hexdigest(),
                                 expected)

        wrapper, wrapper_manifest = source_closure('held_writer_wrapper_phase:outer')
        inner, inner_manifest = source_closure('held_writer_inner_phase:outer')
        self.assertEqual(wrapper.entries, {
            'outer': 'held_writer_wrapper_phase:outer',
            'guardian': 'held_writer_guardian_phase:guardian'})
        self.assertEqual(inner.entries, {
            'outer': 'held_writer_inner_phase:outer',
            'guardian': 'held_writer_guardian_phase:guardian'})
        self.assertEqual(set(wrapper.sources), set(wrapper_manifest['sources']))
        self.assertEqual(set(inner.sources), set(inner_manifest['sources']))
        self.assertEqual(len(wrapper.sources), 13)  # Includes __init__.py.
        self.assertEqual(len(inner.sources), 13)
        self.assertEqual(wrapper_manifest['allowed_stdlib'], ['dataclasses'])
        self.assertEqual(inner_manifest['allowed_stdlib'], ['dataclasses'])
        self.assertEqual(wrapper_manifest['sources']['held_writer_wrapper_phase.py'],
                         REAL_SOURCE_SHA256['held_writer_wrapper_phase.py'])
        self.assertEqual(wrapper_manifest['sources']['held_writer_inner_phase.py'],
                         REAL_SOURCE_SHA256['held_writer_inner_phase.py'])
        self.assertEqual(wrapper_manifest['sources']['held_writer_guardian_phase.py'],
                         REAL_SOURCE_SHA256['held_writer_guardian_phase.py'])

    def test_source_entry_names_are_the_fixed_role_functions(self):
        expectations = {
            'held_writer_wrapper_phase.py': {'outer', 'guardian'},
            'held_writer_inner_phase.py': {'outer', 'guardian'},
            'held_writer_guardian_phase.py': {'outer', 'guardian'},
        }
        for filename, names in expectations.items():
            tree = ast.parse((PACKAGE / filename).read_bytes())
            functions = {node.name for node in tree.body if isinstance(node, ast.FunctionDef)}
            self.assertTrue(names <= functions)

        wrapper, _ = source_closure('held_writer_wrapper_phase:outer')
        inner, _ = source_closure('held_writer_inner_phase:outer')
        self.assertEqual(wrapper.entries['outer'], 'held_writer_wrapper_phase:outer')
        self.assertEqual(inner.entries['outer'], 'held_writer_inner_phase:outer')

    def test_guardian_core_closure_validates_all_sources_without_legacy_or_mounted_aliases(self):
        closure, modules, allowed = guardian_source_closure()
        self.assertEqual(len(modules), 26)  # Includes __init__.py.
        self.assertEqual(closure.entries, {
            'outer': 'held_writer_guardian_phase:outer',
            'guardian': 'held_writer_guardian_phase:guardian'})
        self.assertIn('held_writer_guardian_phase', modules)
        self.assertIn('held_writer_phase_core', modules)
        self.assertIn('held_output_capture_core', modules)
        self.assertIn('held_case_spec', modules)
        self.assertFalse({'held_guardian_system', 'case', 'output_capture', 'mounted',
                          'mounted_layout', 'mounted_packet'} & modules)
        self.assertEqual(set(closure.sources), set(closure.pins))
        self.assertTrue(allowed)
        for filename, expected in GUARDIAN_CORE_SHA256.items():
            self.assertEqual(hashlib.sha256((PACKAGE / filename).read_bytes()).hexdigest(),
                             expected)
            self.assertEqual(closure.pins[filename], expected)


if __name__ == '__main__':
    unittest.main()
