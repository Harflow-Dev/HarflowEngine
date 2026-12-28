"""Collect Python verdicts and line evidence for compact document mutations."""
import ast
from collections import Counter
from copy import deepcopy
import hashlib
import json
from pathlib import Path
import sys

HERE = Path(__file__).resolve().parent
sys.path[:0] = [str(HERE), *sys.argv[1:3]]
from harflow_mcp import workflow_run_documents as oracle
from harflow_mcp import workflow_definition_documents as definition
from harflow_mcp import workflow_interactions as interactions
from shapes import DIGEST, KINDS, Shapes, display, paths

RUN_ID = "sample"
MAX_BYTES = 4 * 1024 * 1024


def dump(value):
    return json.dumps(value, ensure_ascii=True, separators=(",", ":")).encode()


def mutate(value, path, op, replacement):
    if not path:
        return replacement
    parent = value.copy()
    key = path[0]
    if len(path) > 1:
        parent[key] = mutate(parent[key], path[1:], op, replacement)
    elif op == "delete":
        del parent[key]
    else:
        parent[key] = replacement
    return parent


class Corpus:
    def __init__(self, base):
        envelope = oracle.encode(base)
        envelope["run"] = base
        self.bases = {"rich": envelope}
        self.cases = []
        self.reasons = []
        self.reason_ids = {}
        self.seen = set()
        self.counts = Counter()
        self.lines = set()
        self.files = {
            oracle.__file__: "workflow_run_documents.py",
            interactions.__file__: "workflow_interactions.py",
        }

    def trace(self, frame, event, arg):
        name = self.files.get(frame.f_code.co_filename)
        if event == "call":
            return self.trace if name else None
        if event == "line":
            self.lines.add((name, frame.f_lineno))
        return self.trace

    def verdict(self, document, source, raw, trace):
        if trace:
            sys.settrace(self.trace)
        try:
            if raw and raw[0] == "bom":
                document = json.loads(b"\xef\xbb\xbf" + dump(document))
            elif raw and raw[0] == "pad":
                data = dump(document)
                document = json.loads(data.ljust(raw[1], b" "))
            elif raw:
                document = json.loads(raw_bytes(raw))
            oracle.decode(document, source)
            return None
        except oracle.WorkflowRunDocumentError as err:
            return err.reason
        except (ValueError, UnicodeError) as err:
            return str(err)
        except (AttributeError, KeyError, OverflowError) as err:
            return f"{type(err).__name__}: {err}"
        finally:
            sys.settrace(None)

    def add(self, group, edits=(), *, base="rich", source=RUN_ID, override=None, raw=None):
        document = self.bases[base]
        for path, op, value in edits:
            document = mutate(document, path, op, deepcopy(value))
        key = dump([group, base, source, edits, raw, override])
        trace = not group.startswith("kinds_") and group not in {"limits", "order_tables"} or self.counts[group] < 250
        reason = self.verdict(document, source, raw, trace)
        if key in self.seen:
            return reason
        if override is None and reason and (
                reason.startswith("argument of type ") and reason.endswith(" is not iterable")
                or reason.startswith("AttributeError:")):
            path, _, value = next(edit for edit in edits if edit[0][-1] == "definition")
            assert not isinstance(value, dict)
            override = [6, "exception", f"Malformed {display(path[1:])}"]
        if override is None and reason in {"unhashable type: 'list'", "unhashable type: 'dict'"}:
            override = [6, "exception"]
        self.seen.add(key)
        self.counts[group] += 1
        if reason not in self.reason_ids:
            self.reason_ids[reason] = len(self.reasons)
            self.reasons.append(reason)
        packed = [pack_edit(path, op, value) for path, op, value in edits]
        self.cases.append([group, base, source, packed, self.reason_ids[reason], override, raw])
        return reason

    def set(self, group, path, value, **kwargs):
        return self.add(group, [(path, "set", value)], **kwargs)

    def delete(self, group, path, **kwargs):
        return self.add(group, [(path, "delete", None)], **kwargs)

    def coverage(self):
        uncovered = {}
        for filename, module in ((oracle.__file__, None), (interactions.__file__, "validate_caller")):
            tree = ast.parse(Path(filename).read_text())
            if module:
                tree = next(node for node in tree.body if getattr(node, "name", None) == module)
            name = self.files[filename]
            for node in sorted(ast.walk(tree), key=lambda x: getattr(x, "lineno", 0)):
                if isinstance(node, ast.Raise) and (name, node.lineno) not in self.lines:
                    uncovered[f"{name}:{node.lineno}"] = uncovered_reason(name, node.lineno)
        return uncovered


def uncovered_reason(name, line):
    if name == "workflow_run_documents.py":
        if line in {86, 276}:
            return "Unreachable through decode: the finite JSON walk runs first."
        if line == 225:
            return "The preceding grammar admits only explicit offsets; invalid dates raise in fromisoformat."
        if line == 540:
            return "Only rethrows WorkflowRunDocumentError from inside qualify_payload; its called validators do not raise this type for the stage inputs."
        if line in {351, 359, 362, 385, 387, 389, 503, 513, 532}:
            return "Deferred validator or authority check. Rust refuses at the deferred section."
    return "Coverage gap: no generated document reached this line."


def pack_edit(path, op, value):
    if value == float("inf"):
        return path, "overflow", None
    if value == "\ud800":
        return path, "surrogate", None
    return path, op, compact(value)


def compact(value):
    if isinstance(value, str) and len(value) > 256:
        prefix = value.rstrip(value[-1])
        count = len(value) - len(prefix)
        if not prefix:
            return {"$repeat": [value[-1], count]}
    if isinstance(value, list):
        return [compact(item) for item in value]
    if isinstance(value, dict):
        return {key: compact(item) for key, item in value.items()}
    return value


def raw_bytes(raw):
    mode, value = raw
    if mode == "hex":
        return bytes.fromhex(value)
    if mode == "digits":
        return b"1" * value
    if mode == "spaces":
        return b" " * value
    raise ValueError(mode)


def descriptor_cases(corpus, shapes):
    wrong = {}
    for ordinal, (path, descriptor) in enumerate(shapes.fields.items()):
        value = shapes.root
        for key in path:
            value = value[key]
        full = ("run", *path)
        for sample in KINDS:
            if type(sample) is type(value):
                continue
            override = None
            if (value is None and isinstance(sample, dict)
                    and path[-1] in {"enforcement", "outcome", "git_baseline"}):
                override = [2, display(path)]
            reason = corpus.set(f"kinds_{ordinal % 3 + 1}", full, sample, override=override)
            if reason is not None:
                wrong.setdefault(full, (full, "set", sample))
        name = getattr(descriptor, "__qualname__", "")
        tests = {"_id": ("", "-start", "é", "a" * 100, "a" * 101),
                 "_counter": (-1, 0), "_positive": (-1, 0),
                 "_steering_digest": ("sha256:" + "A" * 64, DIGEST[:-1]),
                 "_artifact_timestamp": ("2024-02-29T00:00:00+23:59",
                                          "2023-02-29T00:00:00Z",
                                          "2024-01-01T00:00:00", "2024-01-01 00:00:00Z",
                                          "0001-01-01T00:00:00Z", "9999-12-31T23:59:59Z")}
        if name.startswith("_nullable."):
            name = descriptor.__closure__[0].cell_contents.__qualname__
        for sample in tests.get(name, ()):
            corpus.set("limits", full, sample)
    for table in shapes.tables:
        for left, right in zip(table, table[1:]):
            pair = [wrong.get(("run", *path)) for path in (left, right)]
            if all(pair) and left != right:
                corpus.add("order_tables", pair)


def save(corpus, shapes, output, commit, tree):
    output.mkdir(parents=True, exist_ok=True)
    path_ids = {}
    for case in corpus.cases:
        case[3] = [(path_ids.setdefault(path, len(path_ids)), op, value)
                   for path, op, value in case[3]]
    matrix = {group: [] for group in ("kinds_1", "kinds_2", "kinds_3", "limits")}
    cases = []
    for case in corpus.cases:
        group, base, source, edits, reason, override, raw = case
        if (group in matrix and base == "rich" and source == RUN_ID
                and len(edits) == 1 and edits[0][1] == "set" and override is None and raw is None):
            path, _, value = edits[0]
            matrix[group].append([path, value, reason])
        else:
            cases.append(case)
    by_path = {display(path[1:]): i for path, i in path_ids.items() if path[:1] == ("run",)}
    reasons = []
    for reason in corpus.reasons:
        if isinstance(reason, str) and reason.startswith("Malformed run.") and reason[10:] in by_path:
            reasons.append(by_path[reason[10:]])
        else:
            reasons.append(reason)
    nodes = []
    node_ids = {}

    def node_id(path):
        if not path:
            return None
        if path not in node_ids:
            parent = node_id(path[:-1])
            node_ids[path] = len(nodes)
            nodes.append([parent, path[-1]])
        return node_ids[path]

    rich = corpus.bases["rich"]
    base_additions = {
        name: {key: value for key, value in base["run"].items() if key not in rich["run"]}
        for name, base in corpus.bases.items() if name != "rich"
    }
    for name, additions in base_additions.items():
        assert dict(rich["run"], **additions) == corpus.bases[name]["run"]
    fixture = {"paths": [node_id(path) for path in path_ids], "nodes": nodes,
               "rich": rich, "base_additions": base_additions, "reasons": reasons,
               "matrix": matrix, "cases": cases}
    data = dump(fixture) + b"\n"
    (output / "decode.json").write_bytes(data)
    uncovered = corpus.coverage()
    gaps = [location for location, why in uncovered.items() if why.startswith("Coverage gap")]
    if gaps:
        raise AssertionError(f"Unclassified raise lines: {gaps}")
    coverage = {
        "counts": dict(sorted(corpus.counts.items())),
        "uncovered_raises": uncovered,
        "descriptor_deferrals": sorted({display(path) for path in shapes.omitted
                                        if path[-1] in shapes.deferred}),
        "recursive_witnesses": sorted({str(path[-1]) for path in shapes.omitted
                                       if path[-1] not in shapes.deferred}),
        "validator_deferrals": ["task_shape: result snapshot authority (P18b)",
                                "caller_record (managed caller)", "interaction_handover (P18b)",
                                "inherited_context (P19)", "steering and poststart authority (P22)"],
    }
    proof = {"commit": commit, "tree": tree, "interpreter": sys.version.split()[0],
             "sha256": {"decode.json": hashlib.sha256(data).hexdigest()}, **coverage}
    (output / "PROVENANCE.json").write_text(json.dumps(proof, indent=2) + "\n")


def main():
    from named import named_cases
    shapes = Shapes(oracle, definition)
    corpus = Corpus(shapes.discover())
    print(f"Discovered {len(shapes.fields)} field locations", file=sys.stderr, flush=True)
    assert corpus.add("valid") is None
    named_cases(corpus)
    # Mutations copy their ancestors. A cached check applies exclusively to
    # the unchanged, strongly referenced rich-base containers already qualified
    # by Python. Named cases run with the original validators and line tracing.
    containers = {id(value) for _, value in paths(shapes.root) if isinstance(value, (list, dict))}
    check_json = oracle._json
    check_shape = oracle._shape
    shape_paths = set()

    def check_unchanged_json(value):
        if id(value) not in containers:
            check_json(value)

    def check_unchanged_shape(value, fields, path):
        key = (id(value), path, tuple(fields))
        if key not in shape_paths:
            check_shape(value, fields, path)
            if id(value) in containers:
                shape_paths.add(key)

    oracle._json = check_unchanged_json
    oracle._shape = check_unchanged_shape
    descriptor_cases(corpus, shapes)
    oracle._json = check_json
    oracle._shape = check_shape
    save(corpus, shapes, Path(sys.argv[3]), *sys.argv[4:])


if __name__ == "__main__":
    main()
