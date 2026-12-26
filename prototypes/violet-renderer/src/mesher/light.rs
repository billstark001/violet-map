use super::geometry::{AXES, SHADE, exterior};
use crate::model::Quad;

// Flatten the 18³ neighborhood in X, Z, Y order. A point outside a face
// and its two tangential offsets all remain in the one-cell border.
pub(super) const DELTA: [isize; 6] = [-324, 324, -18, 18, -1, 1];
const STEP: [isize; 3] = [1, 324, 18];
const AO: [f32; 4] = [0.4, 0.6, 0.8, 1.0];

#[derive(Clone, Copy, Default)]
pub(super) struct Point {
    pub solid: bool,
    pub sky: u8,
    pub block: u8,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Shading {
    pub rgb: [u8; 3],
    pub sky: u8,
    pub block: u8,
}

impl Shading {
    pub(super) fn flat(tint: [f32; 3], factor: f32, point: Point) -> Self {
        Self {
            rgb: tint.map(|c| (c * factor * 255.).round().clamp(0., 255.) as u8),
            sky: point.sky * 17,
            block: point.block * 17,
        }
    }
}

fn smooth(
    points: &[Point],
    center: usize,
    du: isize,
    dv: isize,
    tint: [f32; 3],
    shade: f32,
) -> Shading {
    let u = points[center.wrapping_add_signed(du)];
    let v = points[center.wrapping_add_signed(dv)];
    let diagonal = points[center.wrapping_add_signed(du + dv)];
    combine([points[center], u, v, diagonal], tint, shade)
}

fn combine([center, u, v, diagonal]: [Point; 4], tint: [f32; 3], shade: f32) -> Shading {
    let sealed = u.solid && v.solid;
    let ao = if sealed {
        0
    } else {
        3 - usize::from(u.solid) - usize::from(v.solid) - usize::from(diagonal.solid)
    };
    let (mut sky, mut block, mut n) = (u16::from(center.sky), u16::from(center.block), 1);
    for (p, include) in [
        (u, !u.solid),
        (v, !v.solid),
        (diagonal, !sealed && !diagonal.solid),
    ] {
        if include {
            sky += u16::from(p.sky);
            block += u16::from(p.block);
            n += 1;
        }
    }
    let average = |sum: u16| ((sum * 17 + n / 2) / n) as u8;
    Shading {
        rgb: tint.map(|c| (c * (shade * AO[ao]) * 255.).round().clamp(0., 255.) as u8),
        sky: average(sky),
        block: average(block),
    }
}

pub(super) fn quad(
    points: &[Point],
    cell: usize,
    q: &Quad,
    tint: [f32; 3],
    smooth_lighting: bool,
    outside: impl Fn([i32; 3]) -> Point,
) -> [Shading; 4] {
    let shade = if q.shade { SHADE[q.face] } else { 1. };
    let Some(side) = q.cull.or_else(|| exterior(q)) else {
        // Internal faces may be visible through an opening in any direction.
        let mut point = points[cell];
        for delta in DELTA {
            let neighbor = points[cell.wrapping_add_signed(delta)];
            point.sky = point.sky.max(neighbor.sky);
            point.block = point.block.max(neighbor.block);
        }
        return [Shading::flat(tint, shade, point); 4];
    };
    let center = cell.wrapping_add_signed(DELTA[side]);
    if !q.ao || !smooth_lighting {
        return [Shading::flat(tint, shade, points[center]); 4];
    }
    let [_, u, v] = AXES[q.face];
    // A resource pack may cull along a different axis than the actual face.
    // Its tangent can then reach two voxels past the center, beyond the halo.
    if q.face / 2 != side / 2 {
        return q.positions.map(|p| {
            let mut base = [0; 3];
            base[AXES[side][0]] = if side & 1 == 0 { -1 } else { 1 };
            let mut du = base;
            let mut dv = base;
            du[u] += if p[u] > 0.5 { 1 } else { -1 };
            dv[v] += if p[v] > 0.5 { 1 } else { -1 };
            let mut diagonal = du;
            diagonal[v] = dv[v];
            combine(
                [points[center], outside(du), outside(dv), outside(diagonal)],
                tint,
                shade,
            )
        });
    }
    q.positions.map(|p| {
        let offset = |axis: usize| {
            if p[axis] > 0.5 {
                STEP[axis]
            } else {
                -STEP[axis]
            }
        };
        smooth(points, center, offset(u), offset(v), tint, shade)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_corner_excludes_diagonal_light() {
        let mut points = [Point::default(); 4];
        points[1].solid = true;
        points[2].solid = true;
        points[3].sky = 15;
        points[3].block = 7;
        assert_eq!(
            smooth(&points, 0, 1, 2, [1.; 3], 1.),
            Shading {
                rgb: [102; 3],
                sky: 0,
                block: 0
            }
        );
        points[2].solid = false;
        assert_eq!(
            smooth(&points, 0, 1, 2, [1.; 3], 1.),
            Shading {
                rgb: [204; 3],
                sky: 85,
                block: 40
            }
        );
    }
}
