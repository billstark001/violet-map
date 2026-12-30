//! CPU-only column analysis shared with the streaming renderer. Keep the
//! model and color caches for a job, without keeping a whole region of
//! expanded cells resident during top-map baking.
use crate::{
    lod::{self, Palette},
    mca::{self, Column},
    mesher,
    stream::Stream,
    top_map::{self, Approach},
};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::collections::HashMap;

pub struct Analysis {
    stream: Stream,
    colors: Palette,
    // Preserve packed palettes until the profiler has selected its sample.
    pending: HashMap<(i32, i32), Column>,
}

fn key(x: i32, z: i32) -> String {
    format!("cli|dimension|{x},{z}")
}

/// CLI texture averages cover the complete source image, including animation
/// frames. Compute RGB from visible texels and opacity over the full image.
pub fn average_rgba(bytes: &[u8]) -> Result<Option<[f64; 4]>> {
    let (pixels, trailing) = bytes.as_chunks::<4>();
    ensure!(trailing.is_empty(), "expected RGBA8 pixels");
    let (mut sum, mut count) = ([0u64; 3], 0u64);
    let mut alpha = 0u64;
    for pixel in pixels {
        alpha += u64::from(pixel[3]);
        if pixel[3] >= 32 {
            for i in 0..3 {
                sum[i] += u64::from(pixel[i]);
            }
            count += 1;
        }
    }
    Ok((count != 0).then(|| {
        let [r, g, b] = sum.map(|v| v as f64 / count as f64 / 255.);
        [r, g, b, alpha as f64 / pixels.len() as f64 / 255.]
    }))
}

impl Analysis {
    pub fn new(mut init: Value, grass: &[u8], foliage: &[u8]) -> Result<Self> {
        let block_info = init
            .get_mut("blockInfo")
            .and_then(Value::as_object_mut)
            .context("analysis requires blockInfo")?;
        // Unknown solid states occlude in offline terrain analysis. Air variants
        // are already interned as state zero by Stream.
        block_info.insert(
            "__default__".into(),
            serde_json::json!({"occludes":true,"filter":15,"layer":"opaque"}),
        );
        let colors = Palette::new(&init);
        let mut stream = Stream::new(init, grass, foliage)?;
        stream.report_climate = false;
        Ok(Self {
            stream,
            colors,
            pending: HashMap::new(),
        })
    }

    /// Single call for all 256 cells. Return X-fastest [height:i16le,
    /// rgba:u8x4, sky:u8, block:u8]. An empty stack has height -32768.
    pub fn surface(
        &mut self,
        bytes: &[u8],
        cx: i32,
        cz: i32,
        sky: bool,
        rebake: bool,
        bottom: bool,
    ) -> Result<Vec<u8>> {
        self.sample_column(bytes, [cx, cz], sky, rebake, bottom, None)
    }

    /// Second pass over columns with known height transitions only.
    pub fn walls(
        &mut self,
        bytes: &[u8],
        cx: i32,
        cz: i32,
        bottom: bool,
        requests: &[i16],
    ) -> Result<Vec<u8>> {
        self.sample_column(bytes, [cx, cz], false, false, bottom, Some(requests))
    }

    fn sample_column(
        &mut self,
        bytes: &[u8],
        [cx, cz]: [i32; 2],
        sky: bool,
        rebake: bool,
        bottom: bool,
        walls: Option<&[i16]>,
    ) -> Result<Vec<u8>> {
        let mut col = mca::decode_payload(bytes)?;
        ensure!(col.has_sections, "expected a Java terrain section list");
        ensure!(
            col.x.unwrap_or(cx) == cx && col.z.unwrap_or(cz) == cz,
            "misplaced top-map column {cx},{cz}"
        );
        let mut out = Vec::new();
        if walls.is_none() {
            out.resize(256 * 8, 0);
            for p in out.as_chunks_mut::<8>().0 {
                p[..2].copy_from_slice(&i16::MIN.to_le_bytes());
            }
        }
        if col.sections.is_empty() {
            if let Some(requests) = walls {
                out.resize(requests.len() / 14 * 3, 0);
            }
            return Ok(out);
        }
        // Surface colors use block states exclusively. Avoid resolving entity
        // models or growing the vertical range for outlying entities.
        col.entities.clear();
        col.block_entities.clear();
        let key = key(cx, cz);
        self.stream.put_column(&key, cx, cz, sky, col, rebake)?;
        let result = (|| -> Result<()> {
            let scene = self
                .stream
                .prepare_lod(&key)?
                .context("missing top-map column")?;
            self.colors.prepare(scene);
            if let Some(requests) = walls {
                out = top_map::walls(scene, &self.colors, [16 * cx, 16 * cz], bottom, requests)?;
                return Ok(());
            }
            for (i, dst) in out.as_chunks_mut::<8>().0.iter_mut().enumerate() {
                let x = 16 * cx + (i & 15) as i32;
                let z = 16 * cz + (i >> 4) as i32;
                let approach = if bottom {
                    Approach::Bottom
                } else {
                    Approach::Top
                };
                if let Some(s) = top_map::sample(scene, &self.colors, x, z, approach) {
                    dst[..2].copy_from_slice(&i16::try_from(s.y)?.to_le_bytes());
                    dst[2..5].copy_from_slice(&s.color.map(|v| (v * 255.).round() as u8));
                    dst[5] = 255;
                    dst[6] = if sky { s.sky } else { 0 };
                    dst[7] = s.block;
                }
            }
            Ok(())
        })();
        self.stream.drop_column(&key);
        result?;
        Ok(out)
    }

    /// Stage a region once so the CLI can select the nearest non-empty columns.
    pub fn stage(&mut self, bytes: &[u8]) -> Result<[i32; 3]> {
        let col = mca::decode_payload(bytes)?;
        ensure!(col.has_sections, "expected a Java terrain section list");
        let (x, z) = (col.x.unwrap_or(0), col.z.unwrap_or(0));
        let occupied = col
            .sections
            .values()
            .any(|section| section.states.iter().any(|s| !mca::is_air(s)));
        ensure!(
            self.pending.len() < 1024 || self.pending.contains_key(&(x, z)),
            "expected a single Anvil region"
        );
        self.pending.insert((x, z), col);
        Ok([x, z, i32::from(occupied)])
    }

    /// Expand and light only selected neighborhoods. A column shared by
    /// adjacent samples enters the stream exactly once.
    pub fn prepare(&mut self, selected: &[i32], sky: bool) -> Result<()> {
        let (pairs, tail) = selected.as_chunks::<2>();
        ensure!(tail.is_empty() && pairs.len() <= 1024, "invalid selection");
        for &[cx, cz] in pairs {
            for dz in -1..=1 {
                for dx in -1..=1 {
                    let (Some(x), Some(z)) = (cx.checked_add(dx), cz.checked_add(dz)) else {
                        continue;
                    };
                    if let Some(column) = self.pending.remove(&(x, z))
                        && !column.sections.is_empty()
                    {
                        self.stream
                            .put_column(&key(x, z), x, z, sky, column, false)?;
                    }
                }
            }
        }
        self.pending.clear();
        Ok(())
    }

    pub fn heights(&self, cx: i32, cz: i32) -> Result<Vec<i32>> {
        Ok(self
            .stream
            .heights(&key(cx, cz))
            .context("missing profile column")?
            .to_vec())
    }

    /// Return only vertex, index and nonempty section counts to the host.
    /// Step zero selects the same full mesher used for interactive rendering.
    pub fn mesh(&mut self, cx: i32, cz: i32, step: usize) -> Result<[u32; 3]> {
        ensure!(matches!(step, 0 | 1 | 2 | 4 | 8), "invalid profile LOD");
        let key = key(cx, cz);
        let (_, _, min, max, sky) = self.stream.bounds(&key).context("missing profile column")?;
        let scene = if step == 0 {
            self.stream.prepare(&key)?
        } else {
            self.stream.prepare_lod(&key)?
        }
        .context("missing profile scene")?;
        if step != 0 {
            return Ok(
                lod::mesh(scene, cx, cz, step, sky, &mut self.colors).map_or([0; 3], |m| {
                    [(m.positions.len() / 3) as u32, m.indices.len() as u32, 1]
                }),
            );
        }
        let mut stats = [0usize; 3];
        for sy in min..=max {
            if !scene.section_nonempty(sy) {
                continue;
            }
            let m = mesher::mesh(scene, [cx * 16, sy * 16, cz * 16]);
            let vertices = m.opaque.vertices.len() + m.glass.vertices.len();
            stats[0] += vertices;
            stats[1] += m.opaque.index_count() + m.glass.index_count();
            stats[2] += usize::from(vertices != 0);
        }
        Ok([
            stats[0].try_into()?,
            stats[1].try_into()?,
            stats[2].try_into()?,
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alpha_cutoff_and_average() -> Result<()> {
        assert_eq!(average_rgba(&[0, 1, 2, 31])?, None);
        assert_eq!(
            average_rgba(&[255, 0, 0, 32, 0, 0, 255, 255])?,
            Some([0.5, 0., 0.5, 143.5 / 255.])
        );
        assert!(average_rgba(&[0; 3]).is_err());
        Ok(())
    }
}
