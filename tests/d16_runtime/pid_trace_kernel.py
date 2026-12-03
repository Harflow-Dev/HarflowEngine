"""Read the pinned, test-only kernel-record probe through owned metadata I/O.

An unavailable record is unknown, never absence. Installed root visibility and
latency remain measurements for the separate reviewed host calibration.
"""
import json
import re
from .pid_trace_host import Refusal


FIELDS = {'pid', 'parent', 'uid', 'status', 'start_seconds', 'start_microseconds', 'boot'}
TEST = 'task_runtime::caller::kernel_reader::pid_trace_probe::d16_pid_trace_record'


def argv(executable):
    return [executable, '--exact', TEST, '--ignored', '--nocapture',
            '--test-threads=1', '--color=never']


def pairs(items):
    value = {}
    for key, item in items:
        if key in value:
            raise Refusal('kernel_frame_duplicate_field')
        value[key] = item
    return value


def decode(data, pid):
    if (not isinstance(data, bytes) or len(data) > 4096 or type(pid) is not int
            or not 1 <= pid <= 2147483647):
        raise Refusal('kernel_frame_bound')
    try:
        lines = data.decode('ascii').splitlines()
        frames = [line[len('D16-KERNEL '):] for line in lines if line.startswith('D16-KERNEL ')]
        if len(frames) != 1:
            raise Refusal('kernel_frame_count')
        value = json.loads(frames[0], object_pairs_hook=pairs)
    except (UnicodeError, ValueError) as exc:
        raise Refusal('kernel_frame_encoding') from exc
    if not isinstance(value, dict) or set(value) != FIELDS:
        raise Refusal('kernel_record_unavailable')
    if (any(type(value[key]) is not int for key in FIELDS-{'boot'})
            or value['pid'] != pid or not 0 <= value['parent'] <= 2147483647
            or (pid == 1) != (value['parent'] == 0)
            or not 0 <= value['uid'] <= 4294967295 or not 1 <= value['status'] <= 4
            or not 0 < value['start_seconds'] <= 9223372036854775807
            or not 0 <= value['start_microseconds'] < 1000000
            or not isinstance(value['boot'], str)
            or re.fullmatch(r'[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}', value['boot']) is None):
        raise Refusal('kernel_record_shape')
    return value


def read(io, pid, deadline):
    if type(pid) is not int or not 1 <= pid <= 2147483647:
        raise Refusal('kernel_request_pid')
    command = argv(io.config['kernel_reader'])
    data = io.metadata(command, deadline, input_data=(str(pid)+'\n').encode('ascii'))
    return decode(data, pid)
