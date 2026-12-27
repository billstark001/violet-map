//! Edit only block_states. Biomes, block entities, scheduled ticks and
//! unknown tags retain their original NBT types.
use super::region::{Coord, Stats};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value as State, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use valence_nbt::{Compound, List, Value, compound};

pub type Edit = ([i32; 3], State);
pub type Column = BTreeMap<i32, Vec<Edit>>;

fn width(count: usize) -> usize {
    (usize::BITS - count.saturating_sub(1).leading_zeros()).max(4) as usize
}

fn unpack(data: &Compound, count: usize) -> Result<[usize; 4096]> {
    ensure!((1..=4096).contains(&count), "bad block palette length");
    let mut cells = [0; 4096];
    if count > 1 {
        let Some(Value::LongArray(words)) = data.get("data") else {
            bail!("missing block palette indices");
        };
        let bits = width(count);
        let per = 64 / bits;
        ensure!(
            words.len() == 4096usize.div_ceil(per),
            "invalid packed data length"
        );
        for (group, &word) in cells.chunks_mut(per).zip(words) {
            for (i, slot) in group.iter_mut().enumerate() {
                *slot = ((word as u64 >> (i * bits)) & ((1u64 << bits) - 1)) as usize;
                ensure!(*slot < count, "invalid palette reference");
            }
        }
    }
    Ok(cells)
}

fn pack(data: &mut Compound, palette: Vec<Compound>, cells: &[usize; 4096]) {
    let mut remap = vec![usize::MAX; palette.len()];
    let mut entries = Vec::new();
    for &id in cells {
        if remap[id] == usize::MAX {
            remap[id] = entries.len();
            entries.push(palette[id].clone());
        }
    }
    let count = entries.len();
    let strings = entries
        .iter()
        .map(|v| match v.get("") {
            Some(Value::String(name)) if v.len() == 1 => Some(name.clone()),
            _ => None,
        })
        .collect::<Option<Vec<_>>>();
    data.insert(
        "palette",
        match strings {
            Some(ids) => List::String(ids),
            None => List::Compound(entries),
        },
    );
    if count == 1 {
        data.remove("data");
    } else {
        let bits = width(count);
        let words = cells
            .chunks(64 / bits)
            .map(|group| {
                group.iter().enumerate().fold(0u64, |word, (i, id)| {
                    word | ((remap[*id] as u64) << (i * bits))
                }) as i64
            })
            .collect::<Vec<_>>();
        data.insert("data", words);
    }
}

fn state(entry: &Compound) -> Result<State> {
    let Some(Value::String(id)) = entry
        .get("")
        .or_else(|| entry.get("Name"))
        .or_else(|| entry.get("id"))
    else {
        bail!("missing block id");
    };
    let mut state = json!({"name":id,"properties":{}});
    if let Some(Value::Compound(props)) =
        entry.get("properties").or_else(|| entry.get("Properties"))
    {
        for (k, v) in props {
            state["properties"][k] = State::String(match v {
                Value::String(s) => s.clone(),
                Value::Byte(i) => i.to_string(),
                Value::Short(i) => i.to_string(),
                Value::Int(i) => i.to_string(),
                Value::Long(i) => i.to_string(),
                _ => bail!("unsupported property {id}.{k}"),
            });
        }
    }
    violet_core::resources::fill_defaults(&mut state)?;
    Ok(state)
}

fn entry(state: &State, modern: bool) -> Compound {
    let name = state["name"].as_str().unwrap();
    let properties: Compound = state["properties"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(key, value)| {
            (
                key.clone(),
                Value::String(value.as_str().unwrap().to_owned()),
            )
        })
        .collect();
    match (modern, properties.is_empty()) {
        (true, true) => compound! {""=>name},
        (true, false) => compound! {"id"=>name,"properties"=>properties},
        (false, true) => compound! {"Name"=>name},
        (false, false) => compound! {"Name"=>name,"Properties"=>properties},
    }
}

fn modify(
    data: &mut Compound,
    edits: &[Edit],
    modern: bool,
    protected: &HashSet<[i32; 3]>,
    stats: &mut Stats,
) -> Result<()> {
    // A Java list has one tag type. 26.3 wraps bare names under the empty
    // key if a section also contains states with non-default properties.
    let mut palette = match data.get("palette") {
        Some(Value::List(List::String(names))) => {
            names.iter().map(|s| compound! {""=>s.clone()}).collect()
        }
        Some(Value::List(List::Compound(values))) => values.clone(),
        _ => bail!("invalid block_states palette"),
    };
    let mut cells = unpack(data, palette.len())?;
    let mut ids = HashMap::new();
    for (i, raw) in palette.iter().enumerate() {
        ids.insert(state(raw)?, i);
    }
    let before = stats.edits;
    for (pos @ [x, y, z], block) in edits {
        let cell = &mut cells[((x & 15) | ((z & 15) << 4) | ((y & 15) << 8)) as usize];
        if ids.get(block) == Some(cell) {
            continue;
        }
        ensure!(
            !protected.contains(pos),
            "would replace a block entity at {x},{y},{z}"
        );
        *cell = match ids.get(block) {
            Some(id) => *id,
            None => {
                let next = palette.len();
                palette.push(entry(block, modern));
                ids.insert(block.clone(), next);
                next
            }
        };
        stats.edits += 1;
        *stats
            .materials
            .entry(block["name"].as_str().unwrap().to_owned())
            .or_default() += 1;
    }
    if before != stats.edits {
        pack(data, palette, &cells);
    }
    Ok(())
}

fn int(doc: &Compound, field: &str) -> Result<i32> {
    match doc.get(field) {
        Some(Value::Int(i)) => Ok(*i),
        Some(Value::Byte(i)) => Ok(i32::from(*i)),
        _ => bail!("missing or invalid {field}"),
    }
}

pub fn apply(doc: &mut Compound, (x, z): Coord, edits: &Column, stats: &mut Stats) -> Result<bool> {
    ensure!(
        (int(doc, "xPos")?, int(doc, "zPos")?) == (x, z),
        "chunk coordinate mismatch"
    );
    let version = int(doc, "DataVersion")?;
    ensure!(
        version >= 2860,
        "unsupported pre-1.18 chunk version {version}"
    );
    let mut protected = HashSet::new();
    if !edits.is_empty() {
        ensure!(
            matches!(doc.get("Status"),Some(Value::String(s)) if s=="minecraft:full" || s=="full"),
            "cannot edit incomplete chunk"
        );
        match doc.get("block_entities") {
            Some(Value::List(List::Compound(entities))) => {
                for e in entities {
                    protected.insert([int(e, "x")?, int(e, "y")?, int(e, "z")?]);
                }
            }
            Some(Value::List(List::End)) | None => (),
            _ => bail!("invalid block_entities"),
        }
    }
    let Some(Value::List(List::Compound(sections))) = doc.get_mut("sections") else {
        bail!("missing chunk sections");
    };
    let start = stats.edits;
    for (sy, changes) in edits {
        let section = sections
            .iter_mut()
            .find(|s| int(s, "Y").ok() == Some(*sy))
            .with_context(|| format!("missing section Y={sy}"))?;
        let Some(Value::Compound(data)) = section.get_mut("block_states") else {
            bail!("section Y={sy} lacks block_states");
        };
        modify(data, changes, version >= 5023, &protected, stats)?;
    }
    let changed = stats.edits != start;
    if changed || edits.is_empty() {
        for section in sections {
            section.remove("BlockLight");
            section.remove("SkyLight");
        }
        doc.remove("isLightOn");
        if let Some(Value::Compound(extra)) = doc.get_mut("fabric:attachments") {
            extra.remove("worldmirror:capture_receipt");
        }
        if changed {
            // Vanilla primes the missing maps from the edited states on
            // chunk load, using its exact motion, fluid and leaf predicates.
            doc.remove("Heightmaps");
            stats.columns += 1;
        }
        stats.relit += 1;
        return Ok(true);
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn padded_indices_survive_all_palette_width_changes() -> Result<()> {
        for n in [1, 2, 16, 17, 32, 33, 64, 65, 128, 129, 256, 257, 1024, 4096] {
            let entries = (0..n).map(|i| compound! {""=>i.to_string()}).collect();
            let cells = std::array::from_fn(|i| i % n);
            let mut data = Compound::new();
            pack(&mut data, entries, &cells);
            assert_eq!(unpack(&data, n)?, cells);
            assert_eq!(data.contains_key("data"), n > 1);
        }
        Ok(())
    }

    #[test]
    fn preserve_legacy_encoding_and_reject_malformed_indices() -> Result<()> {
        let mut data = compound! {
            "palette"=>List::Compound(vec![compound!{"Name"=>"minecraft:stone"}])
        };
        let block = json!({"name":"minecraft:oak_log","properties":{"axis":"z"}});
        modify(
            &mut data,
            &[([0, 0, 0], block.clone())],
            false,
            &HashSet::new(),
            &mut Stats::default(),
        )?;
        let Value::List(List::Compound(entries)) = &data["palette"] else {
            bail!("expected compounds")
        };
        assert_eq!(
            entries[0],
            compound! {"Name"=>"minecraft:oak_log","Properties"=>compound!{"axis"=>"z"}}
        );
        assert_eq!(state(&entries[0])?, block);
        data.insert("data", vec![-1i64; 256]);
        assert!(unpack(&data, 2).is_err());
        data.insert("data", vec![0i64; 255]);
        assert!(unpack(&data, 2).is_err());
        Ok(())
    }
}
