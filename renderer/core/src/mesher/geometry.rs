//! Shared conventions with full.ts and ModelBaker. Direction pairs are
//! down/up, north/south and west/east, so the opposite direction is d ^ 1.
use crate::model::Quad;

const EPS: f32 = 1e-4;
pub(super) const SHADE: [f32; 6] = [0.5, 1.0, 0.8, 0.8, 0.6, 0.6];
pub(super) const AXES: [[usize; 3]; 6] = [
    [1, 0, 2],
    [1, 0, 2],
    [2, 0, 1],
    [2, 0, 1],
    [0, 2, 1],
    [0, 2, 1],
];
pub(super) const CORNERS: [[[f32; 3]; 4]; 6] = [
    [[0., 0., 1.], [1., 0., 1.], [1., 0., 0.], [0., 0., 0.]],
    [[0., 1., 0.], [1., 1., 0.], [1., 1., 1.], [0., 1., 1.]],
    [[1., 1., 0.], [0., 1., 0.], [0., 0., 0.], [1., 0., 0.]],
    [[0., 1., 1.], [1., 1., 1.], [1., 0., 1.], [0., 0., 1.]],
    [[0., 1., 0.], [0., 1., 1.], [0., 0., 1.], [0., 0., 0.]],
    [[1., 1., 1.], [1., 1., 0.], [1., 0., 0.], [1., 0., 1.]],
];
pub(super) const UV: [[f32; 2]; 4] = [[0., 0.], [16., 0.], [16., 16.], [0., 16.]];

pub(super) fn exterior(q: &Quad) -> Option<usize> {
    let axis = AXES[q.face][0];
    let bound = (q.face & 1) as f32;
    q.positions
        .iter()
        .all(|p| (p[axis] - bound).abs() <= EPS)
        .then_some(q.face)
}

pub(super) fn cube_face(q: &Quad) -> bool {
    q.cull == Some(q.face)
        && q.uv_scale == [16., 16.]
        && q.positions
            .as_flattened()
            .iter()
            .zip(CORNERS[q.face].as_flattened())
            .all(|(a, b)| (a - b).abs() <= EPS)
        && q.uvs
            .as_flattened()
            .iter()
            .zip(UV.as_flattened())
            .all(|(a, b)| (a - b).abs() <= EPS)
}

fn bounds(q: &Quad, u: usize, v: usize) -> [f32; 4] {
    let (mut u0, mut u1, mut v0, mut v1) = (
        f32::INFINITY,
        f32::NEG_INFINITY,
        f32::INFINITY,
        f32::NEG_INFINITY,
    );
    for p in &q.positions {
        u0 = u0.min(p[u]);
        u1 = u1.max(p[u]);
        v0 = v0.min(p[v]);
        v1 = v1.max(p[v]);
    }
    [u0, u1, v0, v1]
}

/// The neighboring quad must be flush, rectangular and cover every projected
/// corner of the source. A matching bounding box alone would hide inset panes.
pub(super) fn covers(candidate: &Quad, source: &Quad, dir: usize) -> bool {
    if candidate.cull != Some(dir ^ 1) || exterior(candidate) != Some(dir ^ 1) {
        return false;
    }
    let [_, u, v] = AXES[dir];
    let [s0, s1, t0, t1] = bounds(source, u, v);
    let [u0, u1, v0, v1] = bounds(candidate, u, v);
    if u0 > s0 + EPS || u1 < s1 - EPS || v0 > t0 + EPS || v1 < t1 - EPS {
        return false;
    }
    let mut mask = 0u8;
    for p in &candidate.positions {
        let high_u = (p[u] - u1).abs() <= EPS;
        let high_v = (p[v] - v1).abs() <= EPS;
        if (!high_u && (p[u] - u0).abs() > EPS) || (!high_v && (p[v] - v0).abs() > EPS) {
            return false;
        }
        mask |= 1 << (u8::from(high_u) + 2 * u8::from(high_v));
    }
    mask == 0b1111
}

#[cfg(test)]
mod tests {
    use super::*;

    fn side(d: usize) -> Quad {
        Quad {
            positions: CORNERS[d],
            uvs: UV,
            uv_scale: [16., 16.],
            face: d,
            cull: Some(d),
            texture: 0,
            tint: -1,
            color: [255; 3],
            shade_direction: None,
            light_emission: 0,
            shade: true,
            ao: true,
        }
    }

    #[test]
    fn inset_or_diamond_does_not_hide_another_face() {
        for (dir, [n, u, v]) in AXES.into_iter().enumerate() {
            let source = side(dir);
            let mut neighbor = side(dir ^ 1);
            assert!(cube_face(&source));
            assert!(covers(&neighbor, &source, dir));
            for p in &mut neighbor.positions {
                p[n] = 0.875;
            }
            assert!(!covers(&neighbor, &source, dir));
            let mut diamond = side(dir ^ 1);
            for (p, [a, b]) in
                diamond
                    .positions
                    .iter_mut()
                    .zip([[0., 0.5], [0.5, 1.], [1., 0.5], [0.5, 0.]])
            {
                p[u] = a;
                p[v] = b;
            }
            assert!(!covers(&diamond, &source, dir));
        }
    }
}
