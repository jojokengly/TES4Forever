use super::*;

impl ParticleGeometry {
    pub(super) fn append_template(
        &mut self,
        d: &ParticleSystemDef,
        q: &Particle,
        radius: f32,
        age: f32,
    ) {
        let Some(mesh) = &self.template else { return };
        let base = self.positions.len() as u32;
        let rotate = Quat::from_rotation_z(q.angle);
        let tint = d.tint(age);
        let e = d.emitter.color;
        let colour = display_colour([
            tint[0] * e[0],
            tint[1] * e[1],
            tint[2] * e[2],
            tint[3] * e[3] * keyed_alpha(d, q),
        ]);
        for p in &mesh.positions {
            self.positions
                .push((q.pos + rotate * Vec3::from_array(*p) * radius).to_array());
            self.colors.push(colour);
        }
        self.uvs.extend_from_slice(&mesh.uv_sets[0]);
        self.indices
            .extend(mesh.triangles.iter().flatten().map(|&v| base + v));
    }
}
