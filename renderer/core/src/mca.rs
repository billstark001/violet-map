//! Read a section-aligned selection from a Java world. Decode columns in
//! parallel but merge in X/Z/Y order to assign palette IDs deterministically.
mod nbt;
mod region;

use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use region::{Record, Regions};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    path::Path,
};

fn id(name: &str) -> String {
    if name.contains(':') {
        name.to_owned()
    } else {
        format!("minecraft:{name}")
    }
}

pub(crate) fn air() -> Value {
    json!({"name":"minecraft:air","properties":{}})
}

pub(crate) fn is_air(state: &Value) -> bool {
    matches!(
        state["name"].as_str(),
        Some("minecraft:air" | "minecraft:cave_air" | "minecraft:void_air")
    )
}

#[derive(Default)]
pub struct Section {
    pub states: Vec<Value>,
    pub blocks: Vec<u64>,
    pub biomes: Vec<Value>,
    pub biome_ids: Vec<u64>,
    pub sky: Vec<u8>,
    pub block: Vec<u8>,
}

#[derive(Default)]
pub struct Column {
    pub x: Option<i32>,
    pub y: Option<i32>,
    pub z: Option<i32>,
    pub version: Option<i32>,
    /// Whether vanilla has filled the section biome palettes. Older exports
    /// and unrecognized generation stages have no proof either way.
    pub biomes_generated: Option<bool>,
    pub sections: BTreeMap<i32, Section>,
    pub heights: Vec<u64>,
    pub entities: Vec<Value>,
    pub block_entities: Vec<Value>,
    pub has_sections: bool,
}

/// Payloads delivered by the map service do not carry the Anvil record
/// length or codec byte. Match core/nbt.ts, including short zlib windows.
pub fn decode_payload(bytes: &[u8]) -> Result<Column> {
    let body;
    let kind = match bytes {
        [0x1f, 0x8b, ..] => 1,
        [cmf, flg, ..]
            if cmf & 15 == 8
                && cmf >> 4 <= 7
                && u16::from_be_bytes([*cmf, *flg]).is_multiple_of(31) =>
        {
            2
        }
        _ => 3,
    };
    ensure!(bytes.len() <= region::LIMIT, "oversized NBT payload");
    let payload = if kind == 3 {
        bytes
    } else {
        body = region::decode(kind, bytes)?;
        &body
    };
    nbt::parse_stream(payload)
}

pub(crate) fn bits(length: usize, min: usize) -> usize {
    min.max((usize::BITS - length.saturating_sub(1).leading_zeros()) as usize)
}

// Java 1.16+ pads each long instead of splitting an index across two words.
pub(crate) fn unpack<const N: usize>(words: &[u64], width: usize) -> [u16; N] {
    let mut indices = [0; N];
    let mask = (1 << width) - 1;
    for (mut word, out) in words.iter().copied().zip(indices.chunks_mut(64 / width)) {
        for index in out {
            *index = (word & mask) as u16;
            word >>= width;
        }
    }
    indices
}

pub(crate) fn nibble(data: &[u8], i: usize) -> u8 {
    (data.get(i / 2).copied().unwrap_or(0) >> (4 * (i & 1))) & 15
}

// Try the estimated packing first, then progressively wider deviations.
// Ties go to the smaller width, as in an ascending stable sort by distance.
fn height_widths(guess: usize, words: usize) -> impl Iterator<Item = usize> {
    let guess = guess.clamp(1, 16);
    std::iter::once(guess)
        .chain((1..16).flat_map(move |d| [guess.saturating_sub(d), guess + d]))
        .filter(move |&width| (1..=16).contains(&width) && 256usize.div_ceil(64 / width) == words)
}

impl Column {
    fn scan(&self, xz: usize) -> i32 {
        for (&sy, s) in self.sections.iter().rev() {
            if s.states.len() == 1 && is_air(&s.states[0]) {
                continue;
            }
            let width = bits(s.states.len(), 4);
            let per = 64 / width;
            for y in (0..16).rev() {
                let i = 256 * y + xz;
                let word = s.blocks.get(i / per).copied().unwrap_or(0);
                let index = ((word >> (i % per * width)) & ((1 << width) - 1)) as usize;
                if s.states.get(index).is_some_and(|state| !is_air(state)) {
                    return sy * 16 + y as i32 + 1;
                }
            }
        }
        self.sections.first_key_value().map_or(0, |(&y, _)| y * 16)
    }

    // Only needed for sections without SkyLight. Calibrate WORLD_SURFACE
    // exactly as the viewer does, including light-only boundary sections.
    pub fn surface(&self, low: i32, high: i32) -> [i32; 256] {
        let samples = [0, 68, 136, 204, 255, 240, 15, 56, 131].map(|i| (i, self.scan(i)));
        let guess = bits((high - low + 1) as usize, 1);
        for width in height_widths(guess, self.heights.len()) {
            let raw = unpack::<256>(&self.heights, width);
            let offsets = [0, 1, low, low + 1]
                .into_iter()
                .chain(self.y.and_then(|v| v.checked_mul(16)));
            for offset in offsets {
                if samples
                    .iter()
                    .all(|&(i, h)| offset.checked_add(raw[i] as i32) == Some(h))
                {
                    return raw.map(|n| offset + n as i32);
                }
            }
        }
        std::array::from_fn(|i| self.scan(i))
    }
}

struct Job {
    cx: i32,
    cz: i32,
    terrain: Record,
    entities: Option<Record>,
}

impl Job {
    fn decode(self) -> Result<Column> {
        let mut col = nbt::parse(&self.terrain.decode()?)?;
        ensure!(
            col.x == Some(self.cx) && col.z == Some(self.cz),
            "misplaced chunk"
        );
        ensure!(!col.sections.is_empty(), "expected Java 1.18+ sections");
        if let Some(sidecar) = self.entities {
            col.entities
                .extend(nbt::parse(&sidecar.decode()?)?.entities);
        }
        Ok(col)
    }
}

struct Selection {
    origin: [i32; 3],
    size: [usize; 3],
    cells: Vec<u8>,
    palette: Vec<Value>,
    indices: HashMap<Value, u16>,
    biomes: Vec<Value>,
    missing: Vec<Value>,
    objects: Vec<Value>,
    entities: Vec<Value>,
    version: i32,
}

impl Selection {
    fn palette_id(&mut self, state: &Value) -> Result<u16> {
        if is_air(state) {
            return Ok(0);
        }
        if let Some(&id) = self.indices.get(state) {
            return Ok(id);
        }
        let id = u16::try_from(self.palette.len()).context("more than 65536 block states")?;
        self.indices.insert(state.clone(), id);
        self.palette.push(state.clone());
        Ok(id)
    }

    // Intern biomes in first-voxel order, not the order of the NBT palette.
    fn biome_grid(&mut self, section: Option<&Section>) -> Result<[u8; 64]> {
        let mut grid = [0; 64];
        let Some(s) = section.filter(|s| !s.biomes.is_empty()) else {
            return Ok(grid);
        };
        let mut indices = [None; 64];
        let raw = unpack::<64>(&s.biome_ids, bits(s.biomes.len(), 1));
        for (index, value) in grid.iter_mut().zip(raw) {
            let local = value as usize;
            let biome = s.biomes.get(local).context("invalid biome index")?;
            let id = match indices[local] {
                Some(id) => id,
                None => {
                    let i = self
                        .biomes
                        .iter()
                        .position(|b| b == biome)
                        .unwrap_or_else(|| {
                            self.biomes.push(biome.clone());
                            self.biomes.len() - 1
                        });
                    let id = u8::try_from(i).context("more than 256 biomes")?;
                    indices[local] = Some(id);
                    id
                }
            };
            *index = id;
        }
        Ok(grid)
    }

    fn add(&mut self, col: Column) -> Result<()> {
        let [ox, oy, oz] = self.origin;
        let [sx, sy, sz] = self.size;
        let cx = col.x.context("missing chunk X")?;
        let cz = col.z.context("missing chunk Z")?;
        let x0 = (cx * 16 - ox) as usize;
        let z0 = (cz * 16 - oz) as usize;
        let low = *col.sections.keys().next().context("empty column")? * 16;
        let high = (col.sections.keys().next_back().unwrap() + 1) * 16;
        let mut surface = None;
        self.version = self
            .version
            .max(col.version.context("missing chunk DataVersion")?);
        let sky = col.sections.values().any(|s| s.sky.iter().any(|&b| b != 0));
        let block = col
            .sections
            .values()
            .any(|s| s.block.iter().any(|&b| b != 0));
        if !sky || !block {
            self.missing.push(json!([cx, cz, !sky, !block]));
        }
        for base in (0..sy).step_by(16) {
            let bottom = oy + base as i32;
            let s = col.sections.get(&(bottom >> 4));
            let mut ids = Vec::new();
            let mut states = [0u16; 4096];
            if let Some(s) = s {
                for state in &s.states {
                    ids.push(self.palette_id(state)?);
                }
                states = unpack(&s.blocks, bits(s.states.len(), 4));
            } else {
                ids.push(0);
            }
            let biome_grid =
                self.biome_grid(col.sections.get(&(bottom.clamp(low, high - 1) >> 4)))?;
            let sky = s.map_or(&[][..], |s| s.sky.as_slice());
            let block = s.map_or(&[][..], |s| s.block.as_slice());
            if sky.is_empty() && bottom >= low && bottom < high && surface.is_none() {
                surface = Some(col.surface(low, high));
            }
            for y in 0..16 {
                let wy = bottom + y as i32;
                let by = ((wy.clamp(low, high - 1) & 15) >> 2) as usize;
                for z in 0..16 {
                    let start = 4 * (x0 + sx * (z0 + z + sz * (base + y)));
                    let row = &mut self.cells[start..start + 64];
                    for (x, cell) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                        let i = (y << 8) | (z << 4) | x;
                        let id = ids
                            .get(states[i] as usize)
                            .context("invalid block state index")?;
                        let light = if !sky.is_empty() {
                            nibble(sky, i)
                        } else if wy >= high
                            || (wy >= low && surface.as_ref().is_some_and(|s| wy >= s[i & 255]))
                        {
                            15
                        } else {
                            0
                        };
                        cell[..2].copy_from_slice(&id.to_le_bytes());
                        cell[2] = biome_grid[(by << 4) | ((z >> 2) << 2) | (x >> 2)];
                        cell[3] = (light << 4) | nibble(block, i);
                    }
                }
            }
        }
        let inside = |v: &Value| {
            (0..3).all(|axis| {
                let n = v["position"][axis].as_f64().unwrap_or(f64::NAN) - self.origin[axis] as f64;
                n >= 0. && n < self.size[axis] as f64
            })
        };
        self.objects
            .extend(col.block_entities.into_iter().filter(inside));
        self.entities
            .extend(col.entities.into_iter().filter(inside));
        Ok(())
    }
}

/// Open either a save root or its overworld directory. Absent terrain is an
/// error; missing entity-region files and unpopulated sidecars are normal.
pub fn read(save: &Path, origin: [i32; 3], size: [usize; 3]) -> Result<(Value, Vec<u8>)> {
    let mut length = 4usize;
    for (start, n) in origin.into_iter().zip(size) {
        ensure!(
            start % 16 == 0 && n > 0 && n.is_multiple_of(16),
            "expected section-aligned bounds"
        );
        start
            .checked_add(i32::try_from(n)?)
            .context("selection coordinate overflow")?;
        length = length.checked_mul(n).context("selection size overflow")?;
    }
    let modern = save.join("dimensions/minecraft/overworld");
    let world = if modern.join("region").is_dir() {
        modern
    } else {
        save.to_owned()
    };
    let mut terrain = Regions::new(world.join("region"));
    let mut sidecars = Regions::new(world.join("entities"));
    let mut result = Selection {
        origin,
        size,
        cells: Vec::new(),
        palette: vec![air()],
        indices: HashMap::new(),
        biomes: vec![json!("minecraft:plains")],
        missing: Vec::new(),
        objects: Vec::new(),
        entities: Vec::new(),
        version: 0,
    };
    let nz = size[2] / 16;
    let count = size[0] / 16 * nz;
    // Bound temporary decompressed data independently of the selection size.
    for start in (0..count).step_by(32) {
        let mut jobs = Vec::new();
        for i in start..(start + 32).min(count) {
            let cx = origin[0] / 16 + (i / nz) as i32;
            let cz = origin[2] / 16 + (i % nz) as i32;
            let chunk = terrain
                .chunk(cx, cz)
                .with_context(|| format!("reading terrain {cx},{cz}"))?
                .with_context(|| format!("missing terrain chunk {cx},{cz}"))?;
            let entities = sidecars
                .chunk(cx, cz)
                .with_context(|| format!("reading entities {cx},{cz}"))?;
            jobs.push(Job {
                cx,
                cz,
                terrain: chunk,
                entities,
            });
        }
        let columns: Vec<_> = jobs
            .into_par_iter()
            .map(|job| {
                let (cx, cz) = (job.cx, job.cz);
                job.decode()
                    .with_context(|| format!("decoding chunk {cx},{cz}"))
            })
            .collect();
        if result.cells.is_empty() {
            result.cells.try_reserve_exact(length)?;
            result.cells.resize(length, 0);
        }
        for col in columns {
            result.add(col?)?;
        }
    }
    let mut doc = json!({"origin":origin,"size":size,"worldDataVersion":result.version});
    doc["palette"] = Value::Array(result.palette);
    doc["biomeNames"] = Value::Array(result.biomes);
    doc["missingLight"] = Value::Array(result.missing);
    doc["blockEntities"] = Value::Array(result.objects);
    doc["entities"] = Value::Array(result.entities);
    Ok((doc, result.cells))
}

#[cfg(test)]
mod tests;
