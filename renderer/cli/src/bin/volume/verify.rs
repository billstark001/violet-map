use super::{
    REGION, VERSION,
    input::Volume,
    metadata,
    record::{self, Coord, SECTOR},
    save,
};
use anyhow::{Context, Result, ensure};
use flate2::read::ZlibDecoder;
use rayon::prelude::*;
use serde_json::{Value, json};
use std::{collections::HashMap, fs, path::Path};
use valence_nbt::{List, Value as Tag};
use violet_core::{mca, resources};

impl Volume {
    // The visualizer deliberately skips nested sign text and other tags. Check
    // them independently, before doing a full read through the renderer.
    fn check_record(&self, bytes: &[u8], coord @ (x, z): Coord) -> Result<()> {
        let (start, len) =
            record::location(bytes, record::slot(coord))?.context("missing chunk")?;
        let data = &bytes[start * SECTOR..(start + len) * SECTOR];
        let n = u32::from_be_bytes(data[..4].try_into()?) as usize;
        ensure!(
            (1..=data.len() - 4).contains(&n) && data[4] == 2,
            "invalid zlib record"
        );
        let (doc, _) = save::decode(ZlibDecoder::new(&data[5..4 + n]))?;
        ensure!(
            doc.get("xPos") == Some(&Tag::Int(x))
                && doc.get("zPos") == Some(&Tag::Int(z))
                && doc.get("DataVersion") == Some(&Tag::Int(VERSION))
                && matches!(doc.get("status"), Some(Tag::String(s)) if s=="minecraft:full"),
            "unexpected chunk metadata"
        );
        ensure!(
            matches!(doc.get("sections"),Some(Tag::List(List::Compound(s))) if s.len()==24 && s.iter().enumerate().all(|(i,section)|section.get("Y")==Some(&Tag::Byte(i as i8-4)))),
            "missing or unordered section"
        );
        let expected = self.entities.get(&coord);
        let same = match doc.get("block_entities") {
            Some(Tag::List(List::Compound(actual))) => expected == Some(actual),
            Some(Tag::List(List::End)) => expected.is_none(),
            _ => false,
        };
        ensure!(same, "sign position, properties or text mismatch");
        Ok(())
    }

    fn verify_regions(&self, path: &Path) -> Result<()> {
        for r @ (rx, rz) in self.regions() {
            let file = path.join(REGION).join(format!("r.{rx}.{rz}.mca"));
            let bytes = fs::read(&file).with_context(|| format!("reading {}", file.display()))?;
            ensure!(
                bytes.len() >= 2 * SECTOR && bytes.len().is_multiple_of(SECTOR),
                "invalid region size at {rx},{rz}"
            );
            let mut used = vec![false; bytes.len() / SECTOR];
            let mut count = 0;
            for i in 0..1024 {
                if let Some((start, n)) = record::location(&bytes, i)? {
                    let allocation = &mut used[start..start + n];
                    ensure!(
                        !allocation.contains(&true),
                        "overlapping sectors at {rx},{rz}"
                    );
                    allocation.fill(true);
                    count += 1;
                }
            }
            let columns = self.columns(r);
            ensure!(
                count == columns.len(),
                "unexpected chunk count in region {rx},{rz}"
            );
            columns.par_iter().try_for_each(|&p| {
                self.check_record(&bytes, p)
                    .with_context(|| format!("checking chunk {p:?}"))
            })?;
        }
        Ok(())
    }

    pub fn verify(&self, path: &Path) -> Result<Value> {
        metadata::verify(&self.spec, path)?;
        self.verify_regions(path)?;
        let indices: HashMap<_, _> = self
            .states
            .iter()
            .enumerate()
            .map(|(i, s)| (s, i))
            .collect();
        // The renderer coalesces the three vanilla air variants.
        let ids: Vec<_> = self
            .states
            .iter()
            .enumerate()
            .map(|(i, s)| match s["name"].as_str() {
                Some("minecraft:cave_air" | "minecraft:void_air") => 0,
                _ => i,
            })
            .collect();
        let [x0, z0, x1, z1] = self.chunks().map(|v| v * 16);
        let (mut n, mut solid) = (0_u64, 0_u64);
        // Each batch has at most 48 MiB of output. Compare the whole build
        // height, including empty chunks, foundation and section boundaries.
        for z in (z0..z1).step_by(128) {
            for x in (x0..x1).step_by(256) {
                let w = (x1 - x).min(256) as usize;
                let d = (z1 - z).min(128) as usize;
                let (mut doc, cells) = mca::read(path, [x, -64, z], [w, 384, d])?;
                let biome = doc["biomeNames"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .position(|s| s == self.spec.biome())
                    .context("missing biome")? as u8;
                let mut mapping = Vec::new();
                for state in doc["palette"].as_array_mut().unwrap() {
                    resources::fill_defaults(state)?;
                    mapping.push(
                        *indices
                            .get(&*state)
                            .with_context(|| format!("unknown readback state {state}"))?,
                    );
                }
                for (row, bytes) in cells.chunks_exact(w * 4).enumerate() {
                    let wz = z + (row % d) as i32;
                    let wy = -64 + (row / d) as i32;
                    for (i, b) in bytes.as_chunks::<4>().0.iter().enumerate() {
                        let wx = x + i as i32;
                        let id = mapping[u16::from_le_bytes([b[0], b[1]]) as usize];
                        let expected = ids[self.at(wx, wy, wz)];
                        ensure!(
                            id == expected,
                            "state mismatch at {wx},{wy},{wz}: got {}, expected {}",
                            self.states[id],
                            self.states[expected]
                        );
                        ensure!(b[2] == biome, "unexpected biome at {wx},{wy},{wz}");
                        solid += u64::from(id != 0);
                    }
                }
                n += (cells.len() / 4) as u64;
            }
        }
        Ok(json!({"compared":n, "nonAir":solid,"mismatches":0,"signs":self.spec.signs.len()}))
    }
}
