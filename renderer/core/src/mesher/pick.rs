//! CPU picking for a dense preview scene. Keep the unmerged, unclipped
//! ownership of each rendered quad, including geometry outside the host cell.
//! Use the same vertex packing as the GPU. Rasterization rules can still
//! differ slightly at triangle edges and texel boundaries.
use super::{Layer, Neighborhood, Scene, Surface, SurfaceSink};
use crate::{atlas::Atlas, camera::Ray};
use glam::{DVec3, Vec2, Vec3};
use std::collections::HashMap;

#[derive(Clone, Debug)]
pub struct Hit {
    /// None for an independent entity. A block entity reports its host.
    pub at: Option<[i32; 3]>,
    pub point: [f64; 3],
    pub normal: [f64; 3],
    /// Whether this face goes through the translucent render pass.
    pub transparent: bool,
}

/// Reuse for all samples of a frame. Sections are built only when a ray
/// reaches them. The shared scene borrow prevents edits to the cached view.
pub struct Picker<'a> {
    scene: &'a Scene,
    tick: u32,
    sections: HashMap<[i32; 3], Box<[Group]>>,
}

impl<'a> Picker<'a> {
    pub fn new(scene: &'a Scene, tick: u32) -> Self {
        Self {
            scene,
            tick,
            sections: HashMap::new(),
        }
    }

    /// Front-facing, alpha-tested intersections, nearest first. Each owner
    /// occurs once. A limit above one can look past opaque faces, but cannot
    /// recover internal faces removed by the mesher.
    pub fn hits(&mut self, ray: &Ray, limit: usize) -> Vec<Hit> {
        self.trace(ray, limit, false)
    }

    /// Ignore the translucent pass before grouping by owner. A waterlogged
    /// stair can have both a water surface and a solid step in one cell.
    pub fn opaque(&mut self, ray: &Ray) -> Option<Hit> {
        self.trace(ray, 1, true).pop()
    }

    fn trace(&mut self, ray: &Ray, limit: usize, opaque_only: bool) -> Vec<Hit> {
        if limit == 0 || ray.min > ray.max {
            return Vec::new();
        }
        let mut query = Query {
            origin: ray.origin.into(),
            direction: ray.direction.into(),
            min: ray.min,
            max: ray.max,
            limit,
            opaque_only,
            found: Vec::new(),
        };
        let lo = self.scene.origin;
        let hi = std::array::from_fn(|i| lo[i] + self.scene.size[i] as i32);
        self.visit(&mut query, lo, hi);
        query.found.into_iter().map(|(_, hit)| hit).collect()
    }

    // Bisect the longest axis, visiting the closer half first so the current
    // kth intersection cuts off distant sections. The renderer packs position
    // in [-1,17] per section, so even the child bounds must overlap.
    fn visit(&mut self, query: &mut Query, lo: [i32; 3], hi: [i32; 3]) {
        let origin = DVec3::from(lo.map(f64::from));
        if !query.crosses(origin - 1., DVec3::from(hi.map(f64::from)) + 1.) {
            return;
        }
        let axis = (0..3).max_by_key(|&i| hi[i] - lo[i]).unwrap();
        if hi[axis] - lo[axis] > 16 {
            let split = lo[axis] + ((hi[axis] - lo[axis]) / 32).max(1) * 16;
            let mut left_end = hi;
            let mut right_start = lo;
            left_end[axis] = split;
            right_start[axis] = split;
            let mut children = [(lo, left_end), (right_start, hi)];
            if query.direction[axis] < 0. {
                children.reverse();
            }
            for (a, b) in children {
                self.visit(query, a, b);
            }
            return;
        }
        let groups = self.sections.entry(lo).or_insert_with(|| {
            let view = Neighborhood::new(self.scene, lo);
            let mut builder = Builder {
                atlas: &self.scene.atlas,
                tick: self.tick,
                groups: std::array::from_fn(|_| Group::default()),
            };
            view.blocks(&mut builder, None);
            view.instances(&mut builder);
            builder
                .groups
                .into_iter()
                .filter(|g| !g.faces.is_empty())
                .collect()
        });
        for group in groups.iter() {
            if query.crosses(origin + group.lo.as_dvec3(), origin + group.hi.as_dvec3()) {
                for face in &group.faces {
                    if !query.opaque_only || face.layer != Layer::Translucent {
                        query.test(face, origin, &self.scene.atlas);
                    }
                }
            }
        }
    }
}

// Bucket source cells in 4³ groups, but test each group's actual geometry
// bounds. A staircase, fluid or entity is not a full block.
struct Group {
    lo: Vec3,
    hi: Vec3,
    faces: Vec<Face>,
}

impl Default for Group {
    fn default() -> Self {
        Self {
            lo: Vec3::INFINITY,
            hi: Vec3::NEG_INFINITY,
            faces: Vec::new(),
        }
    }
}

struct Face {
    at: Option<[i32; 3]>,
    positions: [Vec3; 4],
    uv: [Vec2; 4],
    layer: Layer,
}

struct Builder<'a> {
    atlas: &'a Atlas,
    tick: u32,
    groups: [Group; 64],
}

impl SurfaceSink for Builder<'_> {
    fn emit(&mut self, surface: Surface, local: [f32; 3], at: Option<[i32; 3]>) {
        debug_assert!(!surface.tiled);
        let [x, y, z] = local.map(|c| c as usize / 4);
        let group = &mut self.groups[x + 4 * z + 16 * y];
        let positions = surface.positions.map(|p| {
            // world_position in scene.wgsl. Sub-voxel rounding is significant
            // even at short distances when viewing a slab almost edge-on.
            let v = Vec3::from(std::array::from_fn(|i| {
                f32::from(super::output::pack_position(local[i] + p[i])) / 65535. * 18. - 1.
            }));
            group.lo = group.lo.min(v);
            group.hi = group.hi.max(v);
            v
        });
        // Mirror sprite_at in gpu/src/scene.wgsl. It quantizes each vertex's
        // mapped UV before interpolation, including static sprites.
        let [start, count, ..] = self.atlas.table[surface.texture as usize];
        let [u0, v0, u1, v1] =
            self.atlas.table[start as usize + (self.tick % count as u32) as usize];
        let uv = surface.uv.map(|p| {
            let mapped = Vec2::new(u0, v0) + Vec2::from(p) * Vec2::new(u1 - u0, v1 - v0);
            (mapped * 65535. + 0.5).floor() / 65535.
        });
        group.faces.push(Face {
            at,
            positions,
            uv,
            layer: surface.layer,
        });
    }
}

struct Query {
    origin: DVec3,
    direction: DVec3,
    min: f64,
    max: f64,
    limit: usize,
    opaque_only: bool,
    found: Vec<(f64, Hit)>,
}

impl Query {
    fn crosses(&self, lo: DVec3, hi: DVec3) -> bool {
        let (mut near, mut far) = (self.min, self.max);
        for i in 0..3 {
            let d = self.direction[i];
            if d == 0. {
                if self.origin[i] < lo[i] || self.origin[i] > hi[i] {
                    return false;
                }
                continue;
            }
            let a = (lo[i] - self.origin[i]) / d;
            let b = (hi[i] - self.origin[i]) / d;
            near = near.max(a.min(b));
            far = far.min(a.max(b));
            if near > far {
                return false;
            }
        }
        true
    }

    fn test(&mut self, face: &Face, origin: DVec3, atlas: &Atlas) {
        // Same winding and diagonal as the shared GPU index buffer. Cull
        // backfaces; a non-planar fluid surface needs both triangle tests.
        let [a, b, c, d] = face.positions.map(|v| v.as_dvec3());
        let offset = (self.origin - origin) - a;
        for (edge1, edge2, i, j) in [(c - a, b - a, 2, 1), (d - a, c - a, 3, 2)] {
            let h = self.direction.cross(edge2);
            let det = edge1.dot(h);
            if det <= 1e-12 {
                continue;
            }
            let u = offset.dot(h) / det;
            // Neighboring triangles can independently round a shared edge
            // outward. Keep the seam closed for center rays on diagonals.
            const EPS: f64 = 1e-9;
            if !(-EPS..=1. + EPS).contains(&u) {
                continue;
            }
            let q = offset.cross(edge1);
            let v = self.direction.dot(q) / det;
            if v < -EPS || u + v > 1. + EPS {
                continue;
            }
            let t = edge2.dot(q) / det;
            if t < self.min || t > self.max {
                continue;
            }
            let uv =
                face.uv[0] * (1. - u - v) as f32 + face.uv[i] * u as f32 + face.uv[j] * v as f32;
            let x = ((uv.x * atlas.width as f32) as u32).min(atlas.width - 1);
            let y = ((uv.y * atlas.height as f32) as u32).min(atlas.height - 1);
            let alpha = atlas.pixels[((x + y * atlas.width) * 4 + 3) as usize];
            let threshold = match face.layer {
                Layer::Opaque => 0,
                Layer::Cutout => 127,
                Layer::Translucent => 2,
            };
            if alpha > threshold {
                self.record(
                    t,
                    Hit {
                        at: face.at,
                        point: (self.origin + t * self.direction).into(),
                        normal: edge1.cross(edge2).normalize().into(),
                        transparent: face.layer == Layer::Translucent,
                    },
                );
            }
        }
    }

    fn record(&mut self, t: f64, hit: Hit) {
        if let Some(i) = self.found.iter().position(|(_, h)| h.at == hit.at) {
            if self.found[i].0 <= t {
                return;
            }
            self.found.remove(i);
        }
        let i = self.found.partition_point(|(distance, _)| *distance <= t);
        self.found.insert(i, (t, hit));
        self.found.truncate(self.limit);
        if self.found.len() == self.limit {
            self.max = self.found[self.limit - 1].0;
        }
    }
}

#[cfg(test)]
mod tests;
