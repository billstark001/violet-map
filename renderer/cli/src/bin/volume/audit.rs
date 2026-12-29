//! Detect six-connected components that do not reach the bottom of the model.
//! Only X runs and their connections in adjacent rows/layers are stored.
use super::input::{self, Grid};
use anyhow::Result;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};

pub fn read(path: &Path, exclude_fluids: bool) -> Result<Value> {
    let grid: Grid = input::read_json(path)?;
    grid.validate()?;
    let bytes = grid.read_cells(path)?;
    Ok(audit(&grid, &bytes, exclude_fluids))
}

#[derive(Clone, Copy)]
struct Run {
    left: usize,
    right: usize, // exclusive
    parent: usize,
}

// The smaller run index always wins. Label zero is a virtual union of the
// entire bottom plane, regardless of whether its islands connect in the crop.
fn root(runs: &mut [Run], mut k: usize) -> usize {
    while runs[k].parent != k {
        let next = runs[k].parent;
        runs[k].parent = runs[next].parent;
        k = runs[k].parent;
    }
    k
}

fn connect(runs: &mut [Run], start: usize, end: usize, other: usize, limit: usize) {
    let (mut k, mut j) = (start, other);
    while k < end && j < limit {
        let (a, b) = (runs[k], runs[j]);
        if a.left < b.right && b.left < a.right {
            let x = root(runs, k);
            let y = root(runs, j);
            runs[x.max(y)].parent = x.min(y);
        }
        if a.right <= b.right {
            k += 1;
        }
        if a.right >= b.right {
            j += 1;
        }
    }
}

struct Group {
    lo: [usize; 3],
    hi: [usize; 3],
    count: usize,
    names: BTreeMap<String, usize>,
    closest: Option<(usize, [usize; 3], usize)>,
}

impl Group {
    fn new() -> Self {
        Self {
            lo: [usize::MAX; 3],
            hi: [0; 3],
            count: 0,
            names: BTreeMap::new(),
            closest: None,
        }
    }
    fn report(self, grid: &Grid) -> Value {
        let world =
            |p: [usize; 3]| -> [i32; 3] { std::array::from_fn(|i| grid.origin[i] + p[i] as i32) };
        let contact = self.closest.map(|(gap, p, y)| {
            let q = [p[0], y, p[2]];
            json!({"gap":gap, "from":p, "to":q, "fromWorld":world(p), "toWorld":world(q)})
        });
        let boundary = (0..3).any(|i| self.lo[i] == 0 || self.hi[i] + 1 == grid.size[i] as usize);
        json!({"count":self.count, "min":self.lo,"max":self.hi,
               "worldMin":world(self.lo),"worldMax":world(self.hi),
               "touchesBoundary":boundary,"blocks":self.names,"nearestGroundedBelow":contact})
    }
}

fn audit(grid: &Grid, bytes: &[u8], exclude_fluids: bool) -> Value {
    let [width, height, depth] = grid.size.map(|s| s as usize);
    let live: Vec<bool> = grid
        .palette
        .iter()
        .map(|v| {
            let id = v
                .strip_prefix("minecraft:")
                .unwrap_or(v)
                .split('[')
                .next()
                .unwrap();
            !(matches!(id, "air" | "cave_air" | "void_air")
                || exclude_fluids && matches!(id, "water" | "lava"))
        })
        .collect();
    let mut offsets = vec![1];
    let mut runs = vec![Run {
        left: 0,
        right: 0,
        parent: 0,
    }];
    let mut occupied = 0;
    for row in 0..height * depth {
        let start = runs.len();
        let mut begin = None;
        for x in 0..width {
            let filled = live[grid.index(bytes, row * width + x)];
            if filled && begin.is_none() {
                begin = Some(x);
            }
            if (!filled || x + 1 == width)
                && let Some(left) = begin.take()
            {
                let right = x + usize::from(filled);
                occupied += right - left;
                runs.push(Run {
                    left,
                    right,
                    parent: if row < depth { 0 } else { runs.len() },
                });
            }
        }
        let end = runs.len();
        offsets.push(end);
        if !row.is_multiple_of(depth) {
            connect(&mut runs, start, end, offsets[row - 1], offsets[row]);
        }
        if row >= depth {
            connect(
                &mut runs,
                start,
                end,
                offsets[row - depth],
                offsets[row - depth + 1],
            );
        }
    }
    let mut groups = BTreeMap::new();
    let mut below = vec![u16::MAX; width * depth];
    let mut counts = BTreeMap::<String, usize>::new();
    for row in 0..height * depth {
        let (y, z) = (row / depth, row % depth);
        for k in offsets[row]..offsets[row + 1] {
            let label = root(&mut runs, k);
            let r = runs[k];
            if label == 0 {
                below[z * width + r.left..z * width + r.right].fill(y as u16);
                continue;
            }
            let group = groups.entry(label).or_insert_with(Group::new);
            for x in r.left..r.right {
                let p = [x, y, z];
                for (i, &v) in p.iter().enumerate() {
                    group.lo[i] = group.lo[i].min(v);
                    group.hi[i] = group.hi[i].max(v);
                }
                group.count += 1;
                let name = &grid.palette[grid.index(bytes, row * width + x)];
                *group.names.entry(name.clone()).or_default() += 1;
                *counts.entry(name.clone()).or_default() += 1;
                let floor = below[z * width + x];
                if floor != u16::MAX {
                    let gap = y - 1 - floor as usize;
                    if group.closest.is_none_or(|(old, ..)| gap < old) {
                        group.closest = Some((gap, p, floor as usize));
                    }
                }
            }
        }
    }
    let mut groups = groups.into_values().collect::<Vec<_>>();
    groups.sort_by_key(|g| std::cmp::Reverse(g.count));
    let floating = counts.values().sum::<usize>();
    json!({"size":grid.size, "origin":grid.origin, "excludeFluids":exclude_fluids,
        "occupied":occupied, "grounded":occupied-floating, "floating":floating,
        "components":groups.len(),"totals":counts,
        "groups":groups.into_iter().map(|g|g.report(grid)).collect::<Vec<_>>() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridges_join_late_and_diagonal_contacts_do_not() -> Result<()> {
        let grid: Grid = serde_json::from_value(json!({
            "size":[8,4,2],
            "origin":[-4,16,0],
            "palette":["air","stone","minecraft:water"]
        }))?;
        let mut bytes = [0u8; 128];
        let mut place = |x: usize, y: usize, z: usize, id| bytes[2 * (x + 8 * (z + 2 * y))] = id;
        for x in 0..8 {
            place(x, 0, 0, 1);
        }
        place(0, 1, 0, 1);
        place(0, 2, 0, 1);
        place(3, 2, 0, 1);
        for x in 0..4 {
            place(x, 2, 1, 1);
        }
        place(4, 3, 1, 1);
        place(5, 3, 1, 1);
        place(5, 3, 0, 1);
        place(7, 1, 0, 2);
        place(7, 2, 0, 1);
        let d = audit(&grid, &bytes, false);
        assert_eq!(d["components"], 1);
        assert_eq!(d["floating"], 3);
        assert_eq!(d["groups"][0]["worldMin"], json!([0, 19, 0]));
        assert_eq!(d["groups"][0]["nearestGroundedBelow"]["gap"], 2);
        let d = audit(&grid, &bytes, true);
        assert_eq!(d["components"], 2);
        assert_eq!(d["floating"], 4);
        Ok(())
    }
}
