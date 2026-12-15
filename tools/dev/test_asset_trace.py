import json
import os
from pathlib import Path
import unittest

import asset_trace as trace


def fixture():
    entries = [dict(name=dict(kind="hash", value=i), target=hex(i)) for i in (1, 2, 3)]
    return dict(format=1, exe_sha256="redacted", catalog=dict(registries=[dict(entries=entries)]),
                graph=dict(calls=[[1, 5], [1, 4], [4, 6], [5, 6], [6, 1], [2, 6],
                                  [2, 6], [6, 7], [7, 8], [1, 2], [9, 6]]))


class GraphTests(unittest.TestCase):
    def test_shortest(self):
        ops = trace.anchors(None, ["one=0x1", "two=2", "alone=03"])
        result = trace.analyze(fixture(), ops)
        self.assertEqual(result["reachable"]["alone"], 0)
        self.assertEqual(result["shared_count"], 2)
        first = result["nodes"][0]
        self.assertEqual(first["paths"]["one"], ["0x1", "0x4", "0x6"])
        self.assertEqual(first["parents"], 4)
        self.assertEqual(first["path_parents"], 2)
        self.assertNotIn("redacted", json.dumps(result))
        self.assertEqual(trace.analyze(fixture(), ops, 1)["nodes"], [])

    def test_request_paths_and_manifest_consumer_are_distinct(self):
        roots = {"bundle": 1, "component": 2}
        calls = [[1, 5], [5, 6], [2, 9], [9, 10], [10, 11], [11, 6],
                 [6, 20], [6, 21], [7, 20], [7, 21], [7, 8], [22, 8], [9, 2]]
        reads = [[6, 31], [6, 32], [7, 31], [7, 32]]
        writes = [[33, 31], [33, 32]]
        def find(edges, writers=writes):
            return trace.request_routes(edges, reads, writers, roots, 20, 21, 22)
        result = find(calls)
        self.assertEqual(result, find(calls[::-1]))
        self.assertEqual(result["manifest_branch"], "0x7")
        self.assertEqual(result["request_paths"]["component"],
                         ["0x2", "0x9", "0xa", "0xb", "0x6"])
        self.assertEqual(result["reference_writer"], "0x21")
        for edges in [calls[:-2], calls + [[6, 8]], calls + [[5, 7], [11, 7]],
                      calls[1:] + [[1, 2]]]:
            with self.assertRaises(ValueError):
                find(edges)
        for writers in [writes[:1], writes + [[34, 31]]]:
            with self.assertRaises(ValueError):
                find(calls, writers)

    def test_registry_reachability_handles_cycles_aliases_and_disconnected_nodes(self):
        doc = fixture()
        entries = doc["catalog"]["registries"][0]["entries"]
        entries.append(dict(name=dict(kind="hash", value=10), target="0x1"))
        entries.append(dict(name=dict(kind="text", value="test"), target="0x9"))
        summary = trace.registry_reachability(doc, {"branch": 8, "isolated": 12})
        self.assertEqual(summary["targets"], {"hash": 3, "text": 1})
        self.assertEqual(summary["reaches"]["branch"], {"hash": 2, "text": 1})
        self.assertEqual(summary["reaches"]["isolated"], {"hash": 0, "text": 0})

    def test_reject(self):
        with self.assertRaises(ValueError):
            trace.anchors("rdr2", ["tags=1"])
        for ops in ({"missing": 4}, {"x": 1, "y": 1}, {"bad name": 1}):
            with self.assertRaises(ValueError):
                trace.analyze(fixture(), ops)
        doc = fixture()
        doc["catalog"]["registries"][0]["entries"].append(
            dict(name=dict(kind="hash", value=1), target="0x4"))
        with self.assertRaisesRegex(ValueError, "ambiguous"):
            trace.analyze(doc, {"one": 1})

    @unittest.skipUnless(os.getenv("BACKLOT_ASSET_HARVEST"), "private harvest unavailable")
    def test_private(self):
        result = trace.trace(Path(os.environ["BACKLOT_ASSET_HARVEST"]),
                             trace.anchors("rdr2"), correlate=True)
        paths = {int(n["node"], 16): set(n["paths"]) for n in result["nodes"]}
        self.assertIn({"tags", "count"}, paths.values())
        corr = result["correlation"]
        self.assertEqual(corr["store_references"], 2)
        reach = corr["registry_reachability"]["reaches"]
        self.assertGreaterEqual(reach["request_branch"]["hash"], 2)
        routes = corr["request_comparison"]
        self.assertNotEqual(routes["manifest_branch"], routes["request_branch"])
        self.assertTrue(all(p[-1] == routes["request_branch"]
                            for p in routes["request_paths"].values()))
        self.assertEqual(paths[int(corr["convergence"], 16)], {"txd_exists", "txd_loaded"})
        roles = ("convergence", "sibling", "manifest_child", "writer", "writer_parent")
        self.assertEqual(len({int(corr[r], 16) for r in roles}), len(roles))


if __name__ == "__main__":
    unittest.main()
