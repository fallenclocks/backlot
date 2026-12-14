"""Replay trusted local Skyrim import settings, checking inputs and output bytes."""

import argparse
import hashlib
import json
from pathlib import Path
import zipfile

import numpy as np

from skyrim_nif import require


def digest(data):
    return hashlib.sha256(data).hexdigest()


def source(path, data, member=None):
    return dict(path=str(path.absolute()), member=member or path.name, sha256=digest(data))


def settings(sources, report, meshes, *, collapse, drop_degenerate, fit_hands):
    reports = report["parts"] if "parts" in report else {"mesh": report}
    return dict(version=1, sources=sources,
                options=dict(collapse=collapse, drop_degenerate=drop_degenerate, fit_hands=fit_hands,
                             meters_per_unit=report["meters_per_unit"]),
                shapes={role: item["shape"] for role, item in reports.items()},
                morph_map=report.get("mapped_morphs", {}),
                slider_pair_sha256=report.get("slider_pair_sha256"),
                output_sha256={role: digest(raw) for role, raw in meshes.items()})


def save(path, recipe):
    require(path.suffix.lower() == ".json", "Choose a new .json file for local settings.")
    for role, record in recipe["sources"].items():
        source_path(role, record)
    text = json.dumps(recipe, indent=2, allow_nan=False)
    with path.open("x", encoding="utf-8") as stream:
        stream.write(text + "\n")


def source_path(role, record):
    path, name = Path(record["path"]), record["member"]
    suffix = "." + role if role in ("tri", "osd") else ".nif"
    require(path.is_absolute() and not path.drive.startswith("\\\\")
            and path.suffix.lower() in (suffix, ".zip", ".rar", ".7z")
            and name.lower().endswith(suffix), f"Choose a local {suffix} file or archive for {role}")
    return path, name


def read_source(role, record):
    from skyrim_picker import read_member

    path, name = source_path(role, record)
    try:
        data = read_member(path, name)
        require(digest(data) == record["sha256"], "SHA-256 mismatch")
    except (OSError, ValueError, RuntimeError, zipfile.BadZipFile) as error:
        raise ValueError(f"{role} changed or unavailable. Review inputs and save new settings. "
                         f"{path} ({name}): {error}") from error
    return data


def replay(recipe, out=None):
    from import_skyrim_body import convert
    from skyrim_picker import save_mesh

    require(recipe["version"] == 1, "Unsupported settings version")
    sources = recipe["sources"]
    single = "mesh" in sources
    if single:
        require(set(sources) <= {"mesh", "skeleton", "tri", "osd"}
                and not ("tri" in sources and "osd" in sources), "Invalid mesh inputs")
    else:
        require(set(sources) == {"body", "hands", "feet", "skeleton"}, "Invalid parts inputs")

    options = recipe["options"]
    flags = {"collapse", "fit_hands", "drop_degenerate"}
    require(set(options) == flags | {"meters_per_unit"}
            and all(isinstance(options[k], bool) for k in flags)
            and type(options["meters_per_unit"]) in (int, float), "Invalid conversion options")
    shapes = recipe["shapes"]
    data = {role: read_source(role, record) for role, record in sources.items()}
    if single:
        raw, report = convert(data.pop("mesh"), shape=shapes["mesh"], **options, **data,
                              morph_map=recipe["morph_map"], expect_slider_pair=recipe["slider_pair_sha256"])
        meshes = {"mesh": raw}
    else:
        from skyrim_parts import convert_parts, save_parts
        meshes, report = convert_parts(**data, **options, body_shape=shapes["body"],
                                       hand_shape=shapes["hands"], foot_shape=shapes["feet"])
    require({role: digest(raw) for role, raw in meshes.items()} == recipe["output_sha256"],
            "Output changed. Check importer version and settings before exporting again.")
    if out:
        if single:
            save_mesh(out, meshes["mesh"])
        else:
            save_parts(out, meshes)
    if not single and "body_set" in recipe:
        from skyrim_materials import stage
        stage(recipe, data, meshes, out)
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("settings", type=Path)
    parser.add_argument("--out", type=Path, help="new .bmesh or parts directory (default: verify only)")
    args = parser.parse_args()
    try:
        recipe = json.loads(args.settings.read_text(encoding="utf-8"))
        if args.out and "body_set" in recipe:
            from skyrim_parts_picker import export
            print(export(recipe, args.out.absolute().parent, args.out.name, False))
        else:
            print(json.dumps(replay(recipe, args.out), indent=2, allow_nan=False))
    except (OSError, ValueError, OverflowError, np.linalg.LinAlgError) as error:
        parser.error(str(error))
    except (KeyError, TypeError, AttributeError) as error:
        parser.error(f"Invalid local settings: {error}")


if __name__ == "__main__":
    main()
