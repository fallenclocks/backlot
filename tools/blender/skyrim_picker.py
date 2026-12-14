"""Local input selection for the Skyrim SE body picker. No archive extraction to disk."""

import os
from pathlib import Path
import subprocess
import zipfile

from skyrim_nif import MAX_BYTES, require


def _tar(path, member=None):
    # Windows ships libarchive's tar. Never run a program found in a mod folder.
    require(os.name == "nt", "Open a loose NIF or ZIP here. RAR and 7z need Windows tar.")
    exe = Path(os.environ["SystemRoot"]) / "System32" / "tar.exe"
    limit = MAX_BYTES if member else 8 * 1024 * 1024
    args = [exe, "-tf", path]
    if member:
        require(not any(c in member for c in "*?[]\\\r\n"), "Choose a loose NIF for this member name.")
        args = [exe, "-xqOf", path, "--", member]
    with subprocess.Popen(args, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL, creationflags=subprocess.CREATE_NO_WINDOW) as proc:
        data = proc.stdout.read(limit + 1)
        if len(data) > limit:
            proc.kill()
            raise ValueError("Archive listing or selected file is too large.")
        require(proc.wait() == 0, "Cannot read this archive. Try a loose NIF instead.")
    return data


def _rank(name, skeleton):
    path = name.lower()
    if skeleton:
        preferred = ("skeleton meshes/meshes/actors/character/character assets female/skeleton_female.nif",
                     "skeleton_female_sse.nif", "skeleton_female.nif")
    else:
        preferred = ("character assets/femalebody_0.nif", "release body.nif",
                     "character assets/femalebody_1.nif", "character assets/femalehands_0.nif",
                     "release hands.nif", "character assets/femalehands_1.nif",
                     "character assets/femalefeet_0.nif", "release feet.nif")
    rank = next((i for i, suffix in enumerate(preferred) if path.endswith(suffix)), len(preferred))
    return rank, path


def members(path, skeleton=False):
    ext = path.suffix.lower()
    if ext == ".nif":
        return [path.name]
    if ext == ".zip":
        with zipfile.ZipFile(path) as archive:
            names = archive.namelist()
    else:
        require(ext in (".rar", ".7z"), "Choose a NIF, ZIP, RAR or 7z file.")
        names = _tar(path).decode("utf-8", errors="replace").splitlines()
    choices = [name for name in names if name.lower().endswith(".nif")
               and ("skeleton" in Path(name).name.lower()) == skeleton]
    require(choices, "No matching NIF files found. Try a different archive or a loose NIF.")
    require(len(choices) <= 4096 and len(choices) == len(set(choices)),
            "Too many or duplicate names. Choose a loose NIF instead.")
    return sorted(choices, key=lambda name: _rank(name, skeleton))


def read_member(path, name):
    ext = path.suffix.lower()
    if ext == ".zip":
        with zipfile.ZipFile(path) as archive, archive.open(name) as stream:
            data = stream.read(MAX_BYTES + 1)
    elif ext == ".nif":
        with path.open("rb") as stream:
            data = stream.read(MAX_BYTES + 1)
    else:
        data = _tar(path, name)
    require(0 < len(data) <= MAX_BYTES, "Missing or oversized NIF file.")
    return data


def save_mesh(path, data):
    require(path.suffix.lower() == ".bmesh", "Choose a .bmesh destination.")
    with path.open("xb") as stream:
        stream.write(data)


def summary(report):
    lines = [
        f"{report['vertices']:,} vertices    /    {report['triangles']:,} triangles    /    "
        f"{len(report['palette'])} bones",
    ]
    if report["max_source_pivot_error_mm"] is not None:
        before = report["max_source_pivot_error_mm"]
        after = report["max_xp32_pivot_error_mm"]
        lines.append(f"Maximum pivot gap    {before:.5f} mm before    /    {after:.5f} mm exported")
    else:
        lines.append("No comparable skeleton pivots. Using the mesh bind pose.")
    lines.append(f"{len(report['fitted_hand_bones'])} hand and finger joints fitted    /    "
                 f"{report['vertices_with_collapsed_weights']:,} vertices with helper weights merged")
    lines.append(f"{report['dropped_faces']:,} faces removed    /    {report['unused_vertices']:,} unused vertices")
    if report["hand_faces_guarded"]:
        lines.append(f"Maximum local hand surface adjustment    {report['max_hand_adjustment_mm']:.3f} mm")
    return "\n".join(lines)
