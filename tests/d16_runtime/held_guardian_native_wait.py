"""Injected guardian-original native waits and bounded retained projection."""
import os
import signal
from types import MappingProxyType
from .held_writer_native_wait import NativeWait
from .policy import CustodyError

KEYS = {'original_type', 'waitpid', 'now_ns', 'park', 'interruption'}


def freeze(supplied):
    if supplied is None:
        return None
    if type(supplied) is not dict or set(supplied) != KEYS:
        raise CustodyError('guardian native wait configuration')
    config = dict(supplied)
    if (not isinstance(config['original_type'], type)
            or not all(callable(config[k]) for k in ('waitpid', 'now_ns', 'park'))
            or not all(callable(getattr(config['interruption'], k, None))
                       for k in ('check', 'call', 'wrap'))):
        raise CustodyError('guardian native wait configuration')
    return MappingProxyType(config)


def configure(registry, supplied, *, frozen=False):
    registry.expect_native_wait = supplied is not None
    registry.native_config = supplied if frozen else freeze(supplied)
    registry._native_mode = registry.expect_native_wait
    registry._bound_native_config = registry.native_config
    registry._native_policy_error = None


def check(registry):
    mode = registry._native_mode
    mismatch = (registry.expect_native_wait is not mode
                or registry.native_config is not registry._bound_native_config)
    if 'native_wait' in vars(registry):
        mismatch |= registry.native_wait is not registry._bound_native_config
    effects = getattr(registry, 'fx', None)
    if effects is not None and '_native_mode' in vars(effects):
        mismatch |= (effects._native_mode is not mode
                     or effects.expect_native_wait is not mode
                     or effects.native_wait is not registry._bound_native_config
                     or effects.native_config is not registry._bound_native_config)
    if mismatch or registry._native_policy_error is not None:
        registry._native_policy_error = 'guardian native wait policy changed'
        raise CustodyError(registry._native_policy_error)
    return mode


def active(owned):
    if owned.registry is not owned._native_registry:
        owned._native_policy_error = 'guardian native registry changed'
        raise CustodyError(owned._native_policy_error)
    mode = check(owned._native_registry)
    if mode is not owned._native_mode or owned._native_policy_error is not None:
        owned._native_policy_error = 'guardian original wait policy changed'
        raise CustodyError(owned._native_policy_error)
    return mode


def call(registry, function, *args, **kwargs):
    if check(registry):
        return registry._bound_native_config['interruption'].call(function, *args, **kwargs)
    return function(*args, **kwargs)


def bind(owned):
    registry = owned.registry
    if not active(owned):
        return
    config = registry._bound_native_config
    guard = config['interruption']
    for key in ('stdin', 'stdout', 'stderr'):
        owned.original_streams[key] = call(registry, getattr, owned.child, key)
    owned.original_pid = call(registry, lambda: owned.child.pid)
    owned.native_wait = call(registry, NativeWait, owned.child, original_type=config['original_type'],
        waitpid=guard.wrap(config['waitpid']), now_ns=guard.wrap(config['now_ns']),
        park=guard.wrap(config['park']), recorder=lambda kind, row: record(owned, kind, row))
    owned.bound_native_wait = owned.native_wait


def record(owned, kind, row):
    expected = {'native-wait', 'native-wait-refusal'}
    if kind not in expected or kind in owned.native_events or len(owned.native_events) >= 2:
        owned.native_recorder_error = 'native recorder excess or shape'
        return
    keys = {'pid', 'raw', 'returncode'}
    if kind == 'native-wait-refusal':
        keys |= {'reason', 'native_error'}
    if type(row) is not dict or set(row) != keys:
        owned.native_recorder_error = 'native recorder shape'
        return
    safe = {key: row[key] for key in ('pid', 'returncode')}
    safe['raw'] = bounded_raw(row['raw'])
    if kind == 'native-wait-refusal':
        safe['reason'] = str(row['reason'])[:256]
        error = row['native_error']
        safe['native_error'] = None if error is None else str(error)[:256]
    owned.native_events[kind] = safe


def facade(owned):
    registry = owned.registry
    if not active(owned):
        raise CustodyError('guardian native wait not selected')
    call(registry, lambda: None)
    native = owned.native_wait
    if (not any(item is owned for item in registry.originals) or type(native) is not NativeWait or native is not owned.bound_native_wait
            or native.original is not owned.child or owned.child is not owned.original_child
            or call(registry, lambda: owned.child.pid) != owned.original_pid
            or any(call(registry, getattr, owned.child, k) is not owned.original_streams[k]
                   for k in ('stdin', 'stdout', 'stderr'))):
        raise CustodyError('guardian native original changed')
    return native


def bounded_raw(raw):
    if (type(raw) is tuple and len(raw) == 2
            and all(type(x) is int and -(2**63) <= x < 2**63 for x in raw)):
        return raw
    return None


def close_stdin(owned):
    facade(owned)
    return call(owned.registry, lambda: owned.original_streams['stdin'].close())


def facts(owned):
    try:
        active(owned)
    except Exception:
        pass
    native = owned.bound_native_wait
    policy = owned._native_policy_error or owned._native_registry._native_policy_error
    return dict(original=id(owned.original_child), pid=owned.original_pid,
        raw_result=None if native is None else bounded_raw(native.raw_result),
        returncode=None if native is None else native.returncode,
        refused=policy is not None or native is None or native._refusal is not None,
        reason=policy or (None if native is None or native._refusal is None else str(native._refusal)[:256]),
        refusal_recorder_error=None if native is None else native.refusal_recorder_error,
        recorder_error=owned.native_recorder_error, events=dict(owned.native_events))


def terminal(raw, pid):
    if (type(raw) not in (tuple, list) or len(raw) != 2
            or any(type(x) is not int for x in raw) or raw[0] != pid):
        raise CustodyError('guardian raw wait pair')
    status = raw[1]
    if not (0 <= status <= 65535 and ((os.WIFEXITED(status) and status & 255 == 0)
            or (os.WIFSIGNALED(status) and status & 65280 == 0
                and 0 < os.WTERMSIG(status) < signal.NSIG))):
        raise CustodyError('guardian raw terminal status')
    return os.waitstatus_to_exitcode(status)


def settled(owned, result):
    try:
        if not active(owned):
            return True
        native = facade(owned)
        return (terminal(native.raw_result, owned.original_pid) == result == native.returncode
                and type(call(owned.registry, lambda: owned.child.returncode)) is int
                and call(owned.registry, lambda: owned.child.returncode) == result
                and native._refusal is None and owned.native_recorder_error is None
                and native.refusal_recorder_error is None
                and set(owned.native_events) == {'native-wait'})
    except Exception:
        return False


def roster(registry):
    return [facts(item) for item in registry.originals]
