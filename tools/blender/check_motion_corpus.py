"""Optional offline GLB motion check. Run from the repository root.

blender --background --factory-startup --python-exit-code 1 --python tools/blender/check_motion_corpus.py -- KinemIQ_Free_Animations_CC0_GLB.zip --cli target/dev-fast/backlot-cli.exe

Use the CC0 GLB archive from https://github.com/Kinemiq/free-game-animations/releases/tag/v1.0
(Quaternius motion, KinemIQ export). These files have animated nodes without skins.
This checks motion transport on a first-frame reference skeleton. Visual retargeting is outside its scope.
"""
import argparse
import hashlib
import json
import math
import struct
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path

import bpy

sys.path.insert(0, str(Path(__file__).resolve().parent))
import backlot_export as be


DIGEST = "64ca5ab4a92c9da079c5e88ca509391b0a58a24ccf2a1307b16e2f0fc6b23ffc"
MOTIONS = ("Walk_forwards", "Walk_carrying", "Walk_crouched_forwards", "Action_dance",
           "Action_pick_up_from_a_table", "Action_sit_down", "Action_stand_up_from_sitting",
           "Jump_landing")
FPS = 30
# Only the body is tested. Exclude helper nodes, toes, fingers and leaf bones.
MAP = {"pelvis": "SKEL_Pelvis", "spine_01": "SKEL_Spine0", "spine_02": "SKEL_Spine1",
       "spine_03": "SKEL_Spine3", "neck_01": "SKEL_Neck_1", "Head": "SKEL_Head"}
CHAINS = []
for side in ("L", "R"):
    for chain in (("Clavicle", "UpperArm", "Forearm", "Hand"), ("Thigh", "Calf", "Foot")):
        targets = [f"SKEL_{side}_{bone}" for bone in chain]
        CHAINS.append(",".join(targets))
        for bone, target in zip(chain, targets):
            key = "lowerarm" if bone == "Forearm" else bone.lower()
            MAP[f"{key}_{side.lower()}"] = target
IDS = {key: be.RAGE9_BIPED_V1_BONE_IDS[name] for key, name in MAP.items()}


def sample(path):
    scene = bpy.context.scene
    scene.render.fps = FPS
    before = set(scene.objects)
    try:
        if "FINISHED" not in bpy.ops.import_scene.gltf(filepath=str(path)):
            raise ValueError(f"GLB import failed for {path.name}")
        nodes = {obj.name: obj for obj in scene.objects if obj not in before}
        start, end = nodes["pelvis"].animation_data.action.frame_range
        if start != 0 or end < 1 or not end.is_integer():
            raise ValueError(f"Unexpected take range {start} to {end}")
        scene.frame_set(0)
        rest = {name: nodes[name].matrix_world.copy() for name in MAP}
        joints = []
        for name, matrix in rest.items():
            parent = nodes[name].parent.name if name != "pelvis" else None
            off = matrix.translation - rest[parent].translation if parent else matrix.translation
            joints.append(dict(name=name, parent=parent, offset=list(off)))
        frames = []
        for tick in range(int(end) + 1):
            scene.frame_set(tick)
            # Express joint deltas in common axes before removing parent motion.
            delta = {name: nodes[name].matrix_world.to_quaternion() @ matrix.to_quaternion().inverted()
                     for name, matrix in rest.items()}
            rotations = {}
            for joint in joints:
                name, parent = joint["name"], joint["parent"]
                q = delta[parent].inverted() @ delta[name] if parent else delta[name]
                rotations[name] = [q.x, q.y, q.z, q.w]
            frames.append(dict(root_pos=list(nodes["pelvis"].matrix_world.translation),
                               rotations=rotations))
        return dict(joints=joints, frames=frames, fps=FPS, up_axis="z")
    finally:
        for obj in set(scene.objects) - before:
            bpy.data.objects.remove(obj, do_unlink=True)


def angle_degrees(a, b):
    cosine = abs(sum(x * y for x, y in zip(a, b))) / (math.hypot(*a) * math.hypot(*b))
    return 2 * math.degrees(math.acos(min(1.0, cosine)))


def readback(path, frames, *, postprocessed=False):
    raw = path.read_bytes()
    info = be.verify_bclip_bytes(raw)
    tracks = info["tracks"]
    if (info["fps"] != FPS or info["frame_count"] != len(frames)
            or sorted(t["bone_id"] for t in tracks) != sorted(IDS.values())):
        raise ValueError(f"{path.name} lost frames or mapped bones")
    offset = be._BCLIP_HEADER_STRUCT.size + len(tracks) * be._BCLIP_TRACK_DESC_STRUCT.size
    largest = 0.0
    excursion = {}
    max_shift = 0.0
    for track in tracks:
        name = next(key for key, bone_id in IDS.items() if bone_id == track["bone_id"])
        if track["track_flags"] != (3 if name == "pelvis" else 2):
            raise ValueError(f"Unexpected channel flags for {name}")
        if name == "pelvis":
            for frame in frames:
                xyz = struct.unpack_from("<3h", raw, offset)
                offset += 6
                shift = math.dist([v / 2000 for v in xyz], frame["root_pos"])
                max_shift = max(max_shift, shift)
                if not postprocessed and shift > 0.00044:
                    raise ValueError(f"{path.name} changed pelvis translation")
        excursion[name] = 0.0
        for tick, frame in enumerate(frames):
            q = struct.unpack_from("<4h", raw, offset)
            offset += 8
            if tick == 0:
                first = q
            excursion[name] = max(excursion[name], angle_degrees(first, q))
            error = angle_degrees(frame["rotations"][name], q)
            if not postprocessed and error > 0.01:
                raise ValueError(f"{path.name} changed {name} at {tick} by {error:.4f} degrees")
            largest = max(largest, error)
    arm = max(v for k, v in excursion.items() if k.startswith(("upperarm", "lowerarm")))
    leg = max(v for k, v in excursion.items() if k.startswith(("thigh", "calf")))
    if min(arm, leg) < 1.0:
        raise ValueError(f"Insufficient movement in {path.name} (arm {arm}, leg {leg})")
    return largest, arm, leg, max_shift


def run_cli(cli, *arguments):
    result = subprocess.run([cli, *arguments, "--format", "json"], capture_output=True)
    if result.returncode or not json.loads(result.stdout)["ok"]:
        raise ValueError(f"{arguments[0]} failed: {result.stdout[:800]} {result.stderr[:300]}")


def test_motion(cli, path):
    source = sample(path)
    frames = source["frames"]
    pose = path.with_suffix(".json")
    pose.write_text(json.dumps(source, allow_nan=False), encoding="utf-8")
    clip = be.BclipData(path.stem, FPS, len(frames), round(1000 * (len(frames) - 1) / FPS))
    for name, bone_id in IDS.items():
        xyz = [f["root_pos"] for f in frames] if name == "pelvis" else None
        clip.tracks.append(be.BclipBoneTrack(bone_id, xyz, [f["rotations"][name] for f in frames]))
    python_out = be.write_bclip(clip, path.with_suffix(".python.bclip"))
    rust_out = path.with_suffix(".rust.bclip")
    default_out = path.with_suffix(".default.bclip")
    mapping = [arg for key, name in MAP.items() for arg in ("--map-joint", f"{key}={name}")]
    chains = [arg for chain in CHAINS for arg in ("--require-chain", chain)]
    # Test transport separately from intentional changes made by ROM limits and foot IK.
    args = ["import-motion", pose, "--scale", "1", *mapping, *chains]
    run_cli(cli, *args, "--out", rust_out, "--no-rom-clamp", "--no-skate-fix")
    run_cli(cli, *args, "--out", default_out)
    error = max(readback(out, frames)[0] for out in (python_out, rust_out))
    _, arm, leg, shift = readback(default_out, frames, postprocessed=True)
    for out in (python_out, rust_out, default_out):
        run_cli(cli, "inspect-clip", out, "--time", str((len(frames) - 1) / (2 * FPS)))

    if path.stem == MOTIONS[0]:
        # A checksum-valid clip with all rotations frozen must fail even in postprocessed mode.
        for track in clip.tracks:
            track.rotations = [track.rotations[0]] * len(frames)
        frozen = be.write_bclip(clip, path.with_suffix(".frozen.bclip"))
        try:
            readback(frozen, frames, postprocessed=True)
        except ValueError as exc:
            if "Insufficient movement" not in str(exc):
                raise
        else:
            raise AssertionError("Frozen control unexpectedly passed")
    print(f"{path.stem}: {len(frames)} frames, default arm {arm:.2f}, leg {leg:.2f}, "
          f"max transport error {error:.5f} deg, default pelvis displacement {shift * 1000:.3f} mm")
    return len(frames)


def main():
    if not bpy.app.background:
        raise RuntimeError("Run only in background mode with factory startup")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--cli", required=True, type=Path)
    args = parser.parse_args(sys.argv[sys.argv.index("--") + 1:])
    if args.archive.stat().st_size != 2224141 or hashlib.sha256(args.archive.read_bytes()).hexdigest() != DIGEST:
        raise ValueError("Expected the exact KinemIQ v1.0 CC0 GLB archive")
    with zipfile.ZipFile(args.archive) as archive, tempfile.TemporaryDirectory(dir=args.archive.parent) as tmp:
        if b"LICENCE - CC0 1.0" not in archive.read("README.txt"):
            raise ValueError("Expected the CC0 notice")
        total = 0
        for name in MOTIONS:
            path = Path(tmp) / f"{name}.glb"
            path.write_bytes(archive.read("GLB/" + path.name))
            total += test_motion(args.cli.resolve(), path)
    print(f"Verified {len(MOTIONS)} motions, {len(MAP)} bones, {total} frames per encoder")


if __name__ == "__main__":
    main()
