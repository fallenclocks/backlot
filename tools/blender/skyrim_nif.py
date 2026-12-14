"""Bounded readers for Skyrim SE skin partitions and RaceMenu position morphs.

Layout reference: https://github.com/niftools/nifxml/blob/develop/nif.xml
Only follow references needed for the selected mesh. Never load plugins or textures.
"""

import struct

import numpy as np


MAX_BYTES = 64 * 1024 * 1024
NODES = ("NiNode", "BSFadeNode")


def require(ok, message):
    if not ok:
        raise ValueError(message)


class Reader:
    def __init__(self, data):
        require(len(data) <= MAX_BYTES, "input exceeds 64 MiB")
        self.data = memoryview(data)
        self.offset = 0

    def take(self, size):
        end = self.offset + size
        require(end <= len(self.data), "truncated input")
        value = self.data[self.offset:end]
        self.offset = end
        return value

    def read(self, fmt="I"):
        layout = struct.Struct("<" + fmt)
        result = layout.unpack(self.take(layout.size))
        return result[0] if len(result) == 1 else result

    def text(self, fmt="I"):
        return bytes(self.take(self.read(fmt))).decode("utf-8")

    def array(self, dtype, n):
        return np.frombuffer(self.take(n * np.dtype(dtype).itemsize), dtype)

    def done(self):
        require(self.offset == len(self.data), "unexpected trailing data")


def transform(r, *, skin=False):
    # NiTransform in NiSkinData stores rotation first, unlike NiAVObject.
    values = np.array(r.read("13f"))
    rotation = (values[:9] if skin else values[3:12]).reshape(3, 3)
    require(np.isfinite(values).all() and values[12] > 0
            and np.allclose(rotation.T @ rotation, np.eye(3), atol=0.001)
            and np.linalg.det(rotation) > 0, "invalid bind transform")
    result = np.eye(4)
    result[:3, :3] = rotation * values[12]
    result[:3, 3] = values[9:12] if skin else values[:3]
    return result


class Nif:
    def __init__(self, data):
        r = Reader(data)
        header = b"Gamebryo File Format, Version 20.2.0.7\n"
        require(r.take(len(header)) == header, "expected Gamebryo 20.2.0.7 NIF")
        version, endian, user, count, stream = r.read("IBIII")
        require((version, endian, user, stream) == (0x14020007, 1, 12, 100),
                "only little-endian Skyrim SE NIF (12/100) supported")
        require(0 < count <= 65535, "invalid block count")
        for _ in range(3):
            r.take(r.read("B"))
        types = [r.text() for _ in range(r.read("H"))]
        indices = r.array("<u2", count)
        require(indices.max() < len(types), "bad block type")
        sizes = r.array("<u4", count)
        n, _ = r.read("II")
        require(n <= 65535, "too many strings")
        self.names = [r.text() for _ in range(n)]
        require(r.read() == 0, "NIF groups unsupported")
        self.blocks = [(types[k], r.take(int(size))) for k, size in zip(indices, sizes)]
        roots = r.array("<u4", r.read())
        require(len(roots) and roots.max() < count, "invalid scene roots")
        self.roots = set(roots)
        r.done()

    def block(self, index, *types):
        require(0 <= index < len(self.blocks) and self.blocks[index][0] in types,
                f"bad reference {index}, expected {types}")
        return Reader(self.blocks[index][1])

    def name(self, index):
        ident = self.block(index, *NODES, "BSTriShape").read()
        require(ident < len(self.names), "bad name index")
        return self.names[ident]

    def objects(self, *types):
        return [(i, self.name(i)) for i, (kind, _) in enumerate(self.blocks) if kind in types]

    def av_object(self, index, *types):
        r = self.block(index, *types)
        r.take(4)  # name
        r.take(4 * r.read() + 8)  # extra data refs, controller, flags
        matrix = r.take(52)
        r.take(4)  # collision object
        return r, matrix

    def skeleton(self, wanted):
        nodes = dict(self.objects(*NODES))
        local, parents = {}, {}
        for i in nodes:
            r, local[i] = self.av_object(i, *NODES)
            for child in r.array("<i4", r.read()):
                if child in nodes:
                    require(child not in parents, "multiple skeleton parents")
                    parents[child] = i
        world = {}
        result = {}
        for i, name in nodes.items():
            if name not in wanted:
                continue
            chain = []
            j = i
            while j is not None and j not in world:
                require(len(chain) < 256 and j not in chain, "invalid skeleton hierarchy")
                chain.append(j)
                if j not in parents:
                    require(j in self.roots, f"detached skeleton chain for {name}")
                j = parents.get(j)
            matrix = world.get(j, np.eye(4))
            for j in reversed(chain):
                matrix = matrix @ transform(Reader(local[j]))
                world[j] = matrix
            require(name not in result, f"ambiguous skeleton bone {name}")
            require(np.isfinite(world[i]).all(), "non-finite skeleton bind")
            result[name] = world[i]
        return result

    def mesh(self, shape):
        choices = self.objects("BSTriShape")
        matches = [(i, name) for i, name in choices if shape is None or shape == name]
        if len(matches) != 1:
            preview = [name[:128] for _, name in choices[:32]]
            raise ValueError(f"select one BSTriShape with --shape ({len(choices)} found): {preview}")
        i, name = matches[0]
        r, shape_transform = self.av_object(i, "BSTriShape")
        transform(Reader(shape_transform))  # skin data supplies the actual bind
        r.take(16)  # bounds
        instance = self.block(r.read(), "NiSkinInstance", "BSDismemberSkinInstance")
        r.take(8)  # shader and alpha property
        descriptor = r.read("Q")
        require(r.read("HHI") == (0, 0, 0), "inline geometry unsupported")
        data, partition, root, count = instance.read("4I")
        self.block(root, *NODES)
        require(0 < count <= 256, "invalid skin bone count")
        bones = []
        for ref in instance.array("<u4", count):
            self.block(ref, *NODES)
            bones.append(self.name(ref))
        require(len(set(bones)) == count, "duplicate skin bone name")

        r = self.block(data, "NiSkinData")
        # Global-to-skin and skin-to-bone are inverse rest transforms.
        to_world = np.linalg.inv(transform(r, skin=True))
        require(r.read() == count, "inconsistent skin bone count")
        has_weights = r.read("B")
        binds = {}
        for bone in bones:
            binds[bone] = to_world @ np.linalg.inv(transform(r, skin=True))
            r.take(16)  # bound
            n = r.read("H")
            if has_weights:
                r.take(6 * n)  # redundant NiSkinData weights
        r.done()
        geometry = read_partitions(self.block(partition, "NiSkinPartition"), descriptor, count)
        return name, to_world, binds, geometry


def read_partitions(r, descriptor, bone_count):
    count, size, stride, desc = r.read("IIIQ")
    # Standard SSE full position + UV, optional normal/tangent and color, four skin slots.
    layouts = {0x4300050000408: 32, 0x6300065000409: 36,
               0x5B0007065040A: 40, 0x7B0008765040B: 44}
    require(desc == descriptor and stride == layouts.get(desc) and size % stride == 0,
            f"unsupported skin vertex layout {desc:#x}, stride {stride}")
    n = size // stride
    require(0 < n <= 65535 and 0 < count <= 256, "invalid vertex or partition count")
    raw = r.take(size)

    def field(offset, components, dtype):
        return np.ndarray((n, components), dtype, raw, offset, (stride, np.dtype(dtype).itemsize))

    pos = field(0, 3, "<f4").astype(float)
    uv = field(16, 2, "<f2")
    # In the 36-byte layout the four bytes after UV are color, not a normal.
    normals = field(20, 3, "u1") / 127.5 - 1 if desc & (1 << 47) else None
    weights = field(stride - 12, 4, "<f2").astype(float)
    ids = field(stride - 4, 4, "u1")
    require(np.isfinite(pos).all() and np.isfinite(uv).all(), "non-finite vertex")
    require(np.isfinite(weights).all() and (weights >= 0).all() and (weights.sum(1) > 0).all(),
            "invalid or unweighted vertex")
    require((ids[weights > 0] < bone_count).all(), "skin bone index out of bounds")

    faces = []
    total = 0
    for _ in range(count):
        nv, nt, nb, strips, slots = r.read("5H")
        total += nt
        require(nv and nt and nb and not strips and slots == 4 and total <= 1_000_000,
                "expected nonempty four-weight triangle partitions")
        require(r.array("<u2", nb).max() < bone_count, "invalid partition bone")
        require(r.read("B"), "missing vertex map")
        vertex_map = r.array("<u2", nv)
        require(vertex_map.max() < n, "invalid vertex map")
        if r.read("B"):
            r.take(16 * nv)
        require(r.read("B"), "missing faces")
        r.take(6 * nt)  # legacy partition triangles
        if r.read("B"):
            r.take(4 * nv)
        r.take(2)  # LOD and global VB
        require(r.read("Q") == desc, "inconsistent partition descriptor")
        # SSE true triangles and packed bone indices already use global indices.
        triangles = r.array("<u2", nt * 3).reshape(-1, 3)
        require(triangles.max() < n and np.isin(triangles, vertex_map).all(),
                "triangle index outside partition vertex map")
        faces.append(triangles)
    r.done()
    faces = np.concatenate(faces)
    require((np.diff(np.sort(faces), axis=1) != 0).all(), "repeated triangle corner")
    return pos, uv, normals, weights, ids, faces


def read_tri(data, shape, vertex_count, mapping):
    """Read BodySlide TRIP (little endian). Never infer semantics from slider names."""
    r = Reader(data)
    require(r.take(4) == b"PIRT", "expected RaceMenu TRIP file")
    sliders, selected, shapes = [], {}, set()
    for _ in range(r.read("H")):
        name = r.text("B")
        require(name not in shapes, "duplicate TRI shape")
        shapes.add(name)
        seen = set()
        for _ in range(r.read("H")):
            key = r.text("B")
            require(key not in seen, "duplicate TRI slider")
            seen.add(key)
            scale, count = r.read("fH")
            records = r.array([("index", "<u2"), ("offset", "<i2", 3)], count)
            if name != shape:
                continue
            sliders.append(key)
            indices = records["index"]
            require(np.isfinite(scale) and (indices < vertex_count).all()
                    and len(np.unique(indices)) == count, "invalid TRI delta or vertex index")
            if key in mapping:
                require(count and scale > 0 and records["offset"].any(), "empty TRI morph")
                selected[key] = (indices, records["offset"] * float(scale))
    require(shape in shapes, "missing TRI shape")
    if r.offset < len(r.data):
        for _ in range(r.read("H")):
            r.text("B")
            for _ in range(r.read("H")):
                r.text("B")
                r.take(4)
                r.take(6 * r.read("H"))  # UV morph records
    r.done()
    require(selected.keys() == mapping.keys(), "missing mapped TRI slider")
    return sliders, selected


def read_osd(data, shape, vertex_count, mapping):
    """Read shape-prefixed BodySlide v1 datasets, only mapping explicit position offsets."""
    r = Reader(data)
    require(r.take(4) == b"\0DSO" and r.read() == 1, "expected BodySlide OSD v1")
    count = r.read()
    require(count <= 65535 and shape, "invalid OSD count or shape name")
    datasets, selected = set(), {}
    for _ in range(count):
        key = r.text("B")
        records = r.array([("index", "<u2"), ("offset", "<f4", 3)], r.read("H"))
        if not key.startswith(shape):
            continue
        require(key not in datasets, "duplicate OSD dataset")
        datasets.add(key)
        if key in mapping:
            ids, offsets = records["index"], records["offset"]
            require((ids < vertex_count).all() and len(np.unique(ids)) == len(ids)
                    and np.isfinite(offsets).all() and offsets.any(), "invalid OSD offsets")
            selected[key] = (ids, offsets)
    r.done()
    require(datasets and selected.keys() == mapping.keys(), "missing shape or mapped OSD dataset")
    return sorted(datasets), selected
