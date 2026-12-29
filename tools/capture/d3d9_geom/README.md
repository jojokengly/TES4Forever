# d3d9_geom — filtered Direct3D 9 geometry-only capture tool

`d3d9_geom` is a standalone 32-bit Windows Direct3D 9 COM proxy DLL for black-box
geometry observation of SpeedTree (`.spt`) outputs in an unmodified copy of
*The Elder Scrolls IV: Oblivion* (`1.2.0416`), built for `TES4Forever` issues `#80`
and `#82` (blocked for upstream spec reliance until `#81` merges and the filter is
reviewed).

## Clean-room boundaries (enforced in-process before disk I/O)

- **Fail-closed configuration & destination check:** Capture refuses to start (and
  does not consume `capture.trigger` or create any `run_*` directory) unless `out_dir`
  resolves canonically (`GetFinalPathNameByHandleA`) to an explicit absolute path
  outside the host executable directory, the proxy DLL directory, and any Git
  repository or workspace source tree (rejecting traversal segments and reparse-point
  aliases into excluded roots), `allowed_strides` is explicitly configured (non-empty),
  `allowed_prim_types` contains only permitted triangle topologies (defaults to
  `4,5,6`: `TRIANGLELIST`/`TRIANGLESTRIP`/`TRIANGLEFAN`), and `require_decl=1`
  (mandatory validated stream-0 declaration).
- **Declared geometry bytes only (compacted sparse draws & zeroed padding):** Only
  single-stream draws with a validated `POSITION0` vertex declaration (unique
  semantics, in-bounds offsets), permitted triangle topology, and valid in-bounds
  written buffer ranges are accepted. Sparse indexed draws are compacted in-memory to
  ONLY their unique referenced vertices with remapped local indices, every output
  vertex is zero-initialized with ONLY validated declaration element byte ranges copied
  so neither unreferenced vertices nor undeclared intra-stride padding bytes ever reach
  disk, and persisted dense slices are keyed by buffer ID, generation, declaration ID,
  vertex stride, byte offset, and byte length.
- **Bounded 32-bit shadow & scratch memory + failure-safe COM tracking:** Buffer
  shadows use a 1-bit-per-byte validity bitmap with checked 64-bit budget accounting,
  enforce a total persistent shadow cap (`max_shadow_mb`, default 256 MiB) and a
  separate transient per-lock / per-draw scratch cap (`max_scratch_mb`, default 32 MiB),
  use transactional proxy-map registration, invalidate capture on the device if
  StateBlock proxy allocation fails (while keeping D3D9 forwarding intact), bump
  generations on every unlock, and invalidate unwritten bytes on `D3DLOCK_DISCARD`
  and `ProcessVertices`.
- **No shaders, shader constants, or textures:** `CreateVertexShader`,
  `SetVertexShader`, `SetVertexShaderConstant*`, `CreatePixelShader`,
  `SetPixelShader`, `SetPixelShaderConstant*`, `CreateTexture`, `CreateVolumeTexture`,
  `CreateCubeTexture`, `SetTexture`, `UpdateTexture`, and `GetRenderTargetData` are
  strict 1-line pass-through calls to the system `d3d9.dll` and never copy, inspect,
  or write anything to disk.
- **Public D3D9 COM boundary only:** No disassembly, no unpacking, no memory reads
  outside the vertex/index buffers locked through Direct3D 9, and no hooks into
  `Oblivion.exe` or SpeedTree functions.
- **Strict run certification:** Each capture writes into a fresh
  `run_<pid>_<seq>_frame_<N>` folder, checks every write/close and `Present()` status,
  and writes `done.flag` (`d3d9_geom/2 ok`, `"complete": true`, `"io_error": false`)
  only if the frame boundary and every file write succeeded cleanly.

## Build & runtime exclusion test (32-bit Windows / MSVC Build Tools)

Pass an external private `-OutDir` outside the repository (`build.ps1` refuses to
build inside the source tree):

```powershell
pwsh -NoProfile -File tools\capture\d3d9_geom\build.ps1 -OutDir <PRIVATE_BUILD_DIR> -RunTests
```

This builds `d3d9.dll` (32-bit x86, statically linked CRT, `/W4 /WX`, zero external
dependencies beyond Microsoft's Windows SDK `d3d9.h`) and runs `d3d9_geom_test.exe`,
which submits distinct sentinel VS/PS bytecode, F/I/B shader constants, and texture
payloads both before and during active capture alongside dense, sparse (with interior
sentinel), and rejected draws, verifies zero forbidden bytes appear anywhere under
`out_dir`, verifies a negative self-test control catches injected sentinels, and
checks COM lifetime, state-block retention, repo/junction exclusion, shadow-budget
bounds, and failed-`Present()` abort certification.

## Repeatable empty-cell measurement steps (private staging only)

Keep all synthetic `.spt` files, test plugins, built DLLs, and captured runs in a
private folder outside the repository and outside the clean game install:

1. **Verify clean base game:** Record the exact *Oblivion* edition, executable version
   (e.g. GOG GOTY Deluxe `1.2.0416`), active load order (`Oblivion.esm` + the single
   private test plugin only, no script extenders), and measurement date.
2. **Generate synthetic `.spt` probes:**
   ```powershell
   python tools\capture\d3d9_geom\synth_spt.py --out <PRIVATE_STAGE_DIR>\trees
   ```
3. **Stage an empty test cell plugin (private):** Author a minimal plugin defining one
   empty test cell (with a neutral ground marker and camera start point) and one
   `TREE` record pointing `MODL` at a single synthetic `.spt` file (e.g.
   `trees\synth_scale.spt`, fixed `SNAM` seed, synthetic leaf texture) placed once in
   that cell so no unrelated vanilla trees share the frame.
4. **Configure and run:** Copy `<PRIVATE_BUILD_DIR>\d3d9.dll` and a configured
   `d3d9_geom.ini` (from `d3d9_geom.ini.example`, setting `out_dir=<PRIVATE_OUT_DIR>`
   and `allowed_strides=48,72`) into the staging game folder (or set
   `TES4_D3D9_GEOM_OUT` and `TES4_D3D9_GEOM_ALLOWED_STRIDES`). Load directly into the
   empty test cell and trigger one capture via **F11**, `capture_frame=<N>`, or
   creating `<PRIVATE_OUT_DIR>\capture.trigger`. Remove `d3d9.dll`, `d3d9_geom.ini`,
   and the test plugin when finished.
5. **Summarize without exporting vertex tables:**
   ```powershell
   python tools\capture\d3d9_geom\analyze_geom.py <PRIVATE_OUT_DIR>\run_... --sides 8 --segs 10
   python tools\capture\d3d9_geom\analyze_geom.py <PRIVATE_OUT_DIR>\run_... --sides 8 --segs 10 --child-sides 6 --child-segs 6
   python tools\capture\d3d9_geom\analyze_geom.py <PRIVATE_OUT_DIR>\run_a --compare-leaves <PRIVATE_OUT_DIR>\run_b
   ```
   `analyze_geom.py` decodes vertex attributes strictly by their declared offsets and
   types and rejects uncertified, incomplete, errored, or count-mismatched captures.
6. **Document plain-language findings first:** Record verified summary numbers,
   method, game version, load order, and date in `docs/spec-notes/speedtree.md` before
   engine changes; keep any behavior not observable from geometry tagged `[hypothesis]`.

## Tests

Cross-platform unit, analyzer, and 119-method static compliance tests (discovered by
CI; on Windows with MSVC Build Tools, also compiles `d3d9.dll`, verifies its exact
PE32 export table, and runs the full C++ runtime exclusion harness):

```powershell
python -m unittest discover -s tools\capture\tests -p "test_d3d9_geom.py" -v
```
