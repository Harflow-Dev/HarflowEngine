"""Collect ordered answers and previews from the pinned Python launcher."""
from collections import Counter
from contextlib import ExitStack
from copy import deepcopy
import hashlib
from itertools import product
import json
import os
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
from types import SimpleNamespace
from unittest.mock import patch

sys.path[:0] = sys.argv[1:3]
from harflow_mcp import approval_runtime, backends, workflow_native_policy
from harflow_mcp import workflow_references as refs, workflows as wf, worktrees
from harflow_mcp.backends import native

REPO = "/p18a-preview-repository"


def reject_processes(event, _args):
    if event in {"subprocess.Popen", "os.system", "os.posix_spawn", "os.exec", "os.fork"}:
        raise AssertionError(f"Oracle attempted to start a process: {event}")


def agent(id="worker", settings=None, **node):
    return dict(id=id, type="agent", instructions="Inspect", freedom="read_only",
                execution_mode="prefer_subagent", agent={"backend": "codex", **(settings or {})}) | node


def graph(name, *steps, owner=None, **options):
    nodes = [dict(id="start", type="start"), *steps, dict(id="end", type="end")]
    links = [(a["id"], b["id"]) for a, b in zip(nodes, nodes[1:])]
    return dict(name=name, routing_mode="explicit", orchestrator={"backend": "codex", **(owner or {})},
                nodes=nodes, connections=edges(links)) | options


def edges(links):
    return [dict(id=f"edge{i}", source=a, target=b) for i, (a, b) in enumerate(links)]


def parallel():
    start = dict(id="split", type="parallel_start", parallel_group_id="pair")
    end = dict(id="join", type="parallel_end", parallel_group_id="pair")
    definition = graph("parallel", start, agent("left"), agent("right"), end, routing_mode="explicit")
    definition["connections"] = edges([("start", "split"), ("split", "left"), ("split", "right"),
                                      ("left", "join"), ("right", "join"), ("join", "end")])
    return definition


def ref(id, target, mode):
    return dict(id=id, type="workflow", workflow_ref={"workflow_id": target},
                orchestrator_mode=mode, instructions="Delegate")


class Script:
    def __init__(self, options):
        self.options = options
        self.calls = []
        self.python_calls = []
        self.queries = 0

    def adapter(self, backend):
        parallel_support = self.options.get("parallel", True)
        self.calls.append(["adapter", backend.name, parallel_support])
        if parallel_support is not None:
            return SimpleNamespace(supports_parallel=parallel_support, eligible=self.eligible)
        return None

    def version(self, backend):
        answer = "1.2.3-fixture"
        self.python_calls.append(["version", backend.name, answer])
        return answer

    def eligible(self, parent, candidate, request):
        index = self.queries
        self.queries += 1
        answer = self.options.get("eligibility", {}).get(index)
        self.calls.append(["eligible", vars(parent), candidate, request["freedom"], request["network"], answer])
        self.python_calls.append(["eligible", index, request, answer])
        if isinstance(answer, dict):
            raise {"value": ValueError, "os": OSError}[answer["kind"]](answer["text"])
        return answer

    def validate(self, backend, enabled, freedom, max_turns, *, write):
        error = self.options.get("approval_error") if enabled else None
        self.python_calls.append(["validate", backend.name, enabled, freedom, max_turns, write, error])
        if error:
            raise ValueError(error)

    def qualify(self, backend):
        self.python_calls.append(["qualify", backend, "fixture-protocol"])
        return "fixture-protocol"

    def write(self, backend, enabled, approvals, version):
        self.python_calls.append(["write", backend, enabled, approvals, version, None])

    def transport(self, backend):
        self.python_calls.append(["transport", backend.name, "fixture-transport"])
        return "fixture-transport"

    def trace(self, frame, event, arg):
        # Capture the actual boundary collapsed into the Rust ApprovalPlanner port.
        if frame.f_code.co_filename != workflow_native_policy.__file__ or frame.f_code.co_name != "approval_contract":
            return None
        if event == "call":
            call = ["approval", frame.f_locals["candidate"], frame.f_locals["access"], None]
            self.calls.append(call)
        elif event == "exception":
            self.calls[-1][-1] = str(arg[1])
        elif event == "return" and arg is not None:
            self.calls[-1][-1] = arg
        return self.trace

    def install(self, stack):
        for module, name, replacement in [(native, "adapter", self.adapter),
                                           (backends, "version", self.version),
                                           (approval_runtime, "validate", self.validate),
                                           (approval_runtime, "transport", self.transport)]:
            stack.enter_context(patch.object(module, name, replacement))
        for name in ("codex", "claude"):
            backend = backends.get(name)
            stack.enter_context(patch.object(backend, "qualify_caller_approvals",
                                             lambda name=name: self.qualify(name)))
            stack.enter_context(patch.object(backend, "validate_caller_write_approvals",
                                             lambda *args, name=name: self.write(name, *args)))


def run(home, group, id, definition, *, children=(), overrides=None, network=None, worktree=None, **options):
    script = Script(options)
    with TemporaryDirectory(dir=home) as temp, ExitStack() as stack:
        root = Path(temp)
        storage = wf.WorkflowStore(root / "state")
        repo = root / "repo"
        repo.mkdir()
        # Keep digest inputs stable without creating paths outside the temporary root.
        original_resolve = Path.resolve
        stack.enter_context(patch.object(Path, "resolve",
            lambda path, *a, **kw: Path(REPO) if path == repo else original_resolve(path, *a, **kw)))
        stack.enter_context(patch.dict(os.environ, {worktrees.ROOT_ENV: "/p18a-preview-worktrees"}))
        ids = iter(f"{i:032x}" for i in range(1, len(children) + 2))
        with patch.object(refs, "new_workflow_id", lambda: next(ids)), patch.object(wf.time, "time", lambda: 1760000000.25):
            for child in (*children, definition):
                storage.save(child["name"], child)
        name = definition["name"]
        stored = storage.get(name)
        pins = []
        resolve = refs.resolve_dependencies

        def capture(*args, **kwargs):
            result = resolve(*args, **kwargs)
            pins.append(deepcopy(result))
            return result

        stack.enter_context(patch.object(refs, "resolve_dependencies", capture))
        script.install(stack)
        sys.settrace(script.trace)
        try:
            expected = wf.preview_workflow_run(name, repo, root=storage.root, overrides=overrides,
                                               network=network, worktree=worktree)
            refusal = None
        except (ValueError, wf.WorkflowError) as error:
            expected, refusal = None, str(error)
        finally:
            sys.settrace(None)
        assert len(pins) == 1, (id, refusal)
        assert (refusal is not None) == options.get("refuses", False), (id, refusal)
        assert script.queries >= max(options.get("eligibility", {}), default=-1) + 1, id
        return dict(group=group, id=id, name=name, definition=stored, tree=pins[0],
                    overrides=overrides, network=network, worktree_requested=worktree is not None,
                    expected=expected, refusal=refusal, calls=script.calls,
                    python_calls=script.python_calls)


def fallback_cases(add):
    approval = dict(backend="claude", caller_approvals=True)
    reasons = [
        ({"execution_mode": "headless"}, {}),
        ({"session_mode": "resume"}, {}),
        ({}, {"backend": "claude"}),
        ({}, approval),
        ({}, {"group_report_output": True}),
        ({}, {"git_https_rewrite": False}),
        ({"freedom": "write_in_repo"}, {"backend": "claude", "allowed_commands": ["x"]}),
        ({}, {"background_idle_seconds": 30}),
    ]
    for i, (node, settings) in enumerate(reasons):
        add("fallback", str(i), graph("fallback", agent(settings=settings, **node), owner={"backend": "claude"} if i in (3, 6) else None))
    add("fallback", "owner_approval", graph("fallback", agent(settings={"backend": "claude"}), owner=approval))
    add("fallback", "no_adapter", graph("fallback", agent()), parallel=None)
    add("fallback", "parallel", parallel(), parallel=False)
    add("fallback", "eligible_reason", graph("fallback", agent()), eligibility={0: "Model mismatch"})
    for kind in ("value", "os"):
        add("fallback", f"verification_{kind}", graph("fallback", agent()),
            eligibility={0: {"kind": kind, "text": "Version evidence unavailable"}})
    add("precedence", "headless_resume", graph("precedence", agent(execution_mode="headless", session_mode="resume")))
    add("precedence", "resume_mismatch", graph("precedence", agent(settings={"backend": "claude"}, session_mode="resume")))
    add("precedence", "mismatch_approvals", graph("precedence", agent(), owner=approval))
    claude = {"backend": "claude"}
    commands = {**claude, "allowed_commands": ["x"]}
    add("precedence", "approval_group", graph("precedence",
        agent(settings={**claude, "group_report_output": True}), owner=approval))
    add("precedence", "group_git", graph("precedence",
        agent(settings={"group_report_output": True, "git_https_rewrite": True})))
    add("precedence", "git_commands", graph("precedence",
        agent(freedom="write_in_repo", settings={**commands, "git_https_rewrite": True}), owner=claude))
    add("precedence", "commands_idle", graph("precedence",
        agent(freedom="write_in_repo", settings={**commands, "background_idle_seconds": 30}), owner=claude))
    add("precedence", "idle_adapter", graph("precedence", agent(settings={"background_idle_seconds": 30})), parallel=None)
    add("precedence", "adapter_parallel", parallel(), parallel=None)


def preview_cases(add):
    approval = dict(backend="claude", caller_approvals=True)
    add("candidates", "both_fallbacks", graph("Revision", agent(title="Revisión 雪", settings={
        "model": "mødel", "fallbacks": [{"backend": "claude"}, {"backend": "codex", "model": "other"}]}),
        owner={"fallbacks": [{"backend": "claude"}, {"backend": "codex", "model": "other"}]}))
    child, current = (f"{i:032x}" for i in (1, 2))
    demand = agent("specialist", title="Spécialiste")
    del demand["type"]
    definitions = (graph("child", agent()), graph("current", agent(), ref("nested", child, "child"), on_demand_nodes=[demand]))
    add("references", "shared", graph("root", ref("first", current, "current"),
        ref("second", current, "current"), ref("separate", child, "child")), children=definitions)
    for dropped in (1, 2):
        indexes = {3: "Cannot inherit unrestricted"}
        if dropped == 2:
            indexes[6] = "Cannot inherit write access"
        add("aggregation", f"drop_{dropped}", graph("aggregate",
            agent("wide", freedom="unrestricted", network=True),
            agent("write", freedom="write_in_repo", network=False), agent("read")), eligibility=indexes)
    for outer, inner in product((None, False, True), (None, False, True, "absent")):
        add("network", f"{outer}_{inner}", graph("network",
            agent(**({} if inner == "absent" else {"network": inner}))), network=outer)
    add("approval", "read", graph("approval", agent(settings=approval), owner=approval))
    add("approval", "write", graph("approval", agent(freedom="write_in_repo",
        settings={**approval, "caller_write_approvals": True})))
    add("approval", "refusal", graph("approval", agent(), owner=approval),
        approval_error="Approval version is unsupported", refuses=True)
    for backend in ("codex", "claude"):
        add("overrides", backend, graph("override", agent(), owner={"backend": "claude", "model": "old",
            "reasoning_effort": "medium", "max_turns": 8, "background_idle_seconds": 30}),
            overrides={"backend": backend, "instructions": "Override"})
    for refusal in (False, True):
        add("scope_order", str(refusal), graph("scope", ref("child", child, "child"),
            resources=["outer"], owner=approval), children=(graph("inner", agent(), resources=["inner"]),),
            approval_error="Approval refusal before resource scope" if refusal else None, refuses=True, worktree={})
    add("worktree", "read_only", graph("read only", agent()), worktree={}, refuses=True)
    add("worktree", "write", graph("writable", agent(freedom="write_in_repo")), worktree={})


def main():
    sys.addaudithook(reject_processes)
    home = Path(os.environ["HOME"])
    rows = []

    def add(*args, **kwargs):
        rows.append(run(home, *args, **kwargs))

    fallback_cases(add)
    preview_cases(add)
    all_settings = dict(backend="codex", model="mødel 雪", max_turns=8, reasoning_effort="medium",
                        background_idle_seconds=30, caller_approvals=True, caller_write_approvals=True,
                        conversation_profile="native", group_report_output=False,
                        git_https_rewrite=False, observe_repos=["/répo"], allowed_commands=["git status"],
                        fallbacks=[{"backend": "claude"}], instructions="Ignored")
    keys = [all_settings, {}, {**all_settings, "caller_approvals": False, "caller_write_approvals": False,
                                "allowed_commands": [], "observe_repos": []}]
    data = (json.dumps(dict(cases=rows, keys=[[key, wf._candidate_key(key)] for key in keys]),
                       separators=(",", ":")) + "\n").encode()
    assert len(data) <= 1_500_000
    output = Path(sys.argv[3])
    (output / "preview.json").write_bytes(data)
    counts = Counter(row["group"] for row in rows)
    counts["candidate_keys"] = len(keys)
    proof = dict(commit=sys.argv[4], tree=sys.argv[5], interpreter=sys.version.split()[0],
                 sha256={"preview.json": hashlib.sha256(data).hexdigest()}, counts=dict(sorted(counts.items())))
    (output / "PROVENANCE-preview.json").write_text(json.dumps(proof, indent=2) + "\n")


if __name__ == "__main__":
    main()
