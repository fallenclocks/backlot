"""Local input selection for the Skyrim SE body picker. No archive extraction to disk."""

from dataclasses import dataclass, replace
import hashlib
import lzma
import os
from pathlib import Path
import subprocess
import zipfile
import zlib

import numpy as np

from backlot_body_kit import MORPH_CHANNELS, decode_bmesh_bytes
from import_skyrim_body import convert
from skyrim_nif import MAX_BYTES, require


def _tar(path, member=None, *, extract=False, max_bytes=MAX_BYTES):
    # Windows ships libarchive's tar. Never run a program found in a mod folder.
    require(os.name == "nt", "Open a loose file or ZIP here. RAR and 7z need Windows tar.")
    exe = Path(os.environ["SystemRoot"]) / "System32" / "tar.exe"
    limit = max_bytes if extract else 8 * 1024 * 1024
    args = [exe, "-xqOf" if extract else "-tf", path]
    if member is not None:
        require(not any(c in member for c in "*?[]\\\r\n"), "Choose a loose file for this member name.")
        args.extend(["--", member])
    with subprocess.Popen(args, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL, creationflags=subprocess.CREATE_NO_WINDOW) as proc:
        data = proc.stdout.read(limit + 1)
        if len(data) > limit:
            proc.kill()
            raise ValueError("Archive listing or selected file is too large.")
        require(proc.wait() == 0, "Cannot read this archive. Try a loose file instead.")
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


def members(path, skeleton=False, *, sliders=False):
    ext = path.suffix.lower()
    suffixes = (".tri", ".osd") if sliders else (".nif",)
    if ext in suffixes:
        return [path.name]
    if ext == ".zip":
        with zipfile.ZipFile(path) as archive:
            names = archive.namelist()
    else:
        require(ext in (".rar", ".7z"), "Choose a supported loose file, ZIP, RAR or 7z.")
        names = _tar(path).decode("utf-8", errors="replace").splitlines()
    choices = [name for name in names if name.lower().endswith(suffixes)
               and (sliders or ("skeleton" in Path(name).name.lower()) == skeleton)]
    require(choices, "No matching " + " or ".join(suffixes) + " files found.")
    require(len(choices) <= 4096 and len(choices) == len(set(choices)),
            "Too many or duplicate names. Choose a loose file instead.")
    if sliders:
        return sorted(choices, key=str.casefold)
    return sorted(choices, key=lambda name: _rank(name, skeleton))


def read_member(path, name, *, max_bytes=MAX_BYTES):
    ext = path.suffix.lower()
    if ext == ".zip":
        with zipfile.ZipFile(path) as archive:
            require(archive.namelist().count(name) == 1, "Archive member missing or duplicated.")
            try:
                with archive.open(name) as stream:
                    data = stream.read(max_bytes + 1)
            except (zlib.error, EOFError, lzma.LZMAError) as error:
                raise ValueError(f"Cannot decompress {name}. Check the ZIP or use a loose file.") from error
    elif ext in (".nif", ".tri", ".osd"):
        require(name == path.name, "Loose file name changed.")
        with path.open("rb") as stream:
            data = stream.read(max_bytes + 1)
    else:
        require(ext in (".rar", ".7z"), "Choose a supported archive.")
        # Ask tar for every match, including descendants and aliases such as ./mesh.nif.
        require(_tar(path, name).splitlines() == [name.encode("utf-8")],
                "Archive member missing or ambiguous. Choose a loose file instead.")
        data = _tar(path, name, extract=True, max_bytes=max_bytes)
    require(0 < len(data) <= max_bytes, "Missing or oversized input file.")
    return data


def slider_options(path, member):
    require(member in members(path, sliders=True), "Slider file changed. Choose it again.")
    return {Path(member).suffix.lower()[1:]: read_member(path, member)}


@dataclass(frozen=True)
class MorphSelection:
    path: Path
    member: str
    morph_map: dict[str, str]
    expect_slider_pair: str
    preview_sha256: str | None = None

    def options(self):
        require(self.morph_map and self.expect_slider_pair, "Review the slider pair and map a slider.")
        return dict(slider_options(self.path, self.member), morph_map=dict(self.morph_map),
                    expect_slider_pair=self.expect_slider_pair)

    def preview(self, mesh, **options):
        raw, _ = convert(mesh, **options, **self.options())
        return replace(self, preview_sha256=hashlib.sha256(raw).hexdigest()), displacements(raw)

    def checked_convert(self, mesh, **options):
        raw, report = convert(mesh, **options, **self.options())
        self.verify_preview(raw)
        return raw, report

    def verify_preview(self, raw):
        require(hashlib.sha256(raw).hexdigest() == self.preview_sha256,
                "Output differs from the morph preview. Review mappings and preview again.")


def add_mapping(mapping, sources, source, target):
    require(source and source in sources and "=" not in source and source.isprintable(),
            "Choose a listed slider with a printable CLI-compatible name.")
    require(target in MORPH_CHANNELS, "Choose a target channel.")
    require(source not in mapping and target not in mapping.values(),
            "Each slider and channel can be used once. Remove the previous mapping first.")
    mapping[source] = target


def displacements(raw):
    """Signed component ranges and peak motion at full strength, from serialized f32 deltas."""
    result = {}
    for channel, deltas in decode_bmesh_bytes(raw)["morphs"]:
        mm = np.array([offset for _, offset, _ in deltas]) * 1000
        lengths = np.linalg.norm(mm, axis=1)
        peak = int(lengths.argmax())
        result[channel] = (int(np.count_nonzero(lengths)), float(lengths[peak]),
                           deltas[peak][0], mm.min(axis=0), mm.max(axis=0))
    return result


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
