//! BlockModelLighter uses two planes. The four corner samples lie in the
//! block or on its neighbor, and light permeability is tested one step
//! further out. A cull direction does not select the smooth-lighting plane.
use super::{Neighborhood, geometry::AXES};
use crate::{model::Quad, scene::State};

// Flatten the 18³ neighborhood in X, Z, Y order.
pub(super) const DELTA: [isize; 6] = [-324, 324, -18, 18, -1, 1];
const STEP: [isize; 3] = [1, 324, 18];

// Sides are ordered -u,+u,-v,+v in AXES coordinates. When a diagonal
// is blocked, the client reuses the first side of its AdjacencyInfo.
const FIRST_SIDE: [usize; 6] = [0, 1, 3, 0, 3, 2];
// BlockModelLighter's addition order in the same coordinates. At fractional
// vertices a different order can move AO just below a byte boundary.
const CORNER_ORDER: [[usize; 4]; 6] = [
    [2, 0, 1, 3],
    [3, 1, 0, 2],
    [2, 3, 1, 0],
    [2, 0, 1, 3],
    [3, 2, 0, 1],
    [1, 0, 2, 3],
];

#[derive(Clone, Copy)]
pub(super) struct Point {
    pub solid: bool,
    pub sky: u8,
    pub block: u8,
    blocked: bool,
    shade: f32,
}

impl Point {
    /// Per-palette lower bounds. Only the two light nibbles vary per cell.
    pub(super) fn base(state: &State, solid: bool) -> Self {
        let info = state.lighting;
        Self {
            solid,
            blocked: !info.light_permeable,
            shade: info.shade,
            sky: if info.emissive { 15 } else { 0 },
            block: if info.emissive { 15 } else { state.emit },
        }
    }

    #[inline]
    fn light(self) -> u16 {
        u16::from_be_bytes([self.sky, self.block])
    }

    // A bright center fills missing sky, but replaces block light only
    // if the entire sample is dark (LightCoordsUtil.smoothBlend).
    #[inline]
    fn smooth_light(self, fill: u16) -> u16 {
        if self.sky != 0 {
            self.light()
        } else if self.block == 0 {
            fill
        } else {
            (fill & 0xff00) | u16::from(self.block)
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Shading {
    pub rgb: [u8; 3],
    pub sky: u8,
    pub block: u8,
}

impl Shading {
    pub(super) fn flat(tint: [f32; 3], brightness: u8, point: Point) -> Self {
        Self {
            rgb: tint.map(|c| (c * f32::from(brightness)) as u8),
            sky: point.sky * 17,
            block: point.block * 17,
        }
    }
}

#[derive(Clone, Copy)]
struct Corner {
    shade: f32,
    // LightCoordsUtil keeps 4 fractional bits per channel until the
    // weighted light is packed. The GPU receives normalized bytes.
    sky: u8,
    block: u8,
}

impl Corner {
    #[inline]
    fn weighted(corners: &[Self; 4], face: usize, u: f32, v: f32) -> Self {
        // Exact unit corners cover all cube faces and most vertices on partial
        // faces. Do not quantize the midpoints of stairs to either endpoint.
        if (u == 0. || u == 1.) && (v == 0. || v == 1.) {
            return corners[u as usize + 2 * v as usize];
        }
        let weights = [(1. - u) * (1. - v), u * (1. - v), (1. - u) * v, u * v];
        let [a, b, c, d] = CORNER_ORDER[face];
        let mix = |x: [f32; 4]| {
            x[a] * weights[a] + x[b] * weights[b] + x[c] * weights[c] + x[d] * weights[d]
        };
        Self {
            shade: mix(corners.map(|p| p.shade)),
            sky: mix(corners.map(|p| f32::from(p.sky))) as u8,
            block: mix(corners.map(|p| f32::from(p.block))) as u8,
        }
    }

    #[inline]
    fn pack(self, tint: [f32; 3], directional: f32, emission: u8) -> Shading {
        // The client quantizes AO first, then scales the vertex brightness.
        let ao = (self.shade * 255.) as u8;
        let brightness = (f32::from(ao) * directional) as u8;
        let channel = |smooth: u8| {
            let smooth = if emission == 0 {
                smooth
            } else {
                (smooth >> 4).max(emission) << 4
            };
            ((u16::from(smooth) * 17 + 8) / 16).min(255) as u8
        };
        Shading {
            rgb: tint.map(|c| (c * f32::from(brightness)) as u8),
            sky: channel(self.sky),
            block: channel(self.block),
        }
    }
}

impl Neighborhood<'_> {
    /// At a section boundary only the permeability query can leave the
    /// neighborhood. For a streamed column the side strips include diagonals.
    fn outer_blocked(&self, mut world: [i32; 3], face: usize) -> [bool; 4] {
        let [n, u, v] = AXES[face];
        world[n] += if face & 1 == 0 { -2 } else { 2 };
        [(u, -1), (u, 1), (v, -1), (v, 1)].map(|(axis, offset)| {
            let mut p = world;
            p[axis] += offset;
            if !self.scene.ao_edges.is_empty() && n != 1 {
                let [x, y, z] = std::array::from_fn(|i| p[i] - self.scene.origin[i]);
                let along = if n == 0 { z } else { x };
                self.scene.ao_edges[y as usize][face - 2][along as usize]
            } else {
                !self.scene.states[self.scene.block(p)]
                    .lighting
                    .light_permeable
            }
        })
    }

    fn corners(&self, cell: usize, world: [i32; 3], face: usize, exterior: bool) -> [Corner; 4] {
        let [n, u, v] = AXES[face];
        let normal = DELTA[face];
        let neighbor = cell.wrapping_add_signed(normal);
        let base = if exterior { neighbor } else { cell };
        let mut center = self.points[base];
        if !exterior && !self.entry(neighbor).state.lighting.solid_render {
            center.sky = self.points[neighbor].sky;
            center.block = self.points[neighbor].block;
        }
        let offsets = [-STEP[u], STEP[u], -STEP[v], STEP[v]];
        let sides = offsets.map(|d| self.points[base.wrapping_add_signed(d)]);
        let light = center.light();
        let fill = if center.sky > 2 || center.block > 2 {
            light
        } else {
            0
        };
        let side_light = sides.map(|p| p.smooth_light(fill));
        let blocked = if exterior && world[n] - self.origin[n] == 15 * (face & 1) as i32 {
            self.outer_blocked(world, face)
        } else {
            let next = base.wrapping_add_signed(normal);
            offsets.map(|d| self.points[next.wrapping_add_signed(d)].blocked)
        };
        std::array::from_fn(|i| {
            let a = i & 1;
            let b = 2 + (i >> 1);
            let diagonal = if blocked[a] && blocked[b] {
                sides[FIRST_SIDE[face]]
            } else {
                self.points[base.wrapping_add_signed(offsets[a] + offsets[b])]
            };
            // Each channel is at most 4 samples × 15 × 4 = 240. The
            // packed sum cannot carry from block into sky. Keep fractional
            // light as bytes unless a partial face needs interpolation.
            let sum = light + side_light[a] + side_light[b] + diagonal.smooth_light(fill);
            let [sky, block] = (sum * 4).to_be_bytes();
            Corner {
                shade: (sides[a].shade + sides[b].shade + diagonal.shade + center.shade) * 0.25,
                sky,
                block,
            }
        })
    }

    pub(super) fn shading(
        &self,
        q: &Quad,
        cell: usize,
        world: [i32; 3],
        tint: [f32; 3],
        smooth: bool,
    ) -> [Shading; 4] {
        let dir = q.shade_direction.map_or(q.face, usize::from);
        let shade = if q.shade {
            self.scene.cardinal.by_face(dir)
        } else {
            1.
        };
        let state = self.entry(cell).state;
        let [n, u, v] = AXES[q.face];
        let plane = q.positions[0][n];
        let exterior = (state.lighting.collision_full
            || if q.face & 1 == 0 {
                plane < 1e-4
            } else {
                plane > 0.9999
            })
            && q.positions[1..].iter().all(|p| p[n] == plane);
        if !smooth || !q.ao || state.emit != 0 {
            // Pre-culled flat quads use the light on their culling side.
            // A free inset surface is lit from the host cell itself.
            let side = q.cull.or_else(|| exterior.then_some(q.face));
            let mut p = self.points[cell];
            if let Some(dir) = side
                && !state.lighting.emissive
            {
                // Flat quads use their own state with the adjacent position.
                // A neighbor's emissiveRendering flag only applies to its
                // own geometry and to samples for smooth lighting.
                let mut adjacent = world;
                adjacent[AXES[dir][0]] += if dir & 1 == 0 { -1 } else { 1 };
                [p.sky, p.block] = self.scene.light(adjacent);
            }
            p.block = p.block.max(state.emit).max(q.light_emission);
            p.sky = p.sky.max(q.light_emission);
            return [Shading::flat(tint, (shade * 255.) as u8, p); 4];
        }
        let corners = self.corners(cell, world, q.face, exterior);
        q.positions.map(|p| {
            Corner::weighted(&corners, q.face, p[u].clamp(0., 1.), p[v].clamp(0., 1.)).pack(
                tint,
                shade,
                q.light_emission,
            )
        })
    }
}

#[cfg(test)]
mod tests;
