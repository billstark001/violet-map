use super::*;
use crate::connections::{Block, Face, Family};
use serde::ser::{SerializeSeq, Serializer};
use std::io::Write;

/// Composed state is a derived cache. Each tile holds only differences from
/// the immutable base; raw Inherit/Clear/Set intent lives in the layers.
#[derive(Default, Clone)]
pub struct Projection {
    tiles: Tiles,
    sources: BTreeMap<u32, Vec<Arc<Section>>>,
}
fn same(a: &[Arc<Section>], b: &[Arc<Section>]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| Arc::ptr_eq(a, b))
}

impl Projection {
    /// Presentation-only cutaway. The result is never refreshed or published.
    /// Preserve the exact connections/states on the remaining visible faces.
    pub fn cutaway(&self, base: &Base, hidden: &BTreeSet<Point>) -> Result<Self> {
        let mut out = self.clone();
        let air: State = Arc::from("air");
        for &p in hidden {
            if self.get(base, p)? == "air" {
                continue;
            }
            let (tile, index) = base.address(p)?;
            if base.original(p)? == "air" {
                if let Some(entries) = out.tiles.get_mut(&tile) {
                    Arc::make_mut(entries).remove(&index);
                }
            } else {
                Arc::make_mut(out.tiles.entry(tile).or_default()).insert(index, air.clone());
            }
        }
        out.tiles.retain(|_, entries| !entries.is_empty());
        Ok(out)
    }

    pub fn len(&self) -> usize {
        self.tiles.values().map(|s| s.len()).sum()
    }
    pub fn is_empty(&self) -> bool {
        self.tiles.is_empty()
    }
    pub fn sections(&self) -> usize {
        self.tiles.len()
    }
    fn raw<'a>(&'a self, base: &'a Base, p: Point) -> Result<&'a str> {
        let (t, i) = base.address(p)?;
        if let Some(v) = self
            .sources
            .get(&t)
            .and_then(|s| s.iter().rev().find_map(|cells| cells.get(&i)))
        {
            Ok(v)
        } else {
            base.original(p)
        }
    }
    pub fn get<'a>(&'a self, base: &'a Base, p: Point) -> Result<&'a str> {
        let (t, i) = base.address(p)?;
        if let Some(v) = self.tiles.get(&t).and_then(|s| s.get(&i)) {
            Ok(v)
        } else {
            base.original(p)
        }
    }
    pub fn refresh(&self, base: &Base, stack: &Stack) -> Result<(Self, usize)> {
        let mut out = Self {
            tiles: self.tiles.clone(),
            sources: BTreeMap::new(),
        };
        for l in &stack.layers {
            if stack.hidden(l) {
                continue;
            }
            for (&t, s) in l.cells.iter().chain(&l.overrides) {
                out.sources.entry(t).or_default().push(s.clone());
            }
        }
        let mut dirty = BTreeSet::new();
        for &t in self.sources.keys().chain(out.sources.keys()) {
            if dirty.contains(&t) {
                continue;
            }
            let old = self.sources.get(&t).map_or(&[][..], Vec::as_slice);
            let new = out.sources.get(&t).map_or(&[][..], Vec::as_slice);
            if !same(old, new) {
                dirty.insert(t);
            }
        }
        // Connection states look across horizontal section boundaries.
        for t in dirty.clone() {
            for side in Face::SIDES {
                let p = base.point(t, 0);
                let q = std::array::from_fn(|i| p[i].saturating_add(16 * side.offset()[i]));
                if let Ok((next, _)) = base.address(q)
                    && out.sources.contains_key(&next)
                {
                    dirty.insert(next);
                }
            }
        }
        let mut normalized: HashMap<State, State> = HashMap::new();
        for &t in &dirty {
            let mut merged = Section::new();
            if let Some(layers) = out.sources.get(&t) {
                for s in layers {
                    merged.extend(s.iter().map(|(i, v)| (*i, v.clone())))
                }
            }
            let mut cells = Section::new();
            for (idx, mut state) in merged {
                let p = base.point(t, idx);
                let block = Block::new(&state);
                if let Some(group) = Family::of(block.kind) {
                    let mut text = format!("{}[", block.kind);
                    for side in Face::SIDES {
                        let face = side.name();
                        // The area beyond the snapshot is unknown. Keep an authored
                        // edge there, or leave it to the registry default.
                        let neighbor = side.step(p).filter(|&q| base.local(q).is_ok());
                        let value = if let Some(q) = neighbor {
                            let linked = group.connects(side, Block::new(out.raw(base, q)?));
                            Some(group.edge(linked, block.property(face)))
                        } else {
                            block.property(face)
                        };
                        if let Some(value) = value {
                            text.push_str(&format!("{face}={value},"));
                        }
                    }
                    if group == Family::Wall
                        && let Some(up) = block.property("up")
                    {
                        text.push_str(&format!("up={up},"));
                    }
                    text.push_str(if block.waterlogged() {
                        "waterlogged=true]"
                    } else {
                        "waterlogged=false]"
                    });
                    state = Arc::from(text);
                }
                let value = if let Some(v) = normalized.get(&state) {
                    v.clone()
                } else {
                    let v: State = Host::normalize(&state)?.into();
                    normalized.insert(state, v.clone());
                    v
                };
                if base.original(p)? != &*value {
                    cells.insert(idx, value);
                }
            }
            if cells.is_empty() {
                out.tiles.remove(&t);
            } else if out.tiles.get(&t).is_none_or(|old| **old != cells) {
                out.tiles.insert(t, Arc::new(cells));
            }
        }
        Ok((out, dirty.len()))
    }
    pub fn rows<'a>(&'a self, base: &'a Base) -> impl Iterator<Item = (Point, &'a str)> {
        self.tiles
            .iter()
            .flat_map(move |(&t, v)| v.iter().map(move |(&i, b)| (base.point(t, i), b.as_ref())))
    }
    /// Include restored base blocks when layers disappear.
    pub fn diff<'a>(&'a self, base: &'a Base, old: &Self) -> Result<Vec<(Point, &'a str)>> {
        let mut result = Vec::new();
        for &t in self
            .tiles
            .keys()
            .chain(old.tiles.keys().filter(|k| !self.tiles.contains_key(k)))
        {
            let current = self.tiles.get(&t);
            let previous = old.tiles.get(&t);
            if let (Some(a), Some(b)) = (current, previous)
                && Arc::ptr_eq(a, b)
            {
                continue;
            }
            if let Some(s) = current {
                for (&i, v) in s.iter() {
                    if previous.and_then(|s| s.get(&i)) != Some(v) {
                        result.push((base.point(t, i), v.as_ref()));
                    }
                }
            }
            if let Some(s) = previous {
                for &i in s.keys() {
                    if current.is_none_or(|s| !s.contains_key(&i)) {
                        let p = base.point(t, i);
                        result.push((p, base.original(p)?));
                    }
                }
            }
        }
        Ok(result)
    }
    pub fn export(&self, base: &Base, old: &Self, mut writer: impl Write) -> Result<usize> {
        let mut rows = self.diff(base, old)?;
        rows.sort_unstable_by_key(|r| r.0);
        writer.write_all(b"{\"changes\":")?;
        let mut json = serde_json::Serializer::new(&mut writer);
        let mut seq = json.serialize_seq(Some(rows.len()))?;
        for &([x, y, z], state) in &rows {
            seq.serialize_element(&(x, y, z, state))?;
        }
        seq.end()?;
        writer.write_all(b"}\n")?;
        Ok(rows.len())
    }
}
