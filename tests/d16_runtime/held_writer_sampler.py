"""Injected held-writer sampler. No ambient reads, processes, or system binding."""
import hashlib
import re
import uuid
from copy import deepcopy

from . import held_writer_checkpoint as comparator
from .held_guardian_host import packed
from .held_guardian_keeper import READY
from .policy import CustodyError, Identity
from .protocol import finite_json

CAP = 262144
# One bounded PS receipt plus role and PID-1 kernel receipts.
ROLE_RAW_CAP = CAP + 2 * 4096


def require(value, message):
    if not value:
        raise CustodyError(message)


def parse_lsof(data, pid):
    """Decode only one NUL-field process and one complete numeric file record."""
    require(type(data) is bytes and 0 < len(data) <= CAP, 'lsof bound')
    # lsof -F0 terminates fields with NUL and records with LF.
    records = data.split(b'\n')
    require(len(records) == 3 and records[-1] == b'', 'lsof record framing')
    result = []
    for record in records[:-1]:
        require(record.endswith(b'\0'), 'lsof incomplete field')
        fields = record[:-1].split(b'\0')
        row = {}
        for field in fields:
            require(2 <= len(field) <= 4097 and field[:1] not in row, 'lsof empty/duplicate field')
            row[field[:1]] = field[1:]
        result.append(row)
    process, file = result
    require(process == {b'p': str(pid).encode('ascii')}, 'lsof process')
    require(set(file) == {b'f', b'a', b'D', b'i', b'n'}, 'lsof file fields')
    require(re.fullmatch(rb'(0|[1-9][0-9]*)', file[b'f']) is not None
            and re.fullmatch(rb'(0|[1-9][0-9]*)', file[b'i']) is not None,
            'lsof numeric fields')
    require(re.fullmatch(rb'(?:0x)?[0-9a-fA-F]+', file[b'D']) is not None, 'lsof device')
    require(len(file[b'f']) <= 10 and len(file[b'i']) <= 19 and len(file[b'D']) <= 18, 'lsof numeric bound')
    require(file[b'a'] in (b'u', b'w'), 'lsof writable access')
    try:
        path = file[b'n'].decode('utf-8', errors='strict')
        comparator._path(path)
        fd = int(file[b'f']); inode = int(file[b'i']); device = int(file[b'D'], 16)
        comparator._integer(fd, high=2**31-1)
        comparator._integer(inode); comparator._integer(device)
    except (UnicodeError, ValueError) as exc:
        raise CustodyError('lsof malformed file') from exc
    return dict(path=path, device=device, inode=inode, fd=fd, access=file[b'a'].decode('ascii'))


class Sampler:
    """Ports are original-descriptor-relative and independently admitted by caller.

    read_named(name, cap) returns data/device/inode/kind. role_probe(name,
    original_pid, deadline_ns) returns role/alive/zombie/raw; its role combines
    exact PS/kernel evidence and independent numeric getpgid/getsid. Its raw
    bytes must be nonempty and at most ROLE_RAW_CAP (bounded PS plus two kernel
    receipts); expected identity fields are never passed to that port. It must own
    and settle its metadata children with original waits and both EOFs. metadata
    has the same custody obligation and returns stdout/stderr/wait_status and
    stdout_eof/stderr_eof. recorder(label, receipt) archives before interpretation.
    No returned projection authenticates the injected ports themselves.
    """
    def __init__(self, *, nonce, boot, base, executables, keeper_snapshot,
                 read_named, layout, role_probe, checkpoint, metadata, now_ns,
                 recorder):
        self.nonce, self.boot, self.base = nonce, boot, base
        self.executables = deepcopy(executables)
        self.keeper_snapshot, self.read_named = keeper_snapshot, read_named
        self.layout, self.role_probe = layout, role_probe
        self.checkpoint, self.metadata = checkpoint, metadata
        self.now_ns, self.recorder = now_ns, recorder
        self.pinned = None
        self._last = None
        self._sample_count = 0
        self._failed = False

    def _archive(self, label, value):
        detached = deepcopy(value)
        self.recorder(label, deepcopy(detached))
        return detached

    def _clock(self, deadline=None):
        value = self.now_ns()
        comparator._integer(value, 1)
        require(self._last is None or value >= self._last, 'clock regressed')
        self._last = value
        require(deadline is None or value <= deadline, 'sample expired')
        return value

    def _keeper(self, label):
        snap = self._archive(label, self.keeper_snapshot())
        require(snap.clean_ready is True and snap.close_started_ns is None
                and snap.close_reason is None and snap.wait_status is None
                and not snap.stdout_eof and not snap.stderr_eof and not snap.done
                and not snap.faults and snap.final_frame is None,
                'guardian no longer held ready')
        frame = READY.fullmatch(snap.ready_frame or b'')
        require(frame is not None and frame[1].decode() == self.nonce
                and int(frame[2]) == snap.ready_ns, 'guardian ready frame')
        if self.pinned is not None:
            require(snap.ready_frame == self.ready_frame, 'guardian ready changed')
        return snap, frame

    def admit(self):
        require(self.pinned is None and not self._failed, 'admission one-shot')
        try:
            comparator._path(self.base)
            require(re.fullmatch('[0-9a-f]{32}', self.nonce) is not None, 'case nonce')
            require(set(self.executables) == {'owner','writer','fake'}, 'executable pins')
            snap, frame = self._keeper('ready-keeper')
            raw = self._archive('held-ready.json', self.read_named('held-ready.json', 16384))
            init = self._archive('held-init.raw', self.read_named('held-init.raw', 16384))
            for record in (raw, init):
                require(type(record) is dict and set(record) == {'data','device','inode','kind'}
                        and record['kind'] == 'regular' and type(record['data']) is bytes
                        and 0 < len(record['data']) <= 16384, 'ready file receipt')
                comparator._integer(record['device']); comparator._integer(record['inode'])
            require(hashlib.sha256(raw['data']).hexdigest() == frame[3].decode(), 'ready frame digest')
            ready = finite_json(raw['data'], cap=16384)
            require(set(ready) == {'schema','case_nonce','registered_boot','sealed_registration_sha256',
                                   'roles','binding','init_length','baseline'}
                    and ready['schema'] == 'd16-held-ready-v1'
                    and ready['case_nonce'] == self.nonce and ready['registered_boot'] == self.boot,
                    'ready schema/binding')
            require(set(ready['roles']) == {'owner','writer','fake'}
                    and hashlib.sha256(packed(ready['roles'])).hexdigest()
                    == ready['sealed_registration_sha256'], 'sealed registration digest')
            for name, role in ready['roles'].items():
                comparator._role(role)
                require(role['boot'] == self.boot and role['executable'] == self.executables[name],
                        'independent role pin')
            require(len(init['data']) == ready['init_length']
                    and hashlib.sha256(init['data']).hexdigest() == ready['baseline']['stdout']['sha256'],
                    'ready init bytes')
            binding, baseline = ready['binding'], ready['baseline']
            require(type(binding) is dict and set(binding) == {'generation','task','attempt','operation','oracle','shared_memory_rebuild_possible'}
                    and binding['oracle'] == 'scratch-query-only-schema9'
                    and binding['shared_memory_rebuild_possible'] is True, 'ready binding shape')
            for key in ('generation','task','attempt','operation'):
                require(type(binding[key]) is str and re.fullmatch('[A-Za-z0-9_-]{1,64}', binding[key]), 'ready binding token')
                require(key == 'task' or re.fullmatch('[0-9a-f]{32}', binding[key]), 'ready binding UUID')
            require(type(baseline) is dict and set(baseline) == {'database_identity','ownership_phase','ownership_revision',
                    'lifecycle_revision','stdout_offset','stderr_offset','stdout','stderr'}, 'ready baseline shape')
            comparator._identity_pair(baseline['database_identity'])
            for key in ('ownership_phase','ownership_revision','lifecycle_revision','stdout_offset','stderr_offset'):
                comparator._integer(baseline[key])
            require(baseline['ownership_phase'] in (2,3) and baseline['stdout_offset'] == ready['init_length']
                    and baseline['stderr_offset'] == 0, 'ready baseline offsets/phase')
            comparator._integer(ready['init_length'], 1, 16383)
            comparator._raw(dict(baseline['stdout'], data=init['data']), baseline['stdout'], ready['init_length'])
            comparator._raw(dict(baseline['stderr'], data=b''), baseline['stderr'], 0)
            data = init['data']
            require(data.endswith(b'\n') and data.count(b'\n') == 1, 'ready init boundary')
            initial = finite_json(data[:-1], cap=16384)
            require(set(initial) == {'type','subtype','session_id','tools'} and initial['type'] == 'system'
                    and initial['subtype'] == 'init' and initial['tools'] == [{'name':'Read'}], 'ready init semantics')
            require(type(initial['session_id']) is str and str(uuid.UUID(initial['session_id'])) == initial['session_id'], 'ready session UUID')
            roles = ready['roles']; owner = roles['owner']['pid']
            require(all(row['uid'] == 503 and all(row[k] > 0 for k in ('ppid','pgid','session')) for row in roles.values())
                    and len({row['pid'] for row in roles.values()}) == 3
                    and roles['owner']['pgid'] == owner and roles['owner']['session'] == owner
                    and roles['owner']['executable'] == roles['writer']['executable']
                    and all(roles[name]['ppid'] == owner and roles[name]['pgid'] == owner
                            and roles[name]['session'] == owner for name in ('writer','fake')), 'ready role topology')
            self.pinned = {k: deepcopy(ready[k]) for k in ('roles','binding','init_length','baseline')}
            self.pinned.update(base=self.base, state_root=self.base+'/state')
            self.ready_frame, self.ready_ns, self.init_bytes = snap.ready_frame, snap.ready_ns, init['data']
            return deepcopy(self.pinned)
        except BaseException:
            self._failed = True
            raise

    def _roles(self, label, deadline):
        result = {}
        for name, pinned in self.pinned['roles'].items():
            receipt = self._archive(label+'-'+name, self.role_probe(name, pinned['pid'], deadline))
            require(type(receipt) is dict and set(receipt) == {'role','alive','zombie','raw'}
                    and type(receipt['raw']) is bytes and 0 < len(receipt['raw']) <= ROLE_RAW_CAP
                    and receipt['alive'] is True
                    and receipt['zombie'] is False, 'role live custody')
            require(comparator._role(receipt['role'])[0] == comparator._role(pinned)[0], 'role identity changed')
            result[name] = dict(receipt['role'], zombie=False)
            self._clock(deadline)
        return result

    def sample(self, deadline_ns):
        require(self.pinned is not None and not self._failed and self._sample_count < 2, 'sample unavailable')
        self._sample_count += 1
        try:
            comparator._integer(deadline_ns, 1)
            limit = self.ready_ns + (30 if self._sample_count == 1 else 60)*10**9
            require(deadline_ns <= limit, 'sample deadline exceeds window')
            start = self._clock(deadline_ns)
            require(self.ready_ns <= start, 'sample predates ready')
            self._keeper('sample-keeper-before')
            before = self._roles('roles-before', deadline_ns)
            root = self.pinned['state_root']
            rb = self._archive('root-before', self.layout(root))
            mb = self._archive('marker-before', self.layout(root+'/store.identity'))
            cp = self._archive('checkpoint', self.checkpoint(self.base, deepcopy(self.pinned['binding']),
                {name: dict(identity=Identity(row['pid'],row['start_seconds'],row['start_microseconds'],row['boot']))
                 for name,row in self.pinned['roles'].items()}))
            binding = self.pinned['binding']
            # Validate tokens before constructing a selectable pathname.
            for key in ('generation','task','attempt'):
                require(type(binding[key]) is str and re.fullmatch('[A-Za-z0-9_-]{1,64}',binding[key]), 'binding path token')
            path = root+'/private-payload/'+binding['generation']+'/'+binding['task']+'/'+binding['attempt']+'/stdout.raw'
            argv = ('/usr/sbin/lsof','-a','-p',str(self.pinned['roles']['writer']['pid']),'-F0pfaDin','-nP','--',path)
            self._clock(deadline_ns)
            metadata = self._archive('lsof', self.metadata(argv, deadline_ns))
            require(type(metadata) is dict and set(metadata) == {'stdout','stderr','wait_status','stdout_eof','stderr_eof'}
                    and type(metadata['wait_status']) is int and metadata['wait_status'] == 0
                    and metadata['stderr'] == b'' and metadata['stdout_eof'] is True
                    and metadata['stderr_eof'] is True, 'lsof original custody')
            descriptor = parse_lsof(metadata['stdout'], self.pinned['roles']['writer']['pid'])
            ra = self._archive('root-after', self.layout(root))
            ma = self._archive('marker-after', self.layout(root+'/store.identity'))
            after = self._roles('roles-after', deadline_ns)
            end = self._clock(deadline_ns)
            final, _ = self._keeper('sample-keeper-after')
            self._clock(deadline_ns)
            capture = dict(start_ns=start,end_ns=end,writer_before=before['writer'],writer_after=after['writer'],
                root_before=rb,root_after=ra,marker_before=mb,marker_after=ma,stdout_descriptor=descriptor,checkpoint=cp)
            projection = comparator.observe(self.pinned, capture)
            require(projection.init_bytes == self.init_bytes, 'sample init changed')
            return projection, capture, dict(roles_before=before,roles_after=after,keeper_after=final)
        except BaseException:
            self._failed = True
            raise
