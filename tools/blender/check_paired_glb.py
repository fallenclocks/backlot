"""Run with Blender --background --factory-startup --python-exit-code 1 --python tools/blender/check_paired_glb.py."""
import json
import struct
import sys
import tempfile
from pathlib import Path

import bpy

sys.path.insert(0, str(Path(__file__).resolve().parent))
import backlot_export as be


def make_glb():
    """Two original skeletons, two shared takes, opposite root motion."""
    binary = bytearray()
    doc = {
        "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": []}],
        "nodes": [], "skins": [], "bufferViews": [], "accessors": [], "animations": [],
    }

    def accessor(kind, count, vals, **extra):
        blob = struct.pack(f"<{len(vals)}f", *vals)
        index = len(doc["accessors"])
        doc["bufferViews"].append({"buffer": 0, "byteOffset": len(binary), "byteLength": len(blob)})
        binary.extend(blob)
        doc["accessors"].append(dict(bufferView=index, componentType=5126, count=count, type=kind, **extra))
        return index

    times = accessor("SCALAR", 2, [0, 1], min=[0], max=[1])
    roots = []
    for actor, x in (("West", -1), ("East", 2)):
        base = len(doc["nodes"])
        doc["scenes"][0]["nodes"].append(base)
        doc["nodes"].append({"name": actor, "translation": [x, 0, 0], "children": [base+1]})
        joints = []
        for name in be.REQUIRED_BIPED_BONES:
            joint = len(doc["nodes"])
            joints.append(joint)
            if name != "SKEL_ROOT":
                doc["nodes"][joint-1]["children"] = [joint]
            doc["nodes"].append({"name": name, "translation": [0, 0.1, 0]})
        roots.append(joints[0])
        doc["skins"].append({"name": actor, "joints": joints, "skeleton": base})

    for take, distance in (("Idle", 0), ("Step", 0.25)):
        animation = {"name": take, "samplers": [], "channels": []}
        for idx, root in enumerate(roots):
            values = accessor("VEC3", 2, [0, 0.1, 0, distance * (1 - 2 * idx), 0.1, 0])
            animation["samplers"].append({"input": times, "output": values})
            animation["channels"].append({"sampler": idx, "target": {"node": root, "path": "translation"}})
        doc["animations"].append(animation)
    doc["buffers"] = [{"byteLength": len(binary)}]
    header = json.dumps(doc).encode()
    header += b" " * (-len(header) % 4)
    return (struct.pack("<4sIII4s", b"glTF", 2, 28 + len(header) + len(binary), len(header), b"JSON")
            + header + struct.pack("<II", len(binary), 0x004E4942) + binary)


def main():
    assert bpy.app.background, "Run in background with factory settings"
    bpy.utils.register_class(be.BACKLOT_OT_quick_pack_from_fbx)
    props = bpy.ops.backlot.quick_pack_from_fbx.get_rna_type().properties.keys()
    assert {"glb_initiator", "glb_target", "glb_take", "filepath"}.issubset(props), props
    scene = bpy.context.scene
    scene.render.fps = 30
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / "pair.glb"
        path.write_bytes(make_glb())
        before = set(scene.objects)
        bpy.ops.import_scene.gltf(filepath=str(path))
        arms = [obj for obj in scene.objects if obj not in before and obj.type == "ARMATURE"]

        def export(order, take, folder):
            data = be._paired_quick_pack(scene, order, "West", "East", take, "pair", "backlot.pair")
            out = Path(directory) / folder
            be.write_export_bundle(data, out)
            roots = data.paired_take["initial_roots"]
            assert abs(roots["target"]["offset_world_m"][0] - 3) < 1e-5, roots
            for role, sign in (("initiator", 1), ("target", -1)):
                clip = data.nodes[0].bclips[role]
                assert clip.frame_count == 31
                assert clip.root_motion[0] == (0, 0, 0, 0)
                dx = sum(frame[0] for frame in clip.root_motion)
                assert abs(dx - sign * (0.25 if take == "Step" else 0)) < 1e-5, dx
            return {f.name: f.read_bytes() for f in out.rglob("*") if f.is_file()}

        first = export(arms, "Step", "forward")
        export(arms, "Idle", "idle")
        assert first == export(reversed(arms), "Step", "reverse")
        for names in (("West", "West", "Step"), ("West", "East", "Unknown"), ("West", "Missing", "Step")):
            try:
                be._select_paired_take(arms, *names)
            except ValueError:
                continue
            raise AssertionError(names)
    print("Paired GLB test passed")


if __name__ == "__main__":
    main()
