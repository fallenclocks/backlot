"""Reusable multi-angle OpenGL MP4 renderer + biomechanical/clearance QA analyzer for Backlot Blender scenes."""

from __future__ import annotations

import json
import math
import os
from typing import Any, Dict, List, Optional, Tuple

import bpy
import mathutils


def _orthonormal_rot(mat4: mathutils.Matrix) -> mathutils.Matrix:
    m3 = mat4.to_3x3()
    x = m3.col[0].normalized()
    y = m3.col[1].normalized()
    z = x.cross(y).normalized()
    y = z.cross(x).normalized()
    return mathutils.Matrix((
        (x.x, y.x, z.x),
        (x.y, y.y, z.y),
        (x.z, y.z, z.z),
    ))


def _find_bone(arm_obj: bpy.types.Object, patterns: Tuple[str, ...]) -> Optional[bpy.types.PoseBone]:
    low_map = [(pb.name.lower(), pb) for pb in arm_obj.pose.bones]
    for pat in patterns:
        p = pat.lower()
        for name_low, pb in low_map:
            if p in name_low:
                return pb
    return None


def _actor_world_bbox(scene: bpy.types.Scene, arm_objs: List[bpy.types.Object], sample_frames: List[int]) -> Tuple[mathutils.Vector, mathutils.Vector]:
    deps = bpy.context.evaluated_depsgraph_get()
    lo = mathutils.Vector((1e9, 1e9, 1e9))
    hi = mathutils.Vector((-1e9, -1e9, -1e9))
    mesh_objs = [o for o in scene.objects if o.type == 'MESH' and (o.parent in arm_objs or o.parent is not None)]
    if not mesh_objs:
        mesh_objs = [o for o in scene.objects if o.type == 'MESH']
    for f in sample_frames:
        scene.frame_set(f)
        deps.update()
        for obj in mesh_objs:
            ev = obj.evaluated_get(deps)
            for corner in ev.bound_box:
                pw = ev.matrix_world @ mathutils.Vector(corner)
                lo.x = min(lo.x, pw.x); lo.y = min(lo.y, pw.y); lo.z = min(lo.z, pw.z)
                hi.x = max(hi.x, pw.x); hi.y = max(hi.y, pw.y); hi.z = max(hi.z, pw.z)
    if lo.x > hi.x:
        return mathutils.Vector((-0.5, -0.5, 0.0)), mathutils.Vector((0.5, 0.5, 1.8))
    return lo, hi


def _detect_props(scene: bpy.types.Scene, arm_objs: List[bpy.types.Object]) -> List[bpy.types.Object]:
    props = []
    for o in scene.objects:
        if o.type == 'MESH' and o.parent in arm_objs and o.parent_type == 'BONE':
            props.append(o)
    return props


def _angle_deg(u: mathutils.Vector, v: mathutils.Vector) -> float:
    if u.length < 1e-6 or v.length < 1e-6:
        return 0.0
    d = max(-1.0, min(1.0, u.normalized().dot(v.normalized())))
    return math.degrees(math.acos(d))


def _quat_angle_deg(q1: mathutils.Quaternion, q2: mathutils.Quaternion) -> float:
    d = abs(q1.normalized().dot(q2.normalized()))
    return math.degrees(2.0 * math.acos(max(-1.0, min(1.0, d))))


def _compute_metrics(
    scene: bpy.types.Scene,
    arm_objs: List[bpy.types.Object],
    props: List[bpy.types.Object],
    frame_start: int,
    frame_end: int,
    fps_src: float,
) -> Dict[str, Any]:
    deps = bpy.context.evaluated_depsgraph_get()
    dt = 1.0 / max(fps_src, 1.0)
    actors_report: Dict[str, Any] = {}

    for arm in arm_objs:
        am = arm.matrix_world
        pb_pelvis = _find_bone(arm, ("pelvis", "hips"))
        pb_head = _find_bone(arm, ("head",))
        pb_l_thigh = _find_bone(arm, ("l thigh", "leftupleg", "l_thigh"))
        pb_l_calf = _find_bone(arm, ("l calf", "leftleg", "l_calf"))
        pb_l_foot = _find_bone(arm, ("l foot", "leftfoot", "l_foot"))
        pb_r_thigh = _find_bone(arm, ("r thigh", "rightupleg", "r_thigh"))
        pb_r_calf = _find_bone(arm, ("r calf", "rightleg", "r_calf"))
        pb_r_foot = _find_bone(arm, ("r foot", "rightfoot", "r_foot"))
        pb_l_uarm = _find_bone(arm, ("l upperarm", "leftarm", "l_upperarm"))
        pb_l_farm = _find_bone(arm, ("l forearm", "leftforearm", "l_forearm"))
        pb_l_hand = _find_bone(arm, ("l hand", "lefthand", "l_hand"))
        pb_r_uarm = _find_bone(arm, ("r upperarm", "rightarm", "r_upperarm"))
        pb_r_farm = _find_bone(arm, ("r forearm", "rightforearm", "r_forearm"))
        pb_r_hand = _find_bone(arm, ("r hand", "righthand", "r_hand"))

        l_knee_angles, r_knee_angles = [], []
        l_elbow_angles, r_elbow_angles = [], []
        l_wrist_bends, r_wrist_bends = [], []
        l_foot_pts, r_foot_pts = [], []
        pelvis_pts, head_pts = [], []
        l_hand_pts, r_hand_pts = [], []
        first_quats: Dict[str, mathutils.Quaternion] = {}
        last_quats: Dict[str, mathutils.Quaternion] = {}

        for f in range(frame_start, frame_end + 1):
            scene.frame_set(f)
            bpy.context.view_layer.update()
            if f == frame_start:
                for pb in arm.pose.bones:
                    first_quats[pb.name] = pb.rotation_quaternion.copy()
            if f == frame_end:
                for pb in arm.pose.bones:
                    last_quats[pb.name] = pb.rotation_quaternion.copy()

            if pb_pelvis:
                pelvis_pts.append((am @ pb_pelvis.head).copy())
            if pb_head:
                head_pts.append((am @ pb_head.head).copy())
            if pb_l_hand:
                l_hand_pts.append((am @ pb_l_hand.head).copy())
            if pb_r_hand:
                r_hand_pts.append((am @ pb_r_hand.head).copy())

            if pb_l_thigh and pb_l_calf and pb_l_foot:
                p0 = am @ pb_l_thigh.head
                p1 = am @ pb_l_calf.head
                p2 = am @ pb_l_foot.head
                l_knee_angles.append(_angle_deg(p1 - p0, p2 - p1))
                l_foot_pts.append(p2.copy())
            if pb_r_thigh and pb_r_calf and pb_r_foot:
                p0 = am @ pb_r_thigh.head
                p1 = am @ pb_r_calf.head
                p2 = am @ pb_r_foot.head
                r_knee_angles.append(_angle_deg(p1 - p0, p2 - p1))
                r_foot_pts.append(p2.copy())
            if pb_l_uarm and pb_l_farm and pb_l_hand:
                p0 = am @ pb_l_uarm.head
                p1 = am @ pb_l_farm.head
                p2 = am @ pb_l_hand.head
                l_elbow_angles.append(_angle_deg(p1 - p0, p2 - p1))
                hx = _orthonormal_rot(am @ pb_l_hand.matrix).col[0]
                l_wrist_bends.append(_angle_deg(p2 - p1, hx))
            if pb_r_uarm and pb_r_farm and pb_r_hand:
                p0 = am @ pb_r_uarm.head
                p1 = am @ pb_r_farm.head
                p2 = am @ pb_r_hand.head
                r_elbow_angles.append(_angle_deg(p1 - p0, p2 - p1))
                hx = _orthonormal_rot(am @ pb_r_hand.matrix).col[0]
                r_wrist_bends.append(_angle_deg(p2 - p1, hx))

        def _range_vel(angles: List[float]) -> Dict[str, float]:
            if not angles:
                return {}
            vels = [abs(angles[i] - angles[i - 1]) / dt for i in range(1, len(angles))]
            return {
                "min_deg": round(min(angles), 1),
                "max_deg": round(max(angles), 1),
                "span_deg": round(max(angles) - min(angles), 1),
                "max_vel_deg_s": round(max(vels) if vels else 0.0, 1),
            }

        def _foot_stats(pts: List[mathutils.Vector]) -> Dict[str, float]:
            if not pts:
                return {}
            zs = [p.z for p in pts]
            min_z = min(zs)
            # Horizontal speed when near lowest vertical elevation (+15mm)
            skate_mm_s = 0.0
            for i in range(1, len(pts)):
                if pts[i].z <= min_z + 0.015 and pts[i - 1].z <= min_z + 0.015:
                    dxy = math.hypot(pts[i].x - pts[i - 1].x, pts[i].y - pts[i - 1].y)
                    skate_mm_s = max(skate_mm_s, (dxy / dt) * 1000.0)
            return {
                "min_z_m": round(min_z, 4),
                "max_z_m": round(max(zs), 4),
                "planted_skate_mm_s": round(skate_mm_s, 1),
            }

        def _disp_mm(pts: List[mathutils.Vector]) -> float:
            if not pts:
                return 0.0
            c = sum(pts, mathutils.Vector((0, 0, 0))) / len(pts)
            return round(max((p - c).length for p in pts) * 2000.0, 1)

        max_seam_deg = 0.0
        worst_seam_bone = ""
        for bname, q0 in first_quats.items():
            q1 = last_quats.get(bname)
            if q1 is not None:
                d = _quat_angle_deg(q0, q1)
                if d > max_seam_deg:
                    max_seam_deg = d
                    worst_seam_bone = bname

        actors_report[arm.name] = {
            "pelvis_z_range_m": [round(min(p.z for p in pelvis_pts), 4), round(max(p.z for p in pelvis_pts), 4)] if pelvis_pts else [],
            "pelvis_motion_span_mm": _disp_mm(pelvis_pts),
            "head_motion_span_mm": _disp_mm(head_pts),
            "l_hand_motion_span_mm": _disp_mm(l_hand_pts),
            "r_hand_motion_span_mm": _disp_mm(r_hand_pts),
            "l_knee": _range_vel(l_knee_angles),
            "r_knee": _range_vel(r_knee_angles),
            "l_elbow": _range_vel(l_elbow_angles),
            "r_elbow": _range_vel(r_elbow_angles),
            "l_wrist_bend_max_deg": round(max(l_wrist_bends), 1) if l_wrist_bends else 0.0,
            "r_wrist_bend_max_deg": round(max(r_wrist_bends), 1) if r_wrist_bends else 0.0,
            "l_foot": _foot_stats(l_foot_pts),
            "r_foot": _foot_stats(r_foot_pts),
            "loop_seam_max_deg": round(max_seam_deg, 2),
            "loop_seam_worst_bone": worst_seam_bone,
        }

    # Prop-to-partner-head & prop-to-hand geometry checks
    props_report: Dict[str, Any] = {}
    sample_frames = list(range(frame_start, frame_end + 1, max(1, (frame_end - frame_start) // 30)))
    if frame_end not in sample_frames:
        sample_frames.append(frame_end)

    for prop in props:
        owner_arm = prop.parent
        partner_arms = [a for a in arm_objs if a != owner_arm]
        partner_meshes = [o for o in scene.objects if o.type == 'MESH' and o.parent in partner_arms]
        prop_verts_local = [v.co.copy() for v in prop.data.vertices]
        local_zs = [v.z for v in prop_verts_local] if prop_verts_local else [0.0]
        tip_local = mathutils.Vector((0.0, 0.0, max(local_zs)))
        base_local = mathutils.Vector((0.0, 0.0, min(local_zs)))

        tip_positions = []
        min_partner_head_mm = 9999.0
        min_nose_approx_mm = 9999.0
        min_nose_frame = -1

        for f in sample_frames:
            scene.frame_set(f)
            deps.update()
            pm = prop.matrix_world
            tip_w = pm @ tip_local
            base_w = pm @ base_local
            tip_positions.append(tip_w.copy())
            for p_arm in partner_arms:
                pb_head = _find_bone(p_arm, ("head",))
                if not pb_head:
                    continue
                head_w = p_arm.matrix_world @ pb_head.head
                d_head = (tip_w - head_w).length * 1000.0
                min_partner_head_mm = min(min_partner_head_mm, d_head)
                # Locate forward-most nose vertex on partner face mesh (midline above mouth)
                for pm_obj in partner_meshes:
                    if pm_obj.parent != p_arm:
                        continue
                    ev = pm_obj.evaluated_get(deps)
                    me = ev.to_mesh()
                    # Midline vertices near upper face: z in [head_w.z + 0.11, head_w.z + 0.16]
                    face_dir = (owner_arm.location - p_arm.location)
                    face_dir.z = 0.0
                    if face_dir.length > 1e-4:
                        face_dir.normalize()
                    else:
                        face_dir = mathutils.Vector((0, 1, 0))
                    nose_pt = None
                    best_proj = -1e9
                    for v in me.vertices:
                        pw = ev.matrix_world @ v.co
                        if head_w.z + 0.115 <= pw.z <= head_w.z + 0.155:
                            lateral = abs((pw - head_w).cross(face_dir).z)
                            if lateral < 0.015:
                                proj = (pw - head_w).dot(face_dir)
                                if proj > best_proj:
                                    best_proj = proj
                                    nose_pt = pw.copy()
                    ev.to_mesh_clear()
                    if nose_pt is not None:
                        for lv in prop_verts_local:
                            d = ((pm @ lv) - nose_pt).length * 1000.0
                            if d < min_nose_approx_mm:
                                min_nose_approx_mm = d
                                min_nose_frame = f

        tip_span_mm = 0.0
        if tip_positions:
            c = sum(tip_positions, mathutils.Vector((0, 0, 0))) / len(tip_positions)
            tip_span_mm = round(max((p - c).length for p in tip_positions) * 2000.0, 1)

        props_report[prop.name] = {
            "parent_arm": owner_arm.name if owner_arm else None,
            "parent_bone": prop.parent_bone,
            "tip_motion_span_mm": tip_span_mm,
            "min_dist_to_partner_head_origin_mm": round(min_partner_head_mm, 1) if min_partner_head_mm < 9000 else None,
            "min_nose_clearance_mm": round(min_nose_approx_mm, 1) if min_nose_approx_mm < 9000 else None,
            "min_nose_clearance_frame": min_nose_frame if min_nose_frame >= 0 else None,
        }

    return {"actors": actors_report, "props": props_report}


def _place_camera(cam_obj: bpy.types.Object, pos: mathutils.Vector, target: mathutils.Vector, lens: float) -> None:
    cam_obj.data.lens = lens
    cam_obj.location = pos
    direction = (target - pos)
    if direction.length < 1e-5:
        direction = mathutils.Vector((0.0, 1.0, 0.0))
    cam_obj.rotation_euler = direction.to_track_quat('-Z', 'Y').to_euler()


def run_visual_qa(
    scene_name: Optional[str] = None,
    out_dir: str = "",
    frame_start: Optional[int] = None,
    frame_end: Optional[int] = None,
    frame_step: int = 4,
    fps_out: int = 15,
    res: Tuple[int, int] = (640, 480),
    angles: Tuple[str, ...] = ("wide_3q", "side_profile", "front_3q", "contact_closeup"),
) -> Dict[str, Any]:
    """Render multi-angle OpenGL H.264 MP4 clips and export biomechanical/clearance qa_metrics.json."""
    scene = bpy.data.scenes.get(scene_name) if scene_name else bpy.context.scene
    if scene is None:
        raise ValueError(f"Scene `{scene_name}` not found")
    bpy.context.window.scene = scene

    if not out_dir:
        out_dir = os.path.join(bpy.app.tempdir, "backlot_visual_qa")
    os.makedirs(out_dir, exist_ok=True)

    f_start = frame_start if frame_start is not None else int(scene.frame_start)
    f_end = frame_end if frame_end is not None else int(scene.frame_end)
    fps_src = float(scene.render.fps)

    arm_objs = [o for o in scene.objects if o.type == 'ARMATURE' and not o.hide_viewport]
    props = _detect_props(scene, arm_objs)

    # Save previous scene & viewport state so we always restore cleanly
    prev_cam = scene.camera
    prev_f_cur = scene.frame_current
    prev_f_start, prev_f_end, prev_f_step = scene.frame_start, scene.frame_end, scene.frame_step
    r = scene.render
    prev_res = (r.resolution_x, r.resolution_y, r.resolution_percentage)
    prev_fps = r.fps
    prev_filepath = r.filepath
    prev_media_type = getattr(r.image_settings, "media_type", None)
    prev_file_format = r.image_settings.file_format

    # Auto-frame scene actors & focal contact zone
    mid_f = (f_start + f_end) // 2
    lo, hi = _actor_world_bbox(scene, arm_objs, [f_start, mid_f, f_end])
    center = (lo + hi) * 0.5
    ext = hi - lo
    span = max(ext.x, ext.y, ext.z, 1.0)

    # Determine primary horizontal facing axis (between actors if paired, else -Y)
    if len(arm_objs) >= 2:
        fwd = arm_objs[1].location - arm_objs[0].location
        fwd.z = 0.0
        fwd = fwd.normalized() if fwd.length > 1e-4 else mathutils.Vector((0.0, -1.0, 0.0))
    else:
        fwd = mathutils.Vector((0.0, -1.0, 0.0))
    right = fwd.cross(mathutils.Vector((0.0, 0.0, 1.0))).normalized()  # actor0's right = -X when fwd=-Y

    # Determine contact close-up focal point (prop tip/center or midpoint between actor heads/hands)
    scene.frame_set(mid_f)
    bpy.context.view_layer.update()
    if props:
        contact_center = props[0].matrix_world.translation.copy()
        if len(arm_objs) >= 2:
            pb_h = _find_bone(arm_objs[1], ("head",))
            if pb_h:
                contact_center = contact_center.lerp(arm_objs[1].matrix_world @ pb_h.head + mathutils.Vector((0, 0, 0.09)), 0.45)
    else:
        contact_center = center + mathutils.Vector((0.0, 0.0, ext.z * 0.15))

    cam_specs: Dict[str, Tuple[mathutils.Vector, mathutils.Vector, float]] = {
        "wide_3q": (
            center + right * (span * 1.55) - fwd * (span * 0.90) + mathutils.Vector((0.0, 0.0, ext.z * 0.12)),
            center,
            35.0,
        ),
        "side_profile": (
            center + right * (span * 1.85) + mathutils.Vector((0.0, 0.0, 0.0)),
            center,
            40.0,
        ),
        "front_3q": (
            center - right * (span * 1.45) + fwd * (span * 0.95) + mathutils.Vector((0.0, 0.0, ext.z * 0.16)),
            center + mathutils.Vector((0.0, 0.0, ext.z * 0.02)),
            35.0,
        ),
        "contact_closeup": (
            contact_center + right * 0.72 - fwd * 0.14 + mathutils.Vector((0.0, 0.0, 0.05)),
            contact_center,
            68.0,
        ),
    }

    cam_obj = scene.objects.get("Backlot_VisualQA_Cam")
    if cam_obj is None:
        cam_data = bpy.data.cameras.new("Backlot_VisualQA_Cam")
        cam_obj = bpy.data.objects.new("Backlot_VisualQA_Cam", cam_data)
        scene.collection.objects.link(cam_obj)

    metrics = _compute_metrics(scene, arm_objs, props, f_start, f_end, fps_src)

    # Locate 3D viewport area for fast OpenGL MP4 capture
    view_ctx = None
    prev_space_state = None
    for win in bpy.context.window_manager.windows:
        for area in win.screen.areas:
            if area.type == 'VIEW_3D':
                space = area.spaces.active
                reg = next((rg for rg in area.regions if rg.type == 'WINDOW'), None)
                if reg is not None:
                    prev_space_state = (space, space.region_3d.view_perspective, space.shading.type, space.overlay.show_overlays)
                    view_ctx = (win, area, reg, space)
                    break
        if view_ctx:
            break

    videos: Dict[str, str] = {}
    try:
        scene.camera = cam_obj
        scene.frame_start = f_start
        scene.frame_end = f_end
        scene.frame_step = max(1, int(frame_step))
        r.resolution_x, r.resolution_y = int(res[0]), int(res[1])
        r.resolution_percentage = 100
        r.fps = int(fps_out)
        if hasattr(r.image_settings, "media_type"):
            r.image_settings.media_type = 'VIDEO'
        else:
            r.image_settings.file_format = 'FFMPEG'
        r.ffmpeg.format = 'MPEG4'
        r.ffmpeg.codec = 'H264'
        r.ffmpeg.constant_rate_factor = 'MEDIUM'

        for angle in angles:
            if angle not in cam_specs:
                continue
            pos, tgt, lens = cam_specs[angle]
            _place_camera(cam_obj, pos, tgt, lens)
            out_mp4 = os.path.join(out_dir, f"qa_{angle}.mp4")
            r.filepath = out_mp4
            if view_ctx is not None:
                win, area, reg, space = view_ctx
                space.region_3d.view_perspective = 'CAMERA'
                space.shading.type = 'SOLID'
                space.overlay.show_overlays = False
                with bpy.context.temp_override(window=win, area=area, region=reg):
                    bpy.ops.render.opengl(animation=True)
            else:
                bpy.ops.render.render(animation=True)
            if os.path.exists(out_mp4):
                videos[angle] = out_mp4
    finally:
        scene.camera = prev_cam
        scene.frame_start, scene.frame_end, scene.frame_step = prev_f_start, prev_f_end, prev_f_step
        scene.frame_set(prev_f_cur)
        r.resolution_x, r.resolution_y, r.resolution_percentage = prev_res
        r.fps = prev_fps
        r.filepath = prev_filepath
        if prev_media_type is not None and hasattr(r.image_settings, "media_type"):
            r.image_settings.media_type = prev_media_type
        else:
            r.image_settings.file_format = prev_file_format
        if prev_space_state is not None:
            space, persp, shading, overlays = prev_space_state
            space.region_3d.view_perspective = persp
            space.shading.type = shading
            space.overlay.show_overlays = overlays
        bpy.context.view_layer.update()

    report = {
        "scene": scene.name,
        "frames": [f_start, f_end],
        "frame_step": frame_step,
        "fps_out": fps_out,
        "videos": videos,
        "metrics": metrics,
    }
    metrics_path = os.path.join(out_dir, "qa_metrics.json")
    with open(metrics_path, "w", encoding="utf-8") as fh:
        json.dump(report, fh, indent=2)
    report["metrics_path"] = metrics_path
    return report
