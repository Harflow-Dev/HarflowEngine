"""Capture list documents from an isolated, populated WorkflowStore catalog."""
import asyncio
import base64
from collections import Counter
import hashlib
from itertools import combinations
import json
from pathlib import Path
import sys
import tempfile

sys.path[:0] = sys.argv[1:3]
from harflow_mcp import catalog, workflow_reads as reads, workflow_responses as responses, workflows
from harflow_mcp.workflow_run_documents import encode

NOW = 1700000000.25


def identifier(index):
    return f"run-{index:04d}"


def packed(value):
    return json.dumps(value, ensure_ascii=True, separators=(",", ":")).encode()


def shape(first, last, **changes):
    return first, last, changes


def populate(store, shapes):
    definition = {"name": "Fixture", "workflow_id": "fixture", "nodes": [], "connections": []}
    base = store.create_run(definition, "", Path("/"), run_id=identifier(0), owner_contracts={})
    base.pop("steering", None)
    base.pop("interaction_epoch", None)
    index = catalog.Catalog(store.runs, ".json", layout=store.state_layout)
    recipes = []
    with workflows.state_session(store.state_layout), index.connect() as db:
        index._remove(db, identifier(0))
        (store.runs / (identifier(0) + ".json")).unlink()
        for first, last, changes in shapes:
            template = None
            for number in range(first, last):
                rid = identifier(number)
                stamp = changes.get("created_at", NOW)
                run = dict(base, status="running") | changes
                run.update(workflow_run_id=rid, created_at=stamp, updated_at=stamp)
                path = store.runs / (rid + ".json")
                path.write_bytes(packed(encode(run)))
                active = run["status"] not in workflows.TERMINAL
                index._put_projection(db, store._catalog_run_header(run), stamp, active, rid)
                payload, = db.execute("SELECT payload FROM entries WHERE id=?", (rid,)).fetchone()
                header = json.loads(payload)
                if "workflow_run_id" in header:
                    assert header["workflow_run_id"] == rid
                    header["workflow_run_id"] = ""
                meta = responses.run_meta(run)
                if header.get("needs_direct_lookup"):
                    meta = dict(workflow_id=None, repo_path="", name_folded="", is_root=False)
                recipe = dict(first=first, last=last, stamp=stamp, active=active,
                              header=header, meta=meta, stored_bytes=len(payload.encode()))
                assert template is None or template == recipe
                template = recipe
            recipes.append(template)
    return recipes


async def page(store, args, fields, cursor):
    if "filters" in args:
        reads.validate_run_filters(args["filters"])
    selected = None if fields is None else responses.validate_run_fields(
        fields, responses.RUN_LIST_FIELDS, "run header")
    result = await reads._perform("list_run_page", store.root / "tasks", None,
                                  dict(args, **({"cursor": cursor} if cursor is not None else {})))
    return result if selected is None else reads._project_page(result, selected)


def snapshot(document, healthy=None):
    state = document.get("catalog_state")
    if healthy is not None:
        assert state["status"] == "blocked"
        assert document["history_incomplete"] and not document["counts_complete"]
        assert not document["bootstrap_pending"]
        document.pop("catalog_state")
        if healthy:
            assert document["items"] == []
            document["items"] = healthy
    elif state is not None:
        ready = dict(status="ready", source="workflow_catalog", pending_records=0, blocked_records=0)
        # Accepted difference 4: only a page over a blocked record reports another state.
        assert state == ready or state["status"] == "blocked" and document["history_incomplete"]
        document["catalog_state"] = ready
    document["next_cursor"] = bool(document["next_cursor"])
    return hashlib.sha256(json.dumps(document, ensure_ascii=True).encode()).hexdigest()


def record(store, group, *, fields=None, previous=None, mismatch=False, **args):
    case = dict(group=group, args=args, fields=fields, mismatch=mismatch, pages=[])
    cursor = previous
    for _ in range(100):
        try:
            result = asyncio.run(page(store, args, fields, cursor))
        except ValueError as err:
            reason = str(err)
            case["refusal"] = reason
            if " (did you mean " in reason:
                case["difference"] = 7
            return case
        cursor = result["next_cursor"]
        healthy = None
        if group in ("named_placeholder", "related_placeholder"):
            case["difference"] = 4
            case["python_flags"] = {key: result[key] for key in (
                "bootstrap_pending", "counts_complete", "history_incomplete", "catalog_state")}
            healthy = []
            if "run_ids" in args and not result["items"]:
                ids = [rid for rid in args["run_ids"] if rid != identifier(1)]
                healthy = store.list_run_page(run_ids=ids)["items"]
        items = [item["workflow_run_id"] for item in (healthy or result["items"])]
        related = [item["workflow_run_id"] for item in result["related_headers"]]
        case["pages"].append(dict(digest=snapshot(result, healthy), items=items, related=related,
                                  scan=result.get("scan_incomplete")))
        if cursor is None:
            return case
    raise AssertionError("listing did not terminate")


def windows(store):
    cases = [
        record(store, "no_match_window", filters={"title_contains": "late"}),
        record(store, "full_window_end", limit=1, filters={"title_contains": "edge"}),
        record(store, "item_overflow", filters={"title_contains": "short"}),
        record(store, "byte_overflow", filters={"title_contains": "wide"}),
        record(store, "byte_bound"),
    ]
    assert cases[0]["pages"][0]["scan"] and not cases[0]["pages"][0]["items"]
    assert cases[1]["pages"][0]["items"] == [identifier(3)]
    assert cases[1]["pages"][0]["scan"] is False
    assert list(map(lambda page: len(page["items"]), cases[2]["pages"])) == [100, 1], cases[2]
    assert 0 < len(cases[3]["pages"][0]["items"]) < 100
    assert sum(len(page["items"]) for page in cases[3]["pages"]) == 101
    assert len(cases[4]["pages"][0]["items"]) < 100
    return cases


def filters(store):
    options = dict(workflow_id="fixture", repo="/exact", status=["running", "needs_input", "running"],
                   since="2023-11-14T23:13:20.25+01:00", before="2023-11-14 22:13:21Z",
                   title_contains="STRASSE", scope="nested")
    cases = [record(store, "filter_single", limit=2, filters={k: v}) for k, v in options.items()]
    cases.extend(record(store, "filter_pair", limit=2, filters=dict(pair))
                 for pair in combinations(options.items(), 2))
    cases.extend([
        record(store, "filter_single", filters={"scope": "root"}),
        record(store, "filter_single", filters={"scope": "all", "title_contains": None}),
        record(store, "filter_single", filters={"status": "completed"}),
        record(store, "active_only", limit=1, active_only=True),
        record(store, "active_only", filters={"status": ["completed", "running"]}, active_only=True),
    ])
    return cases


def refusals(store):
    bad = [[1], {"scope": "other"}, {"scope": []}, {"status": []}, {"status": 1},
           {"status": [False]}, {"status": ["running", "runnin"]},
           {"workflow_i": 1, "zz": 2}, {"repo": "", "unknown": 1},
           {"before": "x", "repo": ""}, {"repo": "", "before": "x"}]
    for key in ("since", "before"):
        bad.extend({key: value} for value in (1, "", "é" * 101, "2023-11-14", "bad"))
    for key, limit in (("repo", 4096), ("workflow_id", 200), ("title_contains", 200)):
        bad.extend({key: value} for value in (1, " \t", "é" * (limit // 2 + 1)))
    cases = [record(store, "filter_refusal", filters=value) for value in bad]
    cases.extend(record(store, "limit_refusal", limit=limit) for limit in (-1, 0, 101))
    cases.extend(record(store, "cursor_refusal", cursor=value)
                 for value in ("", "!!!", "e30=", "x" * 2049))
    args = {"limit": 1, "filters": {"status": ["running"]}}
    cursor = asyncio.run(page(store, args, None, None))["next_cursor"]
    assert cursor
    cases.append(record(store, "cursor_scope", previous=cursor, mismatch=True,
                        limit=1, filters={"status": ["needs_input"]}))
    cases.append(record(store, "cursor_scope", previous=cursor, mismatch=True,
                        active_only=True, **args))
    for field, value in (("version", 2), ("id", 1), ("id", "a" * 101),
                         ("stamp", True), ("stamp", "1700000000"), ("scope", [])):
        decoded = json.loads(base64.urlsafe_b64decode(cursor))
        decoded[field] = value
        malformed = base64.urlsafe_b64encode(packed(decoded)).decode()
        case = record(store, "cursor_shape", previous=malformed, **args)
        if field != "scope":
            decoded["scope"][0] = "p18a-listing"
        case["args"]["cursor"] = base64.urlsafe_b64encode(packed(decoded)).decode()
        cases.append(case)
    assert all(case.get("refusal") for case in cases)
    decoded = json.loads(base64.urlsafe_b64decode(cursor))
    bom = b"\xef\xbb\xbf"
    marked = base64.urlsafe_b64encode(bom + packed(decoded)).decode()
    case = record(store, "cursor_bom", previous=marked, **args)
    assert case["pages"]
    decoded["scope"][0] = "p18a-listing"
    case["args"]["cursor"] = base64.urlsafe_b64encode(bom + packed(decoded)).decode()
    case["difference"] = 10
    cases.append(case)
    return cases


def small(store):
    ids = [identifier(i) for i in (4, 90, 1, 4, 2)]
    return filters(store) + refusals(store) + [
        record(store, "ties", limit=1),
        record(store, "named", run_ids=ids),
        record(store, "named", run_ids=[identifier(90)]),
        record(store, "named", run_ids=ids, fields=["name"]),
        record(store, "related", related_run_id=identifier(4)),
        record(store, "related", related_run_id=identifier(90)),
        record(store, "fields", limit=1, fields=["name"]),
        record(store, "fields", filters={"scope": "root"}, fields=["name"]),
    ]


def link(parent, root, owner):
    return dict(parent_link={"workflow_run_id": identifier(parent),
                             "root_workflow_run_id": identifier(root)},
                orchestrator_session_owner_run_id=identifier(owner))


def placeholders(store):
    return [
        record(store, "placeholder", limit=2),
        record(store, "named_placeholder", run_ids=[identifier(1)]),
        record(store, "named_placeholder", run_ids=[identifier(i) for i in (90, 2, 1)]),
        record(store, "related_placeholder", related_run_id=identifier(1)),
        record(store, "related_placeholder", related_run_id=identifier(3)),
        record(store, "related_placeholder", run_ids=[identifier(3), identifier(90)]),
    ]


def main():
    output, commit, tree = sys.argv[3:6]
    groups = [
        ([shape(0, 3, name="late"), shape(3, 4, name="edge"),
          shape(4, 1800), shape(1800, 1901, name="short" + "s" * 500,
                               prompt="s" * 1000, repo_path="/" + "s" * 500),
          shape(1901, 1902),
          shape(1902, 2003, name="wide", prompt="x" * 1000, repo_path="/" + "y" * 540)], windows),
        ([shape(1, 2, name="Straße", repo_path="/exact"),
          shape(2, 3, status="completed", name="Other"),
          shape(3, 4, name="Straße", repo_path="/exact", **link(1, 2, 4)),
          shape(4, 5, name="Straße", **link(3, 2, 1)),
          shape(5, 6, created_at=NOW - 1, status="needs_input"),
          shape(6, 7, created_at=NOW + 1, **link(4, 2, 1))], small),
        ([shape(i, i + 1, **link(i + 1, 90, 91)) for i in range(1, 36)],
         lambda store: [record(store, "related_cap", related_run_id=identifier(1))]),
        ([shape(i, i + 1, prompt="x" * 1000, repo_path="/" + "y" * 580,
                **link(i + 1, 90, 91)) for i in range(1, 36)],
         lambda store: [record(store, "related_budget", related_run_id=identifier(1))]),
        ([shape(1, 2, definition={"name": "Fixture", "workflow_id": "z" * 2200}), shape(2, 3),
          shape(3, 4, **link(1, 90, 2))], placeholders),
    ]
    fixture = []
    with tempfile.TemporaryDirectory(dir=Path.home()) as directory:
        for index, (shapes, cases) in enumerate(groups):
            store = workflows.WorkflowStore(Path(directory) / str(index))
            recipes = populate(store, shapes)
            scenario = dict(recipes=recipes, cases=cases(store))
            if index == 3:
                ids, budget = [identifier(1)], 4500
                headers = store.related_run_headers(ids, byte_budget=budget)
                assert 0 < len(headers) < 32
                scenario["budget"] = dict(ids=ids, bytes=budget,
                                          digest=hashlib.sha256(json.dumps(headers).encode()).hexdigest())
            if index == 4:
                assert recipes[0]["header"]["needs_direct_lookup"]
            fixture.append(scenario)
    data = packed(fixture) + b"\n"
    assert len(data) < 1_500_000
    out = Path(output)
    out.mkdir(parents=True, exist_ok=True)
    (out / "listing.json").write_bytes(data)
    proof = dict(commit=commit, tree=tree, interpreter=sys.version.split()[0],
                 sha256={"listing.json": hashlib.sha256(data).hexdigest()},
                 counts=dict(sorted(Counter([case["group"] for group in fixture for case in group["cases"]]
                                            + ["related_budget_port"]).items())))
    (out / "PROVENANCE-listing.json").write_text(json.dumps(proof, indent=2) + "\n")


if __name__ == "__main__":
    main()
