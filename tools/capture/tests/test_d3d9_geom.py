# Unit, analyzer, static 119-method, PE export, and runtime exclusion tests for
# tools/capture/d3d9_geom. Discovered automatically by CI via:
#   python -m unittest discover -s tools/capture/tests -v
from __future__ import annotations

import json
import math
import os
import re
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]
TOOL_DIR = REPO_ROOT / "tools" / "capture" / "d3d9_geom"
if str(TOOL_DIR) not in sys.path:
    sys.path.insert(0, str(TOOL_DIR))

import analyze_geom  # noqa: E402
import synth_spt  # noqa: E402

LEAF_DECL_48 = [
    {"stream": 0, "offset": 0, "type": 2, "method": 0, "usage": 0, "usage_index": 0},   # POSITION0:FLOAT3@0
    {"stream": 0, "offset": 12, "type": 2, "method": 0, "usage": 3, "usage_index": 0},  # NORMAL0:FLOAT3@12
    {"stream": 0, "offset": 24, "type": 1, "method": 0, "usage": 5, "usage_index": 0},  # TEXCOORD0:FLOAT2@24
    {"stream": 0, "offset": 32, "type": 3, "method": 0, "usage": 5, "usage_index": 1},  # TEXCOORD1:FLOAT4@32
]


def _write_complete_meta(fdir: Path, draws_recorded: int = 1, **extra: object) -> None:
    meta = {
        "tool": "d3d9_geom/2",
        "schema_version": 2,
        "frame": 10,
        "complete": True,
        "io_error": False,
        "draws_recorded": draws_recorded,
        "shaders_captured": False,
        "textures_captured": False,
        "shader_constants_captured": False,
    }
    meta.update(extra)
    (fdir / "meta.json").write_text(json.dumps(meta), encoding="utf-8")
    (fdir / "done.flag").write_text("d3d9_geom/2 ok\n", encoding="utf-8")


def _read_pe32_exports(dll_path: Path) -> set[str]:
    """Read exported symbol names directly from a 32-bit x86 PE32 DLL and verify zero unnamed exports."""
    raw = dll_path.read_bytes()
    pe_off = struct.unpack_from("<I", raw, 0x3C)[0]
    if raw[pe_off : pe_off + 4] != b"PE\0\0":
        raise ValueError("Invalid PE header")
    machine = struct.unpack_from("<H", raw, pe_off + 4)[0]
    if machine != 0x014C:  # IMAGE_FILE_MACHINE_I386 (32-bit x86)
        raise ValueError(f"Expected x86 PE machine 0x014C, got 0x{machine:04x}")
    num_sections = struct.unpack_from("<H", raw, pe_off + 6)[0]
    opt_size = struct.unpack_from("<H", raw, pe_off + 20)[0]
    opt_off = pe_off + 24
    magic = struct.unpack_from("<H", raw, opt_off)[0]
    if magic != 0x10B:  # PE32 (x86)
        raise ValueError(f"Expected 32-bit PE32 DLL, got magic 0x{magic:x}")
    exp_rva, _ = struct.unpack_from("<II", raw, opt_off + 96)
    sec_off = opt_off + opt_size
    sections = []
    for i in range(num_sections):
        base = sec_off + i * 40
        vsize, vrva, rsize, rptr = struct.unpack_from("<IIII", raw, base + 8)
        sections.append((vrva, max(vsize, rsize), rptr))

    def rva_to_off(rva: int) -> int:
        for vrva, span, rptr in sections:
            if vrva <= rva < vrva + span:
                return rptr + (rva - vrva)
        raise ValueError(f"RVA 0x{rva:x} not in any PE section")

    exp_off = rva_to_off(exp_rva)
    num_funcs = struct.unpack_from("<I", raw, exp_off + 20)[0]
    num_names = struct.unpack_from("<I", raw, exp_off + 24)[0]
    funcs_rva = struct.unpack_from("<I", raw, exp_off + 28)[0]
    names_rva = struct.unpack_from("<I", raw, exp_off + 32)[0]
    ords_rva = struct.unpack_from("<I", raw, exp_off + 36)[0]
    if num_funcs != num_names:
        raise ValueError(f"Unnamed ordinal-only export detected: NumberOfFunctions={num_funcs} != NumberOfNames={num_names}")
    funcs_off = rva_to_off(funcs_rva)
    names_off = rva_to_off(names_rva)
    ords_off = rva_to_off(ords_rva)
    non_zero_funcs = {i for i in range(num_funcs) if struct.unpack_from("<I", raw, funcs_off + i * 4)[0] != 0}
    if len(non_zero_funcs) != num_names:
        raise ValueError(f"Non-zero export slots ({len(non_zero_funcs)}) != NumberOfNames ({num_names})")
    seen_ordinals: set[int] = set()
    names: set[str] = set()
    for i in range(num_names):
        ord_idx = struct.unpack_from("<H", raw, ords_off + i * 2)[0]
        if ord_idx not in non_zero_funcs:
            raise ValueError(f"Name ordinal {ord_idx} does not map to a non-zero export slot")
        if ord_idx in seen_ordinals:
            raise ValueError(f"Duplicate name ordinal {ord_idx} (aliased export slot)")
        seen_ordinals.add(ord_idx)
        nrva = struct.unpack_from("<I", raw, names_off + i * 4)[0]
        noff = rva_to_off(nrva)
        end = raw.index(b"\0", noff)
        names.add(raw[noff:end].decode("ascii"))
    if seen_ordinals != non_zero_funcs:
        raise ValueError(f"Name ordinals {sorted(seen_ordinals)} do not cover all export slots {sorted(non_zero_funcs)}")
    return names


class SynthSptTests(unittest.TestCase):
    def test_standard_suite_is_deterministic_valid_and_all_distinct(self) -> None:
        a = synth_spt.standard_probe_suite()
        b = synth_spt.standard_probe_suite()
        self.assertEqual(set(a.keys()), set(b.keys()))
        self.assertEqual(len(a), 24)
        seen_payloads: dict[bytes, str] = {}
        for name, raw in a.items():
            self.assertEqual(raw, b[name], f"{name} must be deterministic")
            self.assertNotIn(raw, seen_payloads, f"{name} duplicates {seen_payloads.get(raw)}")
            seen_payloads[raw] = name
            tag, slen = struct.unpack_from("<II", raw, 0)
            self.assertEqual(tag, 1000)
            self.assertEqual(raw[8 : 8 + slen], b"__IdvSpt_02_")
            self.assertIn(struct.pack("<II", 14001, 13001), raw, f"{name} missing 14001/13001 markers")


class AnalyzeGeomTests(unittest.TestCase):
    def test_recovers_scale_packing_flare_uv_and_wind(self) -> None:
        sides, segs, pack = 8, 10, 2.0
        verts = []
        for i in range(segs + 1):
            s = (i / float(segs)) ** pack
            z = 1000.0 * s
            rad = 80.0 if i == 0 else 40.0
            for k in range(sides + 1):
                frac = k / float(sides)
                ang = frac * math.tau
                u = 3.0 * frac + 2.0 * s
                v = -5.0 * s
                verts.append(
                    analyze_geom.DecodedVertex(
                        pos=(rad * math.cos(ang), rad * math.sin(ang), z),
                        normal=(math.cos(ang), math.sin(ang), 0.0),
                        uv0=(u, v),
                        wind4=(0.8 * s, 0.0, 0.0, 0.0),
                    )
                )
        summary = analyze_geom.summarize_branch_vb(verts, sides=sides, segs=segs)
        self.assertAlmostEqual(summary["height_z"], 1000.0, places=2)
        self.assertAlmostEqual(summary["estimated_pack_exp"], 2.0, places=2)
        self.assertAlmostEqual(summary["base_to_mid_radius_ratio"], 2.0, places=2)
        self.assertAlmostEqual(summary["start_polar_deg"], 0.0, places=2)
        self.assertAlmostEqual(summary["tip_polar_deg"], 0.0, places=2)
        self.assertAlmostEqual(summary["uv_u_ring_span"], 3.0, places=2)
        self.assertAlmostEqual(summary["uv_v_axial_delta"], -5.0, places=2)
        self.assertAlmostEqual(summary["uv_u_axial_twist"], 2.0, places=2)
        self.assertAlmostEqual(summary["wind_base_vec4"][0], 0.0, places=3)
        self.assertAlmostEqual(summary["wind_tip_vec4"][0], 0.8, places=3)

    def test_branch_72b_blendindices_wind_decoded_end_to_end_and_decoy_texcoord_ignored(self) -> None:
        # Exact 72-byte 6-element branch declaration from docs/spec-notes/speedtree.md:
        # POSITION0@0, NORMAL0@12, TEXCOORD0@24, TANGENT0@32, BINORMAL0@44, BLENDINDICES0@56
        branch_decl_72 = [
            {"stream": 0, "offset": 0, "type": 2, "method": 0, "usage": 0, "usage_index": 0},   # POSITION0:FLOAT3@0
            {"stream": 0, "offset": 12, "type": 2, "method": 0, "usage": 3, "usage_index": 0},  # NORMAL0:FLOAT3@12
            {"stream": 0, "offset": 24, "type": 1, "method": 0, "usage": 5, "usage_index": 0},  # TEXCOORD0:FLOAT2@24
            {"stream": 0, "offset": 32, "type": 2, "method": 0, "usage": 6, "usage_index": 0},  # TANGENT0:FLOAT3@32
            {"stream": 0, "offset": 44, "type": 2, "method": 0, "usage": 7, "usage_index": 0},  # BINORMAL0:FLOAT3@44
            {"stream": 0, "offset": 56, "type": 3, "method": 0, "usage": 2, "usage_index": 0},  # BLENDINDICES0:FLOAT4@56
        ]
        # Decoy declaration placing TEXCOORD1:FLOAT4@56 instead of BLENDINDICES0 -> MUST NOT emit wind!
        decoy_only_decl_72 = branch_decl_72[:-1] + [
            {"stream": 0, "offset": 56, "type": 3, "method": 0, "usage": 5, "usage_index": 1},  # TEXCOORD1:FLOAT4@56
        ]
        # Mixed declaration with BOTH decoy TEXCOORD1:FLOAT4@32 (value 99.0) AND real BLENDINDICES0:FLOAT4@56
        mixed_decl_72 = [
            {"stream": 0, "offset": 0, "type": 2, "method": 0, "usage": 0, "usage_index": 0},   # POSITION0:FLOAT3@0
            {"stream": 0, "offset": 12, "type": 2, "method": 0, "usage": 3, "usage_index": 0},  # NORMAL0:FLOAT3@12
            {"stream": 0, "offset": 24, "type": 1, "method": 0, "usage": 5, "usage_index": 0},  # TEXCOORD0:FLOAT2@24
            {"stream": 0, "offset": 32, "type": 3, "method": 0, "usage": 5, "usage_index": 1},  # decoy TEXCOORD1:FLOAT4@32
            {"stream": 0, "offset": 56, "type": 3, "method": 0, "usage": 2, "usage_index": 0},  # real BLENDINDICES0:FLOAT4@56
        ]

        sides, segs = 6, 4
        vb_real = bytearray()
        vb_mixed = bytearray()
        for i in range(segs + 1):
            s = i / float(segs)
            z = 500.0 * s
            wx = 0.75 * (s * s)  # 0.0 at base, 0.1875 at mid (s=0.5), 0.75 at tip (s=1.0)
            for k in range(sides + 1):
                ang = (k / float(sides)) * math.tau
                px, py = 30.0 * math.cos(ang), 30.0 * math.sin(ang)
                nx, ny = math.cos(ang), math.sin(ang)
                u, v = 2.0 * (k / float(sides)), -4.0 * s
                # 72 bytes = 18 floats
                vb_real += struct.pack(
                    "<3f3f2f3f3f4f",
                    px, py, z,
                    nx, ny, 0.0,
                    u, v,
                    -ny, nx, 0.0,
                    0.0, 0.0, 1.0,
                    wx, 9.5, -2.5, 1.0,  # .x = wind weight, distinct .y/.z/.w
                )
                vb_mixed += struct.pack(
                    "<3f3f2f4f2f4f",
                    px, py, z,
                    nx, ny, 0.0,
                    u, v,
                    99.0, 88.0, 77.0, 66.0,  # decoy TEXCOORD1:FLOAT4@32
                    0.0, 0.0,                # padding @48..55
                    wx, 9.5, -2.5, 1.0,      # real BLENDINDICES0:FLOAT4@56
                )
        n_verts = (sides + 1) * (segs + 1)
        with tempfile.TemporaryDirectory() as td:
            fdir = Path(td)
            _write_complete_meta(fdir, draws_recorded=3)
            (fdir / "vb_branch.bin").write_bytes(bytes(vb_real))
            (fdir / "vb_mixed.bin").write_bytes(bytes(vb_mixed))
            draws = [
                {
                    "draw_index": 0, "kind": "DP", "prim_type": analyze_geom.D3DPT_TRIANGLESTRIP,
                    "base_vertex_index": 0, "min_vertex_index": 0, "num_vertices": n_verts,
                    "start_index": 0, "prim_count": n_verts - 2, "stream0_vb_id": 1,
                    "stream0_vb_file": "vb_branch.bin", "vb_slice_first_vertex": 0,
                    "vb_slice_vertex_count": n_verts, "vb_slice_bytes": len(vb_real),
                    "stream0_offset": 0, "stream0_stride": 72, "fvf": 0, "decl": branch_decl_72,
                },
                {
                    "draw_index": 1, "kind": "DP", "prim_type": analyze_geom.D3DPT_TRIANGLESTRIP,
                    "base_vertex_index": 0, "min_vertex_index": 0, "num_vertices": n_verts,
                    "start_index": 0, "prim_count": n_verts - 2, "stream0_vb_id": 1,
                    "stream0_vb_file": "vb_branch.bin", "vb_slice_first_vertex": 0,
                    "vb_slice_vertex_count": n_verts, "vb_slice_bytes": len(vb_real),
                    "stream0_offset": 0, "stream0_stride": 72, "fvf": 0, "decl": decoy_only_decl_72,
                },
                {
                    "draw_index": 2, "kind": "DP", "prim_type": analyze_geom.D3DPT_TRIANGLESTRIP,
                    "base_vertex_index": 0, "min_vertex_index": 0, "num_vertices": n_verts,
                    "start_index": 0, "prim_count": n_verts - 2, "stream0_vb_id": 2,
                    "stream0_vb_file": "vb_mixed.bin", "vb_slice_first_vertex": 0,
                    "vb_slice_vertex_count": n_verts, "vb_slice_bytes": len(vb_mixed),
                    "stream0_offset": 0, "stream0_stride": 72, "fvf": 0, "decl": mixed_decl_72,
                },
            ]
            (fdir / "draws.jsonl").write_text("\n".join(json.dumps(d) for d in draws) + "\n", encoding="utf-8")
            rep = analyze_geom.analyze_frame(fdir, sides=sides, segs=segs)
            self.assertEqual(rep["draws_analyzed"], 3)

            r0 = rep["records"][0]
            self.assertIn("BLENDINDICES0:FLOAT4@56", r0["decl_summary"])
            self.assertAlmostEqual(r0["summary"]["wind_base_vec4"][0], 0.0, places=4)
            self.assertAlmostEqual(r0["summary"]["wind_mid_vec4"][0], 0.1875, places=4)
            self.assertAlmostEqual(r0["summary"]["wind_tip_vec4"][0], 0.75, places=4)

            # Decoy TEXCOORD1:FLOAT4 without BLENDINDICES0 must NOT be interpreted as wind!
            r1 = rep["records"][1]
            self.assertNotIn("wind_base_vec4", r1["summary"])
            self.assertNotIn("wind_mid_vec4", r1["summary"])
            self.assertNotIn("wind_tip_vec4", r1["summary"])

            # Mixed layout: real BLENDINDICES0 wins over decoy TEXCOORD1 (99.0)!
            r2 = rep["records"][2]
            self.assertAlmostEqual(r2["summary"]["wind_base_vec4"][0], 0.0, places=4)
            self.assertAlmostEqual(r2["summary"]["wind_mid_vec4"][0], 0.1875, places=4)
            self.assertAlmostEqual(r2["summary"]["wind_tip_vec4"][0], 0.75, places=4)

    def test_dip_negative_base_vertex_strip_fan_and_child_cli_summary(self) -> None:
        l0_s, l0_g, l1_s, l1_g = 6, 4, 4, 2
        verts = []
        for i in range(l0_g + 1):
            for k in range(l0_s + 1):
                a = (k / float(l0_s)) * math.tau
                verts.append((20.0 * math.cos(a), 20.0 * math.sin(a), 100.0 * i, 0.0, 0.0, 1.0))
        d = (math.sqrt(0.5), 0.0, math.sqrt(0.5))
        u_ax = (-math.sqrt(0.5), 0.0, math.sqrt(0.5))
        v_ax = (0.0, 1.0, 0.0)
        for i in range(l1_g + 1):
            cx, cy, cz = d[0] * 50.0 * i, 0.0, 200.0 + d[2] * 50.0 * i
            r = 16.0 * (1.0 - 0.5 * i / l1_g)
            for k in range(l1_s + 1):
                a = (k / float(l1_s)) * math.tau
                px = cx + r * (u_ax[0] * math.cos(a) + v_ax[0] * math.sin(a))
                py = cy + r * (u_ax[1] * math.cos(a) + v_ax[1] * math.sin(a))
                pz = cz + r * (u_ax[2] * math.cos(a) + v_ax[2] * math.sin(a))
                verts.append((px, py, pz, 0.0, 0.0, 1.0))

        with tempfile.TemporaryDirectory() as td:
            fdir = Path(td)
            _write_complete_meta(fdir, draws_recorded=1)
            vb_bytes = b"".join(struct.pack("<6f", *v) for v in verts)
            (fdir / "vb_1_g1_o0_n1200.bin").write_bytes(vb_bytes)
            indices = [10 + i for i in range(len(verts))]
            ib_bytes = b"".join(struct.pack("<I", idx) for idx in indices)
            (fdir / "ib_2_g1_o0_n200.bin").write_bytes(ib_bytes)
            draw = {
                "draw_index": 0,
                "kind": "DIP",
                "prim_type": analyze_geom.D3DPT_TRIANGLESTRIP,
                "base_vertex_index": -10,
                "min_vertex_index": 10,
                "num_vertices": len(verts),
                "start_index": 0,
                "prim_count": len(verts) - 2,
                "stream0_vb_id": 1,
                "stream0_vb_file": "vb_1_g1_o0_n1200.bin",
                "vb_slice_first_vertex": 0,
                "vb_slice_vertex_count": len(verts),
                "vb_slice_bytes": len(vb_bytes),
                "stream0_offset": 0,
                "stream0_stride": 24,
                "fvf": 0,
                "ib_id": 2,
                "ib_file": "ib_2_g1_o0_n200.bin",
                "ib_format": analyze_geom.D3DFMT_INDEX32,
                "ib_index_count": len(indices),
                "decl": [
                    {"stream": 0, "offset": 0, "type": 2, "method": 0, "usage": 0, "usage_index": 0},
                    {"stream": 0, "offset": 12, "type": 2, "method": 0, "usage": 3, "usage_index": 0},
                ],
            }
            (fdir / "draws.jsonl").write_text(json.dumps(draw) + "\n", encoding="utf-8")
            report = analyze_geom.analyze_frame(
                fdir, sides=l0_s, segs=l0_g, child_sides=l1_s, child_segs=l1_g, draw_index=0
            )
            rec = report["records"][0]
            self.assertEqual(rec["decl_summary"], ["POSITION0:FLOAT3@0", "NORMAL0:FLOAT3@12"])
            self.assertEqual(rec["triangles_decoded"], len(verts) - 2)
            self.assertEqual(rec["children"]["child_count"], 1)
            self.assertAlmostEqual(rec["children"]["mean_launch_polar_deg"], 45.0, places=1)
            self.assertAlmostEqual(rec["children"]["child_to_parent_radius_ratio"], 0.8, places=2)

    def test_triangle_fan_sequence_shifted_decl_offsets_and_strict_certification(self) -> None:
        # Full triangle-fan decoded sequence check (root=0 -> (0,1,2), (0,2,3), (0,3,4))
        fan_tris = analyze_geom.decode_triangles(analyze_geom.D3DPT_TRIANGLEFAN, [0, 1, 2, 3, 4])
        self.assertEqual(fan_tris, [(0, 1, 2), (0, 2, 3), (0, 3, 4)])
        self.assertEqual(analyze_geom.expected_index_count(analyze_geom.D3DPT_TRIANGLEFAN, 3), 5)
        with self.assertRaises(ValueError):
            analyze_geom.expected_index_count(2, 4)  # D3DPT_LINELIST rejected

        # Shifted declaration: NORMAL0@0, POSITION0@12 (proves R2-05 offset-based decoding!)
        with tempfile.TemporaryDirectory() as td:
            fdir = Path(td)
            _write_complete_meta(fdir, draws_recorded=1)
            # 5 vertices: (nx, ny, nz, x, y, z)
            raw_verts = [
                (0.0, 0.0, 1.0, 0.0, 0.0, 0.0),
                (0.0, 0.0, 1.0, 10.0, 0.0, 25.0),
                (0.0, 0.0, 1.0, 10.0, 10.0, 50.0),
                (0.0, 0.0, 1.0, 0.0, 10.0, 75.0),
                (0.0, 0.0, 1.0, -10.0, 0.0, 100.0),
            ]
            vb = b"".join(struct.pack("<6f", *v) for v in raw_verts)
            (fdir / "vb_fan.bin").write_bytes(vb)
            draw = {
                "draw_index": 0,
                "kind": "DP",
                "prim_type": analyze_geom.D3DPT_TRIANGLEFAN,
                "base_vertex_index": 0,
                "min_vertex_index": 0,
                "num_vertices": 5,
                "start_index": 0,
                "prim_count": 3,
                "stream0_vb_id": 1,
                "stream0_vb_file": "vb_fan.bin",
                "vb_slice_first_vertex": 0,
                "vb_slice_vertex_count": 5,
                "vb_slice_bytes": len(vb),
                "stream0_offset": 0,
                "stream0_stride": 24,
                "fvf": 0,
                "decl": [
                    {"stream": 0, "offset": 0, "type": 2, "method": 0, "usage": 3, "usage_index": 0},   # NORMAL0@0
                    {"stream": 0, "offset": 12, "type": 2, "method": 0, "usage": 0, "usage_index": 0},  # POSITION0@12
                ],
            }
            (fdir / "draws.jsonl").write_text(json.dumps(draw) + "\n", encoding="utf-8")
            rep = analyze_geom.analyze_frame(fdir)
            rec = rep["records"][0]
            self.assertEqual(rec["triangles_decoded"], 3)
            self.assertAlmostEqual(rec["summary"]["height_z"], 100.0, places=2)
            self.assertAlmostEqual(rec["summary"]["width_xy"], 20.0, places=2)
            self.assertNotIn("uv_u_ring_span", rec["summary"])  # TEXCOORD0 not declared -> omitted!

            # Missing POSITION0 in declaration must raise ValueError
            draw["decl"] = [{"stream": 0, "offset": 0, "type": 2, "method": 0, "usage": 3, "usage_index": 0}]
            (fdir / "draws.jsonl").write_text(json.dumps(draw) + "\n", encoding="utf-8")
            with self.assertRaises(ValueError):
                analyze_geom.analyze_frame(fdir)

            # Strict certification checks (R2-09 + R3-08): missing fields, schema_version,
            # old plain "ok", missing vb_slice_bytes, and missing unselected draw files!
            good_decl = [
                {"stream": 0, "offset": 0, "type": 2, "method": 0, "usage": 3, "usage_index": 0},
                {"stream": 0, "offset": 12, "type": 2, "method": 0, "usage": 0, "usage_index": 0},
            ]
            draw["decl"] = good_decl
            (fdir / "draws.jsonl").write_text(json.dumps(draw) + "\n", encoding="utf-8")
            for bad_meta in (
                {"tool": "d3d9_geom/2", "schema_version": 2, "io_error": False, "draws_recorded": 1, "shaders_captured": False, "textures_captured": False, "shader_constants_captured": False},
                {"tool": "d3d9_geom/2", "schema_version": 2, "complete": True, "draws_recorded": 1, "shaders_captured": False, "textures_captured": False, "shader_constants_captured": False},
                {"schema_version": 2, "complete": True, "io_error": False, "draws_recorded": 1, "shaders_captured": False, "textures_captured": False, "shader_constants_captured": False},
                {"tool": "d3d9_geom/2", "complete": True, "io_error": False, "draws_recorded": 1, "shaders_captured": False, "textures_captured": False, "shader_constants_captured": False},  # missing schema_version
                {"tool": "d3d9_geom/2", "schema_version": 1, "complete": True, "io_error": False, "draws_recorded": 1, "shaders_captured": False, "textures_captured": False, "shader_constants_captured": False},  # old schema_version
                {"tool": "d3d9_geom/2", "schema_version": 2, "complete": True, "io_error": False, "draws_recorded": 2, "shaders_captured": False, "textures_captured": False, "shader_constants_captured": False},
                {"tool": "d3d9_geom/2", "schema_version": 2, "complete": True, "io_error": False, "draws_recorded": 1, "textures_captured": False, "shader_constants_captured": False},
            ):
                (fdir / "meta.json").write_text(json.dumps(bad_meta), encoding="utf-8")
                (fdir / "done.flag").write_text("d3d9_geom/2 ok\n", encoding="utf-8")
                with self.assertRaises(ValueError):
                    analyze_geom.validate_run_dir(fdir)

            # Empty and legacy plain "ok" done.flag MUST both be rejected (R3-08)!
            _write_complete_meta(fdir, draws_recorded=1)
            for bad_done in ("", "ok\n"):
                (fdir / "done.flag").write_text(bad_done, encoding="utf-8")
                with self.assertRaises(ValueError):
                    analyze_geom.validate_run_dir(fdir)

            # Missing mandatory vb_slice_bytes must fail certification!
            _write_complete_meta(fdir, draws_recorded=1)
            draw_no_size = dict(draw)
            draw_no_size.pop("vb_slice_bytes")
            (fdir / "draws.jsonl").write_text(json.dumps(draw_no_size) + "\n", encoding="utf-8")
            with self.assertRaises(ValueError):
                analyze_geom.validate_run_dir(fdir)

            # Missing file referenced by an UNSELECTED draw must still fail analyze_frame(--draw 0)!
            _write_complete_meta(fdir, draws_recorded=2)
            draw1_missing = dict(draw)
            draw1_missing["draw_index"] = 1
            draw1_missing["stream0_vb_file"] = "vb_missing.bin"
            (fdir / "draws.jsonl").write_text(json.dumps(draw) + "\n" + json.dumps(draw1_missing) + "\n", encoding="utf-8")
            with self.assertRaises(ValueError):
                analyze_geom.analyze_frame(fdir, draw_index=0)

            # R4-04: Correctly-sized but semantically corrupt IB on an UNSELECTED draw (index out of range)
            # AND contradictory vb_compacted/ib_remapped flags must both fail analyze_frame(--draw 0)!
            (fdir / "ib_bad.bin").write_bytes(struct.pack("<3H", 0, 1, 999))  # 6B exact size, idx 999 OOB!
            draw1_bad_ib = {
                "draw_index": 1, "kind": "DIP", "prim_type": analyze_geom.D3DPT_TRIANGLELIST,
                "base_vertex_index": 0, "min_vertex_index": 0, "num_vertices": 5,
                "start_index": 0, "prim_count": 1, "stream0_vb_id": 1,
                "stream0_vb_file": "vb_fan.bin", "vb_compacted": False,
                "vb_slice_first_vertex": 0, "vb_slice_vertex_count": 5, "vb_slice_bytes": len(vb),
                "stream0_offset": 0, "stream0_stride": 24, "fvf": 0,
                "ib_id": 2, "ib_file": "ib_bad.bin", "ib_remapped": False,
                "ib_format": analyze_geom.D3DFMT_INDEX16, "ib_index_count": 3, "decl": good_decl,
            }
            (fdir / "draws.jsonl").write_text(json.dumps(draw) + "\n" + json.dumps(draw1_bad_ib) + "\n", encoding="utf-8")
            with self.assertRaises(ValueError):
                analyze_geom.analyze_frame(fdir, draw_index=0)

            (fdir / "ib_ok.bin").write_bytes(struct.pack("<3H", 0, 1, 2))
            draw1_mismatch = dict(draw1_bad_ib)
            draw1_mismatch["ib_file"] = "ib_ok.bin"
            draw1_mismatch["vb_compacted"] = True
            draw1_mismatch["ib_remapped"] = False
            (fdir / "draws.jsonl").write_text(json.dumps(draw) + "\n" + json.dumps(draw1_mismatch) + "\n", encoding="utf-8")
            with self.assertRaises(ValueError):
                analyze_geom.analyze_frame(fdir, draw_index=0)

    def test_leaf_summary_validates_all_cards_and_respects_declared_semantics(self) -> None:
        def make_leaf_run(td: Path, nzs: list[float], decl: list[dict], break_card1: bool = False) -> None:
            _write_complete_meta(td, draws_recorded=1)
            vb = bytearray()
            positions = [(0.0, 0.0, 100.0), (25.0, 0.0, 100.0), (50.0, 0.0, 100.0), (75.0, 0.0, 100.0)]
            for idx, (pos, nz) in enumerate(zip(positions, nzs)):
                u0, u1 = (1.0, 0.0) if (idx % 2 == 1) else (0.0, 1.0)
                for corner_i, (u, v) in enumerate([(u0, 0.0), (u1, 0.0), (u1, 1.0), (u0, 1.0)]):
                    px = pos[0] + (5.0 if (break_card1 and idx == 1 and corner_i == 2) else 0.0)
                    vb += struct.pack("<12f", px, pos[1], pos[2], 0.0, 0.0, nz, u, v, 0.0, 4.0, 0.9, 1.0)
            (td / "vb_1_g1_o0_n768.bin").write_bytes(bytes(vb))
            ib = bytearray()
            for c in range(4):
                b = c * 4
                ib += struct.pack("<6H", b, b + 1, b + 2, b, b + 2, b + 3)
            (td / "ib_2_g1_o0_n48.bin").write_bytes(bytes(ib))
            draw = {
                "draw_index": 0,
                "kind": "DIP",
                "prim_type": analyze_geom.D3DPT_TRIANGLELIST,
                "base_vertex_index": 0,
                "min_vertex_index": 0,
                "num_vertices": 16,
                "start_index": 0,
                "prim_count": 8,
                "stream0_vb_id": 1,
                "stream0_vb_file": "vb_1_g1_o0_n768.bin",
                "vb_slice_first_vertex": 0,
                "vb_slice_vertex_count": 16,
                "vb_slice_bytes": len(vb),
                "stream0_offset": 0,
                "stream0_stride": 48,
                "fvf": 0,
                "ib_id": 2,
                "ib_file": "ib_2_g1_o0_n48.bin",
                "ib_format": analyze_geom.D3DFMT_INDEX16,
                "ib_index_count": 24,
                "decl": decl,
            }
            (td / "draws.jsonl").write_text(json.dumps(draw) + "\n", encoding="utf-8")

        with tempfile.TemporaryDirectory() as td1, tempfile.TemporaryDirectory() as td2, tempfile.TemporaryDirectory() as td3, tempfile.TemporaryDirectory() as td4:
            p1, p2, p3, p4 = Path(td1), Path(td2), Path(td3), Path(td4)
            make_leaf_run(p1, [0.8, -0.4, 0.6, -0.2], LEAF_DECL_48)
            make_leaf_run(p2, [0.9, 0.7, 0.85, 0.6], LEAF_DECL_48)
            rep = analyze_geom.analyze_frame(p1)
            s = rep["records"][0]["summary"]
            self.assertEqual(rep["records"][0]["kind"], "leaf_cards")
            self.assertEqual(s["cards"], 4)
            self.assertAlmostEqual(s["mirrored_u_frac"], 0.5, places=3)
            self.assertAlmostEqual(s["min_linf_dist"], 25.0, places=2)
            self.assertAlmostEqual(s["normal_nz_neg_frac"], 0.5, places=3)

            cmp = analyze_geom.compare_leaf_runs(p1, p2)
            self.assertTrue(cmp["card_count_equal"])
            self.assertTrue(cmp["positions_identical"])
            self.assertGreater(cmp["max_normal_nz_delta"], 1.0)

            # Position-only decl MUST NOT invent normal or UV stats!
            make_leaf_run(p3, [0.8, -0.4, 0.6, -0.2], [LEAF_DECL_48[0]])
            s3 = analyze_geom.analyze_frame(p3)["records"][0]["summary"]
            self.assertEqual(s3["cards"], 4)
            self.assertNotIn("normal_nz_min", s3)
            self.assertNotIn("mirrored_u_frac", s3)

            # Card #1 non-coincident vertex MUST disqualify leaf_cards classification!
            make_leaf_run(p4, [0.8, -0.4, 0.6, -0.2], LEAF_DECL_48, break_card1=True)
            self.assertEqual(analyze_geom.analyze_frame(p4)["records"][0]["kind"], "branch_or_mesh")


class CleanRoomComplianceTests(unittest.TestCase):
    def test_all_119_device_methods_audited_and_no_forbidden_apis_or_host_paths(self) -> None:
        src = (TOOL_DIR / "d3d9_geom.cpp").read_text(encoding="utf-8")
        for banned in (
            "d3dcompiler",
            "D3DDisassemble",
            "ReadProcessMemory",
            "VirtualProtect",
            "DetourAttach",
            "MH_CreateHook",
            "Oblivion.exe",
            "LockRect",
            "fnv-private",
        ):
            self.assertNotIn(banned, src, f"Forbidden token {banned!r} in d3d9_geom.cpp")

        start = src.index("class DeviceProxy final : public IDirect3DDevice9 {")
        end = src.index("// IDirect3D9 proxy", start)
        dev_src = src[start:end]

        method_re = re.compile(
            r"STDMETHOD(?:_\([^,]+,\s*([A-Za-z0-9_]+)\)|\(([A-Za-z0-9_]+)\))\s*\([^)]*\)\s*override\s*(?:;|(\{))",
        )
        allowed_proxy_logic = {
            "QueryInterface",
            "AddRef",
            "Release",
            "GetDirect3D",
            "Reset",
            "Present",
            "CreateVertexBuffer",
            "CreateIndexBuffer",
            "CreateVertexDeclaration",
            "CreateStateBlock",
            "BeginStateBlock",
            "EndStateBlock",
            "DrawPrimitive",
            "DrawIndexedPrimitive",
            "DrawPrimitiveUP",
            "DrawIndexedPrimitiveUP",
            "ProcessVertices",
            "SetVertexDeclaration",
            "GetVertexDeclaration",
            "SetFVF",
            "SetStreamSource",
            "GetStreamSource",
            "SetIndices",
            "GetIndices",
        }
        found_methods: list[str] = []
        for m in method_re.finditer(dev_src):
            name = m.group(1) or m.group(2)
            found_methods.append(name)
            if name in allowed_proxy_logic:
                continue
            self.assertIsNotNone(m.group(3), f"Expected inline body for pass-through {name}")
            brace_start = m.end() - 1
            depth = 0
            pos = brace_start
            while pos < len(dev_src):
                if dev_src[pos] == "{":
                    depth += 1
                elif dev_src[pos] == "}":
                    depth -= 1
                    if depth == 0:
                        break
                pos += 1
            body = dev_src[brace_start + 1 : pos].strip()
            ok = (
                (body.startswith(f"return real_->{name}(") or body.startswith(f"real_->{name}("))
                and body.count(";") == 1
                and "\n" not in body
            )
            self.assertTrue(ok, f"DeviceProxy::{name} must be a strict 1-line pass-through, got: {body!r}")

        self.assertEqual(len(found_methods), 119, f"Expected all 119 IDirect3DDevice9 methods, found {len(found_methods)}")
        self.assertEqual(len(set(found_methods)), 119, "Duplicate IDirect3DDevice9 method detected")

    def test_license_and_docs_have_no_missing_license_txt_or_private_host_paths(self) -> None:
        lic = (TOOL_DIR / "LICENSE-EXCEPTION.txt").read_text(encoding="utf-8")
        self.assertNotIn("LICENSE.txt", lic)
        self.assertIn("LICENSE", lic)
        self.assertTrue((REPO_ROOT / "LICENSE").is_file())
        for fname in ("README.md", "d3d9_geom.ini.example", "build.ps1", "LICENSE-EXCEPTION.txt"):
            txt = (TOOL_DIR / fname).read_text(encoding="utf-8")
            self.assertNotIn("fnv-private", txt, f"Hardcoded host path in {fname}")


class RuntimeExclusionHarnessTests(unittest.TestCase):
    def test_windows_msvc_runtime_shader_texture_exclusion_pe_exports_and_analyze_roundtrip(self) -> None:
        if os.name != "nt":
            self.skipTest("Windows MSVC runtime harness only runs on Windows")
        vswhere = Path(os.environ.get("ProgramFiles(x86)", r"C:\Program Files (x86)")) / (
            r"Microsoft Visual Studio\Installer\vswhere.exe"
        )
        if not vswhere.is_file():
            self.skipTest("Visual Studio Build Tools not installed on this runner")

        with tempfile.TemporaryDirectory(prefix="d3d9_geom_ci_") as td:
            out_dir = Path(td) / "build"
            emit_dir = Path(td) / "emit"
            res = subprocess.run(
                [
                    "pwsh", "-NoProfile", "-File", str(TOOL_DIR / "build.ps1"),
                    "-OutDir", str(out_dir), "-RunTests",
                ],
                capture_output=True,
                text=True,
                check=False,
            )
            self.assertEqual(res.returncode, 0, f"build.ps1 -RunTests failed:\n{res.stdout}\n{res.stderr}")
            self.assertIn("JUNCTION_REPARSE_CHECK=EXECUTED", res.stdout, "Junction reparse test did not execute")
            dll_path = out_dir / "d3d9.dll"
            self.assertTrue(dll_path.is_file())

            # Verify exact x86 PE32 machine & export table of the built production DLL (9 named exports, 0 ordinal-only).
            exports = _read_pe32_exports(dll_path)
            self.assertEqual(
                exports,
                {
                    "Direct3DCreate9",
                    "Direct3DCreate9Ex",
                    "D3DPERF_BeginEvent",
                    "D3DPERF_EndEvent",
                    "D3DPERF_SetMarker",
                    "D3DPERF_SetRegion",
                    "D3DPERF_QueryRepeatFrame",
                    "D3DPERF_SetOptions",
                    "D3DPERF_GetStatus",
                },
            )

            # Run harness in --emit-dir mode and verify analyze_geom parses ALL 3 draws:
            # dense leaf draw, compacted sparse draw (excluding interior vertex 50), and
            # partial-declaration draw (excluding undeclared intra-stride padding bytes).
            exe = out_dir / "d3d9_geom_test.exe"
            r2 = subprocess.run([str(exe), "--emit-dir", str(emit_dir)], capture_output=True, text=True, check=False)
            self.assertEqual(r2.returncode, 0, f"d3d9_geom_test --emit-dir failed:\n{r2.stdout}\n{r2.stderr}")
            run_dirs = [p for p in emit_dir.iterdir() if p.is_dir() and p.name.startswith("run_")]
            self.assertEqual(len(run_dirs), 1)
            report = analyze_geom.analyze_frame(run_dirs[0])
            self.assertEqual(report["draws_analyzed"], 3)

            rec0 = report["records"][0]
            self.assertEqual(rec0["kind"], "leaf_cards")
            self.assertEqual(rec0["vertices_referenced"], 4)
            self.assertEqual(rec0["triangles_decoded"], 2)
            self.assertEqual(rec0["decl_summary"][0], "POSITION0:FLOAT3@0")
            self.assertEqual(rec0["summary"]["cards"], 1)

            rec1 = report["records"][1]
            self.assertEqual(rec1["kind"], "branch_or_mesh")
            self.assertEqual(rec1["vertices_referenced"], 6)
            self.assertEqual(rec1["triangles_decoded"], 2)
            self.assertAlmostEqual(rec1["summary"]["height_z"], 40.0, places=2)
            self.assertAlmostEqual(rec1["summary"]["width_xy"], 30.0, places=2)

            rec2 = report["records"][2]
            self.assertEqual(rec2["kind"], "branch_or_mesh")
            self.assertEqual(rec2["vertices_referenced"], 4)
            self.assertEqual(rec2["decl_summary"], ["POSITION0:FLOAT3@0"])
            self.assertAlmostEqual(rec2["summary"]["height_z"], 30.0, places=2)
            self.assertNotIn("uv_u_ring_span", rec2["summary"])
            self.assertNotIn("wind_base_vec4", rec2["summary"])

            # R4-01: Verify same-VB, same-decl, same-length (288B) draws at stride 48 vs 72
            # produce TWO distinct properly masked files decoded independently by analyze_frame()!
            stride_dir = Path(td) / "emit_stride"
            r3 = subprocess.run([str(exe), "--emit-stride-dir", str(stride_dir)], capture_output=True, text=True, check=False)
            self.assertEqual(r3.returncode, 0, f"d3d9_geom_test --emit-stride-dir failed:\n{r3.stdout}\n{r3.stderr}")
            s_runs = [p for p in stride_dir.iterdir() if p.is_dir() and p.name.startswith("run_")]
            self.assertEqual(len(s_runs), 1)
            srep = analyze_geom.analyze_frame(s_runs[0])
            self.assertEqual(srep["draws_analyzed"], 2)
            self.assertEqual(srep["meta"]["vbs_written"], 2)
            self.assertEqual(srep["records"][0]["stride"], 48)
            self.assertEqual(srep["records"][0]["vertices_referenced"], 6)
            self.assertAlmostEqual(srep["records"][0]["summary"]["height_z"], 50.0, places=2)
            self.assertEqual(srep["records"][1]["stride"], 72)
            self.assertEqual(srep["records"][1]["vertices_referenced"], 4)
            self.assertAlmostEqual(srep["records"][1]["summary"]["height_z"], 300.0, places=2)


if __name__ == "__main__":
    unittest.main()
