"""Pure, captured-source imports for a dedicated verified packet interpreter.

This validates reviewed source; it is not a sandbox for untrusted Python.
"""
import ast
import hashlib
import importlib.abc
import importlib.util
import json
import re
import sys
from types import FunctionType, MappingProxyType


class ClosureError(RuntimeError):
    """The captured closure or its interpreter ownership is not admissible."""


_DENIED = frozenset(('importlib', 'builtins', 'runpy', 'pkgutil', 'zipimport',
                     'ctypes', 'marshal', 'pickle', 'code', 'codeop', '_thread'))
_NAME = re.compile(r'[A-Za-z_][A-Za-z_0-9]*\.py\Z', re.ASCII)
_TOKEN = re.compile(r'([A-Za-z_][A-Za-z_0-9]*):([A-Za-z_][A-Za-z_0-9]*)\Z', re.ASCII)
_SHA = re.compile(r'[0-9a-f]{64}\Z', re.ASCII)


def _pairs(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ClosureError('duplicate manifest key')
        result[key] = value
    return result


class _Guard:
    def find_spec(self, fullname, path=None, target=None):
        if fullname == 'd16_runtime' or fullname.startswith('d16_runtime.'):
            raise ClosureError('reserved closure is retired')
        return None


class VerifiedClosure(importlib.abc.MetaPathFinder, importlib.abc.Loader):
    """Load only immutable captured bytes; dependencies can be isolated in tests.

    Synthetic mode requires all interpreter-state dependencies to be supplied.
    Entry targets are manifest-pinned ``module:function`` tokens, not caller input.
    """

    def __init__(self, manifest_bytes, expected_manifest_sha256, sources, *,
                 registry=None, finders=None, thread_ids=None,
                 python_version=None, synthetic=False):
        if synthetic and any(x is None for x in (registry, finders, thread_ids, python_version)):
            raise ClosureError('synthetic scope requires isolated dependencies')
        if not synthetic and any(x is not None for x in (registry, finders, thread_ids, python_version)):
            raise ClosureError('dependency injection requires synthetic scope')
        self.registry = sys.modules if registry is None else registry
        self.finders = sys.meta_path if finders is None else finders
        self.thread_ids = (lambda: tuple(sorted(sys._current_frames()))) if thread_ids is None else thread_ids
        version = sys.version_info[:2] if python_version is None else python_version
        if tuple(version) != (3, 13):
            raise ClosureError('Python 3.13 required')
        if type(manifest_bytes) is not bytes or len(manifest_bytes) > 65536:
            raise ClosureError('invalid manifest bytes')
        if not isinstance(expected_manifest_sha256, str) or not _SHA.fullmatch(expected_manifest_sha256):
            raise ClosureError('invalid inline digest')
        if hashlib.sha256(manifest_bytes).hexdigest() != expected_manifest_sha256:
            raise ClosureError('manifest digest mismatch')
        try:
            manifest = json.loads(manifest_bytes.decode('ascii'), object_pairs_hook=_pairs,
                                  parse_constant=lambda value: (_ for _ in ()).throw(ClosureError('constant')))
            canonical = json.dumps(manifest, sort_keys=True, separators=(',', ':'), ensure_ascii=True).encode('ascii')
        except (ValueError, UnicodeError, TypeError) as exc:
            raise ClosureError('invalid manifest') from exc
        if canonical != manifest_bytes or type(manifest) is not dict or set(manifest) != {'version', 'package', 'entries', 'sources', 'allowed_stdlib'}:
            raise ClosureError('noncanonical manifest')
        if type(manifest['version']) is not int or manifest['version'] != 1 or manifest['package'] != 'd16_runtime':
            raise ClosureError('unsupported manifest')
        pins, entries, allowed = manifest['sources'], manifest['entries'], manifest['allowed_stdlib']
        if type(pins) is not dict or not 2 <= len(pins) <= 64 or '__init__.py' not in pins:
            raise ClosureError('invalid source closure')
        if any(not _NAME.fullmatch(name) or not isinstance(sha, str) or not _SHA.fullmatch(sha) for name, sha in pins.items()):
            raise ClosureError('invalid source pin')
        if type(allowed) is not list or any(type(x) is not str or not x.isascii() or not x.isidentifier() for x in allowed) or allowed != sorted(set(allowed)) or set(allowed) & _DENIED:
            raise ClosureError('invalid stdlib allowlist')
        if any(name not in sys.stdlib_module_names for name in allowed):
            raise ClosureError('nonstdlib allowlist member')
        if type(entries) is not dict or set(entries) != {'outer', 'guardian'}:
            raise ClosureError('missing entries')
        for mode, token in entries.items():
            match = _TOKEN.fullmatch(token) if isinstance(token, str) else None
            if not isinstance(mode, str) or not mode.isascii() or not mode.isidentifier() or not match or match[1].startswith('__') or match[2].startswith('__') or match[1] + '.py' not in pins:
                raise ClosureError('invalid entry')
        if set(sources) != set(pins):
            raise ClosureError('captured closure mismatch')
        captured = {}
        trees = {}
        for name, value in sources.items():
            if type(value) not in (bytes, bytearray, memoryview):
                raise ClosureError('source must be captured bytes')
            value = bytes(value)
            if len(value) > 128 * 1024 or hashlib.sha256(value).hexdigest() != pins[name]:
                raise ClosureError('source digest or size mismatch')
            try:
                source = value.decode('utf-8', errors='strict')
                if source.startswith('\ufeff') or any(re.match(r'^[ \t\f]*#.*?coding[:=][ \t]*[-\w.]+', line) for line in source.split('\n')[:2]):
                    raise ClosureError('source encoding declaration')
                tree = ast.parse(source)
            except (UnicodeError, SyntaxError, ValueError) as exc:
                raise ClosureError('invalid source') from exc
            self._check_ast(tree, pins, set(allowed))
            captured[name] = value
            trees[name] = tree
        if sum(map(len, captured.values())) > 4 * 1024 * 1024:
            raise ClosureError('closure too large')
        self._check_package_bindings(trees['__init__.py'], pins)
        entry_lines = {}
        for token in entries.values():
            module, function = token.split(':')
            definitions = [node for node in trees[module + '.py'].body
                           if isinstance(node, ast.FunctionDef) and node.name == function]
            if len(definitions) != 1 or definitions[0].decorator_list:
                raise ClosureError('entry must be exact undecorated top-level function')
            entry_lines[token] = definitions[0].lineno
        self.entry_lines = MappingProxyType(entry_lines)
        self.sources = MappingProxyType(captured)
        self.pins = MappingProxyType(dict(pins))
        self.entries = MappingProxyType(dict(entries))
        self.owned = {}
        self.active = False
        self.installed = False
        self.retired = False
        self.guard = _Guard()

    @staticmethod
    def _check_ast(tree, pins, allowed):
        for node in ast.walk(tree):
            if isinstance(node, ast.Name) and node.id == '__file__':
                raise ClosureError('__file__ is unavailable')
            if isinstance(node, ast.Call) and isinstance(node.func, ast.Name) and node.func.id in {'exec', 'eval', 'compile', '__import__'}:
                raise ClosureError('dynamic code call')
            if isinstance(node, ast.Import):
                if any(alias.name.split('.')[0] not in allowed for alias in node.names):
                    raise ClosureError('unapproved absolute import')
            if isinstance(node, ast.ImportFrom):
                if node.level:
                    if node.level != 1 or (node.module is not None and ('.' in node.module or node.module + '.py' not in pins or node.module == '__init__')):
                        raise ClosureError('unapproved relative import')
                    if node.module is None and any(alias.name == '*' or alias.name == '__init__' or alias.name + '.py' not in pins for alias in node.names):
                        raise ClosureError('unapproved relative member')
                elif not node.module or node.module.split('.')[0] not in allowed:
                    raise ClosureError('unapproved absolute import')

    @staticmethod
    def _check_package_bindings(tree, pins):
        """Refuse package attributes that can shadow a manifest submodule.

        Conservatively inspect nested stores too, including global writes and
        control-flow targets, rather than infer whether a branch will execute.
        The sole allowed binding is its exact relative submodule import.
        """
        modules = {name[:-3] for name in pins if name != '__init__.py'}
        for node in ast.walk(tree):
            bound = set()
            if isinstance(node, ast.Name) and isinstance(node.ctx, (ast.Store, ast.Del)):
                bound.add(node.id)
            elif isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
                bound.add(node.name)
            elif isinstance(node, (ast.Global, ast.Nonlocal)):
                bound.update(node.names)
            elif isinstance(node, ast.ExceptHandler) and node.name:
                bound.add(node.name)
            elif isinstance(node, (ast.MatchAs, ast.MatchStar)) and node.name:
                bound.add(node.name)
            elif isinstance(node, ast.MatchMapping) and node.rest:
                bound.add(node.rest)
            elif isinstance(node, (ast.Import, ast.ImportFrom)):
                for alias in node.names:
                    binding = alias.asname or alias.name.split('.')[0]
                    if (isinstance(node, ast.ImportFrom) and node.level == 1
                            and node.module is None and alias.asname is None):
                        continue
                    bound.add(binding)
            if bound & modules:
                raise ClosureError('package binding shadows manifest module')

    def install(self):
        if self.installed or self.retired or len(tuple(self.thread_ids())) != 1:
            raise ClosureError('closure requires dedicated single thread')
        if any(name == 'd16_runtime' or name.startswith('d16_runtime.') for name in self.registry):
            raise ClosureError('reserved registry occupied')
        for finder in tuple(self.finders):
            for name in self.sources:
                fullname = 'd16_runtime' if name == '__init__.py' else 'd16_runtime.' + name[:-3]
                if hasattr(finder, 'find_spec') and finder.find_spec(fullname, [] if '.' in fullname else None) is not None:
                    raise ClosureError('reserved finder occupied')
        self.initial_threads = tuple(self.thread_ids())
        self.initial_finders = tuple(self.finders)
        self.finders.insert(0, self)
        self.installed = True
        return self

    def find_spec(self, fullname, path=None, target=None):
        if fullname != 'd16_runtime' and not fullname.startswith('d16_runtime.'):
            return None
        name = '__init__.py' if fullname == 'd16_runtime' else fullname[len('d16_runtime.'):] + '.py'
        if fullname == 'd16_runtime.__init__' or not self.installed or self.retired or name not in self.sources:
            raise ClosureError('unmanifested reserved import')
        spec = importlib.util.spec_from_loader(fullname, self, origin='<' + fullname + '>', is_package=fullname == 'd16_runtime')
        spec.has_location = False
        if fullname == 'd16_runtime':
            spec.submodule_search_locations = []
        return spec

    def create_module(self, spec):
        return None

    def exec_module(self, module):
        fullname = module.__name__
        name = '__init__.py' if fullname == 'd16_runtime' else fullname[len('d16_runtime.'):] + '.py'
        if fullname == 'd16_runtime.__init__' or name not in self.sources or self.registry.get(fullname) is not module or fullname in self.owned:
            raise ClosureError('foreign module identity')
        self.owned[fullname] = module
        value = self.sources[name]
        if hashlib.sha256(value).hexdigest() != self.pins[name]:
            raise ClosureError('captured digest changed')
        try:
            exec(compile(value.decode('utf-8'), '<' + fullname + '>', 'exec', dont_inherit=True), module.__dict__)
        except BaseException as original:
            try:
                self._clear_owned()
            except BaseException as cleanup:
                original.add_note('Closure partial cleanup refused: ' + str(cleanup))
            raise

    def _clear_owned(self):
        foreign = False
        for name, module in tuple(self.owned.items()):
            if self.registry.get(name) is module:
                del self.registry[name]
            elif name in self.registry:
                foreign = True
        if foreign:
            raise ClosureError('foreign replacement retained')

    def resolve(self, mode):
        """Resolve only a pinned target; caller must retain ownership until retire.

        The owner bootstrap may supply its separately verified typed context to
        the returned callable. Resolution alone does not retire the closure.
        """
        if mode not in self.entries or not self.installed or self.retired:
            raise ClosureError('unavailable entry')
        module, function = self.entries[mode].split(':')
        loaded = __import__('d16_runtime.' + module, fromlist=[function])
        if self.owned.get(loaded.__name__) is not loaded:
            raise ClosureError('entry module not closure-owned')
        target = getattr(loaded, function)
        if (type(target) is not FunctionType
                or target.__module__ != loaded.__name__
                or target.__name__ != function
                or target.__code__.co_filename != '<' + loaded.__name__ + '>'
                or target.__code__.co_firstlineno != self.entry_lines[self.entries[mode]]):
            raise ClosureError('entry is not captured function')
        def invoke(*args, **kwargs):
            if self.active or self.retired:
                raise ClosureError('entry already active or retired')
            self.active = True
            try:
                return target(*args, **kwargs)
            finally:
                self.active = False
        return invoke

    def run(self, mode):
        if self.active:
            raise ClosureError('entry already active')
        try:
            result = self.resolve(mode)()
        except BaseException as original:
            self.active = False
            try:
                self.retire()
            except BaseException as retirement:
                original.add_note('Closure retirement refused: ' + str(retirement))
            raise
        else:
            self.active = False
            self.retire()
            return result

    def retire(self):
        if not self.installed or self.retired or self.active or tuple(self.thread_ids()) != self.initial_threads:
            raise ClosureError('active or unresolved ownership; finder retained')
        if tuple(self.finders) != (self,) + self.initial_finders:
            raise ClosureError('finder ordering changed; finder retained')
        if any((name == 'd16_runtime' or name.startswith('d16_runtime.')) and self.owned.get(name) is not module for name, module in self.registry.items()):
            raise ClosureError('foreign reserved module retained')
        self._clear_owned()
        self.finders[0] = self.guard
        self.retired = True
