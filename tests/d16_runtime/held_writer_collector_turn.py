"""Shared collector turn predicates over injected observations; no host defaults."""
from copy import deepcopy
from dataclasses import dataclass

from .pid_trace_host import Refusal


PREFIX = ('/usr/bin/sudo', '-n', '/usr/bin/fs_usage', '-w', '-t', '5')


@dataclass(frozen=True)
class Result:
    """Serialized immutable evidence; decisions remain independent."""
    attempted: bool
    creation_attempted: bool
    acquired: bool
    bound: bool
    raw_valid: bool
    metadata_valid: bool
    custody_settled: bool
    ready_adverse: bool
    evidence_json: str


@dataclass(frozen=True)
class PendingWitness:
    pid: int
    raw_wait: tuple


@dataclass(frozen=True)
class BindingTurn:
    attempt: int
    first_serial: int
    last_serial: int
    candidate_start: int
    candidate_end: int
    outcome: str
    pending: PendingWitness | None
    acceptance_clock: object
    acceptance_ns: int | None
    deadline: object
    diagnostics: tuple


@dataclass(frozen=True)
class FinalAcceptance:
    first_serial: int
    last_serial: int
    clock: object
    deadline: object
    metadata_settled: bool
    settled: bool
    diagnostics: tuple
    trace_loss: str | None
    metadata_loss: str | None
    trace_journal_failed: bool
    metadata_journal_failed: bool
    clock_error: str | None
    metadata_valid: bool
    capture_failed: bool


@dataclass(frozen=True)
class NoCreationReceipt:
    route: str
    attempt: str
    nonce: str
    boot: str
    collector_attempted: bool


@dataclass(frozen=True)
class Turn:
    found: list
    growing: bool


def root(rows, deadline, *, pin, identity):
    row = next((r for r in rows if r['pid'] == pin['pid']), None)
    if row is None or identity(row, deadline) != pin:
        raise Refusal('collector_supervisor_changed')


def same_original(old, new):
    keys = ('pid', 'ppid', 'uid', 'birth', 'boot')
    return all(old.get(k) == new.get(k) for k in keys)


def remember_identity(state, identity):
    # Record the actual probe even when it proves a refusal.
    prior = [r for r in state.candidates
             if r.get('pid') == identity['pid'] and 'birth' in r]
    state.candidates.append(deepcopy(identity))
    for old in prior:
        if not same_original(old, identity):
            raise Refusal('collector_candidate_reused')
        if old['path'] != identity['path'] and not (
                old['path'] == '/usr/bin/sudo'
                and identity['path'] == '/usr/bin/fs_usage'):
            raise Refusal('collector_candidate_changed')


def chain_identity(state, row, rows, deadline, *, allow_growth, record, ps):
    before = record(row, deadline)
    remember_identity(state, before)
    census = ps(deadline)
    old_children = {r['pid'] for r in rows if r['ppid'] == row['pid']}
    children = [r for r in census if r['ppid'] == row['pid']]
    for child in [r for r in rows if r['ppid'] == row['pid']]+children:
        state.candidates.append(dict(child, unresolved=True))
    new_children = {r['pid'] for r in children}
    if len(old_children) > 1 or len(new_children) > 1:
        raise Refusal('collector_chain_branch')
    after_row = next((r for r in census if r['pid'] == row['pid']), None)
    if after_row is None:
        raise Refusal('collector_identity_disappeared')
    after = record(after_row, deadline)
    remember_identity(state, after)
    if not same_original(before, after):
        raise Refusal('collector_identity_reused')
    if (old_children or new_children) and after['path'] == '/usr/bin/fs_usage':
        raise Refusal('collector_chain_branch')
    if old_children != new_children:
        if (allow_growth and not old_children and len(new_children) == 1
                and before['path'] == after['path'] == '/usr/bin/sudo'):
            state.turn_growing = True
        else:
            raise Refusal('collector_chain_edges_changed')
    if before != after:
        if (before['uid'] != 0 or before['path'] != '/usr/bin/sudo'
                or after['path'] != '/usr/bin/fs_usage'
                or any(r['ppid'] == row['pid'] for r in rows+census)):
            raise Refusal('collector_identity_changed')
        state.convergence.append('kernel_corroborated_terminal_exec')
    return after


def evaluate(state, *, original_pid, supervisor_pid, census, root, member, deadline):
    """Consume the unchanged two-pass turn grammar; waits/clocks stay outside."""
    rows = census(deadline)
    root(rows, deadline)
    by_pid = {r['pid']: r for r in rows}
    current, found = original_pid, []
    while current in by_pid and len(found) < 4:
        row = by_pid[current]
        state.candidates.append(dict(row, unresolved=True))
        identity = member(row, rows, deadline, allow_growth=len(found) < 3)
        if (identity['uid'] != 0 or identity['path'] not in
                ('/usr/bin/sudo', '/usr/bin/fs_usage')):
            raise Refusal('collector_chain_identity')
        if not found and (identity['ppid'] != supervisor_pid
                          or identity['path'] != '/usr/bin/sudo'):
            raise Refusal('collector_root_edge')
        if any(i['pid'] == current for i in found):
            raise Refusal('collector_chain_cycle')
        found.append(identity)
        children = [r['pid'] for r in rows if r['ppid'] == current]
        if len(children) > 1 or (children and identity['path'] == '/usr/bin/fs_usage'):
            raise Refusal('collector_chain_branch')
        if not children:
            break
        current = children[0]
    if not found:
        raise Refusal('collector_original_missing_from_census')
    final = census(deadline)
    root(final, deadline)
    final_map = {r['pid']: r for r in final}
    growing = False
    for i, identity in enumerate(found):
        row = final_map.get(identity['pid'])
        if row is None:
            raise Refusal('collector_chain_disappeared')
        after = member(row, final, deadline,
            allow_growth=i == len(found)-1 and len(found) < 4)
        if not same_original(identity, after):
            raise Refusal('collector_chain_reused')
        if after != identity:
            if i != len(found)-1 or identity['path'] != '/usr/bin/sudo' or after['path'] != '/usr/bin/fs_usage':
                raise Refusal('collector_chain_changed')
            growing = True
        children = [r for r in final if r['ppid'] == identity['pid']]
        expected = [r['pid'] for r in found if r['ppid'] == identity['pid']]
        if [r['pid'] for r in children] != expected:
            if (i == len(found)-1 and identity['path'] == '/usr/bin/sudo'
                    and len(children) == 1 and len(found) < 4):
                state.candidates.append(dict(children[0], unresolved=True))
                growing = True
            else:
                raise Refusal('collector_chain_edges_changed')
    return Turn(found, growing)
