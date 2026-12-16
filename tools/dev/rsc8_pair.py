"""Build and verify one private, offline-only drawable and diffuse dictionary."""
import argparse
import io
import json
from pathlib import Path
import re
import stat
import sys
import tempfile
import zipfile
import zlib

import rsc8_drawable as drawable
import rsc8_foot
import rsc8_sleeve
import rsc8_texture as texture
from rsc8_texture import joaat, require, sha


def select_drawable(template, foot=False):
    require(template.suffix.lower() == ".zip", "Expected a template ZIP")
    data = texture.read(template, 8 << 20)
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        entries = archive.infolist()
        require(len(entries) <= 64 and sum(e.file_size for e in entries) <= 32 << 20
                and len({e.filename.casefold() for e in entries}) == len(entries),
                "Archive size, count or duplicate name")
        for e in entries:
            require(e.compress_type in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED)
                    and not e.flag_bits & 1 and e.orig_filename == e.filename
                    and not stat.S_ISLNK(e.external_attr >> 16)
                    and not any(c in e.filename for c in "\\:")
                    and all(p not in ("", ".", "..") for p in e.filename.removesuffix("/").split("/")),
                    "Unsupported archive entry")
        files = [e for e in entries if e.filename.lower().endswith(".ydd")]
        require(1 <= len(files) <= 4 and all(16 < e.file_size <= 2 << 20 for e in files),
                "Unexpected YDD count or size")
        selected, lower = [], []
        for e in files:
            with archive.open(e) as stream:
                raw = stream.read(e.file_size + 1)
            require(len(raw) == e.file_size, "Short YDD")
            count = drawable.inspect_ydd(raw)["lods"][0]["vertices"]
            if count == 4556:
                selected.append(raw)
            elif count == 2260:
                lower.append(raw)
        require(len(selected) == 1, "Expected exactly one 4556-vertex template")
        require(not foot or len(lower) == 1, "Expected exactly one 2260-vertex placement reference")
    return selected[0], lower[0] if foot else None, sha(data)


def verify_pair(name, lods, model, image):
    diffuse = name + "_ab"
    require(model["key"] == joaat(name) and model["name"] == name + ".#dd", "Drawable identity")
    require(image["name"] == diffuse and image["joaat"] == f"{joaat(diffuse):08x}"
            and model["shaders"] == [diffuse, diffuse], "Texture identity")
    require(len(lods) == len(model["lods"]) == 3, "Expected three LODs")
    for record, (vertices, indices, _) in zip(model["lods"], lods):
        require(record["diffuse"] == diffuse and record["vertices"] == len(vertices)
                and record["indices"] == len(indices), "LOD readback mismatch")


def build(template, out_dir, name, foot_set=None):
    require(re.fullmatch(r"bl_[a-z0-9][a-z0-9_]{0,12}", name)
            and joaat(name) not in (0, joaat(name + "_ab")), "Invalid private resource name")
    info = out_dir.lstat()
    require(stat.S_ISDIR(info.st_mode) and not getattr(info, "st_file_attributes", 0) & 0x400,
            "Expected an existing output directory")
    folder = out_dir / name
    require(not folder.exists(), "Output already exists")
    source, lower, archive_hash = select_drawable(template, foot_set is not None)
    if foot_set is None:
        lods = [rsc8_sleeve.sleeve()] * 3
        require(rsc8_sleeve.supports_sleeve(drawable.inspect_ydd(source), lods),
                "Expected sleeve bone tags in every template LOD palette")
        dds = None
    else:
        lods = rsc8_foot.foot_lods(foot_set / "feet.bmesh")
        lods, translation = rsc8_foot.translate_foot(lods, rsc8_foot.reference_anchor(lower))
        dds = foot_set / "feet-diffuse.dds"
    diffuse = name + "_ab"
    ydd = rsc8_sleeve.build(source, name, diffuse, lods)
    # Validate before reserving the final folder. Never reuse or replace another pair.
    with tempfile.TemporaryDirectory() as temp:
        built = texture.build(template, diffuse, Path(temp), dds=dds)
        require(built["sources"]["archive_sha256"] == archive_hash, "Template changed")
        verify_pair(name, lods, drawable.inspect_ydd(ydd), built["resource"])
        ytd = texture.read(Path(built["output"]), texture.MAX_YTD)
    folder.mkdir()
    model_path, image_path = folder / (name + ".ydd"), folder / (diffuse + ".ytd")
    for path, data in ((model_path, ydd), (image_path, ytd)):
        with path.open("xb") as stream:
            stream.write(data)
    raw = texture.read(model_path, drawable.LIMIT)
    model, image = drawable.inspect_ydd(raw), texture.inspect(image_path)
    require(raw == ydd and image == built["resource"], "Written output changed")
    verify_pair(name, lods, model, image)
    report = dict(status="offline-only", mode="foot" if foot_set else "checker",
                  drawable=model, texture=image, drawable_sha256=sha(raw),
                  sources=dict(drawable_sha256=sha(source), **built["sources"]))
    if lower is not None:
        report.update(translation_xyz=translation, placement="rest-space estimate only")
        report["sources"]["placement_reference_sha256"] = sha(lower)
    with (folder / "report.json").open("x", encoding="utf-8") as stream:
        json.dump(report, stream, indent=2)
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("template", type=Path)
    parser.add_argument("--out-dir", required=True, type=Path)
    parser.add_argument("--name", required=True)
    parser.add_argument("--foot-set", type=Path)
    args = parser.parse_args()
    try:
        report = build(args.template, args.out_dir, args.name, args.foot_set)
    except (OSError, ValueError, zipfile.BadZipFile, zlib.error, EOFError) as exc:
        print(f"Rejected: {exc}", file=sys.stderr)
        return 2
    print(json.dumps(report, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
