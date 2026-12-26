//! Resolve the seed-zero upward model face and texture average once per
//! state. At mesh time only the biome-dependent multiplier remains.
use super::shape::{self, Shape, local};
use crate::scene::{Scene, State};
use serde_json::Value;
use std::collections::HashMap;

type Rgb = [f64; 3];
const WHITE: Rgb = [1.; 3];

#[derive(Clone, Copy)]
enum Tint {
    None,
    State,
    Fluid,
    Grass,
    Foliage,
    Water,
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
            Tint::Water => scene.water_tint(p),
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
    fluid: Option<String>,
}

struct Profile {
    lod: Paint,
    surface: Paint,
    alpha: Option<f64>,
    air: bool,
}

/// One palette per stream. State indices are stable and only appended.
pub struct Palette {
    averages: HashMap<String, Rgb>,
    sprites: Vec<Option<Rgb>>,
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
            if let (Some(r), Some(g), Some(b)) =
                (value[0].as_f64(), value[1].as_f64(), value[2].as_f64())
            {
                averages.insert(name.clone(), [r, g, b]);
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
                    fluid: fluid.map(str::to_owned),
                },
            );
        }
        Self {
            averages,
            sprites,
            missing,
            metadata,
            profiles: Vec::new(),
            shapes: Vec::new(),
        }
    }

    /// Call after preparing a new stream neighborhood and before top-map sampling.
    pub fn prepare(&mut self, scene: &Scene) {
        for state in scene.states.iter().skip(self.profiles.len()) {
            self.shapes.push(Shape::of(state));
            let (lod, surface) = self.colors(state);
            self.profiles.push(Profile {
                lod,
                surface,
                alpha: crate::top_map::overlay_alpha(state),
                air: shape::air(&state.name),
            });
        }
    }

    fn average(&self, texture: u32) -> Option<Rgb> {
        self.sprites.get(texture as usize).copied().flatten()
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
        let lookup = |s: &str| self.averages.get(&format!("minecraft:block/{s}")).copied();
        let local = local(name);
        candidates
            .iter()
            .find_map(|s| lookup(s))
            .or_else(|| local.ends_with("_leaves").then(|| lookup(local)).flatten())
            .or_else(|| lookup(&format!("{local}_top")))
            .or_else(|| lookup(local))
    }

    fn colors(&self, state: &State) -> (Paint, Paint) {
        let meta = self.metadata.get(&state.name);
        let hash = Paint(
            meta.map_or_else(|| hash_color(&state.name), |m| m.hash),
            Tint::None,
        );
        if let Some(fluid) = &state.fluid {
            let avg = meta
                .and_then(|m| m.fluid.as_ref())
                .and_then(|key| self.averages.get(key).copied())
                .or_else(|| self.average(fluid.texture))
                .unwrap_or(WHITE);
            let paint = Paint(avg, Tint::Fluid);
            return (
                paint,
                if self.averages.is_empty() {
                    hash
                } else {
                    paint
                },
            );
        }
        // ModelBaker.getQuads(state, 0) selects the first weighted variant.
        let quads = state
            .variants
            .first()
            .map_or(&[][..], |v| v.quads.as_slice());
        let up = quads.iter().find(|q| q.face == 1).or_else(|| quads.first());
        let model = up.and_then(|q| {
            Some(Paint(
                self.average(q.texture)?,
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
            } else if local.contains("water")
                || local.contains("seagrass")
                || local.contains("kelp")
            {
                Tint::Water
            } else if local.contains("leaves") || local.contains("vine") {
                Tint::Foliage
            } else if local.contains("grass") || local.contains("fern") {
                Tint::Grass
            } else {
                Tint::None
            };
            Paint(avg, tint)
        } else if local.contains("water") {
            Paint(WHITE, Tint::Water)
        } else if local.contains("lava") {
            Paint([1., 0.34, 0.05], Tint::None)
        } else {
            hash
        };
        (lod, surface)
    }

    pub(super) fn color(&self, scene: &Scene, state: usize, p: [i32; 3]) -> Rgb {
        self.profiles[state].lod.resolve(scene, state, p)
    }

    pub(crate) fn surface(
        &self,
        scene: &Scene,
        state: usize,
        p: [i32; 3],
    ) -> Option<(Rgb, Option<f64>)> {
        let profile = &self.profiles[state];
        (!profile.air).then(|| (profile.surface.resolve(scene, state, p), profile.alpha))
    }
}
