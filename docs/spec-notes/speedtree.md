# Spec note: SpeedTree trees (`.spt`, TREE) (Layer 3)

Tags as in `nif.md`. Observations cover all ten `.spt` files in the owner's archives
(`Fallout - Meshes.bsa`, `trees\*.spt`, FNV 1.4.0.525) and the three TREE records of
`FalloutNV.esm` (EuonymusBush01, WhiteOak01, WastelandShrub01) [observed]. No public
description of the file format was found; the SpeedTree tools that wrote these files are
not available to the project. Every field meaning below is therefore [hypothesis] unless
tagged otherwise, inferred by comparing values across the ten files and against the TREE
records, the billboard textures (side views of the finished trees) and screenshots.

## 1. What an `.spt` file is

An `.spt` file holds no mesh. It is a parameter set from which the tree is generated
when the game runs: branch levels described by numbers and curves, leaf cards, textures
and wind settings [observed: files are 5-8 KB, contain 25-41 curves written as text and
no vertex arrays; documented in general terms for SpeedTree: the runtime library builds
the tree from the parameters]. The generation algorithm is the tree library's own and is
not documented; NVForever generates its own geometry from the parameters (§5), so trees
match the original by eye, not exactly.

## 2. Layout [observed]

The file is a flat sequence of entries. Each entry is a u32 tag followed by a payload
whose type depends only on the tag; there are no lengths or counts outside the payloads.
All ten files parse to their exact end with the table in §3. Payload types:

- *none*: the tag alone (structure markers).
- *u8*, *u32*, *f32*: little endian. Some 4-byte payloads are integers (counts, seeds),
  others floats; §3 says which.
- *string*: u32 length, then that many bytes (no terminator). Length 0 occurs.
- *vec3* (12 bytes), *f32 × 4* (16), *f32 × 5* (20), *f32 × 8* (32), *f32 × 13* (52).
- *uv list*: u32 count n, then n × 8 f32.
- *curve*: a string of the form
  `BezierSpline <min>\t<max>\t<variance>\n{\n\n\t<n>\n\t<x> <y> <tx> <ty> <len>\n ... \n}\n`
  (n control points, each a position (x, y) in [0, 1]², a unit tangent (tx, ty) and a
  tangent length).

## 3. Tags

Structure markers (no payload unless noted): 1001-1005, 1007-1013, 1015-1017 open and
close blocks: 1016 … 1017 encloses one branch level, 1007 … 1008 one leaf map; 1014
(u32) is the number of branch levels and 1006 (u32) the number of leaf maps [observed:
the counts match the blocks that follow]. Order of the top-level sections is fixed:

| Section | Tags | Layout | Meaning |
|---|---|---|---|
| Magic | 1000 | string `__IdvSpt_02_` | format identifier [observed in all files] |
| Tree | 1002, then 2000 | string | bark texture path as authored (`C:\…\WastelandShrub01Bark.tga`) |
| | 2001, 2003, 2006, 2007 | f32 | unknown sizes (1100 or 600; 100; 50-200; 10) |
| | 2002 | u8 | unknown (0 in all files) |
| | 2005 | u32 | random seed [observed: equals the TREE record's first SNAM value for all three TREE records] |
| Branch levels | 1014, then per level 1016 … 1017 | | 3-5 levels; the last one describes leaves (§4) |
| Level | 6000-6007 | curve × 8 | §4 |
| | 6008, 6009 | u32 | segments along and around the branch [hypothesis] |
| | 6010, 6011 | f32 | first and last child position along the branch, 0-1 [hypothesis] |
| | 6012 | f32 | children per unit of branch length (0-800) [hypothesis, §4] |
| | 6013, 6014 | f32 | bark texture repeats around and along the branch (WhiteOak01 trunk 6 × 15) [hypothesis] |
| | 6015, 6016 | u8 | flags, unknown |
| | 6017 | curve | unknown |
| Globals | 1015, 1003, 1004, 3000-3010, 1009 | f32 / u8 | unknown (lighting / leaf settings) |
| Leaf maps | 1006 n, then n × (1007, 4000-4007, 1008) | | one per leaf texture |
| Leaf map | 4000 | u8 | unknown |
| | 4001 | vec3 | colour (1, 1, 1 in all files) |
| | 4002, 4007 | f32 | unknown |
| | 4003 | string | leaf texture path as authored |
| | 4004 | vec3 (x, y, 0) | pivot: where the card attaches, as a fraction of its width and height from the bottom left [hypothesis: values 0.5 ± 0.05, 0.2-0.35; the twig bases in the leaf textures sit there] |
| | 4005 | vec3 (w, h, 0) | card size as a fraction of the tree size [hypothesis] |
| | 4006 | vec3 (w, h, 0) | card size in absolute units [hypothesis: ≈ 4005 × 50 in WastelandShrub01, whose 2006 is 50] |
| | 1010, 1005, 1011, 5000-5004 (vec3), 5005 (f32), 5006 (u8), 1012, 1001 | | unknown |
| Materials | 8000, 8002 (f32), 8003 (f32 × 13), 8004, 8005, 8006, 8007, 8008, 8009, 8001 | | three materials: four RGB triples and a power each [hypothesis: ambient, diffuse, specular, emissive, shininess] |
| Lighting | 9000-9014, 9001 (9005, 9006 markers) | f32 | unknown |
| Leaf UVs | 11000, 11002, 11001, 10000, 10002, 10003, 10004, 10001 | 10002: uv list | 10002 has one entry per leaf map: the four corners (u, v) of that leaf's cell in the combined leaf texture (§6) [observed: the cells tile the texture in halves or quarters] |
| Collision | 12000, 12002 (f32 × 4), 12003 (f32 × 5), 12001 | | present in WhiteOak01 only: spheres (x, y, z, r) and capsules (x, y, z, r, h) [hypothesis] |
| Fronds | 13000-13013, 14007, 14008, 14000-14006, 14001 | 13005: curve; 14002: string | frond settings and texture (`ShrubBoxwoodLeaves01.tga`) [hypothesis]; not used |
| LOD | 15000, (15002 u8, 15003 f32) per level, 15001 | | unknown |
| Wind | 16000, 16002-16012 per level, 16001, 16013, 16014 | f32 | unknown per-level settings |
| Other | 18000-18005, 19000-19002, 20000-20005, 21000, 21001, 22000 | 20005: f32 × 8 | 20005 = the four billboard UV corners (1,1 0,1 0,0 1,0) [hypothesis]; 21001 equals the TREE CNAM rock speed in WastelandShrub01 [observed] |

## 4. Branch levels [hypothesis]

Level 0 is the trunk; level i + 1 grows from level i; the last level holds no wood and
places the leaf cards on the branches of the level before it [hypothesis: its length
range is ~0, its angle a constant 90° and its counts 1-1 in all files]. The curves of
one level:

| Tag | Range in files | Meaning used |
|---|---|---|
| 6000 | 0-1, variance 0-50 | unknown; variance used as random bend per segment, degrees |
| 6001 | 0-1 | unknown |
| 6002 | 0-1 | unknown |
| 6003 | 0-1 | unknown |
| 6004 | 0.01-0.8 | branch length, fraction of the tree size, over the position along the parent |
| 6005 | 0.0009-0.08 | branch base radius, fraction of the tree size, over the position along the parent |
| 6006 | 0-1 | radius along the branch (taper; 1 at the base, ~0 at the tip in all files) |
| 6007 | −90 to 90 degrees | branch angle over the position along the parent: out of the plane across the parent, positive towards the parent's tip; on a level springing from a stub (its shortest branch at least twice its parent's longest, §7), from the parent's axis instead (trunk: −90; leaves: 90) |

A curve's value at x: the curve y(x) (a cubic Bézier through the control points, with
the control handles at each point's tangent × length) scaled to [min, max], plus a
random offset in ±variance.

Why these readings [hypothesis, checked against the billboards]: the billboard of each
tree is a square side view fitted to the tree (§6), so the opaque part of the billboard
gives the tree's width : height. With children = 6012 × branch length and the 6007
angle read as in the table above (from the plane across the parent, from the parent's
axis on a level springing from a stub), the generated trees come out at

| Tree | Billboard width : height [observed] | Generated |
|---|---|---|
| WastelandShrub01 | 0.891 : 0.617 = 1.44 | 1.28 |
| WhiteOak01 | 0.611 : 0.990 = 0.62 | 0.63 |
| EuonymusBush01 | 0.846 : 0.650 = 1.30 | 1.18 (2.19 before the stub reading, §7) |

"Generated" is the generated tree's width (the larger of its x and y spans, leaf cards at
their full width) over its height (up to the cards' top edges): what the renderer scales
by (§5). `fnvtool spt shape "<Data>/Fallout - Meshes.bsa"` prints it for every tree (row
`as_is`, `full_cards.aspect`) beside the other measures and readings of §7; the smoke
scenario `spt-shape` checks the three rows.

Reading 6013/6014 as child counts instead gave WastelandShrub01 about 20 leaf cards and
EuonymusBush01 four, against the dense crowns of their billboards; measuring the angle
from the parent's axis made WastelandShrub01 a column three times taller than wide, and
leaves WhiteOak01's −10° pointing back into the trunk. With these readings
WastelandShrub01 has a 0.1 trunk carrying about 40 stems (400 per unit), each with
5-12 twigs, each with 2-6 leaf cards 0.09-0.11 of the tree size wide (about 2,000
cards, each a picture of a whole twig cluster).

## 5. NVForever's generator (implementation choice, not the original algorithm)

`crates/fnv-spt` builds a tree from §3-§4 with its own deterministic random numbers seeded
by tag 2005: tube branches (segments along and around from 6008/6009, at least 3 sides),
6012 × length children spread along [6010, 6011] at golden-angle steps around the
parent, each turned by the 6007 angle (from the parent's axis when the parent is a stub,
§7) and bent randomly by the 6000 variance; leaf
cards at the child positions of the last wood level, a leaf map picked at random per
card, drawn facing the camera. The tree size is 1; the renderer scales the tree so its
larger dimension (width or height) equals the TREE record's billboard size (larger of
BNAM width and height; OBND max z without BNAM). OBND does not give the tree's size:
WastelandShrub01's OBND z 0-175 equals its BNAM, but its billboard shows a tree 0.62 of
that tall [observed].

## 6. Textures and records [observed]

- Use: WastelandNV places 18,050 TREE references: WastelandShrub01 17,998,
  EuonymusBush01 51, WhiteOak01 1.

- Bark: `textures\trees\branches\<file name of tag 2000, extension .dds>`, lower case
  (`wastelandshrub01bark.dds`; present for every `.spt`).
- Leaves: one combined texture per tree, `textures\trees\leaves\<TREE ICON>`
  (`WastelandShrub01Foliage.dds`, 1024 × 512 DXT3: two twig clusters side by side; the
  names in 4003 are the separate source images). 10002 gives each leaf map's cell.
- Billboard: `textures\trees\billboards\<model stem>.dds` (world.md §2).
- TREE record [documented: xEdit wbDefinitionsFNV.pas, in schemas/fnv]: MODL = the
  `.spt` name, ICON = leaf texture, SNAM = seeds, CNAM = leaf curvature, leaf angles,
  dimming, shadow radius, rock and rustle speeds, BNAM = billboard size.

### Leaf and branch dimming (CNAM) [hypothesis]

The billboards darken from the top of the crown to the bottom, and the darkening is
stronger the lower the record's leaf dimming [observed: mean luminance of the opaque
billboard pixels in four bands, top to bottom, bottom ÷ top]:

| Tree | CNAM leaf dimming | Bands | Bottom ÷ top |
|---|---|---|---|
| WastelandShrub01 | 0.05 | 47 38 32 22 | 0.47 |
| EuonymusBush01 | 0.3 | 63 61 52 37 | 0.59 |
| WhiteOak01 | 0.7 | 71 67 65 70 | ~1 (bottom band is mostly trunk) |

Reading used: leaf dimming is the brightness of the lowest leaves of the crown;
brightness = d + (1 − d) · h^(1/3), with h the leaf's height in the crown (0 at the
lowest leaf, 1 at the highest), applied as a display-space factor (to the power 2.2 in
the linear renderer). Branch dimming does the same for bark, by vertex height. The
cube root is fitted: the square root gave a WastelandShrub01 render 0.36 bottom ÷ top
against the billboard's 0.47, the cube root 0.42 (the rest of the gradient there comes
from the sun). Leaf normals point horizontally out of the crown, tilted up 45°, so the
top-to-bottom darkening is not counted twice. Under NVForever's Physical lighting row only
(graphics-enhanced.md §3.25), a dome around the crown's lowered core replaces that rule:
out from the core, with an upward part of three quarters of the leaf's height above it plus a
quarter of the crown's reach (`canopy_normals`) [design, chosen by eye]; the default look keeps
the rule above.

### Wind [hypothesis; amplitudes and speeds chosen by eye]

The records give a wind strength and two speeds, not the motion: WTHR DATA wind speed
(0-255; 50 for most weathers, 127 HVDustStorm, 130 NVHooverFinalBattle [observed]) and
TREE CNAM rock speed and rustle speed (WastelandShrub01 0.07 and 0.35; EuonymusBush01
and WhiteOak01 1.0 and 1.0 [observed]). No record gives a wind direction [observed:
WTHR DATA has none]; NVForever uses a fixed one. NVForever's motion (tree.wesl): the
whole tree leans along the wind and swings about that lean, the offset growing with
the square of the height in the tree, up to a quarter of the tree's height at full
strength (wind speed 255); each leaf card also tilts (up to 0.35 rad) and flutters
along the wind with its own phase. Rock and rustle speeds map to angular speeds
2π(0.2 + 0.6 rock) and 2π(0.5 + 1.5 rustle): WastelandShrub01 rocks about every 4 s
and rustles about once a second. The same motion runs in the shadow and depth passes.
The `.spt` wind section (16000-16014, per level) is not used: its meaning is unknown.

### Distant trees

The archives hold no tree LOD (no meshes, lists or atlases for trees; world.md §7)
[observed]. The Launcher presets set `fTreeLoadDistance` (section `[TerrainManager]`) to
0 / 25,000 / 26,000 / 40,000 from Low to Very High; the owner's value is 40,000
[observed]. The renderer draws every TREE reference outside the loaded cells and within
that distance as its billboard (BNAM width × height × the reference's scale, foot at the
reference's position, upright, turned towards the camera) [hypothesis: what the game
draws for distant trees; to compare with the long-view reference frames]. The game's
`[SpeedTree] fLODTreeMipMapLODBias=-0.75` (owner's INI) suggests sharper mip levels for
distant tree pictures; not applied.

## 7. Open questions

- Meanings of 2001/2003/2006/2007; the remaining curves (6001-6003, 6017).
- Whether the frequency counts over the whole branch or only [6010, 6011].
- Whether the stub reading for EuonymusBush01 (below) is the original's rule or a fit;
  WhiteOak01's OBND (1567 high) is twice its billboard (768).
- How SNAM seeds beyond the first are used (WhiteOak01 has five: variants per reference?).
- Leaf curvature and leaf angles (CNAM), 3000-3010, 9000-9014; whether dimming also
  depends on depth into the crown, not only height; the `.spt` wind section
  (16000s); the wind direction and how the original maps the CNAM speeds.
- Fronds (13000/14000 sections).

### EuonymusBush01's width (#3126)

The generated bush came out 2.19 times as wide as tall, its billboard 1.30 (§4). A
player's report placed a "very spread out" shrub in the Citadel's B ring (TTW); the
records place the bush in `CementPlanterRd01` pots there (2 references) and about 150
times in Tenpenny Tower's cells [observed: `fnvtool world refs` on Fallout3.esm, the
#3126 triage].

Parameters of the three trees [observed: `fnvtool spt shape` on the test install,
2026-11-21; lengths in tree sizes, angles in degrees, ± the curve's variance]:

| Tree | Trunk (level 0) | Level 1 | Level 2 |
|---|---|---|---|
| EuonymusBush01 | 0.01 long, 800 per unit (8 stems over 0-0.8) | 0.1-0.2 long, 10-40° ± 15 (40 at the base falling to 10), bend 40, 35 per unit over 0.2-0.75 | 0.02-0.04 ± 0.03 long, 50-60° ± 15, 400 per unit; cards 0.04-0.05 |
| WastelandShrub01 | 0.1 long, bend 50, 400 per unit | 0.05-0.12 long, 0-75°, 100 per unit over 0.15-1 | 0.01-0.03 long, 0-45°, 200 per unit; cards 0.09-0.11 |
| WhiteOak01 | 0.5 ± 0.15 long, 50 per unit over 0.25-0.93 | 0.12-0.18 ± 0.03 long, −10-60° ± 25, 15 per unit over 0.1-0.8 | 0.068-0.101 ± 0.03 long, −10-75° ± 15, 600 per unit; cards 0.08-0.1 |

Width : height under the readings of `fnv_spt::probe` (full cards / card pivots only /
wood only) [observed: the same run, fnvtool built from 46a60e632, before the change
below]:

| Reading | EuonymusBush01 | WastelandShrub01 | WhiteOak01 |
|---|---|---|---|
| as is (plane reading everywhere) | 2.19 / 2.29 / 2.29 | 1.28 / 1.20 / 1.20 | 0.63 / 0.53 / 0.53 |
| level 1 angle from the parent's axis | 1.18 / 0.99 / 0.99 | 1.30 / 1.22 / 1.22 | 0.52 / 0.39 / 0.39 |
| level 2 angle from the parent's axis | 2.10 / 2.29 / 2.29 | 1.30 / 1.20 / 1.20 | 0.70 / 0.59 / 0.59 |
| no 6004 length spread | 2.34 / 2.52 / 2.52 | 1.28 / 1.20 / 1.20 | 0.63 / 0.54 / 0.54 |
| no 6000 bend | 2.83 / 2.75 / 2.75 | 1.24 / 1.22 / 1.22 | 0.67 / 0.58 / 0.58 |
| 6012 over [6010, 6011] only | 1.96 / 2.05 / 2.05 | 1.23 / 1.24 / 1.24 | 0.62 / 0.54 / 0.54 |

Which variants reach the billboard's range: the leaf cards are small on the bush
(0.04-0.05) and widen it less than they raise it (without them it is wider still, 2.29);
its x and y spans are within 4 % of each other; dropping the length spread, the bend or
counting 6012 over [6010, 6011] only leaves it at 1.96-2.83. Only the level-1 angle read
from the axis brings it into the range, and its stems are the case the plane reading fits
worst: 10-40° from the plane across an upright trunk is a plate of stems, 10-40° from the
trunk's axis a vase. Read from the axis on every tree, WhiteOak01 drops to 0.52
[observed, above], outside 10 % of its 0.62, while its branches on a 0.5 trunk fit the
plane reading (0.63).

Reading used [hypothesis: fitted to these three trees]: a level springs from a stub when
its shortest branch (smallest 6004 length minus spread) is at least twice its parent's
longest (largest length plus spread), and its 6007 angle is then measured from the
parent's axis; every other level keeps the plane reading. The factor 2 is a margin of
ours [design]: EuonymusBush01's stems are 10 times its trunk (0.1 over 0.01),
WastelandShrub01's half (0.05 over 0.1), WhiteOak01's level-1 branches about a seventh
of its trunk (0.09 over 0.65), so any factor above 0.5 and up to 10 splits them the same
way; 2
keeps a parent only a little shorter than its branches on the plane reading. Of the three
TREE records' trees only EuonymusBush01's level 1 qualifies, so WastelandShrub01 and
WhiteOak01 are built as before. The generator takes the spread as 1 − r on such a level,
which builds the branches of the measured "level 1 from the axis" row up to rounding:
EuonymusBush01 1.18 (within 10 % of 1.30), WastelandShrub01 1.28, WhiteOak01 0.63
[observed: `fnvtool spt shape` built at 258a20341, the first version of this reading,
which had no margin, 2026-11-21; the margin changes none of the three].

Other files: under the first version (any parent shorter than its shortest branch) the
reading also changed three `.spt` files that no TREE record of FalloutNV.esm uses,
oasistreetop01 (3.52 → 1.19) and oasiselm01/02 (2.52 → 1.57) [observed: the 258a20341
run];
which of the ten files qualify under the factor 2 is in `stub_levels` of `fnvtool spt
shape`. A mod (or TTW) whose TREE records use such a file gets the changed tree. The
probe's `angle_from_plane_everywhere` gives the generator before the change.

What changed in the game: both ratios are above 1, so the renderer sets the bush's width
to BNAM × the reference's scale (§5) before and after, and only its height changes. In
the Citadel planters (scale 0.87, BNAM 256) the bush is 223 units wide; it was about 102
tall (223 ÷ 2.19) and is now about 189 (223 ÷ 1.18). If the original's bush is that wide,
its billboard's 1.30 makes it about 171 tall: the bush was too flat rather than too wide
[hypothesis until the same view of a planter in both games]. To confirm: the bush in a
Tenpenny Tower or Citadel planter, the same view in both games.

Separate from the aspect: the renderer sets the tree's larger side to the whole BNAM size
(§5), while the billboards' opaque part covers 0.85-0.99 of the square (§4). If the
billboard shows the tree at the BNAM size, the original bush is about 0.85 × BNAM wide,
so NVForever's would be about 18 % larger [hypothesis].

### TES4 recipe geometry calibration

- [observed] In offline comparison against Oblivion 1.2.0416 side views, changing
  only a material name in the previous generator could change the mesh. This
  is a generator regression, not evidence of original runtime behavior.
- [hypothesis] Treat 6001 as a restoring influence, 6002 as load and 6003 as
  its variation along a branch. Strong lift with a rising tip curve or high
  angular dispersion can support a larger bend response.
- [design] Use 6004 relative reach, 6007 angle and 6010–6011 attachment bounds
  to constrain the clear stem and radial extent. Scale attached blades with
  the branch frame. Approximate projected overlap from card count and branch
  depth. The calibration coefficients are empirical, not decoded fields.
  Missing levels yield empty geometry. Asset names select no geometry rules.

- [design] Bound raw TES4 card area before computing world extents. Use
  one scale for terminal tiers, with smaller cards on dense wide-angle
  tiers and deep forks. Bound the largest card and total area relative
  to the fitted frame. These are empirical limits, independent of texture
  alpha, renderer clipping and asset names.

### Uncapped crown fitting

- [observed] In a generic archive scan of 139 recipes from Oblivion
  1.2.0416 and Shivering Isles, 39 supplied a nonempty 10003 atlas.
  Both 13002 styles occurred with and without an atlas. Style alone
  cannot establish the existence or orientation of visible strips.
- [hypothesis] Measuring only the widest horizontal axis understates
  slenderness when a small number of forks occupy an uneven arc.
  Attachment height, primary reach and the displacement of the leaf
  centroid also affect apparent coverage. No new field semantics are
  established for 6017, flare or frond orientation.
- [design] Apply the radial correction to the whole attached frame,
  independent of projection, material, camera and model name. Keep
  raw card limits in force. Compare at equal height without clipping
  the generated cards. Coefficients are calibrated on the same offline
  side views used to report results, without a held-out sample.

### Terminal crown and support bounds

- [observed] On parent `c95d751`, the synthetic regression
  `negative_secondary_reach_is_treated_as_zero` demonstrated that a
  negative secondary 6004 maximum could make the short-support fit
  take a logarithm of a negative ratio.
- [design] Treat negative secondary reach as zero for the fit. Keep
  the original curve intact and leave the Fallout path unchanged.
- [hypothesis] Sparse terminal sprays and overlapping deep forks need
  different spacing. Compare unmodified card projections, including
  canopy voids and exposed supports, before inferring any field meaning.
- [design] Estimate overlap from uncapped area divided by the fitted
  frame rectangle. Convert area response to a bounded linear factor.
  Taper and a quadratic width profile share the same transform for wood,
  strip seams and leaf pivots. Use the derivative for normals and check
  both raw card bounds against the final frame. This calibration uses the
  same side projections for tuning and evaluation. It establishes no
  additional binary field meanings.

- [design] Apply frame-relative card limits only to a measurable wood
  scaffold. Zero-radius supports can still carry visible cards.
  Keep a single linear taper for dense, wide-angle tiers. Fade the
  three-level shoulder over the last ten degrees before 85 degrees.
  A wider transition reduced overlap on a shallower fork in the
  installed scan. Other numeric breakpoints remain empirical pending
  observations near those boundaries. Depth and atlas availability
  select discrete geometry paths.

### Wood support and dormant terminal rows

- [observed: 2006 GOG GOTY 1.2.0416, generic archive scan] All 26
  Shivering Isles recipes parsed with frond style metadata but no
  nonempty 10003 UV list. The existing generator emitted no strips.
  This does not establish original runtime behavior for missing UVs.
- [observed: synthetic tests on 6d7eb5d] With terminal frequency zero,
  clearing an unused leaf map changed the wood. Twelve branches attached
  at one ring could collectively exceed the stem cross section.
- [design] Ignore unused map presence when selecting bare growth.
  Share lateral support by the number of sibling attachments and the
  length of the available attachment interval. This is a normalized
  geometry model, not a newly verified binary field.
- [observed: 2006 GOG GOTY 1.2.0416, generic archive scan] Five
  recipes had no terminal attachments requested by 6012. Four of
  these were among the 26 expansion recipes. A reference with no
  foliage texture need not have a zero generated card count.
- [design] For coincident forks, scale the 6006 parent radius bound
  by the inverse square root of sibling count. Relax the bound with
  normalized reach, spacing and a cubic blend for basal fans. Retain
  more of 6005 on clear stems and fade additional bare support to zero
  at the tip. These are empirical geometry choices. No flare field or
  missing-atlas fallback has been identified.

## TES4 TREE controls (near foliage)

[documented: [Construction Set Tree](https://cs.uesp.net/wiki/Tree), Base Object Fields]
The editor exposes variant seeds, a pair of leaf angle bounds in degrees,
corner curvature and a canopy shadow range in world units. The schema in
`schemas/oblivion/objects.json` supplies the field names and layout. The
editor description does not specify the sampling distribution, shader
equations, or seed-selection algorithm.

[hypothesis] A single SNAM entry selects the recipe seed for all instances
of that base in a session. A list can select a different variant across
launches. The embedded 2005 word need not be a member of that list.

[design] For TES4, select one entry using a process-local random key and
the recipe seed and list, independent of filename, display text, load
order and numeric record IDs. Keep the recipe seed when absent. Sample
one rotation per untrimmed card index from a separate deterministic stream.
Apply the rotation about the attachment after trimming, without resampling
on a camera change. Equal endpoints give a fixed rotation. Invalid or
missing intervals leave the offsets alone.

[design] Use the nonnegative CNAM curvature as the gain on the camera-plane
corner direction before normalizing the shaded normal. Preserve the legacy
canopy treatment when absent. Limit leaf-card directional shadow casting
by the distance of the card center projected along the light to a horizontal
plane through the tree base. This approximates a canopy footprint on level
ground, with card-granularity edges. Zero suppresses that canopy shadow,
while a missing or negative radius leaves existing shadow casting intact.
No extra ground mesh, change to the visible silhouette, or clipping of wood
is intended. These rendering choices require original-game comparisons.
Fallout retains its existing generation, wind and material paths.

## TES4 near size, distant extent and branch light

[observed: original Oblivion GOG GOTY Deluxe 1.2.0416, isolated synthetic
plugin overrides, repeated native screenshots] Changing billboard dimensions
alone left near geometry stable. On distant nonsquare markers both projected
axes followed BNAM height. Raising CNAM branch dimming darkened lower wood.
The branch result does not establish a leaf response or a transfer curve.

[hypothesis] For straight stems, normalized length times ten times SPT
2006 predicts world length at zero variation. A fixed seed produces a
repeatable additive term proportional to 2007. The coefficient as a function
of the seed remains unknown.

[design] Apply that scale once to the whole TES4 mesh, separate from reference
scale. Use nominal size until the seed coefficient can be predicted.
An independent draw increased mean absolute height error on matched seeds.
Keep the legacy size fallback for unusable inputs.
Use the physical mesh span for the near leaf limit and a height-sized square
for the TES4 billboard, including the fallback using the same image. Retain
the existing crown gradient and bark softening, interpreting branch dimming
as attenuation. Leave Fallout, leaf shading and strip shading unchanged.

## TES4 fixed primary pitch

[observed: original Oblivion GOG GOTY Deluxe 1.2.0416, synthetic plugin,
paired external screenshots] Moving the beginning of the attachment
interval moved an exposed primary up the stem but left its reconstructed
lateral reach unchanged on both flat and rising length curves. A shorter
constant length reduced that reach proportionally. Lowering a fixed
positive pitch shortened the horizontal projection and raised the tip.
The tracked silhouette extremum is not a measured internal joint.

[hypothesis] A woody primary with fixed 6007 between zero and ninety
degrees and no angular spread opens from the stem axis. Treat this
independently from the conifer reading for deeper twigs. Do not generalize
to varying curves, signed slopes, leaf-only levels or Fallout.

[design] Retain the existing 6004 sampling for now. Sampling at the
relative position within the attachment interval changed the response
of installed trees to length edits and did not restore invariant reach
after crown fitting. The observed extremum does not establish a general
branch rank, visibility threshold or pruning rule.

## TES4 SpeedTree 4.x geometry observations (filtered D3D9 geometry capture)

**Method, version, and provenance boundary:** On `2026-12-24`, all twenty-four
distinct from-scratch synthetic `.spt` recipes generated by
`tools/capture/d3d9_geom/synth_spt.py` (seed `12345`, `synth_scale.spt` at
`flex = 0.0`, passing `--bark-texture TreeEastHemlockBark.tga` and assigning a
stock leaf texture path on the test `TREE` record's `ICON` field so Oblivion
renders both branch and leaf draws without missing-texture stalls) were run one
tree at a time in isolated private empty-cell test plugins inside an isolated
staging copy of unmodified *The Elder Scrolls IV: Oblivion* (GOG GOTY Deluxe
`1.2.0416`, `Oblivion.esm` + single empty-cell test plugin only, no script
extenders; base installation left untouched and staging copy deleted after
capture). Each run was recorded through the hardened standalone 32-bit Direct3D
9 COM proxy committed under `tools/capture/d3d9_geom/` (`d3d9_geom/2`, local
commit `d260fee1f33`, built out-of-tree for x86 with `/W4 /WX` and passing all
9/9 unit + MSVC runtime exclusion tests; configured with `allowed_strides=48,72`,
`allowed_prim_types=4,5,6`, `require_decl=1`, `min_vertices=4`) and summarized
strictly via `tools/capture/d3d9_geom/analyze_geom.py`. Every one of the 24
captures passed strict whole-run certification (`tool: "d3d9_geom/2"`,
`schema_version: 2`, `d3d9_geom/2 ok`, `complete: true`, `io_error: false`,
`shaders_captured: false`, `textures_captured: false`,
`shader_constants_captured: false`, strict `D3DVERTEXELEMENT9` attribute
decoding). All 32 recorded draws across these 24 captures were dense, fully
referenced, full-stride declared geometry (`vb_compacted: false`,
`ib_remapped: false`); sparse-draw vertex compaction and undeclared
intra-stride byte exclusion are verified separately by the MSVC runtime
exclusion harness (`tools/capture/d3d9_geom/tests/d3d9_geom_test.cpp`).
No captured vertex tables, binary captures, or private paths are stored in the
repository.

**Policy hold:** These `2026-12-24` `d3d9_geom/2` measurements reconcile and
supersede the earlier `2026-12-23` pre-hardening prototype notes locally
(reconciling analyzer distinct-index decoded strip triangle counts vs raw strip
primitive counts on `synth_lod_full`/`synth_lod_half`, adding the distinct
`synth_scale.spt` `flex = 0.0` zero-wind measurement and `synth_pack.spt`
packed-arc `s = 0.1768` curve/wind measurements, confirming the exact 4-element
leaf `BLENDINDICES0` declaration, correcting `synth_rad_cap.spt` local parent
ratio to `0.850000`, and narrowing isolated leaf UV mirroring to
`47.4%`–`51.7%`). Upstream `TES4Forever#81` (`LEGAL.md` / `CONTRIBUTING.md`)
remains Draft and `#82` maintainer filter review remains open, so upstream
reliance and publication remain held pending `#81` merge, `#82` filter review,
and owner disposition on measurement chronology (including repeating captures
after clearance if required).

### Reconciled geometry behaviors from the 2026-12-24 hardened `d3d9_geom/2` run (held for `#81`/`#82` upstream clearance)

All items below are `[observed: Oblivion GOG GOTY Deluxe 1.2.0416, 2026-12-24, isolated empty-cell staging copy (Oblivion.esm + single test plugin, no script extenders), hardened tools/capture/d3d9_geom (d3d9_geom/2, commit d260fee1f33) + analyze_geom.py across all 24 distinct synth_spt.py probes at seed 12345; held pending #81 merge and #82 filter review]`:

- **Vertex layouts and draw separation:** Branch meshes are submitted as indexed
  `TRIANGLESTRIP` draws with a 72-byte vertex stride and a 6-element
  `D3DVERTEXELEMENT9` layout (`POSITION0:FLOAT3@0`, `NORMAL0:FLOAT3@12`,
  `TEXCOORD0:FLOAT2@24`, `TANGENT0:FLOAT3@32`, `BINORMAL0:FLOAT3@44`,
  `BLENDINDICES0:FLOAT4@56`). Leaf cards are submitted as indexed `TRIANGLELIST`
  draws with a 48-byte vertex stride and a 4-element layout
  (`POSITION0:FLOAT3@0`, `NORMAL0:FLOAT3@12`, `TEXCOORD0:FLOAT2@24`,
  `BLENDINDICES0:FLOAT4@32`), with 4 coincident corner positions per card.
- **World scale (`2006`) and ring topology (`6008`, `6009`):** A straight
  unit-length synthetic stem (`synth_scale.spt`: `2006 = 100`, `6004 = 1.0`,
  `6005 = 0.04`, `6008 = 8`, `6009 = 10`, `16002 = 1.0`, `6002 = 0.0`) emits
  `99 = (8 + 1) × (10 + 1)` branch vertices (`170` decoded triangles with
  distinct indices after removing repeated-index strip degenerates from `198`
  `TRIANGLESTRIP` primitives; `161` positive-area triangles excluding 9
  zero-area coincident-tip triangles) with an exact height of `1000.0` world
  units (`10.0 × 2006`), width `79.306`, midpoint radius ratio `1.996` across
  the symmetric `1 → 0` `6006` cubic Bézier spline, `uv_u_ring_span = 251.327`
  (`2π × 40`), `uv_v_axial_delta = -1.0`, and `BLENDINDICES0.x = 0.0` at base,
  midpoint, and tip. Thus `6008` is the cross-section side count and `6009` is
  the axial length segment count.
- **Branch launch angles (`6007`) and child radius clamping (`6005`):**
  - On level 0 (trunk), setting `6007 = -30°` with zero gravity
    (`synth_grav_stem_0.spt`: `117` vertices, `204` decoded triangles) tilts the
    straight stem to an exact polar angle of `60.0°` from `+Z` (`90° + 6007`,
    `0.0°` mean turn across all segments).
  - On level 1 children attached to a vertical trunk, `synth_angle_45.spt`
    (`6007 = 45°`, `295` vertices, `482` decoded triangles) launches all 4
    children at a mean polar angle of `45.0°` from the parent axis (mean child
    base radius `15.0`), and `synth_angle_110.spt` (`6007 = 110°`, `323`
    vertices, `534` decoded triangles) launches all 4 at `110.0°` from the
    parent axis (mean child base radius `15.0`). Deeper levels and
    signed/variable pitch generalizations remain `[hypothesis]`.
  - Requesting an oversized child radius (`synth_rad_cap.spt`: `6005 = 0.20`
    on a `0.04` trunk whose mid-span radius tapers to `20.044`; `351` vertices,
    `586` decoded triangles, 4 children at `60.0°`) clamps mean child base
    radius down to `15.375` world units (`0.767` of mid-trunk radius). Linearly
    interpolating the surrounding measured parent trunk rings at each child's
    attachment height yields a mean local supporting radius of `18.087703` and
    reproduces `0.850000` (`0.85`) individually across all four children,
    matching the `0.85 × parent_r` cap in `tes4.rs`; applying that `0.85` cap
    universally across unprobed levels and species remains `[design]` pending
    additional probes.
- **Axial segment packing (`16002`) and off-midpoint Bézier curve evaluation:**
  Setting `16002 = 2.5` on an otherwise identical `10 × 10` stem
  (`synth_pack.spt`: `121` vertices, `210` decoded triangles, height `1000.0`,
  width `79.306`) concentrates rings toward the base along the power law
  `s_i = (i / N)^p`, measuring `estimated_pack_exp = 2.500` at ring `i = 5`
  (`s_5 = 0.5^2.5 = 0.176777`). At that off-midpoint coordinate, the measured
  `6006` taper (`base_to_mid_radius_ratio = 1.174`, `1.173774` unrounded vs
  `1.174274` from `1 / taper.y(0.176777) = 1 / 0.851590` for `_bezier()`'s
  `1 → 0` horizontal length-`0.1` handles, and vs `1.214737` linear) and `6003`
  flexibility weight (`BLENDINDICES0.x = 0.0026`, `0.002617` unrounded vs
  `0.002624` from `0.10 × 0.176777 × flex_profile.y(0.176777)` vs `0.0249`
  unpacked) strongly support nonlinear evaluation along the packed axial arc
  fraction `s_i`. Treating continuous cubic Bézier handle evaluation
  (`Curve::y()`) as the exact runtime curve law remains a supported
  `[hypothesis]` / implementation `[design]` matching the measured samples
  within ~`0.25%` (small unrounded residuals—potentially from internal curve
  sampling or quantization—and multi-span or asymmetric handles remain
  unresolved).
- **Root buttress flares (`16003`–`16012`):** Enabling four radial flare lobes
  (`synth_flare.spt`: `16 × 12` -> `221` vertices, `396` decoded triangles,
  `6005 = 0.05`, `16003 = 4`, `16008 = 0.80`, `16010 = 0.40`) leaves height
  unchanged (`1000.0`) while inflating basal cross-section width from `99.132`
  (an unflared `6005 = 0.05` stem such as `synth_uv_abs.spt`) to `163.308` world
  units (`base_to_mid_radius_ratio = 1.738`) and fading back to the core taper
  above `16010`. Individual balance, jitter, width, and exponent fields
  (`16004`–`16012`) were not isolated separately and remain `[hypothesis]`.
- **Gravity (`6001`), gravity profile (`6017`), and curvature (`6000`):**
  - On isolated tilted stems (`6007 = -30°`, starting at `60°` off `+Z`),
    `synth_grav_stem_0.spt` (`6001 = 0`, `117` vertices, `204` decoded
    triangles) stays straight at `60.0°`; `synth_grav_stem_const.spt`
    (`6001 = 0.8`, `6017 = 1.0`, `135` vertices, `238` decoded triangles) pulls
    steeply upward (`start 4.0° → mid 0.1° → tip 0.04°`, height `1002.532`,
    width `82.287`); and `synth_grav_stem_rise.spt` (`6001 = 0.8`, `6017`
    `0.0 → 1.0`, `153` vertices, `272` decoded triangles) pulls downward below
    `0.5` (`start 124.0° → mid 164.02°`) before turning back upward as `6017`
    exceeds `0.5` (`tip 149.49°`, height `943.67`, width `396.591`), confirming
    that `[0, 1]` gravity profiles center neutrally at `0.5` (`2 · prof - 1`).
  - Multi-level curved probes (`synth_grav_up.spt`: `6001 = 1.0`,
    `6017 = [0.43..1.0]`, disturbance `25°`, `741` vertices, `1312` decoded
    triangles, 4 children at `84.56°`; `synth_grav_arch.spt`: `6001 = 0.35`,
    falling `6017 = [1.0..0.0]`, `374` vertices, `607` decoded triangles, 6
    children at `22.71°`) reproduce tall upturned candelabra silhouettes
    (`height 893.75`, `width 486.986`) and wide arching shrubs (`height 212.871`,
    `width 198.571`).
- **Branch vertex wind flexibility weights (`6002`, `6003`):** Decoded strictly
  from declared `BLENDINDICES0:FLOAT4@56` X-channel on straight stems with
  symmetric `6003 = [0..1]`:
  - `synth_scale.spt` (`6002 = 0.0`) writes `0.0000` at base, midpoint, and tip,
    confirming zero trunk wind weight when flexibility is zero.
  - `synth_wind_low.spt` (`6002 = 0.10`, `99` vertices, `170` decoded triangles)
    writes `0.0000`, `0.0249` (`0.024944` unrounded vs `0.025000` for
    `0.10 × 0.5 × 0.5`), and `0.1000`.
  - `synth_wind_high.spt` (`6002 = 0.80`, `117` vertices, `204` decoded
    triangles) writes `0.0000`, `0.1996` (`0.199556` unrounded vs `0.200000`
    for `0.80 × 0.5 × 0.5`), and `0.8000`.
  - `synth_pack.spt` (`6002 = 0.10`, `16002 = 2.5`) writes `0.0000`, `0.0026`
    (`0.002617` unrounded at `s_5 = 0.176777` vs `0.002624`), and `0.1000`.
  The continuous formula `weight(s) = flex · s · flex_profile(s)` evaluated
  along the packed axial coordinate `s` is a supported `[hypothesis]` /
  implementation `[design]` matching all four probes within ~`0.25%`; the small
  unrounded midpoint residuals (`~0.22%`, e.g., internal lookup sampling or
  quantization) remain unresolved.
- **Bark UV tiling (`6013`–`6016`) and axial twist (`15003`):**
  - With absolute UV flags enabled (`6015 = 1`, `6016 = 1`, `6013 = 3.0`,
    `6014 = 5.0`), `synth_uv_abs.spt` (`121` vertices, `210` decoded triangles)
    emits an exact ring U span of `3.000`, axial V delta of `-5.000`, and axial
    U twist of `0.000`.
  - Adding `15003 = 2.0` (`synth_uv_twist.spt`: `143` vertices, `252` decoded
    triangles) keeps ring U span `3.000` and axial V delta `-5.000` while adding
    an axial U twist of `-2.000` along the stem.
  - With relative UV flags (`6015 = 0`, `6016 = 0`, `6013 = 1.0`, `6014 = 2.0`
    on a `rad = 0.05`, `size = 100` stem), `synth_uv_rel.spt` (`165` vertices,
    `294` decoded triangles) scales ring U span by trunk circumference
    (`314.159 = 2π × 50`) and axial V delta by normalized length (`-2.000`).
- **Branch-volume LOD pruning (`9012`) preserves leaves:** Comparing
  `synth_lod_full.spt` (`9012 = 1.0`) against `synth_lod_half.spt` (`9012 = 0.5`,
  holding `9008 = 0.25` constant) cuts branch vertices from `477` (`706` decoded
  triangles with distinct indices after removing repeated-index strip
  degenerates from `958` `TRIANGLESTRIP` primitives, `576` positive-area; `16`
  child branches at `60.0°`) to `77` (`130` decoded triangles with distinct
  indices from `158` `TRIANGLESTRIP` primitives, `123` positive-area; `0` child
  branches, retaining only the largest-surface-area `800.0`-unit trunk) while
  `analyze_geom.py --compare-leaves` confirms the leaf draw is completely
  identical (`128` cards, `512` vertices, `256` triangles,
  `max_card_position_delta = 0.0`, `max_normal_nz_delta = 0.0`,
  `mirrored_u_frac = 0.500`, `min_linf_dist = 3.153`, `normal_nz = 0.309..0.739`).
  Branch LOD pruning therefore runs on wood surfaces without discarding leaves
  already spawned on pruned twigs. Because `9008` was not varied independently
  in this probe pair, `9008`'s exact runtime LOD switch interpretation remains
  `[hypothesis]`.
- **Leaf collision modes (`3008` = 0/1/2), tolerance (`3007`), and horizontal UV
  mirroring:**
  - Across identical mixed-card recipes (`0.24 × 0.14` and `0.08 × 0.08` at
    `2006 = 100`, `3007 = 0.35`): `3008 = 0` (`synth_leaves_col0.spt`) keeps
    all `476` candidates in the original engine's RNG (`250` half-0, `226`
    half-1, `min_linf_dist = 0.349`, `mirrored_u_frac = 0.517`); `3008 = 1`
    (`synth_leaves_col1.spt`, per-branch) prunes down to `137` cards (`16`
    half-0, `121` half-1, cross-bough `min_linf_dist = 5.154`,
    `mirrored_u_frac = 0.474`); and `3008 = 2` (`synth_leaves_style0.spt`,
    whole-tree) prunes to `121` cards (`10` half-0, `111` half-1,
    `mirrored_u_frac = 0.512`) with a global minimum Chebyshev (`L_inf`)
    separation of `28.102` world units — matching `max(w, h) × 10 × 2006 × 3007
    = 80 × 0.35 = 28.0` for the smaller card. (TES4Forever's independent
    clean-room RNG produces different exact candidate counts, e.g. ~`120` /
    ~`468` at seed `12345`, while obeying the same structural collision laws.)
  - Across all 8 isolated leafy probes, `47.4%`–`51.7%` (`0.474`–`0.517`) of
    cards reverse horizontal U coordinates (`u1 < u0`), confirming ~50%
    horizontal mirroring.
- **Blossom threshold (`3000`, `3002`, `4000`):** Comparing `synth_blossom.spt`
  (`3000 = 0.85`, `3002 = 0.70`, `4000 = 1` card `0.06 × 0.06` in the upper UV
  half at `2006 = 40`) against `synth_blossom_wide.spt` (`3000 = 0.15`,
  `3002 = 0.70`) increases surviving upper-UV blossom cards from `85` (`24`
  regular green, `109` total, `mirrored_u_frac = 0.514`) to `144` (`17` regular
  green, `161` total, `mirrored_u_frac = 0.503`) while holding
  `min_linf_dist = 8.527` (`24 × 0.35 = 8.40`), confirming that `3000` controls
  outer-tip blossom density. Whether selection compares against loop fraction `u`
  or normalized attachment `t = first + (last - first) * u` is indistinguishable
  on a `[0, 1]` interval and remains `[design]` pending a restricted-interval
  probe.
- **Leaf normal lighting styles (`3001`):** Switching only `3001` from `0`
  (`synth_leaves_style0.spt`) to `1` (`synth_leaves_style1.spt`), verified with
  `analyze_geom.py --compare-leaves`, preserves all `121` card positions
  identically (`max_card_position_delta = 0.0`, `mirrored_u_frac = 0.512`,
  `min_linf_dist = 28.102`) while shifting leaf normal `nz` from
  `[-0.747, +0.825]` (`75.2%` downward/side normals for `3001 = 0`) to
  `[+0.544, +0.995]` (`0.0%` negative `nz`, whole-crown upward dome for
  `3001 = 1`, `max_normal_nz_delta = 1.6786`).

### Unresolved items kept as `[hypothesis]` or `[design]`

Because shader bytecode, shader constants, physics shapes, and texture sampling
are intentionally excluded by `tools/capture/d3d9_geom`, the following behaviors
are **not** claimed as observed and remain `[hypothesis]` or TES4Forever
`[design]` choices (superseding earlier pre-probe TES4 calibration heuristics
in `crates/fnv-spt/src/generate.rs` such as the `2.4` leaf-card aspect clamp and
sibling `1/sqrt(n)` radius splitting):

- `[hypothesis]` Exact `2007` per-seed size-variance function (TES4Forever uses
  nominal `10.0 × 2006` scale until a seed-to-variance rule is established).
- `[hypothesis]` Explicit `.spt` collision primitives (`12002` spheres, `12003`
  capsules) remain parsed into `Tree` fields only and are not wired into
  gameplay physics until independently verified through permitted original-game
  movement probes.
- `[hypothesis]` Individual flare parameters (`16004`–`16012`), multi-span or
  asymmetric cubic Bézier curve handles and exact continuous curve/wind
  sampling/quantization details (while two-point symmetric length-`0.1` handles
  and `flex · s · flex_profile(s)` approximate the measured `synth_pack.spt`
  `s = 0.176777` and `synth_wind_*` midpoint values within ~`0.25%`),
  deeper-level/signed `6007` angles, exact `9008` minimum-volume switch
  distance/behavior (omitted `9008` disables LOD 1 rather than defaulting to
  `0.0`), and enabled frond cross-sections (`13007 = 0` on all 139 vanilla/SI
  `.spt` files; unknown `13003` styles are rejected, and Oblivion renders fronds
  from the winning `TREE.ICON` composite atlas rather than per-descriptor
  `14002` filenames).
- `[hypothesis]` Exact wind sway/rustle shader equations, per-frame leaf rocking
  table values, smooth leaf LOD transition curve across `2003`–`2001`, leaf
  alpha threshold, interior vertex-color dimming transfer function (`3009`/`3010`
  + CNAM leaf dimming), and `4002` color-variance shift formula.
- `[design]` TES4Forever's TES4 generator (`crates/fnv-spt/src/tes4.rs`) uses a
  smooth `sin(theta)` gravity step capped at 72% of remaining polar angle before
  disturbance (an intentional curvature approximation yielding ~`16.8°` on the
  `60°` first segment rather than matching the `4°` / `124°` probe extremes),
  trunk-vs-limb gravity stiffness weights, `0.85 × parent_r` child radius cap,
  forced zero terminal branch tip radius, per-bough (`3001 = 0`) vs dome
  (`3001 = 1`) normal blend weights, `u >= 3000` blossom selection with
  independent regular/blossom collision groups, independent wood/UV/foliage RNG
  streams, trunk + parent-child ancestry closure during both `9012`/`9008` LOD
  pruning and `MAX_VERTICES` emission, and pre-normalized `[0, 2.5]` trunk wind
  weights (`6002`/`6003`) interpolated to child branches, fronds, and leaves so
  attached surfaces move identically even across the saturation clamp.
- `[design]` TES4Forever's TES4 foliage renderer (`engine/nvf-oblivion/src/landscape.rs`,
  `engine/nvf-assets/src/coverage.wesl`, `engine/nvforever/src/tree.rs`,
  `tree.wesl`, `treelod.rs`) uses a `0.42` alpha mask, symmetric `+0.5` AA
  centering shared across main-pass `SOFT_EDGES` and depth-only MSAA prepass
  `COVERAGE_MASK`, winning CNAM `min_leaf_angle`/`max_leaf_angle` card rotation
  paired with ~50% horizontal UV mirroring, vertical + radial interior crown
  brightness (`floor 0.24`, gamma `1.95`), `0.22` corner-tangent curvature
  weight, `0.06` sky fill + `0.04` backlit gleam under Bevy AgX, discrete bark
  LOD 1 switching (`9008` when present), explicit zero-flexibility trunk-sway
  preservation (keeping independent per-card rustle separate), conservative AABB
  and `NVF_CROWN_SHADOW` sphere bounds covering differential wind displacement,
  and gentle `1.0 → 1.16` distance leaf-card scaling across `2003`–`2001` with
  `1.25×` card-reach bounds. Fallout New Vegas retains its existing generator,
  exact `h * h` sway arithmetic, `+1.0` coverage edge, and material paths.
