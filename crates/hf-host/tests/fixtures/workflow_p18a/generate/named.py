"""Irregular Python rules and the stage-specific refusal inputs."""
from copy import deepcopy
import hashlib
import json

from shapes import DIGEST, display


def run(*path):
    return ("run", *path)


def activation(*path):
    return run("activations", 0, *path)


def task(*path):
    return activation("tasks", 0, *path)


def named_cases(c):
    from harflow_mcp.workflow_run_documents import CORE
    required = [
        (run(), CORE),
        (activation(), ("id", "node_id", "role", "status", "created_at", "tasks")),
        (task(), ("task_id", "status")),
        (task("dispatcher_identity"), ("pid", "start_time", "markers")),
        (run("messages", 0), ("id", "seq", "target", "queued_at", "status",
                             "delivery", "text", "execution_id", "delivery_task_id")),
        (run("messages", 0, "target"), ("kind", "task_id", "node_id", "role")),
        (task("resource_attempt"), ("state",)),
    ]
    for path, fields in required:
        for key in fields:
            c.delete("required", (*path, key))
    for path in (task("resource_attempt", "state"), run("orchestrator_config", "conversation_profile"),
                 *(run("messages", 0, key) for key in ("status", "delivery", "responder")),
                 run("messages", 0, "target", "kind")):
        c.set("closed_sets", path, "unknown-value")
    for value in ("", "a" * 100, "a" * 101, "_prefix", "é", "a-b.c_d"):
        c.add("limits", [(run("workflow_run_id"), "set", value)], source=value)
    for path in (task("task_id"), run("child_session_selection", "source_child_workflow_run_id"),
                 run("input_source", "path", 0),
                 activation("authorized_artifact_refs", 0, "owner_task_id"),
                 activation("authorized_artifact_refs", 0, "workflow_run_id")):
        for value in ("", "a" * 100, "a" * 101):
            c.set("limits", path, value)
    diagnostic = run("worker_usage_recovery", "failure_diagnostic", "reset_at")
    for value in ("0001-01-01T00:00:00Z", "9999-12-31T23:59:59-23:59",
                  "2024-01-01T00:00:00+24:00", "2023-02-29T00:00:00Z",
                  "2024-01-01T00:00:00." + "0" * 79 + "Z",
                  "2024-01-01T00:00:00." + "0" * 80 + "Z", 10**400, 0, -1.5):
        c.set("timestamps", diagnostic, value)
    for value in (None, False, 4, "relative"):
        c.set("custom", run("orchestrator_config", "observe_repos"), [value])
    for count in (7, 8):
        c.set("custom", run("orchestrator_config", "observe_repos"), ["/example"] * count)
    for key in ("nodes", "on_demand_nodes", "connections"):
        c.set("custom", run("definition", key, 0), False)
    c.set("custom", run("definition", "orchestrator", "fallbacks", 0), False)
    c.set("custom", run("status"), "future-status")
    c.set("custom", run("pending", 0, "branch_ids", "sample"), False)
    c.set("custom", activation("worker_steering_receipts"), [])
    c.set("custom", activation("worker_steering_receipts", "sample"), DIGEST[:-1])
    c.set("custom", activation("worker_steering_receipts"), {"_bad": DIGEST})
    for key, digest in (("steering_hold_receipts", "target_digest"),
                        ("steering_action_receipts", "command_digest")):
        row = run(key, "sample")
        c.set("steering_receipts", row, None)
        for field, bad in (("root_workflow_run_id", "other"), ("turn_id", "other"),
                           (digest, "bad"), (digest, 0)):
            c.set("steering_receipts", (*row, field), bad)
        c.set("steering_receipts", (*row, "extra"), True)
        c.delete("steering_receipts", (*row, digest))
        if key == "steering_action_receipts":
            c.set("steering_receipts", (*row, "state"), "other")
    interactions(c)
    ledger(c)
    envelope(c)
    deferred(c)
    bounds(c)
    order(c)


def interactions(c):
    caller = {"kind": "managed_task", "identity": {"pid": 2, "start_time": "stamp",
                "markers": ["marker"]}, "task_id": "sample", "session_id": "session"}
    c.bases["caller"] = deepcopy(c.bases["rich"])
    c.bases["caller"]["run"]["interaction_caller"] = caller
    assert c.add("caller", base="caller") is None
    for value in (None, {"kind": "other"}, {"kind": "unknown", "identity": {}},
                  {"kind": "unknown", "identity": None},
                  {"kind": "external_parent", "identity": caller["identity"]}):
        c.set("caller", run("interaction_caller"), value)
    for fields, bad in [(("session_id",), 0), (("session_id",), ""),
                        (("session_id",), None), (("task_id",), "_bad"),
                        (("identity",), []), (("identity",), {}),
                        (("identity", "pid"), True), (("identity", "pid"), 1),
                        (("identity", "start_time"), 0), (("identity", "start_time"), " "),
                        (("identity", "markers"), "marker"), (("identity", "markers"), [0]),
                        (("identity", "markers"), [""]), (("identity", "markers"), [])]:
        c.set("caller", run("interaction_caller", *fields), bad, base="caller")
    for field in caller:
        c.delete("caller", run("interaction_caller", field), base="caller")
    row = c.bases["rich"]["run"]["interaction_history"][0]
    for key in row:
        c.delete("history", run("interaction_history", 0, key))
    for key, value in (("extra", True), ("answer_truncated", False), ("interaction_id", ""),
                       ("action", "other"), ("answered_by", "other"), ("answered_at", 0)):
        c.set("history", run("interaction_history", 0, key), value)
    c.set("history", run("interaction_history"), [row, row])
    for count in (100, 101):
        c.set("history", run("interaction_history"),
              [dict(row, interaction_id=str(i)) for i in range(count)])
    for length in (32768, 32769):
        c.set("history", run("interaction_history", 0, "answer"), "é" * length)
    rows = [dict(row, interaction_id=str(i), answer="x" * 52000) for i in range(5)]
    limit = 256 * 1024 - len(json.dumps(rows, ensure_ascii=False).encode())
    rows[0]["answer"] += "x" * limit
    c.set("history", run("interaction_history"), rows)
    rows[0]["answer"] += "x"
    c.set("history", run("interaction_history"), rows)


def ledger(c):
    empty = dict(schema_version=1, owner="caller", control_revision=0, checkpoint_revision=0,
                 sequence=0, episodes=[], requests={}, turns=[], commits=[], history=[])
    c.bases["ledger"] = deepcopy(c.bases["rich"])
    c.bases["ledger"]["run"].update(steering=empty, interaction_epoch=0)
    assert c.add("ledger", base="ledger") is None
    for key in empty:
        c.delete("ledger", run("steering", key), base="ledger")
    for key, value in (("schema_version", True), ("schema_version", 3), ("owner", "other"),
                       ("control_revision", -1), ("checkpoint_revision", -1), ("sequence", -1),
                       ("episodes", {}), ("turns", {}), ("commits", {}), ("history", {}),
                       ("requests", [])):
        c.set("ledger", run("steering", key), value, base="ledger")
    c.delete("ledger", run("interaction_epoch"), base="ledger")
    c.set("ledger", run("interaction_epoch"), -1, base="ledger")


def envelope(c):
    for key in ("product", "format", "v", "product_version", "run"):
        c.delete("envelope", (key,))
    for key, values in {
        "product": ("foreign", None), "format": ("foreign", None),
        "v": (True, 1.0, "1", 0, 2), "run": (None, [], 1),
        "product_version": (True, "", "0.0.0", "0.0.99+local", "0.1.0", "1.0.0",
                            "0.0.0-alpha", "00.0.1", "0.0.2147483647", "0.0.2147483648",
                            "0.0.1+" + "a" * 250, "0.0.1+" + "a" * 251),
    }.items():
        for value in values:
            c.set("envelope", (key,), value)
    c.set("envelope", (), [])
    c.set("envelope", run("workflow_run_id"), "different")
    c.set("envelope", run("additive"), float("inf"))
    for raw, label in ((("hex", "ff"), "utf8"), (("hex", "21"), "syntax"),
                       (("bom", None), "bom"), (("digits", 4301), "integer")):
        c.add("envelope", raw=raw, override=[9, label])
    c.set("envelope", run("additive"), "\ud800", override=[6, "surrogate"])
    for version in ("0.0.14+local", "0.0.14+", "-1.0.0", "0.0.١"):
        c.set("envelope", ("product_version",), version)
    c.set("envelope", ("unknown",), {"kept": False})


def bounds(c):
    maximum = 4 * 1024 * 1024
    c.add("bounds", raw=["pad", maximum])
    c.add("bounds", raw=["pad", maximum + 1], override=[1, "bytes"])
    from shapes import paths
    for depth in (78, 79, 80, 81):
        value = []
        for _ in range(depth - 3):
            value = [value]
        edits = [(run("additive"), "set", value)]
        doc = dict(c.bases["rich"])
        doc["run"] = dict(doc["run"], additive=value)
        actual = max(len(path) + 1 for path, item in paths(doc) if isinstance(item, (dict, list)))
        c.add("bounds", edits, override=[1, "depth"] if actual > 80 else None)


def deferred(c):
    inherited = dict(source_workflow_run_id="sample", source_execution_id="sample",
                     source_sequence=0, original_request="", technical_plan="",
                     technical_plan_execution_id=None, inputs=[], ancestors=None)
    digest = hashlib.sha256(json.dumps(inherited, sort_keys=True, ensure_ascii=False,
                                       separators=(",", ":")).encode()).hexdigest()
    spec = dict(version=1, sha256=digest, payload=inherited)
    cases = [(run("caller_record"), {}), (run("inherited_context"), spec),
             (activation("invocation", "inherited_context"), spec),
             (run("interaction_handover"), dict(timestamp=1, reason="pid_absent",
                                                previous_owner="caller", responder="monitor",
                                                action="resume")),
             (run("poststart"), {}), (activation("poststart_future"), True),
             (task("poststart_future"), True), (task("dispatch_stage"), "poststart_sample"),
             (task("resource_attempt", "poststart_grant_generation"), 1),
             (activation("resource_attempt", "poststart_grant_generation"), 1),
             (activation("poststart_settlement"), {}),
             (activation("normal_progress_receipt"), {})]
    for path, value in cases:
        c.set("deferred", path, value, override=[2, display(path[1:])])
    for path, value in [(("schema_version",), 2), (("extension",), {}),
                        *(( (key,), {"request": {}} if key == "requests" else [{}])
                          for key in ("episodes", "requests", "turns", "commits", "history"))]:
        location = ("steering",) if path[0] == "schema_version" else ("steering", *path)
        if isinstance(value, list):
            location += (0,)
        elif path[0] == "requests":
            location += ("request",)
        c.set("deferred", run("steering", *path), value, base="ledger",
              override=[2, display(location)])
    for key, value in (("episodes", [{}] * 33), ("turns", [{}] * 33),
                       ("commits", [{}] * 33), ("history", [{}] * 513),
                       ("requests", {str(i): {} for i in range(257)})):
        c.set("ledger", run("steering", key), value, base="ledger")
    for edit in (
        [(run("inherited_context"), "set", dict(spec, version=2))],
        [(run("inherited_context"), "set", dict(spec, extension=True))],
        [(run("inherited_context"), "set", dict(spec, payload={}))],
        [(run("inherited_context"), "set", dict(spec, sha256="bad"))],
    ):
        c.add("deferred", edit, override=[2, "run.inherited_context"])
    progress = dict(v=1, kind="normal_transition", execution_id="sample", origin_token_id="sample",
                    routed_token_id="sample", visit_id="sample", result_digest=DIGEST,
                    decision_id="sample", decision_activation_id=None, decision_digest=DIGEST,
                    transition_sequence=1)
    for edit in (
        {"v": 2}, {"kind": "other"}, {"decision_activation_id": "sample"},
        {"transition_sequence": None}, {"transition_sequence": 0},
        {"kind": "normal_decision"}, {"kind": "normal_decision", "decision_activation_id": "sample"},
        {},
    ):
        c.set("deferred", activation("normal_progress_receipt"), dict(progress, **edit),
              override=[2, "run.activations[0].normal_progress_receipt"])
    c.set("deferred", run("caller_record"), None, override=[2, "run.caller_record"])
    from shapes import paths
    for path, value in paths(c.bases["rich"]["run"]):
        if isinstance(value, dict) and {"enforcement", "outcome", "git_baseline"} <= value.keys():
            for field in ("enforcement", "outcome", "git_baseline", "extra_writable_paths"):
                location = run(*path, field)
                c.set("deferred", location, [{}] if field == "extra_writable_paths" else {},
                      override=[2, display(location[1:])])


def order(c):
    faults = [
        (("product",), "set", "foreign"), (("v",), "set", False),
        (("product_version",), "set", "bad"), (run("additive"), "set", float("inf")),
        (run("kind"), "delete", None), (run("workflow_run_id"), "set", "other"),
        (run("name"), "set", []),
        (run("steering_hold_receipts", "sample", "target_digest"), "set", "bad"),
        (run("steering"), "set", None), (run("interaction_caller"), "set", None),
        (run("interaction_history", 0, "answer_truncated"), "set", False),
    ]
    for left, right in zip(faults, faults[1:]):
        c.add("order_steps", [left, right])
    c.add("order_steps", faults[2:4], source="_bad")
    c.add("order_steps", faults[3:5], source="_bad")
    poststart = (run("poststart"), "set", {})
    progress = (activation("normal_progress_receipt"), "set", {
        "v": 1, "kind": "normal_transition", "execution_id": "sample",
        "origin_token_id": "sample", "routed_token_id": "sample", "visit_id": "sample",
        "result_digest": DIGEST, "decision_id": "sample", "decision_activation_id": None,
        "decision_digest": DIGEST, "transition_sequence": 1,
    })
    c.add("order_steps", [faults[7], poststart])
    c.add("order_steps", [poststart, progress],
          override=[2, "run.activations[0].normal_progress_receipt"])
    c.add("order_steps", [progress, faults[8]],
          override=[2, "run.activations[0].normal_progress_receipt"])
    handover = (run("interaction_handover"), "set", {})
    c.add("order_steps", [faults[9], handover])
    c.add("order_steps", [handover, faults[10]], override=[2, "run.interaction_handover"])
    c.add("order_steps", [faults[10], (run("caller_record"), "set", None)])
