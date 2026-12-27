//! Level geometry and UVs of a fluid or a fluid inside another model.
use super::{
    Neighborhood, SectionMesh, Shading, Surface,
    geometry::{CORNERS, SHADE},
    normalize_uv,
};
use crate::scene::Fluid;

const INSET: f32 = 0.001;

impl Neighborhood<'_> {
    fn sample(&self, cell: usize, fluid: &Fluid) -> Sample {
        let same = |index| {
            self.entry(index)
                .state
                .fluid
                .as_ref()
                .filter(|f| f.kind == fluid.kind)
        };
        let current = same(cell);
        Sample {
            same: current.is_some(),
            solid: self.points[cell].solid,
            amount: current.map_or(0, |f| f.amount),
            above_same: same(cell + 324).is_some(),
            above_solid: self.points[cell + 324].solid,
        }
    }

    pub(super) fn emit_fluid(
        &self,
        out: &mut SectionMesh,
        cell: usize,
        local: [f32; 3],
        world: [i32; 3],
        fluid: &Fluid,
    ) {
        let samples = std::array::from_fn(|j| self.sample(cell - 19 + j / 3 * 18 + j % 3, fluid));
        let below = self.sample(cell - 324, fluid);
        let tint = self.scene.fluid_tint(fluid, world);
        emit(&samples, below, fluid.texture, fluid.flow_texture, |face| {
            // FluidRenderer samples both light channels independently, at
            // the surface and the neighboring voxel across its vertical edge.
            let adjacent = self.points[if face.dir == 0 {
                cell - 324
            } else {
                cell + 324
            }];
            let mut light = self.points[cell];
            light.sky = light.sky.max(adjacent.sky);
            light.block = light.block.max(adjacent.block);
            Surface {
                layer: fluid.layer,
                texture: face.texture,
                positions: face.positions,
                uv: normalize_uv(face.uvs, [16.; 2]),
                shading: [Shading::flat(tint, SHADE[face.dir], light); 4],
                tiled: false,
            }
            .append(out, local);
        });
    }
}

#[derive(Clone, Copy, Default)]
pub(super) struct Sample {
    pub same: bool,
    pub solid: bool,
    pub amount: u8,
    pub above_same: bool,
    pub above_solid: bool,
}

impl Sample {
    fn flow_height(self) -> f32 {
        if !self.same {
            0.
        } else if self.above_same {
            1.
        } else {
            f32::from(self.amount) / 9.
        }
    }

    fn height(self) -> f32 {
        // A ceiling extends the fluid to the roof without changing velocity.
        if self.same && self.above_solid {
            1.
        } else {
            self.flow_height()
        }
    }
}

fn corner(cells: &[Sample; 9], i: usize, dx: isize, dz: isize) -> f32 {
    if cells[i].height() >= 1. {
        return 1.;
    }
    let (mut total, mut count) = (0., 0.);
    for offset in [0, dx, dz, dx + dz] {
        let h = cells[i.wrapping_add_signed(offset)].height();
        if h > 0. {
            total += h;
            count += 1.;
        }
    }
    if count > 0. { total / count } else { 0. }
}

fn flow_uv(dx: f32, dz: f32) -> [[f32; 2]; 4] {
    let (s, c) = (dz.atan2(dx) - std::f32::consts::FRAC_PI_2).sin_cos();
    [
        [-c - s, -c + s],
        [c - s, -c - s],
        [c + s, c - s],
        [-c + s, c + s],
    ]
    .map(|uv| uv.map(|t| 8. + 4. * t))
}

pub(super) struct Face {
    pub dir: usize,
    pub texture: u32,
    pub positions: [[f32; 3]; 4],
    pub uvs: [[f32; 2]; 4],
}

/// The 3×3 samples are in Z-major order, centered on the fluid voxel.
pub(super) fn emit(
    cells: &[Sample; 9],
    below: Sample,
    still: u32,
    flowing: Option<u32>,
    mut push: impl FnMut(Face),
) {
    let center = cells[4];
    let height = [
        corner(cells, 4, -1, -3),
        corner(cells, 4, 1, -3),
        corner(cells, 4, 1, 3),
        corner(cells, 4, -1, 3),
    ];
    if !center.above_same && !center.above_solid {
        let flow = |i: usize| {
            let sample = cells[i];
            if !sample.same && sample.solid {
                center.flow_height()
            } else {
                sample.flow_height()
            }
        };
        let (dx, dz) = (flow(3) - flow(5), flow(1) - flow(7));
        let moving = flowing.is_some() && (dx.abs() > INSET || dz.abs() > INSET);
        let mut positions = CORNERS[1];
        for (p, h) in positions.iter_mut().zip(height) {
            p[1] = (h - INSET).max(0.);
        }
        push(Face {
            dir: 1,
            texture: if moving {
                flowing.unwrap_or(still)
            } else {
                still
            },
            positions,
            uvs: if moving {
                flow_uv(dx, dz)
            } else {
                super::geometry::UV
            },
        });
    }
    if !below.same && !below.solid {
        push(Face {
            dir: 0,
            texture: still,
            positions: CORNERS[0],
            uvs: super::geometry::UV,
        });
    }

    // From each neighbor, sample the two shared corners back toward the
    // center. Include a side strip if the neighbor surface is lower.
    for (dir, neighbor, a, b, offsets) in [
        (2, 1, 1, 0, [(1, 3), (-1, 3)]),
        (3, 7, 3, 2, [(-1, -3), (1, -3)]),
        (4, 3, 0, 3, [(1, -3), (1, 3)]),
        (5, 5, 2, 1, [(-1, 3), (-1, -3)]),
    ] {
        let near = cells[neighbor];
        let (ha, hb) = (height[a], height[b]);
        let [ba, bb] = if near.same {
            let bottom = offsets.map(|(dx, dz)| corner(cells, neighbor, dx, dz));
            if ha <= bottom[0] + INSET && hb <= bottom[1] + INSET {
                continue;
            }
            bottom
        } else if near.solid {
            continue;
        } else {
            [0.; 2]
        };
        let mut positions = CORNERS[dir];
        for (p, h) in positions.iter_mut().zip([ha, hb, bb, ba]) {
            p[1] = h;
            p[if dir <= 3 { 2 } else { 0 }] = if dir & 1 == 0 { INSET } else { 1. - INSET };
        }
        push(Face {
            dir,
            texture: flowing.unwrap_or(still),
            positions,
            uvs: [
                [8., (1. - ha) * 8.],
                [0., (1. - hb) * 8.],
                [0., 8.],
                [8., 8.],
            ],
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn still_water_uses_a_still_top_and_inset_flowing_sides() {
        let mut cells = [Sample::default(); 9];
        cells[4].same = true;
        cells[4].amount = 8;
        let mut faces = Vec::new();
        emit(&cells, Sample::default(), 9, Some(10), |f| faces.push(f));
        assert_eq!(faces.len(), 6);
        assert_eq!(faces[0].texture, 9);
        assert!((faces[0].positions[0][1] - (8. / 9. - INSET)).abs() < 1e-5);
        assert_eq!(faces[2].texture, 10);
        assert_eq!(faces[2].positions[0][2], INSET);
        assert_eq!(faces[2].uvs[2], [0., 8.]);
    }

    #[test]
    fn solid_wall_and_roof_do_not_force_the_flowing_top_sprite() {
        let mut cells = [Sample {
            same: true,
            amount: 8,
            ..Sample::default()
        }; 9];
        cells[3].above_solid = true;
        cells[5] = Sample {
            solid: true,
            ..Sample::default()
        };
        let top = |cells: &[Sample; 9]| {
            let mut texture = None;
            emit(cells, Sample::default(), 7, Some(8), |f| {
                if f.dir == 1 {
                    texture = Some(f.texture)
                }
            });
            texture
        };
        assert_eq!(top(&cells), Some(7));
        cells[1].amount = 2;
        assert_eq!(top(&cells), Some(8));
        cells[4].above_solid = true;
        assert_eq!(top(&cells), None);
    }
}
