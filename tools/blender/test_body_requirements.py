"""Generated fixtures only. Run with python tools/blender/test_body_requirements.py."""

import io
import json
import tempfile
import unittest
from contextlib import redirect_stdout
from pathlib import Path

import backlot_body_kit as kit
from body_requirements import _measure, main, measure_body_requirements


class BodyRequirementsTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.raw, _ = kit.build_pure_bmesh_from_mannequin()
        _, faces, materials, _ = kit.generate_mannequin_with_morphs(
            variant="dual", include_probe=True
        )
        cls.rows = [
            (face[0], face[i], face[i + 1], mat)
            for face, mat in zip(faces, materials, strict=True)
            for i in range(1, len(face) - 1)
        ]

    def run_cli(self, source, *options, expected=1):
        output = io.StringIO()
        with redirect_stdout(output):
            code = main([str(source), *map(str, options)])
        report = json.loads(output.getvalue())
        self.assertEqual(code, expected, report["errors"])
        self.assertEqual(report["passed"], expected == 0)
        return report

    def test_cli_requires_authored_materials(self):
        with tempfile.TemporaryDirectory() as directory:
            body = Path(directory) / "mapped.bmesh"
            body.write_bytes(self.raw)
            evidence = body.with_suffix(".json")
            evidence.write_text(json.dumps(self.rows), encoding="utf-8")
            report = self.run_cli(body, "--face-materials", evidence, expected=0)
            self.assertTrue(report["parts"]["body"]["passed"])
            for invalid in (None, "{}", "[null]", json.dumps([[True, *self.rows[0][1:]], *self.rows[1:]])):
                options = []
                if invalid is not None:
                    evidence.write_text(invalid, encoding="utf-8")
                    options = ["--face-materials", evidence]
                part = self.run_cli(body, *options)["parts"]["body"]
                self.assertIsNone(part["septum_rest_mm"])
                self.assertIsNone(part["septum_dilated_mm"])

    def test_cli_separate_and_incomplete_parts(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            evidence = root / "faces.json"
            evidence.write_text(json.dumps(self.rows), encoding="utf-8")
            (root / "body.bmesh").write_bytes(self.raw)
            (root / "hands.bmesh").write_bytes(b"truncated")
            parts = self.run_cli(root, "--face-materials", evidence)["parts"]
            self.assertTrue(parts["body"]["passed"])
            self.assertIsNone(parts["hands"])
            self.assertIsNone(parts["feet"])
            for role in ("hands", "feet"):
                (root / f"{role}.bmesh").write_bytes(self.raw)
            report = self.run_cli(root, "--face-materials", evidence)
            self.assertEqual(len(report["errors"]), 1)
            self.assertIn("assembled body", report["errors"][0])
            for role in ("hands", "feet"):
                self.assertEqual(report["parts"][role]["open_edges"], 0)
                self.assertNotIn("septum_rest_mm", report["parts"][role])

    def test_complete_body(self):
        report = measure_body_requirements(self.raw, self.rows)
        self.assertTrue(report["passed"], report["errors"])
        self.assertGreaterEqual(report["septum_rest_mm"], kit.SEPTUM_MIN_REST_MM)
        self.assertGreaterEqual(report["septum_dilated_mm"], kit.SEPTUM_MIN_DILATED_MM)
        self.assertEqual(sum(report["material_faces"].values()), len(self.rows))
        self.assertTrue(all(report["corrective_counts"].values()))

    def test_missing_or_misaligned_face_data(self):
        for rows in (None, self.rows[:-1], reversed(self.rows)):
            report = measure_body_requirements(self.raw, rows)
            self.assertFalse(report["passed"])
            self.assertIsNone(report["septum_rest_mm"])
            self.assertIsNone(report["septum_dilated_mm"])

    def test_same_indices_with_swapped_material_regions(self):
        swapped = {kit.MAT_ORAL_MUCOSA: kit.MAT_VAGINAL_CANAL,
                   kit.MAT_VAGINAL_CANAL: kit.MAT_ORAL_MUCOSA}
        rows = [(a, b, c, swapped.get(m, m)) for a, b, c, m in self.rows]
        report = measure_body_requirements(self.raw, rows)
        self.assertFalse(report["passed"])
        self.assertIsNone(report["septum_rest_mm"])
        self.assertIsNone(report["septum_dilated_mm"])

    def test_topology(self):
        for key in ("open_edges", "nonman_edges"):
            mesh = kit.decode_bmesh_bytes(self.raw)
            indices = mesh["indices"]
            if key == "open_edges":
                del indices[:3]
                rows = self.rows[1:]
            else:
                indices.extend(indices[:3])
                rows = self.rows + self.rows[:1]
            report = _measure(mesh, rows)
            self.assertFalse(report["passed"])
            self.assertEqual(report[key], 3)

    def test_weight_coverage(self):
        mesh = kit.decode_bmesh_bytes(self.raw)
        mesh["vertices"][0]["bone_weights"] = (0,) * 4
        report = _measure(mesh, self.rows)
        self.assertFalse(report["passed"])
        self.assertEqual(report["unweighted_vertices"], 1)

    def test_missing_region(self):
        rows = [(a, b, c, kit.MAT_SKIN if m == kit.MAT_ANAL_CANAL else m)
                for a, b, c, m in self.rows]
        report = measure_body_requirements(self.raw, rows)
        self.assertFalse(report["passed"])
        self.assertIsNone(report["septum_rest_mm"])

    def test_empty_corrective(self):
        mesh = kit.decode_bmesh_bytes(self.raw)
        name = kit.SEPTUM_DILATION_MORPHS[0]
        dict(mesh["morphs"])[name].clear()
        report = _measure(mesh, self.rows)
        self.assertFalse(report["passed"])
        self.assertEqual(report["corrective_counts"][name], 0)
        self.assertIsNotNone(report["septum_rest_mm"])
        self.assertIsNone(report["septum_dilated_mm"])

    def test_cancelled_dilation_after_round_trip(self):
        mesh = kit.decode_bmesh_bytes(self.raw)
        for name, rows in mesh["morphs"]:
            if name in kit.SEPTUM_DILATION_MORPHS:
                i, delta, normal = rows[0]
                rows[:] = [(i, delta, normal), (i, tuple(-x for x in delta), normal)]
        raw = kit.export_bmesh_bytes(mesh["bones"], mesh["vertices"], mesh["indices"], mesh["morphs"])
        report = measure_body_requirements(raw, self.rows)
        self.assertFalse(report["passed"])
        for name in kit.SEPTUM_DILATION_MORPHS:
            self.assertEqual(report["corrective_counts"][name], 0)
        self.assertIsNotNone(report["septum_rest_mm"])
        self.assertIsNone(report["septum_dilated_mm"])

    def test_dilation_must_move_its_own_surface(self):
        mesh = kit.decode_bmesh_bytes(self.raw)
        skin = next(i for i in mesh["indices"] if mesh["vertices"][i]["material_id"] == kit.MAT_SKIN)
        for name in kit.SEPTUM_DILATION_MORPHS:
            with self.subTest(name=name):
                rows = dict(mesh["morphs"])[name]
                saved = rows[:]
                rows[:] = [(skin, (0.001, 0, 0), (0, 0, 0))] * 2
                report = _measure(mesh, self.rows)
                rows[:] = saved
                self.assertFalse(report["passed"])
                self.assertEqual(report["corrective_counts"][name], 1)
                self.assertTrue(any(name in error for error in report["errors"]))
                self.assertIsNotNone(report["septum_rest_mm"])
                self.assertIsNone(report["septum_dilated_mm"])

    def test_insufficient_clearance(self):
        mesh = kit.decode_bmesh_bytes(self.raw)
        vertices = mesh["vertices"]
        vag, anal = kit.septum_canal_vertex_ids(
            [row[:3] for row in self.rows], [row[3] for row in self.rows]
        )
        vertices[vag[0]]["pos"] = vertices[anal[0]]["pos"]
        report = _measure(mesh, self.rows)
        self.assertFalse(report["passed"])
        self.assertEqual(report["septum_rest_mm"], 0)


if __name__ == "__main__":
    unittest.main()
