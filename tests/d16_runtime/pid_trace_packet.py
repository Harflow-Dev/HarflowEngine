"""Read-only packet validation; this module has no claim or execution path.

Context and readers belong to the separately reviewed host preflight. Injected
facts exercise policy only; they do not attest the current host or permission.
"""
from copy import deepcopy
import hashlib
import re
from .pid_trace_host import Refusal


ENVIRONMENT = {'PATH': '/usr/bin:/bin:/usr/sbin', 'LC_ALL': 'C', 'LANG': 'C'}
BUDGETS = dict(prepare=5, ready=2.5, workload=4.25, trace=8, finish=4,
               metadata_commands=256, metadata_bytes=262144, queued_events=64)
TRACE_PREFIX = ['/usr/bin/sudo', '-n', '/usr/bin/fs_usage', '-w', '-t', '5']
SYSTEM_PATHS = dict(fs_usage='/usr/bin/fs_usage', ps='/bin/ps',
                    sysctl='/usr/sbin/sysctl', lsof='/usr/sbin/lsof')
HOST_KEYS = {'uid', 'arch', 'release', 'build', 'boot'}
KEYS = {'version', 'host', 'source_commit', 'source_root', 'source_manifest',
        'tools', 'sudo_stat', 'environment', 'parent', 'case_name', 'budgets',
        'trace_prefix', 'identity_provider', 'format_profile'}
PROVIDER = 'hf-platform-kernel-record.v1'


def refuse(reason):
    raise Refusal('packet_' + reason)


def digest(value, length=64):
    return isinstance(value, str) and re.fullmatch('[0-9a-f]{%d}' % length, value)


def canonical(path):
    from pathlib import PurePosixPath
    return (isinstance(path, str) and path.startswith('/') and not path.startswith('//')
            and '\x00' not in path and str(PurePosixPath(path)) == path
            and '..' not in PurePosixPath(path).parts)


def host(packet, context):
    value = packet['host']
    if not isinstance(value, dict) or set(value) != HOST_KEYS:
        refuse('host_shape')
    if (type(value['uid']) is not int or value['uid'] != 503
            or value['arch'] != 'arm64' or value['release'] != '25.6.0'
            or value['build'] != '25G83' or not isinstance(value['boot'], str)
            or re.fullmatch(r'[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}', value['boot']) is None):
        refuse('unqualified_host')
    if any(context.get(key) != value[key] or type(context.get(key)) is not type(value[key])
           for key in HOST_KEYS):
        refuse('host_changed')
    if (not digest(packet['source_commit'], 40)
            or context.get('source_commit') != packet['source_commit']):
        refuse('source_commit')
    if (packet['environment'] != ENVIRONMENT or context.get('environment') != ENVIRONMENT
            or packet['identity_provider'] != PROVIDER
            or context.get('identity_provider') != PROVIDER):
        refuse('environment_or_identity_provider')


def pins(packet, read_file):
    root, manifest, tools = (packet[key] for key in ('source_root', 'source_manifest', 'tools'))
    if not canonical(root) or root == '/':
        refuse('source_root')
    if (not isinstance(manifest, dict) or not 8 <= len(manifest) <= 32
            or not isinstance(tools, dict) or set(tools) != {'python', 'python_framework',
                'fs_usage', 'ps', 'sysctl', 'lsof', 'kernel_reader', 'lane', 'entry'}):
        refuse('manifest_or_tools')
    required = {'__init__.py', 'pid_trace_calibration.py', 'pid_trace_retention.py', 'pid_trace_streams.py',
                'pid_trace_host.py', 'pid_trace_helper.py', 'pid_trace_binding.py',
                'pid_trace_decode.py', 'pid_trace_evidence.py', 'pid_trace_transport.py',
                'pid_trace_metadata.py', 'pid_trace_observations.py', 'pid_trace_packet.py',
                'pid_trace_observer.py', 'pid_trace_kernel.py', 'pid_trace_capture.py'}
    if not required <= set(manifest):
        refuse('missing_import_pin')
    values = []
    for name, sha in manifest.items():
        if (not isinstance(name, str) or re.fullmatch(r'[a-z0-9_]+\.py', name) is None
                or not digest(sha)):
            refuse('source_manifest_entry')
        values.append((root + '/' + name, sha))
    for role, value in tools.items():
        if (not isinstance(value, dict) or set(value) != {'path', 'sha256'}
                or not canonical(value['path']) or not digest(value['sha256'])):
            refuse('tool_pin')
        if role in SYSTEM_PATHS and value['path'] != SYSTEM_PATHS[role]:
            refuse('system_tool_path')
        values.append((value['path'], value['sha256']))
    for path, sha in values:
        raw = read_file(path)
        if not isinstance(raw, bytes) or hashlib.sha256(raw).hexdigest() != sha:
            refuse('file_changed')


def parent(packet, inspect_parent):
    value = packet['parent']
    if (not isinstance(value, dict) or set(value) != {'path', 'device', 'inode', 'uid', 'mode'}
            or not canonical(value['path']) or value['path'] == '/'
            or len(value['path'].encode()) > 120
            or any(type(value[key]) is not int for key in ('device', 'inode', 'uid', 'mode'))
            or value['device'] <= 0 or value['inode'] <= 0
            or value['uid'] != 503 or value['mode'] != 0o700):
        refuse('parent_shape')
    if inspect_parent(value['path']) != value:
        refuse('parent_changed')
    name = packet['case_name']
    if not isinstance(name, str) or re.fullmatch(r'pid-cal-[a-z0-9]{8,24}', name) is None:
        refuse('case_name')


def validate(packet, *, context, read_file, inspect_parent):
    """Check pins without creating a case/claim, authenticating or spawning.

    Validation is not launch permission. A future entry must independently
    attest same controlling Terminal authentication and reserve the one-use
    claim after revalidation under the shared lane.
    """
    if not isinstance(packet, dict) or set(packet) != KEYS or type(packet['version']) is not int:
        refuse('shape')
    if packet['version'] != 1 or not isinstance(context, dict):
        refuse('version_or_context')
    host(packet, context)
    if (packet['budgets'] != BUDGETS or packet['trace_prefix'] != TRACE_PREFIX
            or packet['format_profile'] != 'source-candidate-1042.120.1'):
        refuse('limits_or_format_profile')
    sudo = packet['sudo_stat']
    if (not isinstance(sudo, dict) or set(sudo) != {'path', 'device', 'inode', 'size',
            'mtime_ns', 'uid', 'gid', 'mode'} or sudo['path'] != '/usr/bin/sudo'
            or any(type(sudo[key]) is not int for key in set(sudo)-{'path'})
            or sudo['uid'] != 0 or sudo['gid'] != 0 or sudo['mode'] != 0o4511
            or context.get('sudo_stat') != sudo):
        refuse('sudo_identity')
    pins(packet, read_file)
    parent(packet, inspect_parent)
    return dict(packet=deepcopy(packet), validated=True, launch_authorized=False,
                authentication='required_in_same_uid503_controlling_terminal',
                claim='not_created', format_qualification='installed_unfiltered_pending')
