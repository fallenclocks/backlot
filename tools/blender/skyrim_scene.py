"""Build a local, manual Backlot preview from one OStim pair (ordinary Python)."""

import argparse
from contextlib import contextmanager
import hashlib
import math
import json
from pathlib import Path
import re
import struct
import subprocess
import tempfile
from zipfile import BadZipFile, ZipFile

import numpy as np

from import_hkx import import_files, require, unique_pairs


ROLES = ("initiator", "target")
ANIMATIONS = "meshes/actors/character/animations/"
OSTIM = "skse/plugins/ostim/"
# The collection determines both the scene and animation namespaces. Other
# layouts need separate review (notably invisible furniture and restraints).
COLLECTIONS = {"billyyshuman", "billyyslesbian", "billyysfemdom", "k4"}
UNSUPPORTED = re.compile(
    "furniture|prop|chair|bench|table|wall|bed|toy|dildo|cuff|binder|yoke|restraint|wheel|magic",
    re.I,
)


@contextmanager
def _index(path):
    require(path.stat().st_size <= 512 << 20, "ZIP over 512 MiB")
    # Bound the central directory before ZipFile builds its in-memory index.
    # These scene collections use ordinary single-disk ZIP without comments.
    with path.open("rb") as source:
        require(source.seek(0, 2) >= 22, "truncated ZIP")
        source.seek(-22, 2)
        magic, disk, start, count, total, size, _, comment = struct.unpack("<4s4H2IH", source.read(22))
        require(magic == b"PK\x05\x06" and disk == start == comment == 0 and count == total
                and total <= 50000 and size <= 12 << 20, "unsupported or oversized ZIP directory")
        if source.tell() >= 42:
            source.seek(-42, 2)
            require(source.read(4) != b"PK\x06\x07", "ZIP64 not supported")
    with ZipFile(path) as archive:
        require(len(archive.filelist) <= 50000, "too many ZIP entries")
        names, motions = {}, {}
        total = 0
        for item in archive.filelist:
            name = item.orig_filename
            require(name and len(name) <= 512 and not re.search(r"[\\:\x00-\x1f]", name)
                    and all(part not in ("", ".", "..") and not part.endswith((" ", "."))
                            for part in name.removesuffix("/").split("/")), "unsafe ZIP path")
            key = name.casefold().removesuffix("/")
            require(key not in names, "duplicate ZIP member")
            names[key] = item
            if key.startswith(OSTIM) and key.endswith(".json") and "/scenes/" in key:
                total += item.file_size
                require(total <= 32 << 20, "too much scene metadata")
            if key.startswith(ANIMATIONS) and not item.is_dir():
                parts = key[len(ANIMATIONS):].split("/")
                match = re.fullmatch(r"(.+)_([0-9]+)\.hkx", parts[-1])
                if match:
                    motions.setdefault((parts[0], match[1]), []).append(item)
        yield archive, names, motions


def _read(archive, item, limit):
    require(0 < item.file_size <= limit and not item.flag_bits & 1
            and item.compress_type in (0, 8) and not item.is_dir()
            and (item.external_attr >> 16) & 0o170000 in (0, 0o100000),
            "invalid ZIP member type or size")
    with archive.open(item) as stream:
        data = stream.read(limit + 1)
    require(len(data) == item.file_size, "truncated ZIP member")
    return data


def _metadata(archive, item):
    key = item.filename.casefold()
    require(key.startswith(OSTIM) and key.endswith(".json"), "expected OStim scene JSON")
    parts = key[len(OSTIM):].split("/")
    require(len(parts) >= 3, "incomplete scene path")
    if parts[0] == "scenes":
        parts[0], parts[1] = parts[1], parts[0]
    require(parts[0] in COLLECTIONS and parts[1] == "scenes", "unsupported collection")
    scene = json.loads(_read(archive, item, 128 << 10).decode("utf-8-sig"),
                       object_pairs_hook=unique_pairs)
    require(isinstance(scene, dict) and not scene.keys() - {
        "name", "modpack", "length", "speeds", "actors", "tags", "actions",
        "navigations", "noRandomSelection"
    }, "unsupported scene placement, transition or field")
    require(isinstance(scene.get("name"), str) and 0 < len(scene["name"].strip()) <= 160,
            "invalid scene name")
    actors = scene.get("actors")
    require(isinstance(actors, list) and len(actors) == 2, "expected two actors")
    for actor in actors:
        require(isinstance(actor, dict) and not actor.keys() - {
            "intendedSex", "tags", "feetOnGround", "scale", "sosBend", "lookLeft", "lookUp"
        } and actor.get("intendedSex") in ("male", "female")
            and type(actor.get("scale")) in (int, float) and actor["scale"] == 1,
            "unsupported actor, placement or scale")
    for obj in [scene, *actors]:
        tags = obj.get("tags", [])
        require(isinstance(tags, list) and all(isinstance(t, str) and not UNSUPPORTED.search(t)
                                               for t in tags), "unsupported tags")
    actions = scene.get("actions", [])
    require(isinstance(actions, list), "invalid actions")
    for action in actions:
        require(isinstance(action, dict) and not action.keys() - {"actor", "target", "type"}
                and isinstance(action.get("type"), str) and not UNSUPPORTED.search(action["type"])
                and all(type(action[k]) is int and action[k] in (0, 1)
                        for k in ("actor", "target") if k in action), "unsupported action")
    speeds = scene.get("speeds")
    require(isinstance(speeds, list) and 0 < len(speeds) <= 32, "invalid speeds")
    return scene, parts[0]


def _pair(item, scene, collection, speed, motions):
    require(type(speed) is int and 0 <= speed < len(scene["speeds"]), "invalid speed index")
    take = scene["speeds"][speed]
    require(isinstance(take, dict) and set(take) == {"animation"}
            and isinstance(take["animation"], str)
            and re.fullmatch("[A-Za-z0-9_-]{1,96}", take["animation"])
            and not UNSUPPORTED.search(take["animation"]), "unsupported speed or animation")
    animation = take["animation"]
    files = sorted(motions.get((collection, animation.casefold()), []), key=lambda f: f.filename.casefold())
    require(len(files) == 2 and all(
        f.filename.casefold().endswith(f"/{animation.casefold()}_{i}.hkx")
        for i, f in enumerate(files))
        and files[0].filename.casefold()[:-5] == files[1].filename.casefold()[:-5],
        "missing, extra or ambiguous actor files")
    return dict(member=item.filename, speed=speed, animation=animation, name=scene["name"],
                sexes=[a["intendedSex"] for a in scene["actors"]]), files


def list_scenes(archive, query=""):
    """Metadata candidates only. Import checks the decoded transforms and clocks."""
    rows = []
    with _index(archive) as (z, names, motions):
        for key, item in names.items():
            if key.startswith(OSTIM) and "/scenes/" in key and key.endswith(".json"):
                try:
                    scene, collection = _metadata(z, item)
                except (ValueError, RecursionError):
                    continue
                for i in range(len(scene["speeds"])):
                    try:
                        row, _ = _pair(item, scene, collection, i, motions)
                    except ValueError:
                        continue
                    if query.casefold() in " ".join([key, row["animation"], row["name"]]).casefold():
                        rows.append(row)
    return rows

def validate_clothing(adult, temporary_coats):
    require(type(adult) is bool, "adult must be a boolean")
    require(type(temporary_coats) is bool, "temporary_coats must be a boolean")
    require(not temporary_coats or adult, "--temporary-coats requires --adult")


def _manifest(scene_id, animation, clock, adult, temporary_coats=False):
    validate_clothing(adult, temporary_coats)
    rating = "mature" if adult else "sfw"
    tags = ["shared_origin"] + (["adult"] if adult else [])
    if temporary_coats:
        tags.append("temporary_coats")
    header = f'''schema_version = 2

[pack]
id = "local.{scene_id.replace("_", "-")}"
name = "Preview {animation}"
version = "1.0.0"
content_rating = "{rating}"

[blender]
fps = {clock["fps"]}

[bone_masks.shared_origin_full_body]
mode = "override"
bones = ["SKEL_ROOT"]
include_children = true
preserve_cloth_hair = true

[[scenes]]
id = "{scene_id}"
display_name = "{animation}"
entry_node = "take"
content_rating = "{rating}"
tags = {json.dumps(tags)}
allowed_anchors = ["open_ground"]
intensity_rate_range = [1.0, 1.0]

[scenes.approach]
pair_align_facing = false
'''
    roles = "".join(f'''
[[scenes.roles]]
slot = "{role}"
required = true
skeleton_tags = ["humanoid_biped"]
archetype_tags = ["any"]
allow_pelvis_compensation = false
''' for role in ROLES)
    node = f'''
[[scenes.nodes]]
id = "take"
duration_sec = {clock["duration_ms"] / 1000:.3f}
looping = false
'''
    clips = "".join(f'''
[scenes.nodes.postures.{role}]
posture = "standing"
anchor_slot = "open_ground"

[[scenes.nodes.clips]]
role = "{role}"
bclip_path = "clips/{scene_id}_{role}.bclip"
bone_mask = "shared_origin_full_body"
blend_in_sec = 0.0
blend_out_sec = 0.0
rate = 1.0
''' for role in ROLES)
    return header + roles + node + clips


def import_scene(archive, member, speed, male, female, decoder, out, adult=False,
                 bake_affine=False, blender_suffixes=False, temporary_coats=False):
    validate_clothing(adult, temporary_coats)
    require(not out.exists() and not out.is_symlink(), "output already exists")
    rigs = {"male": male, "female": female}
    settings = {"paired": True, "mode": "reference", "blender_suffixes": blender_suffixes}
    if bake_affine:
        settings["bake_affine"] = True
    out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out.parent) as temp:
        root = Path(temp)
        bundle = root / "bundle"
        pack = bundle / "pack"
        clips = pack / "clips"
        clips.mkdir(parents=True)
        with _index(archive) as (z, names, motions):
            item = names.get(member.casefold())
            require(item and item.filename == member, "expected exact JSON member")
            scene, collection = _metadata(z, item)
            row, files = _pair(item, scene, collection, speed, motions)
            for role, item in zip(ROLES, files):
                (root / (role + ".hkx")).write_bytes(_read(z, item, 16 << 20))

        reports = {}
        for role, sex, item in zip(ROLES, row["sexes"], files):
            take = root / role
            try:
                report = import_files(root / (role + ".hkx"), rigs[sex], decoder, take, **settings)
            except ValueError as exc:
                raise ValueError(f"{role} ({sex}): {exc}") from exc
            reports[role] = dict(report, member=item.filename)

        first, second = reports.values()
        for field in ("source_frames", "source_duration", "source_step", "frames", "fps", "duration_ms"):
            require(first[field] == second[field], f"mismatched pair clocks: {field}")
        require(first["meters_per_unit"] == second["meters_per_unit"], "different rig unit scales")
        # Both the reference and playback clips subtract their own rig's bind pelvis.
        require(first["bind_pelvis_xy_source_units"] == second["bind_pelvis_xy_source_units"],
                "different rig bind pelvis XY origins")
        # Mirror runner::PairReference using decoded samples and f32 distance.
        for role, report in reports.items():
            require(report["decoded_forward_xy_length"] >= 1e-4,
                    f"{role}: first pelvis forward is too vertical for a heading")
        a, b = (np.asarray(r["decoded_pelvis_xy_m"], dtype=np.float32) for r in reports.values())
        distance = np.linalg.norm(a - b)
        require(np.float32(.05) <= distance <= np.float32(2),
                f"first pelvis XY separation must be 0.05 to 2 m after encoding (got {distance:g} m)")
        # Native MAX_SAFE_BONE_TRANSLATION_DELTA_M at skeleton scale 1.
        warnings = []
        for role, report in reports.items():
            peak = report["max_pelvis_delta_m"]
            scale = report["min_live_scale"] = peak / .65
            require(peak <= .65, f"{role}: decoded pelvis displacement {peak:.6f} m exceeds "
                    "the 0.65 m limit at scale 1.0. Choose a take with less movement.")
            if peak > .52:
                warnings.append(f"{role}: {peak:.6f} m pelvis displacement needs a skeleton "
                                f"scale of at least {math.ceil(scale * 10000) / 10000:.4f}.")
        identity = [row["animation"], adult, first["clip_sha256"], second["clip_sha256"]]
        if temporary_coats:
            identity.append("temporary_coats")
        digest = hashlib.sha256(json.dumps(identity).encode()).hexdigest()
        scene_id = "pair_" + digest[:16]
        gold = bundle / "reference"
        gold.mkdir()
        for role in ROLES:
            (root / role / "reference.bclip").rename(gold / f"{role}.bclip")
            (root / role / "centers.npz").rename(gold / f"{role}.npz")
            (root / role / "motion.bclip").rename(clips / f"{scene_id}_{role}.bclip")
        manifest = _manifest(scene_id, row["animation"], first, adult, temporary_coats)
        (pack / "manifest.toml").write_text(manifest, encoding="utf8")
        private = dict(row, roles=reports, scene=scene_id, adult=adult,
                       temporary_coats=temporary_coats, bake_affine=bake_affine)
        (bundle / "report.json").write_text(json.dumps(private, indent=2, allow_nan=False) + "\n",
                                            encoding="utf8")
        bundle.rename(out)
    return dict(pack=str(out.resolve() / "pack"), report=str(out.resolve() / "report.json"),
                scene=scene_id, warnings=warnings)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(required=True, dest="command")
    listing = commands.add_parser("list")
    listing.add_argument("archive", type=Path)
    listing.add_argument("--filter", default="")
    build = commands.add_parser("import")
    build.add_argument("archive", type=Path)
    build.add_argument("--member", required=True)
    build.add_argument("--speed", required=True, type=int)
    for arg in ("male", "female", "decoder", "out"):
        build.add_argument("--" + arg, required=True, type=Path)
    for arg in ("adult", "bake-affine", "blender-suffixes"):
        build.add_argument("--" + arg, action="store_true")
    build.add_argument("--temporary-coats", action="store_true",
                       help="Allow an F4 request to remove both coats temporarily (requires --adult).")
    args = vars(parser.parse_args())
    try:
        if args.pop("command") == "list":
            result = list_scenes(args["archive"], args["filter"])
        else:
            result = import_scene(**args)
    except (ValueError, OSError, BadZipFile, RecursionError, subprocess.TimeoutExpired) as exc:
        parser.error(str(exc))
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
