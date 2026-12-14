"""Build an original, SFW, stationary two-actor timing control without Blender."""

import argparse
import math
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "blender"))
import backlot_export as be
from import_hkx import IDS, PARENT, PELVIS
from skyrim_scene import ROLES, _manifest

SCENE = "pair_timing_control"
FPS = 30
SECONDS = 4


def rotation(axis, degrees):
    half = math.radians(degrees) / 2
    return tuple(math.sin(half) if i == axis else 0 for i in range(3)) + (math.cos(half),)


def build_clip(role):
    """First actor turns left at 1s. Second actor nods at 3s."""
    actor = ROLES.index(role)
    count = FPS * SECONDS + 1
    clip = be.BclipData(f"{SCENE}_{role}", FPS, count, SECONDS * 1000,
                        tpose_reference=True, source_pelvis_height_mm=950)
    for name in PARENT:
        translations = None
        rest = rotation(0, 0)
        if name == PELVIS:
            translations = [(0, 0.375 - actor, 0)] * count
            rest = rotation(2, 180 * actor)
        elif name.endswith("_UpperArm"):
            rest = rotation(1, 70 if "_L_" in name else -70)
        rotations = [rest] * count
        if name == "SKEL_Head":
            for frame in range(count):
                phase = max(0, min(1, (frame / FPS - 2 * actor) / 2))
                pulse = math.sin(math.pi * phase) ** 2
                rotations[frame] = rotation(0, 22 * pulse) if actor else rotation(2, 35 * pulse)
        clip.tracks.append(be.BclipBoneTrack(IDS[name], translations, rotations))
    return clip


def generate(out):
    out.mkdir(parents=True, exist_ok=False)
    for role in ROLES:
        clip = build_clip(role)
        be.write_bclip(clip, out / "clips" / f"{clip.clip_name}.bclip")
    clock = {"fps": FPS, "duration_ms": SECONDS * 1000}
    manifest = _manifest(SCENE, "Timing Control - Turn then Nod", clock, adult=False)
    (out / "manifest.toml").write_text(manifest, encoding="utf-8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("out", type=Path, help="new directory for the control pack")
    generate(parser.parse_args().out)
