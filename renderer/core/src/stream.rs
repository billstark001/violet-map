//! In-memory, column-at-a-time input for worker and CLI meshing. States,
//! texture IDs and biome colors are stable for the lifetime of a stream.
//! The prepared Scene is an 18-wide query window, not an editable world.
mod palette;
mod water;

use crate::{
    atlas::Atlas,
    camera::Camera,
    instances,
    light::Lighting,
    mca::{self, Column, bits, nibble, unpack},
    model::{self, Baker},
    scene::{Biome, CardinalLighting, Cell, Instance, Scene, State},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

fn air(sky: bool) -> Cell {
    Cell {
        state: 0,
        biome: 0,
        light: if sky { 240 } else { 0 },
    }
}
const MARK_VISIBLE: u8 = 1;
const MARK_DARK: u8 = 2;
const MARK_TERRAIN: u8 = 4;
// The upper four bits hold the potentially sunlit neighbors of a dark
// section, in north/south/west/east order. Missing columns contribute none.
const SIDE_SHIFT: usize = 4;

#[derive(Clone, Copy)]
pub(crate) struct Sections([u8; 256]);

impl Sections {
    fn at(&self, sy: i32) -> u8 {
        self.0
            .get(sy.wrapping_add(128) as usize)
            .copied()
            .unwrap_or(0)
    }
    fn mark(&mut self, sy: i32, flag: u8) {
        self.0[(sy + 128) as usize] |= flag;
    }
}

impl Scene {
    /// A missing SkyLight array is not proof that a section is underground.
    pub fn section_has_sky(&self, sy: i32) -> bool {
        self.stream_sections
            .as_ref()
            .is_none_or(|s| s.at(sy) & MARK_DARK == 0)
    }
    pub fn section_present(&self, sy: i32) -> bool {
        self.stream_sections
            .as_ref()
            .is_none_or(|s| s.at(sy) & (MARK_TERRAIN | MARK_VISIBLE) != 0)
    }
    pub fn section_nonempty(&self, sy: i32) -> bool {
        self.stream_sections
            .as_ref()
            .is_none_or(|s| s.at(sy) & MARK_VISIBLE != 0)
    }
    pub(crate) fn section_sky_sides(&self, sy: i32) -> u8 {
        self.stream_sections
            .as_ref()
            .map_or(15, |s| s.at(sy) >> SIDE_SHIFT)
    }
}

struct Loaded {
    cardinal: CardinalLighting,
    cx: i32,
    cz: i32,
    sky: bool,
    min_sy: i32,
    max_sy: i32,
    terrain_y: i32,
    heights: [i32; 256],
    sections: Sections,
    cells: Vec<Cell>,
    instances: Vec<Instance>,
    conduits: Vec<[i32; 3]>,
    malformed: bool,
}

pub struct Stream {
    /// Only the worker returning camera metadata needs the compact water
    /// runs and biome grid. Every worker retains the same scene cells.
    pub report_climate: bool,
    bundle: Value,
    info: Value,
    ids: HashMap<String, u32>,
    state_ids: HashMap<Value, u16>,
    malformed_states: HashSet<u16>,
    models: model::Cache,
    colors: HashMap<String, Biome>,
    biome_ids: HashMap<String, u8>,
    biome_names: Vec<String>,
    columns: HashMap<String, Loaded>,
    scene: Scene,
    active: Option<String>,
}

impl Stream {
    /// WorkerInit uses straight RGBA8 colormaps. Empty slices mean unavailable.
    pub fn new(mut init: Value, grass: &[u8], foliage: &[u8]) -> Result<Self> {
        ensure!(init.is_object(), "expected worker initialization object");
        let (ids, textures) = palette::textures(&init)?;
        let colors = palette::colors(&init["biomes"], grass, foliage);
        let bundle = init["bundle"].take();
        let info = init["blockInfo"].take();
        let mut baker = Baker::new(&bundle, &ids);
        let air = State::parse(&mca::air(), &info, &ids, &textures, &mut baker, true)?;
        let scene = Scene {
            cardinal: CardinalLighting::default(),
            origin: [0; 3],
            size: [0; 3],
            cells: Vec::new(),
            states: vec![air],
            textures,
            atlas: Atlas {
                width: 0,
                height: 0,
                pixels: Vec::new(),
                table: Vec::new(),
            },
            instances: Vec::new(),
            frame_counts: HashMap::new(),
            biomes: Vec::new(),
            biome_neighbors: 0,
            ao_edges: Vec::new(),
            stream_sections: Some(Sections([0; 256])),
            camera: Camera {
                eye: [0., 0., 1.],
                target: [0.; 3],
                up: None,
                fov: None,
                ortho_height: None,
            },
            patch: Vec::new(),
            brush: Vec::new(),
            initial: HashMap::new(),
            relight: Lighting::Stored,
        };
        let mut stream = Self {
            report_climate: true,
            bundle,
            info,
            ids,
            colors,
            scene,
            state_ids: HashMap::new(),
            malformed_states: HashSet::new(),
            models: model::Cache::default(),
            biome_ids: HashMap::new(),
            biome_names: Vec::new(),
            columns: HashMap::new(),
            active: None,
        };
        stream.intern_biome("minecraft:plains")?;
        Ok(stream)
    }

    pub fn len(&self) -> usize {
        self.columns.len()
    }
    pub fn is_empty(&self) -> bool {
        self.columns.is_empty()
    }

    /// Both section limits are inclusive and include outlying registered models.
    pub fn bounds(&self, key: &str) -> Option<(i32, i32, i32, i32, bool)> {
        let c = self.columns.get(key)?;
        Some((c.cx, c.cz, c.min_sy, c.max_sy, c.sky))
    }

    pub fn heights(&self, key: &str) -> Option<&[i32; 256]> {
        Some(&self.columns.get(key)?.heights)
    }

    pub fn biome_names(&self) -> &[String] {
        &self.biome_names
    }

    fn invalidate(&mut self) {
        if let Some(key) = self.active.take()
            && let Some(col) = self.columns.get_mut(&key)
        {
            col.instances = std::mem::take(&mut self.scene.instances);
        }
    }

    pub fn drop_column(&mut self, key: &str) {
        if self.columns.contains_key(key) {
            self.invalidate();
            self.columns.remove(key);
        }
    }

    pub fn put(
        &mut self,
        key: &str,
        [cx, cz]: [i32; 2],
        sky: bool,
        cardinal: CardinalLighting,
        chunk: &[u8],
        entities: &[u8],
    ) -> Result<Value> {
        let mut col = mca::decode_payload(chunk)?;
        ensure!(col.has_sections, "expected a Java terrain section list");
        if !entities.is_empty()
            && let Ok(sidecar) = mca::decode_payload(entities)
        {
            col.entities.extend(sidecar.entities);
        }
        let mut report = self.put_column(key, cx, cz, sky, col, false)?;
        self.columns.get_mut(key).unwrap().cardinal = cardinal;
        // Retain the old worker's conservative accounting for the scheduler.
        report["estimatedColumnBytes"] = json!(
            report["estimatedColumnBytes"].as_u64().unwrap()
                + (chunk.len() as u64 + entities.len() as u64) * 4
        );
        Ok(report)
    }

    pub fn put_column(
        &mut self,
        key: &str,
        cx: i32,
        cz: i32,
        sky: bool,
        col: Column,
        rebake: bool,
    ) -> Result<Value> {
        ensure!(
            col.x.is_none_or(|x| x == cx) && col.z.is_none_or(|z| z == cz),
            "chunk coordinates differ from request"
        );
        for v in [cx, cz] {
            ensure!(
                (i32::MIN / 16 + 1..i32::MAX / 16).contains(&v),
                "chunk outside supported coordinate range"
            );
        }
        self.invalidate();
        // Temporarily borrow the scene's palette for column-local lighting
        // and instance resolution. The reusable halo allocation stays intact.
        let scratch = std::mem::take(&mut self.scene.cells);
        let staged = self.stage(cx, cz, sky, col, rebake);
        self.scene.cells = scratch;
        let (loaded, report) = staged?;
        self.columns.insert(key.to_owned(), loaded);
        Ok(report)
    }

    fn stage(
        &mut self,
        cx: i32,
        cz: i32,
        sky: bool,
        mut col: Column,
        rebake: bool,
    ) -> Result<(Loaded, Value)> {
        let mut min_sy = *col.sections.keys().next().unwrap_or(&0);
        let mut max_sy = *col.sections.keys().next_back().unwrap_or(&-1);
        ensure!(min_sy >= -128 && max_sy <= 127, "invalid column height");
        let low = min_sy * 16;
        let high = (max_sy + 1) * 16;
        let heights = col.surface(low, high);
        let lowest = *heights.iter().min().unwrap();
        let highest = *heights.iter().max().unwrap();
        let h = (high - low) as usize;
        let bake_sky =
            sky && (rebake || !col.sections.values().any(|s| s.sky.iter().any(|&b| b != 0)));
        let missing_block = !col
            .sections
            .values()
            .any(|s| s.block.iter().any(|&b| b != 0));
        let mut bake_block = rebake;
        let mut sections = Sections([0; 256]);
        let mut malformed = false;
        let mut conduits = Vec::new();
        // The worker's interned IDs are local to its stream. Re-index the
        // 4³ samples per section so cached columns survive a worker restart.
        // One printable UTF-16 unit per cell avoids a large JSON number array.
        let mut names = Vec::new();
        let mut local = [0u16; 256];
        let mut samples = String::with_capacity(if self.report_climate { h * 4 } else { 0 });
        let mut water = String::new();
        let mut cells = vec![air(sky); 256 * h];
        for sy in min_sy..=max_sy {
            sections.mark(sy, MARK_TERRAIN);
            let base = (sy - min_sy) as usize * 4096;
            let target = &mut cells[base..base + 4096];
            let Some(s) = col.sections.get_mut(&sy) else {
                if self.report_climate {
                    samples.extend(std::iter::repeat_n(' ', 64));
                }
                for (i, cell) in target.iter_mut().enumerate() {
                    if sy * 16 + ((i >> 8) as i32) < heights[i & 255] {
                        cell.light = 0;
                    }
                }
                continue;
            };
            ensure!(
                s.states.len() <= 4096 && s.biomes.len() <= 64,
                "palette too large"
            );
            let mut states = Vec::with_capacity(s.states.len());
            // The height scan is complete. Move each palette entry into
            // interning so compact defaults can be filled without a deep copy.
            for value in std::mem::take(&mut s.states) {
                states.push(self.intern_state(value, col.version.is_some_and(|v| v >= 5023))?);
            }
            // With no saved block light and no emissive states, propagating
            // an all-zero channel cannot change a single cell.
            if missing_block && !bake_block {
                bake_block = states
                    .iter()
                    .any(|&id| self.scene.states[id as usize].emit != 0);
            }
            let mut biomes = Vec::with_capacity(s.biomes.len());
            for biome in &s.biomes {
                biomes.push(self.intern_biome(biome.as_str().context("invalid biome")?)?);
            }
            let indices = unpack::<4096>(&s.blocks, bits(states.len(), 4));
            if states
                .iter()
                .any(|&id| self.scene.states[id as usize].conduit.is_some())
            {
                for (i, &slot) in indices.iter().enumerate() {
                    if states
                        .get(slot as usize)
                        .is_some_and(|&id| self.scene.states[id as usize].conduit.is_some())
                    {
                        conduits.push([
                            cx * 16 + (i & 15) as i32,
                            sy * 16 + (i >> 8) as i32,
                            cz * 16 + (i >> 4 & 15) as i32,
                        ]);
                    }
                }
            }
            if !self.malformed_states.is_empty() {
                malformed |= indices.iter().any(|&i| {
                    states
                        .get(i as usize)
                        .is_some_and(|state| self.malformed_states.contains(state))
                });
            }
            let biome_grid = unpack::<64>(&s.biome_ids, bits(biomes.len(), 1));
            if self.report_climate {
                water::append(
                    &mut water,
                    (sy - min_sy) as u8,
                    &states,
                    &self.scene.states,
                    &indices,
                );
                // Only camera climate uses generation status. Keep the saved
                // palette for geometry, even on a partially generated column.
                let climate_biomes = if col.biomes_generated == Some(false) {
                    &[][..]
                } else {
                    biomes.as_slice()
                };
                for index in biome_grid {
                    let Some(&id) = climate_biomes.get(index as usize) else {
                        samples.push(' ');
                        continue;
                    };
                    let code = &mut local[id as usize];
                    if *code == 0 {
                        names.push(id);
                        *code = 32 + names.len() as u16;
                    }
                    samples.push(char::from_u32((*code).into()).unwrap());
                }
            }
            if states.iter().any(|&v| v != 0) {
                sections.mark(sy, MARK_VISIBLE);
            }
            // A missing light array uses the surface map. Only classify the
            // whole section when all 256 columns agree on the fallback.
            let uniform_sky = match s.sky.as_slice() {
                _ if !sky => Some(0),
                [] if sy * 16 + 16 <= lowest => Some(0),
                [] if sy * 16 >= highest => Some(240),
                [] => None,
                data if data.iter().all(|&n| n == 0) => Some(0),
                data if data.len() == 2048 && data.iter().all(|&n| n == 255) => Some(240),
                _ => None,
            };
            if !bake_sky && uniform_sky == Some(0) {
                sections.mark(sy, MARK_DARK);
            }
            if let Some(light) = uniform_sky
                && s.blocks.is_empty()
                && s.biome_ids.is_empty()
                && (s.block.is_empty() || missing_block)
            {
                target.fill(Cell {
                    state: states.first().copied().unwrap_or(0),
                    biome: biomes.first().copied().unwrap_or(0),
                    light,
                });
                continue;
            }
            for (i, cell) in target.iter_mut().enumerate() {
                let by = ((i >> 10) << 4) | (i >> 4 & 12) | (i >> 2 & 3);
                cell.biome = biomes.get(biome_grid[by] as usize).copied().unwrap_or(0);
                cell.state = states.get(indices[i] as usize).copied().unwrap_or(0);
                let light = if !sky {
                    0
                } else if s.sky.is_empty() {
                    if sy * 16 + ((i >> 8) as i32) >= heights[i & 255] {
                        15
                    } else {
                        0
                    }
                } else {
                    nibble(&s.sky, i)
                };
                cell.light = light << 4 | nibble(&s.block, i);
            }
        }
        let scene = &mut self.scene;
        scene.origin = [cx * 16, low, cz * 16];
        scene.size = [16, h, 16];
        scene.cells = cells;
        if h != 0 && (bake_sky || bake_block) {
            scene.light_column(cx, cz, bake_sky, bake_block);
            if bake_sky {
                for (i, section) in scene.cells.as_chunks::<4096>().0.iter().enumerate() {
                    if section.iter().all(|c| c.light < 16) {
                        sections.mark(min_sy + i as i32, MARK_DARK);
                    }
                }
            }
        }
        let surface = heights[136];
        let biome = if h != 0 {
            scene.biome_id([cx * 16 + 8, surface.clamp(low, high - 1), cz * 16 + 8])
        } else {
            0
        };
        let mut baker = Baker::new(&self.bundle, &self.ids).with_cache(&mut self.models);
        let instances = instances::resolve_objects(
            scene,
            &self.bundle["renderers"],
            &col.block_entities,
            &col.entities,
            &self.ids,
            &mut baker,
        )?;
        for instance in &instances {
            let sy = (instance.position[1].floor() as i32).div_euclid(16);
            if min_sy > max_sy {
                min_sy = sy;
                max_sy = sy;
            }
            min_sy = min_sy.min(sy);
            max_sy = max_sy.max(sy);
            sections.mark(sy, MARK_VISIBLE);
        }
        let mut report = json!({
            "surfaceY":surface,"biome":self.biome_names[biome as usize],
            "estimatedColumnBytes":h*256*std::mem::size_of::<Cell>()
                + conduits.capacity()*std::mem::size_of::<[i32; 3]>() + 2048});
        if self.report_climate {
            let palette: Vec<_> = names
                .iter()
                .map(|&id| &self.biome_names[id as usize])
                .collect();
            if names.len() == 1 && !samples.contains(' ') {
                samples.clear();
            }
            report["climate"] =
                json!({"minY":low,"palette":palette,"samples":samples,"water":water});
            if let Some(generated) = col.biomes_generated {
                report["climate"]["biomesGenerated"] = Value::Bool(generated);
            }
        }
        let loaded = Loaded {
            cardinal: CardinalLighting::default(),
            cx,
            cz,
            sky,
            min_sy,
            max_sy,
            terrain_y: low,
            heights,
            sections,
            cells: std::mem::take(&mut scene.cells),
            instances,
            conduits,
            malformed: malformed || baker.malformed,
        };
        Ok((loaded, report))
    }

    /// Reuse one window for both full and LOD requests. Copy full rows only
    /// from the center, strips from edges and one vertical line from corners.
    pub fn prepare(&mut self, key: &str) -> Result<Option<&Scene>> {
        self.prepare_window(key, true)
    }

    /// LOD and map colors do not consult the extra AO or conduit samples.
    pub fn prepare_lod(&mut self, key: &str) -> Result<Option<&Scene>> {
        self.prepare_window(key, false)
    }

    fn prepare_window(&mut self, key: &str, full: bool) -> Result<Option<&Scene>> {
        if self.active.as_deref() == Some(key) && (!full || !self.scene.ao_edges.is_empty()) {
            return Ok(Some(&self.scene));
        }
        let Some((cx, cz, min_sy, max_sy, sky)) = self.bounds(key) else {
            return Ok(None);
        };
        ensure!(
            !self.columns[key].malformed,
            "invalid model element coordinates in {key}"
        );
        self.invalidate();
        let scene = &mut self.scene;
        let origin_y = min_sy * 16 - 1;
        let h = ((max_sy + 1) * 16 - origin_y + 1) as usize;
        scene.origin = [cx * 16 - 1, origin_y, cz * 16 - 1];
        scene.size = [18, h, 18];
        scene.biome_neighbors = 0;
        scene.ao_edges.clear();
        if full {
            scene.ao_edges.resize(h, [[false; 18]; 4]);
        }
        let prefix = key
            .rsplit_once('|')
            .map_or("", |(s, _)| &key[..s.len() + 1]);
        let mut nearby = [None; 9];
        for dz in -1..=1 {
            for dx in -1..=1 {
                let name;
                let neighbor = if dx == 0 && dz == 0 {
                    key
                } else {
                    name = format!("{prefix}{},{}", cx + dx, cz + dz);
                    &name
                };
                if let Some(col) = self.columns.get(neighbor) {
                    nearby[(4 + dx + dz * 3) as usize] = Some(col);
                    scene.biome_neighbors |= 1 << (4 + dx + dz * 3);
                }
            }
        }
        // With a complete neighborhood every cell, including the two
        // vertical caps, will be overwritten. Clear gaps on the frontier.
        if nearby
            .iter()
            .any(|col| col.is_none_or(|c| c.cells.is_empty()))
        {
            scene.cells.clear();
        }
        scene.cells.resize(h * 324, air(sky));
        for (slot, col) in nearby.iter().enumerate() {
            if let Some(col) = col {
                col.copy_into(scene, (slot % 3) as i32 - 1, (slot / 3) as i32 - 1);
            }
        }
        let mut sections = self.columns[key].sections;
        if sky {
            for (side, slot) in [1, 7, 3, 5].into_iter().enumerate() {
                if let Some(neighbor) = nearby[slot].filter(|n| !n.cells.is_empty()) {
                    for sy in min_sy..=max_sy {
                        if neighbor.sections.at(sy) & MARK_DARK == 0 {
                            sections.mark(sy, 1 << (SIDE_SHIFT + side));
                        }
                    }
                }
            }
        }
        // A frame goes one cell beyond the ordinary halo. Resolve only
        // conduit positions, consulting the existing nine column buffers.
        scene.frame_counts.clear();
        if full {
            for &pos in &self.columns[key].conduits {
                let at = |[x, y, z]: [i32; 3]| {
                    let slot = (4 + x.div_euclid(16) - cx + (z.div_euclid(16) - cz) * 3) as usize;
                    let state = nearby[slot]
                        .and_then(|col| {
                            let row = usize::try_from(y - col.terrain_y).ok()?;
                            col.cells
                                .get(row * 256 + (z & 15) as usize * 16 + (x & 15) as usize)
                        })
                        .map_or(0, |cell| cell.state as usize);
                    &scene.states[state]
                };
                if let Some(frame) = &at(pos).conduit {
                    let count = frame.count(pos, at);
                    scene.frame_counts.insert(pos, count);
                }
            }
        }
        let center = self.columns.get_mut(key).unwrap();
        scene.instances = std::mem::take(&mut center.instances);
        scene.stream_sections = Some(sections);
        scene.cardinal = center.cardinal;
        self.active = Some(key.to_owned());
        Ok(Some(scene))
    }
}

impl Loaded {
    fn copy_into(&self, scene: &mut Scene, dx: i32, dz: i32) {
        let strip = |offset| match offset {
            -1 => (0, 15, 1),
            0 => (1, 0, 16),
            _ => (17, 0, 1),
        };
        let (x, src_x, w) = strip(dx);
        let (z, src_z, rows) = strip(dz);
        let h = self.cells.len() / 256;
        if h == 0 {
            return;
        }
        for y in 0..scene.size[1] {
            let local = scene.origin[1] + y as i32 - self.terrain_y;
            let src_y = local.clamp(0, h as i32 - 1) as usize;
            // AO tests the two side blocks one step past the face's light
            // plane. Keep only those bits, retaining the 18-wide LOD window.
            if !scene.ao_edges.is_empty() && (0..h as i32).contains(&local) && (dx != 0 || dz != 0)
            {
                let blocked = |x, z| {
                    let c: Cell = self.cells[src_y * 256 + z * 16 + x];
                    !scene.states[c.state as usize].lighting.light_permeable
                };
                let edges = &mut scene.ao_edges[y];
                if dx != 0 {
                    let edge = &mut edges[2 + usize::from(dx > 0)];
                    for r in 0..rows {
                        edge[z + r] = blocked(if dx < 0 { 14 } else { 1 }, src_z + r);
                    }
                }
                if dz != 0 {
                    let edge = &mut edges[usize::from(dz > 0)];
                    for i in 0..w {
                        edge[x + i] = blocked(src_x + i, if dz < 0 { 14 } else { 1 });
                    }
                }
            }
            for r in 0..rows {
                let first = y * 324 + (z + r) * 18 + x;
                let from = src_y * 256 + (src_z + r) * 16 + src_x;
                if w == 1 && (0..h as i32).contains(&local) {
                    scene.cells[first] = self.cells[from];
                    continue;
                }
                let dst = &mut scene.cells[first..first + w];
                dst.copy_from_slice(&self.cells[from..from + w]);
                if local < 0 || local as usize >= h {
                    for cell in dst {
                        cell.state = 0;
                        cell.light = if local < 0 || !self.sky { 0 } else { 240 };
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
