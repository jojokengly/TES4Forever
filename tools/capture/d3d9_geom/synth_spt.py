# Author minimal from-scratch synthetic SpeedTree (.spt) probe files for black-box
# D3D9 geometry observation (TES4Forever #80 / LEGAL.md).
#
# All probe recipes are synthesized purely from mathematical constants — zero game .spt
# files or assets are copied. Outputs must be written to a private staging directory
# outside the repository.
from __future__ import annotations

import argparse
import struct
from pathlib import Path


def _u8(tag: int, v: int) -> bytes:
    return struct.pack("<IB", tag, v & 0xFF)


def _u32(tag: int, v: int) -> bytes:
    return struct.pack("<II", tag, v & 0xFFFFFFFF)


def _f32(tag: int, v: float) -> bytes:
    return struct.pack("<If", tag, float(v))


def _vec3(tag: int, x: float, y: float, z: float = 0.0) -> bytes:
    return struct.pack("<Ifff", tag, float(x), float(y), float(z))


def _str(tag: int, s: str) -> bytes:
    raw = s.encode("ascii")
    return struct.pack("<II", tag, len(raw)) + raw


def _marker(tag: int) -> bytes:
    return struct.pack("<I", tag)


def _bezier(lo: float, hi: float, var: float, pts: list[tuple[float, float]]) -> str:
    lines = [f"BezierSpline {lo:g}\t{hi:g}\t{var:g}", "{", "", f"\t{len(pts)}"]
    for x, y in pts:
        lines.append(f"\t{x:g} {y:g} 1 0 0.1")
    lines.append("")
    lines.append("}")
    return "\n".join(lines) + "\n"


def _curve(tag: int, lo: float, hi: float, var: float = 0.0, pts: list[tuple[float, float]] | None = None) -> bytes:
    if pts is None:
        pts = [(0.0, 0.0), (1.0, 1.0)]
    return _str(tag, _bezier(lo, hi, var, pts))


def _const_curve(tag: int, val: float, var: float = 0.0) -> bytes:
    return _curve(tag, val, val, var, [(0.0, 0.0), (1.0, 1.0)])


def build_synthetic_spt(
    *,
    seed: int = 12345,
    size: float = 100.0,
    size_var: float = 0.0,
    lod_near: float = 100.0,
    lod_far: float = 1100.0,
    levels: list[dict],
    leaf_maps: list[dict] | None = None,
    leaf_collision: int = 0,
    leaf_tolerance: float = 0.35,
    leaf_lighting_style: int = 0,
    blossom_dist: float = 0.85,
    blossom_weight: float = 0.50,
    lod_max_volume: float = 1.0,
    lod_min_volume: float = 0.25,
    bark_texture: str = "SynthBark.tga",
) -> bytes:
    # Serialize a minimal valid synthetic .spt recipe from scratch.
    if not leaf_maps:
        leaf_maps = [{"size": (0.10, 0.10), "pivot": (0.5, 0.5), "tex": "SynthLeaf.tga"}]
    out = bytearray()

    # Header & tree globals
    out += _str(1000, "__IdvSpt_02_")
    out += _marker(1002)
    out += _str(2000, bark_texture)
    out += _f32(2001, lod_far)
    out += _u8(2002, 0)
    out += _f32(2003, lod_near)
    out += _u32(2005, seed)
    out += _f32(2006, size)
    out += _f32(2007, size_var)

    # Branch levels (+ mandatory terminal leaf level)
    out += _u32(1014, len(levels))
    for lv in levels:
        out += _marker(1016)
        out += _curve(6000, 0.0, 1.0, lv.get("dist_var", 0.0), lv.get("dist_pts", [(0.0, 1.0), (1.0, 1.0)]))
        out += _curve(6001, lv.get("grav_min", 0.0), lv.get("grav_max", 0.0), lv.get("grav_var", 0.0))
        out += _const_curve(6002, lv.get("flex", 0.10))
        out += _curve(6003, 0.0, 1.0, 0.0, [(0.0, 0.0), (1.0, 1.0)])
        out += _curve(6004, lv.get("len_min", 0.5), lv.get("len_max", 0.5), lv.get("len_var", 0.0))
        out += _curve(6005, lv.get("rad_min", 0.03), lv.get("rad_max", 0.03), lv.get("rad_var", 0.0))
        out += _curve(6006, 0.0, 1.0, 0.0, lv.get("taper_pts", [(0.0, 1.0), (1.0, 0.0)]))
        out += _curve(6007, lv.get("ang_min", -90.0), lv.get("ang_max", -90.0), lv.get("ang_var", 0.0))
        out += _u32(6008, lv.get("sides", 8))
        out += _u32(6009, lv.get("segs", 8))
        out += _f32(6010, lv.get("first", 0.0))
        out += _f32(6011, lv.get("last", 1.0))
        out += _f32(6012, lv.get("freq", 0.0))
        out += _f32(6013, lv.get("u_rep", 1.0))
        out += _f32(6014, lv.get("v_rep", 1.0))
        out += _u8(6015, 1 if lv.get("u_abs", False) else 0)
        out += _u8(6016, 1 if lv.get("v_abs", False) else 0)
        gp_min = lv.get("gp_min", 0.5)
        gp_max = lv.get("gp_max", 1.0)
        gp_pts = lv.get("gp_pts", [(0.0, 0.0), (1.0, 1.0)])
        out += _curve(6017, gp_min, gp_max, 0.0, gp_pts)
        out += _marker(1017)
    out += _marker(1015)

    # Leaf globals (tag order matches standard .spt layout)
    out += _marker(1003)
    out += _marker(1004)
    out += _f32(3000, blossom_dist)
    out += _u32(3001, leaf_lighting_style)
    out += _f32(3002, blossom_weight)
    out += _u8(3003, 0)
    out += _f32(3004, -1.0)
    out += _u8(3009, 0)
    out += _f32(3010, 0.5)
    out += _f32(3005, -1.0)
    out += _u8(3006, 0)
    out += _f32(3007, leaf_tolerance)
    out += _u32(3008, leaf_collision)
    out += _marker(1009)

    # Leaf maps
    out += _u32(1006, len(leaf_maps))
    for lm in leaf_maps:
        out += _marker(1007)
        out += _u8(4000, 1 if lm.get("is_blossom", False) else 0)
        out += _vec3(4001, 1.0, 1.0, 1.0)
        out += _f32(4002, lm.get("color_var", 0.15))
        out += _str(4003, lm.get("tex", "SynthLeaf.tga"))
        px, py = lm.get("pivot", (0.5, 0.5))
        out += _vec3(4004, px, py, 0.0)
        w, h = lm.get("size", (0.10, 0.10))
        out += _vec3(4005, w, h, 0.0)
        out += _vec3(4006, w * size, h * size, 0.0)
        out += _f32(4007, 1.0)
        out += _marker(1008)
    out += _marker(1010)
    out += _marker(1005)
    out += _marker(1011)
    for t in (5000, 5001, 5002, 5003, 5004):
        out += _vec3(t, 0.0, 0.0, 0.0)
    out += _f32(5005, 0.0)
    out += _u8(5006, 0)
    out += _marker(1012)
    out += _marker(1001)

    # Standard neutral materials block (8000..8001)
    mat13 = struct.pack("<13f", 0.5, 0.5, 0.5, 1.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0)
    out += _marker(8000)
    out += _u32(8002, 0)
    out += struct.pack("<I", 8003) + mat13
    out += _u32(8004, 1)
    out += struct.pack("<I", 8005) + mat13
    out += _f32(8006, 0.0)
    out += _u32(8007, 0)
    out += _u32(8008, 0)
    out += struct.pack("<I", 8009) + mat13
    out += _marker(8001)

    # Branch & leaf LOD block (9000..9001)
    out += _marker(9000)
    out += _u32(9002, 1)
    out += _f32(9003, 0.1)
    out += _f32(9004, 0.7)
    out += _f32(9009, 0.1)
    out += _marker(9005)
    out += _u32(9007, 2)
    out += _f32(9008, lod_min_volume)
    out += _f32(9010, 0.0)
    out += _u32(9011, 2)
    out += _f32(9012, lod_max_volume)
    out += _f32(9013, 0.0)
    out += _f32(9014, 0.0)
    out += _marker(9006)
    out += _marker(9001)

    # Composite leaf UV cells (11000..11001, 10000..10001)
    out += _marker(11000)
    out += _u32(11002, 0)
    out += _marker(11001)
    out += _marker(10000)
    out += struct.pack("<II", 10002, len(leaf_maps))
    n = max(len(leaf_maps), 1)
    for idx in range(len(leaf_maps)):
        u0 = idx / float(n)
        u1 = (idx + 1) / float(n)
        # SpeedTree corner order: BR, BL, TL, TR
        out += struct.pack("<8f", u1, 1.0, u0, 1.0, u0, 0.0, u1, 0.0)
    out += struct.pack("<II", 10003, 1)
    out += struct.pack("<8f", 1.0, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0)
    out += _f32(10004, 0.0)
    out += _marker(10001)

    # Disabled fronds block (13000..13001)
    out += _marker(13000)
    out += _u32(13002, 1)
    out += _u32(13003, 0)
    out += _u32(13004, 1)
    out += _curve(13005, 0.0, 1.0)
    out += _u32(13006, 6)
    out += _u8(13007, 0)
    out += _u32(13009, 2)
    out += _f32(13010, 1.0)
    out += _f32(13011, 0.0)
    out += _f32(13012, 0.0)
    out += _f32(13013, 0.05)
    out += _u32(14007, len(levels))
    out += _u32(14008, 1)
    out += _u32(13008, 1)
    out += _marker(14000)
    out += _str(14002, bark_texture)
    out += _f32(14003, 0.5)
    out += _f32(14004, 1.0)
    out += _f32(14005, 0.0)
    out += _f32(14006, 0.0)
    out += _marker(14001)
    out += _marker(13001)

    # Texture extra block (15000..15001)
    out += _marker(15000)
    for lv in levels:
        out += _u8(15002, 1 if lv.get("tex_rand_v", False) else 0)
        out += _f32(15003, lv.get("tex_twist", 0.0))
    out += _marker(15001)

    # Per-level axial packing & root flare parameters (16000..16014)
    out += _marker(16000)
    for lv in levels:
        out += _f32(16002, lv.get("pack", 1.0))
        out += _u32(16003, lv.get("flare_count", 0))
        out += _f32(16004, lv.get("flare_balance", 0.9))
        out += _f32(16005, lv.get("flare_infl", 30.0))
        out += _f32(16006, lv.get("flare_infl_var", 0.0))
        out += _f32(16007, lv.get("flare_rad_exp", 1.0))
        out += _f32(16008, lv.get("flare_rad_dist", 0.0))
        out += _f32(16009, lv.get("flare_rad_dist_var", 0.0))
        out += _f32(16010, lv.get("flare_len_dist", 0.0))
        out += _f32(16011, lv.get("flare_len_dist_var", 0.0))
        out += _f32(16012, lv.get("flare_len_exp", 1.0))
    out += _marker(16001)
    out += _u32(16013, seed)
    out += _f32(16014, 0.0)

    # Trailing metadata & billboard UVs (18000..22000)
    out += _marker(18000)
    out += _vec3(18002, 0.0, 0.0, 0.0)
    out += _vec3(18003, 0.0, 0.0, 0.0)
    out += _vec3(18004, 0.0, 0.0, 0.0)
    out += _str(18005, "")
    out += _marker(18001)
    out += _marker(19000)
    out += _f32(19002, 0.0)
    out += _marker(19001)
    out += _marker(20000)
    out += _str(20002, "")
    out += _u8(20003, 0)
    out += _u8(20004, 0)
    out += struct.pack("<I8f", 20005, 1.0, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0)
    out += _marker(20001)
    out += _f32(21000, 0.5)
    out += _f32(21001, 0.5)
    out += _u8(22000, 0)

    return bytes(out)


def _leaf_level(offset_max: float = 0.0) -> dict:
    return {
        "len_min": 0.0,
        "len_max": offset_max,
        "rad_min": 0.001,
        "rad_max": 0.001,
        "ang_min": 90.0,
        "ang_max": 90.0,
        "sides": 4,
        "segs": 1,
        "freq": 0.0,
    }


def standard_probe_suite(bark_texture: str = "SynthBark.tga") -> dict[str, bytes]:
    # Return the suite of from-scratch synthetic .spt probe recipes.
    probes: dict[str, bytes] = {}

    # 1. Exact world scale (10 * tag 2006) + 6008 sides / 6009 axial segments (static flex=0)
    probes["synth_scale.spt"] = build_synthetic_spt(
        size=100.0,
        bark_texture=bark_texture,
        levels=[
            {"len_min": 1.0, "len_max": 1.0, "rad_min": 0.04, "rad_max": 0.04, "sides": 8, "segs": 10, "flex": 0.0},
            _leaf_level(),
        ],
    )

    # 2. Axial segment packing exponent (16002 = 2.5 -> s_i = (i/N)^2.5)
    probes["synth_pack.spt"] = build_synthetic_spt(
        size=100.0,
        bark_texture=bark_texture,
        levels=[
            {"len_min": 1.0, "len_max": 1.0, "rad_min": 0.04, "rad_max": 0.04, "sides": 10, "segs": 10, "pack": 2.5},
            _leaf_level(),
        ],
    )

    # 3. Root buttress flares (16004..16010)
    probes["synth_flare.spt"] = build_synthetic_spt(
        size=100.0,
        bark_texture=bark_texture,
        levels=[
            {
                "len_min": 1.0, "len_max": 1.0, "rad_min": 0.05, "rad_max": 0.05,
                "sides": 16, "segs": 12, "taper_pts": [(0.0, 1.0), (1.0, 0.5)],
                "flare_count": 4, "flare_balance": 1.0, "flare_infl": 35.0,
                "flare_rad_dist": 0.80, "flare_rad_exp": 1.0, "flare_len_dist": 0.40, "flare_len_exp": 1.0,
            },
            _leaf_level(),
        ],
    )

    # 4. Upward candelabra gravity + disturbance on packed s_pk (6001=1.0, 6017=[0.43..1.0])
    probes["synth_grav_up.spt"] = build_synthetic_spt(
        size=150.0,
        bark_texture=bark_texture,
        levels=[
            {"len_min": 0.5, "len_max": 0.5, "rad_min": 0.04, "rad_max": 0.04, "sides": 8, "segs": 16, "first": 0.2, "last": 0.4, "freq": 8.0},
            {
                "len_min": 0.55, "len_max": 0.55, "rad_min": 0.015, "rad_max": 0.015,
                "ang_min": 80.0, "ang_max": 80.0, "sides": 6, "segs": 20,
                "grav_min": 1.0, "grav_max": 1.0, "gp_min": 0.43, "gp_max": 1.0, "dist_var": 25.0,
            },
            _leaf_level(),
        ],
    )

    # 5. Arching drooping shrub profile (6017=[1.0..0.0])
    probes["synth_grav_arch.spt"] = build_synthetic_spt(
        size=50.0,
        bark_texture=bark_texture,
        levels=[
            {"len_min": 0.04, "len_max": 0.04, "rad_min": 0.02, "rad_max": 0.02, "sides": 6, "segs": 1, "first": 0.0, "last": 0.5, "freq": 150.0},
            {
                "len_min": 0.45, "len_max": 0.45, "rad_min": 0.01, "rad_max": 0.01,
                "ang_min": 55.0, "ang_max": 55.0, "sides": 4, "segs": 11,
                "grav_min": 0.35, "grav_max": 0.35, "gp_min": 0.0, "gp_max": 1.0,
                "gp_pts": [(0.0, 1.0), (1.0, 0.0)], "dist_var": 20.0,
            },
            _leaf_level(),
        ],
    )

    # 6. Branch volume LOD pruning (9012 = 1.0 vs 0.5) preserving leaves
    lod_levels = [
        {"len_min": 0.8, "len_max": 0.8, "rad_min": 0.04, "rad_max": 0.04, "sides": 6, "segs": 10, "first": 0.2, "last": 1.0, "freq": 20.0},
        {"len_min": 0.15, "len_max": 0.35, "rad_min": 0.008, "rad_max": 0.015, "ang_min": 60.0, "ang_max": 60.0, "sides": 4, "segs": 4, "freq": 30.0},
        _leaf_level(0.02),
    ]
    lod_maps = [{"size": (0.10, 0.10), "pivot": (0.5, 0.5)}]
    probes["synth_lod_full.spt"] = build_synthetic_spt(size=100.0, bark_texture=bark_texture, levels=lod_levels, leaf_maps=lod_maps, lod_max_volume=1.0)
    probes["synth_lod_half.spt"] = build_synthetic_spt(size=100.0, bark_texture=bark_texture, levels=lod_levels, leaf_maps=lod_maps, lod_max_volume=0.5)

    # 7. Asymmetric L_inf leaf collision + lighting styles (3001 = 0 vs 1) + mirroring
    col_levels = [
        {"len_min": 0.6, "len_max": 0.6, "rad_min": 0.03, "rad_max": 0.03, "sides": 6, "segs": 8, "first": 0.2, "last": 0.9, "freq": 20.0},
        {"len_min": 0.30, "len_max": 0.35, "rad_min": 0.01, "rad_max": 0.01, "ang_min": 45.0, "ang_max": 125.0, "sides": 4, "segs": 4, "freq": 120.0},
        _leaf_level(0.06),
    ]
    col_maps = [
        {"size": (0.24, 0.14), "pivot": (0.5, 0.5), "tex": "SynthBig.tga"},
        {"size": (0.08, 0.08), "pivot": (0.5, 0.5), "tex": "SynthSmall.tga"},
    ]
    probes["synth_leaves_style0.spt"] = build_synthetic_spt(
        size=100.0, bark_texture=bark_texture, levels=col_levels, leaf_maps=col_maps, leaf_collision=2, leaf_tolerance=0.35, leaf_lighting_style=0,
    )
    probes["synth_leaves_style1.spt"] = build_synthetic_spt(
        size=100.0, bark_texture=bark_texture, levels=col_levels, leaf_maps=col_maps, leaf_collision=2, leaf_tolerance=0.35, leaf_lighting_style=1,
    )

    # 8. Outer-tip blossom distribution (3000 = 0.85 vs 0.15, 3002 = 0.70, 4000 = 1)
    blossom_maps = [
        {"size": (0.16, 0.16), "pivot": (0.5, 0.5), "is_blossom": False, "tex": "SynthGreen.tga"},
        {"size": (0.06, 0.06), "pivot": (0.5, 0.5), "is_blossom": True, "tex": "SynthBlossom.tga"},
    ]
    probes["synth_blossom.spt"] = build_synthetic_spt(
        size=40.0, bark_texture=bark_texture, levels=col_levels, leaf_maps=blossom_maps,
        leaf_collision=2, leaf_tolerance=0.35, blossom_dist=0.85, blossom_weight=0.70,
    )
    probes["synth_blossom_wide.spt"] = build_synthetic_spt(
        size=40.0, bark_texture=bark_texture, levels=col_levels, leaf_maps=blossom_maps,
        leaf_collision=2, leaf_tolerance=0.35, blossom_dist=0.15, blossom_weight=0.70,
    )

    # 9. Leaf collision modes (3008 = 0 None, 1 Branch, vs 2 Tree above)
    probes["synth_leaves_col0.spt"] = build_synthetic_spt(
        size=100.0, bark_texture=bark_texture, levels=col_levels, leaf_maps=col_maps, leaf_collision=0, leaf_tolerance=0.35, leaf_lighting_style=0,
    )
    probes["synth_leaves_col1.spt"] = build_synthetic_spt(
        size=100.0, bark_texture=bark_texture, levels=col_levels, leaf_maps=col_maps, leaf_collision=1, leaf_tolerance=0.35, leaf_lighting_style=0,
    )

    # 10. Branch launch angle (6007 = 45 vs 110 deg) and child radius cap (6005 = 0.20 on 0.04 trunk)
    ang_trunk = {"len_min": 0.8, "len_max": 0.8, "rad_min": 0.04, "rad_max": 0.04, "sides": 8, "segs": 10, "first": 0.50, "last": 0.55, "freq": 5.0}
    probes["synth_angle_45.spt"] = build_synthetic_spt(
        size=100.0, bark_texture=bark_texture,
        levels=[ang_trunk, {"len_min": 0.4, "len_max": 0.4, "rad_min": 0.015, "rad_max": 0.015, "ang_min": 45.0, "ang_max": 45.0, "sides": 6, "segs": 6}, _leaf_level()],
    )
    probes["synth_angle_110.spt"] = build_synthetic_spt(
        size=100.0, bark_texture=bark_texture,
        levels=[ang_trunk, {"len_min": 0.4, "len_max": 0.4, "rad_min": 0.015, "rad_max": 0.015, "ang_min": 110.0, "ang_max": 110.0, "sides": 6, "segs": 7}, _leaf_level()],
    )
    probes["synth_rad_cap.spt"] = build_synthetic_spt(
        size=100.0, bark_texture=bark_texture,
        levels=[ang_trunk, {"len_min": 0.4, "len_max": 0.4, "rad_min": 0.20, "rad_max": 0.20, "ang_min": 60.0, "ang_max": 60.0, "sides": 6, "segs": 8}, _leaf_level()],
    )

    # 11. Isolated tilted-stem gravity centerline sweep (6001=0 vs 0.8; 6017 const vs rising)
    probes["synth_grav_stem_0.spt"] = build_synthetic_spt(
        size=100.0, bark_texture=bark_texture,
        levels=[{"len_min": 1.0, "len_max": 1.0, "rad_min": 0.04, "rad_max": 0.04, "ang_min": -30.0, "ang_max": -30.0, "sides": 8, "segs": 12, "grav_min": 0.0, "grav_max": 0.0}, _leaf_level()],
    )
    probes["synth_grav_stem_const.spt"] = build_synthetic_spt(
        size=100.0, bark_texture=bark_texture,
        levels=[{"len_min": 1.0, "len_max": 1.0, "rad_min": 0.04, "rad_max": 0.04, "ang_min": -30.0, "ang_max": -30.0, "sides": 8, "segs": 14, "grav_min": 0.8, "grav_max": 0.8, "gp_min": 1.0, "gp_max": 1.0, "gp_pts": [(0.0, 1.0), (1.0, 1.0)]}, _leaf_level()],
    )
    probes["synth_grav_stem_rise.spt"] = build_synthetic_spt(
        size=100.0, bark_texture=bark_texture,
        levels=[{"len_min": 1.0, "len_max": 1.0, "rad_min": 0.04, "rad_max": 0.04, "ang_min": -30.0, "ang_max": -30.0, "sides": 8, "segs": 16, "grav_min": 0.8, "grav_max": 0.8, "gp_min": 0.0, "gp_max": 1.0, "gp_pts": [(0.0, 0.0), (1.0, 1.0)]}, _leaf_level()],
    )

    # 12. Branch VB wind flexibility weights (6002 = 0.10 vs 0.80 with linear 6003)
    probes["synth_wind_low.spt"] = build_synthetic_spt(
        size=100.0, bark_texture=bark_texture,
        levels=[{"len_min": 1.0, "len_max": 1.0, "rad_min": 0.04, "rad_max": 0.04, "sides": 8, "segs": 10, "flex": 0.10}, _leaf_level()],
    )
    probes["synth_wind_high.spt"] = build_synthetic_spt(
        size=100.0, bark_texture=bark_texture,
        levels=[{"len_min": 1.0, "len_max": 1.0, "rad_min": 0.04, "rad_max": 0.04, "sides": 8, "segs": 12, "flex": 0.80}, _leaf_level()],
    )

    # 13. Bark UV tiling, absolute vs relative flags, and axial twist (6013..6016, 15003)
    probes["synth_uv_abs.spt"] = build_synthetic_spt(
        size=100.0, bark_texture=bark_texture,
        levels=[{"len_min": 1.0, "len_max": 1.0, "rad_min": 0.05, "rad_max": 0.05, "sides": 10, "segs": 10, "u_rep": 3.0, "v_rep": 5.0, "u_abs": True, "v_abs": True, "tex_twist": 0.0}, _leaf_level()],
    )
    probes["synth_uv_twist.spt"] = build_synthetic_spt(
        size=100.0, bark_texture=bark_texture,
        levels=[{"len_min": 1.0, "len_max": 1.0, "rad_min": 0.05, "rad_max": 0.05, "sides": 10, "segs": 12, "u_rep": 3.0, "v_rep": 5.0, "u_abs": True, "v_abs": True, "tex_twist": 2.0}, _leaf_level()],
    )
    probes["synth_uv_rel.spt"] = build_synthetic_spt(
        size=100.0, bark_texture=bark_texture,
        levels=[{"len_min": 1.0, "len_max": 1.0, "rad_min": 0.05, "rad_max": 0.05, "sides": 10, "segs": 14, "u_rep": 1.0, "v_rep": 2.0, "u_abs": False, "v_abs": False, "tex_twist": 0.0}, _leaf_level()],
    )
    return probes


def main() -> None:
    ap = argparse.ArgumentParser(description="Write synthetic .spt probes to a private dir.")
    ap.add_argument("--out", required=True, type=Path, help="Private output dir outside the repo.")
    ap.add_argument("--bark-texture", default="SynthBark.tga", help="Bark texture name for tag 2000.")
    args = ap.parse_args()
    args.out.mkdir(parents=True, exist_ok=True)
    suite = standard_probe_suite(bark_texture=args.bark_texture)
    for name, raw in sorted(suite.items()):
        p = args.out / name
        p.write_bytes(raw)
        print(f"wrote {name} ({len(raw)} bytes)")


if __name__ == "__main__":
    main()
