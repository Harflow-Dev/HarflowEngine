"""Record ordered output from the pinned workflow read functions."""
import base64
from collections import Counter
from contextlib import ExitStack
import hashlib
from itertools import product
import json
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
from unittest.mock import patch

sys.path[:0] = sys.argv[1:3]
from harflow_mcp import workflow_responses as oracle, workflow_reads, workflows
from harflow_mcp.workflow_run_documents import WorkflowRunDocumentError, encode, qualify_payload

BASE = dict(workflow_run_id="sample", kind="workflow", name="Straße café",
            definition_hash="sample", prompt="Prompt", repo_path="/fixture", freedom="read_only",
            status="running", instructions="", permission_policy="", revision=1, sequence=1,
            transitions=0, created_at=1, updated_at=2, definition={"name": "Sample"},
            network=None, activations=[], decisions=[], tasks=[], sessions={}, pending=[],
            joins={}, attempt_grants={}, retry_counts={}, retry_grants={},
            suppressed_candidates=[], supervisor_pid=None)
CASES = []


def expand(value):
    if isinstance(value, dict):
        if "$repeat" in value:
            char, count = value["$repeat"]
            return char * count
        if "$rows" in value:
            row, count = value["$rows"]
            return [dict(expand(row), **{key: f"{item}{i}" for key, item in row.items()
                                         if isinstance(item, str) and item.startswith("row-")})
                    for i in range(count)]
        return {key: expand(item) for key, item in value.items()}
    if isinstance(value, list):
        return [expand(item) for item in value]
    return value


def repeat(char, count):
    return {"$repeat": [char, count]}


def rows(row, count):
    return {"$rows": [row, count]}


def run(edits):
    value = dict(BASE, **expand(edits))
    return qualify_payload(value, value["workflow_run_id"])


def record(group, label, edits, args, call):
    case = dict(group=group, label=label, edits=edits, args=args)
    try:
        result = call()
    except ValueError as error:
        case["error"] = str(error)
        result = None
    else:
        case["sha256"] = hashlib.sha256(json.dumps(result).encode()).hexdigest()
        if len(json.dumps(result)) < 420:
            case["example"] = result
    CASES.append(case)
    return result


def single(group, label, edits, call, *args):
    value = run(edits)
    return record(group, label, edits, args, lambda: call(value, *args))


def message(text, status="delivered"):
    return dict(id="row-message", seq=1, status=status, text=text, delivery="queue",
                queued_at=1, target={"kind": "workflow"})


def activation(**extra):
    return dict(id="row-execution", node_id="node", role="worker", status="running",
                created_at=1, tasks=[], **extra)


def rich(char, delta):
    cut = lambda n: repeat(char, n + delta)
    blocker = dict(name=cut(64), since=cut(100), holder_task_ids=[cut(100)] * 9)
    source = dict(workflow_run_id="sample", workflow_name=cut(200), path=["sample"] * 17)
    pending = dict(source, path=[cut(100)] * 17)
    return dict(
        parent_link=dict(workflow_run_id="parent", root_workflow_run_id="root",
                         execution_id=cut(100)), orchestrator_session_owner_run_id="root",
        monitor_controls={"cancel": True}, resolved_from={"prefix": "sam"},
        approval_summary={"pending": 1}, interaction_state={"kind": "caller"},
        messages=[message(cut(200))],
        interaction_history=[dict(interaction_id="resume", action="resume", answer=cut(200),
                                  answered_by="caller", answered_at=1, workflow_run_id="sample")],
        input_source=source, input_delivery_receipt=dict(workflow_run_id="sample", decision_id=cut(100)),
        pending_inputs=[dict(pending, question="- one", node_title=cut(200))],
        pending_attention=[dict(pending, reason=cut(300))],
        checklist_disposition={"reason": cut(256)}, input_question=cut(2000),
        checkout_wait={"reason": cut(300)}, resources={"names": ["gpu"]},
        worktree={"path": "/fixture/tree"}, resource_wait={"blocked_by": [blocker]},
        activations=[activation(result_error=cut(1000), resource_held_waiting_for_slot=True,
                                invocation={"stage": "started", "child_workflow_run_id": "child"},
                                resource_attempt={"id": "lease", "state": "queued"})],
        on_demand_calls=[{"id": "call"}], on_demand_state={"kind": "ready"},
        orchestrator_usage_recovery={"failure_diagnostic": {"reason": cut(500), "reset_at": 42},
                                     "choices": [{"answer": cut(100), "candidate": {"max_turns": 2}}]})


def compact_cases():
    single("compact", "absent", {}, oracle.compact)
    for char, delta in product(("a", "é", "😀"), (-1, 0, 1)):
        edits = rich(char, delta)
        # Isolate groups so a large Unicode field cannot hide a different cut.
        for key, item in edits.items():
            single("compact", f"{key}/{char}/{delta}", {key: item}, oracle.compact)
    single("compact", "all groups", rich("a", -1), oracle.compact)
    single("compact", "read-derived and identity", dict(
        status="completed", finished_at=3, finished_at_sequence=1, resumed_at=2,
        interaction_owner="monitor", settling=True, can_cancel_from_monitor=False,
        monitor_cancel_reason="settled outcome", can_revise_goal=False, goal_revision=2,
        goal_revision_reason="settled outcome", goal_replanning_required=False,
        execution_contract="native", draft_revision=1, scheduling_policy="serial",
        preview_hash="sha256:" + "a" * 64, attention_checkpoint_id="checkpoint",
        pending_input_count=1, pending_attention_count=2,
        optional_review_skip_available=False, input_decision_id="decision"), oracle.compact)
    single("compact", "builder", {"kind": "builder", "status": "building"}, oracle.compact)
    single("compact", "preserve recorded choices", {
        "status": "needs_input", "input_question": "- parsed", "input_question_items": ["explicit"],
        "pending_inputs": [{"question": "- parsed", "question_items": ["explicit"]}],
    }, oracle.compact)
    for n in (7, 8, 9, 15, 16, 17, 19, 20, 21, 99, 100):
        receipt = dict(interaction_id="row-answer", action="resume", answer="yes",
                       answered_by="caller", answered_at=1, workflow_run_id="sample")
        single("compact_limits", str(n), dict(messages=[message("live", "queued"), *[
            dict(message("past"), seq=i + 2) for i in range(min(n, 9))]],
            interaction_history=rows(receipt, n), activations=rows(activation(), n),
            resource_wait={"blocked_by": rows({"name": "row-gpu"}, n)},
            orchestrator_usage_recovery={"choices": rows({"answer": "row-choice"}, n)}),
            oracle.compact)
    for reset in ("2023-02-29T00:00:00Z", "later", True, None):
        edits = {"orchestrator_usage_recovery": {"failure_diagnostic": {"reset_at": reset}}}
        def rejected():
            try:
                run(edits)
            except WorkflowRunDocumentError:
                return False
            raise AssertionError("Invalid reset reached compact output")
        record("reset_qualification", repr(reset), edits, [], rejected)
    for reset in (42, 1.5, "2024-02-29T01:00:00+23:59"):
        single("recovery", str(reset), {"orchestrator_usage_recovery": {
            "failure_diagnostic": {"reset_at": reset}}}, oracle.compact)


def budget_cases():
    original = oracle._metadata_size
    for char, cutoff, delta in product(("a", "é", "😀"), (64, 200), (-1, 0, 1)):
        edits = dict(summary=repeat(char, cutoff + delta),
                     approval_summary={"padding": ""})
        if cutoff == 200:
            edits["name"] = repeat("a", 1800)
        size = original(oracle.compact(run(edits)))
        padding = oracle.BUDGET - 2048 - size + (1 if cutoff == 200 else 1000)
        edits["approval_summary"]["padding"] = repeat("a", padding)
        result = single("compact_budget", f"cut/{char}/{cutoff}/{delta}", edits, oracle.compact)
        assert result["summary"] == char * min(cutoff, cutoff + delta)
        assert ("resource_waits" in result) == (cutoff == 200)
    for step in (0, 1):
        def size(n):
            edits = dict(status="needs_input", input_question=repeat("😀", 3000),
                         summary=repeat("a", 900), approval_summary={"padding": repeat("a", n)},
                         resources={"names": ["gpu"]}, messages=[message("present")],
                         activations=[activation(result_error="error")])
            observed = []

            def measure(result):
                observed.append(original(result))
                return observed[-1]

            with patch.object(oracle, "_metadata_size", measure):
                oracle.compact(run(edits))
            return edits, observed
        _, observed = size(23000)
        center = 23000 + (oracle.BUDGET - 2048) - observed[step]
        for delta in (-1, 0, 1):
            edits, observed = size(center + delta)
            assert observed[step] == oracle.BUDGET - 2048 + delta
            single("compact_budget", f"{step}/{delta}", edits, oracle.compact)


def header_cases():
    header = lambda value: workflows.WorkflowStore.run_header(None, value)
    base = header(run({}))
    assert len(json.dumps(base)) < 2048
    for delta in (-1, 0, 1):
        n = 2048 - len(json.dumps(base)) + delta
        edits = {"definition": {"workflow_id": repeat("a", n + len(base["workflow_id"]))}}
        result = single("header", f"boundary/{delta}", edits, header)
        assert ("details" in result) == (delta <= 0)
        if delta <= 0:
            assert len(json.dumps(result)) == 2048 + delta
    for char in ("a", "é", "😀"):
        for count in (32, 100, 200, 1000):
            edits = {key: repeat(char, count) for key in
                     ("name", "summary", "reason", "wait_reason", "repo_path", "prompt")}
            single("header", f"{char}/{count}", edits, header)
    reductions = {100, 32, 8, "protected", "placeholder"}
    for n in range(0, 2201, 8):
        edits = {"definition": {"workflow_id": "identity" + "a" * n},
                 "prompt": repeat("😀", 200),
                 "sessions": {"orchestrator": {"session_id": "session", "task_id": "task"}}}
        result = header(run(edits))
        reduction = ("placeholder" if result.get("needs_direct_lookup") else
                     len(result["prompt"]) if "prompt" in result else "protected")
        if reduction in reductions:
            edits["definition"]["workflow_id"] = repeat("a", n + len("identity"))
            single("header", f"reduction/{reduction}", edits, header)
            reductions.remove(reduction)
        if not reductions:
            break
    assert not reductions, reductions
    single("header", "settling recomputed", {"status": "completed", "settling": False,
                                           "activations": [activation()]}, header)


def history_cases():
    def page(label, edits, offset, limit):
        values = [run(edit) for edit in expand(edits)]
        return record("history", label, edits, [offset, limit],
                      lambda: oracle.history_page(values, offset, limit))

    ordered = [{"workflow_run_id": "old", "status": "completed", "created_at": 30},
               {"workflow_run_id": "active", "created_at": 2},
               {"workflow_run_id": "tie", "created_at": 2},
               {"workflow_run_id": "settling", "created_at": 3, "status": "failed",
                "settling": True}]
    for offset, limit in ((0, 100), (1, 2), (4, 1), (-1, 1), (0, 0), (0, 101)):
        page(f"{offset}/{limit}", ordered, offset, limit)
    for count in (39, 40, 41, 99, 100, 101):
        page(f"counts/{count}", [{"activations": rows(activation(), count),
             "definition": {"nodes": rows({"id": "row-node", "title": "Label"}, count)}}], 0, 1)
    for count in (9, 10, 11, 19, 20, 21):
        nodes = [{"id": f"node-{index}", "title": f"Label {index}",
                  "agent": {"backend": f"backend-{index:02d}"}} for index in range(count)]
        page(f"attempts and backends/{count}", [{
            "activations": [dict(activation(), tasks=rows(
                {"task_id": "row-task", "status": "running", "attempt": 1}, count))],
            "definition": {"orchestrator": {"backend": "z-last"}, "nodes": nodes},
        }], 0, 1)
    page("limit 100", rows({"workflow_run_id": "row-run"}, 101), 0, 100)
    # Input questions are excluded from compact metadata but counted in history.
    for bound, multiplier in ((48 * 1024, 1), (256 * 1024, 6)):
        base = dict(status="needs_input", input_question="")
        values = [run(dict(base, workflow_run_id=f"row-{i}")) for i in range(multiplier)]
        result = oracle.history_page(values)
        overhead = len(json.dumps(result["runs"][0] if multiplier == 1 else result["runs"]))
        quotient, remainder = divmod(bound - overhead, multiplier)
        for delta in (-1, 0, 1):
            edits = [dict(base, workflow_run_id=f"row-{i}",
                          input_question=repeat("a", quotient + (remainder + delta if i == 0 else 0)))
                     for i in range(multiplier)]
            result = page(f"budget/{bound}/{delta}", edits, 0, 100)
            if multiplier == 1:
                assert ("node_labels" in result["runs"][0]) == (delta <= 0)
            else:
                assert len(result["runs"]) == multiplier - (delta > 0)


def detail_cases():
    edits = dict(
        rich("a", -1), summary=repeat("é😀", 350), activations=[activation()],
        decisions=[{"reason": "Review"}], tasks=[{"id": "check", "title": "Check"}],
        technical_plan="Plan", reason="Why", wait_reason="Wait", failure_reason="Failure",
        attention_reason="Attention", builder_draft={"name": "Draft"}, generated_definition={},
        goal="Goal", goal_history=[{"revision": 1, "goal": "Goal", "created_at": 1}],
        goal_assessment={"status": "met"}, source_repo_path="/source",
        editing_definition={}, source_saved_definition={}, on_demand_nodes=[{"id": "node"}],
        pending=[{"id": "token"}], joins={"join": {}}, released_parallel_groups={"group": {}},
        exhausted_retry_edges=["edge"], worker_usage_recovery={}, usage_recovery_history=[{}],
    )
    for view in oracle.VIEWS:
        single("detail_absent", view, {}, oracle.detail, view, None, 8000)
    for view in (*oracle.VIEWS, "execution:row-execution", "execution:missing", "unknown"):
        single("detail", view, edits, oracle.detail, view, None, 8000)
    cursor = None
    for limit in (1, 200, 200, 8000):
        result = single("detail", f"chunk/{limit}", edits, oracle.detail, "summary", cursor, limit)
        cursor = result["next_cursor"]
    single("detail", "max chunk with remainder", {"summary": repeat("a", 8100)},
           oracle.detail, "summary", None, 8000)
    first = oracle.detail(run(edits), "summary", None, 1)
    cursor = first["next_cursor"]
    decoded = json.loads(base64.urlsafe_b64decode(cursor))
    encode = lambda value: base64.urlsafe_b64encode(json.dumps(value).encode()).decode()
    for bad in ("a", "bm90IGpzb24=", encode([]), encode(dict(decoded, offset=True)),
                encode(dict(decoded, identity=["other"])),
                encode(dict(decoded, offset=first["total_characters"]))):
        single("detail", f"malformed/{bad}", edits, oracle.detail, "summary", bad, 1)
    bom = base64.urlsafe_b64encode(b"\xef\xbb\xbf" + base64.urlsafe_b64decode(cursor)).decode()
    accepted = oracle.detail(run(edits), "summary", bom, 1)
    assert accepted == oracle.detail(run(edits), "summary", cursor, 1)
    single("detail_bom", "byte order mark", edits, oracle.detail, "summary", bom, 1)
    CASES[-1]["difference"] = 10
    single("detail", "stale", {"summary": "changed"}, oracle.detail, "summary", cursor, 1)
    for limit in (0, 8001):
        single("detail", f"limit/{limit}", edits, oracle.detail, "summary", None, limit)


def status_cases():
    from harflow_mcp import (approval_runtime, workflow_attention, workflow_inputs,
                             workflow_interactions, workflow_messages, workflow_on_demand)
    row = dict(workflow_run_id="child", workflow_name="Child", node_title="Review",
               question="Choose", question_items=["A"], decision_id="decision", path=["root"],
               optional_review_skip_available=False, kind="usage_limit", backend="codex",
               model="model")
    for status, waiting_kind, checkpoint in product(
            ("running", "building", "starting", "pending", "paused", "cancelling", "completed",
             "failed", "cancelled"), (None, "empty", "inputs", "attention", "both"), (None, "cp")):
        edits = dict(status=status, attention_reason="old", attention_source={"path": ["old"]},
                     input_question="old?", input_question_items=["old"], input_decision_id="old",
                     input_source={"path": ["old"]}, optional_review_skip_available=True,
                     messages=[message("old")], approval_summary={"pending": 99})
        waiting = None
        if waiting_kind is not None:
            if checkpoint:
                edits["dependency_tree"] = {"root_workflow_id": "root", "workflows": {}}
            else:
                edits["activations"] = [activation(invocation={"child_workflow_run_id": "child"})]
            waiting = dict(pending_inputs=[row] if waiting_kind in ("inputs", "both") else [],
                           pending_attention=[row] if waiting_kind in ("attention", "both") else [])
        view = {"on_demand_state": {"kind": "working"}}
        if status == "building":
            edits["kind"] = "builder"
            view = None
        approval = {"pending": 2}
        interaction = {"interaction_state": {"kind": "monitor"}, "interaction_history": []}
        messages = [message("new", "queued")]
        replacements = ((workflow_on_demand, "projection", view),
                        (approval_runtime, "workflow_summary", approval),
                        (workflow_inputs, "project", waiting),
                        (workflow_attention, "checkpoint_id", checkpoint),
                        (workflow_interactions, "projection", interaction),
                        (workflow_messages, "projection", messages))
        with ExitStack() as stack:
            mocks = [stack.enter_context(patch.object(module, key, return_value=value))
                     for module, key, value in replacements]
            value = run(edits)
            record("status", f"{status}/{waiting_kind}/{checkpoint}", edits,
                   [answer for _, _, answer in replacements],
                   lambda: workflow_reads.on_demand_projection(
                       SimpleNamespace(root=Path.home()), value))
            assert mocks[0].called == (view is not None)
            assert mocks[2].called == (waiting is not None)


def field_cases():
    from harflow_mcp import task_reads
    for subject, vocabulary in (("run header", oracle.RUN_LIST_FIELDS),
                                ("run status", oracle.run_status_fields())):
        for fields in (None, {}, "status", 1, True, 1.5, [], [False, {}, [], None, 2, 2.5],
                       ["statuz", "invalid'field", "statuz"], sorted(vocabulary)):
            def selected(value, subject, fields):
                return sorted(oracle.validate_run_fields(fields, vocabulary, subject))
            with patch.object(task_reads, "_suggest", return_value=None):
                single("fields", f"{subject}/{type(fields).__name__}", {}, selected, subject, fields)
    for status in ("running", "needs_input", "unknown"):
        edits = dict(status=status, summary=repeat("a", 2001), input_question="- choice",
                     interaction_owner="caller", input_decision_id="decision")
        item = oracle.compact(run(edits))
        if status == "unknown":
            item = workflows.WorkflowStore.run_header(None, run(dict(edits, definition={
                "workflow_id": "a" * 3000})))
            edits["definition"] = {"workflow_id": repeat("a", 3000)}
        selected = sorted(oracle.validate_run_fields(["summary"], oracle.RUN_LIST_FIELDS, "run header"))
        record("project", status, edits, [selected, status == "unknown"],
               lambda: oracle.project_run(item, frozenset(selected)))


def read_cases():
    ledger = dict(schema_version=1, owner="caller", control_revision=0, checkpoint_revision=0,
                  sequence=0, episodes=[], requests={}, turns=[], commits=[], history=[])
    with tempfile.TemporaryDirectory(dir=Path.home()) as root:
        store = workflows.WorkflowStore(Path(root) / "state")
        for label, edits in [
            ("stale witness", dict(status="completed", finished_at=3, finished_at_sequence=0)),
            ("reserved on cancelled", dict(status="cancelled", activations=[
                dict(activation(), tasks=[dict(task_id="reserved", status="reserved")])])),
            ("steering ledger", dict(steering=ledger, interaction_epoch=0)),
        ]:
            (store.runs / "sample.json").write_text(json.dumps(encode(run(edits))))
            record("read_document", label, edits, [], lambda: store.get_run("sample"))


def main():
    compact_cases()
    budget_cases()
    header_cases()
    history_cases()
    detail_cases()
    status_cases()
    read_cases()
    field_cases()
    for edits in ({}, {"kind": "builder"}, {"name": "é Σ ß ﬃ", "parent_link": {
            "workflow_run_id": "parent", "root_workflow_run_id": "root"}}):
        single("meta", repr(edits), edits, oracle.run_meta)
    path, commit, tree = sys.argv[3:6]
    output = Path(path)
    output.mkdir(parents=True, exist_ok=True)
    data = (json.dumps(dict(base=BASE, cases=CASES), separators=(",", ":")) + "\n").encode()
    assert len(data) < 1_500_000
    (output / "output.json").write_bytes(data)
    proof = dict(commit=commit, tree=tree, interpreter=sys.version.split()[0],
                 sha256={"output.json": hashlib.sha256(data).hexdigest()},
                 counts=dict(sorted(Counter(case["group"] for case in CASES).items())),
                 differences={"7": "Suppress the suggestions in Python field refusals.",
                              "10": "Refuse a cursor with a byte order mark."})
    (output / "PROVENANCE-output.json").write_text(json.dumps(proof, indent=2) + "\n")


if __name__ == "__main__":
    main()
