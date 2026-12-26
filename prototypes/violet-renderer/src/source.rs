//! Entry point for the cold path. The in-memory result can optionally be
//! persisted as an explicit, immutable snapshot, also readable by the JS probe.
use crate::{atlas::Atlas, mca, ms, pack::Sources, resources};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    time::Instant,
};

#[derive(Default)]
pub struct Input {
    pub tower: bool,
    pub save: Option<PathBuf>,
    pub jar: Option<PathBuf>,
    pub region: Option<PathBuf>,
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
            || self.prepare.is_some()
    }
    fn map(&self) -> Result<(Value, Vec<u8>)> {
        if self.tower {
            ensure!(
                self.save.is_none() && self.region.is_none(),
                "--tower excludes --save and --region"
            );
            return Ok(crate::sample::tower());
        }
        let save = self.save.as_deref().context("--save DIR required")?;
        let config = self
            .region
            .as_ref()
            .context("--region JSON_FILE required")?;

        let region: Value = serde_json::from_slice(
            &fs::read(config).with_context(|| format!("Reading {}", config.display()))?,
        )?;
        let origin: [i32; 3] = serde_json::from_value(region["origin"].clone())?;
        let size: [usize; 3] = serde_json::from_value(region["size"].clone())?;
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
            volume = volume.checked_mul(n).context("volume overflow")?;
        }
        ensure!(volume <= 128 * 1024 * 1024, "scene exceeds 128 Mi voxels");
        let (mut doc, bytes) = mca::read(save, origin, size)?;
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
        let jar = self.jar.as_ref().context("--jar CLIENT.jar required")?;
        let path_list: Vec<_> = std::iter::once(jar.clone())
            .chain(packs.iter().cloned())
            .collect();
        let start = Instant::now();
        let (map, source) = rayon::join(
            || (self.map(), ms(start, Instant::now())),
            || (Sources::open(&path_list), ms(start, Instant::now())),
        );
        let (mut doc, bytes) = map.0?;
        let source_pack = source.0?;
        let opened = Instant::now();
        let extras = source_pack.extras(&resources::keys(&doc)?)?;
        resources::prepare(&mut doc, &extras)?;
        let meta = Instant::now();
        let mut atlas = Atlas {
            width: 1,
            height: 1,
            pixels: vec![0; 4],
            table: vec![],
        };
        source_pack.apply_all(&mut doc, &mut atlas)?;
        let stats = json!({
            "mcaMs":map.1,"openPacksMs":source.1,"registryMs":ms(opened,meta),"atlasMs":ms(meta,Instant::now()),
            "worldDataVersion":doc["worldDataVersion"],"clientVersion":doc["dataVersion"],"clientDataVersion":doc["clientDataVersion"],
            "unregisteredBlocks":doc["unregisteredBlocks"],"origin":doc["origin"],"size":doc["size"]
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
