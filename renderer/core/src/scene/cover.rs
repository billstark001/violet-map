//! Coverage is independent of UVs, greedy meshing and cullface. Rasterize
//! axis-aligned boundary quads on the model's sixteenth grid once per state.
//! Interior, rotated and alpha-tested faces cannot guarantee occlusion.
use crate::{atlas::Texture, model::Variant};

pub(super) fn coverage(variants: &[Variant], textures: &[Texture]) -> [u8; 6] {
    let Some(model) = variants.first() else {
        return [0; 6];
    };
    let mut rows = [[0u16; 16]; 6];
    for q in &model.quads {
        let [normal, u, v] = [[1, 0, 2], [2, 0, 1], [0, 2, 1]][q.face / 2];
        let plane = (q.face & 1) as f32;
        if textures.get(q.texture as usize).is_none_or(|tex| tex.alpha)
            || q.positions.iter().any(|p| (p[normal] - plane).abs() > 1e-4)
            || (0..4).any(|i| {
                let a = q.positions[i];
                let b = q.positions[(i + 1) % 4];
                (a[u] - b[u]).abs() > 1e-4 && (a[v] - b[v]).abs() > 1e-4
            })
        {
            continue;
        }
        let bounds = |axis: usize| {
            let low = q.positions.iter().map(|p| p[axis]).fold(1., f32::min);
            let high = q.positions.iter().map(|p| p[axis]).fold(0., f32::max);
            ((low * 16. - 1e-4).ceil() as usize).min(16)
                ..((high * 16. + 1e-4).floor() as usize).min(16)
        };
        let x = bounds(u);
        if x.is_empty() {
            continue;
        }
        let mask = ((1u32 << x.end) - (1u32 << x.start)) as u16;
        for row in bounds(v) {
            rows[q.face][row] |= mask;
        }
    }
    rows.map(|face| face.iter().take_while(|&&row| row == u16::MAX).count() as u8)
}
