//! Coverage is independent of UVs, greedy meshing and cullface. Rasterize
//! axis-aligned quads on the model's sixteenth grid only when interning a
//! state or resolving its LOD material, never per voxel.
use super::State;
use crate::{
    atlas::Texture,
    model::{Quad, Variant},
};

#[derive(Default)]
struct Mask([u16; 16]);

impl Mask {
    fn area(&self) -> f64 {
        f64::from(self.0.iter().map(|s| s.count_ones()).sum::<u32>()) / 256.
    }

    fn add(&mut self, q: &Quad, plane: f32) {
        let [normal, u, v] = [[1, 0, 2], [2, 0, 1], [0, 2, 1]][q.face / 2];
        if q.positions.iter().any(|p| (p[normal] - plane).abs() > 1e-4)
            || (0..4).any(|i| {
                let a = q.positions[i];
                let b = q.positions[(i + 1) % 4];
                (a[u] - b[u]).abs() > 1e-4 && (a[v] - b[v]).abs() > 1e-4
            })
        {
            return;
        }
        let bounds = |axis: usize| {
            let low = q.positions.iter().map(|p| p[axis]).fold(1., f32::min);
            let high = q.positions.iter().map(|p| p[axis]).fold(0., f32::max);
            ((low * 16. - 1e-4).ceil() as usize).min(16)
                ..((high * 16. + 1e-4).floor() as usize).min(16)
        };
        let x = bounds(u);
        if x.is_empty() {
            return;
        }
        let mask = ((1u32 << x.end) - (1u32 << x.start)) as u16;
        for row in bounds(v) {
            self.0[row] |= mask;
        }
    }
}

pub(super) fn coverage(variants: &[Variant], textures: &[Texture]) -> [u8; 6] {
    let Some(model) = variants.first() else {
        return [0; 6];
    };
    let mut faces: [Mask; 6] = Default::default();
    for q in &model.quads {
        if textures
            .get(q.texture as usize)
            .is_some_and(|tex| !tex.alpha)
        {
            faces[q.face].add(q, (q.face & 1) as f32);
        }
    }
    faces.map(|face| face.0.iter().take_while(|&&row| row == u16::MAX).count() as u8)
}

impl State {
    /// Return (projected host area, host area in front of the liquid)
    /// independently for each view. A lower slab occupies the entire top
    /// projection behind the water, while an upper slab entirely hides it.
    pub(crate) fn fluid_projection(&self, height: f64) -> [(f64, f64); 6] {
        let mut host: [Mask; 6] = Default::default();
        let mut front: [Mask; 6] = Default::default();
        if let Some(model) = self.variants.first() {
            for q in &model.quads {
                let axis = [1, 2, 0][q.face / 2];
                let plane = q.positions[0][axis];
                host[q.face].add(q, plane);
                let limit = if q.face == 1 {
                    height as f32
                } else {
                    (q.face & 1) as f32
                };
                if (q.face & 1 == 0 && plane <= limit) || (q.face & 1 == 1 && plane >= limit) {
                    front[q.face].add(q, plane);
                }
            }
        }
        std::array::from_fn(|i| (host[i].area(), front[i].area()))
    }
}
