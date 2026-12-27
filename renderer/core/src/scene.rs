//! Runtime scene loader. Only the atlas and extraction from the save happen
//! offline. No pre-baked geometry, face masks or per-vertex light are loaded.
mod cover;

use crate::{
    atlas::{Atlas, Texture},
    camera::Camera,
    light::Lighting,
    model::{Baker, Quad, Variant},
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::Value;
use std::{collections::HashMap, path::Path};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    Opaque,
    Cutout,
    Translucent,
}
impl Layer {
    pub fn of(v: &Value, default: Self) -> Self {
        match v.as_str() {
            Some("opaque" | "opaqueTiled" | "specialOpaque") => Self::Opaque,
            Some("cutout" | "specialCutout") => Self::Cutout,
            Some("translucent" | "specialTranslucent") => Self::Translucent,
            _ => default,
        }
    }
}

pub struct Fluid {
    /// Fluid identity must not depend on shared or missing atlas sprites.
    pub kind: Box<str>,
    /// FluidState.getAmount(), including the full amount of falling water.
    pub amount: u8,
    pub overlay_texture: Option<u32>,
    pub texture: u32,
    pub flow_texture: Option<u32>,
    pub layer: Layer,
    tint: Tint,
}
impl Fluid {
    pub(crate) fn parse(
        kind: &str,
        level: u8,
        v: &Value,
        ids: &HashMap<String, u32>,
    ) -> Option<Self> {
        let index = |key: &str| {
            ids.get(key)
                .or_else(|| ids.get("__missing__"))
                .copied()
                .unwrap_or(0)
        };
        Some(Self {
            kind: kind.into(),
            amount: if (1..8).contains(&level) {
                8 - level
            } else {
                8
            },
            overlay_texture: v["overlayTexture"]
                .as_str()
                .and_then(|id| ids.get(id).copied()),
            texture: index(v["texture"].as_str()?),
            flow_texture: v["flowTexture"].as_str().map(index),
            layer: Layer::of(&v["layer"], Layer::Translucent),
            tint: Tint::parse(v, &Value::Null),
        })
    }
}

pub struct State {
    pub name: String,
    pub properties: Value,
    pub variants: Vec<Variant>,
    pub(crate) conduit: Option<Box<crate::model::Conduit>>,
    pub occludes: bool,
    pub cull_same: bool,
    pub layer: Layer,
    pub tinted: bool,
    /// Number of completely covered rows from the low edge of each face.
    pub cover: [u8; 6],
    pub(crate) water_overlay: bool,
    pub(crate) fluid_solid: bool,
    pub(crate) blocks_fluid_flow: bool,
    pub(crate) lighting: crate::vanilla::Properties,
    pub fluid: Option<Fluid>,
    pub filter: u8,
    pub emit: u8,
    tint: Tint,
}

impl State {
    pub(crate) fn parse(
        p: &Value,
        block_info: &Value,
        ids: &HashMap<String, u32>,
        textures: &[Texture],
        baker: &mut Baker<'_>,
        air: bool,
    ) -> Result<Self> {
        let name = p["name"].as_str().context("missing palette name")?;
        let meta = block_info.get(name).unwrap_or_else(|| {
            if air {
                &Value::Null
            } else {
                &block_info["__default__"]
            }
        });
        let props = &p["properties"];
        let standalone = meta["fluid"].is_object();
        // Only a liquid block owns a fluid level. Host properties such as
        // light[level=7] are independent of the contained source.
        let fluid = if standalone {
            let level = props["level"]
                .as_str()
                .and_then(|s| s.parse().ok())
                .or_else(|| props["level"].as_u64().and_then(|n| u8::try_from(n).ok()))
                .unwrap_or(0);
            Fluid::parse(name, level, &meta["fluid"], ids)
        } else if crate::vanilla::holds_water(name, props) || meta["waterlogged"] == true {
            Fluid::parse(
                "minecraft:water",
                0,
                &block_info["minecraft:water"]["fluid"],
                ids,
            )
        } else {
            None
        };
        let variants = if air || standalone {
            vec![]
        } else {
            baker.bake(p)
        };
        let lighting = crate::vanilla::resolve(name, props, meta);
        let vanilla = crate::vanilla::block(name);
        let fluid_solid = vanilla.map_or(meta["occludes"] == true, |b| b.solid);
        Ok(Self {
            name: name.to_owned(),
            properties: props.clone(),
            cover: cover::coverage(&variants, textures),
            variants,
            conduit: baker.conduit(p),
            water_overlay: vanilla.is_some_and(|b| b.water_overlay),
            fluid_solid,
            blocks_fluid_flow: vanilla.map_or(fluid_solid, |b| b.blocks_fluid_flow),
            lighting,
            occludes: lighting.solid_render,
            cull_same: meta["cullSameBlock"] == true,
            layer: Layer::of(&meta["layer"], Layer::Cutout),
            tinted: meta["tint"].as_str().is_some_and(|t| t != "none")
                || !meta["fixedTint"].is_null(),
            tint: Tint::parse(meta, props),
            fluid,
            filter: lighting.filter,
            emit: lighting.emit,
        })
    }
}

#[derive(Deserialize, Clone, Copy)]
pub(crate) struct Biome {
    pub grass: [f32; 3],
    pub foliage: [f32; 3],
    pub water: [f32; 3],
}

enum Tint {
    Grass,
    Foliage,
    Water,
    Constant([f32; 3]),
}
impl Tint {
    fn parse(info: &Value, props: &Value) -> Self {
        let num = |k: &str| {
            props[k]
                .as_str()
                .and_then(|v| v.parse::<f32>().ok())
                .unwrap_or(0.)
        };
        if let Some(c) = info["fixedTint"].as_u64() {
            return Self::Constant([16, 8, 0].map(|s| ((c >> s) & 255u64) as f32 / 255.));
        }
        match info["tint"].as_str() {
            Some("grass") => Self::Grass,
            Some("foliage") => Self::Foliage,
            Some("water") => Self::Water,
            Some("redstone") => {
                let f = num("power").clamp(0., 15.) / 15.;
                Self::Constant([
                    if f == 0. { 0.3 } else { f * 0.6 + 0.4 },
                    (f * f * 0.7 - 0.5).max(0.),
                    (f * f * 0.6 - 0.7).max(0.),
                ])
            }
            Some("stem") => {
                let a = num("age").clamp(0., 7.);
                Self::Constant([a * 32., 255. - a * 8., a * 4.].map(|v| v / 255.))
            }
            Some("attachedStem") => Self::Constant([224. / 255., 199. / 255., 28. / 255.]),
            _ => Self::Constant([1.; 3]),
        }
    }
    fn resolve(&self, b: Biome) -> [f32; 3] {
        match self {
            Self::Grass => b.grass,
            Self::Foliage => b.foliage,
            Self::Water => b.water,
            Self::Constant(c) => *c,
        }
    }
}

pub struct Instance {
    pub position: [f32; 3],
    pub layer: Layer,
    pub quads: Vec<Quad>,
    pub block: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub state: u16,
    pub(crate) biome: u8,
    pub light: u8,
}

/// The dimension selects cardinal shading separately from sky lighting.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CardinalLighting {
    #[default]
    Default,
    Nether,
}

impl CardinalLighting {
    #[inline]
    pub fn by_face(self, dir: usize) -> f32 {
        (match self {
            Self::Default => [0.5, 1., 0.8, 0.8, 0.6, 0.6],
            Self::Nether => [0.9, 0.9, 0.8, 0.8, 0.6, 0.6],
        })[dir]
    }
}

pub struct Scene {
    pub cardinal: CardinalLighting,
    pub origin: [i32; 3],
    pub size: [usize; 3],
    pub cells: Vec<Cell>,
    pub states: Vec<State>,
    pub textures: Vec<Texture>,
    pub atlas: Atlas,
    pub instances: Vec<Instance>,
    pub(crate) frame_counts: HashMap<[i32; 3], usize>,
    pub(crate) biomes: Vec<Biome>,
    pub(crate) biome_neighbors: u16,
    // Extra permeability samples one row beyond each 18-wide stream edge.
    // Row order is north, south, west, east. Dense scenes read their cells directly.
    pub(crate) ao_edges: Vec<[[bool; 18]; 4]>,
    pub(crate) stream_sections: Option<crate::stream::Sections>,
    pub camera: Camera,
    pub patch: Vec<[i32; 4]>,
    pub brush: Vec<[i32; 4]>,
    pub initial: HashMap<usize, u16>,
    pub relight: Lighting,
}

/// The same limits apply before allocation in raw saves and portable snapshots.
pub(crate) fn checked_volume(origin: [i32; 3], size: [usize; 3]) -> Result<usize> {
    let mut volume = 1usize;
    for (p, n) in origin.into_iter().zip(size) {
        ensure!(
            n > 0
                && n.is_multiple_of(16)
                && n <= 65536
                && p % 16 == 0
                && p > i32::MIN + 16
                && p.checked_add(n as i32 + 16).is_some(),
            "expected positive, section-aligned bounds"
        );
        volume = volume.checked_mul(n).context("scene volume overflow")?;
    }
    ensure!(volume <= 128 * 1024 * 1024, "scene exceeds 128 Mi voxels");
    Ok(volume)
}

impl Scene {
    pub fn load(path: &Path, relight: Lighting, packs: &[std::path::PathBuf]) -> Result<Self> {
        let (data, image) = rayon::join(
            || -> Result<_> {
                let json = serde_json::from_slice(&std::fs::read(path.join("scene.json"))?)?;
                Ok((json, std::fs::read(path.join("cells.bin"))?))
            },
            || Atlas::read(&path.join("atlas.png")),
        );
        let (mut doc, cells) = data?;
        let mut atlas = image?;
        if !packs.is_empty() {
            crate::pack::apply_all(&mut doc, &mut atlas, packs)?;
        }
        Self::build(&doc, &cells, atlas, relight)
    }

    pub fn build(doc: &Value, bytes: &[u8], atlas: Atlas, relight: Lighting) -> Result<Self> {
        Self::build_inner(doc, bytes, atlas, relight, None)
    }

    /// Build the snapshot just read with this cache. Arbitrary --scene
    /// snapshots use build() since they can redefine any model in the pack.
    pub fn build_cached(
        doc: &Value,
        bytes: &[u8],
        atlas: Atlas,
        relight: Lighting,
        cache: &mut crate::source::Cache,
    ) -> Result<Self> {
        Self::build_inner(doc, bytes, atlas, relight, Some(&mut cache.models))
    }

    fn build_inner(
        doc: &Value,
        bytes: &[u8],
        mut atlas: Atlas,
        relight: Lighting,
        cache: Option<&mut crate::model::Cache>,
    ) -> Result<Self> {
        let origin: [i32; 3] = serde_json::from_value(doc["origin"].clone())?;
        let size: [usize; 3] = serde_json::from_value(doc["size"].clone())?;
        let volume = checked_volume(origin, size)?;
        ensure!(
            volume.checked_mul(4) == Some(bytes.len()),
            "wrong cells.bin size"
        );
        let biomes: Vec<Biome> = serde_json::from_value(doc["biomes"].clone())?;
        let palette = doc["palette"].as_array().context("missing palette")?;
        ensure!(
            palette.len() <= 65536
                && palette
                    .first()
                    .is_some_and(|p| p["name"] == "minecraft:air"),
            "palette requires air at index zero and at most 65536 states"
        );
        let mut cells = Vec::with_capacity(volume);
        for c in bytes.as_chunks::<4>().0 {
            let state = u16::from_le_bytes([c[0], c[1]]);
            ensure!(
                (state as usize) < palette.len() && (c[2] as usize) < biomes.len(),
                "cell index outside palette or biome list"
            );
            cells.push(Cell {
                state,
                biome: c[2],
                light: c[3],
            });
        }
        let (ids, textures) = atlas.index(&doc["atlas"], &doc["textureHasAlpha"])?;
        let mut baker = Baker::new(&doc["bundle"], &ids);
        if let Some(cache) = cache {
            baker = baker.with_cache(cache);
        }
        let mut states = Vec::with_capacity(palette.len());
        for (i, p) in palette.iter().enumerate() {
            states.push(State::parse(
                p,
                &doc["blockInfo"],
                &ids,
                &textures,
                &mut baker,
                i == 0,
            )?);
        }
        let mut s = Self {
            cardinal: doc
                .get("cardinalLight")
                .map(|value| serde_json::from_value(value.clone()))
                .transpose()?
                .unwrap_or_default(),
            origin,
            size,
            cells,
            states,
            textures,
            atlas,
            biomes,
            biome_neighbors: 0x1ff,
            ao_edges: Vec::new(),
            stream_sections: None,
            instances: Vec::new(),
            frame_counts: HashMap::new(),
            camera: serde_json::from_value(doc["camera"].clone())?,
            patch: serde_json::from_value(
                doc.get("patch")
                    .cloned()
                    .unwrap_or_else(|| Value::Array(vec![])),
            )?,
            brush: serde_json::from_value(
                doc.get("brush")
                    .cloned()
                    .unwrap_or_else(|| Value::Array(vec![])),
            )?,
            initial: HashMap::new(),
            relight,
        };
        for &[x, y, z, id] in s.patch.iter().chain(&s.brush) {
            let i = s.check_edit([x, y, z], id)?;
            s.initial.insert(i, s.cells[i].state);
        }
        s.instances = crate::instances::resolve(&s, doc, &ids, &mut baker)?;
        let missing = if relight == Lighting::Stored && !doc["missingLight"].is_null() {
            serde_json::from_value(doc["missingLight"].clone())?
        } else {
            Vec::new()
        };
        s.initialize_lighting(&missing)?;
        Ok(s)
    }

    pub fn check_edit(&self, p: [i32; 3], state: i32) -> Result<usize> {
        ensure!(
            (state as usize) < self.states.len(),
            "unknown palette index {state}"
        );
        self.index(p)
            .with_context(|| format!("position {p:?} outside scene"))
    }
    #[inline(always)]
    pub fn index(&self, p: [i32; 3]) -> Option<usize> {
        let [x, y, z] = std::array::from_fn(|a| p[a].wrapping_sub(self.origin[a]) as usize);
        let [sx, sy, sz] = self.size;
        if x < sx && y < sy && z < sz {
            Some(x + sx * (z + sz * y))
        } else {
            None
        }
    }
    #[inline(always)]
    pub fn block(&self, p: [i32; 3]) -> usize {
        self.index(p).map_or(0, |i| self.cells[i].state as usize)
    }
    #[inline(always)]
    pub fn light(&self, p: [i32; 3]) -> [u8; 2] {
        let l = self.index(p).map_or(240, |i| self.cells[i].light);
        [l >> 4, l & 15]
    }
    pub fn biome_id(&self, p: [i32; 3]) -> u8 {
        self.index(p).map_or(0, |i| self.cells[i].biome)
    }
    fn biome(&self, p: [i32; 3]) -> Biome {
        self.biomes[self.biome_id(p) as usize]
    }
    pub fn grass_tint(&self, p: [i32; 3]) -> [f32; 3] {
        self.biome(p).grass
    }
    pub fn foliage_tint(&self, p: [i32; 3]) -> [f32; 3] {
        self.biome(p).foliage
    }
    pub fn water_tint(&self, p: [i32; 3]) -> [f32; 3] {
        self.biome(p).water
    }
    pub fn tint(&self, id: usize, p: [i32; 3]) -> [f32; 3] {
        self.states[id].tint.resolve(self.biome(p))
    }
    pub fn fluid_tint(&self, f: &Fluid, p: [i32; 3]) -> [f32; 3] {
        if !matches!(f.tint, Tint::Water) || self.biomes.len() == 1 {
            return f.tint.resolve(self.biome(p));
        }
        // A 5×5 biome blend over the quart grid touches at most four
        // distinct samples. Use the nearest point in each neighboring quart
        // so the one-block halo suffices, even at a chunk corner.
        let edge = |v: i32| match v.rem_euclid(4) {
            0 => (v - 1, 2.),
            1 => (v - 2, 1.),
            2 => (v + 2, 1.),
            _ => (v + 1, 2.),
        };
        let [x, y, z] = p;
        let (nx, wx) = edge(x);
        let (nz, wz) = edge(z);
        let center = self.biome_id(p);
        let sample = |u: i32, v: i32| {
            let slot = 4 + ((v >> 4) - (z >> 4)) * 3 + ((u >> 4) - (x >> 4));
            if self.biome_neighbors & (1 << slot) == 0 {
                return center;
            }
            self.index([u, y, v])
                .map_or(center, |i| self.cells[i].biome)
        };
        let ids = [center, sample(nx, z), sample(x, nz), sample(nx, nz)];
        if ids == [center; 4] {
            return self.biomes[center as usize].water;
        }
        let [a, b, c, d] = ids.map(|id| self.biomes[id as usize].water);
        std::array::from_fn(|i| {
            ((a[i] * (5. - wx) + b[i] * wx) * (5. - wz) + (c[i] * (5. - wx) + d[i] * wx) * wz) / 25.
        })
    }
}
