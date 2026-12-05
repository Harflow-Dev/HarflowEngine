"""Fake-only tests for the fixed healthy case-spec policy."""

import hashlib
import json
from pathlib import Path
import tempfile
import unittest
from types import SimpleNamespace
from unittest import mock

from d16_runtime import held_guardian_system_core as guardian_core
from d16_runtime import held_guardian_system as legacy_guardian
from d16_runtime.held_case_spec import load_healthy_spec


def case_fixture(root, *, mode='output-control', mounted_layout=None):
    base = Path(root).resolve() / 'private-case'
    base.mkdir(mode=0o700)
    base.chmod(0o700)
    (base / 'bin').mkdir(mode=0o700)
    nonce = 'c' * 32
    (base / '.d16-case').write_text(nonce, encoding='ascii')
    tools = {}
    for name, content in (('ctl', b'fake ctl\n'), ('observer', b'fake observer\n'),
                          ('fake', b'fake agent\n')):
        path = base / 'bin' / ('claude' if name == 'fake' else name)
        path.write_bytes(content)
        path.chmod(0o700)
        tools[name] = path
    spec = dict(mode=mode, nonce=nonce, ctl=str(tools['ctl']),
        ctl_sha256=hashlib.sha256(tools['ctl'].read_bytes()).hexdigest(),
        observer=str(tools['observer']),
        observer_sha256=hashlib.sha256(tools['observer'].read_bytes()).hexdigest(),
        fake_sha256=hashlib.sha256(tools['fake'].read_bytes()).hexdigest())
    if mounted_layout is not None:
        spec['mounted_layout'] = mounted_layout
    spec_path = base / 'spec.json'
    spec_path.write_text(json.dumps(spec, sort_keys=True), encoding='ascii')
    spec_path.chmod(0o600)

    loaded_effect_spec = dict(spec, base=base, ctl=tools['ctl'],
        observer=tools['observer'], fake=tools['fake'],
        fake_interpreter='/private/fake-python', fake_interpreter_sha256='d'*64,
        kernel_reader='/private/fake-kernel', kernel_reader_sha256='e'*64)
    recorder_path = base.parent / 'private-recorder'
    recorder = SimpleNamespace(admit=mock.Mock(), paths={'case': base,
        'recorder': recorder_path}, pins={'case': (1, 10, 503, 0o40700),
        'recorder': (1, 20, 503, 0o40700)}, check=mock.Mock())
    effects = SimpleNamespace(spec=loaded_effect_spec, recorder=recorder,
        pin=mock.Mock(), clock=lambda: 10.0, children=[])
    return base, tools, spec_path, spec, effects


class HealthyCaseSpecTests(unittest.TestCase):
    def test_fixed_entry_accepts_nonmounted_output_control_spec(self):
        with tempfile.TemporaryDirectory() as directory:
            base, _tools, path, disk_spec, effects = case_fixture(directory)
            loaded = load_healthy_spec(path)
            self.assertEqual(loaded['mode'], 'output-control')
            self.assertEqual(loaded['base'], base)
            self.assertNotIn('mounted_layout', loaded)

            host = SimpleNamespace(registry=SimpleNamespace(originals=[]))
            guardian = SimpleNamespace(birth=10.0, run=lambda: SimpleNamespace(
                reasons=(), qualification_candidate=False, return_allowed=True))
            with mock.patch.object(guardian_core, 'preflight'), \
                 mock.patch.object(guardian_core, 'publish', return_value=False):
                result = legacy_guardian.run_bound(path, expected_parent={},
                    expected_boot='boot-test', prespawn_ns=10_000_000_000,
                    expected_groups=(), effects=effects, load_spec=load_healthy_spec,
                    host_factory=lambda *_args: host,
                    guardian_factory=lambda *_args: guardian,
                    hold_factory=lambda: SimpleNamespace(wait=lambda: None))
            self.assertEqual(result, 76)
            self.assertEqual(effects.spec['mode'], disk_spec['mode'])
            self.assertEqual(effects.recorder.admit.call_count, 1)
            self.assertEqual(effects.recorder.check.call_args_list,
                             [mock.call('case'), mock.call('recorder')])
            self.assertEqual(effects.pin.call_count, 2)

    def test_fixed_entry_binds_the_exact_healthy_reader_at_the_core_seam(self):
        with tempfile.TemporaryDirectory() as directory:
            _base, _tools, path, _spec, effects = case_fixture(directory)
            with mock.patch.object(guardian_core, '_run_bound', return_value=79) as run:
                result = guardian_core.run_bound(path, expected_parent={'pid': 44},
                    expected_boot='boot-test', prespawn_ns=123,
                    expected_groups={'gid': 1, 'egid': 1, 'supplementary': []},
                    effects=effects)
            self.assertEqual(result, 79)
            run.assert_called_once()
            self.assertIs(run.call_args.kwargs['load_spec'], load_healthy_spec)
            self.assertEqual(run.call_args.kwargs['expected_parent'], {'pid': 44})
            self.assertIs(run.call_args.kwargs['effects'], effects)

    def test_fixed_entry_refuses_mounted_overlay_before_host_construction(self):
        with tempfile.TemporaryDirectory() as directory:
            _base, _tools, path, _spec, effects = case_fixture(
                directory, mounted_layout={'payload': {'device': 99}})
            with mock.patch.object(guardian_core, 'preflight'), \
                 mock.patch.object(guardian_core, 'publish') as publish:
                result = guardian_core.run_bound(path, expected_parent={},
                    expected_boot='boot-test', prespawn_ns=10_000_000_000,
                    expected_groups=(), effects=effects)
            self.assertEqual(result, 65)
            effects.pin.assert_not_called()
            publish.assert_not_called()

    def test_fixed_entry_rejects_non_output_control_mode(self):
        with tempfile.TemporaryDirectory() as directory:
            _base, _tools, path, _spec, effects = case_fixture(directory, mode='normal')
            with mock.patch.object(guardian_core, 'preflight'):
                result = guardian_core.run_bound(path, expected_parent={},
                    expected_boot='boot-test', prespawn_ns=10_000_000_000,
                    expected_groups=(), effects=effects)
            self.assertEqual(result, 65)
            effects.pin.assert_not_called()


if __name__ == '__main__':
    unittest.main()
