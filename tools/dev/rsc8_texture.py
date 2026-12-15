"""Offline, single-profile RSC8 texture experiment. No game installation access."""
import argparse
import hashlib
import io
import json
from pathlib import Path
import re
import stat
import struct
import sys
import zipfile
import zlib

SYSTEM = 0x150
GRAPHICS = 0x60000
WIDTHS = (512, 256, 128, 64, 32, 16, 8, 4)
PIXELS = sum(w * w for w in WIDTHS)
MAX_YTD = 512 * 1024
FORMATS = {77: "BC3_UNORM", 98: "BC7_UNORM", 99: "BC7_UNORM_SRGB"}


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def joaat(name):
    h = 0
    for byte in name.lower().encode("ascii"):
        h = (h + byte) * 1025 & 0xffffffff
        h ^= h >> 6
    h = h * 9 & 0xffffffff
    return ((h ^ (h >> 11)) * 32769) & 0xffffffff


def read(path, limit):
    info = path.lstat()
    require(stat.S_ISREG(info.st_mode) and not getattr(info, "st_file_attributes", 0) & 0x400,
            "Not a regular input")
    require(0 < info.st_size <= limit, "Input size out of bounds")
    with path.open("rb") as src:
        data = src.read(info.st_size + 1)
    require(len(data) == info.st_size, "Input changed during read")
    return data


def resource(path):
    if path.suffix.lower() == ".ytd":
        return read(path, MAX_YTD), {}
    require(path.suffix.lower() == ".zip", "Expected .zip or .ytd")
    data = read(path, 8 << 20)
    # Never extract names or inflate the other resources.
    with zipfile.ZipFile(io.BytesIO(data)) as z:
        entries = z.infolist()
        require(len(entries) <= 64 and sum(a.file_size for a in entries) <= 32 << 20,
                "Archive exceeds limits")
        names, candidates = set(), []
        for a in entries:
            name = a.orig_filename
            require(name == a.filename and "\\" not in name and ":" not in name
                    and all(c.isprintable() for c in name)
                    and all(x not in ("", ".", "..") and not x.endswith((" ", "."))
                            for x in name.removesuffix("/").split("/"))
                    and not stat.S_ISLNK(a.external_attr >> 16)
                    and name.casefold() not in names, "Unsafe or duplicate member")
            names.add(name.casefold())
            if not name.lower().endswith(".ytd"):
                continue
            require(not a.flag_bits & 1 and len(candidates) < 2
                    and a.compress_type in (zipfile.ZIP_STORED, zipfile.ZIP_DEFLATED)
                    and 16 < a.file_size <= MAX_YTD and a.compress_size > 0,
                    "Unsupported archive member")
            with z.open(a) as member:
                raw = member.read(MAX_YTD + 1)
            require(len(raw) == a.file_size, "Short archive member")
            candidates.append(raw)
        require(candidates and len(set(candidates)) == 1, "Missing or ambiguous YTD")
    return candidates[0], {"archive_sha256": sha(data), "identical_members": len(candidates)}


def block_means(data):
    """BC3 color blocks always use four RGB565 interpolants. No image output."""
    def rgb(w):
        return (w >> 11) * 255 // 31, (w >> 5 & 63) * 255 // 63, (w & 31) * 255 // 31

    for _, a, b, selectors in struct.iter_unpack("<QHHI", data):
        count = [0] * 4
        for _ in range(16):
            count[selectors & 3] += 1
            selectors >>= 2
        yield tuple((x * count[0] + y * count[1] + ((2*x+y)//3) * count[2]
                     + ((x+2*y)//3) * count[3]) // 16 for x, y in zip(rgb(a), rgb(b)))


def mip_errors(levels):
    """Test row-major placement by predicting each next level's block averages."""
    previous = list(block_means(levels[0]))
    errors = []
    for w, data in zip(WIDTHS[1:], levels[1:]):
        n = w // 4
        current = list(block_means(data))
        error = 0
        for i, value in enumerate(current):
            k = 4 * n * (i // n) + 2 * (i % n)
            four = zip(previous[k], previous[k+1], previous[k+2*n], previous[k+2*n+1])
            error += sum(abs(sum(channel)//4 - x) for channel, x in zip(four, value))
        errors.append(round(error / (3*n*n), 3))
        previous = current
    return errors


def parse(raw):
    require(16 < len(raw) <= MAX_YTD, "Invalid resource size")
    magic, version, s, g = struct.unpack_from("<4I", raw)
    require((magic, version, s & 15, g & 15) == (0x38435352, 2, 0, 2)
            and (s & ~15, g & ~15) == (SYSTEM, GRAPHICS), "Unsupported RSC8 profile")
    decoder = zlib.decompressobj(-15)
    body = decoder.decompress(raw[16:], SYSTEM + GRAPHICS + 1)
    require(decoder.eof and not decoder.unused_data and not decoder.unconsumed_tail
            and len(body) == SYSTEM + GRAPHICS, "Bad raw deflate length or trailer")
    meta = body[:SYSTEM]

    def ptr(i):
        return struct.unpack_from("<Q", meta, i)[0]

    # Only the observed one-page, one-entry dictionary and descriptor layout.
    for i, value in ((8, 0x500000f0), (0x18, 1), (0x20, 0x50000140),
                     (0x28, 0x10001), (0x30, 0x50000130), (0x38, 0x10001),
                     (0x68, 0x50000110), (0x70, 0x500000a8), (0x78, 0x60000000),
                     (0xf8, 0x101), (0x130, 0x50000040)):
        require(ptr(i) == value, f"Dictionary or pointer mismatch at {i:#x}")
    require(all(0x100000000 <= ptr(i) < 0x200000000 and ptr(i) % 8 == 0
                for i in (0x40, 0xa8)), "Unsupported object tags")
    for i, j in ((0, 8), (0x10, 0x18), (0x80, 0xa8), (0xb0, 0xb8), (0xc8, 0xf8),
                 (0x100, 0x110), (0x138, 0x140), (0x144, SYSTEM)):
        require(not any(meta[i:j]), "Unexpected extra metadata")
    require(struct.unpack_from("<4I", meta, 0x48) == (0x5600, 16, 0x18008002, 0)
            and struct.unpack_from("<HHHB", meta, 0x58) == (512, 512, 1, 1)
            and struct.unpack_from("<4H", meta, 0x60) == (13, 8, 0, 1)
            and (ptr(0xb8), ptr(0xc0)) == (0x401, 5), "Unsupported texture layout")
    dxgi = meta[0x5f]
    require(dxgi in FORMATS, "Unsupported DXGI")
    name, sep, pad = meta[0x110:0x130].partition(b"\0")
    require(sep and not any(pad) and re.fullmatch(rb"[a-z][a-z0-9_]{0,30}", name),
            "Bad texture name slot")
    name = name.decode("ascii")
    require(joaat(name) == ptr(0x140), "Name hash mismatch")
    mips, parts = [], []
    offset = 0
    for w in WIDTHS:
        level = body[SYSTEM+offset:SYSTEM+offset+w*w]
        if dxgi in (98, 99):
            require(all(level[::16]), "Invalid BC7 block mode")
        parts.append(level)
        mips.append(dict(width=w, height=w, offset=offset, bytes=len(level), sha256=sha(level)))
        offset += w*w
    require(not any(body[SYSTEM+offset:]), "Nonzero graphics padding")
    report = dict(name=name, joaat=f"{joaat(name):08x}", dxgi=dxgi, format=FORMATS[dxgi],
                  bytes=len(raw), sha256=sha(raw), system_bytes=SYSTEM,
                  graphics_bytes=GRAPHICS, pixels_sha256=sha(body[SYSTEM:SYSTEM+offset]), mips=mips)
    if dxgi == 77:
        report["mip_rgb_mae"] = mip_errors(parts)
    return body, report


def inspect(path):
    raw, source = resource(path)
    return {**source, **parse(raw)[1]}


def checker():
    """Two-color BC3 checker with an asymmetric corner and edge marker."""
    levels = []
    for w in WIDTHS:
        rows = []
        for y in range(w):
            bits = 0
            for x in range(w):
                u, v = x * 8 // w, y * 8 // w
                bit = ((u ^ v) & 1) if v >= 2 or u >= 3 else 1
                if v == 7 and u >= 4:
                    bit = 0
                bits |= bit << (2*x)
            rows.append(bits)
        packed = bytearray()
        for y in range(0, w, 4):
            for x in range(0, w, 4):
                selectors = sum(((rows[y+r] >> (2*x)) & 255) << (8*r) for r in range(4))
                packed += struct.pack("<QHHI", 0xffff, 0xf964, 0x05de, selectors)
        levels.append(bytes(packed))
    return b"".join(levels)


def dds_chain(path):
    data = read(path, 96 << 20)
    require(len(data) >= 148, "Short DDS")
    words = struct.unpack_from("<37I", data)
    height, width, levels, dxgi = words[3], words[4], words[7], words[32]
    require(words[:3] == (0x20534444, 124, 0xa1007) and words[6] in (0, 1)
            and words[19:22] == (32, 4, 0x30315844)
            and words[27:32] == (0x401008, 0, 0, 0, 0)
            and dxgi in (98, 99) and words[33:36] == (3, 0, 1)
            and words[36] in (0, 1), "Expected 2D single-surface DX10 BC7 DDS")
    require(width == height,
            f"Unsupported {width}x{height} DDS: need square BC7 mips from 512x512 to 4x4")
    require(512 <= width <= 8192 and not width & (width-1) and words[5] == width*width
            and width.bit_length()-2 <= levels <= width.bit_length(), "Invalid DDS dimensions or levels")
    offsets, cursor = [], 148
    for level in range(levels):
        n = width >> level
        end = cursor + max(n, 4)**2
        if 4 <= n <= 512:
            offsets.append((cursor, end))
        cursor = end
    require(cursor == len(data) and len(offsets) == 8, "DDS chain length mismatch")
    parts = [data[a:b] for a, b in offsets]
    require(all(all(level[::16]) for level in parts), "Invalid BC7 mode in selected mip")
    return dxgi, b"".join(parts), dict(dds_sha256=sha(data), dds_width=width, dds_height=height,
                                      dds_mip_sha256=[sha(level) for level in parts])


def output_path(folder, name):
    require(re.fullmatch(r"bl_[a-z0-9][a-z0-9_]{0,27}", name) and joaat(name) != 0,
            "Output name must be bl_ plus 1-28 lowercase ASCII letters, digits or underscores")
    info = folder.lstat()
    require(stat.S_ISDIR(info.st_mode) and not getattr(info, "st_file_attributes", 0) & 0x400,
            "Use an existing regular output directory")
    for entry in folder.iterdir():
        if entry.suffix.lower() == ".ytd":
            require(entry.stem.isascii() and joaat(entry.stem) != joaat(name),
                    "Output name or hash collision")
    return folder / (name + ".ytd")


def build(template, name, folder, dds=None):
    target = output_path(folder, name)
    raw, sources = resource(template)
    original, info = parse(raw)
    require(info["dxgi"] == 77 and max(info["mip_rgb_mae"]) <= 8,
            "Template must have a coherent row-major BC3 mip chain")
    require(joaat(name) != joaat(info["name"]), "Template name/hash collision")
    sources["template_sha256"] = info["sha256"]
    if dds is None:
        dxgi, pixels = 77, checker()
        sources["generator"] = "asymmetric-bc3-v1"
    else:
        dxgi, pixels, details = dds_chain(dds)
        sources.update(details)
    require(len(pixels) == PIXELS, "Unexpected mip span")
    body = bytearray(original)
    body[0x110:0x130] = name.encode("ascii").ljust(32, b"\0")
    struct.pack_into("<I", body, 0x140, joaat(name))
    body[0x5f] = dxgi
    body[SYSTEM:SYSTEM+PIXELS] = pixels
    compressor = zlib.compressobj(level=9, wbits=-15)
    result = raw[:16] + compressor.compress(body) + compressor.flush()
    decoded, report = parse(result)
    require(decoded == body and report["name"] == name and report["dxgi"] == dxgi
            and report["pixels_sha256"] == sha(pixels), "Failed resource round trip")
    if dds is not None:
        require([m["sha256"] for m in report["mips"]] == sources["dds_mip_sha256"],
                "Round trip changed a DDS mip")
    with target.open("xb") as dst:
        require(dst.write(result) == len(result), "Incomplete output write")
    require(inspect(target) == report, "Written resource did not round trip")
    return {"output": str(target), "sources": sources, "resource": report}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(required=True, dest="command")
    commands.add_parser("inspect").add_argument("template", type=Path)
    make = commands.add_parser("build")
    make.add_argument("template", type=Path)
    make.add_argument("--out-dir", required=True, type=Path)
    make.add_argument("--name", required=True)
    make.add_argument("--dds", type=Path)
    args = parser.parse_args(argv)
    try:
        result = (inspect(args.template) if args.command == "inspect"
                  else build(args.template, args.name, args.out_dir, args.dds))
    except (ValueError, OSError, zipfile.BadZipFile, zlib.error, EOFError) as exc:
        print(f"Rejected: {exc}", file=sys.stderr)
        return 2
    print(json.dumps(result, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
