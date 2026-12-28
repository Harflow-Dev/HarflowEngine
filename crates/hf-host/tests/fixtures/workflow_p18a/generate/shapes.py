"""Populate and observe the pinned Python descriptors."""
import inspect

DIGEST = "sha256:" + "a" * 64
KINDS = (None, False, 2, 2.5, "sample", [], {})
DEFERRED = {"inherited_context", "poststart_grant_generation",
            "normal_progress_receipt", "poststart_settlement"}


def paths(value, prefix=()):
    yield prefix, value
    if isinstance(value, dict):
        items = value.items()
    elif isinstance(value, list):
        items = enumerate(value)
    else:
        return
    for key, child in items:
        yield from paths(child, (*prefix, key))


class Shapes:
    def __init__(self, oracle, definition):
        self.deferred = DEFERRED
        self.oracle = oracle
        self.definition = definition
        self.stack = []
        self.filling = True
        self.tables = []
        self.complete_tables = set()
        self.recursive_tables = set()
        self.fields = {}
        self.root = {}
        self.filled = {}
        self.recursive = set()
        self.run_shape = oracle._shape
        self.definition_shape = definition._shape
        oracle._shape = self.shape
        definition._shape = self.authored_shape

    def sample(self, check, key):
        if isinstance(check, tuple):
            check = check[0]
        if isinstance(check, type):
            return {str: "sample", int: 2, float: 2.5, bool: True,
                    list: [], dict: {}, type(None): None}[check]
        name = check.__qualname__
        closed = inspect.getclosurevars(check).nonlocals
        if name.startswith("_array."):
            sample = self.sample(closed["check"], key)
            return [] if sample is ... else [sample]
        if name.startswith("_map."):
            sample = self.sample(closed["check"], key)
            return {} if sample is ... else {"sample": sample}
        if name.startswith("_nullable."):
            sample = self.sample(closed["check"], key)
            return None if sample is ... else sample
        if name in {"_positive", "_counter", "_artifact_timestamp"}:
            return 2
        if name == "_id":
            return "sample"
        if name == "_steering_digest":
            return DIGEST
        if name == "_worker_steering_receipts":
            return {"sample": DIGEST}
        if check in self.stack:
            obj = {}
            self.recursive.add(id(obj))
            self.filled[id(obj)] = (obj, set())
            return obj
        obj = {}
        self.stack.append(check)
        try:
            check(obj, "draft")
        finally:
            self.stack.pop()
        return obj

    def fill(self, value, fields, definition):
        for key, check in fields.items():
            if key in value or key in DEFERRED:
                continue
            if key in {"enforcement", "outcome", "git_baseline"}:
                value[key] = None
                continue
            overrides = {
                "conversation_profile": "native", "reset_at": "2024-01-01T00:00:00Z",
                "fallbacks": None, "observe_repos": [], "extra_writable_paths": [],
                "target_digest": DIGEST, "command_digest": DIGEST,
                "root_workflow_run_id": "sample",
            }
            if key == "state" and "reservation_id" in fields:
                value[key] = "queued"
            elif "queued_at" in fields and "target" in fields and key in {"status", "delivery", "responder"}:
                value[key] = {"status": "delivering", "delivery": "now", "responder": "caller"}[key]
            elif "role" in fields and "task_id" in fields and key == "kind":
                value[key] = "task"
            elif "answered_at" in fields and key in {"action", "answered_by", "answer_truncated"}:
                value[key] = {"action": "resume", "answered_by": "caller", "answer_truncated": True}[key]
            elif "command_digest" in fields and key == "state":
                value[key] = "applied"
            elif key == "fallbacks" and not definition:
                sample = self.sample(check, key)
                if sample is not ...:
                    value[key] = sample
            elif key in overrides:
                if key != "fallbacks":
                    value[key] = overrides[key]
            else:
                sample = self.sample(check, key)
                if sample is not ...:
                    value[key] = sample

    def authored_shape(self, value, fields, path):
        if self.filling:
            self.fill(value, fields, True)
            if path == "agent":
                value.setdefault("fallbacks", [{}] if id(value) in self.agents else [])
        else:
            self.record(value, fields)
        self.definition_shape(value, fields, path)

    def shape(self, value, fields, path):
        if self.filling:
            _, tables = self.filled.setdefault(id(value), (value, set()))
            signature = tuple(fields)
            if signature not in tables and id(value) not in self.recursive:
                tables.add(signature)
                self.fill(value, fields, False)
            if "orchestrator" in value and "nodes" in value:
                raise AssertionError("authored descriptors should use definition_shape")
        else:
            self.record(value, fields)
        self.run_shape(value, fields, path)

    def record(self, value, fields):
        path = self.locations[id(value)]
        table = []
        signature = tuple((key, getattr(check, "__qualname__", str(check)))
                          for key, check in fields.items())
        if id(value) in self.recursive:
            self.recursive_tables.add(signature)
        else:
            self.complete_tables.add(signature)
        for key, descriptor in fields.items():
            field = (*path, key)
            if key not in value:
                if key not in DEFERRED and id(value) not in self.recursive:
                    raise AssertionError(field)
                self.omitted.add(field)
                continue
            table.append(field)
            self.fields[field] = descriptor
            self.elements(field, value[key], descriptor)
        self.tables.append(table)

    def elements(self, path, value, descriptor):
        name = getattr(descriptor, "__qualname__", "")
        if not name.startswith(("_array.", "_map.")):
            return
        element = inspect.getclosurevars(descriptor).nonlocals["check"]
        for key, _ in (enumerate(value) if isinstance(value, list) else value.items()):
            self.fields[(*path, key)] = element

    def discover(self):
        self.agents = set()
        original_shape = self.definition._shape

        def seed_definition(value, fields, path):
            if self.filling and "orchestrator" in fields:
                value.setdefault("orchestrator", {})
                value.setdefault("connections", [{}])
                for key in ("nodes", "on_demand_nodes"):
                    value.setdefault(key, [{"agent": {}}])
                self.agents.add(id(value["orchestrator"]))
                self.agents.update(id(node["agent"]) for node in value["nodes"] + value["on_demand_nodes"])
            original_shape(value, fields, path)

        self.definition._shape = seed_definition
        self.root = {"workflow_run_id": "sample", "additive": {"unicode": "é"}}
        self.oracle._shape(self.root, {**self.oracle.CORE, **self.oracle.OPTIONAL}, "run")
        self.filling = False
        self.locations = {id(value): path for path, value in paths(self.root)
                          if isinstance(value, dict)}
        self.omitted = set()
        self.oracle._shape(self.root, {**self.oracle.CORE, **self.oracle.OPTIONAL}, "run")
        missing = self.recursive_tables - self.complete_tables
        if missing:
            raise AssertionError(f"Recursive descriptors lack populated witnesses: {missing}")
        self.oracle._shape = self.run_shape
        self.definition._shape = self.definition_shape
        return self.root


def display(path):
    return "run" + "".join(f"[{key}]" if isinstance(key, int) else f".{key}" for key in path)
