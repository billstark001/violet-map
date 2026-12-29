use super::{
    REGION, VERSION,
    input::Volume,
    metadata, palette,
    record::{self, Coord, SECTOR},
};
use anyhow::Result;
use flate2::{Compression, write::ZlibEncoder};
use rayon::prelude::*;
use std::{
    fs,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use valence_nbt::{Compound, List, compound, to_binary};

impl Volume {
    // Signed right shifts implement floor division, including regions split
    // across the coordinate axes. Only one region is buffered at a time.
    pub fn regions(&self) -> impl Iterator<Item = Coord> {
        let [x0, z0, x1, z1] = self.chunks();
        (z0 >> 5..=(z1 - 1) >> 5).flat_map(move |z| (x0 >> 5..=(x1 - 1) >> 5).map(move |x| (x, z)))
    }

    pub fn columns(&self, (rx, rz): Coord) -> Vec<Coord> {
        let [x0, z0, x1, z1] = self.chunks();
        let x = (rx * 32).max(x0)..(rx * 32 + 32).min(x1);
        let z = (rz * 32).max(z0)..(rz * 32 + 32).min(z1);
        z.flat_map(|z| x.clone().map(move |x| (x, z))).collect()
    }

    fn encode(&self, (cx, cz): Coord) -> Result<Vec<u8>> {
        let mut sections = Vec::with_capacity(24);
        let [ox, oy, oz] = self.spec.grid.origin;
        let [sx, sy, sz] = self.spec.grid.size;
        let (x, z) = (cx * 16, cz * 16);
        let outside = x + 16 <= ox || z + 16 <= oz || x >= ox + sx || z >= oz + sz;
        for cy in -4..20 {
            let y = cy * 16;
            let mut states = Compound::new();
            if outside || y >= oy + sy {
                states.insert("palette", List::String(vec!["minecraft:air".to_owned()]));
            } else {
                let cells = std::array::from_fn(|i| {
                    self.at(
                        x + (i & 15) as i32,
                        y + (i >> 8) as i32,
                        z + ((i >> 4) & 15) as i32,
                    )
                });
                palette::pack(&mut states, &self.entries, &cells);
            }
            sections.push(compound! {
                "Y" => cy as i8,
                "block_states" => states,
                "biomes" => compound! { "palette" => List::String(vec![self.spec.biome().to_owned()]) }
            });
        }
        let entities = self
            .entities
            .get(&(cx, cz))
            .map_or(List::End, |signs| List::Compound(signs.clone()));
        // Absence of light and heightmaps requests vanilla recomputation.
        let chunk = compound! {
            "DataVersion" => VERSION, "status" => "minecraft:full",
            "xPos" => cx, "yPos" => -4i32, "zPos" => cz,
            "InhabitedTime" => 0i64, "LastUpdate" => 0i64,
            "sections" => List::Compound(sections),
            "structures" => compound!{"starts" => Compound::new(), "References" => Compound::new()},
            "block_entities" => entities, "fluid_ticks" => List::End, "block_ticks" => List::End,
            "PostProcessing" => List::List(vec![List::End;24])
        };
        let mut data = ZlibEncoder::new(Vec::new(), Compression::fast());
        to_binary(&chunk, &mut data, "")?;
        Ok(data.finish()?)
    }

    pub fn export(&self, path: &Path) -> Result<()> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?;
        let stamp = u32::try_from(now.as_secs())?;
        let regions = path.join(REGION);
        fs::create_dir_all(&regions)?;
        for r @ (rx, rz) in self.regions() {
            let chunks = self.columns(r);
            let records = chunks
                .par_iter()
                .map(|&p| self.encode(p))
                .collect::<Result<Vec<_>>>()?;
            let mut bytes = vec![0; 2 * SECTOR];
            for (coord, data) in chunks.into_iter().zip(records) {
                record::append(&mut bytes, record::slot(coord), &data, stamp)?;
            }
            fs::write(regions.join(format!("r.{rx}.{rz}.mca")), bytes)?;
        }
        metadata::write(&self.spec, path, i64::try_from(now.as_millis())?)
    }
}
