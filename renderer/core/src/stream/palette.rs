//! Resolve worker metadata once. The browser owns the atlas and UV table,
//! so only stable sprite IDs and meshing flags cross this boundary.
use super::*;
use crate::atlas::Texture;

pub(super) fn textures(init: &Value) -> Result<(HashMap<String, u32>, Vec<Texture>)> {
    let index = init["atlasIndex"]
        .as_object()
        .filter(|o| !o.is_empty())
        .or_else(|| init["avgColors"].as_object());
    let mut ids = HashMap::new();
    let mut textures = Vec::new();
    for key in index.into_iter().flat_map(|o| o.keys()) {
        ensure!(textures.len() < 65536, "more than 65536 sprite IDs");
        ids.insert(key.clone(), textures.len() as u32);
        textures.push(Texture {
            alpha: init["textureHasAlpha"][key] == true,
            animated: init["textureAnimationIds"][key]
                .as_u64()
                .is_some_and(|n| n != 0),
        });
    }
    if !ids.contains_key("__missing__") && ids.len() < 65536 {
        ids.insert("__missing__".to_owned(), ids.len() as u32);
        textures.push(Texture {
            alpha: false,
            animated: false,
        });
    }
    Ok((ids, textures))
}

fn sample(map: &[u8], def: &Value) -> u32 {
    const DEFAULT: u32 = 0x48b518;
    let (Some(t), Some(d)) = (def["temperature"].as_f64(), def["downfall"].as_f64()) else {
        return DEFAULT;
    };
    if map.len() < 256 * 256 * 4 {
        return DEFAULT;
    }
    let t = t.clamp(0., 1.);
    let d = t * d.clamp(0., 1.);
    let i = 4 * (((1. - t) * 255.) as usize + 256 * ((1. - d) * 255.) as usize);
    if map[i + 3] == 0 {
        DEFAULT
    } else {
        u32::from_be_bytes([0, map[i], map[i + 1], map[i + 2]])
    }
}

pub(super) fn colors(defs: &Value, grass: &[u8], foliage: &[u8]) -> HashMap<String, Biome> {
    let rgb = |c: u32| [16, 8, 0].map(|shift| ((c >> shift) & 255u32) as f32 / 255.);
    let mut out = HashMap::new();
    for (name, def) in defs.as_object().into_iter().flatten() {
        let e = &def["effects"];
        let channel = |name: &str| e[name].as_i64().map(|n| n as u32);
        let mut g = channel("grass_color").unwrap_or_else(|| sample(grass, def));
        match e["grass_color_modifier"].as_str() {
            Some("swamp") => g = 0x6a7039,
            Some("dark_forest") => g = ((g & 0xfefefe) + 0x28340a) >> 1,
            _ => {}
        }
        out.insert(
            name.clone(),
            Biome {
                grass: rgb(g),
                foliage: rgb(channel("foliage_color").unwrap_or_else(|| sample(foliage, def))),
                water: rgb(channel("water_color").unwrap_or(0)),
            },
        );
    }
    out
}

impl Stream {
    pub(super) fn intern_biome(&mut self, name: &str) -> Result<u8> {
        if let Some(&id) = self.biome_ids.get(name) {
            return Ok(id);
        }
        let id = u8::try_from(self.scene.biomes.len()).context("more than 256 biomes in stream")?;
        let biome = self
            .colors
            .get(name)
            .or_else(|| self.colors.get("default"))
            .or_else(|| self.colors.get("minecraft:plains"))
            .copied()
            .unwrap_or(Biome {
                grass: [0.48, 0.68, 0.29],
                foliage: [0.36, 0.58, 0.25],
                water: [0.25, 0.42, 0.95],
            });
        self.biome_ids.insert(name.to_owned(), id);
        self.biome_names.push(name.to_owned());
        self.scene.biomes.push(biome);
        Ok(id)
    }

    pub(super) fn intern_state(&mut self, raw: &Value, compact: bool) -> Result<u16> {
        if mca::is_air(raw) {
            return Ok(0);
        }
        if !compact && let Some(&id) = self.state_ids.get(raw) {
            return Ok(id);
        }
        let mut state = raw.clone();
        if compact {
            crate::resources::fill_defaults(&mut state)?;
            if let Some(&id) = self.state_ids.get(&state) {
                return Ok(id);
            }
        }
        let id = u16::try_from(self.scene.states.len())
            .context("more than 65536 block states in stream")?;
        let mut baker = Baker::new(&self.bundle, &self.ids).with_cache(&mut self.models);
        self.scene.states.push(State::parse(
            &state,
            &self.info,
            &self.ids,
            &self.scene.textures,
            &mut baker,
            false,
        )?);
        if baker.malformed {
            self.malformed_states.insert(id);
        }
        self.state_ids.insert(state, id);
        Ok(id)
    }
}
