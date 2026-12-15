"""Compare a solved GLB's Blender joint centers against an offline audit.

blender --background --factory-startup --python-exit-code 1 --python \
    tools/blender/check_solved_take.py -- --glb take.glb --report full.json --pair 5

This checks world positions, not bone axes (the importer can reorient bones).
"""

import argparse
import json
import math
from pathlib import Path
import struct
import sys

import bpy


# Independent rage9_biped_v1 hierarchy, keyed by the audit's canonical IDs.
BONES = {}
for parent, chain in [
    (None, [(0, "ROOT"), (11816, "Pelvis"), (23553, "Spine0"), (24816, "Spine1"),
            (24817, "Spine2"), (24818, "Spine3"), (39317, "Neck_1"), (31086, "Head")]),
    (24818, [(64729, "L_Clavicle"), (45509, "L_UpperArm"), (61163, "L_Forearm"), (18905, "L_Hand")]),
    (24818, [(10706, "R_Clavicle"), (40269, "R_UpperArm"), (28252, "R_Forearm"), (57005, "R_Hand")]),
    (11816, [(58271, "L_Thigh"), (63931, "L_Calf"), (14201, "L_Foot")]),
    (11816, [(51826, "R_Thigh"), (36864, "R_Calf"), (52301, "R_Foot")]),
]:
    for key, suffix in chain:
        BONES[key] = ("SKEL_" + suffix, BONES[parent][0] if parent is not None else None)
        parent = key


def require(condition, message):
    if not condition:
        raise ValueError(message)


def load_take(path):
    with path.open("rb") as stream:
        magic, version, length, size, kind = struct.unpack("<4sIII4s", stream.read(20))
        require((magic, version, kind) == (b"glTF", 2, b"JSON") and length == path.stat().st_size
                and size < length - 20, "Expected a binary glTF 2 file")
        doc = json.loads(stream.read(size).decode("utf-8"))
    require(len(doc["buffers"]) == 1 and "uri" not in doc["buffers"][0] and not doc.get("images"),
            "Expected a self-contained solved take")
    meta = doc["extras"]["backlot"]
    require(meta["version"] == 1 and len(doc["skins"]) == 2, "Unsupported solved take")
    animation, = doc["animations"]
    joints = [joint for skin in doc["skins"] for joint in skin["joints"]]
    require(len(joints) == len(set(joints)) == 2 * len(BONES), "Missing or shared joints")
    expected = {(joint, channel) for joint in joints for channel in ("translation", "rotation")}
    for channel in animation["channels"]:
        target = channel["target"]
        expected.remove((target["node"], target["path"]))
        sampler = animation["samplers"][channel["sampler"]]
        for field in ("input", "output"):
            require(doc["accessors"][sampler[field]]["count"] == len(meta["ticks"]),
                    "Channel does not cover the take")
    require(not expected, f"Missing animation channels: {expected}")
    return meta


def match_report(meta, report, number):
    require(len(report.get("scenes", [])) == 1, "Expected a full single-scene audit report")
    scene, = report["scenes"]
    require(1 <= number <= len(scene["pairs"]), "Pair number is one-based")
    pair = scene["pairs"][number - 1]
    require(pair.get("keyframes"), "No audit poses. Supply a full --review report, not metrics only")
    for field, value in {
        "pack_id": scene["pack_id"], "scene_id": scene["scene_id"], "pair_number": number,
        "builds": [pair["initiator_build"], pair["target_build"]],
        "stage1_ik": report["stage1_ik_layer"], "passed": pair["passed"],
    }.items():
        require(meta[field] == value, f"Report mismatch for {field}")
    roles = meta["roles"]
    require(len(roles) == len(set(roles)) == 2 and all(isinstance(r, str) and r for r in roles),
            "Expected two named roles")
    ticks, clip, times = (meta[k] for k in ("ticks", "clip_times_sec", "scene_times_sec"))
    fps = meta["fps"]
    require(fps in (30, 60, 120) and len(ticks) == len(clip) == len(times) >= 2,
            "Invalid sample count or fps")
    step = clip[1] - clip[0]
    for i, tick in enumerate(ticks):
        advance = clip[i] - clip[i-1] if i else step
        tolerance = max(1e-6 * step, 2e-7 * abs(clip[i]))
        require(type(tick) is int and tick > 0 and (not i or tick == ticks[i-1] + 1)
                and math.isfinite(clip[i]) and clip[i] > 0 and (not i or clip[i] > clip[i-1])
                and abs(times[i] - tick / fps) < 0.00051
                and (not i or times[i] > times[i-1])
                and advance <= step + tolerance
                and (i == len(ticks)-1 or abs(advance - step) <= tolerance),
                f"Invalid full-rate clock at tick {tick}")
    samples = []
    cast = None
    seen = set()
    for frame in pair["keyframes"]:
        tick = frame.get("tick")
        require(type(tick) is int and tick not in seen, f"Missing or duplicate audit tick: {tick}")
        seen.add(tick)
        t = frame.get("clip_time_sec")
        if t is None or t == 0:
            continue
        i = frame["tick"] - ticks[0]
        require(0 <= i < len(ticks) and abs(t - clip[i]) < 0.00001
                and abs(frame["time_sec"] - times[i]) < 0.00001, "Audit and take clocks differ")
        require(frame.get("poses"), f"Missing audit poses at tick {tick}. Supply a full --review report")
        poses = frame["poses"]
        require(len(poses) == 2 and {p["role"] for p in poses} == set(roles), "Cast mismatch")
        actors = {p["role"]: p["actor"] for p in poses}
        require(actors[roles[0]] != actors[roles[1]] and (cast is None or actors == cast),
                "Duplicate or changing actors")
        cast = actors
        samples.append((times[i] - times[0], frame))
    require({ticks[0], ticks[-1]} <= {f["tick"] for _, f in samples},
            "Audit must include first and final positive clip samples")
    return samples


def import_rigs(path, roles):
    before = set(bpy.data.objects)
    result = bpy.ops.import_scene.gltf(filepath=str(path.resolve()), bone_heuristic="BLENDER",
                                       disable_bone_shape=True)
    require("FINISHED" in result, "glTF import failed")
    objects = set(bpy.data.objects) - before
    armatures = {o for o in objects if o.type == "ARMATURE"}
    meshes = [o for o in objects if o.type == "MESH"]
    require(len(armatures) == len(meshes) == 2, "Expected two armatures and two meshes")
    rigs = {}
    for index, role in enumerate(roles, 1):
        prefix = f"Backlot_{index:02}_"
        mesh, = [o for o in meshes if o.name == (prefix + role).encode("utf-8")[:63].decode("utf-8", "ignore")]
        rig, = [m.object for m in mesh.modifiers if m.type == "ARMATURE"]
        require(rig in armatures and mesh.data.polygons and mesh.vertex_groups
                and all(any(g.weight > 0 for g in v.groups) for v in mesh.data.vertices),
                f"Missing skin for {role}")
        require(rig.animation_data and rig.animation_data.action and len(rig.pose.bones) == len(BONES),
                f"Missing animated rig for {role}")
        action = rig.animation_data.action
        slot = rig.animation_data.action_slot
        curves = {curve.data_path for layer in action.layers for strip in layer.strips
                  if (bag := strip.channelbag(slot)) for curve in bag.fcurves}
        for name, parent_name in BONES.values():
            bone = rig.pose.bones[name]
            for prop in ("location", "rotation_quaternion"):
                require(bone.path_from_id(prop) in curves, f"Missing {role} {name} {prop} keys")
            require((bone.parent.name if bone.parent else None) == parent_name,
                    f"Unexpected parent for {role} {name}")
        rigs[role] = rig
    require(set(rigs.values()) == armatures, "Both roles use the same armature")
    return rigs


def main():
    split = sys.argv.index("--")
    require(bpy.app.background and "--factory-startup" in sys.argv[:split]
            and not bpy.data.filepath and not bpy.data.is_dirty
            and not bpy.data.armatures and not bpy.data.actions,
            "Use a fresh background factory session without a blend file")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--glb", required=True, type=Path)
    parser.add_argument("--report", required=True, type=Path)
    parser.add_argument("--pair", required=True, type=int)
    args = parser.parse_args(sys.argv[split+1:])
    meta = load_take(args.glb)
    with args.report.open(encoding="utf-8") as stream:
        samples = match_report(meta, json.load(stream), args.pair)
    scene = bpy.context.scene
    scene.render.fps = int(meta["fps"])
    scene.render.fps_base = 1
    rigs = import_rigs(args.glb, meta["roles"])
    worst = (-1, "")
    for seconds, frame in samples:
        at = seconds * scene.render.fps
        scene.frame_set(math.floor(at), subframe=at % 1)
        graph = bpy.context.evaluated_depsgraph_get()
        for pose in frame["poses"]:
            role = pose["role"]
            rig = rigs[role].evaluated_get(graph)
            bones = dict(pose["bones"])
            require(len(pose["bones"]) == len(BONES) and bones.keys() == BONES.keys(),
                    f"Incomplete audit skeleton for {role}")
            for key, transform in bones.items():
                name = BONES[key][0]
                actual = rig.matrix_world @ rig.pose.bones[name].head
                delta = math.dist(actual, transform["position"])
                label = f"tick {frame['tick']} / {role} / {name}"
                require(math.isfinite(delta), f"Nonfinite joint at {label}")
                worst = max(worst, (delta, label))
    print(f"Pair {args.pair}: {len(samples)} audit frames, {len(rigs)*len(BONES)} joints each, "
          f"worst position error {worst[0]:.9g} m at {worst[1]}")
    require(worst[0] <= 0.0001, "Imported joint centers diverge by more than 0.1 mm")


if __name__ == "__main__":
    main()
