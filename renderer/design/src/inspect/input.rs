//! File-backed inspections deliberately do not build meshes, load an atlas,
//! or allocate a second dense array when a sparse plan is present.
use super::{Host, Point, Site};
use crate::{snapshot_entities, snapshot_state, state_text, world_version};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashSet},
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::Path,
};
use violet_core::{grid::IndexFormat, plan};

const PAGE: usize = 8192;
// A prime number of slots avoids aliasing successive layers of a power-of-two
// grid. Allocate lazily. Even a multi-gigabyte file uses at most 32 MiB here.
const SLOTS: usize = 4093;

struct Page {
    start: usize,
    bytes: Vec<u8>,
}

struct Pages {
    file: File,
    len: usize,
    slots: Vec<Option<Page>>,
}

impl Pages {
    fn open(path: &Path, len: usize) -> Result<Self> {
        let file = File::open(path).with_context(|| format!("opening {}", path.display()))?;
        ensure!(
            file.metadata()?.len() == len as u64,
            "expected {len} bytes in {}",
            path.display()
        );
        let slots = (0..len.div_ceil(PAGE).min(SLOTS)).map(|_| None).collect();
        Ok(Self { file, len, slots })
    }

    fn page(&mut self, offset: usize) -> Result<&[u8]> {
        let start = offset / PAGE * PAGE;
        let slot = &mut self.slots[offset / PAGE % SLOTS];
        if slot.as_ref().is_none_or(|page| page.start != start) {
            let mut bytes = slot.take().map_or_else(Vec::new, |old| old.bytes);
            bytes.resize(PAGE.min(self.len - start), 0);
            self.file.seek(SeekFrom::Start(start as u64))?;
            self.file.read_exact(&mut bytes)?;
            *slot = Some(Page { start, bytes });
        }
        Ok(&slot.as_ref().unwrap().bytes)
    }
}

#[derive(Clone, Copy)]
enum Layout {
    Snapshot,
    Volume(IndexFormat),
}

impl Layout {
    fn stride(self) -> usize {
        match self {
            Self::Snapshot => 4,
            Self::Volume(format) => format.stride(),
        }
    }

    #[inline]
    fn index(self, bytes: &[u8], cell: usize) -> usize {
        match self {
            Self::Snapshot => IndexFormat::U16le.index(bytes, 2 * cell),
            Self::Volume(format) => format.index(bytes, cell),
        }
    }
}

pub struct Input {
    origin: Point,
    size: [usize; 3],
    version: Option<i64>,
    layout: Layout,
    data: RefCell<Pages>,
    palette: Vec<String>,
    entities: HashSet<Point>,
    overlay: BTreeMap<usize, String>,
}

impl Input {
    /// Prefer a renderer snapshot if both formats are present.
    pub fn open(dir: &Path) -> Result<Self> {
        let snapshot = dir.join("scene.json").try_exists()?;
        let (metadata, data) = if snapshot {
            ("scene.json", "cells.bin")
        } else {
            ("world.json", "blocks.bin")
        };
        let raw = fs::read(dir.join(metadata)).with_context(|| format!("reading {metadata}"))?;
        let doc: Value = serde_json::from_slice(raw.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&raw))?;
        let origin: Point = serde_json::from_value(doc["origin"].clone())?;
        let size: [usize; 3] = serde_json::from_value(doc["size"].clone())?;
        let layout = if snapshot {
            Layout::Snapshot
        } else {
            let format = doc
                .get("format")
                .cloned()
                .map(serde_json::from_value)
                .transpose()?
                .unwrap_or_default();
            Layout::Volume(format)
        };
        let mut len = layout.stride();
        for (start, extent) in origin.into_iter().zip(size) {
            ensure!(
                extent > 0 && start.checked_add(i32::try_from(extent)?).is_some(),
                "invalid grid bounds"
            );
            len = len
                .checked_mul(extent)
                .context("grid byte length overflow")?;
        }
        let entries = doc["palette"].as_array().context("missing palette")?;
        ensure!(!entries.is_empty(), "empty palette");
        let palette = entries
            .iter()
            .map(|entry| {
                if snapshot {
                    snapshot_state(entry)
                } else {
                    Host::normalize(
                        entry
                            .as_str()
                            .context("expected a volume palette of block names")?,
                    )
                }
            })
            .collect::<Result<Vec<_>>>()?;
        if !snapshot {
            ensure!(palette[0] == "air", "volume palette entry zero must be air");
        }
        let version = world_version(&doc)?;
        let entities = if snapshot {
            snapshot_entities(&doc)?
        } else {
            let mut positions = HashSet::new();
            if let Some(list) = doc.get("signs") {
                for item in list.as_array().context("invalid sign list")? {
                    let mut p: Point = serde_json::from_value(item["pos"].clone())?;
                    for (v, start) in p.iter_mut().zip(origin) {
                        *v = v.checked_add(start).context("sign position overflow")?;
                    }
                    positions.insert(p);
                }
            }
            positions
        };
        Ok(Self {
            origin,
            size,
            version,
            layout,
            data: RefCell::new(Pages::open(&dir.join(data), len)?),
            palette,
            entities,
            overlay: BTreeMap::new(),
        })
    }

    pub fn with_plan(mut self, path: &Path) -> Result<Self> {
        for (p, state) in plan::read_overlay(path)? {
            let value = state_text(&state)?;
            let index = self.offset(p)?;
            if self.original(p)? == value {
                self.overlay.remove(&index);
            } else {
                ensure!(
                    !self.entities.contains(&p),
                    "protected block entity at {p:?}"
                );
                self.overlay.insert(index, value);
            }
        }
        Ok(self)
    }

    fn offset(&self, p: Point) -> Result<usize> {
        ensure!(self.contains(p), "outside selection {p:?}");
        let [x, y, z] = std::array::from_fn(|i| (p[i] - self.origin[i]) as usize);
        Ok(x + self.size[0] * (z + self.size[2] * y))
    }

    fn point(&self, i: usize) -> Point {
        let [w, _, d] = self.size;
        let [x, y, z] = self.origin;
        [
            x + (i % w) as i32,
            y + (i / w / d) as i32,
            z + (i / w % d) as i32,
        ]
    }

    fn lookup(&self, raw: usize, cell: usize) -> Result<&str> {
        Ok(self
            .palette
            .get(raw)
            .with_context(|| format!("unknown palette index {raw} at {:?}", self.point(cell)))?)
    }

    fn read(&self, cell: usize) -> Result<&str> {
        let stride = self.layout.stride();
        let byte = cell * stride;
        let mut data = self.data.borrow_mut();
        let raw = self.layout.index(data.page(byte)?, byte % PAGE / stride);
        self.lookup(raw, cell)
    }

    /// Compare logical states, ignoring palette order, biome and light bytes.
    /// Scan both original grids in X/Z/Y order and merge the sorted edits.
    /// Never use the exporter to reconstruct the expected result.
    pub fn verify(&self, after: &Input) -> Result<Value> {
        ensure!(
            self.origin == after.origin && self.size == after.size && self.version == after.version,
            "different selection or world versions"
        );
        ensure!(
            after.overlay.is_empty(),
            "expected an unmodified exported grid"
        );
        let volume = self.size.iter().product::<usize>();
        let mut expected = self.overlay.iter().peekable();
        let mut actual = after.data.borrow_mut();
        let mut mismatches = 0usize;
        let mut examples = Vec::new();
        let stride = self.layout.stride();
        let other_stride = after.layout.stride();
        let chunk = PAGE / stride.max(other_stride);
        let mut before = self
            .data
            .try_borrow_mut()
            .context("open the exported grid separately")?;
        for start in (0..volume).step_by(chunk) {
            let left = before.page(start * stride)?;
            let right = actual.page(start * other_stride)?;
            for i in start..volume.min(start + chunk) {
                let a = if let Some((_, value)) = expected.next_if(|(key, _)| **key == i) {
                    value.as_str()
                } else {
                    self.lookup(self.layout.index(left, i % (PAGE / stride)), i)?
                };
                let b = after.lookup(after.layout.index(right, i % (PAGE / other_stride)), i)?;
                if a != b {
                    mismatches += 1;
                    if examples.len() < 8 {
                        examples.push(json!({"at":self.point(i),"expected":a,"actual":b}));
                    }
                }
            }
        }
        let entities = self.entities == after.entities;
        Ok(json!({
            "equal":mismatches==0 && entities,"volume":volume,"changes":self.overlay.len(),
            "mismatches":mismatches,"examples":examples,"blockEntityPositionsMatch":entities,
            "blockEntities":after.entities.len(),
        }))
    }
}

impl Site for Input {
    fn origin(&self) -> Point {
        self.origin
    }
    fn size(&self) -> [usize; 3] {
        self.size
    }
    fn get(&self, p: Point) -> Result<&str> {
        let i = self.offset(p)?;
        match self.overlay.get(&i) {
            Some(s) => Ok(s),
            None => self.read(i),
        }
    }
    fn original(&self, p: Point) -> Result<&str> {
        self.read(self.offset(p)?)
    }
    fn changes(&self) -> Result<Vec<Point>> {
        Ok(self.overlay.keys().map(|&i| self.point(i)).collect())
    }
}
