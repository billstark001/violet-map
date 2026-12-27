//! Compact the water volume for camera fog. Three BMP code units per run
//! (section, amount + local YZX start, count), no voxel arrays crossing WASM.
//! All codes are below 0xd800. A completely flooded section takes one run.
use crate::scene::State;

pub(super) fn append(
    out: &mut String,
    section: u8,
    states: &[u16],
    scene: &[State],
    indices: &[u16; 4096],
) {
    let water = |&id: &u16| {
        scene[id as usize]
            .fluid
            .as_ref()
            .filter(|f| &*f.kind == "minecraft:water")
            .map_or(0, |f| f.amount)
    };
    if !states.iter().any(|id| water(id) > 0) {
        return;
    }
    let amounts: Vec<_> = states.iter().map(water).collect();
    let mut i = 0;
    while i < 4096 {
        let start = i;
        let amount = amounts.get(indices[i] as usize).copied().unwrap_or(0);
        i += 1;
        if amount == 0 {
            continue;
        }
        while i < 4096 && amounts.get(indices[i] as usize) == Some(&amount) {
            i += 1;
        }
        for n in [
            section as u32 + 32,
            u32::from(amount) * 4096 + start as u32,
            (i - start) as u32 + 32,
        ] {
            out.push(char::from_u32(n).unwrap());
        }
    }
}
