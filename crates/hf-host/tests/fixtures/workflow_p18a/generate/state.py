"""Record persisted run state using the pinned workflow store."""
from collections import Counter
from copy import deepcopy
from itertools import product
import hashlib
import json
from pathlib import Path
import sys
import tempfile
from unittest.mock import patch

sys.path[:0] = sys.argv[1:3]
from harflow_mcp import workflow_interactions, workflow_reads, workflows
from harflow_mcp.workflow_attention import SUSPENDED
from harflow_mcp.workflow_completion import qualified_finished_at
from harflow_mcp.workflow_native_policy import digest
from harflow_mcp.workflow_run_documents import encode
from harflow_mcp.wait_policy import WORKFLOW_TERMINAL

NOW = 1700000000.25
SUSPENSION = {
    "attention_reason": "waiting", "attention_source": {"workflow_run_id": "sample", "path": ["node"]},
    "input_question": "Continue?", "input_question_items": ["Continue?"],
    "input_decision_id": "decision", "input_source": {"workflow_run_id": "sample", "path": ["node"]},
    "optional_review_skip_available": True,
}
EVENTS = {
    "paused": "control:pause", "cancelling": "control:cancel", "cancelled": "control:cancel",
    "running": "control:resume", "pending": "control:resume",
}


def packed(value):
    return json.dumps(value, ensure_ascii=True, separators=(",", ":")).encode()


def stored(store, rid):
    with workflows.state_session(store.state_layout):
        return store._read_run(rid)[0]


def initial(store, label, owner, network, goal=None, worktree=None, native=False):
    definition = {"name": "Fixture", "workflow_id": "fixture", "nodes": [], "connections": []}
    if native:
        definition.update(revision=7, on_demand_nodes=[{"id": "inspect", "execution_mode": "prefer_subagent"}])
    tree = {"root_workflow_id": "fixture", "workflows": {}, "edges": [], "access": {}}
    contracts = {"root_workflow_id": "fixture", "owners": {}}
    preview = digest({"definition": definition, "dependency_tree": tree, "repo_path": "/",
                      "network": network, "owner_contracts": contracts,
                      **({"worktree": worktree} if worktree else {})})
    caller = workflow_interactions.admission()
    disk_worktree = None
    if worktree:
        root = store.root.parent / "worktrees"
        disk_worktree = dict(worktree, root=str(root), path=str(root / label))
    with patch.object(workflows.time, "time", return_value=NOW):
        created = store.create_run(
            definition, "Inspect café", Path("/"), freedom="unrestricted",
            permission_policy="saved_node", network=network, dependency_tree=tree,
            owner_contracts=contracts, goal=goal, run_id=label, worktree=disk_worktree,
        )
        # This is the second write in start_workflow, immediately before establish_anchor.
        store.update_run(label, lambda run: run.update(interaction_owner=owner, preview_hash=preview),
                         "interaction_owner")
    args = dict(run_id=label, definition=definition, definition_hash=created["definition_hash"],
                prompt=created["prompt"], repo_path=created["repo_path"], network=network, now=NOW,
                dependency_tree=tree, owner_contracts=contracts, goal=goal, worktree=worktree,
                interaction_caller=caller, interaction_owner=owner, preview_hash=preview)
    after = stored(store, label)
    if worktree:
        # Make the two temporary checkout paths portable without changing keys or order.
        assert after["worktree"] == disk_worktree
        after["worktree"].update(root=worktree["root"], path=worktree["path"])
    return {"input": args, "after": after}


class State:
    def __init__(self, store):
        self.store = store
        self.documents = []
        self.ids = {}
        self.steps = []
        self.changes = Counter()

    def intern(self, document):
        key = packed(document)
        if key not in self.ids:
            self.ids[key] = len(self.documents)
            self.documents.append(document)
        return self.ids[key]

    def seed(self, base, **edit):
        # Install an independently qualified historical document, then exercise
        # update_run against that real on-disk source.
        run = deepcopy(base)
        run.update(edit)
        rid = run["workflow_run_id"]
        (self.store.runs / f"{rid}.json").write_bytes(packed(encode(run)))
        return rid

    def step(self, group, rid, event, resumed, mutate):
        before = stored(self.store, rid)
        candidate = None

        def capture(run):
            nonlocal candidate
            mutate(run)
            candidate = deepcopy(run)

        now = NOW + len(self.steps) + 1
        with patch.object(workflows.time, "time", return_value=now):
            self.store.update_run(rid, capture, event, resumed=resumed)
        after = stored(self.store, rid)
        for key in candidate.keys() | after.keys():
            if key not in candidate or key not in after or packed(candidate[key]) != packed(after[key]):
                self.changes[key] += 1
        self.steps.append({"group": group, "before": self.intern(before),
                           "candidate": self.intern(candidate), "event": event, "now": now,
                           "resumed": resumed, "after": self.intern(after)})


def status_pairs(state, base):
    # Cover all status classes, with both resume flag values.
    statuses = (*workflow_reads.RUN_STATUSES, "timed_out", "future_status")
    for previous, following, resumed in product(statuses, statuses, (False, True)):
        event = "control:recover" if previous == "failed" and following == "running" else EVENTS.get(following, "transition")
        rid = state.seed(base, status=previous)
        state.step("status_pairs", rid, event, resumed, lambda run: run.update(status=following))


def activation(status):
    return {"id": "execution", "node_id": "node", "role": "worker", "status": "running",
            "created_at": NOW, "tasks": [{"task_id": "attempt", "status": status, "attempt": 1}]}


def focused(state, base):
    for previous, replacement, resumed in product(
            ("needs_input", "needs_attention", "paused", "failed"), (False, True), (False, True)):
        rid = state.seed(base, status=previous, **SUSPENSION)
        def change(run):
            run["status"] = "running"
            if replacement:
                run.update(attention_reason="new", attention_source={"path": ["new"]},
                           input_question="New?", input_question_items=["New?"],
                           input_decision_id="new", input_source={"path": ["new"]},
                           optional_review_skip_available=False)
        state.step("suspension", rid, "control:resume", resumed, change)

    receipt = {"accepted_at": NOW, "delivery": {"id": "input"}}
    for old, new, resumed in product((False, True), (False, True), (False, True)):
        rid = state.seed(base, status="needs_input", accepted_inputs={"input": receipt} if old else {})
        state.step("accepted_inputs", rid, "control:resume", resumed,
                   lambda run: run.update(accepted_inputs={"input": receipt} if new else {}))

    for extra in ({}, {"attention_checkpoint": 9}, {"failed_since_sequence": 2, "failed_since_source": "legacy"}):
        rid = state.seed(base, status="failed", **extra)
        state.step("markers", rid, "transition", False, lambda run: None)
        state.step("markers", rid, "control:recover", True, lambda run: run.update(status="running"))
    rid = state.seed(base, status="running", failed_since_source="legacy")
    state.step("markers", rid, "transition", False, lambda run: run.update(status="failed"))
    state.seed(dict(base, workflow_run_id="root"))

    rid = state.seed(base, status="running", parent_link={"workflow_run_id": "root", "root_workflow_run_id": "root"},
                     failed_since_sequence=1, pause_origin="caller")
    state.step("markers", rid, "transition", False, lambda run: run.update(status="completed"))

    for witness in (0, 1):
        rid = state.seed(base, status="completed", finished_at=NOW - 10, finished_at_sequence=witness)
        state.step("completion", rid, "transition", False, lambda run: run.update(status="failed"))

    for patch_fields in ({"attention_reason": "new"}, {"failure_reason": "new"},
                         {"failed_decision_id": "new"}, {"attention_source": {"path": ["new"]}},
                         {"pending": [{"id": "new", "node_id": "node"}]},
                         {"activations": [activation("running")]}, {"summary": "progress only"}):
        rid = state.seed(base, status="needs_attention", attention_checkpoint=1)
        state.step("checkpoint", rid, "transition", False, lambda run: run.update(patch_fields))
    rid = state.seed(base, settling=True, can_cancel_from_monitor=True, monitor_cancel_reason="stale",
                     messages=[{"id": "message", "seq": 1, "status": "queued", "text": "hello",
                                "delivery": "queue", "queued_at": NOW, "target": {"kind": "workflow"}}])
    state.step("derived_fields", rid, "control:cancel", False, lambda run: run.update(status="cancelled"))
    rid = state.seed(base, status="paused", goal="Original", goal_revision=1)
    state.step("goal_control", rid, "control:revise_goal", False,
               lambda run: run.update(goal="Revised", goal_revision=2, goal_replanning_required=True))
    rid = state.seed(base, sequence=(1 << 63) - 2, finished_at_sequence=(1 << 63) - 2)
    state.step("sequence_limit", rid, "transition", False, lambda run: None)
    state.step("sequence_boundary", rid, "transition", False, lambda run: None)


def projections():
    statuses = (*workflow_reads.RUN_STATUSES, "timed_out", "future_status")
    vocabulary = [{"status": status, "known": status in workflow_reads.RUN_STATUSES,
                   "terminal": status in WORKFLOW_TERMINAL, "suspended": status in SUSPENDED}
                  for status in statuses]
    settling = []
    for statuses in ((), ("completed",), ("reserved",), ("running",), ("uncertain",),
                     ("starting", "starting"), ("failed", "reserved"), ("future_status",)):
        run = {"activations": [activation(status) for status in statuses]}
        settling.append({"run": run, "expected": workflows._run_settling(run)})
    finished = []
    for status, sequence, witness, stamp in product(
            ("running", "completed", "failed", "timed_out", "future_status"),
            (0, 1, -1, True), (None, 0, 1, -1, True), (None, 0, NOW, "time", True)):
        run = {"status": status, "sequence": sequence, "finished_at_sequence": witness, "finished_at": stamp}
        finished.append({"run": run, "expected": qualified_finished_at(run)})
    return vocabulary, settling, finished


def main():
    output, commit, tree = sys.argv[3:6]
    with tempfile.TemporaryDirectory(dir=Path.home()) as directory:
        store = workflows.WorkflowStore(Path(directory) / "state")
        starts = [
            initial(store, "sample", "caller", None),
            initial(store, "monitor", "monitor", False, goal="Review café", native=True),
            initial(store, "worktree", "caller", True,
                    worktree={"root": "/fixture-worktrees", "path": "/fixture-worktrees/worktree",
                              "source_repo_path": "/fixture-source"}),
        ]
        state = State(store)
        status_pairs(state, starts[0]["after"])
        focused(state, starts[0]["after"])
    vocabulary, settling, finished = projections()
    fixture = {"initial": starts, "documents": state.documents, "updates": state.steps,
               "vocabulary": vocabulary, "settling": settling, "finished": finished}
    data = packed(fixture) + b"\n"
    out = Path(output)
    out.mkdir(parents=True, exist_ok=True)
    (out / "state.json").write_bytes(data)
    counts = Counter(step["group"] for step in state.steps)
    counts.update(initial=len(starts), vocabulary=len(vocabulary), settling=len(settling), finished=len(finished))
    provenance = {"commit": commit, "tree": tree, "interpreter": sys.version.split()[0],
                  "sha256": {"state.json": hashlib.sha256(data).hexdigest()},
                  "counts": dict(sorted(counts.items())), "changed_fields": dict(sorted(state.changes.items()))}
    (out / "PROVENANCE-state.json").write_text(json.dumps(provenance, indent=2) + "\n")


if __name__ == "__main__":
    main()
