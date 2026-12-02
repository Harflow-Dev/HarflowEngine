"""One healthy stdout checkpoint, with cooperative-only control and one deadline."""
import os
import selectors
import time
from .output_capture import checkpoint, PublicationPending
from .policy import CustodyError
from .protocol import finite_json


def driver_live(guardian, deadline):
    if time.monotonic() >= deadline:
        raise CustodyError('output phase deadline')
    if guardian.driver.select(0):
        raise CustodyError('driver EOF or unexpected input during output control')


def _wait_checkpoint(guardian, deadline, previous=None, expected_length=None):
    while True:
        driver_live(guardian, deadline)
        try:
            options = ({'mounted_layout': guardian.spec['mounted_layout']}
                       if guardian.spec.get('mounted_layout') is not None else {})
            result = checkpoint(guardian.base, guardian.binding, guardian.roles, previous, **options)
            driver_live(guardian, deadline)
            if expected_length is not None:
                if result['stdout']['length'] > expected_length:
                    raise CustodyError('stdout exceeds completed pipe writes')
                if result['stdout']['length'] < expected_length:
                    raise PublicationPending('controlled stdout progress pending')
            return result
        except PublicationPending:
            if guardian.driver.select(min(.05, max(0, deadline - time.monotonic()))):
                raise CustodyError('driver disconnected during capture wait')


def _reply(guardian, deadline):
    data = bytearray()
    with selectors.DefaultSelector() as selector:
        selector.register(guardian.control, selectors.EVENT_READ)
        while True:
            driver_live(guardian, deadline)
            if not selector.select(min(.05, max(0, deadline - time.monotonic()))):
                continue
            chunk = os.read(guardian.control.fileno(), 1)
            if not chunk:
                raise CustodyError('fake control EOF')
            if chunk == b'\n':
                driver_live(guardian, deadline)
                return bytes(data)
            data.extend(chunk)
            if len(data) > 128:
                raise CustodyError('fake reply cap')


def _audit(guardian, stage, value):
    public = {key: ({k: v for k, v in item.items() if k != 'data'}
                    if key in ('stdout', 'stderr') else item) for key, item in value.items()}
    guardian.audit.write('output-checkpoint', stage=stage, **public)


def _frames(value):
    data = value['stdout']['data']
    if not data.endswith(b'\n'):
        raise CustodyError('incomplete stdout frame')
    return [finite_json(line, cap=16384) for line in data.splitlines()]


def _layout(guardian):
    if guardian.spec.get('mounted_layout') is not None:
        from .mounted_layout import layout_checkpoint
        layout_checkpoint(guardian.base, guardian.spec['mounted_layout'])


def run_control(guardian):
    deadline = min(guardian.deadline, time.monotonic() + 90)
    guardian.observer.phase_deadline = deadline
    baseline = _wait_checkpoint(guardian, deadline, expected_length=guardian.init_length)
    frames = _frames(baseline)
    if len(frames) != 1 or frames[0].get('type') != 'system' or frames[0].get('subtype') != 'init':
        raise CustodyError('baseline init differs')
    _audit(guardian, 'baseline', baseline)
    nonce = guardian.spec['nonce']
    driver_live(guardian, deadline)
    _layout(guardian)
    guardian.control.sendall((nonce + ' output\n').encode())
    guardian.audit.write('output-gate', command=nonce + ' output')
    reply = _reply(guardian, deadline)
    prefix = (nonce + ' output-written ').encode()
    count = reply[len(prefix):] if reply.startswith(prefix) else b''
    if not count.isdigit() or count.startswith(b'0') or not 0 < int(count) < 65536:
        raise CustodyError('fake output reply differs')
    expected_length = baseline['stdout']['length'] + int(count)
    if expected_length >= 65536:
        raise CustodyError('stdout workload cap')
    guardian.audit.write('pipe-write-reply', reply=reply.decode(), persistence_claim=False)
    gated = _wait_checkpoint(guardian, deadline, baseline, expected_length)
    frames = _frames(gated)
    expected = [nonce + '-stdout-%d' % index for index in range(4)]
    if (len(frames) != 5 or [frame.get('message', {}).get('id') for frame in frames[1:]] != expected
            or any(frame.get('type') != 'assistant'
                   or frame.get('message', {}).get('content') != [{'type': 'text', 'text': 'd16 finite output'}]
                   or frame.get('session_id') != frames[0].get('session_id')
                   for frame in frames[1:]) or gated['stdout']['length'] >= 65536):
        raise CustodyError('controlled stdout frames differ')
    _audit(guardian, 'gated', gated)
    driver_live(guardian, deadline)
    _layout(guardian)
    guardian.control.sendall((nonce + ' result\n').encode())
    guardian.audit.write('result-gate', command=nonce + ' result')
    guardian.completion(deadline=deadline, release=False)
