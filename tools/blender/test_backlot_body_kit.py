#!/usr/bin/env python3
"""Unit tests for `tools/blender/backlot_body_kit.py` (pure-Python + binary .bsdf + TOML pack)."""

from __future__ import annotations

import json
import math
import struct
import sys
import tempfile
import tomllib
import unittest
from pathlib import Path

THIS_DIR = Path(__file__).resolve().parent
if str(THIS_DIR) not in sys.path:
    sys.path.insert(0, str(THIS_DIR))

import backlot_body_kit as kit  # noqa: E402


class TestTier1HelperBoneSpec(unittest.TestCase):
    def test_contains_all_required_canonical_and_tier1_helper_bones(self) -> None:
        all_specs = kit.get_tier1_bone_specs(include_probe_chain=True)
        names = [s[0] for s in all_specs]
        self.assertEqual(len(names), len(set(names)), "bone names must be unique")
        self.assertEqual(len(kit.RAGE9_BIPED_V1_SPEC), 22)
        self.assertEqual(len(kit.TIER1_HELPER_BONE_SPEC), 24)
        self.assertEqual(len(all_specs), 46)

        required_helpers = {
            # Facial/oral
            "FACIAL_jaw",
            "FACIAL_lipUpper",
            "FACIAL_lipLower",
            "FACIAL_lipCornerL",
            "FACIAL_lipCornerR",
            "FACIAL_cheekL",
            "FACIAL_cheekR",
            "FACIAL_throatBulge",
            # Torso soft-tissue
            "AUX_chest_L",
            "AUX_chest_R",
            "AUX_belly_upper",
            "AUX_belly_lower",
            # Pelvis / glute / corridor ring & internal depth canal
            "AUX_glute_L",
            "AUX_glute_R",
            "AUX_pelvis_anterior",
            "AUX_pelvis_orifice_upper",
            "AUX_pelvis_orifice_lower",
            "AUX_pelvis_orifice_L",
            "AUX_pelvis_orifice_R",
            "AUX_pelvis_canal_01",
            "AUX_pelvis_canal_02",
            # 3-segment flexible probe chain
            "AUX_genital_01",
            "AUX_genital_02",
            "AUX_genital_03",
        }
        self.assertTrue(required_helpers.issubset(set(names)))

        # Verify topological parent ordering (every parent appears before its child).
        seen = set()
        for bname, parent, head, tail, _conn in all_specs:
            if parent is not None:
                self.assertIn(parent, seen, f"parent {parent} must precede {bname}")
            self.assertNotEqual(head, tail, f"bone {bname} must have non-zero length")
            seen.add(bname)

    def test_aux_bone_role_classification_matches_rust(self) -> None:
        self.assertIsNone(kit.classify_aux_bone_role("SKEL_Pelvis"))
        self.assertIsNone(kit.classify_aux_bone_role("SKEL_Spine3"))
        self.assertIsNone(kit.classify_aux_bone_role("FACIAL_jaw"))
        self.assertIsNone(kit.classify_aux_bone_role("FACIAL_cheekL"))

        self.assertEqual(kit.classify_aux_bone_role("AUX_chest_L"), "@role:aux.chest_l")
        self.assertEqual(kit.classify_aux_bone_role("AUX_chest_R"), "@role:aux.chest_r")
        self.assertEqual(kit.classify_aux_bone_role("AUX_belly_upper"), "@role:aux.belly")
        self.assertEqual(kit.classify_aux_bone_role("AUX_belly_lower"), "@role:aux.belly")
        self.assertEqual(kit.classify_aux_bone_role("AUX_glute_L"), "@role:aux.glute_l")
        self.assertEqual(kit.classify_aux_bone_role("AUX_glute_R"), "@role:aux.glute_r")
        self.assertEqual(kit.classify_aux_bone_role("AUX_genital_01"), "@role:aux.genital_chain")
        self.assertEqual(kit.classify_aux_bone_role("AUX_genital_02"), "@role:aux.genital_chain")
        self.assertEqual(kit.classify_aux_bone_role("AUX_genital_03"), "@role:aux.genital_chain")

        # Verify resolve_bone_id matches canonical IDs and produces valid non-zero custom IDs.
        self.assertEqual(kit.resolve_bone_id("SKEL_Head"), 31086)
        self.assertEqual(kit.resolve_bone_id("SKEL_Pelvis"), 11816)
        custom_id = kit.resolve_bone_id("AUX_pelvis_canal_01")
        self.assertNotEqual(custom_id, 0)
        self.assertNotIn(custom_id, set(kit.RAGE9_BIPED_V1_BONE_IDS.values()))


class TestGeodesicWeightsAndMannequin(unittest.TestCase):
    def test_wendland_c2_kernel_boundaries_and_monotonicity(self) -> None:
        self.assertAlmostEqual(kit.wendland_c2(0.0), 1.0, places=7)
        self.assertAlmostEqual(kit.wendland_c2(1.0), 0.0, places=7)
        self.assertAlmostEqual(kit.wendland_c2(1.5), 0.0, places=7)
        prev = 1.0
        for step in range(1, 20):
            val = kit.wendland_c2(step / 20.0)
            self.assertLessEqual(val, prev)
            self.assertGreaterEqual(val, 0.0)
            prev = val

    def test_dual_mannequin_weights_strictly_4bone_normalized_and_cover_all_24_helpers(self) -> None:
        verts, faces = kit.generate_mannequin_mesh_data(variant="dual")
        self.assertGreater(len(verts), 1500)
        self.assertGreater(len(faces), 1500)

        # Ensure every polygon has valid unique vertex indices (3 or 4 vertices).
        n_verts = len(verts)
        for f in faces:
            self.assertIn(len(f), (3, 4))
            self.assertEqual(len(set(f)), len(f), f"degenerate face {f}")
            for idx in f:
                self.assertGreaterEqual(idx, 0)
                self.assertLess(idx, n_verts)

        capsules = kit.build_default_bone_capsules(include_probe_chain=True)
        weights = kit.compute_vertex_weights(verts, capsules, max_influences=4)
        audit = kit.audit_vertex_weights(weights, max_influences=4)

        self.assertTrue(audit["passed"], f"weight audit failed: {audit}")
        self.assertEqual(audit["vertex_count"], len(verts))
        self.assertEqual(audit["unweighted_vertices"], 0)
        self.assertLessEqual(audit["max_influences_used"], 4)
        self.assertLessEqual(audit["max_norm_error"], 1e-5)

        # Every single one of the 24 Tier 1 helper bones must deform vertices on the dual mannequin!
        all_helper_names = sorted(hb.name for hb in kit.TIER1_HELPER_BONE_SPEC)
        missing = [b for b in all_helper_names if b not in audit["populated_aux_bones"]]
        self.assertEqual(missing, [], f"unpopulated Tier 1 helper bones: {missing}")

        # SKEL_ROOT must never be skinned onto mannequin flesh.
        self.assertNotIn("SKEL_ROOT", audit["bone_vertex_counts"])

    def test_receiver_and_initiator_variants_behave_cleanly(self) -> None:
        recv_v, _ = kit.generate_mannequin_mesh_data(variant="receiver")
        init_v, _ = kit.generate_mannequin_mesh_data(variant="initiator")
        # Initiator includes the probe extending forward beyond y = -0.22 m; receiver does not.
        self.assertLess(min(v[1] for v in init_v), -0.22)
        self.assertGreater(min(v[1] for v in recv_v), -0.20)

    def test_watertight_manifold_and_seamless_neck_head_limb_continuity(self) -> None:
        from collections import defaultdict, deque

        for variant, expected_components in (("receiver", 1), ("initiator", 2), ("dual", 2)):
            verts, faces, mats = kit.generate_mannequin_mesh_with_materials(variant=variant)
            self.assertEqual(len(faces), len(mats))
            self.assertGreater(len(verts), 3500)

            # Verify zero loose/unreferenced vertices and consistent closed 2-manifold winding.
            referenced = set()
            edge_counts = defaultdict(int)
            dir_edges = defaultdict(int)
            adj = defaultdict(set)
            signed_vol = 0.0
            for f in faces:
                n = len(f)
                v0 = verts[f[0]]
                for i in range(1, n - 1):
                    v1, v2 = verts[f[i]], verts[f[i + 1]]
                    signed_vol += (
                        v0[0] * (v1[1] * v2[2] - v1[2] * v2[1])
                        + v0[1] * (v1[2] * v2[0] - v1[0] * v2[2])
                        + v0[2] * (v1[0] * v2[1] - v1[1] * v2[0])
                    ) / 6.0
                for i in range(n):
                    a, b = f[i], f[(i + 1) % n]
                    referenced.add(a)
                    edge_counts[(min(a, b), max(a, b))] += 1
                    dir_edges[(a, b)] += 1
                    adj[a].add(b)
                    adj[b].add(a)

            self.assertEqual(len(referenced), len(verts), f"{variant} has loose unreferenced vertices")
            self.assertEqual(
                sum(1 for c in edge_counts.values() if c == 1),
                0,
                f"{variant} has open boundary edges",
            )
            self.assertEqual(
                sum(1 for c in edge_counts.values() if c > 2),
                0,
                f"{variant} has non-manifold edges",
            )
            self.assertEqual(
                sum(1 for (a, b), c in dir_edges.items() if c != 1 or dir_edges.get((b, a), 0) != 1),
                0,
                f"{variant} has inconsistently oriented adjacent faces",
            )
            self.assertTrue(
                0.050 <= signed_vol <= 0.095,
                f"{variant} unexpected signed volume {signed_vol:.4f} m^3",
            )

            # Connected components: receiver must be ONE unified seamless shell (head+neck+torso+limbs+cavities)
            visited = set()
            comp_of = {}
            comp_id = 0
            for v_idx in range(len(verts)):
                if v_idx not in visited:
                    q = deque([v_idx])
                    visited.add(v_idx)
                    while q:
                        u = q.popleft()
                        comp_of[u] = comp_id
                        for w in adj[u]:
                            if w not in visited:
                                visited.add(w)
                                q.append(w)
                    comp_id += 1
            self.assertEqual(comp_id, expected_components, f"{variant} component count mismatch")

            # Verify feet rest cleanly on Z=0 and head/neck vertices in z=1.55..1.65 share one component
            self.assertAlmostEqual(min(v[2] for v in verts), 0.0, places=4)
            self.assertGreaterEqual(max(v[2] for v in verts), 1.80)
            neck_head_verts = [i for i, v in enumerate(verts) if 1.55 <= v[2] <= 1.65]
            self.assertGreater(len(neck_head_verts), 300)
            self.assertEqual(len({comp_of[i] for i in neck_head_verts}), 1)

    def test_sculpted_mouth_oral_cavity_and_pelvic_corridor_openings_and_weights(self) -> None:
        verts, faces, mats = kit.generate_mannequin_mesh_with_materials(variant="receiver")
        capsules = kit.build_default_bone_capsules(include_probe_chain=False)
        weights = kit.compute_vertex_weights(verts, capsules, max_influences=4)
        w_maps = [dict(infls) for infls in weights]

        # 1. Distinct anatomical material IDs (`0..7`) exist for skin, all 3 orifices (rim + canal), and limbs
        mat_counts = {m: sum(1 for fm in mats if fm == m) for m in range(kit.BMESH_MATERIAL_COUNT)}
        for m_id in range(kit.BMESH_MATERIAL_COUNT):
            self.assertGreater(mat_counts[m_id], 0, f"missing faces for material_id={m_id}")

        oral_cav_faces = [
            f
            for f, m in zip(faces, mats)
            if m in (kit.MAT_ORAL_LIP, kit.MAT_ORAL_MUCOSA) and verts[f[0]][2] > 1.50
        ]
        vag_cav_faces = [
            f
            for f, m in zip(faces, mats)
            if m in (kit.MAT_VAGINAL_RIM, kit.MAT_VAGINAL_CANAL) and verts[f[0]][2] < 1.10
        ]
        anal_cav_faces = [
            f
            for f, m in zip(faces, mats)
            if m in (kit.MAT_ANAL_RIM, kit.MAT_ANAL_CANAL) and verts[f[0]][2] < 1.10
        ]
        self.assertGreaterEqual(len(oral_cav_faces), 180)
        self.assertGreaterEqual(len(vag_cav_faces), 120)
        self.assertGreaterEqual(len(anal_cav_faces), 120)

        # Oral cavity extends inward along +Y >= 10 cm from mouth entry y ~ -0.105
        oral_cav_verts = {idx for f in oral_cav_faces for idx in f}
        self.assertGreater(max(verts[i][1] for i in oral_cav_verts), -0.005)
        self.assertLess(min(verts[i][1] for i in oral_cav_verts), -0.095)

        # Anterior vaginal canal extends inward along +Y/+Z from entry y ~ -0.077
        vag_cav_verts = {idx for f in vag_cav_faces for idx in f}
        self.assertGreater(max(verts[i][1] for i in vag_cav_verts), 0.005)
        self.assertLess(min(verts[i][1] for i in vag_cav_verts), -0.055)

        # Posterior anal canal extends inward from gluteal cleft y ~ +0.087 toward y ~ -0.003
        anal_cav_verts = {idx for f in anal_cav_faces for idx in f}
        self.assertGreater(max(verts[i][1] for i in anal_cav_verts), 0.070)
        self.assertLess(min(verts[i][1] for i in anal_cav_verts), 0.005)

        # Initiator has oral cavity interior faces + probe, and zero vaginal/anal canal faces
        init_v, init_f, init_m = kit.generate_mannequin_mesh_with_materials(variant="initiator")
        self.assertGreaterEqual(
            sum(
                1
                for f, m in zip(init_f, init_m)
                if m in (kit.MAT_ORAL_LIP, kit.MAT_ORAL_MUCOSA) and init_v[f[0]][2] > 1.50
            ),
            180,
        )
        self.assertEqual(
            sum(
                1
                for f, m in zip(init_f, init_m)
                if m in (kit.MAT_VAGINAL_RIM, kit.MAT_VAGINAL_CANAL, kit.MAT_ANAL_RIM, kit.MAT_ANAL_CANAL)
                and init_v[f[0]][2] < 1.10
            ),
            0,
        )

        # 2. Sculpted nose tip protrudes cleanly above mouth and has ZERO `FACIAL_jaw` pull
        nose_verts = [
            i for i, v in enumerate(verts) if abs(v[0]) < 0.008 and 1.688 <= v[2] <= 1.700 and v[1] < -0.112
        ]
        self.assertGreaterEqual(len(nose_verts), 4, "sculpted nose tip must protrude beyond y = -0.112")
        for idx in nose_verts:
            self.assertEqual(w_maps[idx].get("FACIAL_jaw", 0.0), 0.0, "FACIAL_jaw must never pull the nose")
            self.assertEqual(w_maps[idx].get("FACIAL_lipUpper", 0.0), 0.0, "FACIAL_lipUpper must not pull the nose")

        # 3. Upper vs lower lip isolation (no opposing lip fight!)
        upper_lip_mid = [
            i for i, v in enumerate(verts) if abs(v[0]) < 0.010 and 1.660 <= v[2] <= 1.666 and v[1] < -0.105
        ]
        lower_lip_mid = [
            i for i, v in enumerate(verts) if abs(v[0]) < 0.010 and 1.647 <= v[2] <= 1.653 and v[1] < -0.103
        ]
        self.assertTrue(upper_lip_mid and lower_lip_mid)
        for idx in upper_lip_mid:
            self.assertGreater(w_maps[idx].get("FACIAL_lipUpper", 0.0), 0.50)
            self.assertEqual(w_maps[idx].get("FACIAL_lipLower", 0.0), 0.0)
        for idx in lower_lip_mid:
            self.assertGreater(w_maps[idx].get("FACIAL_lipLower", 0.0) + w_maps[idx].get("FACIAL_jaw", 0.0), 0.65)
            self.assertEqual(w_maps[idx].get("FACIAL_lipUpper", 0.0), 0.0)

        # 4. Internal pelvic canal & central orifice rim have ZERO thigh-bone bleed
        for idx in vag_cav_verts:
            if abs(verts[idx][0]) <= 0.025:
                self.assertEqual(w_maps[idx].get("SKEL_L_Thigh", 0.0), 0.0)
                self.assertEqual(w_maps[idx].get("SKEL_R_Thigh", 0.0), 0.0)
            self.assertGreater(
                w_maps[idx].get("AUX_pelvis_canal_01", 0.0)
                + w_maps[idx].get("AUX_pelvis_canal_02", 0.0)
                + w_maps[idx].get("AUX_pelvis_orifice_upper", 0.0)
                + w_maps[idx].get("AUX_pelvis_orifice_lower", 0.0)
                + w_maps[idx].get("AUX_pelvis_orifice_L", 0.0)
                + w_maps[idx].get("AUX_pelvis_orifice_R", 0.0),
                0.40,
            )


class TestBsdfBinaryCompatibility(unittest.TestCase):
    def test_roundtrip_16x16x16_exact_4136_bytes_and_header_layout(self) -> None:
        raw = kit.bake_bsdf_bytes(
            dims=(16, 16, 16),
            voxel_size_mm=1.0,
            origin_local=(-0.008, -0.008, -0.008),
            parent_bone_id=42,
            sdf_fn=lambda p: math.sqrt(p[0] ** 2 + p[1] ** 2 + p[2] ** 2) - 0.005,
        )
        # Exact match with local_sdf.rs::tests::round_trip_16x16x16_is_4136_bytes
        self.assertEqual(len(raw), 32 + 4096 + 8)
        self.assertEqual(len(raw), 4136)
        self.assertEqual(raw[0:4], b"BSDF")
        self.assertEqual(struct.unpack_from("<H", raw, 4)[0], 1)  # version
        self.assertEqual(struct.unpack_from("<H", raw, 6)[0], 0)  # flags
        self.assertEqual(tuple(raw[8:11]), (16, 16, 16))  # dims
        self.assertEqual(raw[11], 0)  # reserved
        self.assertEqual(struct.unpack_from("<H", raw, 12)[0], 42)  # parent_bone_id
        self.assertEqual(struct.unpack_from("<H", raw, 14)[0], 0)  # reserved2
        self.assertAlmostEqual(struct.unpack_from("<f", raw, 16)[0], 1.0, places=6)
        self.assertAlmostEqual(struct.unpack_from("<f", raw, 20)[0], -0.008, places=6)

        decoded = kit.decode_bsdf_bytes(raw)
        self.assertEqual(decoded["parent_bone_id"], 42)
        self.assertEqual(decoded["dims"], (16, 16, 16))
        # Center voxel at (8, 8, 8) -> pos = (0, 0, 0) -> dist = -0.005 m -> -5 voxels!
        center_idx = (8 * 16 + 8) * 16 + 8
        self.assertEqual(decoded["voxels"][center_idx], -5)

        # Flipping 1 bit in payload must fail FNV-1a-64 checksum verification.
        corrupted = bytearray(raw)
        corrupted[40] ^= 0x01
        with self.assertRaises(ValueError):
            kit.decode_bsdf_bytes(bytes(corrupted))

    def test_rejects_invalid_bsdf_bounds(self) -> None:
        with self.assertRaises(ValueError):
            kit.bake_bsdf_bytes((3, 16, 16), 1.0, (0.0, 0.0, 0.0), 0, lambda _p: 0.0)
        with self.assertRaises(ValueError):
            kit.bake_bsdf_bytes((16, 16, 33), 1.0, (0.0, 0.0, 0.0), 0, lambda _p: 0.0)
        with self.assertRaises(ValueError):
            kit.bake_bsdf_bytes((16, 16, 16), 0.1, (0.0, 0.0, 0.0), 0, lambda _p: 0.0)
        with self.assertRaises(ValueError):
            kit.bake_bsdf_bytes((16, 16, 16), 1.0, (float("nan"), 0.0, 0.0), 0, lambda _p: 0.0)


class TestBodyPackExport(unittest.TestCase):
    def test_export_body_pack_pure_produces_valid_toml_and_bsdf_files(self) -> None:
        with tempfile.TemporaryDirectory(prefix="backlot_t1_test_") as tmp:
            out_dir = Path(tmp)
            report = kit.export_body_pack_pure(
                out_dir=out_dir,
                body_id="backlot.test-tier1",
                name="Test Tier 1 Shared Body",
                variant="dual",
            )
            self.assertTrue(report["weight_audit"]["passed"])

            profile_path = out_dir / "body_profile.toml"
            oral_path = out_dir / "sdfs" / "head_oral.bsdf"
            pelvis_path = out_dir / "sdfs" / "pelvis_corridor.bsdf"
            report_path = out_dir / "body_kit_report.json"

            self.assertTrue(profile_path.is_file())
            self.assertTrue(oral_path.is_file())
            self.assertTrue(pelvis_path.is_file())
            self.assertTrue(report_path.is_file())

            # Validate `.bsdf` binaries decode cleanly with exact bone IDs.
            oral_dec = kit.decode_bsdf_bytes(oral_path.read_bytes())
            pelvis_dec = kit.decode_bsdf_bytes(pelvis_path.read_bytes())
            self.assertEqual(oral_dec["parent_bone_id"], 31086)  # SKEL_Head
            self.assertEqual(pelvis_dec["parent_bone_id"], 11816)  # SKEL_Pelvis
            # Must contain both interior (negative tissue wall) and open lumen (positive) voxels.
            self.assertLess(min(oral_dec["voxels"]), 0)
            self.assertGreater(max(oral_dec["voxels"]), 0)
            self.assertLess(min(pelvis_dec["voxels"]), 0)
            self.assertGreater(max(pelvis_dec["voxels"]), 0)

            # Parse generated `body_profile.toml` with stdlib `tomllib` and verify EVERY section.
            parsed = tomllib.loads(profile_path.read_text(encoding="utf-8"))
            self.assertEqual(parsed["schema_version"], 1)
            self.assertEqual(parsed["body"]["id"], "backlot.test-tier1")
            self.assertIn("skeleton_sig_hashes", parsed["match"])
            self.assertIn("base_body_upper_hashes", parsed["match"])
            self.assertIn("base_body_lower_hashes", parsed["match"])

            # Physiological directional metrics check
            m = parsed["metrics_mm"]
            self.assertGreater(m["shoulder_height_mm"], m["pelvis_height_mm"])
            self.assertTrue(400 <= m["pelvis_height_mm"] <= 1400)
            self.assertTrue(700 <= m["shoulder_height_mm"] <= 2100)
            self.assertTrue(25 <= m["chest_anterior_mm"] <= 450)
            self.assertTrue(25 <= m["pelvis_posterior_mm"] <= 450)

            # Every `[aux_bones]` key must use canonical `@role:aux.*` prefix (zero lint warnings).
            aux = parsed["aux_bones"]
            for k in aux.keys():
                self.assertTrue(k.startswith("@role:aux."), f"non-canonical aux_bones key: {k}")
            self.assertEqual(aux["@role:aux.chest_l"], "AUX_chest_L")
            self.assertEqual(aux["@role:aux.chest_r"], "AUX_chest_R")
            self.assertEqual(aux["@role:aux.glute_l"], "AUX_glute_L")
            self.assertEqual(aux["@role:aux.glute_r"], "AUX_glute_R")
            self.assertEqual(
                aux["@role:aux.genital_chain"],
                ["AUX_genital_01", "AUX_genital_02", "AUX_genital_03"],
            )

            # Sockets, springs, sdf_overrides, garment_refit, and body_swap sections all present.
            self.assertIn("oral_cavity", parsed["sockets"])
            self.assertIn("pelvic_corridor", parsed["sockets"])
            self.assertIn("pelvic_probe", parsed["sockets"])
            self.assertGreaterEqual(len(parsed["spring_bones"]), 5)
            self.assertEqual(parsed["sdf_overrides"]["oral_cavity"], "sdfs/head_oral.bsdf")
            self.assertEqual(parsed["sdf_overrides"]["pelvic_corridor"], "sdfs/pelvis_corridor.bsdf")
            self.assertEqual(parsed["garment_refit"]["default_mode"], "natural")
            self.assertEqual(parsed["body_swap"]["trigger"], "on_slot_exposed")
            self.assertFalse(parsed["body_swap"]["allow_unique_story_peds"])
            self.assertTrue(parsed["body_swap"]["preservation"]["preserve_head"])
            self.assertIn("upper_torso", parsed["body_swap"]["slots"])
            self.assertIn("lower_body", parsed["body_swap"]["slots"])

            # Report JSON parses cleanly.
            rep_json = json.loads(report_path.read_text(encoding="utf-8"))
            self.assertEqual(rep_json["bone_count"], 46)


class TestUniversalCustomAnatomyAuthoring(unittest.TestCase):
    def test_orifice_spreader_bones_and_aux_role_classification_match_rust(self) -> None:
        import backlot_export as be

        expected_roles = {
            "AUX_PELVIS_RING_TOP": "@role:aux.pelvis_ring_top",
            "AUX_PELVIS_RING_BOT": "@role:aux.pelvis_ring_bot",
            "AUX_PELVIS_RING_L": "@role:aux.pelvis_ring_l",
            "AUX_PELVIS_RING_R": "@role:aux.pelvis_ring_r",
            "AUX_LABIA_L": "@role:aux.labia_l",
            "AUX_LABIA_R": "@role:aux.labia_r",
            "AUX_SPHINCTER_RING": "@role:aux.sphincter_ring",
            "AUX_PERINEUM": "@role:aux.perineum",
        }
        self.assertEqual(len(kit.ORIFICE_HELPER_BONE_SPEC), 8)
        for bname, expected_role in expected_roles.items():
            self.assertEqual(kit.classify_aux_bone_role(bname), expected_role)
            self.assertEqual(be.classify_aux_bone_role_pure(bname), expected_role)
            self.assertEqual(kit.ORIFICE_HELPER_BONE_MAP[bname].role, expected_role)

        # Default get_tier1_bone_specs stays 46 bones; include_orifice_bones=True appends all 8 (54 total)
        self.assertEqual(len(kit.get_tier1_bone_specs(include_probe_chain=True)), 46)
        with_orifice = kit.get_tier1_bone_specs(include_probe_chain=True, include_orifice_bones=True)
        self.assertEqual(len(with_orifice), 54)
        names = [s[0] for s in with_orifice]
        self.assertEqual(len(names), len(set(names)))
        self.assertTrue(set(expected_roles.keys()).issubset(set(names)))

    def test_custom_landmarks_and_soft_tissue_profiles_toml_roundtrip(self) -> None:
        custom_landmarks = {
            "pelvis.custom_entry": kit.build_custom_landmark_spec(
                name="pelvis.custom_entry",
                parent_bone="SKEL_Pelvis",
                offset_local_m=(0.0, -0.072, -0.034),
                forward_local=(0.0, -0.92, -0.39),
                up_local=(0.0, -0.39, 0.92),
                default_opening_radii_m=(0.018, 0.028),
            ),
            "chest.custom_cleavage": kit.build_custom_landmark_spec(
                name="chest.custom_cleavage",
                parent_bone="SKEL_Spine3",
                offset_local_m=(0.0, -0.115, 0.010),
                default_opening_radii_m=(0.022, 0.045),
            ),
        }
        soft_tissue_profiles = kit.default_orifice_soft_tissue_profiles()
        soft_tissue_profiles["chest_custom"] = kit.build_soft_tissue_profile_spec(
            name="chest_custom",
            preset="chest_cleavage",
            entry_radii_m=(0.022, 0.045),
            yield_threshold=0.12,
            compliance=0.70,
            viscoelastic_creep_sec=0.20,
            viscoelastic_rebound_sec=0.30,
            tier2_bulge_gain=1.15,
            clusters=(
                kit.SoftTissueClusterBinding("@role:aux.chest_l", (1.0, 0.0, 0.0), 0.020, 8.0, (0.0, 0.0, 1.0)),
                kit.SoftTissueClusterBinding("@role:aux.chest_r", (-1.0, 0.0, 0.0), 0.020, -8.0, (0.0, 0.0, 1.0)),
            ),
        )

        with tempfile.TemporaryDirectory(prefix="backlot_v21_anatomy_") as tmp:
            out_dir = Path(tmp)
            report = kit.export_body_pack_pure(
                out_dir=out_dir,
                body_id="acme.custom-anatomy",
                name="Custom Anatomy Test",
                variant="dual",
                include_orifice_bones=True,
                custom_landmarks=custom_landmarks,
                soft_tissue_profiles=soft_tissue_profiles,
            )
            self.assertEqual(report["bone_count"], 54)
            parsed = tomllib.loads((out_dir / "body_profile.toml").read_text(encoding="utf-8"))

            # Verify [aux_bones] includes all 8 standardized orifice/spreader tokens
            aux = parsed["aux_bones"]
            self.assertEqual(aux["@role:aux.pelvis_ring_top"], "AUX_PELVIS_RING_TOP")
            self.assertEqual(aux["@role:aux.pelvis_ring_bot"], "AUX_PELVIS_RING_BOT")
            self.assertEqual(aux["@role:aux.pelvis_ring_l"], "AUX_PELVIS_RING_L")
            self.assertEqual(aux["@role:aux.pelvis_ring_r"], "AUX_PELVIS_RING_R")
            self.assertEqual(aux["@role:aux.labia_l"], "AUX_LABIA_L")
            self.assertEqual(aux["@role:aux.labia_r"], "AUX_LABIA_R")
            self.assertEqual(aux["@role:aux.sphincter_ring"], "AUX_SPHINCTER_RING")
            self.assertEqual(aux["@role:aux.perineum"], "AUX_PERINEUM")

            # Verify [custom_landmarks."namespace.id"] parses as flat map keys (not nested tables!)
            clm = parsed["custom_landmarks"]
            self.assertIn("pelvis.custom_entry", clm)
            self.assertIn("chest.custom_cleavage", clm)
            pel_lm = clm["pelvis.custom_entry"]
            self.assertEqual(pel_lm["parent_bone"], "SKEL_Pelvis")
            self.assertAlmostEqual(pel_lm["offset_local_m"][1], -0.072, places=4)
            self.assertEqual(pel_lm["default_opening_radii_m"], [0.018, 0.028])

            # Verify [soft_tissue_profiles.*] & [[soft_tissue_profiles.*.clusters]]
            stp = parsed["soft_tissue_profiles"]
            self.assertIn("pelvic_vaginal", stp)
            self.assertIn("pelvic_anal", stp)
            self.assertIn("chest_custom", stp)
            pv = stp["pelvic_vaginal"]
            self.assertEqual(pv["preset"], "pelvic_vaginal")
            self.assertEqual(pv["entry_radii_m"], [0.018, 0.028])
            self.assertEqual(len(pv["clusters"]), 7)
            self.assertEqual(pv["clusters"][0]["role_token"], "@role:aux.pelvis_ring_top")
            self.assertAlmostEqual(stp["chest_custom"]["tier2_bulge_gain"], 1.15, places=4)

        # Validation guards reject bad landmark ids and invalid soft-tissue presets
        with self.assertRaises(ValueError):
            kit.build_custom_landmark_spec(name="no_namespace")
        with self.assertRaises(ValueError):
            kit.build_custom_landmark_spec(name="bad space.id")
        with self.assertRaises(ValueError):
            kit.build_soft_tissue_profile_spec(name="x", preset="unknown_preset")


class TestBmeshAndMorphKit(unittest.TestCase):
    def test_all_15_morph_targets_have_clean_directional_deltas_and_septum_clearance(self) -> None:
        verts, faces, face_mats, morphs = kit.generate_mannequin_with_morphs(variant="dual")
        self.assertEqual(tuple(morphs.keys()), kit.MORPH_CHANNELS)
        self.assertEqual(len(morphs), 15)

        vag_canal_idx, anal_canal_idx = kit.septum_canal_vertex_ids(faces, face_mats)
        self.assertGreater(len(vag_canal_idx), 32)
        self.assertGreater(len(anal_canal_idx), 32)

        # Rectovaginal septum clearance at rest and at simultaneous max vaginal + anal dilation,
        # measured and judged by the same kit functions and constants the studio builder uses.
        rest_septum_mm, dilated_septum_mm = kit.measure_septum_clearance_mm(
            verts, vag_canal_idx, anal_canal_idx, morphs
        )
        kit.assert_septum_clearance("dual mannequin", rest_septum_mm, dilated_septum_mm)
        self.assertGreaterEqual(rest_septum_mm, kit.SEPTUM_MIN_REST_MM)
        self.assertGreaterEqual(dilated_septum_mm, kit.SEPTUM_MIN_DILATED_MM)
        self.assertLess(dilated_septum_mm, rest_septum_mm, "dilation must narrow the septum")

        for mname in kit.MORPH_CHANNELS:
            deltas = morphs[mname]
            self.assertGreater(len(deltas), 10, f"morph `{mname}` must move >= 10 vertices")
            max_disp = 0.0
            for vi, dpos, dnorm in deltas:
                self.assertTrue(0 <= vi < len(verts))
                self.assertTrue(all(abs(c) < 0.20 for c in dpos))
                self.assertTrue(all(abs(c) < 2.5 for c in dnorm))
                max_disp = max(max_disp, (dpos[0] ** 2 + dpos[1] ** 2 + dpos[2] ** 2) ** 0.5)
            self.assertGreater(max_disp, 0.002, f"morph `{mname}` peak displacement too tiny: {max_disp}")

        # Verify cheek symmetry (+X left, -X right) and lower belly bulge (-Y anterior)
        l_dx = [dpos[0] for _vi, dpos, _dn in morphs["cheek_bulge_l"]]
        r_dx = [dpos[0] for _vi, dpos, _dn in morphs["cheek_bulge_r"]]
        self.assertGreater(max(l_dx), 0.004)
        self.assertLess(min(r_dx), -0.004)
        belly_dy = [dpos[1] for _vi, dpos, _dn in morphs["belly_bulge"]]
        self.assertLess(min(belly_dy), -0.006)

    def test_septum_clearance_check_fails_closed(self) -> None:
        # Two parallel "canals" 30 mm apart; the dilation morphs close the gap to 12 mm.
        positions = [(0.0, -0.015, 1.0), (0.0, 0.015, 1.0)]
        dilate = {
            "vaginal_dilate": [(0, (0.0, 0.006, 0.0), (0.0, 0.0, 0.0))],
            "vaginal_labia_spread": [(0, (0.0, 0.002, 0.0), (0.0, 0.0, 0.0))],
            "anal_dilate": [(1, (0.0, -0.010, 0.0), (0.0, 0.0, 0.0))],
        }
        rest_mm, dilated_mm = kit.measure_septum_clearance_mm(positions, [0], [1], dilate)
        self.assertAlmostEqual(rest_mm, 30.0, places=6)
        self.assertAlmostEqual(dilated_mm, 12.0, places=6)
        kit.assert_septum_clearance("synthetic", rest_mm, dilated_mm)

        # Below either contract minimum is rejected.
        with self.assertRaises(kit.SeptumClearanceError):
            kit.assert_septum_clearance("thin rest", kit.SEPTUM_MIN_REST_MM - 0.01, dilated_mm)
        with self.assertRaises(kit.SeptumClearanceError):
            kit.assert_septum_clearance("thin dilated", rest_mm, kit.SEPTUM_MIN_DILATED_MM - 0.01)

        # A measurement that could not be taken is `None`, and `None` never passes.
        self.assertEqual(kit.measure_septum_clearance_mm(positions, [], [1], dilate), (None, None))
        self.assertEqual(kit.measure_septum_clearance_mm(positions, [0], [1], None), (rest_mm, None))
        partial = {k: v for k, v in dilate.items() if k != "anal_dilate"}
        self.assertEqual(kit.measure_septum_clearance_mm(positions, [0], [1], partial), (rest_mm, None))
        for rest_arg, dilated_arg in ((None, None), (rest_mm, None), (None, dilated_mm), (float("nan"), dilated_mm)):
            with self.assertRaises(kit.SeptumClearanceError):
                kit.assert_septum_clearance("unmeasured", rest_arg, dilated_arg)

    def test_bmesh_v1_binary_roundtrip_and_corruption_guards(self) -> None:
        raw, meta = kit.build_pure_bmesh_from_mannequin(variant="dual", include_orifice_bones=True)
        self.assertEqual(raw[:4], b"BMES")
        self.assertEqual(meta["bone_count"], 54)
        self.assertEqual(meta["morph_count"], 15)
        self.assertEqual(meta["material_count"], 8)

        decoded = kit.decode_bmesh_bytes(raw)
        self.assertEqual(decoded["version"], 1)
        self.assertEqual(decoded["vertex_count"], meta["vertex_count"])
        self.assertEqual(decoded["index_count"], meta["triangle_count"] * 3)
        self.assertEqual(decoded["bone_count"], 54)
        self.assertEqual(decoded["morph_count"], 15)
        self.assertEqual([m[0] for m in decoded["morphs"]], list(kit.MORPH_CHANNELS))
        # Unique resolved u16 bone IDs across all 54 palette entries
        bone_ids = [bid for bid, _inv in decoded["bones"]]
        self.assertEqual(len(set(bone_ids)), 54)

        # Every vertex has valid 4-bone normalized weights, non-zero region mask, and valid material 0..7
        for v in decoded["vertices"]:
            self.assertAlmostEqual(sum(v["bone_weights"]), 1.0, places=4)
            self.assertNotEqual(v["region_mask"], 0)
            self.assertTrue(0 <= v["material_id"] < 8)
            nx, ny, nz = v["normal"]
            self.assertAlmostEqual((nx * nx + ny * ny + nz * nz) ** 0.5, 1.0, places=3)

        # Tamper detection: magic, checksum, trailing byte
        with self.assertRaises(ValueError):
            kit.decode_bmesh_bytes(b"NOPE" + raw[4:])
        tampered = bytearray(raw)
        tampered[-1] ^= 0xFF
        with self.assertRaises(ValueError):
            kit.decode_bmesh_bytes(bytes(tampered))
        with self.assertRaises(ValueError):
            kit.decode_bmesh_bytes(raw + b"\x00")

    def test_3orifice_bsdfs_and_cli_build_test_pack_with_skip_blend(self) -> None:
        with tempfile.TemporaryDirectory(prefix="backlot_3orifice_cli_") as tmp:
            out_dir = Path(tmp) / "pack"
            rc = kit.main(
                [
                    "backlot_body_kit.py",
                    "--build-test-pack",
                    str(out_dir),
                    "--body-id",
                    "backlot.test.3orifice",
                    "--variant",
                    "dual",
                    "--skip-blend",
                    "--include-orifice-bones",
                ]
            )
            self.assertEqual(rc, 0)
            self.assertTrue((out_dir / "body.bmesh").is_file())
            self.assertTrue((out_dir / "body_profile.toml").is_file())
            for bsdf_name in ("head_oral.bsdf", "vaginal_corridor.bsdf", "anal_corridor.bsdf", "pelvis_corridor.bsdf"):
                bsdf_path = out_dir / "sdfs" / bsdf_name
                self.assertTrue(bsdf_path.is_file(), f"missing {bsdf_name}")
                dec_sdf = kit.decode_bsdf_bytes(bsdf_path.read_bytes())
                self.assertEqual(dec_sdf["dims"], (16, 16, 16))
                # Interior lumen must contain positive open-air distances and solid tissue negative distances
                self.assertGreater(max(dec_sdf["voxels"]), 0)
                self.assertLess(min(dec_sdf["voxels"]), 0)

            dec_bmesh = kit.decode_bmesh_bytes((out_dir / "body.bmesh").read_bytes())
            self.assertEqual(dec_bmesh["bone_count"], 54)
            self.assertEqual(dec_bmesh["morph_count"], 15)

            parsed = tomllib.loads((out_dir / "body_profile.toml").read_text(encoding="utf-8"))
            self.assertIn("mouth_entry", parsed["sockets"])
            self.assertIn("vaginal_entry", parsed["sockets"])
            self.assertIn("anal_entry", parsed["sockets"])
            self.assertEqual(parsed["sdf_overrides"]["mouth_entry"], "sdfs/head_oral.bsdf")
            self.assertEqual(parsed["sdf_overrides"]["vaginal_entry"], "sdfs/vaginal_corridor.bsdf")
            self.assertEqual(parsed["sdf_overrides"]["anal_entry"], "sdfs/anal_corridor.bsdf")


if __name__ == "__main__":
    unittest.main()
