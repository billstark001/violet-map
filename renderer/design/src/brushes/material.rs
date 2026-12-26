//! Fields and masks are deliberately evaluated within the Rust scan. No
//! script callback, random stream or mutable lookup can affect iteration order.
use super::{Host, P, add, in_bounds, neighbors};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap},
};
use violet_core::{plan::parse_state, resources::matches};

pub(super) fn name(s: &str) -> &str {
    let k = s.split('[').next().unwrap();
    k.strip_prefix("minecraft:").unwrap_or(k)
}
pub(super) fn air(s: &str) -> bool {
    crate::materials::AIR.contains(&name(s))
}

pub(super) type Props = BTreeMap<String, String>;
pub(super) fn properties(s: &str) -> Result<Props> {
    let mut parsed = parse_state(s)?;
    Ok(serde_json::from_value(parsed["properties"].take())?)
}
pub(super) fn state(k: &str, props: Props) -> String {
    if props.is_empty() {
        return k.to_owned();
    }
    let fields = props
        .into_iter()
        .map(|(n, v)| format!("{n}={v}"))
        .collect::<Vec<_>>()
        .join(",");
    format!("{k}[{fields}]")
}

pub(super) fn preserve(old: &str, desired: &str) -> Result<String> {
    let mut dest = properties(desired)?;
    let src = properties(old)?;
    let explicit = desired
        .split_once('[')
        .map_or("", |(_, fields)| fields.trim_end_matches(']'));
    for (k, v) in &mut dest {
        if let Some(previous) = src.get(k)
            && !explicit
                .split(',')
                .any(|pair| pair.split_once('=').is_some_and(|(key, _)| key == k))
        {
            v.clone_from(previous);
        }
    }
    let result = state(name(desired), dest);
    parse_state(&result)?;
    Ok(result)
}

fn hash(p: P, seed: u64) -> u64 {
    // SplitMix64 finalizer applied successively to seed and signed coordinates.
    p.into_iter().fold(seed, |h, n| {
        let mut x = h.wrapping_add(n as u64).wrapping_add(0x9e3779b97f4a7c15);
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
        x ^ (x >> 31)
    })
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Field {
    Linear {
        from: P,
        to: P,
    },
    Radial {
        center: P,
        radius: f64,
    },
    Noise {
        scale: i32,
        #[serde(default)]
        seed: u64,
    },
    Invert {
        field: Box<Field>,
    },
    Multiply {
        a: Box<Field>,
        b: Box<Field>,
    },
    Max {
        a: Box<Field>,
        b: Box<Field>,
    },
}
impl Field {
    pub(super) fn cost(&self) -> Result<usize> {
        match self {
            Self::Linear { from, to } => ensure!(from != to, "linear field has zero length"),
            Self::Radial { radius, .. } => {
                ensure!(radius.is_finite() && *radius > 0., "invalid radius")
            }
            Self::Noise { scale, .. } => {
                ensure!(*scale > 0, "noise scale must be positive");
                return Ok(8);
            }
            Self::Invert { field } => return Ok(1 + field.cost()?),
            Self::Multiply { a, b } | Self::Max { a, b } => return Ok(1 + a.cost()? + b.cost()?),
        }
        Ok(1)
    }

    pub(super) fn sample(&self, p: P) -> f64 {
        match self {
            Self::Linear { from, to } => {
                let mut dot = 0.;
                let mut sq = 0.;
                for i in 0..3 {
                    let d = to[i] as f64 - from[i] as f64;
                    dot += (p[i] as f64 - from[i] as f64) * d;
                    sq += d * d;
                }
                (dot / sq).clamp(0., 1.)
            }
            Self::Radial { center, radius } => {
                let d = (0..3)
                    .map(|i| (p[i] as f64 - center[i] as f64).powi(2))
                    .sum::<f64>();
                (1. - d.sqrt() / radius).clamp(0., 1.)
            }
            Self::Noise { scale, seed } => {
                let base = p.map(|c| c.div_euclid(*scale));
                let f = p.map(|c| {
                    let t = c.rem_euclid(*scale) as f64 / *scale as f64;
                    t * t * (3. - 2. * t)
                });
                let mut out = 0.;
                for i in 0..8 {
                    let mut weight = 1.;
                    let q = std::array::from_fn(|axis| {
                        let side = (i >> axis) & 1;
                        weight *= if side == 0 { 1. - f[axis] } else { f[axis] };
                        base[axis].wrapping_add(side)
                    });
                    out += weight * hash(q, *seed) as f64 / u64::MAX as f64;
                }
                out.clamp(0., 1.)
            }
            Self::Invert { field } => 1. - field.sample(p),
            Self::Multiply { a, b } => a.sample(p) * b.sample(p),
            Self::Max { a, b } => a.sample(p).max(b.sample(p)),
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Mask {
    blocks: Option<Vec<String>>,
    properties: Option<Props>,
    #[serde(skip)]
    property_cache: RefCell<HashMap<String, bool>>,
    original: bool,
    protected: Option<bool>,
    selection: Option<String>,
    surface: Option<bool>,
    field: Option<Field>,
    range: Option<[f64; 2]>,
    all: Vec<Mask>,
    any: Option<Vec<Mask>>,
    not: Option<Box<Mask>>,
    offset: Option<P>,
}
impl Mask {
    pub(super) fn cost(&self, host: &Host) -> Result<usize> {
        let mut cost = usize::from(self.offset.is_some())
            + usize::from(self.protected.is_some())
            + usize::from(self.selection.is_some())
            + usize::from(self.surface.is_some()) * 7
            + usize::from(self.any.is_some())
            + usize::from(self.not.is_some())
            + self.all.len();
        if let Some(props) = &self.properties {
            ensure!(
                !props.is_empty()
                    && props.iter().all(|(key, v)| !key.is_empty()
                        && !v.is_empty()
                        && key.len() <= 128
                        && v.len() <= 128),
                "invalid property mask"
            );
            cost += props.len();
        }
        if let Some(n) = &self.selection {
            ensure!(
                host.tools.selections.contains_key(n),
                "unknown selection {n:?}"
            );
        }
        if let Some(names) = &self.blocks {
            ensure!(
                !names.is_empty() && names.iter().all(|s| !s.is_empty() && s.len() <= 512),
                "invalid block mask"
            );
            cost += names.len();
        }
        if let Some(f) = &self.field {
            let [lo, hi] = self.range.context("field mask requires range")?;
            ensure!(
                0. <= lo && lo <= hi && hi <= 1.,
                "expected 0 <= range min <= max <= 1"
            );
            cost += f.cost()?;
        } else {
            ensure!(self.range.is_none(), "range requires field");
        }
        for m in self
            .all
            .iter()
            .chain(self.any.iter().flatten())
            .chain(self.not.as_deref())
        {
            cost += m.cost(host)?;
        }
        Ok(cost)
    }

    pub(super) fn test(&self, host: &Host, mut p: P) -> Result<bool> {
        if let Some(d) = self.offset {
            p = add(p, d)?;
            ensure!(in_bounds(host, p), "mask offset outside selection at {p:?}");
        }
        if self
            .selection
            .as_ref()
            .is_some_and(|n| !host.tools.selections[n].contains(&p))
            || self.protected.is_some_and(|v| host.is_protected(p) != v)
        {
            return Ok(false);
        }
        let read = |q| {
            if self.original {
                host.original(q)
            } else {
                host.get(q)
            }
        };
        if let Some(allowed) = &self.blocks {
            let b = read(p)?;
            if !allowed.iter().any(|s| {
                let m = s.strip_prefix("minecraft:").unwrap_or(s);
                matches(m, if m.contains('[') { b } else { name(b) })
            }) {
                return Ok(false);
            }
        }
        if let Some(want) = &self.properties {
            let b = read(p)?;
            let mut cache = self.property_cache.borrow_mut();
            let matched = match cache.get(b) {
                Some(&hit) => hit,
                None => {
                    let state = properties(b)?;
                    let hit = want.iter().all(|(key, pattern)| {
                        state.get(key).is_some_and(|value| matches(pattern, value))
                    });
                    if cache.len() < 4096 {
                        cache.insert(b.to_owned(), hit);
                    }
                    hit
                }
            };
            if !matched {
                return Ok(false);
            }
        }
        if let Some(want) = self.surface {
            let mut exposed = false;
            if !air(read(p)?) {
                for q in neighbors(p, false) {
                    if air(read(q)?) {
                        exposed = true;
                        break;
                    }
                }
            }
            if want != exposed {
                return Ok(false);
            }
        }
        if let (Some(f), Some([lo, hi])) = (&self.field, self.range)
            && !(lo..=hi).contains(&f.sample(p))
        {
            return Ok(false);
        }
        for m in &self.all {
            if !m.test(host, p)? {
                return Ok(false);
            }
        }
        if let Some(m) = &self.not
            && m.test(host, p)?
        {
            return Ok(false);
        }
        if let Some(options) = &self.any {
            for m in options {
                if m.test(host, p)? {
                    return Ok(true);
                }
            }
            return Ok(false);
        }
        Ok(true)
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum Pattern {
    Fixed(String),
    Paint(Paint),
}
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Paint {
    Weighted {
        states: Vec<String>,
        weights: Vec<u32>,
        #[serde(default)]
        seed: u64,
    },
    Checker {
        states: Vec<String>,
        size: i32,
    },
    Field {
        states: Vec<String>,
        field: Field,
    },
}

impl Pattern {
    pub(super) fn cost(&self) -> Result<usize> {
        use Paint::*;
        let (states, cost): (&[String], usize) = match self {
            Self::Fixed(k) => (std::slice::from_ref(k), 1),
            Self::Paint(Checker { states, size }) => {
                ensure!(*size > 0, "checker size must be positive");
                (states, 1)
            }
            Self::Paint(Field { states, field }) => (states, field.cost()?),
            Self::Paint(Weighted {
                states, weights, ..
            }) => {
                ensure!(
                    weights.len() == states.len() && weights.iter().all(|&w| w > 0),
                    "one positive weight per state required"
                );
                (states, weights.len())
            }
        };
        ensure!((1..=4096).contains(&states.len()), "invalid pattern size");
        for k in states {
            parse_state(k)?;
        }
        Ok(cost)
    }
    pub(super) fn at(&self, p: P) -> &str {
        use Paint::*;
        let result = match self {
            Self::Fixed(k) => k,
            Self::Paint(Checker { states, size }) => {
                let i = p
                    .iter()
                    .map(|v| v.div_euclid(*size) as i64)
                    .sum::<i64>()
                    .rem_euclid(states.len() as i64);
                &states[i as usize]
            }
            Self::Paint(Field { states, field }) => {
                let i = (field.sample(p) * states.len() as f64) as usize;
                &states[i.min(states.len() - 1)]
            }
            Self::Paint(Weighted {
                states,
                weights,
                seed,
            }) => {
                let sum = weights.iter().map(|&w| w as u64).sum::<u64>();
                let point = hash(p, *seed) % sum;
                let mut upto = 0;
                let i = weights
                    .iter()
                    .position(|&w| {
                        upto += w as u64;
                        point < upto
                    })
                    .unwrap();
                &states[i]
            }
        };
        result.strip_prefix("minecraft:").unwrap_or(result)
    }
}
