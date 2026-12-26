//! Rust port of packages/render/src/mesher/full.ts for baked palette models.
//! All world queries and texture metadata come from the active scene.
mod fluid;
mod geometry;
mod light;
mod output;
mod visibility;

use crate::model::{Quad, Variant};
use crate::scene::{Fluid, Layer, Scene, State};
use crate::world::SectionMesh;
use geometry::{SHADE, covers, cube_face, exterior};
use light::{DELTA, Point, Shading};
use output::{Greedy, Surface, normalize_uv};

const WHITE: [f32; 3] = [1.; 3];
const HALO: usize = 18 * 18 * 18;

fn hash3([x, y, z]: [i32; 3]) -> u32 {
    let h = (x as u32).wrapping_mul(3129871) ^ (z as u32).wrapping_mul(116129781) ^ y as u32;
    h.wrapping_mul(h.wrapping_mul(42317861))
        .wrapping_add(h.wrapping_mul(11))
        >> 16
}

fn choose(variants: &[Variant], p: [i32; 3]) -> usize {
    if variants.len() < 2 {
        return 0;
    }
    let total = variants.iter().map(|v| u64::from(v.weight)).sum::<u64>();
    let mut roll = u64::from(hash3(p)) % total.max(1);
    for (i, v) in variants.iter().enumerate() {
        if roll < u64::from(v.weight) {
            return i;
        }
        roll -= u64::from(v.weight);
    }
    0
}

fn fluid_level(state: &State) -> u8 {
    ["level", "fluid_level", "metadata"]
        .into_iter()
        .find_map(|key| {
            let value = state.properties.get(key)?;
            value
                .as_f64()
                .or_else(|| value.as_str()?.parse::<f64>().ok())
        })
        .unwrap_or(0.)
        .clamp(0., 15.) as u8
}

/// A state can occlude when its six faces are opaque, even with overlays.
/// Merging requires exactly six canonical, static faces with no tint.
struct Entry<'a> {
    id: usize,
    state: &'a State,
    solid: bool,
    level: u8,
    cubes: Vec<Option<[u8; 6]>>,
}

impl<'a> Entry<'a> {
    fn new(scene: &'a Scene, id: usize) -> Self {
        let state = &scene.states[id];
        let mut solid = false;
        let mut cubes = Vec::new();
        if id != 0 && state.occludes {
            for (vi, variant) in state.variants.iter().enumerate() {
                let mut mask = 0;
                let mut order = [0; 6];
                let mut simple = variant.quads.len() == 6
                    && state.layer == Layer::Opaque
                    && !state.tinted
                    && !state.waterlogged;
                for (qi, q) in variant.quads.iter().enumerate() {
                    let tex = &scene.textures[q.texture as usize];
                    if !tex.alpha && cube_face(q) {
                        mask |= 1 << q.face;
                        order[q.face] = qi as u8;
                        simple &= !tex.animated && q.tint < 0;
                    }
                }
                // Visibility and AO use the zero-seed model, matching the
                // section view cache. Rendered faces use the position seed.
                if vi == 0 {
                    solid = mask == 63;
                }
                cubes.push((simple && mask == 63).then_some(order));
            }
        }
        Self {
            id,
            state,
            solid,
            level: fluid_level(state),
            cubes,
        }
    }
}

struct Neighborhood<'a> {
    scene: &'a Scene,
    origin: [i32; 3],
    palette: Vec<Entry<'a>>,
    cells: Vec<u16>,
    points: Vec<Point>,
}

impl<'a> Neighborhood<'a> {
    fn new(scene: &'a Scene, origin: [i32; 3]) -> Self {
        let mut remap = vec![u16::MAX; scene.states.len()];
        let mut palette = Vec::new();
        let mut cells = Vec::with_capacity(HALO);
        let mut points = Vec::with_capacity(HALO);
        for y in -1..=16 {
            for z in -1..=16 {
                for x in -1..=16 {
                    let p = [origin[0] + x, origin[1] + y, origin[2] + z];
                    let id = scene.block(p);
                    if remap[id] == u16::MAX {
                        // A local palette has at most 18³ distinct states.
                        remap[id] = palette.len() as u16;
                        palette.push(Entry::new(scene, id));
                    }
                    let key = remap[id];
                    let [sky, block] = scene.light(p);
                    cells.push(key);
                    points.push(Point {
                        sky,
                        block,
                        solid: palette[key as usize].solid,
                    });
                }
            }
        }
        Self {
            scene,
            origin,
            palette,
            cells,
            points,
        }
    }

    fn entry(&self, cell: usize) -> &Entry<'a> {
        &self.palette[self.cells[cell] as usize]
    }

    fn hidden(&self, q: &Quad, state: &State, cell: usize, world: [i32; 3], full: bool) -> bool {
        let Some(dir) = q.cull else {
            return false;
        };
        let near = cell.wrapping_add_signed(DELTA[dir]);
        if full || self.points[near].solid {
            return self.points[near].solid;
        }
        let neighbor = self.entry(near);
        let same = state.cull_same && state.name == neighbor.state.name;
        if neighbor.id == 0
            || (neighbor.state.layer == Layer::Translucent && !same)
            || (same && exterior(q) != Some(dir))
        {
            return false;
        }
        let mut p = world;
        p[geometry::AXES[dir][0]] += if dir & 1 == 0 { -1 } else { 1 };
        let variants = &neighbor.state.variants;
        variants.get(choose(variants, p)).is_some_and(|v| {
            v.quads.iter().any(|candidate| {
                (same || !self.scene.textures[candidate.texture as usize].alpha)
                    && covers(candidate, q, dir)
            })
        })
    }

    fn sample(&self, cell: usize, texture: u32) -> fluid::Sample {
        let is_same = |index| {
            let state = self.entry(index).state;
            state.fluid.as_ref().is_some_and(|f| f.texture == texture)
                || (state.waterlogged
                    && self
                        .scene
                        .water
                        .as_ref()
                        .is_some_and(|f| f.texture == texture))
        };
        fluid::Sample {
            same: is_same(cell),
            solid: self.points[cell].solid,
            level: self.entry(cell).level,
            above_same: is_same(cell + 324),
            above_solid: self.points[cell + 324].solid,
        }
    }

    fn emit_fluid(
        &self,
        out: &mut SectionMesh,
        cell: usize,
        local: [f32; 3],
        world: [i32; 3],
        fluid: &Fluid,
    ) {
        let samples =
            std::array::from_fn(|j| self.sample(cell - 19 + j / 3 * 18 + j % 3, fluid.texture));
        let below = self.sample(cell - 324, fluid.texture);
        let tint = self.scene.fluid_tint(fluid, world);
        fluid::emit(&samples, below, fluid.texture, fluid.flow_texture, |face| {
            Surface {
                layer: fluid.layer,
                texture: face.texture,
                positions: face.positions,
                uv: normalize_uv(face.uvs, [16.; 2]),
                shading: [Shading::flat(tint, SHADE[face.dir], self.points[cell]); 4],
                tiled: false,
            }
            .append(out, local);
        });
    }

    fn shading(
        &self,
        q: &Quad,
        cell: usize,
        world: [i32; 3],
        tint: [f32; 3],
        smooth: bool,
    ) -> [Shading; 4] {
        light::quad(&self.points, cell, q, tint, smooth, |offset| {
            let p = std::array::from_fn(|i| world[i] + offset[i]);
            let [sky, block] = self.scene.light(p);
            Point {
                sky,
                block,
                solid: self.scene.states[self.scene.block(p)].occludes,
            }
        })
    }

    fn emit_block(&self, out: &mut SectionMesh, greedy: &mut Greedy, cell: usize, xyz: [usize; 3]) {
        let entry = self.entry(cell);
        if entry.id == 0 {
            return;
        }
        let world = std::array::from_fn(|i| self.origin[i] + xyz[i] as i32);
        let local = xyz.map(|c| c as f32);
        let state = entry.state;
        if let Some(fluid) = &state.fluid {
            self.emit_fluid(out, cell, local, world, fluid);
            return;
        }
        if state.waterlogged
            && let Some(water) = &self.scene.water
        {
            self.emit_fluid(out, cell, local, world, water);
        }
        let full = entry.solid && !state.waterlogged;
        if full
            && DELTA
                .iter()
                .all(|&d| self.points[cell.wrapping_add_signed(d)].solid)
        {
            return;
        }
        let variant = choose(&state.variants, world);
        let Some(model) = state.variants.get(variant) else {
            return;
        };
        let order = entry.cubes.get(variant).copied().flatten();
        for i in 0..model.quads.len() {
            let q = &model.quads[order.map_or(i, |faces| faces[i] as usize)];
            if self.hidden(q, state, cell, world, full) {
                continue;
            }
            let tint = if q.tint >= 0 {
                self.scene.tint(entry.id, world)
            } else {
                WHITE
            };
            let shading = self.shading(q, cell, world, tint, true);
            if order.is_some() && shading == [shading[0]; 4] {
                greedy.add(q.face, xyz, q.texture, shading[0]);
                continue;
            }
            let layer =
                if state.layer == Layer::Opaque && self.scene.textures[q.texture as usize].alpha {
                    Layer::Cutout
                } else {
                    state.layer
                };
            Surface {
                layer,
                texture: q.texture,
                positions: q.positions,
                uv: normalize_uv(q.uvs, q.uv_scale),
                shading,
                tiled: false,
            }
            .append(out, local);
        }
    }

    fn instances(&self, out: &mut SectionMesh) {
        for instance in &self.scene.instances {
            let local = std::array::from_fn(|i| instance.position[i] - self.origin[i] as f32);
            if !local.iter().all(|v| (0.0..16.0).contains(v)) {
                continue;
            }
            let world = instance.position.map(|n| n.floor() as i32);
            if instance
                .block
                .is_some_and(|id| self.scene.block(world) != id)
            {
                continue;
            }
            let cell = halo_index(local.map(|n| n as usize));
            for q in &instance.quads {
                // The scene loader positions each model and clears block
                // culling. Independent instances always use flat lighting.
                Surface {
                    layer: instance.layer,
                    texture: q.texture,
                    positions: q.positions,
                    uv: normalize_uv(q.uvs, q.uv_scale),
                    shading: self.shading(q, cell, world, WHITE, false),
                    tiled: false,
                }
                .append(out, local);
            }
        }
    }
}

fn halo_index([x, y, z]: [usize; 3]) -> usize {
    (y + 1) * 324 + (z + 1) * 18 + x + 1
}

/// Build exactly one 16³ section, with an additional cell of neighbor data on
/// every side. The origin denotes the first block, in world coordinates.
pub fn mesh(scene: &Scene, origin: [i32; 3]) -> SectionMesh {
    mesh_layers(scene, origin, false).0
}

pub const VISIBILITY_ALL: u64 = visibility::ALL;

/// Map viewers can independently limit the draw distance of registered objects.
pub fn mesh_layers(
    scene: &Scene,
    origin: [i32; 3],
    split_instances: bool,
) -> (SectionMesh, SectionMesh) {
    let view = Neighborhood::new(scene, origin);
    let mut out = SectionMesh::default();
    let mut solid = [false; 4096];
    let mut greedy = Greedy::new();
    for (index, occupied) in solid.iter_mut().enumerate() {
        let xyz = [index & 15, index >> 8, (index >> 4) & 15];
        let cell = halo_index(xyz);
        *occupied = view.points[cell].solid;
        view.emit_block(&mut out, &mut greedy, cell, xyz);
    }
    greedy.flush(&mut out);
    let mut objects = SectionMesh::default();
    view.instances(if split_instances {
        &mut objects
    } else {
        &mut out
    });
    out.visibility = visibility::mask(solid);
    (out, objects)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weighted_choice_matches_js_at_negative_coordinates() {
        assert_eq!(hash3([-26, 34, -2]), 37993);
        assert_eq!(hash3([12, 14, 15]), 32553);
        assert_eq!(hash3([-1, -1, -1]), 20210);
        let variants = [1, 3].map(|weight| Variant {
            weight,
            quads: Vec::new(),
        });
        assert_eq!(choose(&variants, [-26, 34, -2]), 1);
        assert_eq!(choose(&variants, [0, 0, 0]), 0);
    }

    #[test]
    fn same_glass_across_sections_culls_only_the_shared_face() {
        let mut scene = crate::sample::world();
        for cell in &mut scene.cells {
            cell.state = 0;
        }
        scene.set(&[[15, 5, 5, 2], [16, 5, 5, 2]]).unwrap();
        for x in [0, 16] {
            let section = mesh(&scene, [x, 0, 0]);
            assert_eq!(section.glass.index_count(), 5 * 6);
            assert_eq!(section.visibility, visibility::ALL);
        }
        scene.states[2].cull_same = false;
        assert_eq!(mesh(&scene, [0; 3]).glass.index_count(), 6 * 6);
    }

    #[test]
    fn waterlogged_model_and_bound_instance_disappear_together_after_edit() {
        use crate::atlas::Atlas;
        use serde_json::json;
        let doc = json!({
            "origin":[-16,0,0], "size":[16,16,16],
            "camera":{"eye":[0,2,5],"target":[0,0,0]},
            "biomes":[{"grass":[1,0,0],"foliage":[1,1,1],"water":[0,0,1]}],
            "palette":[{"name":"minecraft:air"},
                       {"name":"test:half","properties":{"waterlogged":"true","facing":"north"}}],
            "atlas":{"test:pixel":{"u0":0,"v0":0,"u1":1,"v1":1}},
            "textureHasAlpha":{"test:pixel":true},
            "blockInfo":{
                "test:half":{"layer":"opaque","tint":"grass","occludes":true},
                "minecraft:water":{"fluid":{"texture":"test:pixel","tint":"water"}}
            },
            "bundle":{
                "blockstates":{"test:half":{"variants":{"":{"model":"test:surface"}}}},
                "models":{"test:surface":{"elements":[{
                    "from":[0,0,0],"to":[16,8,16],
                    "faces":{"up":{"texture":"test:pixel","tintindex":0}}
                }]}},
                "renderers":{"blockEntities":{"test:fixture":{
                    "model":"test:unused","variants":{"facing=north":{
                        "model":"test:surface","layer":"cutout","offset":[0,0.25,0]
                    }}
                }}}
            },
            "blockEntities":[{"id":"test:fixture","position":[-8,8,8],"data":{"facing":"south"}}]
        });
        let atlas = Atlas {
            width: 1,
            height: 1,
            pixels: vec![255; 4],
            table: Vec::new(),
        };
        let mut bytes = [0, 0, 0, 0x73].repeat(4096);
        bytes[4 * (8 * 256 + 8 * 16 + 8)] = 1;
        let mut scene = Scene::build(&doc, &bytes, atlas, crate::light::Lighting::Stored).unwrap();
        let section = mesh(&scene, scene.origin);
        assert_eq!(section.visibility, visibility::ALL);
        assert_eq!(section.glass.index_count(), 36);
        assert_eq!(section.glass.vertices[0].color, [0, 0, 255, 255]);
        assert_eq!(section.opaque.index_count(), 12);
        assert_eq!(section.opaque.vertices[0].flags, [0, 1]);
        assert_eq!(section.opaque.vertices[0].color, [255, 0, 0, 255]);
        assert_eq!(section.opaque.vertices[0].light, [119, 51]);
        assert!(
            (f32::from(section.opaque.vertices[4].position[1]) * 18. / 65535. - 1. - 8.75).abs()
                < 0.001
        );
        scene.set(&[[-8, 8, 8, 0]]).unwrap();
        let section = mesh(&scene, scene.origin);
        assert!(section.opaque.vertices.is_empty() && section.glass.vertices.is_empty());
    }
}
