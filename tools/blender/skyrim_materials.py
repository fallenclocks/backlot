"""Local Skyrim SE body materials. Only read an explicitly selected skin source."""

import json
import math
from pathlib import Path, PureWindowsPath
import re
import shutil
import stat
import struct
import zipfile

import numpy as np

from backlot_body_kit import decode_bmesh_bytes, RAGE9_BIPED_V1_EXTENDED_BONE_IDS
from skyrim_nif import MAX_BYTES, Nif, require
from skyrim_picker import _tar, read_member
from skyrim_recipe import digest


ROLES = ("body", "hands", "feet")
SLOTS = {"diffuse": 0, "normal": 1, "subsurface": 2, "specular": 7}
MANIFEST = "body-set.json"
MAX_DDS = 96 * 1024 * 1024  # 8192² BC7 with mipmaps
MAX_MANIFEST = 128 * 1024


def relative(name):
    path = name.replace("\\", "/")
    require(0 < len(path) <= 512 and not re.search(r'[\x00-\x1f<>:"|?*]', path)
            and all(p and p != "." and not p.endswith((" ", ".")) and
                    not PureWindowsPath(p).is_reserved() for p in path.split("/")),
            f"Unsafe texture path: {name!r}")
    return path.casefold()


def shader(data, shape):
    nif = Nif(data)
    choices = [i for i, name in nif.objects("BSTriShape") if name == shape]
    require(len(choices) == 1, "Expected one selected shape")
    obj, _ = nif.av_object(choices[0], "BSTriShape")
    obj.take(20)  # bounds and skin instance
    ref = obj.read("i")
    if ref == -1:
        return [], "none"
    prop = nif.block(ref, "BSLightingShaderProperty")
    prop.take(8)  # shader type and name
    prop.take(4 * prop.read() + 4)  # extra data and controller
    flags, _ = prop.read("II")
    require(prop.read("4f") == (0., 0., 1., 1.), "Unsupported texture UV transform")
    texture = nif.block(prop.read(), "BSShaderTextureSet")
    require(texture.read() == 9, "Expected nine SSE texture slots")
    names = [texture.text() for _ in range(9)]
    texture.done()
    for name in filter(None, names):
        require(relative(name).endswith(".dds"), "Expected relative DDS reference")
    return names, "model" if flags & (1 << 12) else "tangent"


def dds(data):
    require(len(data) >= 128 and data[:4] == b"DDS ", "Invalid DDS header")
    size, flags, h, w, linear_size, depth, levels = struct.unpack_from("<7I", data, 4)
    pf, kind, code = struct.unpack_from("<II4s", data, 76)
    caps, caps2 = struct.unpack_from("<II", data, 108)
    require(size == 124 and flags & 0x1007 == 0x1007 and pf == 32 and kind & 4 and
            caps & 0x1000 and not caps2 and depth <= 1 and 0 < max(w, h) <= 8192 and
            min(w, h) and levels <= max(w, h).bit_length(), "Invalid 2D DDS layout")
    offset = 128
    formats = {b"DXT1": "BC1", b"DXT3": "BC2", b"DXT5": "BC3",
               b"ATI1": "BC4", b"ATI2": "BC5", b"BC5U": "BC5"}
    fmt = formats.get(code)
    if code == b"DX10":
        require(len(data) >= 148, "Truncated DX10 DDS")
        identifier, dimension, misc, count, _ = struct.unpack_from("<5I", data, 128)
        require(dimension == 3 and not misc and count == 1, "Expected a single 2D texture")
        fmt = {71: "BC1", 72: "BC1_sRGB", 74: "BC2", 75: "BC2_sRGB", 77: "BC3",
               78: "BC3_sRGB", 80: "BC4", 83: "BC5", 98: "BC7", 99: "BC7_sRGB"}.get(identifier)
        offset = 148
    require(fmt, "Unsupported DDS compression")
    block = 8 if fmt.startswith(("BC1", "BC4")) else 16
    require(not flags & 0x80000 or linear_size == ((w + 3) // 4) * ((h + 3) // 4) * block,
            "Invalid DDS top-level size")
    require(levels <= 1 or flags & 0x20000 and caps & 0x400008 == 0x400008, "Invalid mip flags")
    levels = levels or 1
    for i in range(levels):
        offset += ((max(w >> i, 1) + 3) // 4) * ((max(h >> i, 1) + 3) // 4) * block
    require(offset == len(data), "DDS mip payload size mismatch")
    return dict(width=w, height=h, levels=levels, format=fmt)


def regular(path, limit):
    info = path.lstat()
    require(stat.S_ISREG(info.st_mode) and not getattr(info, "st_file_attributes", 0) &
            stat.FILE_ATTRIBUTE_REPARSE_POINT and 0 < info.st_size <= limit,
            f"Expected bounded regular file: {path.name}")
    with path.open("rb") as file:
        raw = file.read(limit + 1)
    require(len(raw) == info.st_size, "File changed while reading")
    return raw


def skin_index(path):
    require(path.is_absolute() and not str(path).replace("/", "\\").startswith("\\\\"),
            "Choose a local texture folder or archive")
    require(not getattr(path.lstat(), "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT
            and not path.is_symlink(), "Choose the skin source directly")
    if path.is_dir():
        def walk(root, depth=0):
            require(depth < 48, 'Skin folder too deeply nested')
            for entry in root.iterdir():
                info = entry.lstat()
                require(not stat.S_ISLNK(info.st_mode) and not getattr(info, "st_file_attributes", 0)
                        & stat.FILE_ATTRIBUTE_REPARSE_POINT, "Links in texture folder")
                if stat.S_ISDIR(info.st_mode):
                    yield from walk(entry, depth + 1)
                else:
                    yield entry.relative_to(path).as_posix()
        items = walk(path)
    elif path.suffix.lower() == ".zip":
        with zipfile.ZipFile(path) as archive:
            items = archive.namelist()
    else:
        require(path.suffix.lower() in (".rar", ".7z"), "Choose a ZIP, RAR, 7z or texture folder")
        items = _tar(path).decode("utf-8").splitlines()
    index = {}
    for i, item in enumerate(items):
        require(i < 65536, "Choose a smaller skin source")
        if item.casefold().endswith(".dds"):
            key = relative(item)
            require(key not in index, f"Duplicate skin file: {item}")
            index[key] = item
    return index


def resolve(path, index, name):
    ref = relative(name)
    choices = [v for k, v in index.items() if k == ref or k.endswith("/" + ref)]
    require(len(choices) == 1, f"Expected one match for {name}, found {len(choices)}. "
            "Choose a single skin variant with its textures folder.")
    member = choices[0]
    return (regular(path / member, MAX_DDS) if path.is_dir()
            else read_member(path, member, max_bytes=MAX_DDS))


def surface_metadata(decoded):
    vertices = decoded["vertices"]
    triangles = np.array(decoded["indices"]).reshape(-1, 3)
    weights = np.array([v["bone_weights"] for v in vertices])
    bones = [bone for bone, _ in decoded["bones"]]
    require(len(set(bones)) == len(bones) and set(bones) <= set(RAGE9_BIPED_V1_EXTENDED_BONE_IDS.values())
            and (weights >= 0).all() and np.allclose(weights.sum(axis=1), 1., atol=1e-6, rtol=0.),
            "Invalid bone palette or non-normalized weights")
    uv = np.array([v["uv"] for v in vertices])[triangles]
    a, b = uv[:, 1] - uv[:, 0], uv[:, 2] - uv[:, 0]
    det = a[:, 0] * b[:, 1] - a[:, 1] * b[:, 0]
    # A face's geometric normal follows vertex order. The UV determinant is
    # the sign of dot(cross(N, dP/du), dP/dv) in that frame.
    return dict(material_ids=sorted({v["material_id"] for v in vertices}),
                tangent_faces=dict(positive=int(np.count_nonzero(det > 0)), negative=int(np.count_nonzero(det < 0)),
                                   degenerate=int(np.count_nonzero(det == 0))),
                bind_sha256=digest(json.dumps(decoded["bones"], allow_nan=False).encode()))


def package(settings, inputs, meshes, sex, skin=None, directory=None):
    index = skin_index(skin) if skin else {}
    parts, cache = {}, {}
    for role in ROLES:
        shape = settings["shapes"][role]
        refs, space = shader(inputs[role], shape)
        textures = {}
        for semantic, slot in SLOTS.items():
            source = (refs[slot] or None) if refs else None
            item = textures[semantic] = dict(status="neutral", source=source)
            if skin and source:
                filename = f"{role}-{semantic}.dds"
                if source not in cache:
                    raw = resolve(skin, index, source)
                    cache[source] = dict(sha256=digest(raw), **dds(raw)), filename
                    if directory:
                        (directory / filename).write_bytes(raw)
                    del raw
                metadata, original = cache[source]
                if directory and original != filename:
                    shutil.copyfile(directory / original, directory / filename)
                item.update(metadata, status="resolved", file=filename)
        require(not skin or textures["diffuse"]["status"] == "resolved",
                f"No diffuse reference for {role}. Choose neutral or another shape.")
        parts[role] = dict(file=f"{role}.bmesh", sha256=digest(meshes[role]), shape=shape,
                           source_sha256=digest(inputs[role]), textures=textures,
                           shader_slots=refs, normal_space=space,
                           **surface_metadata(decode_bmesh_bytes(meshes[role])))
    weight = re.search(r"_([01])\.nif$", settings["sources"]["body"]["member"], re.I)
    return dict(schema_version=1, sex=sex, weight=int(weight[1]) if weight else None,
                skeleton_sha256=digest(inputs["skeleton"]), meters_per_unit=settings["options"]["meters_per_unit"],
                uv_origin="top-left", mode="textured" if skin else "neutral", parts=parts)


def encode(manifest):
    return (json.dumps(manifest, sort_keys=True, indent=2, allow_nan=False) + "\n").encode()


def verify(directory, expected=None):
    raw = regular(directory / MANIFEST, MAX_MANIFEST)
    require(expected is None or digest(raw) == expected, "Body set identity changed")
    try:
        manifest = json.loads(raw)
        require(raw == encode(manifest) and manifest["schema_version"] == 1 and
                manifest["sex"] in ("female", "male") and manifest["weight"] in (None, 0, 1)
                and manifest["mode"] in ("neutral", "textured") and manifest["uv_origin"] == "top-left"
                and re.fullmatch("[a-f0-9]{64}", manifest["skeleton_sha256"])
                and math.isfinite(manifest["meters_per_unit"]) and manifest["meters_per_unit"] > 0
                and set(manifest["parts"]) == set(ROLES), "Invalid body set")
        for role, part in manifest["parts"].items():
            filename = f"{role}.bmesh"
            mesh = regular(directory / filename, MAX_BYTES)
            require(part["file"] == filename and digest(mesh) == part["sha256"]
                    and re.fullmatch("[a-f0-9]{64}", part["source_sha256"])
                    and part["shape"] and set(part["textures"]) == set(SLOTS), f"Invalid {role}")
            metadata = surface_metadata(decode_bmesh_bytes(mesh))
            require(all(part[k] == v for k, v in metadata.items()), f"{role} surface changed")
            refs = part["shader_slots"]
            require(len(refs) in (0, 9) and all(relative(v).endswith(".dds") for v in refs if v)
                    and part["normal_space"] in ("model", "tangent", "none"), "Invalid shader")
            for semantic, slot in SLOTS.items():
                item = part["textures"][semantic]
                ref = (refs[slot] or None) if refs else None
                if manifest["mode"] == "neutral" or not ref:
                    require((manifest["mode"] == "neutral" or semantic != "diffuse")
                            and item == dict(status="neutral", source=ref), "Invalid fallback")
                else:
                    filename = f"{role}-{semantic}.dds"
                    data = regular(directory / filename, MAX_DDS)
                    require(item == dict(status="resolved", file=filename, source=ref,
                                         sha256=digest(data), **dds(data)), f"{filename} changed")
                    del data
    except (TypeError, KeyError, AttributeError, OverflowError, RecursionError) as exc:
        raise ValueError("Malformed body set") from exc
    return digest(raw)


def stage(settings, inputs, meshes, directory):
    skin = settings["skin"]
    checked = settings["body_set"]
    current = package(settings, inputs, meshes, checked["sex"], Path(skin) if skin else None, directory)
    require(current == checked, "Materials changed. Check the set again.")
    if directory:
        (directory / MANIFEST).write_bytes(encode(current))
        verify(directory, digest(encode(checked)))


def summary(manifest):
    lines = ["DDS maps verified" if manifest["mode"] == "textured" else "Neutral materials · no DDS files"]
    for role, part in manifest["parts"].items():
        lines.append(f"{role.title()} · {part['shape']} · {part['normal_space']} normals")
        if any(v and i not in SLOTS.values() for i, v in enumerate(part["shader_slots"])):
            lines.append("  Additional shader slots recorded as references only.")
        for semantic, item in part["textures"].items():
            info = (f"{item['width']}×{item['height']} {item['format']}"
                    if item["status"] == "resolved" else "neutral")
            lines.append(f"  {semantic}: {info}   {item['source'] or 'no reference'}")
    return "\n".join(lines)
