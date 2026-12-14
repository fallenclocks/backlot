"""Convert a named HKX take to a Backlot BCLP v1 bundle, offline.

Run with ordinary Python, NumPy and SciPy. The command requires a separate,
explicit decoder directory. No Blender installation or game is involved.
"""

import argparse
import hashlib
import json
import math
from pathlib import Path
import re
import subprocess
import sys
import tempfile
from types import SimpleNamespace

import numpy as np
from scipy.spatial.transform import Rotation, Slerp

import backlot_export as be


IDS = be.RAGE9_BIPED_V1_BONE_IDS
PELVIS = "SKEL_Pelvis"
MID = "SKEL_Spine2"
# Root is implicit and stationary. Its source motion goes into the pelvis.
PARENT = {PELVIS: None}
SKYRIM = {
    PELVIS: "NPC Pelvis [Pelv]",
    "SKEL_Spine0": "NPC Spine [Spn0]",
    "SKEL_Spine1": "NPC Spine1 [Spn1]",
    "SKEL_Spine3": "NPC Spine2 [Spn2]",
    "SKEL_Neck_1": "NPC Neck [Neck]",
    "SKEL_Head": "NPC Head [Head]",
}
for chain in (
    "Pelvis Spine0 Spine1 Spine2 Spine3 Neck_1 Head",
    "Spine3 L_Clavicle L_UpperArm L_Forearm L_Hand",
    "Spine3 R_Clavicle R_UpperArm R_Forearm R_Hand",
    "Pelvis L_Thigh L_Calf L_Foot",
    "Pelvis R_Thigh R_Calf R_Foot",
):
    links = chain.split()
    for parent, child in zip(links, links[1:]):
        PARENT["SKEL_" + child] = "SKEL_" + parent
for side in ("L", "R"):
    for bone, short in zip(("Clavicle", "UpperArm", "Forearm", "Hand", "Thigh", "Calf", "Foot"),
                           ("Clv", "Uar", "Lar", "Hnd", "Thg", "Clf", "ft ")):
        SKYRIM[f"SKEL_{side}_{bone}"] = f"NPC {side} {bone} [{side}{short}]"


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def unique_pairs(pairs):
    result = {}
    for key, value in pairs:
        require(isinstance(key, str) and key.strip(), "anonymous joint or track")
        require(key not in result, f"duplicate joint or track {key!r}")
        result[key] = value
    return result


def binding(sk, anim, mapping, blender_suffixes):
    """Match names exactly. Validate topology independently of storage order."""
    require(isinstance(sk.name, str) and sk.name.strip() and sk.name == anim.original_skeleton_name,
            "missing or mismatched skeleton name")
    require(anim.blend_hint == 0, "additive or unknown animation binding")
    require(len(sk.bones) == len(sk.parents) == len(sk.reference_pose), "invalid skeleton lengths")
    require(len(anim.bone_names) == len(anim.tracks) == anim.num_tracks, "invalid track count")
    bones = unique_pairs((name, i) for i, name in enumerate(sk.bones))
    names = anim.bone_names
    if blender_suffixes:
        names = [re.sub(r"^NPC (\w+) \[([^\]]+)\]\.([LR])$", r"NPC \3 \1 [\3\2]", n)
                 for n in names]
    tracks = unique_pairs(zip(names, anim.tracks))
    require(isinstance(mapping, dict) and set(mapping) in (set(PARENT), set(PARENT) - {MID}),
            "map all canonical bones except SKEL_ROOT and optionally SKEL_Spine2")
    targets = unique_pairs((v, k) for k, v in mapping.items())
    for source in targets:
        require(source in bones, f"missing skeleton bone {source!r}")

    # Cameras and props can have independent roots, but the mapped body must
    # be a single tree. Also reject malformed unused branches.
    roots = {}
    for parent in sk.parents:
        require(type(parent) is int and -1 <= parent < len(sk.bones), "invalid parent index")
    for i in range(len(sk.bones)):
        path = set()
        while i not in roots and sk.parents[i] != -1:
            require(i not in path, "cyclic skeleton")
            path.add(i)
            i = sk.parents[i]
        root = roots.get(i, i)
        roots[i] = root
        for j in path:
            roots[j] = root
    require(len({roots[bones[name]] for name in targets}) == 1, "disconnected body roots")

    order = {}
    for target, source in mapping.items():
        index = bones[source]
        parent = PARENT[target]
        if parent == MID and MID not in mapping:
            parent = PARENT[MID]
        ancestor = sk.parents[index]
        while ancestor != -1 and sk.bones[ancestor] not in targets:
            ancestor = sk.parents[ancestor]
        nearest = None if ancestor == -1 else targets[sk.bones[ancestor]]
        sibling = (target == "SKEL_Spine0" and nearest is None and sk.parents[index] != -1
                   and sk.parents[index] == sk.parents[bones[mapping[PELVIS]]])
        require(nearest == parent or sibling, f"disconnected chain at {target}")
        chain = []
        while index != -1 and index not in order:
            chain.append(index)
            index = sk.parents[index]
        for index in reversed(chain):
            name = sk.bones[index]
            require(name in tracks, f"missing motion track {name!r}")
            order[index] = tracks[name]
    return bones, order


def clock(anim, fps):
    n, step, duration = anim.num_frames, anim.frame_duration, anim.duration
    require(type(n) is int and 2 <= n <= 18000 and math.isfinite(step) and step > 0
            and math.isfinite(duration) and duration > 0, "invalid source clock")
    require(math.isclose(step * (n - 1), duration, rel_tol=1e-6, abs_tol=1e-5),
            "inconsistent source clock")
    rate = round((n - 1) / duration) if fps is None else fps
    require(type(rate) is int and 1 <= rate <= 240, "fps must be an integer from 1 to 240")
    count = round(duration * rate) + 1
    require(2 <= count <= 18000 and abs((count - 1) / rate - duration) <= 0.0005,
            "duration does not fit the selected frame rate")
    require(fps is not None or count == n, "non-integral source rate, supply --fps to resample")
    return rate, count


def channels(t, q, s, shape, label):
    t, q, s = (np.asarray(v, dtype=float) for v in (t, q, s))
    require(t.shape == s.shape == shape + (3,) and q.shape == shape + (4,),
            f"invalid channel dimensions on {label}")
    require(all(np.isfinite(v).all() for v in (t, q, s)), f"nonfinite transform on {label}")
    require(np.max(np.abs(t)) < 10000 and np.max(np.abs(s)) < 10,
            f"extreme transform on {label}")
    require(np.max(np.abs(np.linalg.norm(q, axis=-1) - 1)) < .02, f"invalid quaternion on {label}")
    return t, Rotation.from_quat(q), s


def interpolate(t, q, s, count):
    if len(t) == count:
        return t, q, s
    old, new = np.linspace(0, 1, len(t)), np.linspace(0, 1, count)

    def linear(values):
        return np.column_stack([np.interp(new, old, axis) for axis in values.T])

    return linear(t), Slerp(old, q)(new), linear(s)


def world(sk, order, frames, count, allow_scale_loss, bake_affine):
    """Compose local TRS through all helpers, retaining full affine translations."""
    result = {}
    nonunit = negative = 0
    max_anisotropy = 1.
    for i, track in order.items():
        ref = sk.reference_pose[i]
        name = sk.bones[i]
        rest = channels(ref.translation, ref.rotation, ref.scale, (), name)
        motion = channels(track.translations, track.rotations, track.scales, (frames,), name)
        nonunit += int(np.max(np.abs(motion[2] - 1)) > .001)
        negative += int(np.any(motion[2] < 0))
        if not allow_scale_loss:
            for scale in (rest[2], motion[2]):
                require(np.min(scale) > 1e-6
                        and (bake_affine or np.max(np.ptp(scale, axis=-1)) < 1e-4),
                        f"nonuniform, negative or singular scale on {name}")
                ratio = scale.max(axis=-1) / scale.min(axis=-1)
                max_anisotropy = max(max_anisotropy, float(ratio.max()))
        pair = []
        for k, (t, q, s) in enumerate((rest, interpolate(*motion, count))):
            matrix = q.as_matrix() * s[..., None, :]
            p = sk.parents[i]
            if p != -1:
                origin, rotation, basis = result[p][k]
                t = origin + (basis @ t[..., None])[..., 0]
                q = rotation * q
                matrix = basis @ matrix
            require(np.isfinite(t).all() and np.max(np.abs(t)) < 10000
                    and np.isfinite(matrix).all() and np.max(np.linalg.norm(matrix, axis=-2)) < 10,
                    f"extreme world transform on {name}")
            if bake_affine:
                # Check principal stretches even when shear hides collapse or
                # excessive expansion from the individual column lengths.
                stretches = np.linalg.svd(matrix, compute_uv=False)
                require(stretches.min() > 1e-6 and stretches.max() < 10,
                        f"singular or extreme world transform on {name}")
            pair.append((t, q, matrix))
        result[i] = pair
    return result, nonunit, negative, None if allow_scale_loss else max_anisotropy


def shortest_swing(source, target, *, reject_antipode=False):
    """Minimal world swing per frame. Undefined directions keep the authored pose."""
    a = np.linalg.norm(source, axis=1)
    b = np.linalg.norm(target, axis=1)
    valid = (a > 1e-8) & (b > 1e-8)
    start = source / np.where(valid, a, 1)[:, None]
    end = target / np.where(valid, b, 1)[:, None]
    swings = np.column_stack((np.cross(start, end), 1 + np.sum(start * end, axis=1)))
    swings[~valid] = [0, 0, 0, 1]
    if reject_antipode:
        # Within ~0.08 degrees of a half turn tiny target changes can flip twist.
        require(np.all(swings[:, 3] > 1e-6), "ambiguous spine or neck swing near antipode")
    # Exact half turn has no unique axis. Choose a perpendicular.
    for i in np.flatnonzero(np.linalg.norm(swings, axis=1) < 1e-10):
        helper = np.eye(3)[np.argmin(np.abs(start[i]))]
        swings[i] = [*np.cross(start[i], helper), 0]
    return Rotation.from_quat(swings)


def align_native_spine(positions, rotations, height_mm):
    """Aim the fixed-length playback spine at authored shoulder and head centers.

    Native playback keeps only pelvis translation. Mirror SkeletonMetrics::preset_average
    and default_biped_local_bones in source meters. Rotate each chain as a unit to
    preserve its bend and twist. Derived locals compensate at the unchanged branches
    (clavicles and head), while full translation tracks still reproduce source FK.
    """
    span = .510 * height_mm / 950
    pivot = positions[PELVIS] + rotations[PELVIS].apply([0, 0, .20 * span])
    shoulders = (positions["SKEL_L_UpperArm"] + positions["SKEL_R_UpperArm"]) / 2
    torso = ("SKEL_Spine0", "SKEL_Spine1", MID)
    neck = ("SKEL_Spine3", "SKEL_Neck_1")
    for chain, lengths, goal in ((torso, (.25 * span, .25 * span, .30 * span), shoulders),
                                 (neck, (.08, .11), positions["SKEL_Head"])):
        reach = sum(rotations[name].apply([0, 0, length])
                    for name, length in zip(chain, lengths))
        swing = shortest_swing(reach, goal - pivot, reject_antipode=True)
        for name in chain:
            rotations[name] = swing * rotations[name]
        pivot = pivot + swing.apply(reach)


def tpose_frames(positions, rotations):
    """Reorient world frames before deriving locals, preserving every FK center.

    Match the arm and leg segments in retarget_pre_expr_ik_overrides_to_default_biped.
    Carry twist forward with the smallest swing between consecutive directions,
    avoiding flips when a segment crosses the antipode of its canonical axis.
    """
    for side, sign in (("L", 1), ("R", -1)):
        for chain, axis in ((("UpperArm", "Forearm", "Hand"), [sign, 0, 0]),
                            (("Thigh", "Calf", "Foot"), [0, 0, -1])):
            names = [f"SKEL_{side}_{part}" for part in chain]
            for joint, child in zip(names, names[1:]):
                frame = rotations[joint]
                offsets = frame.inv().apply(positions[child] - positions[joint])
                lengths = np.linalg.norm(offsets, axis=1)
                require(np.all(lengths > 1e-8), f"degenerate segment at {joint}")
                directions = offsets / lengths[:, None]
                previous = np.vstack((axis, directions[:-1]))
                correction = Rotation.identity()
                frames = []
                for swing in shortest_swing(previous, directions):
                    correction = swing * correction
                    frames.append(correction.as_quat())
                rotations[joint] = frame * Rotation.from_quat(frames)


def readback(blob, clip, expected, centers):
    """Check both local packing and FK on the *decoded* BCLP hierarchy."""
    header = be.verify_bclip_bytes(blob)
    n = clip.frame_count
    require(header["frame_count"] == n and header["fps"] == clip.fps
            and header["duration_ms"] == clip.duration_ms
            and header["source_pelvis_height_mm"] == clip.source_pelvis_height_mm
            and header["bone_count"] == len(clip.tracks) and header["flags"] == (8 if clip.tpose_reference else 0),
            "unexpected encoded clip header")
    offset = be._BCLIP_HEADER_STRUCT.size + len(clip.tracks) * be._BCLIP_TRACK_DESC_STRUCT.size
    rotations, positions = {}, {}
    local_deg = world_deg = pelvis_mm = joint_mm = 0.
    for name, track, desc in zip(expected, clip.tracks, header["tracks"]):
        parent = PARENT[name]
        translated = track.translations is not None
        require(desc == {"bone_id": IDS[name], "track_flags": 3 if translated else 2},
                f"bad track descriptor for {name}")
        if translated:
            t = np.frombuffer(blob, "<i2", 3 * n, offset).reshape(n, 3) / 2000
            offset += 6 * n
            error = float(np.linalg.norm(t - track.translations, axis=1).max() * 1000)
            require(error <= .434, f"translation overflow on {name}")
            if parent is None:
                pelvis_mm = error
                if clip.tpose_reference:
                    # PairReference removes starting XY only. Heading preserves length.
                    # Subtract in encoded half-mm units to keep exact boundary cases.
                    delta = np.rint(t * 2000)
                    delta[:, :2] -= delta[0, :2].copy()
                    peak = float(np.linalg.norm(delta, axis=1).max() / 2000)
                positions[name] = t + [0, 0, clip.source_pelvis_height_mm / 1000]
            else:
                positions[name] = positions[parent] + rotations[parent].apply(t)
            key = str(IDS[name])
            if key in centers:
                delta = positions[name] - centers[key]
                joint_mm = max(joint_mm, float(np.linalg.norm(delta, axis=1).max() * 1000))
        q = Rotation.from_quat(np.frombuffer(blob, "<i2", 4 * n, offset).reshape(n, 4))
        offset += 8 * n
        rotations[name] = q if parent is None else rotations[parent] * q
        local = q.inv() * Rotation.from_quat(track.rotations)
        cumulative = rotations[name].inv() * expected[name]
        local_deg = max(local_deg, math.degrees(local.magnitude().max()))
        world_deg = max(world_deg, math.degrees(cumulative.magnitude().max()))
    require(local_deg < .01 and world_deg < .05, "rotation readback failed")
    require(joint_mm < 5., "reference joint error exceeds 5 mm")
    initial = {}
    if clip.tpose_reference:
        forward = rotations[PELVIS][0].apply([0, -1, 0])
        initial = dict(max_pelvis_delta_m=peak, decoded_pelvis_xy_m=positions[PELVIS][0, :2].tolist(),
                       decoded_forward_xy_length=math.hypot(*forward[:2]))
    return dict(**initial, local_deg=local_deg, world_deg=world_deg, pelvis_mm=pelvis_mm,
                joint_mm=joint_mm if centers else None)


def convert(skeleton, animation, *, mode="reference", fps=None, mapping=None,
            basis="skyrim", meters_per_unit=None, allow_scale_loss=False, blender_suffixes=False,
            bake_affine=False, tpose_reference=False):
    """Convert decoded named tracks and return clip bytes, report and source centers."""
    require(mode in ("reference", "rotations"), "unknown mode")
    require(mode == "rotations" or not allow_scale_loss, "scale loss requires rotations mode")
    require(mode == "reference" or not bake_affine, "affine baking requires reference mode")
    require(basis in ("skyrim", "backlot"), "unknown basis")
    mapping = SKYRIM if mapping is None else mapping
    rate, count = clock(animation, fps)
    bones, order = binding(skeleton, animation, mapping, blender_suffixes)
    poses, nonunit, negative, max_anisotropy = world(
        skeleton, order, animation.num_frames, count, allow_scale_loss, bake_affine)
    axes = Rotation.from_quat([0, 0, 1, 0]) if basis == "skyrim" else Rotation.identity()
    rest_pelvis = poses[bones[mapping[PELVIS]]][0][0]
    require(rest_pelvis[2] > 0, "expected positive bind pelvis height")
    unit = .95 / float(rest_pelvis[2]) if meters_per_unit is None else meters_per_unit
    require(math.isfinite(unit) and unit > 0, "invalid meters per unit")
    height = round(1000 * unit * rest_pelvis[2])
    require(be.MIN_PELVIS_HEIGHT_MM <= height <= be.MAX_PELVIS_HEIGHT_MM,
            "bind pelvis height outside BCLP range")
    positions, rotations = {}, {}
    for name, src in mapping.items():
        (_, rest, _), (pos, rot, _) = poses[bones[src]]
        positions[name] = axes.apply(pos - rest_pelvis) * unit
        rotations[name] = axes * (rot * rest.inv()) * axes.inv()
    # Keep the endpoints of the original spine. With no authored Spine2 its
    # local rotation is identity, and the following joint retains all motion.
    if MID not in mapping:
        positions[MID] = (positions["SKEL_Spine1"] + positions["SKEL_Spine3"]) / 2
        rotations[MID] = rotations["SKEL_Spine1"]
    if tpose_reference:
        require(mode == "reference", "T-pose conversion requires reference tracks")
        align_native_spine(positions, rotations, height)
        tpose_frames(positions, rotations)
    centers = {}
    clip = be.BclipData("motion", rate, count, round(1000 * (count - 1) / rate),
                        source_pelvis_height_mm=height, tpose_reference=tpose_reference)
    for name, parent in PARENT.items():
        q, t = rotations[name], positions[name]
        if parent is not None:
            inv = rotations[parent].inv()
            q = inv * q
            t = inv.apply(t - positions[parent])
        if mode == "reference" and name in mapping:
            centers[str(IDS[name])] = positions[name] + [0, 0, height / 1000]
        if mode == "reference" or name == PELVIS:
            require(np.isfinite(t).all() and np.max(np.abs(t)) < 16.384,
                    f"translation overflow on {name}")
            # Playback treats pelvis Z outside this open interval as an
            # absolute height. Check the actual half-millimeter quantization.
            if name == PELVIS:
                z = np.round(t[:, 2] * 2000) / 2000
                require(z.min() > -1.2 and z.max() < .45, "pelvis outside relative playback range")
            translations = t.tolist()
        else:
            translations = None
        clip.tracks.append(be.BclipBoneTrack(IDS[name], translations, q.as_quat().tolist()))

    blob = be.serialize_bclip(clip)
    # Give different content different clip IDs, independent of source paths.
    clip.clip_name = "motion_" + hashlib.sha256(blob).hexdigest()
    blob = be.serialize_bclip(clip)
    metrics = readback(blob, clip, {name: rotations[name] for name in PARENT}, centers)
    report = dict(mode=mode, frames=count, fps=rate, source_frames=animation.num_frames,
                  source_duration=animation.duration, source_step=animation.frame_duration,
                  resampled=count != animation.num_frames, duration_ms=clip.duration_ms,
                  source_tracks=animation.num_tracks, used_tracks=len(order), mapping=mapping,
                  basis=basis, meters_per_unit=unit, source_pelvis_height_mm=height,
                  initial_pelvis_offset_m=positions[PELVIS][0].tolist(), blender_suffixes=blender_suffixes,
                  nonunit_scales=nonunit, negative_scales=negative, allow_scale_loss=allow_scale_loss,
                  bake_affine=bake_affine, max_anisotropy=max_anisotropy,
                  clip_sha256=hashlib.sha256(blob).hexdigest(), **metrics)
    if tpose_reference:
        report["tpose_reference"] = True
        report["bind_pelvis_xy_source_units"] = rest_pelvis[:2].tolist()
    return blob, report, centers


def hkx_hash(path):
    raw = path.read_bytes()
    require(len(raw) >= 64 and raw[:8] == bytes.fromhex("57e0e05710c0c010")
            and raw[16] in (4, 8) and raw[17] == 1 and raw[40:55] == b"hk_2010.2.0-r1\0",
            "expected a little-endian hk_2010.2.0-r1 binary packfile")
    return hashlib.sha256(raw).hexdigest()


def import_files(motion, skeleton, decoder, out, *, paired=False, **settings):
    """Publish the whole verified directory together, never overwrite a take."""
    require(not out.exists(), "output already exists")
    motion_hash = hkx_hash(motion)
    skeleton_hash = hkx_hash(skeleton)
    require((decoder / "anim_skyrim.py").is_file(), "expected a decoder containing anim_skyrim.py")
    helper = Path(__file__).with_name("hkx_decode.py")
    result = subprocess.run([sys.executable, "-I", "-B", str(helper), str(decoder.resolve()),
                             str(skeleton.resolve()), str(motion.resolve())],
                            capture_output=True, timeout=120)
    require(result.returncode == 0, "decoder failed: " + result.stderr.decode("utf8", "replace")[-500:])
    pair = json.loads(result.stdout, object_hook=lambda d: SimpleNamespace(**d))
    if paired:
        gold, reference, _ = convert(pair.skeleton, pair.animation, **settings)
        settings["tpose_reference"] = True
    blob, report, centers = convert(pair.skeleton, pair.animation, **settings)
    report.update(motion_sha256=motion_hash, skeleton_sha256=skeleton_hash)
    out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out.parent) as staging:
        bundle = Path(staging) / "bundle"
        bundle.mkdir()
        clip = bundle / "motion.bclip"
        clip.write_bytes(blob)
        require(clip.read_bytes() == blob, "written clip differs from verified bytes")
        if paired:
            (bundle / "reference.bclip").write_bytes(gold)
            report["reference_sha256"] = reference["clip_sha256"]
        if centers:
            np.savez(bundle / "centers.npz", **centers)
        (bundle / "report.json").write_text(json.dumps(report, indent=2, allow_nan=False) + "\n",
                                            encoding="utf8")
        bundle.rename(out)
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("motion", type=Path)
    parser.add_argument("--skeleton", type=Path, required=True)
    parser.add_argument("--decoder", type=Path, required=True, help="trusted external PyNifly HKX directory")
    parser.add_argument("--out", type=Path, required=True, help="new output directory")
    parser.add_argument("--mode", choices=("reference", "rotations"), default="reference")
    parser.add_argument("--mapping", type=Path, help="JSON object from canonical to source names")
    parser.add_argument("--basis", choices=("skyrim", "backlot"), default="skyrim")
    parser.add_argument("--meters-per-unit", type=float, help="default normalizes bind pelvis to 950 mm")
    parser.add_argument("--fps", type=int, help="explicitly resample to this integer rate")
    parser.add_argument("--blender-suffixes", action="store_true", help="resolve NPC .L and .R track labels")
    parser.add_argument("--bake-affine", action="store_true",
                        help="bake positive nonuniform scale into reference joint positions only")
    parser.add_argument("--allow-scale-loss", action="store_true", help="allow lossy scale in rotations mode")
    args = parser.parse_args()
    try:
        if args.mapping is not None:
            args.mapping = json.loads(args.mapping.read_text(encoding="utf-8-sig"), object_pairs_hook=unique_pairs)
            require(isinstance(args.mapping, dict), "expected a mapping object")
        report = import_files(**vars(args))
    except (ValueError, OSError, TypeError, AttributeError, OverflowError, subprocess.TimeoutExpired) as exc:
        parser.error(str(exc))
    print(json.dumps(report, allow_nan=False))


if __name__ == "__main__":
    main()
