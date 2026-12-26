//! Read Violet's atlas index and lossless RGBA image. A vertex only needs
//! the sprite index. Animation runs on the GPU with no per-frame uploads.
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{collections::HashMap, io::BufReader, path::Path};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Texture {
    pub alpha: bool,
    pub animated: bool,
}

pub struct Atlas {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
    pub table: Vec<[f32; 4]>,
}

fn rect(v: &Value) -> Result<[f32; 4]> {
    let mut out = [0.; 4];
    for (i, k) in ["u0", "v0", "u1", "v1"].iter().enumerate() {
        let n = v[*k].as_f64().context("missing sprite coordinate")?;
        ensure!((0.0..=1.0).contains(&n), "invalid texture coordinate");
        out[i] = n as f32;
    }
    Ok(out)
}

impl Atlas {
    pub(crate) fn empty() -> Self {
        Self {
            width: 1,
            height: 1,
            pixels: vec![0; 4],
            table: Vec::new(),
        }
    }
    /// Repacking changes the UV rectangles in the table, never the sprite
    /// numbers in an installed vertex buffer. Keep the canonical order for
    /// allocating animation ticks, then permute only the header/texture slots.
    pub(crate) fn extend_index(
        &mut self,
        source: &Value,
        alpha: &Value,
        existing: &HashMap<String, u32>,
    ) -> Result<(HashMap<String, u32>, Vec<Texture>)> {
        let (mut lookup, mut textures) = self.index(source, alpha)?;
        ensure!(
            existing.keys().all(|id| lookup.contains_key(id)),
            "repacked atlas dropped a sprite"
        );
        let mut next = existing.len();
        let headers = self.table[..textures.len()].to_vec();
        let original = textures.clone();
        for (from, id) in source.as_object().unwrap().keys().enumerate() {
            let slot = match existing.get(id) {
                Some(&i) => i as usize,
                None => {
                    let i = next;
                    next += 1;
                    i
                }
            };
            ensure!(slot < textures.len(), "invalid resident sprite index");
            lookup.insert(id.clone(), slot as u32);
            self.table[slot] = headers[from];
            textures[slot] = original[from];
        }
        Ok((lookup, textures))
    }
    pub(crate) fn valid_size(width: u32, height: u32) -> bool {
        (1..=8192).contains(&width) && (1..=8192).contains(&height)
    }
    pub fn read(path: &Path) -> Result<Self> {
        Self::decode(BufReader::new(std::fs::File::open(path)?))
    }

    pub fn decode(reader: impl std::io::BufRead + std::io::Seek) -> Result<Self> {
        let decoder = png::Decoder::new(reader);
        let mut reader = decoder.read_info()?;
        let info = reader.info();
        ensure!(
            Self::valid_size(info.width, info.height),
            "invalid atlas size"
        );
        ensure!(
            info.color_type == png::ColorType::Rgba && info.bit_depth == png::BitDepth::Eight,
            "expected RGBA8 atlas.png"
        );
        let mut pixels = vec![0; reader.output_buffer_size().context("oversized atlas")?];
        let info = reader.next_frame(&mut pixels)?;
        Ok(Self {
            width: info.width,
            height: info.height,
            pixels,
            table: Vec::new(),
        })
    }

    pub fn index(
        &mut self,
        source: &Value,
        alpha: &Value,
    ) -> Result<(HashMap<String, u32>, Vec<Texture>)> {
        let entries = source.as_object().context("missing atlas index")?;
        ensure!(
            !entries.is_empty() && entries.len() <= 65536,
            "expected 1..65536 sprites"
        );
        let mut lookup = HashMap::with_capacity(entries.len());
        let mut textures = Vec::with_capacity(entries.len());
        // Each header holds [first frame, tick count, 0, 0]. The remaining
        // entries are per-tick UV rectangles, including one per static sprite.
        self.table = vec![[0.; 4]; entries.len()];
        let mut remaining = 65535;
        for (i, (id, v)) in entries.iter().enumerate() {
            let base = rect(v)?;
            let start = self.table.len();
            let a = &v["animation"];
            if let Some(frames) = a["frames"]
                .as_array()
                .filter(|fs| fs.len() > 1 && remaining > 1)
            {
                for (j, f) in frames.iter().enumerate() {
                    let time =
                        (a["times"][j].as_u64().unwrap_or(1).clamp(1, 255) as usize).min(remaining);
                    self.table.extend(std::iter::repeat_n(rect(f)?, time));
                    remaining -= time;
                    if remaining == 0 {
                        break;
                    }
                }
            }
            if start == self.table.len() {
                self.table.push(base);
            }
            let count = self.table.len() - start;
            self.table[i] = [start as f32, count as f32, 0., 0.];
            textures.push(Texture {
                alpha: alpha[id].as_bool().unwrap_or(false),
                animated: count > 1,
            });
            lookup.insert(id.clone(), i as u32);
        }
        Ok((lookup, textures))
    }
}
