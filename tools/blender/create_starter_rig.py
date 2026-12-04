#!/usr/bin/env python3
"""
Standalone Blender Python script to generate a starter `rage9_biped_v1` rig.

Usage (headless):
    blender --background --python tools/blender/create_starter_rig.py -- --out starter_rig.blend

Also runnable directly inside Blender's Text Editor (creates the rig in the
current scene without saving unless `--out <path>` is passed).

Produces:
- Metric scene (`scale_length = 1.0`, `30 fps`, `-Y` forward, `+Z` up)
- `rage9_biped_v1` armature with all 22 canonical bones and exact
  `docs/BLENDER_RIG_SPEC.md` hierarchy
- `backlot_role = "initiator"` and default Backlot rig custom properties
- Pre-wired example sockets:
  - Point: `SOCKET_chest_center` (parented to `SKEL_Spine3`)
  - Corridor: `SOCKET_oral_cavity` (parented to `SKEL_Head`)
  - Chain: `SOCKET_pelvic_probe` (parented to `SKEL_Pelvis`)
"""

from __future__ import annotations

import argparse
import sys
from pathlib import Path
from typing import Dict, List, Optional, Tuple

try:
    import bpy  # type: ignore
    from mathutils import Matrix, Vector  # type: ignore
except ImportError:
    bpy = None  # type: ignore
    Matrix = None  # type: ignore
    Vector = None  # type: ignore

HAS_BPY = bpy is not None

# (bone_name, parent_name, head_xyz, tail_xyz, use_connect)
# Coordinate frame: Z-up right-handed, -Y forward, +X character left, -X character right, 1.0 m scale.
RAGE9_BIPED_V1_SPEC: Tuple[
    Tuple[str, Optional[str], Tuple[float, float, float], Tuple[float, float, float], bool],
    ...,
] = (
    ("SKEL_ROOT", None, (0.0, 0.0, 0.0), (0.0, -0.20, 0.0), False),
    ("SKEL_Pelvis", "SKEL_ROOT", (0.0, 0.0, 0.95), (0.0, 0.0, 1.07), False),
    ("SKEL_Spine0", "SKEL_Pelvis", (0.0, 0.0, 1.07), (0.0, 0.0, 1.18), True),
    ("SKEL_Spine1", "SKEL_Spine0", (0.0, 0.0, 1.18), (0.0, 0.0, 1.29), True),
    ("SKEL_Spine2", "SKEL_Spine1", (0.0, 0.0, 1.29), (0.0, 0.0, 1.40), True),
    ("SKEL_Spine3", "SKEL_Spine2", (0.0, 0.0, 1.40), (0.0, 0.0, 1.52), True),
    ("SKEL_Neck_1", "SKEL_Spine3", (0.0, 0.0, 1.52), (0.0, -0.01, 1.61), True),
    ("SKEL_Head", "SKEL_Neck_1", (0.0, -0.01, 1.61), (0.0, -0.02, 1.78), True),
    ("SKEL_L_Clavicle", "SKEL_Spine3", (0.04, 0.0, 1.48), (0.18, 0.0, 1.47), False),
    ("SKEL_L_UpperArm", "SKEL_L_Clavicle", (0.18, 0.0, 1.47), (0.44, 0.0, 1.43), True),
    ("SKEL_L_Forearm", "SKEL_L_UpperArm", (0.44, 0.0, 1.43), (0.68, -0.02, 1.40), True),
    ("SKEL_L_Hand", "SKEL_L_Forearm", (0.68, -0.02, 1.40), (0.80, -0.02, 1.39), True),
    ("SKEL_R_Clavicle", "SKEL_Spine3", (-0.04, 0.0, 1.48), (-0.18, 0.0, 1.47), False),
    ("SKEL_R_UpperArm", "SKEL_R_Clavicle", (-0.18, 0.0, 1.47), (-0.44, 0.0, 1.43), True),
    ("SKEL_R_Forearm", "SKEL_R_UpperArm", (-0.44, 0.0, 1.43), (-0.68, -0.02, 1.40), True),
    ("SKEL_R_Hand", "SKEL_R_Forearm", (-0.68, -0.02, 1.40), (-0.80, -0.02, 1.39), True),
    ("SKEL_L_Thigh", "SKEL_Pelvis", (0.10, 0.0, 0.93), (0.10, -0.01, 0.50), False),
    ("SKEL_L_Calf", "SKEL_L_Thigh", (0.10, -0.01, 0.50), (0.10, 0.01, 0.08), True),
    ("SKEL_L_Foot", "SKEL_L_Calf", (0.10, 0.01, 0.08), (0.10, -0.14, 0.02), True),
    ("SKEL_R_Thigh", "SKEL_Pelvis", (-0.10, 0.0, 0.93), (-0.10, -0.01, 0.50), False),
    ("SKEL_R_Calf", "SKEL_R_Thigh", (-0.10, -0.01, 0.50), (-0.10, 0.01, 0.08), True),
    ("SKEL_R_Foot", "SKEL_R_Calf", (-0.10, 0.01, 0.08), (-0.10, -0.14, 0.02), True),
)


def _create_socket_empty(
    scene: object,
    arm_obj: object,
    name: str,
    parent_bone: str,
    world_pos: Tuple[float, float, float],
    kind: str,
    proxy_part: str,
    extra_props: Optional[Dict[str, object]] = None,
) -> object:
    """Create a pre-wired `SOCKET_*` Empty parented to `parent_bone` on `arm_obj`."""
    empty_obj = bpy.data.objects.new(name, None)
    empty_obj.empty_display_type = "ARROWS"
    empty_obj.empty_display_size = 0.06
    scene.collection.objects.link(empty_obj)

    empty_obj.parent = arm_obj
    empty_obj.parent_type = "BONE"
    empty_obj.parent_bone = parent_bone
    empty_obj.matrix_parent_inverse = Matrix.Identity(4)
    # Position in world space with clean canonical identity rotation (matching BACKLOT_OT_add_socket)
    # so the socket does not inherit Edit-Mode bone roll.
    bpy.context.view_layer.update()
    empty_obj.matrix_world = Matrix.Translation(Vector(world_pos))

    empty_obj["backlot_parent_bone"] = parent_bone
    empty_obj["backlot_target_role"] = "initiator"
    empty_obj["backlot_proxy_part"] = proxy_part
    if kind != "point":
        empty_obj["backlot_socket_kind"] = kind
    if extra_props:
        for key, val in extra_props.items():
            empty_obj[key] = val
    return empty_obj


def build_starter_rig() -> object:
    """Build the canonical `rage9_biped_v1` armature, scene settings, and example sockets."""
    if not HAS_BPY:
        raise RuntimeError("build_starter_rig() must be run inside Blender (bpy unavailable)")

    scene = bpy.context.scene
    scene.unit_settings.system = "METRIC"
    scene.unit_settings.scale_length = 1.0
    scene.render.fps = 30
    scene.render.fps_base = 1.0

    # Clear default Cube/Camera/Light only if starting from a fresh template or keep clean.
    arm_data = bpy.data.armatures.new("rage9_biped_v1")
    arm_data.display_type = "OCTAHEDRAL"
    arm_obj = bpy.data.objects.new("rage9_biped_v1", arm_data)
    scene.collection.objects.link(arm_obj)

    bpy.context.view_layer.objects.active = arm_obj
    arm_obj.select_set(True)

    bpy.ops.object.mode_set(mode="EDIT")
    edit_bones = arm_data.edit_bones
    created: Dict[str, object] = {}
    for bone_name, parent_name, head, tail, use_connect in RAGE9_BIPED_V1_SPEC:
        eb = edit_bones.new(bone_name)
        eb.head = head
        eb.tail = tail
        if parent_name is not None:
            eb.parent = created[parent_name]
            eb.use_connect = use_connect
        created[bone_name] = eb
    bpy.ops.object.mode_set(mode="OBJECT")

    # Authoring custom properties required by backlot_export.py
    arm_obj["backlot_role"] = "initiator"
    arm_obj["backlot_anim_dict"] = "backlot@starter@rig"
    arm_obj["backlot_bone_mask"] = "full_body_locomotion"
    arm_obj["backlot_allow_pelvis_comp"] = True
    arm_obj["backlot_max_knee_flex_deg"] = 48.0
    arm_obj["backlot_rig_profile"] = "rage9_biped_v1"

    for pbone in arm_obj.pose.bones:
        pbone.rotation_mode = "QUATERNION"

    # Pre-wired example sockets: Point, Corridor, and Chain
    _create_socket_empty(
        scene=scene,
        arm_obj=arm_obj,
        name="SOCKET_chest_center",
        parent_bone="SKEL_Spine3",
        world_pos=(0.0, -0.11, 1.44),
        kind="point",
        proxy_part="chest",
    )
    _create_socket_empty(
        scene=scene,
        arm_obj=arm_obj,
        name="SOCKET_oral_cavity",
        parent_bone="SKEL_Head",
        world_pos=(0.0, -0.10, 1.65),
        kind="corridor",
        proxy_part="head",
        extra_props={
            "entry_radius_m": 0.025,
            "min_depth_m": 0.02,
            "max_depth_m": 0.14,
            "curve_bend_deg": [15.0, 0.0],
        },
    )
    _create_socket_empty(
        scene=scene,
        arm_obj=arm_obj,
        name="SOCKET_pelvic_probe",
        parent_bone="SKEL_Pelvis",
        world_pos=(0.0, -0.10, 0.96),
        kind="chain",
        proxy_part="pelvis",
        extra_props={
            "chain_bones": ["SKEL_Pelvis", "SKEL_Spine0", "SKEL_Spine1"],
            "segment_radii_m": [0.035, 0.030, 0.025],
            "max_bend_per_joint_deg": 25.0,
        },
    )

    bpy.context.view_layer.objects.active = arm_obj
    return arm_obj


def _parse_blender_args(argv: List[str]) -> argparse.Namespace:
    if "--" in argv:
        script_args = argv[argv.index("--") + 1 :]
    else:
        script_args = []
    parser = argparse.ArgumentParser(description="Create starter rage9_biped_v1 Blender rig")
    parser.add_argument("--out", type=Path, default=None, help="Output .blend file path")
    return parser.parse_args(script_args)


def main(argv: Optional[List[str]] = None) -> int:
    if not HAS_BPY:
        print(
            "[create_starter_rig] bpy is not available; run via `blender --background --python "
            "tools/blender/create_starter_rig.py -- --out starter_rig.blend`.",
            file=sys.stderr,
        )
        return 1

    args = _parse_blender_args(sys.argv if argv is None else argv)
    arm_obj = build_starter_rig()
    print(f"[create_starter_rig] built {arm_obj.name} ({len(arm_obj.data.bones)} bones, 30 fps, 1.0 m)")

    if args.out is not None:
        out_path = args.out.resolve()
        out_path.parent.mkdir(parents=True, exist_ok=True)
        bpy.ops.wm.save_as_mainfile(filepath=str(out_path))
        print(f"[create_starter_rig] saved {out_path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
