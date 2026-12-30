//! Liquid surfaces use the resolved fluid in each voxel, independently of
//! any model occupying the same space. Matches FluidRenderer's X/Z stencil.
#[cfg(test)]
use super::SectionMesh;
use super::{
    DELTA, Neighborhood, Shading, Surface, SurfaceSink,
    geometry::{CORNERS, UV},
    normalize_uv,
};
use crate::scene::Fluid;

const INSET: f32 = 0.001;
const PLANE: usize = 18 * 18;
const SOURCE_HEIGHT: f32 = 8. / 9.;

impl Neighborhood<'_> {
    #[inline]
    fn same_fluid(&self, cell: usize, fluid: &Fluid) -> Option<&Fluid> {
        self.entry(cell)
            .state
            .fluid
            .as_ref()
            .filter(|f| std::ptr::eq(*f, fluid) || f.kind == fluid.kind)
    }

    fn height(&self, cell: usize, fluid: &Fluid) -> f32 {
        if let Some(f) = self.same_fluid(cell, fluid) {
            if self.same_fluid(cell + PLANE, fluid).is_some() {
                1.
            } else {
                f32::from(f.amount) / 9.
            }
        } else if self.entry(cell).state.fluid_solid {
            -1.
        } else {
            0.
        }
    }

    // FlowingFluid uses the liquid's own height for velocity, even when a
    // full water column above it makes the visible height exactly one.
    fn drop_to(&self, cell: usize, fluid: &Fluid) -> f32 {
        let own = f32::from(fluid.amount) / 9.;
        if let Some(other) = self.same_fluid(cell, fluid) {
            return own - f32::from(other.amount) / 9.;
        }
        let near = self.entry(cell).state;
        if near.fluid.is_none()
            && !near.blocks_fluid_flow
            && let Some(below) = self.same_fluid(cell - PLANE, fluid)
        {
            return own - (f32::from(below.amount) / 9. - SOURCE_HEIGHT);
        }
        0.
    }

    pub(super) fn emit_fluid(
        &self,
        out: &mut impl SurfaceSink,
        cell: usize,
        local: [f32; 3],
        world: [i32; 3],
        fluid: &Fluid,
    ) {
        let near = DELTA.map(|offset| cell.wrapping_add_signed(offset));
        let key = self.cells[cell];
        let mut hidden = near.map(|n| self.cells[n] == key);
        // Most submerged cells share a palette entry with all six
        // neighbors. No material, lighting or biome queries are needed.
        if hidden == [true; 6] {
            return;
        }
        let host = self.entry(cell).state;
        for (dir, &n) in near.iter().enumerate() {
            hidden[dir] = hidden[dir]
                || self.same_fluid(n, fluid).is_some()
                || (dir != 1
                    && (host.cover[dir] == 16 || self.entry(n).state.cover[dir ^ 1] == 16));
        }
        let covered = hidden[1];
        hidden[1] |= host.cover[1] == 16;
        if hidden == [true; 6] {
            return;
        }
        let stencil = |i| cell - 19 + i / 3 * 18 + i % 3;
        // Equal 3×3 layers imply equal corner heights and no horizontal
        // flow. Include the layer above to keep waterfalls and banks sloped.
        let flat = !hidden[1]
            && (0..9).all(|i| {
                let n = stencil(i);
                self.cells[n] == key && self.cells[n + PLANE] == self.cells[near[1]]
            });
        let mut heights = if covered {
            [1.; 4]
        } else if flat {
            [f32::from(fluid.amount) / 9.; 4]
        } else {
            let h = std::array::from_fn(|i| self.height(stencil(i), fluid));
            corners(h)
        };
        let tint = self.scene.fluid_tint(fluid, world);
        let mut face =
            |dir: usize, texture, mut positions: [[f32; 3]; 4], mut uv: [[f32; 2]; 4], reverse| {
                // LightCoordsUtil takes the per-channel maximum of this cell
                // and the one above it. The bottom starts one voxel lower.
                let adjacent = self.points[near[usize::from(dir != 0)]];
                let mut light = self.points[cell];
                light.sky = light.sky.max(adjacent.sky);
                light.block = light.block.max(adjacent.block);
                let mut shade = self.scene.cardinal.by_face(dir);
                if dir >= 2 {
                    shade *= self.scene.cardinal.by_face(1);
                }
                // FluidRenderer rounds to the nearest byte. BlockModelLighter
                // instead truncates directional brightness on flat quads.
                let brightness = (shade * 255. + 0.5) as u8;
                let shading = [Shading::flat(tint, brightness, light); 4];
                uv = normalize_uv(uv, [16.; 2]);
                let mut append = |positions, uv| {
                    out.emit(
                        Surface {
                            layer: fluid.layer,
                            texture,
                            positions,
                            uv,
                            shading,
                            tiled: false,
                        },
                        local,
                        Some(world),
                    );
                };
                append(positions, uv);
                if reverse {
                    positions.swap(1, 3);
                    uv.swap(1, 3);
                    append(positions, uv);
                }
            };
        // A solid ceiling only meets a liquid surface if every corner is
        // flush. Lower surfaces remain visible through the gap.
        if !hidden[1] && (self.entry(near[1]).state.cover[0] != 16 || heights != [1.; 4]) {
            let (mut texture, mut uv) = (fluid.texture, UV);
            if !flat && let Some(flow) = fluid.flow_texture {
                let drop = |dir: usize| self.drop_to(near[dir], fluid);
                let (dx, dz) = (drop(5) - drop(4), drop(3) - drop(2));
                if dx.abs() > INSET || dz.abs() > INSET {
                    texture = flow;
                    uv = flow_uv(dx, dz);
                }
            }
            let mut positions = CORNERS[1];
            for (p, h) in positions.iter_mut().zip(&mut heights) {
                *h -= INSET;
                p[1] = *h;
            }
            // The center cannot contain this fluid. Check it first to
            // skip all eight surrounding samples on open water.
            let reverse = !self.entry(near[1]).state.lighting.solid_render
                || (0..9).any(|i| {
                    let above = stencil(i) + PLANE;
                    !self.entry(above).state.lighting.solid_render
                        && self.same_fluid(above, fluid).is_none()
                });
            face(1, texture, positions, uv, reverse);
        }
        let base = if hidden[0] { 0. } else { INSET };
        if !hidden[0] {
            face(
                0,
                fluid.texture,
                CORNERS[0].map(|[x, _, z]| [x, base, z]),
                [UV[3], UV[2], UV[1], UV[0]],
                false,
            );
        }

        for (dir, a, b) in [(2, 1, 0), (3, 3, 2), (4, 0, 3), (5, 2, 1)] {
            if hidden[dir] {
                continue;
            }
            let neighbor = self.entry(near[dir]).state;
            let bottom = base.max(f32::from(host.cover[dir].max(neighbor.cover[dir ^ 1])) / 16.);
            let (ha, hb) = (heights[a].max(bottom), heights[b].max(bottom));
            if ha.max(hb) <= bottom {
                continue;
            }
            let mut positions = CORNERS[dir];
            for (p, h) in positions.iter_mut().zip([ha, hb, bottom, bottom]) {
                p[1] = h;
                p[if dir <= 3 { 2 } else { 0 }] = if dir & 1 == 0 { INSET } else { 1. - INSET };
            }
            let overlay = fluid.overlay_texture.filter(|_| neighbor.water_overlay);
            let uv = std::array::from_fn(|i| {
                [
                    if i == 0 || i == 3 { 8. } else { 0. },
                    (1. - positions[i][1]) * 8.,
                ]
            });
            face(
                dir,
                overlay.or(fluid.flow_texture).unwrap_or(fluid.texture),
                positions,
                uv,
                overlay.is_none(),
            );
        }
    }
}

fn corners(h: [f32; 9]) -> [f32; 4] {
    // Source cells carry ten times the weight. Non-solid empty neighbors
    // pull a surface down, solid cells are excluded, a full column wins.
    // Only look diagonally across an edge if it also touches the fluid.
    [(1, 3, 0), (1, 5, 2), (7, 5, 8), (7, 3, 6)].map(|(x, z, diagonal)| {
        let diag = if h[x] > 0. || h[z] > 0. {
            h[diagonal]
        } else {
            -1.
        };
        let (mut sum, mut weight) = (0., 0.);
        for height in [diag, h[4], h[x], h[z]] {
            if height == 1. {
                return 1.;
            }
            if height >= 0. {
                let w = if height >= 0.8 { 10. } else { 1. };
                sum += height * w;
                weight += w;
            }
        }
        sum / weight
    })
}

fn flow_uv(dx: f32, dz: f32) -> [[f32; 2]; 4] {
    // sin/cos of the nonzero flow direction rotated by -90 degrees.
    let inv = (dx * dx + dz * dz).sqrt().recip();
    let (s, c) = (-dx * inv, dz * inv);
    [
        [-c - s, -c + s],
        [c - s, -c - s],
        [c + s, c - s],
        [-c + s, c + s],
    ]
    .map(|uv| uv.map(|t| 8. + 4. * t))
}

#[cfg(test)]
mod tests;
