//! Clipboard coordinates are relative to a pivot. All transforms are applied
//! to source cells read before the edit, including for overlapping moves.
use super::{
    Host, P, Points, Writes, add, charge, in_bounds,
    material::{Mask, air, name, properties, state},
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{collections::HashMap, sync::Arc};
type ClipboardCells = Vec<(P, Arc<str>)>;

#[derive(Debug, Clone)]
pub(super) struct Clipboard {
    pub(super) pivot: P,
    cells: Arc<ClipboardCells>,
}

impl Clipboard {
    pub(super) fn len(&self) -> usize {
        self.cells.len()
    }
    pub(super) fn capture(
        host: &mut Host,
        points: &Points,
        pivot: Option<P>,
        skip_air: bool,
    ) -> Result<Self> {
        ensure!(!points.is_empty(), "cannot copy an empty selection");
        let pivot = pivot
            .unwrap_or_else(|| std::array::from_fn(|i| points.iter().map(|p| p[i]).min().unwrap()));
        ensure!(in_bounds(host, pivot), "clipboard pivot outside selection");
        let mut palette = HashMap::<&str, Arc<str>>::new();
        let mut cells = Vec::new();
        for &p in points {
            ensure!(
                !host.base.protected.contains(&p),
                "copying block entities is unsupported at {p:?}"
            );
            let b = host.get(p)?;
            if skip_air && air(b) {
                continue;
            }
            let offset = std::array::from_fn(|i| p[i] - pivot[i]);
            cells.push((
                offset,
                palette.entry(b).or_insert_with(|| Arc::from(b)).clone(),
            ));
        }
        ensure!(!cells.is_empty(), "nothing to copy");
        Ok(Self {
            pivot,
            cells: Arc::new(cells),
        })
    }
}

// Signed distance using a right-handed XZ map. +90° sends north to east.
#[derive(Debug, Copy, Clone, Hash, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Mirror {
    X,
    Z,
}

#[derive(Debug, Clone, Copy)]
struct Orientation {
    quarter: i32,
    mirror: Option<Mirror>,
}
const DIR: [&str; 4] = ["north", "east", "south", "west"];
impl Orientation {
    fn new(rotate: i32, mirror: Option<Mirror>) -> Result<Self> {
        ensure!(
            rotate % 90 == 0,
            "rotation must be a multiple of 90 degrees"
        );
        Ok(Self {
            quarter: (rotate / 90).rem_euclid(4),
            mirror,
        })
    }
    fn point(self, [mut x, y, mut z]: P) -> P {
        match self.mirror {
            Some(Mirror::X) => x = -x,
            Some(Mirror::Z) => z = -z,
            None => {}
        }
        for _ in 0..self.quarter {
            (x, z) = (-z, x);
        }
        [x, y, z]
    }
    fn face(self, f: &str) -> &'static str {
        let i = DIR.iter().position(|&s| s == f).unwrap() as i32;
        let j = match self.mirror {
            Some(Mirror::X) => -i,
            Some(Mirror::Z) => 2 - i,
            None => i,
        };
        DIR[(j + self.quarter).rem_euclid(4) as usize]
    }
    fn value(self, key: &str, v: &str) -> Result<String> {
        if key == "rotation" {
            let i = v.parse::<i32>()?;
            ensure!((0..16).contains(&i), "invalid rotation");
            let n = match self.mirror {
                Some(Mirror::X) => -i,
                Some(Mirror::Z) => 8 - i,
                None => i,
            };
            return Ok((n + 4 * self.quarter).rem_euclid(16).to_string());
        }
        if key == "axis" && self.quarter % 2 == 1 {
            return Ok(match v {
                "x" => "z",
                "z" => "x",
                _ => v,
            }
            .to_owned());
        }
        let parts: Vec<_> = v
            .split('_')
            .map(|s| match s {
                "left" if self.mirror.is_some() => "right",
                "right" if self.mirror.is_some() => "left",
                d if DIR.contains(&d) => self.face(d),
                d => d,
            })
            .collect();
        // Rail curves spell the north/south component first, and straight
        // rails use canonical north_south or east_west for either direction.
        if key == "shape" && parts.len() == 2 && parts.iter().all(|d| DIR.contains(d)) {
            let (a, b) = (parts[0], parts[1]);
            if matches!(a, "north" | "south") == matches!(b, "north" | "south") {
                return Ok(if matches!(a, "north" | "south") {
                    "north_south"
                } else {
                    "east_west"
                }
                .into());
            }
            if matches!(b, "north" | "south") {
                return Ok(format!("{b}_{a}"));
            }
        }
        Ok(parts.join("_"))
    }
    fn state(self, s: &str) -> Result<String> {
        if self.quarter == 0 && self.mirror.is_none() {
            return Ok(s.to_owned());
        }
        let mut props = properties(s)?;
        for (k, v) in std::mem::take(&mut props) {
            let new_key = if DIR.contains(&k.as_str()) {
                self.face(&k).to_owned()
            } else {
                k
            };
            let value = self.value(&new_key, &v)?;
            props.insert(new_key, value);
        }
        Ok(state(name(s), props))
    }
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Distribution {
    Grid {
        size: [usize; 3],
        spacing: P,
    },
    Radial {
        radius: i32,
        count: usize,
    },
    Points {
        offsets: Vec<P>,
    },
    Path {
        offsets: Vec<P>,
        spacing: usize,
        #[serde(default)]
        curve: super::geometry::Curve,
        #[serde(default)]
        align: bool,
    },
}

pub(super) fn placements(
    host: &mut Host,
    origin: P,
    distribution: Option<Distribution>,
    count: usize,
    step: P,
) -> Result<Vec<(P, i32)>> {
    let mut out = Vec::new();
    let multiple = |axis: usize, n: usize, delta: P| {
        delta[axis]
            .checked_mul(n as i32)
            .context("placement overflow")
    };
    match distribution {
        None => {
            ensure!((1..=65536).contains(&count), "invalid instance count");
            for n in 0..count {
                out.push(add(
                    origin,
                    [
                        multiple(0, n, step)?,
                        multiple(1, n, step)?,
                        multiple(2, n, step)?,
                    ],
                )?);
            }
        }
        Some(Distribution::Grid { size, spacing }) => {
            let total = size
                .into_iter()
                .try_fold(1usize, usize::checked_mul)
                .context("grid overflow")?;
            ensure!((1..=65536).contains(&total), "invalid instance count");
            for y in 0..size[1] {
                for z in 0..size[2] {
                    for x in 0..size[0] {
                        out.push(add(
                            origin,
                            [
                                multiple(0, x, spacing)?,
                                multiple(1, y, spacing)?,
                                multiple(2, z, spacing)?,
                            ],
                        )?);
                    }
                }
            }
        }
        Some(Distribution::Radial { radius, count }) => {
            ensure!(
                radius >= 0 && (1..=65536).contains(&count),
                "invalid radius or instance count"
            );
            for i in 0..count {
                let (s, c) = (std::f64::consts::TAU * i as f64 / count as f64).sin_cos();
                out.push(add(
                    origin,
                    [
                        (radius as f64 * s).round() as i32,
                        0,
                        (-f64::from(radius) * c).round() as i32,
                    ],
                )?);
            }
        }
        Some(Distribution::Path {
            offsets,
            spacing,
            curve,
            align,
        }) => {
            ensure!(spacing > 0, "path spacing must be positive");
            let path = offsets
                .into_iter()
                .map(|v| add(origin, v))
                .collect::<Result<Vec<_>>>()?;
            let spine = super::geometry::trace(host, &path, curve)?;
            ensure!(
                spine.len().div_ceil(spacing) <= 65536,
                "too many path instances"
            );
            let along = spine
                .iter()
                .enumerate()
                .step_by(spacing)
                .map(|(i, &p)| {
                    let mut angle = 0;
                    if align && spine.len() > 1 {
                        let (start, end) = if i + 1 < spine.len() {
                            (p, spine[i + 1])
                        } else {
                            (spine[i - 1], p)
                        };
                        let dx = end[0] - start[0];
                        let dz = end[2] - start[2];
                        angle = if dx != 0 {
                            dx.signum() * 90
                        } else if dz > 0 {
                            180
                        } else {
                            0
                        };
                    }
                    (p, angle)
                })
                .collect();
            return Ok(along);
        }
        Some(Distribution::Points { offsets }) => {
            ensure!(
                (1..=65536).contains(&offsets.len()),
                "invalid instance count"
            );
            for p in offsets {
                out.push(add(origin, p)?)
            }
        }
    }
    Ok(out.into_iter().map(|p| (p, 0)).collect())
}

pub(super) struct Paste<'a> {
    pub clip: &'a Clipboard,
    pub positions: &'a [(P, i32)],
    pub rotate: i32,
    pub turn: i32,
    pub mirror: Option<Mirror>,
    pub skip_air: bool,
    pub mask: &'a Mask,
}
impl Paste<'_> {
    pub(super) fn append(&self, host: &mut Host, writes: &mut Writes) -> Result<()> {
        let n = self
            .clip
            .len()
            .checked_mul(self.positions.len())
            .context("too many pasted cells")?;
        charge(host, n)?;
        host.charge(n.saturating_mul(self.mask.cost(host)?))?;
        let mut cache = HashMap::new();
        Orientation::new(self.rotate, self.mirror)?;
        Orientation::new(self.turn, None)?;
        for (i, &(pivot, angle)) in self.positions.iter().enumerate() {
            let angle = angle + self.rotate.rem_euclid(360) + i as i32 * self.turn.rem_euclid(360);
            let t = Orientation::new(angle, self.mirror)?;
            for (p, b) in self.clip.cells.iter() {
                if self.skip_air && air(b) {
                    continue;
                }
                let q = add(pivot, t.point(*p))?;
                ensure!(in_bounds(host, q), "paste outside selection at {q:?}");
                if self.mask.test(host, q)? {
                    let k = (t.quarter, b.as_ref());
                    let state = match cache.get(&k) {
                        Some(b) => Arc::clone(b),
                        None => {
                            let rotated: Arc<str> = t.state(b)?.into();
                            cache.insert(k, rotated.clone());
                            rotated
                        }
                    };
                    writes.insert(q, state);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rotates_multipart_states_and_reflections() -> Result<()> {
        let t = Orientation::new(90, None)?;
        let m = Orientation::new(0, Some(Mirror::X))?;
        assert_eq!(t.point([0, 1, -1]), [1, 1, 0]);
        for (state, expected) in [
            ("spruce_log[axis=x]", "axis=z"),
            ("oak_fence[north=true]", "east=true"),
            ("spruce_sign[rotation=3]", "rotation=7"),
            ("rail[shape=north_east]", "shape=south_east"),
            ("powered_rail[shape=east_west]", "shape=north_south"),
            ("rail[shape=ascending_west]", "shape=ascending_north"),
        ] {
            assert!(t.state(state)?.contains(expected), "{state}");
        }
        let st = m.state("oak_stairs[shape=inner_left,facing=east]")?;
        assert!(st.contains("shape=inner_right") && st.contains("facing=west"));
        assert!(m.state("oak_door[hinge=right]")?.contains("hinge=left"));
        assert!(Orientation::new(45, None).is_err());
        Ok(())
    }
}
