"""Offline HKX regression checks. All inputs are synthetic and temporary."""

from copy import deepcopy
import json
from pathlib import Path
import tempfile
from types import SimpleNamespace as Data
import unittest

import numpy as np
from scipy.spatial.transform import Rotation

import import_hkx as hkx


def fixture():
    # Out-of-order skeleton. Pelvis and Spine0 are siblings below a helper.
    parents = {"root": None, "com": "root", "adapter": "SKEL_Spine3"}
    for joint, parent in hkx.PARENT.items():
        if joint != hkx.MID:
            parents[joint] = "SKEL_Spine1" if parent == hkx.MID else parent
    parents[hkx.PELVIS] = parents["SKEL_Spine0"] = "com"
    parents["SKEL_L_Clavicle"] = "adapter"
    keys = list(reversed(parents))
    bones = [hkx.SKYRIM.get(k, k) for k in keys]
    offsets = {"root": [0, 0, 0], "com": [0, 0, 95], hkx.PELVIS: [0, 0, 0],
               "SKEL_Spine0": [5, 0, 10], "adapter": [10, 0, 0], "SKEL_L_Clavicle": [5, 0, 0]}
    identity = [0, 0, 0, 1]
    reference, tracks = [], []
    for key in keys:
        xyz = offsets.get(key, [0, 0, 10])
        q = Rotation.from_euler("z", 40, degrees=True).as_quat().tolist() if key == "adapter" else identity
        reference.append(Data(translation=xyz, rotation=q, scale=[1, 1, 1]))
        tracks.append(Data(translations=[xyz, xyz], rotations=[q, q], scales=[[1, 1, 1], [1, 1, 1]]))
    tracks[keys.index("root")].translations = [[20, 30, 0], [30, 30, 0]]
    tracks[keys.index("root")].rotations[1] = Rotation.from_euler("z", 90, degrees=True).as_quat().tolist()
    tracks[keys.index(hkx.PELVIS)].rotations[1] = [1, 0, 0, 0]
    sk = Data(name="rig", bones=bones, reference_pose=reference,
              parents=[-1 if parents[k] is None else keys.index(parents[k]) for k in keys])
    anim = Data(original_skeleton_name="rig", num_frames=2, num_tracks=len(keys), blend_hint=0,
                frame_duration=.1, duration=.1, bone_names=bones[::-1], tracks=tracks[::-1])
    return sk, anim


def samples(blob, name):
    header = hkx.be.verify_bclip_bytes(blob)
    count = header["frame_count"]
    offset = 32 + 4 * header["bone_count"]
    for track in header["tracks"]:
        values = np.frombuffer(blob, "<i2", count * 7, offset)
        if track["bone_id"] == hkx.IDS[name]:
            t = values[:3 * count].reshape(count, 3) / 2000
            q = Rotation.from_quat(values[3 * count:].reshape(count, 4))
            return t, q
        offset += 14 * count
    raise AssertionError(name)


class ImportTest(unittest.TestCase):
    def test_tpose_rebases_bent_limbs_without_moving_source_centers(self):
        sk, anim = fixture()
        def track(name):
            return anim.tracks[anim.bone_names.index(hkx.SKYRIM[name])]
        track("SKEL_L_Forearm").translations = [[12, -1, -28], [13, -2, -27]]
        track("SKEL_L_Forearm").rotations[1] = Rotation.from_euler("x", .9).as_quat().tolist()
        track("SKEL_R_Foot").translations = [[0, 3, -32], [1, 4, -32]]
        gold, _, centers = hkx.convert(sk, anim)
        blob, report, rebased = hkx.convert(sk, anim, tpose_reference=True)
        self.assertEqual(hkx.be.verify_bclip_bytes(gold)["flags"], 0)
        self.assertEqual(hkx.be.verify_bclip_bytes(blob)["flags"], 8)
        self.assertLess(report["joint_mm"], 2)
        for key in centers:
            np.testing.assert_array_equal(rebased[key], centers[key])
        for side, sign in (("L", 1), ("R", -1)):
            for name in ("Forearm", "Hand", "Calf", "Foot"):
                t, _ = samples(blob, f"SKEL_{side}_{name}")
                axis = [sign, 0, 0] if name in ("Forearm", "Hand") else [0, 0, -1]
                np.testing.assert_allclose(t, np.linalg.norm(t, axis=1)[:, None] * axis)
        for name in (hkx.PELVIS, "SKEL_Head", "SKEL_L_Clavicle", "SKEL_L_Hand", "SKEL_R_Foot"):
            def world(data, bone):
                q = Rotation.identity()
                while bone:
                    q = samples(data, bone)[1] * q
                    bone = hkx.PARENT[bone]
                return q
            self.assertLess((world(gold, name).inv() * world(blob, name)).magnitude().max(), .001)
        np.testing.assert_array_equal(samples(gold, hkx.PELVIS)[0], samples(blob, hkx.PELVIS)[0])

    def test_native_spine_uses_shoulders_then_head_without_child_translations(self):
        sk, anim = fixture()
        for name, offset in (("SKEL_Spine0", [0, 7, 10]), ("SKEL_Neck_1", [0, -8, 30])):
            anim.tracks[anim.bone_names.index(hkx.SKYRIM[name])].translations = [offset, offset]
        blob, _, centers = hkx.convert(sk, anim, tpose_reference=True)
        def center(name):
            return centers[str(hkx.IDS[name])]
        shoulder = (center("SKEL_L_UpperArm") + center("SKEL_R_UpperArm")) / 2
        pelvis, q = samples(blob, hkx.PELVIS)
        pivot = pelvis + [0, 0, .95] + q.apply([0, 0, .102])
        for chain, goal in (((("Spine0", .1275), ("Spine1", .1275), ("Spine2", .153)), shoulder),
                            ((("Spine3", .08), ("Neck_1", .11)), center("SKEL_Head"))):
            reach = np.zeros_like(pivot)
            for name, length in chain:
                q = q * samples(blob, "SKEL_" + name)[1]
                reach += q.apply([0, 0, length])
            def unit(v):
                return v / np.linalg.norm(v, axis=1)[:, None]
            np.testing.assert_allclose(unit(reach), unit(goal - pivot), atol=.001)
            pivot += reach

    def test_ambiguous_spine_swing_is_rejected(self):
        rotations = {name: Rotation.identity(2) for name in hkx.PARENT}
        shoulders = np.array([[.0001, 0, -.306], [0, .0001, -.306]])
        positions = {hkx.PELVIS: np.zeros((2, 3)), "SKEL_L_UpperArm": shoulders,
                     "SKEL_R_UpperArm": shoulders, "SKEL_Head": shoulders}
        with self.assertRaisesRegex(ValueError, "ambiguous spine"):
            hkx.align_native_spine(positions, rotations, 950)

    def test_undefined_spine_swing_keeps_orientation(self):
        dirs = np.array([[0., 0., 0.], [0., 0., 1.]])
        np.testing.assert_allclose(hkx.shortest_swing(dirs, dirs[::-1]).magnitude(), 0)

    def test_tpose_smooth_across_antipode_and_rejects_zero_length(self):
        sk, anim = fixture()
        arm = anim.tracks[anim.bone_names.index(hkx.SKYRIM["SKEL_L_Forearm"])]
        arm.translations = [[-30, .01, 0], [-30, 0, .01]]
        blob, _, _ = hkx.convert(sk, anim, basis="backlot", tpose_reference=True)
        _, q = samples(blob, "SKEL_L_UpperArm")
        self.assertLess((q[0].inv() * q[1]).magnitude(), .001)
        arm.translations[0] = [0, 0, 0]
        with self.assertRaisesRegex(ValueError, "degenerate segment"):
            hkx.convert(sk, anim, tpose_reference=True)

    def test_reference_preserves_role_origin_and_reparents_spine(self):
        blob, report, centers = hkx.convert(*fixture())
        self.assertEqual(set(centers), {str(hkx.IDS[k]) for k in hkx.SKYRIM})
        np.testing.assert_allclose(centers["11816"], [[-.2, -.3, .95], [-.3, -.3, .95]])
        np.testing.assert_allclose(centers["23553"], [[-.25, -.3, 1.05], [-.3, -.35, 1.05]])
        np.testing.assert_allclose(samples(blob, hkx.MID)[0], [[0, 0, .05]] * 2)
        np.testing.assert_allclose(samples(blob, "SKEL_Spine3")[0], [[0, 0, .05]] * 2)
        np.testing.assert_allclose(samples(blob, "SKEL_Spine0")[0][1], [-.05, 0, -.1])
        np.testing.assert_allclose(samples(blob, "SKEL_L_Clavicle")[1].magnitude(), 0, atol=1e-4)
        self.assertLess(report["joint_mm"], .5)
        self.assertEqual(hkx.be.verify_bclip_bytes(blob)["bone_count"], 21)

    def test_resample_before_fk_with_uniform_scale(self):
        sk, anim = fixture()
        anim.tracks[anim.bone_names.index("com")].scales[1] = [3, 3, 3]
        _, report, centers = hkx.convert(sk, anim, basis="backlot", meters_per_unit=.01, fps=20)
        self.assertEqual(report["frames"], 3)
        self.assertEqual(report["nonunit_scales"], 1)
        dx = .1 / np.sqrt(2)
        np.testing.assert_allclose(centers["23553"][1], [.25 + dx, .30 + dx, 1.15])
        self.assertEqual(report["duration_ms"], 100)

    def test_resample_nonintegral_rate_preserves_endpoints(self):
        sk, anim = fixture()
        anim.duration = 10.
        anim.num_frames = 300
        anim.frame_duration = anim.duration / (anim.num_frames - 1)
        for track in anim.tracks:
            for channel in (track.translations, track.rotations, track.scales):
                channel[:] = channel[:1] * 299 + channel[-1:]
        with self.assertRaisesRegex(ValueError, "supply --fps"):
            hkx.convert(sk, anim)
        _, report, centers = hkx.convert(sk, anim, fps=30)
        self.assertEqual(report["source_frames"], 300)
        self.assertEqual(report["frames"], 301)
        self.assertEqual(report["duration_ms"], 10000)
        np.testing.assert_allclose(centers["11816"][[0, -1]], [[-.2, -.3, .95], [-.3, -.3, .95]])

    def test_affine_centers_keep_articulated_rotations(self):
        sk, anim = fixture()
        anim.tracks[anim.bone_names.index("com")].scales[1] = [2, .5, 1]
        with self.assertRaisesRegex(ValueError, "nonuniform"):
            hkx.convert(sk, anim)
        blob, report, centers = hkx.convert(sk, anim, bake_affine=True, basis="backlot")
        self.assertTrue(report["bake_affine"])
        self.assertEqual(report["max_anisotropy"], 4.)
        # Spine and helper add 15 cm along X before the rotated clavicle
        # offset. Stretch in COM axes, then turn 90 degrees at the root.
        angle = np.deg2rad(40)
        expected = [.30 - .025 * np.sin(angle), .30 + 2 * (.15 + .05 * np.cos(angle)), 1.25]
        name = "SKEL_L_Clavicle"
        np.testing.assert_allclose(centers[str(hkx.IDS[name])][1], expected)
        np.testing.assert_allclose(samples(blob, name)[1].magnitude(), 0, atol=1e-4)
        self.assertLess(report["joint_mm"], 1.)

    def test_affine_guards(self):
        with self.assertRaisesRegex(ValueError, "reference mode"):
            hkx.convert(*fixture(), mode="rotations", bake_affine=True)
        for value in (-1, 0, 1e-6, 10):
            sk, anim = fixture()
            anim.tracks[0].scales[1] = [1, 1, value]
            with self.subTest(value=value), self.assertRaises(ValueError):
                hkx.convert(sk, anim, bake_affine=True)
        sk, anim = fixture()
        for name in ("root", "com"):
            sk.reference_pose[sk.bones.index(name)].scale = [.0001, 1, 1]
        with self.assertRaisesRegex(ValueError, "world transform"):
            hkx.convert(sk, anim, bake_affine=True)

    def test_rotations_transport_only(self):
        sk, anim = fixture()
        anim.tracks[0].scales = [[-1, 2, 1]] * 2
        with self.assertRaisesRegex(ValueError, "scale"):
            hkx.convert(sk, anim)
        with self.assertRaisesRegex(ValueError, "scale"):
            hkx.convert(sk, anim, mode="rotations")
        blob, report, centers = hkx.convert(sk, anim, mode="rotations", allow_scale_loss=True)
        self.assertFalse(centers)
        self.assertIsNone(report["joint_mm"])
        self.assertEqual(report["negative_scales"], 1)
        flags = [d["track_flags"] for d in hkx.be.verify_bclip_bytes(blob)["tracks"]]
        self.assertEqual(flags, [3] + [2] * 20)

    def test_lossy_mode_still_bounds_source_transforms(self):
        for channel, value in (("scales", 10), ("translations", -10000)):
            with self.subTest(channel=channel), self.assertRaisesRegex(ValueError, "extreme transform"):
                sk, anim = fixture()
                getattr(anim.tracks[0], channel)[0] = [value] * 3
                hkx.convert(sk, anim, mode="rotations", allow_scale_loss=True)

    def test_quantized_pelvis_at_playback_boundary(self):
        for mode in ("rotations", "reference"):
            for z in (44.99, -119.99):
                sk, anim = fixture()
                anim.tracks[anim.bone_names.index("root")].translations[1][2] = z
                with self.subTest(mode=mode, z=z), self.assertRaisesRegex(ValueError, "relative playback"):
                    hkx.convert(sk, anim, mode=mode)

    def test_exact_mapping_and_opt_in_alias(self):
        sk, anim = fixture()
        anim.bone_names[anim.bone_names.index(hkx.SKYRIM["SKEL_L_Hand"])] = "NPC Hand [Hnd].L"
        with self.assertRaisesRegex(ValueError, "missing motion"):
            hkx.convert(sk, anim)
        self.assertEqual(hkx.convert(sk, anim, blender_suffixes=True)[0], hkx.convert(*fixture())[0])
        duplicate = deepcopy(anim)
        duplicate.bone_names.append(hkx.SKYRIM["SKEL_L_Hand"])
        duplicate.tracks.append(duplicate.tracks[0])
        duplicate.num_tracks += 1
        with self.assertRaisesRegex(ValueError, "duplicate"):
            hkx.convert(sk, duplicate, blender_suffixes=True)
        mapped = dict(hkx.SKYRIM, SKEL_L_Hand="left")
        sk.bones[sk.bones.index(hkx.SKYRIM["SKEL_L_Hand"])] = "left"
        anim.bone_names[anim.bone_names.index("NPC Hand [Hnd].L")] = "left"
        self.assertEqual(hkx.convert(sk, anim, mapping=mapped)[0], hkx.convert(*fixture())[0])
        with self.assertRaisesRegex(ValueError, "duplicate"):
            json.loads('{"x":"one","x":"two"}', object_pairs_hook=hkx.unique_pairs)

    def test_auxiliary_root_and_disconnected_body(self):
        sk, anim = fixture()
        original = hkx.convert(sk, anim)[0]
        sk.bones.append("camera")
        sk.reference_pose.append(sk.reference_pose[-1])
        sk.parents.append(-1)
        self.assertEqual(hkx.convert(sk, anim)[0], original)
        sk.parents[-1] = len(sk.bones) - 1
        with self.assertRaisesRegex(ValueError, "cyclic"):
            hkx.convert(sk, anim)
        sk.parents[-1] = -1
        sk.parents[0] = len(sk.bones) - 1
        with self.assertRaisesRegex(ValueError, "disconnected body roots"):
            hkx.convert(sk, anim)

    def test_explicit_spine_and_cumulative_scale_guard(self):
        sk, anim = fixture()
        sk.bones.append("middle")
        sk.parents.append(sk.bones.index(hkx.SKYRIM["SKEL_Spine1"]))
        sk.parents[sk.bones.index(hkx.SKYRIM["SKEL_Spine3"])] = len(sk.bones) - 1
        sk.reference_pose.append(sk.reference_pose[0])
        anim.bone_names.append("middle")
        anim.tracks.append(anim.tracks[-1])
        anim.num_tracks += 1
        mapping = dict(hkx.SKYRIM, SKEL_Spine2="middle")
        _, _, centers = hkx.convert(sk, anim, mapping=mapping)
        self.assertEqual(len(centers), 21)
        np.testing.assert_allclose(centers["24817"][0], [-.25, -.3, 1.25])
        for name in ("root", "com"):
            anim.tracks[anim.bone_names.index(name)].scales = [[4, 4, 4]] * 2
        with self.assertRaisesRegex(ValueError, "world transform"):
            hkx.convert(sk, anim, mapping=mapping, mode="rotations", allow_scale_loss=True)

    def test_bad_skeleton_channels_and_timing(self):
        pair = fixture()
        for change, message in (
            (lambda s, a: a.bone_names.__setitem__(0, ""), "anonymous"),
            (lambda s, a: a.bone_names.__setitem__(0, a.bone_names[1]), "duplicate"),
            (lambda s, a: a.bone_names.__setitem__(1, "absent"), "missing motion"),
            (lambda s, a: s.parents.__setitem__(0, 0), "cyclic"),
            (lambda s, a: s.parents.__setitem__(0, 999), "parent index"),
            (lambda s, a: s.parents.__setitem__(0, s.bones.index("root")), "disconnected"),
            (lambda s, a: setattr(a, "blend_hint", 1), "additive"),
            (lambda s, a: setattr(s, "name", "different"), "mismatched"),
            (lambda s, a: setattr(a, "frame_duration", .02), "clock"),
            (lambda s, a: setattr(a, "duration", float("inf")), "clock"),
            (lambda s, a: a.tracks[0].rotations.__setitem__(1, [0] * 4), "quaternion"),
            (lambda s, a: a.tracks[0].translations.__setitem__(0, [float("nan")] * 3), "nonfinite"),
            (lambda s, a: a.tracks[0].translations.__setitem__(0, [2000, 0, 0]), "overflow"),
            (lambda s, a: a.tracks[0].scales.pop(), "dimensions"),
        ):
            with self.subTest(message=message), self.assertRaisesRegex(ValueError, message):
                sk, anim = deepcopy(pair)
                change(sk, anim)
                hkx.convert(sk, anim)
        with self.assertRaisesRegex(ValueError, "duration"):
            hkx.convert(*pair, fps=24)
        with self.assertRaisesRegex(ValueError, "meters"):
            hkx.convert(*pair, meters_per_unit=0)

    def test_external_reader_and_atomic_publication(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            out, path = folder / "output", folder / "input.hkx"
            path.write_bytes(b"unsupported")
            with self.assertRaisesRegex(ValueError, "binary packfile"):
                hkx.import_files(path, path, folder, out)
            raw = bytearray(64)
            raw[:8] = bytes.fromhex("57e0e05710c0c010")
            raw[16:18] = bytes([8, 1])
            raw[40:54] = b"hk_2010.2.0-r1"
            path.write_bytes(raw)
            sk, anim = fixture()
            stub = folder / "anim_skyrim.py"
            stub.write_text("from types import SimpleNamespace as namespace\n"
                            f"def load_skyrim_skeleton(path): return {sk!r}\n"
                            f"def load_skyrim_animation(path): return {anim!r}\n", encoding="utf8")
            with self.assertRaisesRegex(ValueError, "duration"):
                hkx.import_files(path, path, folder, out, fps=24)
            self.assertFalse(out.exists())
            report = hkx.import_files(path, path, folder, out)
            self.assertEqual(report, json.loads((out / "report.json").read_text(encoding="utf8")))
            blob = (out / "motion.bclip").read_bytes()
            self.assertEqual(blob, hkx.convert(sk, anim)[0])
            with np.load(out / "centers.npz", allow_pickle=False) as archive:
                self.assertEqual(len(archive.files), 20)
            with self.assertRaisesRegex(ValueError, "already exists"):
                hkx.import_files(path, path, folder, out)
            self.assertEqual((out / "motion.bclip").read_bytes(), blob)


if __name__ == "__main__":
    unittest.main()
