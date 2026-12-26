//! Entry point for the cold path. The in-memory result can optionally be
//! persisted as an explicit, immutable snapshot, also readable by the JS probe.
use crate::{
    atlas::Atlas,
    mca, model, ms,
    pack::{self, Sources},
    resources,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    time::Instant,
};

/// A per-process working set for a single ordered pack stack. Replacing any
/// layer drops the stack, derived colors, parsed assets and geometry together.
#[derive(Default)]
pub struct Cache {
    stamp: Option<pack::Stamp>,
    packs: Sources,
    pack_hit: bool,
    resources: resources::Cache,
    assets: pack::Cache,
    pub(crate) models: model::Cache,
}

impl Cache {
    /// Rebuild a prepared selection against a larger palette, reusing the same
    /// packs and model cache. Existing cell indices continue to refer to the
    /// original prefix of the palette.
    pub fn refresh_assets(&mut self, doc: &mut Value, paths: &[PathBuf]) -> Result<Atlas> {
        self.bind(paths)?;
        self.resources.prepare(doc, &self.packs)?;
        self.build_atlas(doc)
    }

    fn build_atlas(&mut self, doc: &mut Value) -> Result<Atlas> {
        let mut atlas = Atlas {
            width: 1,
            height: 1,
            pixels: vec![0; 4],
            table: Vec::new(),
        };
        self.packs.apply_cached(doc, &mut atlas, &mut self.assets)?;
        Ok(atlas)
    }
    fn bind(&mut self, paths: &[PathBuf]) -> Result<()> {
        let stamp = pack::Stamp::read(paths)?;
        self.pack_hit = self.stamp.as_ref() == Some(&stamp);
        if !self.pack_hit {
            *self = Self {
                packs: Sources::open(paths)?,
                stamp: Some(stamp),
                ..Self::default()
            };
        }
        self.assets.begin();
        self.models.begin();
        Ok(())
    }

    pub fn stats(&self) -> Value {
        let mut out = self.assets.stats();
        out["packHit"] = json!(self.pack_hit);
        out["bakedModelHits"] = json!(self.models.hits);
        out["bakedModelMisses"] = json!(self.models.misses);
        out
    }
}

/// Bound both entry count and payload size. Reset a full table as a unit,
/// so warm reads need no LRU mutation or locking inside parallel iterators.
pub(crate) struct Entries<K, V, const LIMIT: usize> {
    pub items: HashMap<K, V>,
    bytes: usize,
    pub hits: usize,
    pub misses: usize,
}
impl<K, V, const LIMIT: usize> Default for Entries<K, V, LIMIT> {
    fn default() -> Self {
        Self {
            items: HashMap::new(),
            bytes: 0,
            hits: 0,
            misses: 0,
        }
    }
}
impl<K: Eq + std::hash::Hash, V, const LIMIT: usize> Entries<K, V, LIMIT> {
    pub fn begin(&mut self) {
        self.hits = 0;
        self.misses = 0;
    }
    pub fn insert(&mut self, key: K, value: V, bytes: usize) {
        if bytes > LIMIT {
            return;
        }
        if self.bytes + bytes > LIMIT || self.items.len() >= 8192 {
            self.items.clear();
            self.bytes = 0;
        }
        self.items.insert(key, value);
        self.bytes += bytes;
    }
}

#[derive(Clone, Default)]
pub struct Input {
    pub tower: bool,
    pub save: Option<PathBuf>,
    pub jar: Option<PathBuf>,
    pub region: Option<PathBuf>,
    pub region_inline: Option<Value>,
    pub plan: Option<PathBuf>,
    pub prepare: Option<PathBuf>,
}
pub struct Snapshot {
    pub doc: Value,
    pub bytes: Vec<u8>,
    pub atlas: Atlas,
    pub stats: Value,
}

impl Input {
    pub fn requested(&self) -> bool {
        self.tower
            || self.save.is_some()
            || self.jar.is_some()
            || self.region.is_some()
            || self.region_inline.is_some()
            || self.plan.is_some()
            || self.prepare.is_some()
    }
    fn map(&self) -> Result<(Value, Vec<u8>)> {
        if self.tower {
            ensure!(
                self.save.is_none()
                    && self.region.is_none()
                    && self.region_inline.is_none()
                    && self.plan.is_none(),
                "--tower excludes --save, --region and --plan"
            );
            return Ok(crate::sample::tower());
        }
        let save = self.save.as_deref().context("--save DIR required")?;
        let file;
        let region = if let Some(inline) = &self.region_inline {
            ensure!(self.region.is_none(), "use only one region source");
            inline
        } else {
            let config = self
                .region
                .as_ref()
                .context("--region JSON_FILE required")?;
            file = serde_json::from_slice(
                &fs::read(config).with_context(|| format!("Reading {}", config.display()))?,
            )?;
            &file
        };
        let origin: [i32; 3] = serde_json::from_value(region["origin"].clone())?;
        let size: [usize; 3] = serde_json::from_value(region["size"].clone())?;
        crate::scene::checked_volume(origin, size)?;
        let (mut doc, mut bytes) = mca::read(save, origin, size)?;
        if let Some(path) = &self.plan {
            overlay(&mut doc, &mut bytes, origin, size, crate::plan::read(path)?)?;
        }
        for field in ["camera", "patch", "brush"] {
            if let Some(v) = region.get(field) {
                doc[field] = v.clone();
            }
        }
        if doc["camera"].is_null() {
            let center: [f64; 3] = std::array::from_fn(|i| origin[i] as f64 + size[i] as f64 / 2.);
            let length = *size.iter().max().unwrap() as f64;
            doc["camera"] = json!({"target":center,"eye":[center[0]+length,center[1]+length*0.7,center[2]+length*1.5],"fov":45});
        }
        Ok((doc, bytes))
    }
    pub fn read(&self, packs: &[PathBuf]) -> Result<Snapshot> {
        self.read_cached(packs, &mut Cache::default())
    }
    pub fn read_cached(&self, packs: &[PathBuf], cache: &mut Cache) -> Result<Snapshot> {
        let jar = self.jar.as_ref().context("--jar CLIENT.jar required")?;
        let path_list: Vec<_> = std::iter::once(jar.clone())
            .chain(packs.iter().cloned())
            .collect();
        let start = Instant::now();
        let (map, source) = rayon::join(
            || (self.map(), ms(start, Instant::now())),
            || (cache.bind(&path_list), ms(start, Instant::now())),
        );
        let (mut doc, bytes) = map.0?;
        source.0?;
        let opened = Instant::now();
        cache.resources.prepare(&mut doc, &cache.packs)?;
        let meta = Instant::now();
        let atlas = cache.build_atlas(&mut doc)?;
        let stats = json!({
            "mcaMs":map.1,"openPacksMs":source.1,"registryMs":ms(opened,meta),"atlasMs":ms(meta,Instant::now()),
            "worldDataVersion":doc["worldDataVersion"],"clientVersion":doc["dataVersion"],"clientDataVersion":doc["clientDataVersion"],
            "unregisteredBlocks":doc["unregisteredBlocks"],"origin":doc["origin"],"size":doc["size"],
            "cache":cache.stats(),"planBlocks":doc.get("planBlocks").and_then(Value::as_u64).unwrap_or_default()
        });
        if !self.tower && doc["worldDataVersion"] != doc["clientDataVersion"] {
            eprintln!(
                "Client and world data versions differ. Check source stats for unsupported blocks."
            );
        }
        Ok(Snapshot {
            doc,
            bytes,
            atlas,
            stats,
        })
    }
}

/// Apply to the private MCA selection before collecting model and texture
/// dependencies. This allows a proposal to introduce entirely new blocks.
fn overlay(
    doc: &mut Value,
    bytes: &mut [u8],
    origin: [i32; 3],
    size: [usize; 3],
    edits: Vec<([i32; 3], Value)>,
) -> Result<()> {
    let protected = doc["blockEntities"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| serde_json::from_value::<[i32; 3]>(e["position"].clone()).ok())
        .collect::<std::collections::HashSet<_>>();
    let palette = doc["palette"].as_array_mut().context("missing palette")?;
    let mut ids: HashMap<_, _> = palette
        .iter()
        .enumerate()
        .map(|(i, s)| (s.clone(), i))
        .collect();
    let count = edits.len();
    for (pos, state) in edits {
        ensure!(
            !protected.contains(&pos),
            "plan overlaps block entity at {pos:?}"
        );
        let [x, y, z] = std::array::from_fn(|i| pos[i].wrapping_sub(origin[i]) as usize);
        ensure!(
            x < size[0] && y < size[1] && z < size[2],
            "plan outside selection at {pos:?}"
        );
        let id = *ids.entry(state.clone()).or_insert_with(|| {
            palette.push(state);
            palette.len() - 1
        });
        let offset = 4 * (x + size[0] * (z + size[2] * y));
        bytes[offset..offset + 2].copy_from_slice(
            &u16::try_from(id)
                .context("plan palette overflow")?
                .to_le_bytes(),
        );
    }
    doc["planBlocks"] = json!(count);
    Ok(())
}

impl Snapshot {
    pub fn export(&self, dir: &Path) -> Result<()> {
        fs::create_dir_all(dir)?;
        let create = |name: &str| fs::File::create_new(dir.join(name)).map(BufWriter::new);
        let mut scene = create("scene.json")?;
        serde_json::to_writer(&mut scene, &self.doc)?;
        scene.flush()?;
        let mut cells = create("cells.bin")?;
        cells.write_all(&self.bytes)?;
        cells.flush()?;
        let mut target = create("atlas.png")?;
        let mut enc = png::Encoder::new(&mut target, self.atlas.width, self.atlas.height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::Fastest);
        let mut writer = enc.write_header()?;
        writer.write_image_data(&self.atlas.pixels)?;
        writer.finish()?;
        target.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
