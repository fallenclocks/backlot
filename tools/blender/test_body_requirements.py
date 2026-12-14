"""Generated fixtures only. Run with python tools/blender/test_body_requirements.py."""

import unittest

import backlot_body_kit as kit
from body_requirements import _measure, measure_body_requirements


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
