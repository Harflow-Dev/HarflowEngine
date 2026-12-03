"""Pure exact case binding; independent no-follow observations are injected.

A future adapter must observe each inventory entry relative to the already
bound case directory without following symlinks, independently of helper FD
observations. These dictionaries alone do not establish that provenance.
"""
import posixpath
from .pid_trace_host import Refusal


def case_paths(target, marker, lease):
    paths = (target, marker, lease)
    if any(not isinstance(p, str) or not p.startswith('/') or p == '/' or '\x00' in p
           or p.startswith('//') or posixpath.normpath(p) != p for p in paths):
        raise Refusal('case_paths_not_canonical')
    if len(set(paths)) != 3 or len({posixpath.dirname(p) for p in paths}) != 1:
        raise Refusal('case_paths_not_distinct_or_same_case')
    return dict(target=target, lease=lease)


def integer(value, minimum=0):
    return type(value) is int and value >= minimum


def inventory(sample, paths):
    entries = sample.get('inventory')
    if not isinstance(entries, dict) or set(entries) != {'target', 'lease'}:
        return False
    for role, path in paths.items():
        item = entries[role]
        if (not isinstance(item, dict) or set(item) != {'path', 'device', 'inode', 'regular'}
                or item['path'] != path or item['regular'] is not True
                or not integer(item['device']) or not integer(item['inode'])):
            return False
    return ((entries['target']['device'], entries['target']['inode'])
            != (entries['lease']['device'], entries['lease']['inode']))


def bound_sample(sample, paths, original=None, dupfd=None):
    if not isinstance(sample, dict) or not inventory(sample, paths):
        return False
    if original is not None and sample['inventory'] != original['inventory']:
        return False
    helper = sample.get('helper')
    fds = helper.get('fds') if isinstance(helper, dict) else None
    expected = {'A', 'B', 'C', 'L'} | ({'D'} if dupfd is not None else set())
    if not isinstance(fds, dict) or set(fds) != expected:
        return False
    numbers = []
    for name in ('A', 'B', 'C', 'L'):
        item = fds[name]
        source = sample['inventory']['lease' if name == 'L' else 'target']
        if (not isinstance(item, dict) or set(item) != {'fd', 'access', 'path', 'device', 'inode'}
                or not integer(item['fd'], 3) or not integer(item['device'])
                or not integer(item['inode']) or item['access'] != ('r' if name == 'C' else 'u')
                or any(item[key] != source[key] for key in ('path', 'device', 'inode'))):
            return False
        numbers.append(item['fd'])
    if len(set(numbers)) != 4:
        return False
    if dupfd is not None:
        if not integer(dupfd, 3) or dupfd in numbers:
            return False
        d = fds.get('D')
        if (not isinstance(d, dict) or not integer(d.get('fd'), 3)
                or not integer(d.get('device')) or not integer(d.get('inode'))
                or d != dict(fds['B'], fd=dupfd)):
            return False
    return True
