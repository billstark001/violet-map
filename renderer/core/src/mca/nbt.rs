//! Streaming Java NBT reader. Skip unused fields (including inventories and
//! entity metadata) without turning the entire chunk into a JSON tree.
use super::{Column, Section, air, id};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value, json};

// A section may store either 4³ biome cells or one index per voxel.
// Publication and the stream palette both support up to 64 distinct biomes.
const MAX_BIOME_WORDS: usize = 4096usize.div_ceil(64 / 6);

fn biome_words(palette_len: usize, words: Vec<u64>) -> Result<Vec<u64>> {
    if palette_len == 1 {
        ensure!(words.is_empty(), "unexpected single-biome indices");
        return Ok(words);
    }
    let width = super::bits(palette_len, 1);
    let per_word = 64 / width;
    let compact = 64usize.div_ceil(per_word);
    let full = words.len() == 4096usize.div_ceil(per_word);
    ensure!(
        full || words.len() == compact,
        "invalid packed biome array length {}",
        words.len()
    );
    let mask = (1u64 << width) - 1;
    let index = |i: usize| (words[i / per_word] >> (width * (i % per_word))) & mask;
    // Reject bad indices even in cells dropped by center sampling. Ignore
    // padding at each word boundary and after the last packed index.
    if !palette_len.is_power_of_two() {
        let cells = if full { 4096 } else { 64 };
        ensure!(
            (0..cells).all(|i| index(i) < palette_len as u64),
            "invalid biome index"
        );
    }
    if !full {
        return Ok(words);
    }
    // Match terrainOnly: sample the center of each quart in YZX order.
    let mut reduced = vec![0; compact];
    for cell in 0..64 {
        let x = (cell & 3) * 4 + 2;
        let z = ((cell >> 2) & 3) * 4 + 2;
        let y = (cell >> 4) * 4 + 2;
        reduced[cell / per_word] |= index(y * 256 + z * 16 + x) << (width * (cell % per_word));
    }
    Ok(reduced)
}

// Same whitelist as packages/core/src/terrain.ts. noise_biomes has only
// intermediate noise data, not the final section palettes.
fn biomes_generated(status: &[u8]) -> Option<bool> {
    match status.strip_prefix(b"minecraft:").unwrap_or(status) {
        b"empty" | b"structure_starts" | b"structure_references" | b"noise_biomes" => Some(false),
        b"biomes" | b"noise" | b"surface" | b"carvers" | b"terrain" | b"features"
        | b"initialize_light" | b"light" | b"spawn" | b"full" => Some(true),
        _ => None,
    }
}

struct Reader<'a> {
    rest: &'a [u8],
    retain_entity_fields: bool,
}

impl<'a> Reader<'a> {
    fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        let (bytes, rest) = self.rest.split_at_checked(n).context("truncated NBT")?;
        self.rest = rest;
        Ok(bytes)
    }

    fn fixed<const N: usize>(&mut self) -> Result<[u8; N]> {
        Ok(self.bytes(N)?.try_into()?)
    }

    fn byte(&mut self) -> Result<u8> {
        Ok(self.fixed::<1>()?[0])
    }

    fn length(&mut self) -> Result<usize> {
        let len = i32::from_be_bytes(self.fixed()?);
        ensure!(
            len >= 0 && len as usize <= self.rest.len(),
            "invalid NBT length {len}"
        );
        Ok(len as usize)
    }

    fn string(&mut self) -> Result<&'a [u8]> {
        let n = u16::from_be_bytes(self.fixed()?) as usize;
        self.bytes(n)
    }

    fn text(&mut self) -> Result<&'a str> {
        Ok(std::str::from_utf8(self.string()?)?)
    }

    fn field(&mut self) -> Result<Option<(u8, &'a [u8])>> {
        let tag = self.byte()?;
        if tag == 0 {
            return Ok(None);
        }
        Ok(Some((tag, self.string()?)))
    }

    fn integer(&mut self, tag: u8) -> Result<i32> {
        Ok(match tag {
            1 => i8::from_be_bytes(self.fixed()?) as i32,
            2 => i16::from_be_bytes(self.fixed()?) as i32,
            3 => i32::from_be_bytes(self.fixed()?),
            _ => bail!("expected NBT integer, got {tag}"),
        })
    }

    fn number(&mut self, tag: u8) -> Result<f64> {
        Ok(match tag {
            4 => i64::from_be_bytes(self.fixed()?) as f64,
            5 => f32::from_be_bytes(self.fixed()?) as f64,
            6 => f64::from_be_bytes(self.fixed()?),
            _ => self.integer(tag)? as f64,
        })
    }

    fn skip(&mut self, tag: u8, depth: usize) -> Result<()> {
        ensure!(depth < 128, "excessive NBT nesting");
        const WIDTH: [usize; 7] = [0, 1, 2, 4, 8, 4, 8];
        match tag {
            1..=6 => {
                self.bytes(WIDTH[tag as usize])?;
            }
            7 | 11 | 12 => {
                let n = self.length()?;
                self.bytes(
                    n * match tag {
                        11 => 4,
                        12 => 8,
                        _ => 1,
                    },
                )?;
            }
            8 => {
                self.string()?;
            }
            9 => {
                let inner = self.byte()?;
                let n = self.length()?;
                if (1..=6).contains(&inner) {
                    self.bytes(n * WIDTH[inner as usize])?;
                } else {
                    for _ in 0..n {
                        self.skip(inner, depth + 1)?;
                    }
                }
            }
            10 => {
                while let Some((inner, _)) = self.field()? {
                    self.skip(inner, depth + 1)?;
                }
            }
            _ => bail!("unknown NBT tag {tag}"),
        }
        Ok(())
    }

    fn long_array(&mut self, limit: usize) -> Result<Vec<u64>> {
        let n = self.length()?;
        ensure!(n <= limit, "invalid packed array length {n}");
        (0..n)
            .map(|_| Ok(u64::from_be_bytes(self.fixed()?)))
            .collect()
    }

    // 4790 stores Name/Properties. In 5023 the palette can consist entirely
    // of strings or wrap such strings under "" alongside id/properties records.
    fn palette_entry(&mut self, tag: u8, biome: bool) -> Result<Value> {
        let mut name = None;
        let mut props = Map::new();
        match tag {
            8 => name = Some(self.text()?),
            10 => {
                while let Some((kind, key)) = self.field()? {
                    match (kind, key) {
                        (8, b"Name" | b"id" | b"") => name = Some(self.text()?),
                        (10, b"Properties" | b"properties") => {
                            while let Some((ty, prop)) = self.field()? {
                                let value = match ty {
                                    8 => self.text()?.to_owned(),
                                    1..=6 => self.number(ty)?.to_string(),
                                    _ => bail!("invalid block property tag {ty}"),
                                };
                                props.insert(
                                    std::str::from_utf8(prop)?.to_owned(),
                                    Value::String(value),
                                );
                            }
                        }
                        _ => self.skip(kind, 0)?,
                    }
                }
            }
            _ => bail!("invalid palette element tag {tag}"),
        }
        let name = id(name
            .filter(|s| !s.is_empty())
            .context("missing palette name")?);
        if biome {
            return Ok(Value::String(name));
        }
        let mut state = Map::with_capacity(2);
        state.insert("name".into(), Value::String(name));
        state.insert("properties".into(), Value::Object(props));
        Ok(Value::Object(state))
    }

    fn container(&mut self, biome: bool) -> Result<(Vec<Value>, Vec<u64>)> {
        let mut palette = Vec::new();
        let mut data = None;
        while let Some((tag, name)) = self.field()? {
            match (tag, name) {
                (9, b"palette") => {
                    let kind = self.byte()?;
                    let n = self.length()?;
                    let limit = if biome { 64 } else { 4096 };
                    ensure!((1..=limit).contains(&n), "invalid palette size {n}");
                    ensure!(palette.is_empty(), "duplicate section palette");
                    palette.reserve(n);
                    for _ in 0..n {
                        palette.push(self.palette_entry(kind, biome)?);
                    }
                }
                (12, b"data") => {
                    ensure!(data.is_none(), "duplicate packed palette indices");
                    data = Some(self.long_array(if biome { MAX_BIOME_WORDS } else { 4096 })?);
                }
                _ => self.skip(tag, 0)?,
            }
        }
        ensure!(!palette.is_empty(), "missing section palette");
        let data = data.unwrap_or_default();
        if biome {
            let reduced = biome_words(palette.len(), data)?;
            return Ok((palette, reduced));
        }
        if palette.len() > 1 {
            let per_word = 64 / super::bits(palette.len(), 4);
            ensure!(
                data.len() >= 4096usize.div_ceil(per_word),
                "truncated packed palette indices"
            );
        }
        Ok((palette, data))
    }

    fn section(&mut self) -> Result<(i32, Section)> {
        let mut y = None;
        let mut sec = Section::default();
        while let Some((tag, key)) = self.field()? {
            match (tag, key) {
                (_, b"Y") => y = Some(self.integer(tag)?),
                (10, b"block_states") => (sec.states, sec.blocks) = self.container(false)?,
                (10, b"biomes") => (sec.biomes, sec.biome_ids) = self.container(true)?,
                (7, b"SkyLight" | b"BlockLight") => {
                    ensure!(self.length()? == 2048, "invalid light nibble array");
                    let light = self.bytes(2048)?.to_vec();
                    if key == b"SkyLight" {
                        sec.sky = light;
                    } else {
                        sec.block = light;
                    }
                }
                _ => self.skip(tag, 0)?,
            }
        }
        if sec.states.is_empty() {
            sec.states.push(air());
        }
        let y = y.context("missing section Y")?;
        ensure!(i8::try_from(y).is_ok(), "invalid section Y {y}");
        Ok((y, sec))
    }

    fn entity(&mut self, block: bool) -> Result<Option<Value>> {
        let mut name = None;
        let mut pos = [f64::NAN; 3];
        let mut data = Map::new();
        let mut yaw = 0.0;
        let mut has_yaw = false;
        while let Some((tag, key)) = self.field()? {
            match (tag, key) {
                (8, b"id" | b"Id") => name = Some(self.text()?),
                (1..=6, b"x" | b"X") => pos[0] = self.number(tag)?,
                (1..=6, b"y" | b"Y") => pos[1] = self.number(tag)?,
                (1..=6, b"z" | b"Z") => pos[2] = self.number(tag)?,
                (9, b"Pos" | b"pos" | b"Rotation" | b"rotation") => {
                    let elem = self.byte()?;
                    let n = self.length()?;
                    let dst = if key.eq_ignore_ascii_case(b"rotation") {
                        has_yaw = n > 0;
                        std::slice::from_mut(&mut yaw)
                    } else {
                        pos.as_mut_slice()
                    };
                    for component in dst.iter_mut().take(n) {
                        *component = self.number(elem)?;
                    }
                    for _ in dst.len()..n {
                        self.skip(elem, 0)?;
                    }
                }
                // Worker renderer variants can select on top-level scalar
                // NBT values. Nested inventories and unrelated arrays stay skipped.
                (1..=6 | 8, _) if self.retain_entity_fields => {
                    let value = if tag == 8 {
                        Value::String(String::from_utf8_lossy(self.string()?).into_owned())
                    } else {
                        let n = self.number(tag)?;
                        if n.fract() == 0.0 {
                            Value::from(n as i64)
                        } else {
                            Value::from(n)
                        }
                    };
                    data.insert(String::from_utf8_lossy(key).into_owned(), value);
                }
                _ => self.skip(tag, 0)?,
            }
        }
        let Some(name) = name.filter(|s| !s.is_empty()) else {
            return Ok(None);
        };
        if !pos.iter().all(|n| n.is_finite()) {
            return Ok(None);
        }
        // Match JSON.stringify for integral coordinates and rotations.
        let number = |v: f64| {
            if v.fract() == 0.0 {
                Value::from(v as i64)
            } else {
                Value::from(v)
            }
        };
        if block {
            pos = pos.map(f64::floor);
        }
        let mut entry = json!({"id":id(name), "position":pos.map(number)});
        if self.retain_entity_fields {
            data.insert("id".into(), Value::String(name.to_owned()));
            if block {
                for (key, value) in ["x", "y", "z"].into_iter().zip(pos) {
                    data.insert(key.into(), number(value));
                }
            }
            entry["data"] = Value::Object(data);
        }
        if !block && (!self.retain_entity_fields || has_yaw) {
            entry["yaw"] = number(yaw);
        }
        Ok(Some(entry))
    }

    fn root(&mut self, col: &mut Column, level: bool) -> Result<()> {
        let mut has_status = false;
        while let Some((tag, key)) = self.field()? {
            match (tag, key) {
                (10, b"Level") if !level => self.root(col, true)?,
                (3, b"DataVersion") => col.version = Some(self.integer(tag)?),
                (_, b"Status") => {
                    has_status = true;
                    col.biomes_generated = if tag == 8 {
                        biomes_generated(self.string()?)
                    } else {
                        self.skip(tag, 0)?;
                        None
                    };
                }
                (1, b"VioletBiomesGenerated") if !has_status => {
                    col.biomes_generated = match self.byte()? {
                        0 => Some(false),
                        1 => Some(true),
                        _ => None,
                    };
                }
                (3, b"xPos") => col.x = Some(self.integer(tag)?),
                (3, b"zPos") => col.z = Some(self.integer(tag)?),
                (3, b"yPos") => col.y = Some(self.integer(tag)?),
                (10, b"Heightmaps") => {
                    while let Some((ty, name)) = self.field()? {
                        if ty == 12 && name == b"WORLD_SURFACE" {
                            col.heights = self.long_array(256)?;
                        } else {
                            self.skip(ty, 0)?;
                        }
                    }
                }
                (9, b"sections") => {
                    let elem = self.byte()?;
                    let n = self.length()?;
                    ensure!((n == 0 || elem == 10) && n <= 256, "invalid section list");
                    col.has_sections = true;
                    for _ in 0..n {
                        let (y, section) = self.section()?;
                        ensure!(
                            col.sections.insert(y, section).is_none(),
                            "duplicate section {y}"
                        );
                    }
                }
                (
                    9,
                    b"block_entities" | b"BlockEntities" | b"TileEntities" | b"entities"
                    | b"Entities",
                ) => {
                    let block = !key.eq_ignore_ascii_case(b"entities");
                    let target = if block {
                        &mut col.block_entities
                    } else {
                        &mut col.entities
                    };
                    let elem = self.byte()?;
                    let n = self.length()?;
                    ensure!(n == 0 || elem == 10, "invalid entity list");
                    for _ in 0..n {
                        if let Some(entity) = self.entity(block)? {
                            target.push(entity);
                        }
                    }
                }
                _ => self.skip(tag, 0)?,
            }
        }
        Ok(())
    }
}

pub(super) fn parse(bytes: &[u8]) -> Result<Column> {
    parse_with_metadata(bytes, false)
}
pub(super) fn parse_stream(bytes: &[u8]) -> Result<Column> {
    parse_with_metadata(bytes, true)
}
fn parse_with_metadata(bytes: &[u8], retain_entity_fields: bool) -> Result<Column> {
    let mut reader = Reader {
        rest: bytes,
        retain_entity_fields,
    };
    ensure!(reader.byte()? == 10, "expected a named Java NBT compound");
    reader.string()?;
    let mut col = Column::default();
    reader.root(&mut col, false)?;
    Ok(col)
}
