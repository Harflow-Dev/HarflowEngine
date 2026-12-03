"""Closed sampled observation composition; missing exact identities refuse."""
import json
import os
from .pid_trace_host import Refusal, tracer_chain
from .pid_trace_kernel import argv as kernel_argv
from .pid_trace_observations import inventory, parse_census, parse_lsof

PS = ('/bin/ps', '-axo', 'pid=,ppid=,uid=,comm=')


class Observer:
    def __init__(self, paths, *, exactrecord_reader=None, inventory_reader=inventory,
                 helper_path=None):
        self.paths = dict(paths)
        self.case = os.path.dirname(paths['target'])
        self.reader, self.inventory_reader = exactrecord_reader, inventory_reader
        self.helper_path = helper_path
        self.boot, self.helper, self.chain = None, None, None
        self.candidates, self.unknown_chain = {}, True

    def _reports(self, io):
        raw = bytes(io.raw.get('helper_stdout', b''))
        if len(raw) > 6144 or (raw and not raw.endswith(b'\n')):
            raise Refusal('observer_helper_reports_incomplete')
        try:
            rows = [json.loads(line) for line in raw.splitlines()]
        except (ValueError, UnicodeError) as exc:
            raise Refusal('observer_helper_report_encoding') from exc
        if any(not isinstance(row, dict) for row in rows):
            raise Refusal('observer_helper_report_shape')
        prepared = [row for row in rows if row.get('probe') == 'prepared']
        if len(prepared) != 1 or prepared[0].get('pid') != io.registry['helper']['pid']:
            raise Refusal('observer_helper_prepared')
        fds = dict(prepared[0].get('fds', {}))
        if set(fds) != {'A', 'B', 'C', 'L'}:
            raise Refusal('observer_helper_fd_roles')
        dup = [row for row in rows if row.get('probe') == 'dupfd']
        if len(dup) > 1:
            raise Refusal('observer_duplicate_dupfd')
        if dup:
            fds['D'] = dup[0].get('result')
        if any(type(fd) is not int or fd < 3 for fd in fds.values()) or len(set(fds.values())) != len(fds):
            raise Refusal('observer_helper_fd_numbers')
        return fds

    def _lsof_argv(self, io):
        fds = self._reports(io)
        return ('/usr/sbin/lsof', '-a', '-p', str(io.registry['helper']['pid']),
                '-d', ','.join(str(fd) for fd in sorted(fds.values())), '-F0pfaDin', '-nP')

    def authorize(self, argv, io):
        return tuple(argv) == PS or tuple(argv) == self._lsof_argv(io)

    def _record(self, io, row, deadline, *, path=None):
        label = row['comm']
        if not label.startswith('/') or (path is not None and label != path):
            raise Refusal('exact_identity_mismatch')
        if self.reader is None:
            raise Refusal('qualified_exact_identity_reader_unavailable')
        value = self.reader(io, row['pid'], deadline)
        keys = ('pid', 'parent', 'uid', 'status', 'start_seconds', 'start_microseconds', 'boot')
        if not isinstance(value, dict) or set(value) != set(keys):
            raise Refusal('exact_identity_shape')
        if (any(type(value[k]) is not int for k in keys[:-1])
                or value['status'] not in (1, 2, 3, 4)
                or value['start_seconds'] <= 0 or not 0 <= value['start_microseconds'] < 1000000
                or not isinstance(value['boot'], str) or not value['boot']
                or value['pid'] != row['pid'] or value['parent'] != row['ppid']
                or value['uid'] != row['uid']):
            raise Refusal('exact_identity_mismatch')
        if self.boot is None:
            self.boot = value['boot']
        if value['boot'] != self.boot:
            raise Refusal('observer_boot_changed')
        return dict(pid=value['pid'], ppid=value['parent'], uid=value['uid'],
                    birth=[value['start_seconds'], value['start_microseconds']],
                    boot=value['boot'], path=label, alive=True)

    def _identity(self, io, row, deadline, path=None):
        before = self._record(io, row, deadline, path=path)
        census = parse_census(io.metadata(PS, deadline))
        if next((item for item in census if item['pid'] == row['pid']), None) != row:
            raise Refusal('observer_process_path_bookend')
        after = self._record(io, row, deadline, path=path)
        if before != after:
            raise Refusal('exact_identity_bookend')
        return before

    def _discover(self, io, rows, deadline):
        original = io.registry.get('trace')
        if original is None:
            return None
        if self.chain is None and io.waits().get('trace') is not None:
            raise Refusal('observer_original_trace_already_waited')
        by_pid = {row['pid']: row for row in rows}
        pending, found = [original['pid']], []
        while pending:
            pid = pending.pop(0)
            row = by_pid.get(pid)
            if row is None or pid in {item['pid'] for item in found} or len(found) >= 4:
                raise Refusal('observer_unknown_tracer_chain')
            self.candidates[pid] = dict(row, unresolved=True)
            identity = self._identity(io, row, deadline)
            self.candidates[pid] = identity
            found.append(identity)
            pending.extend(item['pid'] for item in rows if item['ppid'] == pid)
        final_rows = self._census(io, deadline)
        final_by_pid = {row['pid']: row for row in final_rows}
        for identity in found:
            row = final_by_pid.get(identity['pid'])
            if row is None or self._identity(io, row, deadline) != identity:
                raise Refusal('observer_tracer_chain_bookend')
            children = {item['pid'] for item in final_rows if item['ppid'] == identity['pid']}
            expected = {item['pid'] for item in found if item['ppid'] == identity['pid']}
            if children != expected:
                raise Refusal('observer_tracer_edges_changed')
        if self.chain is None and io.waits().get('trace') is not None:
            raise Refusal('observer_original_trace_waited_during_binding')
        if tracer_chain(found, original['pid'], self.boot) is None:
            raise Refusal('observer_unqualified_tracer_chain')
        if self.chain is not None and self.chain != found:
            raise Refusal('observer_tracer_chain_changed')
        self.chain, self.unknown_chain = found, False
        return found

    def _census(self, io, deadline):
        if self.reader is None:
            raise Refusal('qualified_exact_identity_reader_unavailable')
        before = self.reader(io, 1, deadline)
        rows = parse_census(io.metadata(PS, deadline))
        after = self.reader(io, 1, deadline)
        if (not isinstance(before, dict) or not isinstance(after, dict)
                or before.get('pid') != 1 or after.get('pid') != 1
                or before.get('status') not in (1, 2, 3, 4)
                or after.get('status') not in (1, 2, 3, 4)
                or not before.get('boot') or before.get('boot') != after.get('boot')):
            raise Refusal('observer_boot_bookend')
        init = next((row for row in rows if row['pid'] == 1), None)
        if (init is None or init['ppid'] != 0 or init['uid'] != 0
                or before.get('parent') != 0 or after.get('parent') != 0
                or before.get('uid') != 0 or after.get('uid') != 0):
            raise Refusal('observer_census_missing_init')
        if self.boot is not None and self.boot != before['boot']:
            raise Refusal('observer_boot_changed')
        self.boot = before['boot']
        return rows

    def __call__(self, io, stage, deadline):
        if not isinstance(self.helper_path, str) or not self.helper_path.startswith('/'):
            raise Refusal('observer_exact_helper_path_unavailable')
        rows = self._census(io, deadline)
        by_pid = {row['pid']: row for row in rows}
        original = io.registry.get('helper')
        if original is None:
            raise Refusal('observer_missing_original_helper')
        pid = original['pid']
        entries = self.inventory_reader(self.case, self.paths)
        result = dict(boot=self.boot, inventory=entries, custody_complete=False)
        if pid in by_pid:
            if self.helper is None and io.waits().get('helper') is not None:
                raise Refusal('observer_original_helper_already_waited')
            before = self._record(io, by_pid[pid], deadline, path=self.helper_path)
            fds = self._reports(io)
            observed = parse_lsof(io.metadata(self._lsof_argv(io), deadline), pid, fds.values())
            check = parse_census(io.metadata(PS, deadline))
            if next((row for row in check if row['pid'] == pid), None) != by_pid[pid]:
                raise Refusal('observer_helper_path_bookend')
            after = self._record(io, by_pid[pid], deadline, path=self.helper_path)
            if self.helper is None and io.waits().get('helper') is not None:
                raise Refusal('observer_original_helper_waited_during_binding')
            if before != after or before['uid'] != 503:
                raise Refusal('observer_helper_identity_bookend')
            helper = dict(before, fds={name: observed[fd] for name, fd in fds.items()})
            if self.helper is None:
                self.helper = helper
            elif any(helper[k] != self.helper[k] for k in ('boot', 'pid', 'ppid', 'uid', 'birth', 'path')):
                raise Refusal('observer_helper_identity_changed')
            result.update(helper=helper, boot=self.boot)
        elif self.helper is not None:
            result['helper_absent'] = self.helper
        if stage in ('ready',):
            result['chain'] = self._discover(io, rows, deadline)
        if self.chain is not None and all(item['pid'] not in by_pid for item in self.chain):
            result['absent'] = self.chain
        # Fixed nonlauncher measurement actors settle by their original waits
        # and EOF. Their own census cannot independently exclude themselves;
        # helper/tracer absence remains separate and requires this complete census.
        waits = io.waits()
        metadata = {role: waits.get(role) for role in io.registry if role.startswith('metadata_')}
        result['metadata_waits'] = metadata
        allowed = {PS}
        if io.config.get('kernel_reader'):
            allowed.add(tuple(kernel_argv(io.config['kernel_reader'])))
        fixed_actors = all(record['argv'] in allowed or record['argv'][0] == '/usr/sbin/lsof'
                           for role, record in io.registry.items() if role.startswith('metadata_'))
        metadata_eof = all(all(record['eof'].values()) for role, record in io.registry.items()
                           if role.startswith('metadata_'))
        known_trace = 'trace' not in io.registry or (self.chain is not None and not self.unknown_chain)
        result['custody_complete'] = (known_trace and fixed_actors and self.helper is not None
                                      and all(status is not None for status in metadata.values())
                                      and metadata_eof)
        return result
