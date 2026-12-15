"""Synthetic ZIP and decoder fixtures only."""

import hashlib
import json
from pathlib import Path
from tempfile import TemporaryDirectory
import tomllib
import unittest
from unittest.mock import patch
from zipfile import ZipFile
from subprocess import CompletedProcess

import skyrim_scene as scene
from test_import_hkx import fixture


MEMBER = "SKSE/Plugins/OStim/BillyysHuman/scenes/Pair.json"
PREFIX = "meshes/actors/character/Animations/BillyysHuman/Pair/Take_1_"


class SceneTests(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.out = self.root / "output"
        self.archive = self.root / "test.zip"
        self.source = dict(name="Pair", actors=[dict(intendedSex=s, scale=1)
                                                for s in ("female", "male")],
                           speeds=[dict(animation="Missing"), dict(animation="Take_1")])
        self.files = {PREFIX + f"{i}.hkx": bytes([i]) for i in range(2)}
        self.calls = []
        self.clock = dict(source_frames=31, source_duration=1.0, source_step=1/30,
                          fps=30, frames=31, duration_ms=1000, meters_per_unit=.01,
                          max_pelvis_delta_m=.1, bind_pelvis_xy_source_units=[0, 0])

    def write(self):
        with ZipFile(self.archive, "w") as z:
            z.writestr(MEMBER, json.dumps(self.source))
            for name, data in self.files.items():
                z.writestr(name, data)

    def decode(self, motion, rig, decoder, out, **kwargs):
        self.calls.append((motion.read_bytes(), rig, kwargs))
        self.assertTrue(kwargs["paired"])
        out.mkdir()
        (out / "reference.bclip").write_bytes(b"gold")
        (out / "centers.npz").write_bytes(b"centers")
        (out / "motion.bclip").write_bytes(motion.read_bytes())
        return dict(self.clock, clip_sha256=str(len(self.calls)),
                    decoded_forward_xy_length=1., decoded_pelvis_xy_m=[len(self.calls) * .2, 0])

    def build(self, **options):
        self.write()
        with patch.object(scene, "import_files", side_effect=self.decode):
            return scene.import_scene(self.archive, MEMBER, 1, "M", "F", "decoder", self.out,
                                      **options)

    def test_manifest_and_order(self):
        self.files[PREFIX.replace("BillyysHuman", "Other") + "0.hkx"] = b"wrong"
        self.source["tags"] = ["adult", "temporary_coats", "source_tag"]
        self.source["name"] = "../source_tag"
        result = self.build()
        self.assertEqual([(b"\0", "F"), (b"\1", "M")], [a[:2] for a in self.calls])
        self.assertNotIn("bake_affine", self.calls[0][2])
        self.assertEqual(scene.list_scenes(self.archive, "take_1")[0]["speed"], 1)
        pack = Path(result["pack"])
        raw = (pack / "manifest.toml").read_text()
        self.assertNotIn("source_tag", raw)
        manifest = tomllib.loads(raw)
        spec = manifest["scenes"][0]
        self.assertEqual(manifest["pack"]["content_rating"], "sfw")
        self.assertEqual(spec["content_rating"], "sfw")
        mask = manifest["bone_masks"]["shared_origin_full_body"]
        self.assertEqual(mask["bones"], ["SKEL_ROOT"])
        self.assertTrue(mask["include_children"])
        self.assertEqual(mask["mode"], "override")
        self.assertEqual(spec["tags"], ["shared_origin"])
        self.assertNotIn("trigger", spec)
        node, = spec["nodes"]
        self.assertFalse(node["looping"])
        self.assertEqual(node["duration_sec"], 1.0)
        self.assertEqual([c["role"] for c in node["clips"]], list(scene.ROLES))
        for i, clip in enumerate(node["clips"]):
            reference = pack.parent / "reference" / scene.ROLES[i]
            self.assertEqual(reference.with_suffix(".bclip").read_bytes(), b"gold")
            self.assertEqual(reference.with_suffix(".npz").read_bytes(), b"centers")
            self.assertEqual(clip["bone_mask"], "shared_origin_full_body")
            self.assertEqual(clip["bclip_path"], f"clips/{result['scene']}_{scene.ROLES[i]}.bclip")
            self.assertEqual((pack / clip["bclip_path"]).read_bytes(), bytes([i]))
        self.assertEqual([p.name for p in pack.iterdir() if p.is_file()], ["manifest.toml"])
        self.assertIs(json.loads(Path(result["report"]).read_text())["temporary_coats"], False)
        with self.assertRaisesRegex(ValueError, "already exists"):
            self.build()

    def test_explicit_options(self):
        self.build(adult=True, bake_affine=True)
        manifest = (self.out / "pack/manifest.toml").read_text()
        parsed = tomllib.loads(manifest)
        self.assertEqual(parsed["pack"]["content_rating"], "mature")
        self.assertEqual(parsed["scenes"][0]["content_rating"], "mature")
        self.assertEqual(parsed["scenes"][0]["tags"], ["shared_origin", "adult"])
        self.assertTrue(all(call[2]["bake_affine"] for call in self.calls))
        self.assertNotIn("garment", manifest)

    def test_coats_are_explicit_and_preserve_existing_ids(self):
        for adult in (False, True):
            self.calls.clear()
            self.out = self.root / str(adult)
            result = self.build(adult=adult, temporary_coats=False)
            legacy = json.dumps(["Take_1", adult, "1", "2"]).encode()
            self.assertEqual(result["scene"], "pair_" + hashlib.sha256(legacy).hexdigest()[:16])
        self.calls.clear()
        self.out = self.root / "coats"
        opted = self.build(adult=True, temporary_coats=True)
        self.assertNotEqual(opted["scene"], result["scene"])
        self.assertIs(json.loads(Path(opted["report"]).read_text())["temporary_coats"], True)
        manifest = tomllib.loads((self.out / "pack/manifest.toml").read_text())
        self.assertEqual(manifest["pack"]["content_rating"], "mature")
        self.assertEqual(manifest["scenes"][0]["content_rating"], "mature")
        self.assertEqual(manifest["scenes"][0]["tags"], ["shared_origin", "adult", "temporary_coats"])

    def test_invalid_coat_request_fails_before_decode(self):
        for adult, coats in [(False, True), (1, True), (True, 1), (True, "false"), (True, None)]:
            with self.subTest(adult=adult, coats=coats), self.assertRaises(ValueError):
                self.build(adult=adult, temporary_coats=coats)
        self.assertFalse(self.calls)
        self.assertFalse(self.out.exists())

    def test_unsafe_or_duplicate_member(self):
        for name in ("../file", "a//b", "C:/file", MEMBER.upper()):
            self.files[name] = b"x"
            with self.assertRaises(ValueError):
                self.build()
            del self.files[name]
        self.assertFalse(self.calls)

    def test_unexpected_actor_or_ambiguous_pair(self):
        for name in (PREFIX + "2.hkx", PREFIX.replace("/Pair/", "/Other/") + "0.hkx"):
            self.files[name] = b"x"
            with self.assertRaises(ValueError):
                self.build()
            del self.files[name]
        self.files.pop(PREFIX + "1.hkx")
        with self.assertRaises(ValueError):
            self.build()
        self.assertFalse(self.calls)

    def test_missing_actors(self):
        del self.source["actors"]
        with self.assertRaisesRegex(ValueError, "expected two actors"):
            self.build()
        self.assertEqual(scene.list_scenes(self.archive), [])
        self.assertFalse(self.calls)

    def test_unsupported_placement(self):
        for key, value in [("furniture", "chair"), ("offset", [1]), ("tags", ["prop"]),
                           ("hkxOffset", [1]), ("actors", self.source["actors"][:1]),
                           ("actors", self.source["actors"] * 2), ("speeds", [])]:
            previous = self.source.copy()
            self.source[key] = value
            with self.assertRaises(ValueError):
                self.build()
            self.source = previous
        self.source["actors"][0]["scale"] = 1.1
        with self.assertRaises(ValueError):
            self.build()
        self.assertFalse(self.calls)

    def build_synthetic(self, xy=(0, 0), separation_cm=0, vertical=False, travel_cm=10, z_cm=0):
        self.write()
        (self.root / "anim_skyrim.py").touch()

        def decoded(x, y, dx, tilt):
            sk, anim = fixture()
            sk.reference_pose[sk.bones.index("com")].translation = [x, y, 95]
            root = anim.tracks[anim.bone_names.index("root")]
            root.translations[0][0] += dx
            root.translations[1][0] += dx
            if dx:
                root.translations[1][0] = root.translations[0][0] + travel_cm
                for t in root.translations:
                    t[2] = z_cm
            if tilt:
                root.rotations[0] = [2 ** -.5, 0, 0, 2 ** -.5]
            raw = json.dumps(dict(skeleton=sk, animation=anim), default=vars)
            return CompletedProcess([], 0, stdout=raw.encode(), stderr=b"")

        results = [decoded(0, 0, 0, False), decoded(*xy, separation_cm, vertical)]
        with (patch("import_hkx.hkx_hash", return_value="synthetic"),
              patch("import_hkx.subprocess.run", side_effect=results)):
            return scene.import_scene(self.archive, MEMBER, 1, self.root / "M", self.root / "F",
                                      self.root, self.out)

    def test_decoded_pelvis_limit(self):
        # Starting Z remains part of the displacement. A 25/60 triangle reaches 65 cm.
        with self.assertRaisesRegex(ValueError, "target: decoded pelvis displacement"):
            self.build_synthetic(separation_cm=20, travel_cm=25.03, z_cm=-60)
        self.assertFalse(self.out.exists())
        result = self.build_synthetic(separation_cm=20, travel_cm=25.02, z_cm=-60)
        roles = json.loads((self.out / "report.json").read_text())["roles"]
        self.assertEqual(roles["initiator"]["max_pelvis_delta_m"], .1)
        self.assertAlmostEqual(roles["initiator"]["min_live_scale"], .1 / .65)
        self.assertEqual(roles["target"]["max_pelvis_delta_m"], .65)
        self.assertEqual(roles["target"]["min_live_scale"], 1)
        warning, = result["warnings"]
        self.assertIn("target", warning)

    def test_small_rig_boundary(self):
        result = self.build_synthetic(separation_cm=20, travel_cm=52)
        self.assertEqual(result["warnings"], [])

    def test_pair_requires_common_bind_xy(self):
        for xy in ((10, 0), (0, 10)):
            with self.subTest(xy=xy), self.assertRaisesRegex(ValueError, "bind pelvis XY"):
                self.build_synthetic(xy)
            self.assertFalse(self.out.exists())

    def test_decoded_pair_placement(self):
        for cm in (0, 4.97, 200.03):
            with self.subTest(cm=cm), self.assertRaisesRegex(ValueError, "XY separation"):
                self.build_synthetic(separation_cm=cm)
            self.assertFalse(self.out.exists())
        with self.assertRaisesRegex(ValueError, "too vertical"):
            self.build_synthetic(separation_cm=10, vertical=True)
        self.assertFalse(self.out.exists())
        # Rounds to the inclusive upper bound in the actual encoded clip.
        self.build_synthetic(separation_cm=200.02)
        self.assertTrue((self.out / "pack/manifest.toml").is_file())

    def test_mismatch_no_partial_output(self):
        original = self.decode

        def different(*args, **kwargs):
            report = original(*args, **kwargs)
            report["source_step"] += len(self.calls) * .001
            return report

        self.decode = different
        with self.assertRaisesRegex(ValueError, "clocks"):
            self.build()
        self.assertFalse(self.out.exists())


if __name__ == "__main__":
    unittest.main()
