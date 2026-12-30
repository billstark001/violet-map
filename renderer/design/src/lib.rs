//! Sparse, non-destructive edits over a read-only Violet snapshot.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::Path,
    sync::Arc,
};

pub mod brushes;
mod component;
pub mod connections;
pub mod inspect;
pub mod materials;
pub use component::ComponentCache;
pub type Point = [i32; 3];
pub type State = Arc<str>;
pub type Grid = HashMap<Point, State>;
type Section = BTreeMap<u16, State>;
type Tiles = BTreeMap<u32, Arc<Section>>;

pub fn state_text(state: &Value) -> Result<String> {
    let id = state["name"].as_str().context("block state has no name")?;
    let mut name = id.strip_prefix("minecraft:").unwrap_or(id).to_owned();
    if let Some(map) = state["properties"].as_object().filter(|m| !m.is_empty()) {
        let mut pairs = map
            .iter()
            .map(|(k, v)| Ok(format!("{}={}", k, v.as_str().context("bad property")?)))
            .collect::<Result<Vec<_>>>()?;
        pairs.sort_unstable();
        name.push('[');
        name.push_str(&pairs.join(","));
        name.push(']');
    }
    Ok(name)
}

/// Snapshots can also come from other versions and contain custom blocks.
/// Fill known defaults without discarding unrecognized palette entries.
fn snapshot_state(entry: &Value) -> Result<String> {
    let mut state = entry.clone();
    if state["properties"].is_null() {
        state
            .as_object_mut()
            .context("invalid palette entry")?
            .insert("properties".into(), Value::Object(Default::default()));
    }
    ensure!(
        state["properties"].is_object(),
        "invalid palette properties"
    );
    let name = state["name"].as_str().context("missing palette name")?;
    ensure!(!name.is_empty(), "empty palette name");
    if !name.contains(':') {
        state["name"] = Value::String(format!("minecraft:{name}"));
    }
    violet_core::resources::fill_defaults(&mut state)?;
    state_text(&state)
}

fn world_version(doc: &Value) -> Result<Option<i64>> {
    // Some built-in scenes have no world version.
    doc.get("worldDataVersion")
        .map(|v| v.as_i64().context("expected integer worldDataVersion"))
        .transpose()
}

fn snapshot_entities(doc: &Value) -> Result<HashSet<Point>> {
    doc["blockEntities"]
        .as_array()
        .context("missing or invalid blockEntities")?
        .iter()
        .map(|e| serde_json::from_value(e["position"].clone()))
        .collect::<Result<_, _>>()
        .context("expected block entity positions")
}

#[derive(Debug)]
pub struct Base {
    pub camera: Option<violet_core::camera::Camera>,
    pub origin: Point,
    pub size: [usize; 3],
    pub fingerprint: String,
    pub data_version: Option<i64>,
    palette: Vec<String>,
    protected: HashSet<Point>,
    pub cells: Vec<u8>,
}
impl Base {
    pub fn read(path: &Path) -> Result<Self> {
        let raw = std::fs::read(path.join("scene.json"))?;
        let doc: Value = serde_json::from_slice(raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&raw))?;
        let cells = std::fs::read(path.join("cells.bin"))?;
        let origin = serde_json::from_value(doc["origin"].clone())?;
        let size = serde_json::from_value(doc["size"].clone())?;
        let len = volume(origin, size)?;
        ensure!(cells.len() == 4 * len, "invalid snapshot length");
        let palette = doc["palette"]
            .as_array()
            .context("missing palette")?
            .iter()
            .map(snapshot_state)
            .collect::<Result<Vec<_>>>()?;
        ensure!(!palette.is_empty(), "empty palette");
        let protected = snapshot_entities(&doc)?;
        let mut hash = blake3::Hasher::new();
        hash.update(&raw);
        hash.update(&cells);
        Ok(Self {
            camera: doc
                .get("camera")
                .and_then(|v| serde_json::from_value(v.clone()).ok()),
            origin,
            size,
            data_version: world_version(&doc)?,
            fingerprint: hash.finalize().to_hex().to_string(),
            cells,
            palette,
            protected,
        })
    }
    pub fn blank(origin: Point, size: [usize; 3]) -> Result<Self> {
        volume(origin, size)?;
        Ok(Self {
            camera: None,
            origin,
            size,
            data_version: None,
            fingerprint: format!("empty/{origin:?}/{size:?}"),
            cells: vec![],
            palette: vec!["air".into()],
            protected: HashSet::new(),
        })
    }
    fn local(&self, p: Point) -> Result<[usize; 3]> {
        let n = std::array::from_fn(|i| p[i].wrapping_sub(self.origin[i]) as usize);
        ensure!(
            (0..3).all(|i| n[i] < self.size[i]),
            "outside selection {p:?}"
        );
        Ok(n)
    }
    pub fn original(&self, p: Point) -> Result<&str> {
        let [x, y, z] = self.local(p)?;
        if self.cells.is_empty() {
            return Ok("air");
        }
        let i = 4 * (x + self.size[0] * (z + self.size[2] * y));
        let idx = u16::from_le_bytes([self.cells[i], self.cells[i + 1]]);
        Ok(self
            .palette
            .get(idx as usize)
            .context("bad snapshot palette index")?)
    }
    fn address(&self, p: Point) -> Result<(u32, u16)> {
        let [x, y, z] = self.local(p)?;
        let tile = (x >> 4)
            + self.size[0].div_ceil(16) * ((z >> 4) + self.size[2].div_ceil(16) * (y >> 4));
        Ok((
            tile as u32,
            ((x & 15) | ((z & 15) << 4) | ((y & 15) << 8)) as u16,
        ))
    }
    fn point(&self, tile: u32, idx: u16) -> Point {
        let w = self.size[0].div_ceil(16) as i64;
        let d = self.size[2].div_ceil(16) as i64;
        let t = i64::from(tile);
        let coords = [t % w, t / w / d, t / w % d];
        let offset = [idx & 15, idx >> 8, (idx >> 4) & 15];
        std::array::from_fn(|i| {
            (i64::from(self.origin[i]) + coords[i] * 16 + i64::from(offset[i])) as i32
        })
    }
}
fn volume(origin: Point, size: [usize; 3]) -> Result<usize> {
    let mut n = 1usize;
    for i in 0..3 {
        ensure!(
            size[i] > 0 && size[i] <= 65536 && origin[i].checked_add(size[i] as i32).is_some(),
            "invalid design bounds"
        );
        n = n.checked_mul(size[i]).context("volume overflow")?;
    }
    ensure!(n <= 128 << 20, "snapshot exceeds 128 Mi cells");
    Ok(n)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Flags {
    pub hidden: bool,
    pub locked: bool,
    pub tags: BTreeSet<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Layer {
    pub name: String,
    pub group: String,
    pub flags: Flags,
    pub generated: bool,
    cells: Tiles,
    // Hand edits to procedural layers survive regeneration.
    overrides: Tiles,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reserve {
    pub label: String,
    pub lo: Point,
    pub hi: Point,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stack {
    pub layers: Vec<Layer>,
    pub groups: BTreeMap<String, Flags>,
    pub reserves: Vec<Reserve>,
}
pub fn inside(group: &str, parent: &str) -> bool {
    parent.is_empty()
        || group == parent
        || group
            .strip_prefix(parent)
            .is_some_and(|tail| tail.starts_with('/'))
}
impl Stack {
    pub fn is_protected(&self, base: &Base, p: Point) -> bool {
        base.protected.contains(&p) || self.protected(p).is_some()
    }
    pub fn hidden(&self, l: &Layer) -> bool {
        l.flags.hidden
            || self
                .groups
                .iter()
                .any(|(g, f)| f.hidden && inside(&l.group, g))
    }
    pub fn locked(&self, l: &Layer) -> bool {
        l.flags.locked
            || self
                .groups
                .iter()
                .any(|(g, f)| f.locked && inside(&l.group, g))
    }
    fn protected(&self, p: Point) -> Option<&Reserve> {
        self.reserves
            .iter()
            .find(|r| (0..3).all(|i| p[i] >= r.lo[i] && p[i] <= r.hi[i]))
    }
    fn register(&mut self, group: &str) -> Result<()> {
        ensure!(group.len() <= 512, "group name too long");
        if !group.is_empty() {
            for s in group.split('/') {
                ensure!(
                    !s.trim().is_empty() && !matches!(s, "." | ".."),
                    "invalid group path"
                );
            }
            for (i, _) in group.match_indices('/') {
                self.groups.entry(group[..i].to_owned()).or_default();
            }
            self.groups.entry(group.to_owned()).or_default();
        }
        Ok(())
    }
    pub fn raw(&self, base: &Base) -> Grid {
        let mut grid = Grid::new();
        for layer in &self.layers {
            if self.hidden(layer) {
                continue;
            }
            for (tile, section) in layer.cells.iter().chain(&layer.overrides) {
                for (&idx, state) in section.iter() {
                    grid.insert(base.point(*tile, idx), state.clone());
                }
            }
        }
        grid
    }
}
impl Layer {
    pub fn count(&self) -> usize {
        self.cells.values().map(|v| v.len()).sum::<usize>()
            + self
                .overrides
                .iter()
                .map(|(k, v)| {
                    v.keys()
                        .filter(|i| !self.cells.get(k).is_some_and(|s| s.contains_key(*i)))
                        .count()
                })
                .sum::<usize>()
    }
    pub fn at(&self, base: &Base, p: Point) -> Option<&str> {
        let (t, i) = base.address(p).ok()?;
        self.overrides
            .get(&t)
            .and_then(|s| s.get(&i))
            .or_else(|| self.cells.get(&t)?.get(&i))
            .map(AsRef::as_ref)
    }
}

/// A short-lived command buffer. The caller publishes the stack only on success.
pub struct Host {
    pub base: Arc<Base>,
    pub stack: Stack,
    pub(crate) tools: brushes::Tools,
    current: Option<usize>,
    grid: Grid,
    intern: HashMap<String, State>,
    budget: usize,
    generating: bool,
    memo: component::Memo,
}
impl Host {
    pub fn new(base: Arc<Base>) -> Self {
        Self {
            base,
            stack: Stack::default(),
            tools: brushes::Tools::default(),
            current: None,
            grid: Grid::new(),
            intern: HashMap::new(),
            budget: 16 << 20,
            generating: true,
            memo: component::Memo::default(),
        }
    }
    pub fn empty(origin: Point, size: [usize; 3]) -> Result<Self> {
        Ok(Self::new(Arc::new(Base::blank(origin, size)?)))
    }
    pub fn bounds(&self) -> (Point, Point) {
        (
            self.base.origin,
            std::array::from_fn(|i| self.base.origin[i] + self.base.size[i] as i32 - 1),
        )
    }
    pub fn charge(&mut self, n: usize) -> Result<()> {
        self.budget = self
            .budget
            .checked_sub(n)
            .context("design operation budget exhausted")?;
        Ok(())
    }
    pub fn layer(&mut self, name: &str, group: &str) -> Result<()> {
        ensure!(
            !name.trim().is_empty() && name.len() <= 256,
            "invalid layer name"
        );
        let i = if let Some(i) = self.stack.layers.iter().position(|l| l.name == name) {
            ensure!(
                self.stack.layers[i].group == group,
                "layer {name} already in a different group"
            );
            i
        } else {
            ensure!(
                !self
                    .stack
                    .groups
                    .iter()
                    .any(|(k, f)| f.locked && inside(group, k)),
                "locked group {group}"
            );
            self.stack.register(group)?;
            self.stack.layers.push(Layer {
                name: name.to_owned(),
                group: group.to_owned(),
                flags: Flags::default(),
                generated: self.generating,
                cells: Tiles::new(),
                overrides: Tiles::new(),
            });
            self.stack.layers.len() - 1
        };
        ensure!(
            !self.stack.locked(&self.stack.layers[i]),
            "locked layer {name}"
        );
        self.memo.check_layer(i, self.stack.layers.len())?;
        self.current = Some(i);
        Ok(())
    }
    pub fn get(&self, p: Point) -> Result<&str> {
        let value = match self.grid.get(&p) {
            Some(v) => v.as_ref(),
            None => self.original(p)?,
        };
        self.memo.read(p, value);
        Ok(value)
    }
    pub fn original(&self, p: Point) -> Result<&str> {
        self.base.original(p)
    }
    pub fn is_protected(&self, p: Point) -> bool {
        self.stack.is_protected(&self.base, p)
    }
    pub fn protect(&mut self, label: &str, a: Point, b: Point) -> Result<()> {
        ensure!(
            self.stack.reserves.len() < 1024,
            "too many protected regions"
        );
        let reserve = Reserve {
            label: label.to_owned(),
            lo: std::array::from_fn(|i| a[i].min(b[i])),
            hi: std::array::from_fn(|i| a[i].max(b[i])),
        };
        ensure!(
            !self
                .grid
                .keys()
                .any(|p| (0..3).all(|i| p[i] >= reserve.lo[i] && p[i] <= reserve.hi[i])),
            "region {label} already contains edits"
        );
        self.stack.reserves.push(reserve);
        Ok(())
    }
    pub fn put(&mut self, p: Point, block: &str) -> Result<()> {
        self.charge(1)?;
        let block = block.strip_prefix("minecraft:").unwrap_or(block);
        let (tile, idx) = self.base.address(p)?;
        if self.base.protected.contains(&p) {
            anyhow::bail!("protected block entity at {p:?}")
        }
        if let Some(r) = self.stack.protected(p) {
            anyhow::bail!("inside {} at {p:?}", r.label)
        }
        if self.current.is_none() {
            self.layer("default", "")?
        }
        let layer = &mut self.stack.layers[self.current.unwrap()];
        let value = if let Some(v) = self.intern.get(block) {
            v.clone()
        } else {
            Self::normalize(block)?;
            let s: State = Arc::from(block);
            self.intern.insert(block.to_owned(), s.clone());
            s
        };
        let tiles = if self.generating || !layer.generated {
            &mut layer.cells
        } else {
            &mut layer.overrides
        };
        Arc::make_mut(tiles.entry(tile).or_default()).insert(idx, value.clone());
        self.memo.write(p);
        self.grid.insert(p, value);
        Ok(())
    }
    // Keep the author's spelling available through get(), but don't count a
    // missing default or reordered property as an edit. The base is canonical.
    fn differs(original: &str, staged: &str) -> bool {
        original != staged
            && (connections::Block::new(original).kind != connections::Block::new(staged).kind
                || Self::normalize(staged).as_deref().ok() != Some(original))
    }
    pub fn changed(&self, p: Point) -> Result<bool> {
        Ok(Self::differs(self.original(p)?, self.get(p)?))
    }
    pub fn changes(&self) -> impl Iterator<Item = (Point, &str)> {
        self.grid.iter().filter_map(|(&p, v)| {
            self.base
                .original(p)
                .map_or(true, |before| Self::differs(before, v))
                .then_some((p, v.as_ref()))
        })
    }
    pub fn normalize(block: &str) -> Result<String> {
        state_text(&violet_core::plan::parse_state(block)?)
    }
    pub fn brush(&mut self, spec: Value) -> Result<Value> {
        brushes::apply(self, &spec)
    }
}

mod compose;
pub use compose::Projection;
mod document;
pub use document::{Book, Design};

impl Stack {
    pub fn find(&self, name: &str) -> Result<usize> {
        self.layers
            .iter()
            .position(|l| l.name == name)
            .with_context(|| format!("unknown layer: {name}"))
    }
    pub fn validate(&self, base: &Base) -> Result<()> {
        let mut seen = HashSet::new();
        let mut states = HashSet::new();
        let mut hierarchy = Stack::default();
        for g in self.groups.keys() {
            hierarchy.register(g)?;
        }
        ensure!(
            hierarchy.groups.keys().eq(self.groups.keys()),
            "incomplete group hierarchy"
        );
        ensure!(
            self.reserves.len() <= 1024
                && self
                    .reserves
                    .iter()
                    .all(|r| (0..3).all(|i| r.lo[i] <= r.hi[i])),
            "invalid protected region"
        );
        for l in &self.layers {
            ensure!(
                !l.name.trim().is_empty()
                    && l.name.len() <= 256
                    && (l.generated || l.overrides.is_empty()),
                "invalid layer"
            );
            ensure!(seen.insert(&l.name), "duplicate layer {}", l.name);
            ensure!(
                l.group.is_empty() || self.groups.contains_key(&l.group),
                "missing group"
            );
            for (&tile, s) in l.cells.iter().chain(&l.overrides) {
                for (&i, v) in s.iter() {
                    let p = base.point(tile, i);
                    ensure!(
                        base.address(p)? == (tile, i) && i < 4096,
                        "invalid tile data"
                    );
                    ensure!(
                        !base.protected.contains(&p) && self.protected(p).is_none(),
                        "protected position {p:?}"
                    );
                    if states.insert(v) {
                        Host::normalize(v)?;
                    }
                }
            }
        }
        Ok(())
    }
    pub fn selected(
        &self,
        layer: Option<&str>,
        group: Option<&str>,
        tag: Option<&str>,
    ) -> Result<Self> {
        if let Some(name) = layer {
            self.find(name)?;
        }
        if let Some(g) = group {
            ensure!(self.groups.contains_key(g), "unknown group {g}");
        }
        let mut result = self.clone();
        result.layers.retain(|l| {
            layer.is_none_or(|n| l.name == n)
                && group.is_none_or(|g| inside(&l.group, g))
                && tag.is_none_or(|t| {
                    l.flags.tags.contains(t)
                        || self
                            .groups
                            .iter()
                            .any(|(g, f)| inside(&l.group, g) && f.tags.contains(t))
                })
        });
        Ok(result)
    }
    pub fn flags_mut(&mut self, layer: Option<&str>, group: Option<&str>) -> Result<&mut Flags> {
        match (layer, group) {
            (Some(name), None) => {
                let i = self.find(name)?;
                Ok(&mut self.layers[i].flags)
            }
            (None, Some(name)) => self.groups.get_mut(name).context("unknown group"),
            _ => anyhow::bail!("provide exactly one layer or group"),
        }
    }
    pub fn move_layer(
        &mut self,
        name: &str,
        group: Option<&str>,
        index: Option<usize>,
    ) -> Result<()> {
        let i = self.find(name)?;
        let to = index.unwrap_or(i);
        ensure!(to < self.layers.len(), "index outside stack");
        ensure!(
            !self.layers[i.min(to)..=i.max(to)]
                .iter()
                .any(|l| self.locked(l)),
            "cannot move locked layers"
        );
        if let Some(g) = group {
            ensure!(
                !self.groups.iter().any(|(k, f)| inside(g, k) && f.locked),
                "locked group"
            );
            self.register(g)?;
            self.layers[i].group = g.to_string();
        }
        let item = self.layers.remove(i);
        self.layers.insert(to, item);
        Ok(())
    }
    pub fn inherit(&mut self, base: &Base, name: &str, p: Point) -> Result<()> {
        let i = self.find(name)?;
        ensure!(!self.locked(&self.layers[i]), "locked layer {name}");
        let layer = &mut self.layers[i];
        let (tile, idx) = base.address(p)?;
        let tiles = if layer.generated {
            &mut layer.overrides
        } else {
            &mut layer.cells
        };
        if let Some(s) = tiles.get_mut(&tile) {
            Arc::make_mut(s).remove(&idx);
            if s.is_empty() {
                tiles.remove(&tile);
            }
        }
        Ok(())
    }
    /// Re-evaluate a script without losing manual layers, visibility, ordering or overrides.
    pub fn regenerate(&self, mut fresh: Self) -> Result<Self> {
        for (k, v) in &self.groups {
            fresh.groups.insert(k.clone(), v.clone());
        }
        let mut ordered = Vec::new();
        for old in &self.layers {
            if !old.generated {
                ensure!(
                    fresh.find(&old.name).is_err(),
                    "generated layer shadows manual layer {}",
                    old.name
                );
                ordered.push(old.clone());
                continue;
            }
            let Ok(i) = fresh.find(&old.name) else {
                ensure!(
                    !self.locked(old) && old.overrides.is_empty(),
                    "would remove locked or hand-edited layer {}",
                    old.name
                );
                continue;
            };
            let mut l = fresh.layers.remove(i);
            l.flags = old.flags.clone();
            l.group = old.group.clone();
            l.overrides = old.overrides.clone();
            ensure!(
                !self.locked(old) || l.cells == old.cells,
                "regeneration changes locked layer {}",
                l.name
            );
            for (tile, new) in &mut l.cells {
                if let Some(s) = old.cells.get(tile)
                    && s == new
                {
                    *new = s.clone()
                }
            }
            ordered.push(l);
        }
        for l in &fresh.layers {
            ensure!(!fresh.locked(l), "new layer in locked group {}", l.group);
        }
        ordered.append(&mut fresh.layers);
        fresh.layers = ordered;
        Ok(fresh)
    }
}
impl Host {
    pub fn edit(base: Arc<Base>, stack: &Stack, tools: brushes::Tools) -> Self {
        let grid = stack.raw(&base);
        Self {
            grid,
            stack: stack.clone(),
            generating: false,
            tools,
            ..Self::new(base)
        }
    }
    pub fn into_edits(self) -> (Stack, brushes::Tools) {
        (self.stack, self.tools)
    }
}

mod report;
pub use report::export_bundle;
#[cfg(test)]
mod tests;
