use super::{palette, record::Coord};
use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
};
use valence_nbt::{Compound, List, compound};
use violet_core::plan;

#[derive(Deserialize)]
pub struct Sign {
    pos: [i32; 3],
    text: Vec<String>,
}

#[derive(Deserialize, Default, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Format {
    #[default]
    U16le,
    U8,
}

pub fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let json = fs::read(path.join("world.json")).context("opening world.json")?;
    Ok(serde_json::from_slice(
        json.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&json),
    )?)
}

#[derive(Deserialize)]
pub struct Grid {
    pub origin: [i32; 3],
    pub size: [i32; 3],
    pub palette: Vec<String>,
    #[serde(default)]
    format: Format,
}

impl Grid {
    pub fn validate(&self) -> Result<()> {
        let [ox, oy, oz] = self.origin;
        let [sx, sy, sz] = self.size;
        ensure!(
            (1..=60000).contains(&sx)
                && (1..=60000).contains(&sz)
                && (1..=384).contains(&sy)
                && (-64..=320 - sy).contains(&oy)
                && (-29_900_000..29_900_000).contains(&ox)
                && (-29_900_000..29_900_000).contains(&oz),
            "invalid volume bounds"
        );
        let stride = self.stride();
        ensure!(
            (1..=1 << (8 * stride)).contains(&self.palette.len()),
            "invalid palette length for format"
        );
        ensure!(
            matches!(self.palette[0].as_str(), "air" | "minecraft:air"),
            "index 0 must be air"
        );
        Ok(())
    }

    fn stride(&self) -> usize {
        match self.format {
            Format::U16le => 2,
            Format::U8 => 1,
        }
    }

    pub fn read_cells(&self, path: &Path) -> Result<Vec<u8>> {
        let stride = self.stride();
        let path = path.join("blocks.bin");
        let n = self
            .size
            .into_iter()
            .try_fold(stride, |n: usize, s| n.checked_mul(s as usize))
            .context("volume size overflow")?;
        ensure!(
            fs::metadata(&path)?.len() == n as u64,
            "wrong blocks.bin size, expected {n} bytes"
        );
        let bytes = fs::read(path)?;
        ensure!(bytes.len() == n, "blocks.bin changed during export");
        // Keep the original bytes in memory. Even a large u8 grid needs only
        // one byte per voxel. Extra allocations are bounded by the palette.
        let bad = match self.format {
            Format::U16le => bytes
                .as_chunks::<2>()
                .0
                .iter()
                .position(|&v| u16::from_le_bytes(v) as usize >= self.palette.len()),
            Format::U8 => bytes.iter().position(|&v| v as usize >= self.palette.len()),
        };
        if let Some(i) = bad {
            bail!("invalid palette index at byte {} in blocks.bin", i * stride);
        }
        Ok(bytes)
    }

    #[inline]
    pub fn index(&self, bytes: &[u8], i: usize) -> usize {
        match self.format {
            Format::U16le => u16::from_le_bytes([bytes[2 * i], bytes[2 * i + 1]]) as usize,
            Format::U8 => bytes[i] as usize,
        }
    }
}

#[derive(Deserialize, Default, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum GameMode {
    Survival = 0,
    #[default]
    Creative = 1,
    Adventure = 2,
    Spectator = 3,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Rules {
    pub advance_time: bool,
    pub advance_weather: bool,
    pub allow_commands: bool,
    pub spawn_mobs: bool,
    pub random_tick_speed: i32,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            advance_time: false,
            advance_weather: false,
            allow_commands: true,
            spawn_mobs: false,
            random_tick_speed: 0,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Spec {
    #[serde(flatten)]
    pub grid: Grid,
    pub spawn: [i32; 3],
    #[serde(default)]
    pub signs: Vec<Sign>,
    #[serde(default)]
    pub rules: Rules,
    #[serde(default)]
    pub game_mode: GameMode,
    #[serde(default)]
    pub seed: i64,
    pub time: Option<i64>,
    pub difficulty: Option<String>,
    pub name: Option<String>,
    pub yaw: Option<f32>,
    pub pitch: Option<f32>,
    pub biome: Option<String>,
    padding: Option<i32>,
    foundation: Option<String>,
}

impl Spec {
    pub fn biome(&self) -> &str {
        self.biome.as_deref().unwrap_or("minecraft:plains")
    }

    pub fn difficulty(&self) -> &str {
        self.difficulty.as_deref().unwrap_or("peaceful")
    }

    fn validate(&mut self, name: Option<String>) -> Result<()> {
        self.grid.validate()?;
        let [ox, oy, oz] = self.grid.origin;
        let [sx, sy, sz] = self.grid.size;
        ensure!(
            (0..=64).contains(&self.padding.unwrap_or(2)),
            "invalid padding"
        );
        ensure!(
            self.yaw.unwrap_or(180.).is_finite()
                && (-90.0..=90.0).contains(&self.pitch.unwrap_or(0.)),
            "invalid spawn angles"
        );
        ensure!(
            self.rules.random_tick_speed >= 0 && self.time.unwrap_or_default() >= 0,
            "negative tick speed or time"
        );
        ensure!(
            matches!(self.difficulty(), "peaceful" | "easy" | "normal" | "hard"),
            "invalid difficulty"
        );
        let title = name.or(self.name.take()).unwrap_or_else(|| "Violet".into());
        ensure!(
            !title.trim().is_empty() && title.len() <= 1024 && !title.contains('\0'),
            "invalid world name"
        );
        self.name = Some(title);
        if let Some(id) = &mut self.biome
            && !id.contains(':')
        {
            id.insert_str(0, "minecraft:");
        }
        let biomes: Value = serde_json::from_str(include_str!("../../../../data/biomes.json"))?;
        ensure!(
            biomes.get(self.biome()).is_some(),
            "unknown biome {}",
            self.biome()
        );
        let [x, y, z] = self.spawn;
        ensure!(
            (ox..ox + sx).contains(&x)
                && (oz..oz + sz).contains(&z)
                && (oy..=oy + sy).contains(&y)
                && y <= 318,
            "spawn outside volume"
        );
        Ok(())
    }
}

pub struct Volume {
    pub spec: Spec,
    pub states: Vec<Value>,
    pub entries: Vec<Compound>,
    pub entities: HashMap<Coord, Vec<Compound>>,
    bytes: Vec<u8>,
    remap: Vec<usize>,
    foundation: usize,
    bedrock: usize,
}

impl Volume {
    pub fn open(path: &Path, name: Option<String>) -> Result<Self> {
        let mut spec: Spec = read_json(path)?;
        spec.validate(name)?;

        let mut states = Vec::new();
        let mut lookup = HashMap::new();
        let mut register = |id: &str| -> Result<usize> {
            let state = plan::parse_state(id).with_context(|| format!("invalid block {id}"))?;
            if let Some(index) = lookup.get(&state) {
                return Ok(*index);
            }
            let index = states.len();
            lookup.insert(state.clone(), index);
            states.push(state);
            Ok(index)
        };
        let remap = spec
            .grid
            .palette
            .iter()
            .map(|s| register(s))
            .collect::<Result<Vec<_>>>()?;
        let (foundation, bedrock) = match spec.foundation.as_deref() {
            Some("void") => (0, 0),
            s => (register(s.unwrap_or("stone"))?, register("bedrock")?),
        };
        ensure!(
            states.len() <= 65536,
            "too many states including foundation"
        );
        let bytes = spec.grid.read_cells(path)?;
        let entries = states.iter().map(|s| palette::entry(s, true)).collect();
        let mut volume = Self {
            spec,
            states,
            entries,
            bytes,
            remap,
            foundation,
            bedrock,
            entities: HashMap::new(),
        };
        let [x, y, z] = volume.spec.spawn;
        ensure!(
            volume.support(x, y - 1, z) && volume.at(x, y, z) == 0 && volume.at(x, y + 1, z) == 0,
            "spawn needs a floor and two blocks of air"
        );
        volume.prepare_signs()?;
        Ok(volume)
    }

    fn support(&self, x: i32, y: i32, z: i32) -> bool {
        let id = self.at(x, y, z);
        !matches!(
            self.states[id]["name"].as_str(),
            Some(
                "minecraft:air"
                    | "minecraft:void_air"
                    | "minecraft:cave_air"
                    | "minecraft:water"
                    | "minecraft:lava"
            )
        )
    }

    fn prepare_signs(&mut self) -> Result<()> {
        let mut positions = HashSet::new();
        for sign in &self.spec.signs {
            ensure!(
                (0..3).all(|i| (0..self.spec.grid.size[i]).contains(&sign.pos[i])),
                "sign outside volume at {:?}",
                sign.pos
            );
            let [x, y, z] = std::array::from_fn(|i| self.spec.grid.origin[i] + sign.pos[i]);
            ensure!(positions.insert([x, y, z]), "duplicate sign at {x},{y},{z}");
            ensure!(
                (1..=4).contains(&sign.text.len()) && sign.text.iter().all(|s| s.len() < 256),
                "invalid sign text at {x},{y},{z}"
            );
            let state = &self.states[self.at(x, y, z)];
            let name = state["name"].as_str().unwrap();
            ensure!(
                name.ends_with("_sign") && !name.ends_with("hanging_sign"),
                "sign {x},{y},{z} was replaced by {name}"
            );
            let (dx, dy, dz) = match state["properties"]["facing"].as_str() {
                Some("north") => (0, 0, 1),
                Some("south") => (0, 0, -1),
                Some("west") => (1, 0, 0),
                Some("east") => (-1, 0, 0),
                None => (0, -1, 0),
                _ => bail!("invalid wall sign orientation"),
            };
            ensure!(
                self.support(x + dx, y + dy, z + dz),
                "missing sign backing at {x},{y},{z}"
            );
            let mut lines = sign.text.clone();
            lines.resize(4, String::new());
            self.entities.entry((x>>4,z>>4)).or_default().push(compound!{
                "id"=>"minecraft:sign","x"=>x,"y"=>y,"z"=>z,
                "front_text"=>compound!{"messages"=>List::String(lines),"color"=>"black","has_glowing_text"=>0i8},
                "back_text"=>compound!{"messages"=>List::String(vec![String::new();4]),"color"=>"black","has_glowing_text"=>0i8},
                "is_waxed"=>1i8,"keepPacked"=>0i8
            });
        }
        Ok(())
    }

    #[inline]
    pub fn at(&self, x: i32, y: i32, z: i32) -> usize {
        let [ox, oy, oz] = self.spec.grid.origin;
        let [sx, sy, sz] = self.spec.grid.size;
        if x < ox || z < oz || x >= ox + sx || z >= oz + sz || y >= oy + sy || y < -64 {
            return 0;
        }
        if y < oy {
            return if y == -64 {
                self.bedrock
            } else {
                self.foundation
            };
        }
        let i =
            (x - ox) as usize + sx as usize * ((z - oz) as usize + sz as usize * (y - oy) as usize);
        let raw = self.spec.grid.index(&self.bytes, i);
        self.remap[raw]
    }

    pub fn chunks(&self) -> [i32; 4] {
        let [ox, _, oz] = self.spec.grid.origin;
        let [sx, _, sz] = self.spec.grid.size;
        let p = self.spec.padding.unwrap_or(2);
        [
            (ox >> 4) - p,
            (oz >> 4) - p,
            ((ox + sx - 1) >> 4) + p + 1,
            ((oz + sz - 1) >> 4) + p + 1,
        ]
    }
}
