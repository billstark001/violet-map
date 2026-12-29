//! Java section encoding shared by sparse plan edits and dense volume generation.
use serde_json::Value as State;
use valence_nbt::{Compound, List, Value, compound};

pub fn width(count: usize) -> usize {
    (usize::BITS - count.saturating_sub(1).leading_zeros()).max(4) as usize
}

pub fn pack(data: &mut Compound, palette: &[Compound], cells: &[usize; 4096]) {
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

pub fn entry(state: &State, modern: bool) -> Compound {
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
