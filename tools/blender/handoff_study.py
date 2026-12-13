"""Original handoff blocking study. Run in a fresh, background Blender process.

This measures editable target tracks. Character IK, mesh collision and game playback
are separate gates. Units are meters. The cup origin is the center of its base.
"""
import argparse
import json
import math
import sys
from pathlib import Path

import bpy
from mathutils import Vector

FPS = 30
LAST = 180
TABLE = 0.75
# Frame, x, z, tilt around Y in degrees. Key the prop continuously across ownership.
BEATS = [
    (1, -0.37, 1.12, 0), (22, -0.32, 1.14, 0),
    (52, 0.0, 1.00, 0), (66, 0.02, 1.01, 0),
    (78, 0.06, 1.02, 0), (100, 0.32, 1.10, 0),
    (114, 0.35, 1.13, 24), (126, 0.35, 1.13, 24),
    (136, 0.32, 1.10, 0), (156, 0.20, TABLE, 0),
    (180, 0.20, TABLE, 0),
]
# Stable contact IDs, active windows, local grip goals and world-space rest goals.
GRIPS = {
    "giver.right": (1, 72, (-0.044, 0, 0.055), (-0.44, 0.17, 0.93)),
    "receiver.left": (52, 165, (0, 0.044, 0.066), (0.36, 0.19, 0.82)),
    "receiver.right": (60, 165, (0, -0.044, 0.066), (0.36, -0.19, 0.82)),
}


def smooth(t):
    t = min(1.0, max(0.0, t))
    return t * t * (3 - 2 * t)


def prop_pose(frame):
    for a, b in zip(BEATS, BEATS[1:]):
        if frame <= b[0]:
            t = smooth((frame - a[0]) / (b[0] - a[0]))
            x, z, tilt = (p + (q - p) * t for p, q in zip(a[1:], b[1:]))
            return (x, 0, z), math.radians(tilt)
    raise ValueError(frame)


def shape(name, center, size, color, kind="box"):
    if kind == "sphere":
        bpy.ops.mesh.primitive_uv_sphere_add(segments=24, ring_count=12, radius=0.5)
    elif kind == "cup":
        bpy.ops.mesh.primitive_cylinder_add(vertices=48, radius=0.5, depth=1)
    else:
        bpy.ops.mesh.primitive_cube_add(size=1)
    obj = bpy.context.object
    obj.name, obj.location, obj.scale = name, center, size
    mat = bpy.data.materials.new(name)
    mat.diffuse_color = (*color, 1)
    obj.data.materials.append(mat)
    return obj


def build():
    if not bpy.app.background or bpy.data.filepath:
        raise RuntimeError("Use --background --factory-startup without an input file")
    bpy.ops.wm.read_factory_settings(use_empty=True)
    scene = bpy.context.scene
    scene.name = "Seated cup handoff | contact targets"
    scene.render.fps = FPS
    scene.frame_start, scene.frame_end = 1, LAST
    scene.unit_settings.system = "METRIC"
    for name, frame in [("Offer", 1), ("Receive", 52), ("Shared", 60),
                        ("Release giver", 73), ("Drink", 114),
                        ("Table support", 156), ("Release receiver", 166)]:
        scene.timeline_markers.new(name, frame=frame)

    slate, seat = (0.15, 0.19, 0.24), (0.34, 0.24, 0.18)
    blue, green = (0.07, 0.37, 0.78), (0.05, 0.61, 0.44)
    shape("Table", (0, 0, TABLE - 0.025), (0.68, 0.72, 0.05), slate)
    for x in (-0.30, 0.30):
        for y in (-0.31, 0.31):
            shape("Leg", (x, y, 0.35), (0.045, 0.045, 0.7), slate)
    shape("Seat", (0.61, 0, 0.43), (0.43, 0.46, 0.06), seat)
    shape("Backrest", (0.82, 0, 0.52), (0.04, 0.46, 1.04), seat)
    shape("Standing reference", (-0.56, 0, 0.71), (0.22, 0.38, 1.42), blue)
    shape("Seated reference", (0.61, 0, 0.78), (0.22, 0.36, 0.64), green)
    shape("Giver head", (-0.56, 0, 1.555), (0.23, 0.19, 0.27), blue, "sphere")
    shape("Receiver head", (0.545, 0, 1.235), (0.23, 0.19, 0.27), green, "sphere")
    cup = bpy.data.objects.new("Cup base", None)
    scene.collection.objects.link(cup)
    cup.empty_display_size = 0.05
    shape("Cup proxy", (0, 0, 0.058), (0.088, 0.088, 0.116),
          (0.97, 0.53, 0.12), "cup").parent = cup
    hands = {name: shape(name, rest, (0.035,) * 3,
                         blue if name.startswith("giver") else green, "sphere")
             for name, (_, _, _, rest) in GRIPS.items()}
    for f in range(1, LAST + 1):
        center, tilt = prop_pose(f)
        cup.location, cup.rotation_euler.y = center, tilt
        cup.keyframe_insert("location", frame=f)
        cup.keyframe_insert("rotation_euler", frame=f)
        for name, (start, end, local, rest) in GRIPS.items():
            # Bake independent hand targets so the verifier can catch drift after editing.
            grip = Vector(center) + cup.rotation_euler.to_matrix() @ Vector(local)
            influence = smooth((f - start + 22) / 22) * smooth((end + 15 - f) / 15)
            hands[name].location = Vector(rest).lerp(grip, influence)
            hands[name].keyframe_insert("location", frame=f)
    scene.frame_set(60)
    return scene


def measure(scene):
    peak = 0.0
    shared = 0
    previous = None
    for f in range(1, LAST + 1):
        scene.frame_set(f)
        matrix = scene.objects["Cup base"].matrix_world.copy()
        base = matrix.translation
        if not all(math.isfinite(x) for row in matrix for x in row):
            raise ValueError(f"non-finite cup pose at frame {f}")
        if previous is not None and (base - previous).length > 0.04:
            raise ValueError(f"cup discontinuity at frame {f}")
        previous = base.copy()
        if f >= 156 and ((base - Vector((0.20, 0, TABLE))).length > 0.001
                         or matrix.to_quaternion().angle > 0.001):
            raise ValueError(f"lost table support at frame {f}")
        active = 0
        for name, (start, end, local, _) in GRIPS.items():
            if start <= f <= end:
                active += 1
                error = (matrix @ Vector(local) - scene.objects[name].matrix_world.translation).length
                if not math.isfinite(error) or error > 0.001:
                    raise ValueError(f"{name} grip drift at frame {f}: {error * 1000:.3f} mm")
                peak = max(peak, error)
        if not active and f < 156:
            raise ValueError(f"unsupported cup at frame {f}")
        shared += int(active == 3)
    if shared != 13:
        raise ValueError("expected both receiving grips and one giving grip at frames 60–72")
    scene.frame_set(60)
    return {"scope": "offline-only target tracks", "frames": LAST,
            "shared_frames": shared, "max_grip_error_mm": round(1000 * peak, 6)}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--save", type=Path)
    parser.add_argument("--self-test", action="store_true")
    args = parser.parse_args(sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else [])
    if args.save and (args.save.suffix != ".blend" or args.save.exists()):
        parser.error("--save requires a new .blend path")
    scene = build()
    result = measure(scene)
    if args.self_test:
        for name, f, reason in [("receiver.left", 65, "grip drift"),
                                ("Cup base", 73, "discontinuity"),
                                ("Cup base", 170, "table support")]:
            obj = scene.objects[name]
            scene.frame_set(f)
            saved = obj.location.copy()
            obj.location.z += 0.08 if f == 73 else 0.01
            obj.keyframe_insert("location", frame=f)
            try:
                measure(scene)
            except ValueError as error:
                if reason not in str(error):
                    raise
            else:
                raise AssertionError(f"missed injected {reason}")
            finally:
                obj.location = saved
                obj.keyframe_insert("location", frame=f)
        result = measure(scene)
        result["detected_faults"] = 3
    if args.save:
        status = bpy.ops.wm.save_as_mainfile(filepath=str(args.save.resolve()), copy=True)
        if "FINISHED" not in status or not args.save.is_file():
            raise RuntimeError("Blender did not save the study")
    print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    main()
