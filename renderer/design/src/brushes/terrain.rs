//! Height-map operations read a bounded rectangle before submitting any edits.
use super::{
    Args, Host, Mask, P, Pattern, Value, Writes, bounds, charge, in_bounds, material::air, publish,
};
use anyhow::{Context, Result, ensure};
use std::sync::Arc;

pub(super) fn run(host: &mut Host, op: &str, a: &mut Args) -> Result<Value> {
    let (lo, hi) = bounds(a.need("from")?, a.need("to")?);
    ensure!(
        in_bounds(host, lo) && in_bounds(host, hi),
        "terrain outside selection"
    );
    let [w, h, d]: [usize; 3] = std::array::from_fn(|i| lo[i].abs_diff(hi[i]) as usize + 1);
    charge(host, w * h * d)?;
    let mask: Mask = a.take("mask")?.unwrap_or_default();
    host.charge((w * h * d).saturating_mul(mask.cost(host)?))?;
    let mut heights = vec![None; w * d];
    let xyz = |index: usize, y| [lo[0] + (index % w) as i32, y, lo[2] + (index / w) as i32];
    for (i, b) in heights.iter_mut().enumerate() {
        for y in (lo[1]..=hi[1]).rev() {
            if !air(host.get(xyz(i, y))?) {
                *b = Some(y);
                break;
            }
        }
    }
    let mut next = heights.clone();
    let mut depth = 0;
    let mut top = None;
    let mut fill = "dirt".to_string();
    match op {
        "smooth" => {
            let passes: u32 = a.take("passes")?.unwrap_or(1);
            ensure!(
                (1..=32).contains(&passes),
                "expected 1..32 smoothing passes"
            );
            host.charge(w * d * passes as usize)?;
            for _ in 0..passes {
                let mut target = next.clone();
                for (i, cell) in target.iter_mut().enumerate() {
                    if cell.is_none() {
                        continue;
                    }
                    let (x, z) = (i % w, i / w);
                    let mut total = 0.;
                    let mut count = 0.;
                    for dz in z.saturating_sub(1)..=(z + 1).min(d - 1) {
                        for dx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                            if let Some(y) = next[dz * w + dx] {
                                total += y as f64;
                                count += 1.;
                            }
                        }
                    }
                    *cell = Some((total / count).round() as i32);
                }
                next = target;
            }
        }
        "flatten" => {
            let level: i32 = a.need("y")?;
            ensure!((lo[1]..=hi[1]).contains(&level), "flatten y outside bounds");
            for y in next.iter_mut().flatten() {
                *y = level;
            }
        }
        "naturalize" => {
            depth = a.take("depth")?.unwrap_or(3i32);
            ensure!((0..=256).contains(&depth), "depth outside 0..256");
            top = Some(Pattern::Fixed("grass_block".into()));
        }
        "overlay" => top = Some(a.need("pattern")?),
        _ => unreachable!(),
    }
    if op != "overlay" {
        if let Some(p) = a.take("pattern")? {
            top = Some(p);
        }
        if let Some(b) = a.take("foundation")? {
            fill = b;
        }
        Host::normalize(&fill)?;
    }
    a.finish()?;
    if let Some(t) = &top {
        host.charge((w * d).saturating_mul(t.cost()?))?;
    }
    let mut writes = Writes::new();
    let mut set = |p: P, b: &str| -> Result<()> {
        if mask.test(host, p)? {
            writes.insert(p, Arc::from(b));
        }
        Ok(())
    };
    for (i, source) in heights.into_iter().enumerate() {
        let Some(y) = source else { continue };
        let level = next[i].context("missing height")?;
        if op == "overlay" {
            ensure!(
                y < hi[1],
                "overlay needs one air cell above {:?}",
                xyz(i, y)
            );
            let pos = xyz(i, y + 1);
            set(pos, top.as_ref().unwrap().at(pos))?;
            continue;
        }
        let dest = xyz(i, level);
        let state = if let Some(p) = &top {
            p.at(dest)
        } else {
            host.get(xyz(i, y))?
        };
        if level > y {
            for below in y..level {
                set(xyz(i, below), &fill)?;
            }
        } else if level < y {
            for above in level + 1..=y {
                set(xyz(i, above), "air")?;
            }
        }
        if op == "naturalize" {
            for below in level.saturating_sub(depth).max(lo[1])..level {
                if !air(host.get(xyz(i, below))?) {
                    set(xyz(i, below), &fill)?;
                }
            }
        }
        if level != y || top.is_some() {
            set(dest, state)?;
        }
    }
    publish(host, writes)
}
