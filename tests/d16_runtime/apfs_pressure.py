"""One owned volume worker: allocate, settle, restore, and close once."""
import errno
import hashlib
import os
import time
from . import apfs_volume as volume
from .policy import CustodyError

PATTERN = b'D16-APFS-RESTORE\x7f' * (volume.CHUNK // 17 + 1)
PATTERN = PATTERN[:volume.CHUNK]
PATTERN_DIGESTS = {n: hashlib.sha256(PATTERN[:n]).hexdigest()
                   for n in (volume.CHUNK, volume.FINE_CHUNK)}


def _error(exc):
    return dict(error=str(exc), errno=getattr(exc, 'errno', None))


def sample(mount_fd, namespace_fd, identities, journal, event, **fields):
    top, names = volume.namespace_checkpoint(mount_fd, namespace_fd, identities['mount'], identities['namespace'])
    value = volume.capacity_fd(mount_fd)
    journal(event, **fields, top=top, namespace=names, **value)
    return value


def _write(fd, name, index, budget, journal, requested, *, before=None):
    pattern = PATTERN_DIGESTS[requested]
    journal('write-intent', name=name, index=index, requested=requested,
            descriptor=fd, identity=before, pattern_sha256=pattern)
    budget.check()
    error, size = None, None
    try:
        size = os.write(fd, PATTERN[:requested])
    except OSError as exc:
        error = dict(stage='write', **_error(exc))
    journal('write-result', name=name, index=index, requested=requested,
            descriptor=fd, identity=before, pattern_sha256=pattern,
            actual=size, **(_error_dict(error)))
    if error is None and size != requested:
        error = dict(stage='write', error='short write', errno=None)
    budget.check()
    return size, error


def _error_dict(error):
    return {k: v for k, v in error.items() if k != 'stage'} if error else {'errno': None}


def _flush(fd, name, budget, journal):
    budget.check()
    journal('flush-intent', name=name)
    budget.check()
    error = None
    try:
        os.fsync(fd)
    except OSError as exc:
        error = dict(stage='flush', **_error(exc))
    journal('flush-result', name=name, success=error is None, **_error_dict(error))
    budget.check()
    return error


def _attempt(fd, namespace_fd, name, device, registered, actual, index,
             requested, stop_at_low, budget, journal):
    def bookend(size):
        return volume.descriptor_entry(fd, namespace_fd, name, device, registered, size)
    prior = bookend(actual) if stop_at_low else None
    size, error = _write(fd, name, index, budget, journal, requested, before=prior)
    after = bookend(actual + (size or 0)) if stop_at_low else None
    witness = None
    if (stop_at_low and error and error['errno'] == errno.ENOSPC
            and size is None and after == prior):
        witness = dict(index=index, requested=requested, descriptor=fd,
                       before=prior, after=after, errno=errno.ENOSPC,
                       pattern_sha256=PATTERN_DIGESTS[requested])
        journal('filler-write-enospc', **witness)
    return size, error, witness


def _close(fd, name, errors, journal):
    error = None
    try:
        os.close(fd)
    except OSError as exc:
        error = dict(stage='close', **_error(exc))
        errors.append(error)
    journal('close-result', name=name, success=error is None, **_error_dict(error))
    return error is None


def allocate(name, count, mount_fd, namespace_fd, identities, budget, journal,
             host_check, *, stop_at_low=False, initial_capacity=None):
    expected_count = volume.FILLER_REQUESTS if stop_at_low else volume.RESERVE_REQUESTS
    if count != expected_count or name != ('filler' if stop_at_low else 'reserve'):
        raise CustodyError('fixed allocation request policy')
    measured = initial_capacity
    if stop_at_low:
        if measured is None:
            measured = sample(mount_fd, namespace_fd, identities, journal, 'before-pressure-capacity')
        if measured['available'] <= volume.LOW:
            raise CustodyError('unexpected initial low pressure capacity; preserve')
    budget.check()
    fd, registered = volume.create(namespace_fd, name, identities['mount']['device'], guard=budget.check)
    writes, actual, errors, closed = 0, 0, [], False
    requested_bytes, request_size, witness, final_open = 0, volume.CHUNK, None, None
    try:
        journal('file-created', name=name, identity=registered)
        for index in range(count):
            budget.check()
            volume.namespace_checkpoint(mount_fd, namespace_fd, identities['mount'], identities['namespace'])
            if stop_at_low and measured['available'] <= volume.LOW:
                break
            if stop_at_low and request_size == volume.CHUNK and measured['available'] <= volume.SWITCH:
                journal('pressure-size-switch', index=index, sample=measured,
                        previous=volume.CHUNK, requested=volume.FINE_CHUNK)
                request_size = volume.FINE_CHUNK
            prior_bytes = volume.RESERVE if stop_at_low else 0
            prior_requests = volume.RESERVE_REQUESTS if stop_at_low else 0
            if (prior_bytes + requested_bytes + request_size > volume.MAX_REQUESTED_BYTES
                    or prior_requests + writes + 1 > volume.MAX_REQUESTS):
                raise CustodyError('combined allocation request cap; preserve')
            requested_bytes += request_size
            size, error, witness = _attempt(fd, namespace_fd, name,
                identities['mount']['device'], registered, actual, index,
                request_size, stop_at_low, budget, journal)
            writes += 1
            actual += size if size is not None else 0
            if error:
                errors.append(error)
                break
            if stop_at_low and writes % 32 == 0:
                journal('host-capacity', stage='pressure-32', **host_check())
            measured = sample(mount_fd, namespace_fd, identities, journal,
                              'capacity-during-allocation', name=name)
            if stop_at_low and measured['available'] <= volume.LOW:
                break
        if stop_at_low:
            volume.descriptor_entry(fd, namespace_fd, name, identities['mount']['device'], registered, actual)
        error = _flush(fd, name, budget, journal)
        if stop_at_low:
            final_open = volume.descriptor_entry(fd, namespace_fd, name, identities['mount']['device'], registered, actual)
            journal('allocation-before-close', name=name, descriptor=fd, identity=final_open)
        if error:
            errors.append(error)
    finally:
        closed = _close(fd, name, errors, journal)
    budget.check()
    settled = volume.entry(namespace_fd, name, identities['mount']['device'], registered)
    if settled['size'] != actual or (stop_at_low and (settled['allocated'] < actual
            or any(settled[k] != final_open[k] for k in ('device', 'inode', 'uid', 'links', 'size')))):
        raise CustodyError('written length differs from registered file')
    journal('settled-allocation', name=name, identity=settled, writes=writes,
            requested_bytes=requested_bytes, actual=actual, closed=closed, errors=errors, witness=witness)
    return dict(identity=settled, writes=writes, requested_bytes=requested_bytes,
                actual=actual, closed=closed, errors=errors, witness=witness)


def _checkpoint(mount_fd, namespace_fd, identities, attest):
    attest()
    return volume.namespace_checkpoint(mount_fd, namespace_fd, identities['mount'], identities['namespace'])


def remove(name, registered, mount_fd, namespace_fd, identities, budget, journal, attest):
    budget.check()
    top, names = volume.namespace_checkpoint(mount_fd, namespace_fd, identities['mount'], identities['namespace'])
    exact = volume.entry(namespace_fd, name, identities['mount']['device'], registered)
    journal('unlink-intent', name=name, identity=exact, top=top, namespace=names,
            attribution='single authorized mutator; same-UID check/unlink race remains')
    budget.check()
    _checkpoint(mount_fd, namespace_fd, identities, attest)
    volume.entry(namespace_fd, name, identities['mount']['device'], registered)
    budget.check()
    os.unlink(name, dir_fd=namespace_fd)
    journal('unlink-result', name=name, success=True)
    budget.check()
    volume.absent(namespace_fd, name)


def recovered(mount_fd, namespace_fd, identities, budget, journal, threshold,
              stage, *, clock=time.monotonic, sleep=time.sleep):
    until = min(budget.check(), clock() + 10)
    while True:
        budget.check()
        if stage == 'reserve-removed':
            volume.absent(namespace_fd, 'reserve')
            if 'filler' in identities:
                volume.entry(namespace_fd, 'filler', identities['mount']['device'], identities['filler'], complete=True)
        observed = sample(mount_fd, namespace_fd, identities, journal, 'recovery-capacity', stage=stage)
        budget.check()
        if stage == 'reserve-removed' and 'filler' in identities:
            volume.entry(namespace_fd, 'filler', identities['mount']['device'], identities['filler'], complete=True)
        if clock() >= until:
            raise CustodyError('recovery local deadline; preserve')
        if observed['available'] >= threshold:
            return observed
        if clock() + 1 >= until:
            raise CustodyError('recovery threshold not observed; preserve')
        sleep(1)


def exercise(mount_fd, namespace_fd, identities, budget, journal, host_check, attest,
             *, clock=time.monotonic, sleep=time.sleep):
    """Caller owns descriptors and journal; no cleanup follows uncertain evidence."""
    budget.enter('pressure')
    first = sample(mount_fd, namespace_fd, identities, journal, 'initial-capacity')
    if first['available'] < volume.RECOVERED:
        raise CustodyError('initial mounted capacity below 512 MiB')
    reserve = allocate('reserve', volume.RESERVE_REQUESTS, mount_fd, namespace_fd, identities, budget, journal, host_check)
    if (reserve['errors'] or not reserve['closed'] or reserve['actual'] != volume.RESERVE
            or reserve['identity']['allocated'] < volume.RESERVE):
        raise CustodyError('reserve allocation/flush/close proof failed')
    journal('host-capacity', stage='before-pressure', **host_check())
    before = sample(mount_fd, namespace_fd, identities, journal, 'before-pressure-capacity')
    filler = allocate('filler', volume.FILLER_REQUESTS, mount_fd, namespace_fd, identities, budget, journal,
                      host_check, stop_at_low=True, initial_capacity=before)
    journal('host-capacity', stage='after-pressure-close', **host_check())
    _checkpoint(mount_fd, namespace_fd, identities, attest)
    low = sample(mount_fd, namespace_fd, identities, journal, 'settled-pressure-capacity')
    if (not filler['closed'] or not filler['witness'] or filler['actual'] <= 0
            or filler['identity']['allocated'] < filler['actual']
            or low['available'] >= before['available']
            or len(filler['errors']) != 1
            or filler['errors'][0]['stage'] != 'write'
            or filler['errors'][0]['errno'] != errno.ENOSPC
            or reserve['writes'] + filler['writes'] > volume.MAX_REQUESTS
            or reserve['requested_bytes'] + filler['requested_bytes'] > volume.MAX_REQUESTED_BYTES):
        raise CustodyError('pressure acceptance not proved')
    journal('pressure-admitted', before_available=before['available'],
            settled_available=low['available'], available_drop=before['available'] - low['available'],
            filler_allocated=filler['identity']['allocated'], witness=filler['witness'])
    budget.check()
    budget.enter('restoration')
    identities = dict(identities, filler=filler['identity'])
    volume.entry(namespace_fd, 'filler', identities['mount']['device'], filler['identity'], complete=True)
    remove('reserve', reserve['identity'], mount_fd, namespace_fd, identities, budget, journal, attest)
    volume.entry(namespace_fd, 'filler', identities['mount']['device'], filler['identity'], complete=True)
    gain = recovered(mount_fd, namespace_fd, identities, budget, journal, low['available'] + volume.GAIN,
                     'reserve-removed', clock=clock, sleep=sleep)
    volume.absent(namespace_fd, 'reserve')
    volume.entry(namespace_fd, 'filler', identities['mount']['device'], filler['identity'], complete=True)
    remove('filler', filler['identity'], mount_fd, namespace_fd, identities, budget, journal, attest)
    final = recovered(mount_fd, namespace_fd, identities, budget, journal, volume.RECOVERED,
                      'filler-removed', clock=clock, sleep=sleep)
    for name in volume.NAMES:
        volume.absent(namespace_fd, name)
    _checkpoint(mount_fd, namespace_fd, identities, attest)
    budget.check()
    return dict(status='restored', low=low, reserve_recovered=gain, final=final,
                reserve=reserve, filler=filler, release_writer=False)
