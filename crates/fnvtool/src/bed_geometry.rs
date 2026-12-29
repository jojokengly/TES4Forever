//! Bed geometry and clip data for loaded headless NPCs.
use super::*;
use fnv_actor::furniture as furn;
use fnv_game::ai::headless::BedPlan;

#[derive(Default)]
pub(super) struct Catalog {
    markers: HashMap<FormId, Vec<furn::Marker>>,
    tree: furn::UseIdles,
    clips: HashMap<String, (furn::ClipEnds, f32)>,
}

impl Catalog {
    pub(super) fn load(
        lo: &LoadOrder,
        schema: &Schema,
        vfs: &Vfs,
        nif: &fnv_nif::Schema,
        cells: &BTreeMap<FormId, Cell>,
    ) -> Self {
        let bases: BTreeSet<_> = cells
            .values()
            .flat_map(|c| c.entries.iter().map(|e| e.base))
            .collect();
        let mut out = Self::default();
        for f in furn::furniture(lo, schema, &mut Default::default()) {
            if !bases.contains(&f.id) || !f.sleep() || f.has_script {
                continue;
            }
            let Some(path) = f.model else { continue };
            let Some(Ok(bytes)) = vfs.read(&path) else {
                continue;
            };
            let Ok(file) = NifFile::parse(&bytes, Some(nif)) else {
                continue;
            };
            let dec = Decoded::new(&file, &bytes, nif);
            if dec.blocks.iter().any(Result::is_err) {
                continue;
            }
            let markers = furn::markers(&file, &dec);
            if !markers.is_empty() {
                out.markers.insert(f.id, markers);
            }
        }
        if out.markers.is_empty() {
            return out;
        }
        out.tree = furn::UseIdles::build(&fnv_actor::idle::Idles::build(lo, schema), lo);
        for path in out.tree.clips() {
            if out.clips.contains_key(path) {
                continue;
            }
            let Some(Ok(bytes)) = vfs.read(path) else {
                continue;
            };
            let Ok(file) = NifFile::parse(&bytes, Some(nif)) else {
                continue;
            };
            let dec = Decoded::new(&file, &bytes, nif);
            if dec.blocks.iter().any(Result::is_err) {
                continue;
            }
            let sequences = fnv_nif::anim::sequences(&file, &dec);
            let [seq] = sequences.as_slice() else {
                continue;
            };
            let seconds = (seq.stop_time - seq.start_time) / seq.frequency;
            if seconds.is_finite() && seconds > 0. && seq.frequency > 0. {
                out.clips
                    .insert(path.to_owned(), (furn::ClipEnds::of(seq), seconds));
            }
        }
        out
    }

    pub(super) fn plan(&self, g: &Game<'_>, actor: FormId, bed: FormId) -> Option<BedPlan> {
        let r = g.world.placed.get(bed)?;
        let flags = *g.data.furniture.get(&r.base)?;
        let s = g.world.peek(bed);
        let pos = s.map_or(r.pos, |s| s.pos);
        let rot = s.map_or(r.rot, |s| s.rot);
        let scale = s.and_then(|s| s.scale).or(r.scale).unwrap_or(1.);
        if !scale.is_finite() || scale <= 0. || rot[0] != 0. || rot[1] != 0. || !rot[2].is_finite()
        {
            return None;
        }
        let entries = furn::entry_points(self.markers.get(&r.base)?, pos, rot[2], scale);
        let at = live(g, actor)?.1;
        let marker = g
            .furniture_use(actor)
            .filter(|u| u.reference == bed)
            .map(|u| u.marker_id);
        let entry = furn::nearest_entry(&entries, at, |e| {
            marker.is_none_or(|id| id == e.marker_id)
                && e.index < 30
                && flags & (1 << e.index) != 0
                && furn::is_bed(e.marker_id)
        })?;
        let actor_base = g.spell_actor_base(actor)?;
        let clip = |state| {
            let pick = self.tree.pick(&furn::User {
                state,
                marker_id: entry.marker_id,
                furniture_ref: bed,
                furniture_base: r.base,
                actor_base,
                first_person: false,
                female: g.actor_female(actor),
                child: false,
                alerted: false,
                attacked: false,
                random_percent: 99,
            })?;
            self.clips.get(&pick.clip).copied()
        };
        let (enter, enter_seconds) = clip(furn::state::GETTING_ON)?;
        let (leave, exit_seconds) = clip(furn::state::GETTING_OFF)?;
        let frames = furn::UseFrames::new(&entry, &enter, enter.start.yaw);
        Some(BedPlan {
            index: entry.index,
            marker: entry.marker_id,
            entry: entry.pos,
            heading: entry.heading,
            occupied: frames.on.pos,
            exit: frames.after(&leave, enter.start.yaw).pos,
            enter_seconds,
            exit_seconds,
        })
    }
}

impl Case {
    pub(super) fn check_bed(
        &self,
        g: &Game<'_>,
        actor: FormId,
        bed: FormId,
        p: BedPlan,
    ) -> Option<bool> {
        let (cell, _) = live(g, actor)?;
        let data = self.assets.cells.get(&cell)?;
        let body = self.actor_body(g, actor)?;
        // Both standing endpoints and the first hit retain the entire scene.
        if !g.loaded_cells.contains(&cell)
            || !self.covered_segment(g, actor, cell, p.entry, p.entry)?
            || !self.covered_segment(g, actor, cell, p.exit, p.exit)?
            || !self.first_hit_from(g, actor, bed, cell, p.entry)?
        {
            return None;
        }
        let stamp = data.stamp(g, cell)?;
        let mut animation = PhysWorld::new(Default::default());
        data.insert(&mut animation, &stamp, |id| id != bed)?;
        animation.update_queries();
        let actors = self.local_volumes(g, cell, actor)?;
        for stand in [p.entry, p.exit] {
            let end = p.occupied;
            if !self.portal_envelope(g, cell, end, body.radius)
                || !self.portal_envelope(g, cell, stand, body.radius)
                || self
                    .assets
                    .spaces
                    .get(&data.space)
                    .is_some_and(|v| !PathGrids::segment_respects_subspaces(v, stand, end))
                || !clear(&mut animation, stand, end, body, data.water)
            {
                return None;
            }
            // Volumes are not walking-scene colliders. Test the whole swept
            // footprint against each live body, including the player.
            let dx = end[0] - stand[0];
            let dy = end[1] - stand[1];
            for v in actors.values() {
                if v.feet[2] >= stand[2].max(end[2]) + body.height
                    || v.feet[2] + v.height <= stand[2].min(end[2])
                {
                    continue;
                }
                let x = v.feet[0] - stand[0];
                let y = v.feet[1] - stand[1];
                let t = ((x * dx + y * dy) / (dx * dx + dy * dy).max(f32::EPSILON)).clamp(0., 1.);
                if (x - dx * t).hypot(y - dy * t) <= body.radius + v.radius {
                    return None;
                }
            }
        }
        Some(true)
    }
}
