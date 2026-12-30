//! Resolve the seed-zero upward model face and texture average once per
//! state. At mesh time only the biome-dependent multiplier remains.
use super::shape::{self, Shape, local};
use crate::{
    scene::{Layer, Scene, State},
    top_map::Approach,
};
use serde_json::Value;
use std::collections::HashMap;

type Rgb = [f64; 3];
type Rgba = [f64; 4];
fn rgb([r, g, b, _]: Rgba) -> Rgb {
    [r, g, b]
}
const WHITE: Rgb = [1.; 3];

#[derive(Clone, Copy)]
enum Tint {
    None,
    State,
    Fluid,
    Grass,
    Foliage,
}

#[derive(Clone, Copy)]
struct Paint(Rgb, Tint);

fn multiply(base: Rgb, tint: Rgb) -> Rgb {
    std::array::from_fn(|i| base[i] * tint[i])
}

impl Paint {
    fn resolve(self, scene: &Scene, id: usize, p: [i32; 3]) -> Rgb {
        let tint = match self.1 {
            Tint::None => return self.0,
            Tint::State => scene.tint(id, p),
            Tint::Fluid => scene.fluid_tint(scene.states[id].fluid.as_ref().unwrap(), p),
            Tint::Grass => scene.grass_tint(p),
            Tint::Foliage => scene.foliage_tint(p),
        };
        // Restore normalized byte colors to JS precision before averaging.
        multiply(
            self.0,
            tint.map(|v| {
                let normalized = (f64::from(v) * 255.).round() / 255.;
                if normalized as f32 == v {
                    normalized
                } else {
                    f64::from(v)
                }
            }),
        )
    }
}

fn hash_color(name: &str) -> Rgb {
    let hash = name.encode_utf16().fold(0x811c9dc5_u32, |h, c| {
        (h ^ u32::from(c)).wrapping_mul(0x01000193)
    });
    [0, 8, 16].map(|shift| 0.35 + f64::from((hash >> shift) & 255_u32) / 255. * 0.45)
}

// The CLI's makeColorOf fallback has no biome or state properties.
fn hash_tint(info: &Value) -> Rgb {
    if let Some(fixed) = info["fixedTint"].as_u64() {
        return [16, 8, 0].map(|shift| ((fixed >> shift) & 255_u64) as f64 / 255.);
    }
    match info["tint"].as_str() {
        Some("grass") => [0.48, 0.68, 0.29],
        Some("foliage") => [0.36, 0.58, 0.25],
        Some("water") => [0.25, 0.42, 0.95],
        Some("redstone") => [0.3, 0., 0.],
        Some("stem") => [0., 1., 0.],
        Some("attachedStem") => [224. / 255., 199. / 255., 28. / 255.],
        _ => WHITE,
    }
}

struct Metadata {
    explicit_tint: bool,
    hash: Rgb,
}

struct Profile {
    lod: Paint,
    surface: Paint,
    alpha: [Option<f64>; 2],
    air: bool,
    blend: Option<Box<Blend>>,
}

/// Only hosts that contribute geometry share a face with a liquid. The
/// weights are normalized so Top Map can composite this cell once over the
/// remaining column and LOD can use the same estimate on an opaque face.
struct Blend {
    liquid: Paint,
    weights: [f64; 6],
}

pub(super) struct Colors<'a> {
    model: Rgb,
    liquid: Option<(Rgb, &'a [f64; 6])>,
}

impl Colors<'_> {
    pub(super) fn face(&self, dir: usize) -> Rgb {
        if let Some((water, weights)) = self.liquid {
            let w = weights[dir];
            std::array::from_fn(|i| self.model[i] * (1. - w) + water[i] * w)
        } else {
            self.model
        }
    }
}

impl Profile {
    fn resolve(&self, paint: Paint, scene: &Scene, state: usize, p: [i32; 3]) -> Colors<'_> {
        Colors {
            model: paint.resolve(scene, state, p),
            liquid: self
                .blend
                .as_deref()
                .map(|blend| (blend.liquid.resolve(scene, state, p), &blend.weights)),
        }
    }
}

/// One palette per stream. State indices are stable and only appended.
pub struct Palette {
    averages: HashMap<String, Rgba>,
    sprites: Vec<Option<Rgba>>,
    fluids: HashMap<Box<str>, u32>,
    missing: Option<u32>,
    metadata: HashMap<String, Metadata>,
    profiles: Vec<Profile>,
    pub(super) shapes: Vec<Option<Shape>>,
}

impl Palette {
    pub fn new(init: &Value) -> Self {
        let colors = init["avgColors"].as_object();
        let mut averages = HashMap::new();
        for (name, value) in colors.into_iter().flatten() {
            if let (Some(r), Some(g), Some(b), Some(a)) = (
                value[0].as_f64(),
                value[1].as_f64(),
                value[2].as_f64(),
                value[3].as_f64(),
            ) {
                averages.insert(name.clone(), [r, g, b, a.clamp(0., 1.)]);
            }
        }
        let atlas = init["atlasIndex"]
            .as_object()
            .filter(|v| !v.is_empty())
            .or(colors);
        let mut missing = None;
        let mut sprites = Vec::new();
        for (key, _) in atlas.into_iter().flatten() {
            if key == "__missing__" {
                missing = Some(sprites.len() as u32);
            }
            sprites.push(averages.get(key).copied());
        }
        let mut metadata = HashMap::new();
        for (name, info) in init["blockInfo"].as_object().into_iter().flatten() {
            let fluid = info["fluid"]["texture"].as_str();
            let tint = hash_tint(if fluid.is_some() {
                &info["fluid"]
            } else {
                info
            });
            metadata.insert(
                name.clone(),
                Metadata {
                    hash: multiply(hash_color(fluid.unwrap_or(name)), tint),
                    explicit_tint: info["tint"].as_str().is_some_and(|t| t != "none"),
                },
            );
        }
        Self {
            averages,
            sprites,
            fluids: HashMap::new(),
            missing,
            metadata,
            profiles: Vec::new(),
            shapes: Vec::new(),
        }
    }

    /// Call after preparing a new stream neighborhood and before top-map sampling.
    pub fn prepare(&mut self, scene: &Scene) {
        for state in scene.states.iter().skip(self.profiles.len()) {
            let kind = state.fluid.as_ref().map(|f| {
                let next = self.fluids.len() as u32;
                *self.fluids.entry(f.kind.clone()).or_insert(next)
            });
            self.shapes.push(Shape::of(state, kind));
            self.profiles.push(self.profile(state));
        }
    }

    fn average(&self, texture: u32) -> Option<Rgba> {
        self.sprites.get(texture as usize).copied().flatten()
    }

    fn profile(&self, state: &State) -> Profile {
        let mut alpha = [None; 2];
        let mut blend = None;
        if let Some(liquid) = &state.fluid {
            let rgba = self.average(liquid.texture).unwrap_or([1.; 4]);
            let paint = Paint(rgb(rgba), Tint::Fluid);
            let opacity = if liquid.layer == Layer::Translucent {
                rgba[3]
            } else {
                1.
            };
            let areas = state.fluid_projection(f64::from(liquid.amount) / 9.);
            if areas.iter().all(|&(host, _)| host == 0.) {
                return Profile {
                    lod: paint,
                    surface: paint,
                    alpha: [(opacity < 1.).then_some(opacity); 2],
                    air: opacity == 0.,
                    blend: None,
                };
            }
            let weights = std::array::from_fn(|dir| {
                let (host, front) = areas[dir];
                let combined = host + (1. - host) * opacity;
                if dir < 2 && combined < 1. {
                    alpha[dir] = Some(combined);
                }
                if combined == 0. {
                    0.
                } else {
                    opacity * (1. - front) / combined
                }
            });
            blend = Some(Box::new(Blend {
                liquid: paint,
                weights,
            }));
        } else if (state.layer == Layer::Translucent || state.cull_same)
            && let Some(model) = state.variants.first()
        {
            for (face, opacity) in alpha.iter_mut().enumerate() {
                if let Some(q) = model
                    .quads
                    .iter()
                    .find(|q| q.face == face)
                    .or_else(|| model.quads.first())
                    && let Some([_, _, _, a]) = self.average(q.texture)
                    && a < 1.
                {
                    *opacity = Some(a);
                }
            }
        }
        let (lod, surface) = self.model_colors(state);
        Profile {
            lod,
            surface,
            alpha,
            air: shape::air(&state.name),
            blend,
        }
    }

    fn fallback_texture(&self, name: &str) -> Option<Rgb> {
        let candidates: &[&str] = match name {
            "minecraft:grass_block" => &[
                "grass_block_top",
                "grass_block_side_overlay",
                "grass_block_side",
            ],
            "minecraft:podzol" => &["podzol_top", "dirt"],
            "minecraft:mycelium" => &["mycelium_top", "dirt"],
            "minecraft:dirt_path" => &["dirt_path_top", "dirt"],
            "minecraft:farmland" => &["farmland_moist", "farmland", "dirt"],
            "minecraft:grass" | "minecraft:short_grass" => &["short_grass", "grass"],
            "minecraft:tall_grass" => &["tall_grass_top", "tall_grass_bottom", "short_grass"],
            "minecraft:fern" => &["fern"],
            _ => &[],
        };
        let lookup = |s: &str| {
            self.averages
                .get(&format!("minecraft:block/{s}"))
                .copied()
                .map(rgb)
        };
        let local = local(name);
        candidates
            .iter()
            .find_map(|s| lookup(s))
            .or_else(|| local.ends_with("_leaves").then(|| lookup(local)).flatten())
            .or_else(|| lookup(&format!("{local}_top")))
            .or_else(|| lookup(local))
    }

    fn model_colors(&self, state: &State) -> (Paint, Paint) {
        let meta = self.metadata.get(&state.name);
        let hash = Paint(
            meta.map_or_else(|| hash_color(&state.name), |m| m.hash),
            Tint::None,
        );
        // ModelBaker.getQuads(state, 0) selects the first weighted variant.
        let quads = state
            .variants
            .first()
            .map_or(&[][..], |v| v.quads.as_slice());
        let up = quads.iter().find(|q| q.face == 1).or_else(|| quads.first());
        let model = up.and_then(|q| {
            Some(Paint(
                multiply(
                    rgb(self.average(q.texture)?),
                    q.color.map(|v| f64::from(v) / 255.),
                ),
                if q.tint >= 0 { Tint::State } else { Tint::None },
            ))
        });
        if let Some(paint) = model
            && up.map(|q| q.texture) != self.missing
        {
            return (paint, paint);
        }

        // The worker uses neutral gray for missing data. The CLI also infers
        // material tints and has a deterministic color without texture assets.
        let local = local(&state.name);
        let fallback = self.fallback_texture(&state.name);
        let lod = model
            .or_else(|| {
                fallback.map(|avg| {
                    let tint = if meta.is_some_and(|m| m.explicit_tint) {
                        Tint::State
                    } else if matches!(
                        state.name.as_str(),
                        "minecraft:grass_block"
                            | "minecraft:short_grass"
                            | "minecraft:grass"
                            | "minecraft:tall_grass"
                            | "minecraft:fern"
                    ) {
                        Tint::Grass
                    } else if state.name.ends_with("_leaves") {
                        Tint::Foliage
                    } else {
                        Tint::None
                    };
                    Paint(avg, tint)
                })
            })
            .unwrap_or(Paint([0.5; 3], Tint::None));
        let surface = if self.averages.is_empty() {
            hash
        } else if let Some(avg) = fallback {
            let tint = if state.tinted {
                Tint::State
            } else if local.contains("leaves") || local.contains("vine") {
                Tint::Foliage
            } else if local.contains("grass") || local.contains("fern") {
                Tint::Grass
            } else {
                Tint::None
            };
            Paint(avg, tint)
        } else {
            hash
        };
        (lod, surface)
    }

    pub(super) fn colors(&self, scene: &Scene, state: usize, p: [i32; 3]) -> Colors<'_> {
        let profile = &self.profiles[state];
        profile.resolve(profile.lod, scene, state, p)
    }

    pub(crate) fn surface(
        &self,
        scene: &Scene,
        state: usize,
        p: [i32; 3],
        approach: Approach,
    ) -> Option<(Rgb, Option<f64>)> {
        let profile = &self.profiles[state];
        let dir = usize::from(approach == Approach::Top);
        (!profile.air).then(|| {
            (
                profile.resolve(profile.surface, scene, state, p).face(dir),
                profile.alpha[dir],
            )
        })
    }

    /// Project one exposed voxel on a vertical wall. Thin decorations are
    /// transparent to the search. Unknown solids stop it without adding paint.
    pub(crate) fn wall_layer(
        &self,
        scene: &Scene,
        p: [i32; 3],
        dir: usize,
    ) -> Option<(f64, Option<Rgb>)> {
        let id = scene.cells[scene.index(p)?].state as usize;
        let shape = self.shapes[id]?;
        let coverage = shape.max - shape.min;
        let state = &scene.states[id];
        let profile = &self.profiles[id];
        if shape.has_fluid() && profile.blend.is_none() {
            return Some((coverage, Some(profile.surface.resolve(scene, id, p))));
        }
        // RGB averages exclude invisible texels. Using that color as a
        // solid wall turns a transparent window into a bright opaque panel.
        // Continue to its backing, and leave unsupported panes unpainted.
        if !shape.has_fluid()
            && (state.layer == Layer::Translucent || state.cull_same)
            && profile.alpha[1].is_some_and(|alpha| alpha < 0.5)
        {
            return None;
        }
        let mut paint: Option<Rgb> = None;
        if let Some(model) = state.variants.first() {
            for q in model.quads.iter().filter(|q| q.face == dir) {
                let Some(rgba) = self.average(q.texture) else {
                    continue;
                };
                if Some(q.texture) == self.missing || rgba[3] == 0. {
                    continue;
                }
                let color = Paint(
                    multiply(rgb(rgba), q.color.map(|c| f64::from(c) / 255.)),
                    if q.tint >= 0 { Tint::State } else { Tint::None },
                )
                .resolve(scene, id, p);
                // For example the grass fringe overlays an untinted dirt face.
                paint = Some(match paint {
                    None => color,
                    Some(base) => std::array::from_fn(|k| base[k] + (color[k] - base[k]) * rgba[3]),
                });
            }
        }
        if let (Some(model), Some(blend)) = (paint, &profile.blend) {
            let liquid = blend.liquid.resolve(scene, id, p);
            paint = Some(std::array::from_fn(|k| {
                model[k] + (liquid[k] - model[k]) * blend.weights[dir]
            }));
        }
        Some((coverage, paint))
    }
}
