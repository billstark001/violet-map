use super::{
    Replacements, overworld,
    section::{self, Column, Edit},
    world,
};
use anyhow::{Context, Result, bail, ensure};
use flate2::{
    Compression,
    bufread::{GzDecoder, ZlibDecoder},
    write::ZlibEncoder,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

const SECTOR: usize = 4096;
pub type Coord = (i32, i32);

#[derive(Default)]
pub struct Stats {
    pub edits: usize,
    pub columns: usize,
    pub regions: usize,
    pub relit: usize,
    pub materials: BTreeMap<String, usize>,
}

fn slot((x, z): Coord) -> usize {
    ((x & 31) | ((z & 31) << 5)) as usize
}

/// Validate the allocation table before copying or changing any sectors.
fn location(bytes: &[u8], index: usize) -> Result<Option<(usize, usize)>> {
    let loc = u32::from_be_bytes(bytes[index * 4..index * 4 + 4].try_into()?);
    if loc == 0 {
        return Ok(None);
    }
    let start = (loc >> 8) as usize;
    let length = (loc & 255) as usize;
    ensure!(
        start >= 2 && length != 0 && start + length <= bytes.len() / SECTOR,
        "bad location at slot {index}"
    );
    Ok(Some((start, length)))
}

struct Region {
    bytes: Vec<u8>,
    changes: BTreeMap<usize, Vec<u8>>,
}

impl Region {
    fn open(path: &Path) -> Result<Self> {
        let bytes = fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        ensure!(
            bytes.len() >= 2 * SECTOR && bytes.len().is_multiple_of(SECTOR),
            "invalid region size"
        );
        let mut used = vec![false; bytes.len() / SECTOR];
        for index in 0..1024 {
            if let Some((first, n)) = location(&bytes, index)? {
                let sectors = &mut used[first..first + n];
                ensure!(
                    !sectors.contains(&true),
                    "overlapping sectors at slot {index}"
                );
                sectors.fill(true);
            }
        }
        Ok(Self {
            bytes,
            changes: BTreeMap::new(),
        })
    }

    fn update(&mut self, coord: Coord, edits: &Column, stats: &mut Stats) -> Result<bool> {
        let idx = slot(coord);
        let Some((pos, n)) = location(&self.bytes, idx)? else {
            ensure!(edits.is_empty(), "terrain column was not captured");
            return Ok(false);
        };
        let record = &self.bytes[pos * SECTOR..(pos + n) * SECTOR];
        let len = u32::from_be_bytes(record[..4].try_into()?) as usize;
        ensure!((1..=record.len() - 4).contains(&len), "invalid MCA length");
        let data = &record[5..len + 4];
        let (mut chunk, root) = match record[4] {
            1 => world::decode(GzDecoder::new(data))?,
            2 => world::decode(ZlibDecoder::new(data))?,
            3 => world::decode(data)?,
            tag => bail!("unsupported or external terrain record {tag}"),
        };
        if !section::apply(&mut chunk, coord, edits, stats)? {
            return Ok(false);
        }
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
        valence_nbt::to_binary(&chunk, &mut encoder, &root)?;
        let compressed = encoder.finish()?;
        ensure!(
            compressed.len() + 5 <= SECTOR * 255,
            "edited column requires an external file"
        );
        self.changes.insert(idx, compressed);
        Ok(true)
    }

    fn finish(self) -> Result<Vec<u8>> {
        let mut out = Vec::with_capacity(self.bytes.len());
        out.extend_from_slice(&self.bytes[..SECTOR * 2]);
        let timestamp = u32::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_secs(),
        )?;
        for i in 0..1024 {
            let Some((old, n)) = location(&self.bytes, i)? else {
                continue;
            };
            let start = out.len() / SECTOR;
            if let Some(encoded) = self.changes.get(&i) {
                out.extend_from_slice(&(encoded.len() as u32 + 1).to_be_bytes());
                out.push(2);
                out.extend_from_slice(encoded);
                out.resize(out.len().next_multiple_of(SECTOR), 0);
                out[SECTOR + 4 * i..SECTOR + 4 * i + 4].copy_from_slice(&timestamp.to_be_bytes());
            } else {
                // Keep untouched records byte-for-byte, including their
                // original compression type, padding and timestamp.
                out.extend_from_slice(&self.bytes[old * SECTOR..(old + n) * SECTOR]);
            }
            let count = out.len() / SECTOR - start;
            let loc = ((start << 8) | count) as u32;
            out[i * 4..i * 4 + 4].copy_from_slice(&loc.to_be_bytes());
        }
        Ok(out)
    }
}

fn group(coord: Coord) -> Coord {
    (coord.0 >> 5, coord.1 >> 5)
}

pub fn prepare(save: &Path, plan: Vec<Edit>, files: &mut Replacements) -> Result<Stats> {
    let directory = overworld(save);
    let path = |(rx, rz): Coord| directory.join(format!("r.{rx}.{rz}.mca"));
    let mut columns: BTreeMap<Coord, Column> = BTreeMap::new();
    for edit in plan {
        let [x, y, z] = edit.0;
        columns
            .entry((x >> 4, z >> 4))
            .or_default()
            .entry(y >> 4)
            .or_default()
            .push(edit);
    }
    let mut stats = Stats::default();
    let mut regions = BTreeMap::new();
    let mut changed = BTreeSet::new();
    let mut neighbors = BTreeSet::new();
    for (coord @ (x, z), edits) in columns {
        let key = group(coord);
        if let std::collections::btree_map::Entry::Vacant(v) = regions.entry(key) {
            v.insert(Region::open(&save.join(path(key)))?);
        }
        if regions
            .get_mut(&key)
            .unwrap()
            .update(coord, &edits, &mut stats)
            .with_context(|| format!("chunk {x},{z}"))?
        {
            changed.insert(coord);
            for dx in -1..=1 {
                for dz in -1..=1 {
                    neighbors.insert((x + dx, z + dz));
                }
            }
        }
    }
    for &coord in neighbors.difference(&changed) {
        let key = group(coord);
        if let std::collections::btree_map::Entry::Vacant(v) = regions.entry(key) {
            let file = save.join(path(key));
            if !file.try_exists()? || fs::metadata(&file)?.len() == 0 {
                continue;
            }
            v.insert(Region::open(&file)?);
        }
        regions
            .get_mut(&key)
            .unwrap()
            .update(coord, &Column::new(), &mut stats)
            .with_context(|| format!("relighting neighbor {coord:?}"))?;
    }
    for (key, region) in regions {
        if region.changes.is_empty() {
            continue;
        }
        files.insert(path(key), region.finish()?);
        stats.regions += 1;
    }
    Ok(stats)
}
