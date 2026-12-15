"""Bounded offline comparison of Sledgehammer harvest v1 call graphs.

Shared paths are structural leads only. They establish neither semantics nor ABI.
No executable, process, signature, symbol assignment or native invocation is used.
"""
import argparse
import json
from pathlib import Path
import re
import stat
from collections import defaultdict

PROFILES = {"rdr2": {
    "txd_exists": 0xBA0163B277C2D2D0, "txd_loaded": 0xBE72591D1509FFE4,
    "txd_request": 0xDB1BD07FB464584D, "txd_release": 0x8232F37DF762ACB2,
    "tags": 0xA9C28516A6DC9D56, "count": 0x90403E8107B60E81,
    "set_tag": 0xBC6DF00D7A4A6819, "request_component": 0xF6D9E1F3560CBF8E,
}}
MAX_BYTES = 48 << 20


def check(condition, reason):
    if not condition:
        raise ValueError(reason)


def anchors(profile=None, pairs=()):
    result = PROFILES.get(profile, {}).copy()
    check(profile is None or profile in PROFILES, "unknown profile")
    for item in pairs:
        name, _, raw = item.partition("=")
        check(re.fullmatch(r"(?:0[xX])?[0-9a-fA-F]{1,16}", raw), "expected name=hex")
        check(name not in result, "conflicting operation name")
        result[name] = int(raw, 16)
    return result


def resolve(doc, operations):
    check(1 <= len(operations) <= 16, "provide 1-16 operations")
    for name, value in operations.items():
        check(re.fullmatch("[a-z][a-z0-9_]{0,31}", name) and type(value) is int
              and 0 < value < 1 << 64, "invalid operation")
    found = {v: set() for v in operations.values()}
    check(len(found) == len(operations), "conflicting operation hashes")
    registries = doc["catalog"]["registries"]
    check(len(registries) <= 4096 and sum(len(r["entries"]) for r in registries) <= 200000,
          "registry limit")
    for registry in registries:
        for entry in registry["entries"]:
            key = entry["name"]
            if key["kind"] != "hash" or type(key["value"]) is not int or key["value"] not in found:
                continue
            target = entry["target"]
            check(re.fullmatch("0x[0-9a-fA-F]{1,8}", target) and int(target, 16), "invalid node")
            found[key["value"]].add(int(target, 16))
    roots = {}
    for op, value in sorted(operations.items()):
        check(found[value], "missing operation: " + op)
        check(len(found[value]) == 1, "ambiguous operation: " + op)
        roots[op] = next(iter(found[value]))
    check(len(set(roots.values())) == len(roots), "operations share a handler")
    return roots


def analyze(doc, operations, depth=3):
    check(doc["format"] == 1 and type(depth) is int and 1 <= depth <= 3, "format or depth")
    roots = resolve(doc, operations)
    edges = doc["graph"]["calls"]
    check(isinstance(edges, list) and len(edges) <= 1000000, "call limit")
    for edge in edges:
        check(isinstance(edge, list) and len(edge) == 2 and
              all(type(v) is int and 0 <= v < 1 << 32 for v in edge), "invalid call")
    # Scan by layer to keep only reachable adjacency. A second handler on a
    # path cannot count as independent support from the first handler.
    blocked = set(roots.values())
    paths = {op: {root: (root,)} for op, root in roots.items()}
    frontier = {op: [root] for op, root in roots.items()}
    for _ in range(depth):
        active = set().union(*frontier.values())
        if not active:
            break
        outgoing = defaultdict(set)
        for src, dst in edges:
            if src in active and dst not in blocked:
                outgoing[src].add(dst)
        for op, layer in frontier.items():
            following = []
            for src in layer:
                for dst in sorted(outgoing[src]):
                    if dst not in paths[op]:
                        check(len(paths[op]) < 10000, "reachable node limit")
                        paths[op][dst] = paths[op][src] + (dst,)
                        following.append(dst)
            frontier[op] = following
    evidence = defaultdict(dict)
    for op, tree in paths.items():
        for dst, path in tree.items():
            if len(path) > 1:
                evidence[dst][op] = path
    shared = {v: p for v, p in evidence.items() if len(p) >= 2}
    parents = defaultdict(set)
    for src, dst in edges:
        if dst in shared:
            parents[dst].add(src)

    def rank(v):
        return (-len(shared[v]), sum(map(len, shared[v].values())), len(parents[v]), v)

    nodes = []
    for v in sorted(shared, key=rank)[:512]:
        proofs = shared[v]
        nodes.append(dict(node=f"0x{v:X}", operations=len(proofs), parents=len(parents[v]),
                          path_parents=len({p[-2] for p in proofs.values()}),
                          paths={op: [f"0x{x:X}" for x in p] for op, p in proofs.items()}))
    return dict(status="offline-only", interpretation="Shared calls only. Behavior unverified.",
                depth=depth, reachable={op: len(tree)-1 for op, tree in paths.items()},
                shared_count=len(shared), truncated=len(nodes) != len(shared), nodes=nodes)


def request_routes(calls, reads, writes, roots, lookup, sibling, manifest):
    """Compare two named request paths with a separate manifest-linked caller.

    Only follow direct edges. Missing or ambiguous relationships never identify
    a registration operation. Bound expansion independently of harvest size.
    """
    def unique(values):
        check(len(values) == 1, "missing or ambiguous request link")
        return next(iter(values))

    parents = {a for a, b in calls if b == lookup} & {a for a, b in calls if b == sibling}
    check(1 <= len(parents) <= 64, "unexpected dual caller count")
    manifest_calls = {b for a, b in calls if a == manifest}
    branch, common = unique({(a, b) for a, b in calls if a in parents and b in manifest_calls})
    blocked = set(roots.values())
    paths = {op: {start: (start,)} for op, start in roots.items()}
    for depth in range(1, 5):
        frontier = {v for tree in paths.values() for v, p in tree.items()
                    if len(p) == depth and v not in parents}
        if not frontier:
            break
        edges = defaultdict(set)
        for a, b in calls:
            if a in frontier and b not in blocked:
                edges[a].add(b)
                check(len(edges[a]) <= 1024, "request fanout limit")
        for tree in paths.values():
            for v in sorted(frontier & tree.keys()):
                if len(tree[v]) != depth:
                    continue
                for child in sorted(edges[v]):
                    tree.setdefault(child, tree[v] + (child,))
                    check(len(tree) <= 10000, "request traversal limit")
    joint = unique(parents.intersection(*(tree.keys() for tree in paths.values())))
    check(joint != branch, "indistinguishable request and manifest branches")
    shared = {b for a, b in reads if a == joint} & {b for a, b in reads if a == branch}
    linked = {(a, b) for a, b in writes if b in shared}
    source = unique({a for a, _ in linked})
    check(len(linked) >= 2, "insufficient shared writer evidence")
    return dict(dual_callers=len(parents), manifest_branch=hex(branch),
                common_child=hex(common), request_branch=hex(joint),
                request_paths={k: [hex(x) for x in tree[joint]] for k, tree in paths.items()},
                shared_written_references=len(linked), reference_writer=hex(source))


def registry_reachability(doc, nodes):
    """Check all recorded direct callers, including unnamed registry targets.

    Return counts only. Indirect edges and paths missing from the recording
    remain unknown, even where the recorded graph has no route.
    """
    targets = defaultdict(set)
    for registry in doc["catalog"]["registries"]:
        for entry in registry["entries"]:
            kind = entry["name"]["kind"]
            check(kind in ("hash", "text") and
                  re.fullmatch(r"0x[0-9a-fA-F]{1,8}", entry["target"]), "invalid registry target")
            targets[kind].add(int(entry["target"], 16))
    parents = defaultdict(list)
    for src, dst in doc["graph"]["calls"]:
        parents[dst].append(src)
    results = {}
    for label, root in nodes.items():
        seen = {root}
        queue = [root]
        while queue:
            for caller in parents.get(queue.pop(), ()):
                if caller not in seen:
                    seen.add(caller)
                    queue.append(caller)
        results[label] = {k: len(seen & values) for k, values in targets.items()}
    return dict(targets={k: len(v) for k, v in targets.items()}, reaches=results)


def correlate_rdr2(doc, report):
    """Optional profile-specific cross-check. No inferred function assignments."""
    def sole(items):
        check(len(items) == 1, "missing or ambiguous structural link")
        return next(iter(items))

    strings = doc["catalog"]["strings"]
    check(len(strings) <= 100000, "string table limit")

    def xref(token, substring=False):
        hits = [s for s in strings if (token in s["text"] if substring else token == s["text"])]
        value = sole(sole(hits)["uses"])["function"]
        check(re.fullmatch("0x[0-9a-fA-F]{1,8}", value), "invalid reference")
        return int(value, 16)

    calls = doc["graph"]["calls"]
    reads, writes = (doc["graph"][k] for k in ("globals", "global_writes"))
    for edges in (reads, writes):
        check(len(edges) <= 500000 and all(len(e) == 2 and
              all(type(i) is int and 0 <= i < 1 << 32 for i in e) for e in edges), "global edges")

    def targets(edges, src):
        return {b for a, b in edges if a == src}

    def sources(edges, dst):
        return {a for a, b in edges if b == dst}

    stores = []
    for token in ("TxdStore", "DwdStore"):
        parent = sole(sources(calls, xref(token)))
        stores.append(sole(targets(reads, parent)))
    tx, dw = stores
    check(tx != dw, "identical store references")
    manifest = sole(targets(calls, xref("localPack:/_manifest.ymf"))
                    & sources(reads, tx) & sources(reads, dw))
    cache = xref("cacheLoaderData_DLC", substring=True)
    lookup = sole({int(n["node"], 16) for n in report["nodes"]
                   if {"txd_exists", "txd_loaded"} <= n["paths"].keys()} & sources(reads, tx))
    readers = sources(reads, dw)
    check(len(readers) <= 512, "store reader limit")
    children = targets(calls, lookup)
    globals_seen = targets(reads, lookup) - set(stores)
    candidates = {a for a, b in calls if a in readers and b in children and a != lookup}
    sibling = sole({a for a, b in reads if a in candidates and b in globals_seen})
    child = sole(targets(calls, sibling) & children)
    shared = sole(targets(reads, sibling) & globals_seen)
    writer = sole(sources(writes, shared) & targets(calls, cache))
    roots = resolve(doc, {"component": PROFILES["rdr2"]["request_component"],
                          "bundle": 0x91FE941F9FCFB702})
    routes = request_routes(calls, reads, writes, roots, lookup, sibling, manifest)
    reach = registry_reachability(doc, {
        "manifest_child": manifest, "writer": writer,
        **{k: int(routes[k], 16) for k in ("request_branch", "manifest_branch", "reference_writer")},
    })
    return dict(status="offline-only", store_references=len(stores), sibling_pool=len(readers),
                registry_reachability=reach,
                request_comparison=routes,
                manifest_child=hex(manifest), convergence=hex(lookup), sibling=hex(sibling),
                shared_child=hex(child), shared_reference=hex(shared), writer=hex(writer),
                writer_parent=hex(cache))


def trace(path, operations, depth=3, correlate=False):
    info = path.lstat()
    check(stat.S_ISREG(info.st_mode) and 0 < info.st_size <= MAX_BYTES, "harvest size or type")
    with path.open("rb") as stream:
        data = stream.read(info.st_size+1)
    check(len(data) == info.st_size, "harvest changed")
    try:
        doc = json.loads(data)
    except (ValueError, RecursionError):
        raise ValueError("invalid JSON") from None
    try:
        result = analyze(doc, operations, depth)
        if correlate:
            result["correlation"] = correlate_rdr2(doc, result)
        return result
    except (KeyError, TypeError, AttributeError, IndexError):
        raise ValueError("invalid harvest structure") from None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("harvest", type=Path)
    parser.add_argument("--profile", choices=PROFILES)
    parser.add_argument("--anchor", action="append", default=[], metavar="name=hex")
    parser.add_argument("--depth", type=int, default=3)
    parser.add_argument("--correlate", action="store_true", help="check rdr2 store topology")
    args = parser.parse_args()
    if args.correlate and args.profile != "rdr2":
        parser.error("correlation requires rdr2 profile")
    try:
        report = trace(args.harvest, anchors(args.profile, args.anchor), args.depth, args.correlate)
    except OSError:
        parser.error("cannot read harvest")
    except ValueError as exc:
        parser.error(str(exc))
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
