# Analyze private run_* captures produced by tools/capture/d3d9_geom/d3d9.dll.
#
# Computes plain-language summary geometry statistics (bounding height/width, vertex
# declaration semantics, ring counts, axial packing exponent, flare radius ratio, polar
# angle sweep, child launch angles/radii, leaf card spacing, horizontal UV mirroring,
# normal nz distribution, and pairwise leaf comparison) strictly from declared vertex
# semantics and actually referenced indices, without printing or exporting raw vertex tables.
from __future__ import annotations

import argparse
import json
import math
import struct
from dataclasses import dataclass
from pathlib import Path

D3DDECLTYPE_NAMES = {
    0: "FLOAT1",
    1: "FLOAT2",
    2: "FLOAT3",
    3: "FLOAT4",
    4: "D3DCOLOR",
    5: "UBYTE4",
    6: "SHORT2",
    7: "SHORT4",
    8: "UBYTE4N",
    9: "SHORT2N",
    10: "SHORT4N",
    11: "USHORT2N",
    12: "USHORT4N",
    13: "UDEC3",
    14: "DEC3N",
    15: "FLOAT16_2",
    16: "FLOAT16_4",
}

D3DDECLTYPE_SIZES = {
    0: 4,
    1: 8,
    2: 12,
    3: 16,
    4: 4,
    5: 4,
    6: 4,
    7: 8,
    8: 4,
    9: 4,
    10: 8,
    11: 4,
    12: 8,
    13: 4,
    14: 4,
    15: 4,
    16: 8,
}

D3DDECLUSAGE_NAMES = {
    0: "POSITION",
    1: "BLENDWEIGHT",
    2: "BLENDINDICES",
    3: "NORMAL",
    4: "PSIZE",
    5: "TEXCOORD",
    6: "TANGENT",
    7: "BINORMAL",
    8: "TESSFACTOR",
    9: "POSITIONT",
    10: "COLOR",
    11: "FOG",
    12: "DEPTH",
    13: "SAMPLE",
}

D3DPT_TRIANGLELIST = 4
D3DPT_TRIANGLESTRIP = 5
D3DPT_TRIANGLEFAN = 6

D3DFMT_INDEX16 = 101
D3DFMT_INDEX32 = 102

SUPPORTED_TOOLS = {"d3d9_geom/2"}
SUPPORTED_SCHEMA_VERSIONS = {2}
VALID_DONE_TOKENS = {"d3d9_geom/2 ok"}


@dataclass(frozen=True)
class DecodedVertex:
    pos: tuple[float, float, float]
    normal: tuple[float, float, float] | None = None
    uv0: tuple[float, float] | None = None
    wind4: tuple[float, float, float, float] | None = None


def expected_index_count(prim_type: int, prim_count: int) -> int:
    if prim_count <= 0:
        raise ValueError(f"prim_count must be positive, got {prim_count}")
    if prim_type == D3DPT_TRIANGLELIST:
        return prim_count * 3
    if prim_type in (D3DPT_TRIANGLESTRIP, D3DPT_TRIANGLEFAN):
        return prim_count + 2
    raise ValueError(f"Unsupported D3DPRIMITIVETYPE {prim_type} (only triangle list/strip/fan)")


def decode_triangles(prim_type: int, indices: list[int]) -> list[tuple[int, int, int]]:
    tris: list[tuple[int, int, int]] = []
    if prim_type == D3DPT_TRIANGLELIST:
        for i in range(0, len(indices) - 2, 3):
            a, b, c = indices[i], indices[i + 1], indices[i + 2]
            if a != b and b != c and a != c:
                tris.append((a, b, c))
    elif prim_type == D3DPT_TRIANGLESTRIP:
        for i in range(len(indices) - 2):
            a, b, c = (
                (indices[i], indices[i + 1], indices[i + 2])
                if (i % 2 == 0)
                else (indices[i], indices[i + 2], indices[i + 1])
            )
            if a != b and b != c and a != c:
                tris.append((a, b, c))
    elif prim_type == D3DPT_TRIANGLEFAN:
        if len(indices) >= 3:
            root = indices[0]
            for i in range(1, len(indices) - 1):
                b, c = indices[i], indices[i + 1]
                if root != b and b != c and root != c:
                    tris.append((root, b, c))
    else:
        raise ValueError(f"Unsupported D3DPRIMITIVETYPE {prim_type}")
    return tris


def format_declaration(decl: list[dict]) -> list[str]:
    out = []
    for e in decl:
        usage = D3DDECLUSAGE_NAMES.get(e.get("usage", -1), f"USAGE_{e.get('usage')}")
        u_idx = e.get("usage_index", 0)
        dtype = D3DDECLTYPE_NAMES.get(e.get("type", -1), f"TYPE_{e.get('type')}")
        off = e.get("offset", 0)
        stream = e.get("stream", 0)
        prefix = f"s{stream}:" if stream != 0 else ""
        out.append(f"{prefix}{usage}{u_idx}:{dtype}@{off}")
    return out


def parse_decl_semantics(decl: list[dict], stride: int) -> dict[tuple[str, int], tuple[int, int]]:
    if not decl:
        raise ValueError("Missing vertex declaration; refusing to guess vertex attribute offsets")
    sem_map: dict[tuple[str, int], tuple[int, int]] = {}
    for e in decl:
        stream = int(e.get("stream", -1))
        if stream != 0:
            raise ValueError(f"Unsupported non-zero vertex stream {stream} in declaration")
        dtype = int(e.get("type", -1))
        sz = D3DDECLTYPE_SIZES.get(dtype, 0)
        if sz == 0:
            raise ValueError(f"Unsupported D3DDECLTYPE {dtype} in declaration")
        off = int(e.get("offset", -1))
        if off < 0 or off + sz > stride:
            raise ValueError(f"Declaration element offset {off}+{sz} exceeds stride {stride}")
        usage = D3DDECLUSAGE_NAMES.get(int(e.get("usage", -1)))
        if usage is None:
            raise ValueError(f"Unknown D3DDECLUSAGE {e.get('usage')}")
        u_idx = int(e.get("usage_index", 0))
        key = (usage, u_idx)
        if key in sem_map:
            raise ValueError(f"Duplicate declaration semantic {usage}{u_idx}")
        sem_map[key] = (off, dtype)
    pos_spec = sem_map.get(("POSITION", 0))
    if pos_spec is None or pos_spec[1] not in (2, 3):  # FLOAT3 or FLOAT4
        raise ValueError("Declaration lacks FLOAT3/FLOAT4 POSITION0 semantic")
    return sem_map


def _unpack_vec3(buf: bytes, base: int, off: int, dtype: int) -> tuple[float, float, float] | None:
    pos = base + off
    if dtype == 2:  # FLOAT3
        x, y, z = struct.unpack_from("<3f", buf, pos)
        return (x, y, z)
    if dtype == 3:  # FLOAT4
        x, y, z, _ = struct.unpack_from("<4f", buf, pos)
        return (x, y, z)
    if dtype == 8:  # UBYTE4N (normal encoded in [0,1] -> [-1,1] only if caller expects unit; decode [0,1])
        a, b, c, _ = struct.unpack_from("<4B", buf, pos)
        return (a / 255.0, b / 255.0, c / 255.0)
    if dtype == 10:  # SHORT4N
        a, b, c, _ = struct.unpack_from("<4h", buf, pos)
        return (max(-1.0, a / 32767.0), max(-1.0, b / 32767.0), max(-1.0, c / 32767.0))
    return None


def _unpack_vec2(buf: bytes, base: int, off: int, dtype: int) -> tuple[float, float] | None:
    pos = base + off
    if dtype == 1:  # FLOAT2
        u, v = struct.unpack_from("<2f", buf, pos)
        return (u, v)
    if dtype == 2:  # FLOAT3
        u, v, _ = struct.unpack_from("<3f", buf, pos)
        return (u, v)
    if dtype == 3:  # FLOAT4
        u, v, _, _ = struct.unpack_from("<4f", buf, pos)
        return (u, v)
    if dtype == 15:  # FLOAT16_2
        u, v = struct.unpack_from("<2e", buf, pos)
        return (float(u), float(v))
    if dtype == 16:  # FLOAT16_4
        u, v, _, _ = struct.unpack_from("<4e", buf, pos)
        return (float(u), float(v))
    return None


def _unpack_vec4(buf: bytes, base: int, off: int, dtype: int) -> tuple[float, float, float, float] | None:
    pos = base + off
    if dtype == 3:  # FLOAT4
        a, b, c, d = struct.unpack_from("<4f", buf, pos)
        return (a, b, c, d)
    if dtype == 16:  # FLOAT16_4
        a, b, c, d = struct.unpack_from("<4e", buf, pos)
        return (float(a), float(b), float(c), float(d))
    return None


def unpack_declared_vertices(
    vb_bytes: bytes,
    offset: int,
    stride: int,
    count: int,
    decl: list[dict],
) -> list[DecodedVertex]:
    if offset < 0 or stride < 12 or stride % 4 != 0:
        raise ValueError(f"Invalid VB slice parameters: offset={offset}, stride={stride}")
    need = offset + count * stride
    if need > len(vb_bytes):
        raise ValueError(f"VB slice out of bounds: need {need} bytes, have {len(vb_bytes)}")
    sem = parse_decl_semantics(decl, stride)
    pos_off, pos_type = sem[("POSITION", 0)]
    norm_spec = sem.get(("NORMAL", 0))
    uv0_spec = sem.get(("TEXCOORD", 0))
    # Branch wind channel: decode ONLY the documented BLENDINDICES0:FLOAT4 (or FLOAT16_4)
    # semantic. Do not guess wind semantics from arbitrary TEXCOORD slots.
    wind_spec = sem.get(("BLENDINDICES", 0))
    if wind_spec is not None and wind_spec[1] not in (3, 16):
        wind_spec = None

    out: list[DecodedVertex] = []
    for i in range(count):
        base = offset + i * stride
        pos = _unpack_vec3(vb_bytes, base, pos_off, pos_type)
        if pos is None:
            raise ValueError(f"Failed to decode POSITION0 type {pos_type}")
        normal = _unpack_vec3(vb_bytes, base, norm_spec[0], norm_spec[1]) if norm_spec else None
        uv0 = _unpack_vec2(vb_bytes, base, uv0_spec[0], uv0_spec[1]) if uv0_spec else None
        wind4 = _unpack_vec4(vb_bytes, base, wind_spec[0], wind_spec[1]) if wind_spec else None
        out.append(DecodedVertex(pos=pos, normal=normal, uv0=uv0, wind4=wind4))
    return out


def _require_int(obj: dict, key: str) -> int:
    val = obj.get(key)
    if not isinstance(val, int) or isinstance(val, bool):
        raise ValueError(f"Missing or non-integer field {key!r} in capture metadata")
    return val


def _resolve_run_member(frame_dir: Path, rel_name: str, label: str) -> Path:
    if not isinstance(rel_name, str) or not rel_name or "/" in rel_name or "\\" in rel_name or rel_name in (".", ".."):
        raise ValueError(f"Invalid {label} filename {rel_name!r}")
    p = frame_dir / rel_name
    if not p.is_file():
        raise ValueError(f"Missing {label} file {rel_name!r} in {frame_dir}")
    return p


def _validate_and_decode_indices(
    draw: dict,
    ib_bytes: bytes,
    idx_count: int,
    elem_size: int,
    idx_fmt: str,
    slice_count: int,
) -> list[int]:
    need_ib = idx_count * elem_size
    if len(ib_bytes) != need_ib:
        raise ValueError(f"IB byte length {len(ib_bytes)} != expected {need_ib}")

    ib_remapped = draw.get("ib_remapped", False)
    vb_compacted = draw.get("vb_compacted", False)
    if not isinstance(ib_remapped, bool) or not isinstance(vb_compacted, bool):
        raise ValueError("vb_compacted and ib_remapped flags must be booleans")
    if ib_remapped != vb_compacted:
        raise ValueError("Inconsistent vb_compacted / ib_remapped flags in draw record")

    if ib_remapped:
        local_indices = [
            struct.unpack_from(idx_fmt, ib_bytes, k * elem_size)[0] for k in range(idx_count)
        ]
        if any(i < 0 or i >= slice_count for i in local_indices):
            raise ValueError("Remapped index escaped compacted VB slice")
        return local_indices

    min_vtx = _require_int(draw, "min_vertex_index")
    num_vtx = _require_int(draw, "num_vertices")
    base_vtx = _require_int(draw, "base_vertex_index")
    slice_first = _require_int(draw, "vb_slice_first_vertex")
    if min_vtx < 0 or num_vtx <= 0:
        raise ValueError(f"Invalid DIP vertex range: min={min_vtx}, num={num_vtx}")

    local_indices = []
    for k in range(idx_count):
        raw_idx = struct.unpack_from(idx_fmt, ib_bytes, k * elem_size)[0]
        if raw_idx < min_vtx or raw_idx >= min_vtx + num_vtx:
            raise ValueError(f"Index {raw_idx} outside [{min_vtx}, {min_vtx + num_vtx})")
        resolved = base_vtx + raw_idx
        if resolved < 0:
            raise ValueError(f"Negative resolved vertex index {resolved}")
        loc = resolved - slice_first
        if loc < 0 or loc >= slice_count:
            raise ValueError("Decoded index escaped persisted VB slice")
        local_indices.append(loc)
    return local_indices


def validate_run_dir(frame_dir: Path) -> tuple[dict, list[dict]]:
    meta_path = frame_dir / "meta.json"
    if not meta_path.is_file():
        raise ValueError(f"Missing meta.json in {frame_dir}")
    if (frame_dir / "incomplete.flag").exists():
        raise ValueError(f"Refusing incomplete capture in {frame_dir} (incomplete.flag present)")
    done_path = frame_dir / "done.flag"
    if not done_path.is_file():
        raise ValueError(f"Refusing uncertified capture in {frame_dir} (done.flag missing)")
    done_token = done_path.read_text(encoding="utf-8").strip()
    if done_token not in VALID_DONE_TOKENS:
        raise ValueError(f"Refusing capture with malformed done.flag in {frame_dir}: {done_token!r}")

    meta = json.loads(meta_path.read_text(encoding="utf-8"))
    if meta.get("tool") not in SUPPORTED_TOOLS:
        raise ValueError(f"Refusing capture with unsupported or missing tool field: {meta.get('tool')!r}")
    schema_ver = meta.get("schema_version")
    if not isinstance(schema_ver, int) or isinstance(schema_ver, bool) or schema_ver not in SUPPORTED_SCHEMA_VERSIONS:
        raise ValueError(f"Refusing capture with unsupported or missing schema_version: {schema_ver!r}")
    if meta.get("complete") is not True:
        raise ValueError(f"Refusing capture where complete is not explicitly true: {meta}")
    if meta.get("io_error") is not False:
        raise ValueError(f"Refusing capture where io_error is not explicitly false: {meta}")
    for flag in ("shaders_captured", "textures_captured", "shader_constants_captured"):
        if meta.get(flag) is not False:
            raise ValueError(f"Refusing capture where {flag} is not explicitly false: {meta}")

    draws_path = frame_dir / "draws.jsonl"
    if not draws_path.is_file():
        raise ValueError(f"Missing draws.jsonl in {frame_dir}")
    draws = read_draws(frame_dir)
    rec_count = meta.get("draws_recorded")
    if not isinstance(rec_count, int) or isinstance(rec_count, bool) or rec_count != len(draws):
        raise ValueError(
            f"Refusing capture with mismatched draws_recorded ({rec_count!r}) vs draws.jsonl ({len(draws)})"
        )

    # Certify EVERY draw entry, referenced file, index range, and compaction flag in the run
    # (even when callers later select a single --draw N).
    ib_cache: dict[str, bytes] = {}
    for d in draws:
        stride = _require_int(d, "stream0_stride")
        if stride < 12 or stride % 4 != 0:
            raise ValueError(f"Invalid stride {stride}")
        prim_type = _require_int(d, "prim_type")
        prim_count = _require_int(d, "prim_count")
        idx_count = expected_index_count(prim_type, prim_count)
        slice_count = _require_int(d, "vb_slice_vertex_count")
        vb_slice_bytes = _require_int(d, "vb_slice_bytes")
        if slice_count <= 0 or vb_slice_bytes != slice_count * stride:
            raise ValueError(f"Draw VB size mismatch: {vb_slice_bytes} != {slice_count} * {stride}")
        vb_path = _resolve_run_member(frame_dir, d.get("stream0_vb_file", ""), "stream0_vb_file")
        if vb_path.stat().st_size != vb_slice_bytes:
            raise ValueError(f"VB file {vb_path.name} size {vb_path.stat().st_size} != recorded {vb_slice_bytes}")
        parse_decl_semantics(d.get("decl") or [], stride)

        kind = d.get("kind")
        if kind == "DIP":
            ib_fmt = _require_int(d, "ib_format")
            if ib_fmt == D3DFMT_INDEX16:
                elem_size, idx_fmt = 2, "<H"
            elif ib_fmt == D3DFMT_INDEX32:
                elem_size, idx_fmt = 4, "<I"
            else:
                raise ValueError(f"Unsupported or missing index format {ib_fmt} for DIP")
            ib_index_count = _require_int(d, "ib_index_count")
            if ib_index_count != idx_count:
                raise ValueError(f"IB index count mismatch: {ib_index_count} != {idx_count}")
            ib_file = d.get("ib_file", "")
            ib_path = _resolve_run_member(frame_dir, ib_file, "ib_file")
            if ib_file not in ib_cache:
                ib_cache[ib_file] = ib_path.read_bytes()
            _validate_and_decode_indices(d, ib_cache[ib_file], idx_count, elem_size, idx_fmt, slice_count)
        elif kind == "DP":
            if d.get("vb_compacted", False) is not False or d.get("ib_remapped", False) is not False:
                raise ValueError("DP draw cannot set vb_compacted or ib_remapped")
            if slice_count != idx_count:
                raise ValueError(f"DP slice count {slice_count} != expected {idx_count}")
        else:
            raise ValueError(f"Unsupported draw kind {kind!r}")

    return meta, draws


def read_draws(frame_dir: Path) -> list[dict]:
    draws_path = frame_dir / "draws.jsonl"
    rows = []
    for line in draws_path.read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if line:
            rows.append(json.loads(line))
    return rows


def load_draw_geometry(
    frame_dir: Path,
    draw: dict,
    file_cache: dict[str, bytes],
) -> tuple[list[DecodedVertex], list[tuple[int, int, int]]]:
    stride = int(draw["stream0_stride"])
    if stride < 12 or stride % 4 != 0:
        raise ValueError(f"Invalid stride {stride}")
    prim_type = int(draw["prim_type"])
    prim_count = int(draw["prim_count"])
    idx_count = expected_index_count(prim_type, prim_count)
    decl = draw.get("decl") or []

    vb_file = draw.get("stream0_vb_file")
    if not vb_file:
        raise ValueError("Draw record missing stream0_vb_file")
    vb_path = _resolve_run_member(frame_dir, vb_file, "stream0_vb_file")
    if vb_file not in file_cache:
        file_cache[vb_file] = vb_path.read_bytes()
    vb_bytes = file_cache[vb_file]

    vb_slice_bytes = _require_int(draw, "vb_slice_bytes")
    if vb_slice_bytes != len(vb_bytes):
        raise ValueError(f"VB file {vb_file} size {len(vb_bytes)} != recorded vb_slice_bytes {vb_slice_bytes}")

    kind = draw["kind"]
    if kind == "DIP":
        ib_fmt = _require_int(draw, "ib_format")
        if ib_fmt == D3DFMT_INDEX16:
            elem_size, idx_fmt = 2, "<H"
        elif ib_fmt == D3DFMT_INDEX32:
            elem_size, idx_fmt = 4, "<I"
        else:
            raise ValueError(f"Unsupported or missing index format {ib_fmt} for DIP")

        ib_file = draw.get("ib_file")
        if not ib_file:
            raise ValueError("DIP draw record missing ib_file")
        ib_path = _resolve_run_member(frame_dir, ib_file, "ib_file")
        if ib_file not in file_cache:
            file_cache[ib_file] = ib_path.read_bytes()
        ib_bytes = file_cache[ib_file]

        ib_index_count = _require_int(draw, "ib_index_count")
        if ib_index_count != idx_count:
            raise ValueError(f"IB index count mismatch: {ib_index_count} != {idx_count}")

        slice_count = _require_int(draw, "vb_slice_vertex_count")
        if len(vb_bytes) != slice_count * stride:
            raise ValueError(f"VB file {vb_file} size {len(vb_bytes)} != {slice_count} * {stride}")

        raw_verts = unpack_declared_vertices(vb_bytes, 0, stride, slice_count, decl)
        local_indices = _validate_and_decode_indices(draw, ib_bytes, idx_count, elem_size, idx_fmt, slice_count)

        # Retain ONLY vertices actually referenced by local_indices (never include unused holes).
        used = sorted(set(local_indices))
        if len(used) != len(raw_verts):
            remap = {old: new for new, old in enumerate(used)}
            verts = [raw_verts[i] for i in used]
            local_indices = [remap[i] for i in local_indices]
        else:
            verts = raw_verts

        tris = decode_triangles(prim_type, local_indices)
        return verts, tris

    if kind == "DP":
        slice_count = int(draw["vb_slice_vertex_count"])
        if slice_count != idx_count:
            raise ValueError(f"DP slice count {slice_count} != expected {idx_count}")
        if len(vb_bytes) != slice_count * stride:
            raise ValueError(f"VB file {vb_file} size {len(vb_bytes)} != {slice_count} * {stride}")
        verts = unpack_declared_vertices(vb_bytes, 0, stride, slice_count, decl)
        tris = decode_triangles(prim_type, list(range(len(verts))))
        return verts, tris

    raise ValueError(f"Unsupported draw kind {kind!r}")


def summarize_branch_vb(
    verts: list[DecodedVertex],
    sides: int | None = None,
    segs: int | None = None,
) -> dict:
    if not verts:
        return {"vertices": 0}
    xs = [v.pos[0] for v in verts]
    ys = [v.pos[1] for v in verts]
    zs = [v.pos[2] for v in verts]
    summary: dict = {
        "vertices": len(verts),
        "height_z": round(max(zs) - min(zs), 3),
        "width_xy": round(max(max(xs) - min(xs), max(ys) - min(ys)), 3),
    }
    if sides and segs and len(verts) >= (sides + 1) * (segs + 1):
        row = sides + 1
        centers = []
        radii = []
        for i in range(segs + 1):
            ring = verts[i * row : i * row + sides]
            cx = sum(p.pos[0] for p in ring) / sides
            cy = sum(p.pos[1] for p in ring) / sides
            cz = sum(p.pos[2] for p in ring) / sides
            centers.append((cx, cy, cz))
            r_mean = (
                sum(math.sqrt((p.pos[0] - cx) ** 2 + (p.pos[1] - cy) ** 2 + (p.pos[2] - cz) ** 2) for p in ring)
                / sides
            )
            radii.append(r_mean)
        arc = [0.0]
        for i in range(segs):
            dx = centers[i + 1][0] - centers[i][0]
            dy = centers[i + 1][1] - centers[i][1]
            dz = centers[i + 1][2] - centers[i][2]
            arc.append(arc[-1] + math.sqrt(dx * dx + dy * dy + dz * dz))
        total = max(arc[-1], 1e-6)
        mid_i = segs // 2
        s_mid = arc[mid_i] / total
        t_mid = mid_i / float(segs)
        if 0.0 < s_mid < 1.0 and 0.0 < t_mid < 1.0:
            summary["estimated_pack_exp"] = round(math.log(s_mid) / math.log(t_mid), 3)
        if radii[mid_i] > 1e-6:
            summary["base_to_mid_radius_ratio"] = round(radii[0] / radii[mid_i], 3)
        summary["trunk_arc_len"] = round(total, 3)
        dirs = []
        for i in range(segs):
            dx = centers[i + 1][0] - centers[i][0]
            dy = centers[i + 1][1] - centers[i][1]
            dz = centers[i + 1][2] - centers[i][2]
            ln = math.sqrt(dx * dx + dy * dy + dz * dz)
            if ln > 1e-6:
                dirs.append((dx / ln, dy / ln, dz / ln))
        if len(dirs) >= 2:
            turns = []
            for a, b in zip(dirs, dirs[1:]):
                dp = max(-1.0, min(1.0, a[0] * b[0] + a[1] * b[1] + a[2] * b[2]))
                turns.append(math.degrees(math.acos(dp)))
            polars = [math.degrees(math.acos(max(-1.0, min(1.0, d[2])))) for d in dirs]
            summary["mean_turn_deg"] = round(sum(turns) / len(turns), 2)
            summary["start_polar_deg"] = round(polars[0], 2)
            summary["mid_polar_deg"] = round(polars[len(polars) // 2], 2)
            summary["tip_polar_deg"] = round(polars[-1], 2)
        if verts[0].uv0 is not None and verts[sides].uv0 is not None and verts[segs * row].uv0 is not None:
            summary["uv_u_ring_span"] = round(verts[sides].uv0[0] - verts[0].uv0[0], 3)
            summary["uv_v_axial_delta"] = round(verts[segs * row].uv0[1] - verts[0].uv0[1], 3)
            summary["uv_u_axial_twist"] = round(verts[segs * row].uv0[0] - verts[0].uv0[0], 3)
        if (
            verts[0].wind4 is not None
            and verts[mid_i * row].wind4 is not None
            and verts[segs * row].wind4 is not None
        ):
            summary["wind_base_vec4"] = [round(x, 4) for x in verts[0].wind4]
            summary["wind_mid_vec4"] = [round(x, 4) for x in verts[mid_i * row].wind4]
            summary["wind_tip_vec4"] = [round(x, 4) for x in verts[segs * row].wind4]
    return summary


def summarize_child_branches(
    verts: list[DecodedVertex],
    l0_sides: int,
    l0_segs: int,
    l1_sides: int,
    l1_segs: int,
) -> dict:
    l0_n = (l0_sides + 1) * (l0_segs + 1)
    l1_row = l1_sides + 1
    l1_n = (l1_sides + 1) * (l1_segs + 1)
    if len(verts) <= l0_n or l1_n == 0:
        return {"child_count": 0}
    l0_row = l0_sides + 1
    l0_mid_ring = verts[(l0_segs // 2) * l0_row : (l0_segs // 2) * l0_row + l0_sides]
    cx0 = sum(p.pos[0] for p in l0_mid_ring) / l0_sides
    cy0 = sum(p.pos[1] for p in l0_mid_ring) / l0_sides
    cz0 = sum(p.pos[2] for p in l0_mid_ring) / l0_sides
    r_parent = (
        sum(math.sqrt((p.pos[0] - cx0) ** 2 + (p.pos[1] - cy0) ** 2 + (p.pos[2] - cz0) ** 2) for p in l0_mid_ring)
        / l0_sides
    )

    polars = []
    base_radii = []
    off = l0_n
    while off + l1_n <= len(verts):
        r0 = verts[off : off + l1_sides]
        r1 = verts[off + l1_row : off + l1_row + l1_sides]
        c0 = tuple(sum(p.pos[k] for p in r0) / l1_sides for k in range(3))
        c1 = tuple(sum(p.pos[k] for p in r1) / l1_sides for k in range(3))
        dx, dy, dz = c1[0] - c0[0], c1[1] - c0[1], c1[2] - c0[2]
        ln = math.sqrt(dx * dx + dy * dy + dz * dz)
        if ln > 1e-6:
            polars.append(math.degrees(math.acos(max(-1.0, min(1.0, dz / ln)))))
        rad0 = (
            sum(math.sqrt((p.pos[0] - c0[0]) ** 2 + (p.pos[1] - c0[1]) ** 2 + (p.pos[2] - c0[2]) ** 2) for p in r0)
            / l1_sides
        )
        base_radii.append(rad0)
        off += l1_n
    out: dict = {"child_count": len(base_radii), "parent_mid_radius": round(r_parent, 3)}
    if polars:
        out["mean_launch_polar_deg"] = round(sum(polars) / len(polars), 2)
    if base_radii:
        mean_r = sum(base_radii) / len(base_radii)
        out["mean_child_base_radius"] = round(mean_r, 3)
        if r_parent > 1e-6:
            out["child_to_parent_radius_ratio"] = round(mean_r / r_parent, 3)
    return out


def summarize_leaf_vb(verts: list[DecodedVertex]) -> dict:
    n_cards = len(verts) // 4
    if n_cards == 0:
        return {"cards": 0}
    centers = [verts[i * 4].pos for i in range(n_cards)]
    has_normals = all(verts[i * 4].normal is not None for i in range(n_cards))
    has_uvs = all(verts[i * 4].uv0 is not None and verts[i * 4 + 1].uv0 is not None for i in range(n_cards))

    nn_linf = []
    sample_n = min(n_cards, 512)
    for i in range(sample_n):
        best = float("inf")
        p = centers[i]
        for j in range(n_cards):
            if i == j:
                continue
            q = centers[j]
            d = max(abs(p[0] - q[0]), abs(p[1] - q[1]), abs(p[2] - q[2]))
            if d < best:
                best = d
        if math.isfinite(best):
            nn_linf.append(best)
    nn_linf.sort()

    out: dict = {"cards": n_cards}
    if has_uvs:
        flipped_u = 0
        map0_r, map1_r = [], []
        for i in range(n_cards):
            u0 = verts[i * 4].uv0[0]  # type: ignore[index]
            u1 = verts[i * 4 + 1].uv0[0]  # type: ignore[index]
            if u1 < u0:
                flipped_u += 1
            r_xy = math.hypot(centers[i][0], centers[i][1])
            if 0.5 * (u0 + u1) < 0.5:
                map0_r.append(r_xy)
            else:
                map1_r.append(r_xy)
        out["mirrored_u_frac"] = round(flipped_u / float(n_cards), 3)
        out["uv_half0_cards"] = len(map0_r)
        out["uv_half1_cards"] = len(map1_r)
        if map0_r:
            out["uv_half0_mean_r_xy"] = round(sum(map0_r) / len(map0_r), 2)
        if map1_r:
            out["uv_half1_mean_r_xy"] = round(sum(map1_r) / len(map1_r), 2)

    if has_normals:
        nzs = [verts[i * 4].normal[2] for i in range(n_cards)]  # type: ignore[index]
        out["normal_nz_min"] = round(min(nzs), 3)
        out["normal_nz_max"] = round(max(nzs), 3)
        out["normal_nz_neg_frac"] = round(sum(1 for z in nzs if z < 0.0) / float(len(nzs)), 3)

    if nn_linf:
        out["min_linf_dist"] = round(nn_linf[0], 3)
        out["p5_linf_dist"] = round(nn_linf[max(0, int(0.05 * len(nn_linf)))], 3)
        out["median_linf_dist"] = round(nn_linf[len(nn_linf) // 2], 3)
    return out


def _is_leaf_card_vb(stride: int, verts: list[DecodedVertex]) -> bool:
    if stride != 48 or len(verts) < 4 or len(verts) % 4 != 0:
        return False
    # Validate EVERY candidate 4-vertex card has coincident card-center POSITION0.
    for i in range(0, len(verts), 4):
        p0 = verts[i].pos
        for k in range(1, 4):
            pk = verts[i + k].pos
            if (
                abs(pk[0] - p0[0]) >= 1e-3
                or abs(pk[1] - p0[1]) >= 1e-3
                or abs(pk[2] - p0[2]) >= 1e-3
            ):
                return False
    return True


def compare_leaf_runs(run_a: Path, run_b: Path, draw_index: int | None = None) -> dict:
    _, draws_a = validate_run_dir(run_a)
    _, draws_b = validate_run_dir(run_b)

    def extract_leaf_verts(rdir: Path, draws: list[dict]) -> list[DecodedVertex]:
        cache: dict[str, bytes] = {}
        for d in draws:
            if draw_index is not None and d["draw_index"] != draw_index:
                continue
            verts, _ = load_draw_geometry(rdir, d, cache)
            if _is_leaf_card_vb(int(d["stream0_stride"]), verts):
                return verts
        raise ValueError(f"No leaf_cards draw found in {rdir}")

    va = extract_leaf_verts(run_a, draws_a)
    vb = extract_leaf_verts(run_b, draws_b)
    sa = summarize_leaf_vb(va)
    sb = summarize_leaf_vb(vb)
    cards_a = len(va) // 4
    cards_b = len(vb) // 4
    out: dict = {
        "cards_a": cards_a,
        "cards_b": cards_b,
        "card_count_equal": cards_a == cards_b,
        "summary_a": sa,
        "summary_b": sb,
    }
    if cards_a == cards_b and cards_a > 0:
        max_pos_delta = max(
            max(abs(va[i * 4].pos[k] - vb[i * 4].pos[k]) for k in range(3))
            for i in range(cards_a)
        )
        out["max_card_position_delta"] = round(max_pos_delta, 6)
        out["positions_identical"] = max_pos_delta < 1e-4
        if all(va[i * 4].normal is not None and vb[i * 4].normal is not None for i in range(cards_a)):
            max_nz_delta = max(
                abs(va[i * 4].normal[2] - vb[i * 4].normal[2])  # type: ignore[index]
                for i in range(cards_a)
            )
            out["max_normal_nz_delta"] = round(max_nz_delta, 4)
    return out


def analyze_frame(
    frame_dir: Path,
    sides: int | None = None,
    segs: int | None = None,
    child_sides: int | None = None,
    child_segs: int | None = None,
    draw_index: int | None = None,
) -> dict:
    meta, draws = validate_run_dir(frame_dir)
    file_cache: dict[str, bytes] = {}
    records = []
    for d in draws:
        if draw_index is not None and d["draw_index"] != draw_index:
            continue
        stride = int(d["stream0_stride"])
        verts, tris = load_draw_geometry(frame_dir, d, file_cache)
        entry: dict = {
            "draw_index": d["draw_index"],
            "kind_call": d["kind"],
            "prim_type": d["prim_type"],
            "stride": stride,
            "vertices_referenced": len(verts),
            "prim_count": d["prim_count"],
            "triangles_decoded": len(tris),
            "decl_elements": len(d.get("decl", [])),
            "decl_summary": format_declaration(d.get("decl", [])),
        }
        if _is_leaf_card_vb(stride, verts):
            entry["kind"] = "leaf_cards"
            entry["summary"] = summarize_leaf_vb(verts)
        else:
            entry["kind"] = "branch_or_mesh"
            entry["summary"] = summarize_branch_vb(verts, sides, segs)
            if sides and segs and child_sides and child_segs:
                entry["children"] = summarize_child_branches(verts, sides, segs, child_sides, child_segs)
        records.append(entry)
    return {"meta": meta, "draws_analyzed": len(records), "records": records}


def main() -> None:
    ap = argparse.ArgumentParser(description="Summarize a private d3d9_geom capture.")
    ap.add_argument("frame_dir", type=Path)
    ap.add_argument("--draw", type=int, default=None, help="Select one draw_index.")
    ap.add_argument("--sides", type=int, default=None, help="Expected 6008 cross-section sides.")
    ap.add_argument("--segs", type=int, default=None, help="Expected 6009 axial segments.")
    ap.add_argument("--child-sides", type=int, default=None, help="Child level 6008 sides.")
    ap.add_argument("--child-segs", type=int, default=None, help="Child level 6009 segments.")
    ap.add_argument("--compare-leaves", type=Path, default=None, help="Compare leaf cards with a second capture.")
    args = ap.parse_args()
    if args.compare_leaves is not None:
        print(json.dumps(compare_leaf_runs(args.frame_dir, args.compare_leaves, draw_index=args.draw), indent=2))
    else:
        print(
            json.dumps(
                analyze_frame(
                    args.frame_dir,
                    sides=args.sides,
                    segs=args.segs,
                    child_sides=args.child_sides,
                    child_segs=args.child_segs,
                    draw_index=args.draw,
                ),
                indent=2,
            )
        )


if __name__ == "__main__":
    main()
