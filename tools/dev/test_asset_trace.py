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
        nodes = {n["node"]: n for n in result["nodes"]}
        self.assertEqual(set(nodes["0xB44C40"]["paths"]), {"tags", "count"})
        self.assertEqual(set(nodes["0xB41BDC"]["paths"]), {"txd_exists", "txd_loaded"})
        corr = result["correlation"]
        self.assertEqual(corr["store_references"], 2)
        self.assertEqual(corr["convergence"], "0xb41bdc")
        self.assertEqual(corr["sibling"], "0xb41204")
        self.assertEqual(corr["manifest_child"], "0xf4cd14")
        self.assertEqual(corr["writer_parent"], "0xe3675c")


if __name__ == "__main__":
    unittest.main()

