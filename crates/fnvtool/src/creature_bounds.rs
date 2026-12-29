//! Immutable per-load-order TES4 creature `BSBound` `"BBX"` extraction (#130 Stage A).
//! Never falls back to `NPC_` dimensions, `bhkCapsuleShape` limb capsules, or default sizes.
use fnv_esm::{LoadOrder, Schema};
use fnv_game::game::Game;
use fnv_nif::{file::NifFile, scene::Decoded};
use fnv_phys::HitBox;
use fnv_sim::FormId;
use fnv_vfs::Vfs;
use fnv_world::{fields::winner, WorldIndex};
use std::collections::{BTreeMap, BTreeSet, HashSet};

#[derive(Clone, Copy, Debug)]
pub(super) enum CreatureEntry {
    Valid(CreatureBounds),
    Invalid,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct CreatureBounds {
    pub(super) center_local: [f32; 3],
    pub(super) half_extents: [f32; 3],
    /// Root-local rotation quaternion in `[x, y, z, w]` order.
    pub(super) node_rotation: [f32; 4],
    /// Raw winning `BNAM` base scale (`None` only when genuinely absent).
    pub(super) base_scale: Option<f32>,
    /// Winning TES4 `CREA` `DATA` `Tes4Attributes8.speed` (byte 16 of 20-byte `DATA`).
    /// `None` when `DATA` is absent or malformed so locomotion fails closed.
    pub(super) base_speed: Option<u8>,
}

fn mat3_mul(a: [f32; 9], b: [f32; 9]) -> [f32; 9] {
    fnv_world::transform::mul(&a, &b)
}

fn mat3_apply(m: [f32; 9], v: [f32; 3]) -> [f32; 3] {
    [
        m[0] * v[0] + m[1] * v[1] + m[2] * v[2],
        m[3] * v[0] + m[4] * v[1] + m[5] * v[2],
        m[6] * v[0] + m[7] * v[1] + m[8] * v[2],
    ]
}

fn mat3_is_proper_rotation(m: [f32; 9]) -> bool {
    if !m.iter().all(|v| v.is_finite()) {
        return false;
    }
    // Check orthonormal rows/columns and positive determinant (no mirror/shear/singular).
    let eps = 1e-3f32;
    let mt = fnv_world::transform::transpose(&m);
    let prod = mat3_mul(mt, m);
    let id = fnv_world::transform::IDENTITY;
    if prod.iter().zip(id).any(|(a, b)| (a - b).abs() > eps) {
        return false;
    }
    let det = m[0] * (m[4] * m[8] - m[5] * m[7])
        - m[1] * (m[3] * m[8] - m[5] * m[6])
        + m[2] * (m[3] * m[7] - m[4] * m[6]);
    det.is_finite() && det > 0.5
}

/// Convert row-major proper 3x3 rotation matrix to unit `[x, y, z, w]` quaternion.
fn mat3_to_quat_xyzw(m: [f32; 9]) -> Option<[f32; 4]> {
    let trace = m[0] + m[4] + m[8];
    let (x, y, z, w) = if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        ((m[7] - m[5]) / s, (m[2] - m[6]) / s, (m[3] - m[1]) / s, 0.25 * s)
    } else if m[0] > m[4] && m[0] > m[8] {
        let s = (1.0 + m[0] - m[4] - m[8]).sqrt() * 2.0;
        (0.25 * s, (m[1] + m[3]) / s, (m[2] + m[6]) / s, (m[7] - m[5]) / s)
    } else if m[4] > m[8] {
        let s = (1.0 + m[4] - m[0] - m[8]).sqrt() * 2.0;
        ((m[1] + m[3]) / s, 0.25 * s, (m[5] + m[7]) / s, (m[2] - m[6]) / s)
    } else {
        let s = (1.0 + m[8] - m[0] - m[4]).sqrt() * 2.0;
        ((m[2] + m[6]) / s, (m[5] + m[7]) / s, 0.25 * s, (m[3] - m[1]) / s)
    };
    let q = [x, y, z, w];
    let norm_sq = q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3];
    if !q.iter().all(|v| v.is_finite()) || !norm_sq.is_finite() || norm_sq <= 1e-12 {
        return None;
    }
    let inv = norm_sq.sqrt().recip();
    Some([q[0] * inv, q[1] * inv, q[2] * inv, q[3] * inv])
}

/// Hamilton product of two `[x, y, z, w]` quaternions.
fn quat_mul_xyzw(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

fn read_winner_u32(r: &fnv_esm::raw::Record, sig: &[u8; 4]) -> Option<u32> {
    let subs = r.subrecords().ok()?;
    let s = subs.iter().find(|s| &s.sig == sig)?;
    (s.data.len() == 4).then(|| u32::from_le_bytes(s.data.as_slice().try_into().unwrap()))
}

fn read_winner_cstr(r: &fnv_esm::raw::Record, sig: &[u8; 4]) -> Option<String> {
    let subs = r.subrecords().ok()?;
    let s = subs.iter().find(|s| &s.sig == sig)?;
    let end = s.data.iter().position(|&b| b == 0).unwrap_or(s.data.len());
    std::str::from_utf8(&s.data[..end]).ok().map(str::to_owned)
}

fn read_template_flags(r: &fnv_esm::raw::Record) -> u16 {
    let Ok(subs) = r.subrecords() else { return 0 };
    let Some(s) = subs.iter().find(|s| &s.sig == b"ACBS") else { return 0 };
    if s.data.len() >= 20 {
        u16::from_le_bytes([s.data[18], s.data[19]])
    } else {
        0
    }
}

/// Follow `TPLT` while `group` flag bit is set (bounded, cycle-checked).
fn resolve_crea_group(lo: &LoadOrder, start: u32, group: u16) -> Option<(usize, fnv_esm::raw::Record)> {
    let mut cur = start;
    for _ in 0..16 {
        let (pi, r) = winner(lo, cur)?;
        if &r.header.sig != b"CREA" || r.header.flags & fnv_world::placed::ref_flags::DELETED != 0 {
            return None;
        }
        let flags = read_template_flags(r);
        if flags & group != 0 {
            if let Some(tplt_local) = read_winner_u32(r, b"TPLT") {
                if let Some(tplt) = lo.to_global(pi, tplt_local) {
                    if tplt == cur {
                        return None;
                    }
                    cur = tplt;
                    continue;
                }
            }
        }
        return Some((pi, r.clone()));
    }
    None
}

fn normalize_mesh_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim().replace('/', "\\");
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("meshes\\") {
        Some(trimmed)
    } else {
        Some(format!("meshes\\{trimmed}"))
    }
}

pub(super) fn extract_bbx_from_nif(bytes: &[u8], nif: &fnv_nif::Schema) -> Option<([f32; 3], [f32; 3], [f32; 4])> {
    let file = NifFile::parse(bytes, Some(nif)).ok()?;
    if file.blocks.is_empty() {
        return None;
    }
    let dec = Decoded::new(&file, bytes, nif);
    if dec.blocks.iter().any(Result::is_err) {
        return None;
    }
    let roots: Vec<usize> = if !file.footer.roots.is_empty() {
        file.footer.roots.iter().map(|&r| r as usize).collect()
    } else {
        vec![0]
    };
    let mut visited = HashSet::new();
    let mut found: Option<([f32; 3], [f32; 3], [f32; 4])> = None;

    // Iterative DFS over reachable NiNode tree with strict transform validation.
    let mut stack: Vec<(usize, [f32; 3], [f32; 9], f32)> = roots
        .into_iter()
        .map(|idx| (idx, [0.0; 3], fnv_world::transform::IDENTITY, 1.0))
        .collect();
    while let Some((idx, p_t, p_r, p_s)) = stack.pop() {
        if !visited.insert(idx) {
            continue;
        }
        let Some(Ok(node)) = dec.blocks.get(idx) else {
            return None;
        };
        let t = fnv_nif::scene::Transform::from_struct(node)?;
        if !t.translation.iter().all(|v| v.is_finite())
            || !t.scale.is_finite()
            || t.scale <= 0.0
            || !mat3_is_proper_rotation(t.rotation)
        {
            return None;
        }
        let scaled_t = [t.translation[0] * p_s, t.translation[1] * p_s, t.translation[2] * p_s];
        let rot_t = mat3_apply(p_r, scaled_t);
        let acc_t = [p_t[0] + rot_t[0], p_t[1] + rot_t[1], p_t[2] + rot_t[2]];
        let acc_r = mat3_mul(p_r, t.rotation);
        let acc_s = p_s * t.scale;
        if !acc_t.iter().all(|v| v.is_finite()) || !acc_s.is_finite() || acc_s <= 0.0 {
            return None;
        }
        if let Some(extras) = node.refs("extra_data") {
            for &e in extras {
                let Ok(ei) = usize::try_from(e) else { continue };
                let Some(b) = dec.get(e) else { continue };
                if !dec.is_a(ei, "BSBound") {
                    continue;
                }
                if !b.text("name").is_some_and(|n| n.eq_ignore_ascii_case("BBX")) {
                    continue;
                }
                let center_raw = b.floats("center")?;
                let dims_raw = b.floats("dimensions")?;
                if center_raw.len() != 3 || dims_raw.len() != 3 {
                    return None;
                }
                let c_local = [center_raw[0], center_raw[1], center_raw[2]];
                let d_local = [dims_raw[0], dims_raw[1], dims_raw[2]];
                if !c_local.iter().all(|v| v.is_finite())
                    || !d_local.iter().all(|v| v.is_finite() && *v > 0.0)
                {
                    return None;
                }
                let c_scaled = [c_local[0] * acc_s, c_local[1] * acc_s, c_local[2] * acc_s];
                let c_rot = mat3_apply(acc_r, c_scaled);
                let center = [acc_t[0] + c_rot[0], acc_t[1] + c_rot[1], acc_t[2] + c_rot[2]];
                let half_extents = [d_local[0] * acc_s, d_local[1] * acc_s, d_local[2] * acc_s];
                let quat = mat3_to_quat_xyzw(acc_r)?;
                if found.replace((center, half_extents, quat)).is_some() {
                    // Ambiguous duplicate "BBX" on reachable skeleton path.
                    return None;
                }
            }
        }
        if dec.is_a(idx, "NiNode") {
            if let Some(children) = node.refs("children") {
                for &child in children {
                    if child >= 0 {
                        stack.push((child as usize, acc_t, acc_r, acc_s));
                    }
                }
            }
        }
    }
    found
}

fn collect_crea_bases(lo: &LoadOrder, id: u32, seen_lvlc: &mut BTreeSet<u32>, out: &mut BTreeSet<u32>) {
    let Some((pi, r)) = winner(lo, id) else { return };
    if r.header.flags & fnv_world::placed::ref_flags::DELETED != 0 {
        return;
    }
    if &r.header.sig == b"CREA" {
        out.insert(id);
    } else if &r.header.sig == b"LVLC" && seen_lvlc.insert(id) {
        if let Ok(subs) = r.subrecords() {
            for s in subs.iter().filter(|s| &s.sig == b"LVLO" && s.data.len() >= 8) {
                let entry_local = u32::from_le_bytes([s.data[4], s.data[5], s.data[6], s.data[7]]);
                if let Some(entry_id) = lo.to_global(pi, entry_local) {
                    collect_crea_bases(lo, entry_id, seen_lvlc, out);
                }
            }
        }
    }
}

/// Extract immutable creature `BSBound` `"BBX"` metadata for every `CREA` directly placed
/// or reachable via `LVLC` inside `cells` (using `Vfs::open_for_plugins` archive order).
pub(super) fn load_creatures(
    lo: &LoadOrder,
    _schema: &Schema,
    vfs: &Vfs,
    nif: &fnv_nif::Schema,
    cells: &[FormId],
    ix: &WorldIndex,
) -> BTreeMap<FormId, CreatureEntry> {
    let mut bases = BTreeSet::new();
    let mut seen_lvlc = BTreeSet::new();
    let mut ref_cells = BTreeSet::new();
    for &cid in cells {
        let Some(c) = ix.cells.get(&cid.0) else { continue };
        ref_cells.insert(cid.0);
        if let Some(world) = c.world {
            if let Some(pc) = ix.worldspaces.get(&world).and_then(|ws| ws.persistent_cell) {
                ref_cells.insert(pc);
            }
        }
    }
    for cell_id in ref_cells {
        let Some(c) = ix.cells.get(&cell_id) else { continue };
        for &rid in &c.refs {
            let Some((pi, r)) = winner(lo, rid) else { continue };
            if r.header.flags & fnv_world::placed::ref_flags::DELETED != 0 {
                continue;
            }
            if let Some(base_local) = read_winner_u32(r, b"NAME") {
                if let Some(base_id) = lo.to_global(pi, base_local) {
                    collect_crea_bases(lo, base_id, &mut seen_lvlc, &mut bases);
                }
            }
        }
    }
    let mut out = BTreeMap::new();
    for base_id in bases {
        let entry = (|| -> Option<CreatureBounds> {
            let (_, model_rec) = resolve_crea_group(lo, base_id, fnv_actor::records::template::MODEL_ANIMATION)?;
            let (_, stats_rec) = resolve_crea_group(lo, base_id, fnv_actor::records::template::STATS)?;
            // Read raw BNAM base scale: None only when genuinely absent; reject malformed/non-positive.
            let base_scale = {
                let subs = stats_rec.subrecords().ok()?;
                if let Some(s) = subs.iter().find(|s| &s.sig == b"BNAM") {
                    if s.data.len() != 4 {
                        return None;
                    }
                    let v = f32::from_le_bytes(s.data.as_slice().try_into().unwrap());
                    if !v.is_finite() || v <= 0.0 {
                        return None;
                    }
                    Some(v)
                } else {
                    None
                }
            };
            let base_speed = stats_rec.subrecords().ok().and_then(|subs| {
                let s = subs.iter().find(|s| &s.sig == b"DATA")?;
                // TES4 CREA.DATA is 20 bytes; `Tes4Attributes8` starts at byte 12,
                // and `speed` is index 4 (byte 16) [observed: schemas/oblivion/gameplay.json].
                (s.data.len() == 20).then(|| s.data[16])
            });
            let raw_path = read_winner_cstr(&model_rec, b"MODL")?;
            let mesh_path = normalize_mesh_path(&raw_path)?;
            let bytes = vfs.read(&mesh_path)?.ok()?;
            let (center_local, half_extents, node_rotation) = extract_bbx_from_nif(&bytes, nif)?;
            Some(CreatureBounds {
                center_local,
                half_extents,
                node_rotation,
                base_scale,
                base_speed,
            })
        })();
        out.insert(
            FormId(base_id),
            entry.map_or(CreatureEntry::Invalid, CreatureEntry::Valid),
        );
    }
    out
}

/// Single-application effective scale `base_scale * ref_scale` (`[existing hypothesis]`,
/// matching `engine/nvforever/src/actors.rs:921-923` and `objects.rs::scale_of`).
/// Any present non-finite or non-positive scale fails closed.
fn effective_scale(bounds: &CreatureBounds, g: &Game<'_>, id: FormId) -> Option<f32> {
    let ref_scale = if let Some(s) = g.world.peek(id).and_then(|s| s.scale) {
        if !s.is_finite() || s <= 0.0 { return None; }
        s
    } else if let Some(s) = g.extra.get(&id).and_then(|e| e.scale) {
        let f = s as f32;
        if !f.is_finite() || f <= 0.0 { return None; }
        f
    } else if let Some(s) = g.world.placed.get(id).and_then(|p| p.scale) {
        if !s.is_finite() || s <= 0.0 { return None; }
        s
    } else {
        1.0
    };
    let base_scale = match bounds.base_scale {
        Some(s) if !s.is_finite() || s <= 0.0 => return None,
        Some(s) => s,
        None => 1.0,
    };
    let eff_scale = base_scale * ref_scale;
    (eff_scale.is_finite() && eff_scale > 0.0).then_some(eff_scale)
}

/// Resolve strict per-query oriented spell `HitBox` for a creature reference.
pub(super) fn world_box(bounds: &CreatureBounds, g: &Game<'_>, id: FormId, feet: [f32; 3]) -> Option<HitBox> {
    if !feet.iter().all(|v| v.is_finite()) {
        return None;
    }
    let eff_scale = effective_scale(bounds, g, id)?;
    let rot = g
        .world
        .peek(id)
        .map(|s| s.rot)
        .or_else(|| g.world.placed.get(id).map(|p| p.rot))?;
    if !rot.iter().all(|v| v.is_finite()) {
        return None;
    }
    let ref_mat = fnv_world::transform::ref_rotation(rot);
    let ref_quat = mat3_to_quat_xyzw(ref_mat)?;
    let local_scaled = [
        bounds.center_local[0] * eff_scale,
        bounds.center_local[1] * eff_scale,
        bounds.center_local[2] * eff_scale,
    ];
    let offset = mat3_apply(ref_mat, local_scaled);
    let center = [feet[0] + offset[0], feet[1] + offset[1], feet[2] + offset[2]];
    let half_extents = [
        bounds.half_extents[0] * eff_scale,
        bounds.half_extents[1] * eff_scale,
        bounds.half_extents[2] * eff_scale,
    ];
    let rotation = quat_mul_xyzw(ref_quat, bounds.node_rotation);
    let hb = HitBox {
        center,
        half_extents,
        rotation,
        dead: g.is_dead(id) || g.starts_dead(id),
    };
    hb.is_finite().then_some(hb)
}

/// Resolve headless locomotion `Body` for a TES4 `CREA` from `#130` `BSBound` `"BBX"` (#146).
///
/// Shape uses Option A (`[design: sphere-clamped upright capsule]`):
/// - `height = (center_local.z + half_extents.z) * eff_scale` (never inflated vertically)
/// - `radius = min(half_extents.x, half_extents.y) * eff_scale`, clamped to `height * 0.5`
///   for low/wide creatures so `height >= 2 * radius` holds without vertical inflation.
///
/// Speed uses winning `Speed` AV + winning `fMoveCharWalkMin`/`fMoveCharWalkMax` GMSTs
/// (defaults `90.0`/`130.0`, matching `fnv_oblivion::living_world`, tagged `[hypothesis]`
/// for `CREA`). Fails closed (`None`) on missing/non-finite/`<= 0` scale or speed.
pub(super) fn world_body(bounds: &CreatureBounds, g: &Game<'_>, id: FormId) -> Option<super::Body> {
    use fnv_game::oblivion_rpg::{OblivionAttribute, OblivionAv};

    let eff_scale = effective_scale(bounds, g, id)?;
    let height = (bounds.center_local[2] + bounds.half_extents[2]) * eff_scale;
    let shoulder_r = bounds.half_extents[0].min(bounds.half_extents[1]) * eff_scale;
    if !height.is_finite() || height <= 0.0 || !shoulder_r.is_finite() || shoulder_r <= 0.0 {
        return None;
    }
    let radius = shoulder_r.min(height * 0.5);

    let speed_code = OblivionAv::Attribute(OblivionAttribute::Speed).to_game_av_code();
    let extra = g.extra.get(&id);
    let base_speed = extra
        .and_then(|e| e.actor_values.get(&speed_code).copied())
        .or_else(|| bounds.base_speed.map(f64::from))?;
    let perm = extra.and_then(|e| e.av_permanent.get(&speed_code).copied()).unwrap_or(0.0);
    let temp = extra.and_then(|e| e.av_temporary.get(&speed_code).copied()).unwrap_or(0.0);
    let dmg = extra.and_then(|e| e.av_damage.get(&speed_code).copied()).unwrap_or(0.0);
    let speed_av = base_speed + perm + temp - dmg;
    if !speed_av.is_finite() || speed_av <= 0.0 {
        return None;
    }
    let walk_min = g
        .world
        .setting_f32("fMoveCharWalkMin")
        .filter(|v| v.is_finite())
        .unwrap_or(90.0);
    let walk_max = g
        .world
        .setting_f32("fMoveCharWalkMax")
        .filter(|v| v.is_finite())
        .unwrap_or(130.0);
    let speed = walk_min + (walk_max - walk_min) * (speed_av as f32 / 100.0);
    let body = super::Body { radius, height, speed };
    body.valid().then_some(body)
}
