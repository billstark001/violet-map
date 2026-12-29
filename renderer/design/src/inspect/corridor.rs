//! Check exposed walking surfaces along each segment of a proposed route.
//! A column may be visited on multiple decks. Cache its geometry once, but
//! evaluate it separately against the grade on each visit.
use super::{
    Site,
    walk::{self, Waypoint},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, hash_map::Entry};

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Options {
    pub points: Vec<Waypoint>,
    pub width: f64,
    pub height: f64,
    pub tolerance: f64,
    pub layers: bool,
    pub flat_ends: bool,
    pub errors_only: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            points: Vec::new(),
            width: 1.,
            height: 2.,
            tolerance: 0.5,
            layers: false,
            flat_ends: false,
            errors_only: false,
        }
    }
}

struct Sample {
    station: f64,
    offset: f64,
    x: i64,
    target: f64,
    z: i64,
}

impl Sample {
    fn key(&self) -> (f64, f64, i64, f64, i64) {
        (self.station, self.offset, self.x, self.target, self.z)
    }
}

// Project onto the dominant axis. The search band follows a long diagonal
// without scanning its bounding rectangle. Keep exact integer dot products
// until the division, including at flat end planes.
fn strip(
    site: &dyn Site,
    (x0, y0, z0): Waypoint,
    (x1, y1, z1): Waypoint,
    width: f64,
    flat: bool,
) -> Result<(f64, Vec<Sample>)> {
    let dx = i64::from(x1) - i64::from(x0);
    let dz = i64::from(z1) - i64::from(z0);
    let length = (dx as f64).hypot(dz as f64);
    ensure!(length > 0., "a segment needs horizontal extent");
    let flip = dz.abs() > dx.abs();
    let (du, dv) = if flip { (dz, dx) } else { (dx, dz) };
    let radius = width / 2.;
    let reach = (radius * length / du.abs() as f64).ceil() as i64;
    let span = 2 * i128::from(reach) + 1;
    let work = span
        .checked_mul(span + i128::from(du.abs()))
        .and_then(|n| usize::try_from(n).ok())
        .context("corridor size overflow")?;
    site.charge(work)?;
    let dx = i128::from(dx);
    let dz = i128::from(dz);
    let squared = (dx * dx + dz * dz) as f64;
    let mut samples = Vec::new();
    for u in du.min(0) - reach..=du.max(0) + reach {
        let mid = ((i128::from(u) * i128::from(dv)) as f64 / du as f64).round_ties_even() as i64;
        for v in mid - reach..=mid + reach {
            let (i, k) = if flip { (v, u) } else { (u, v) };
            let (a, b) = (i128::from(i), i128::from(k));
            let t = (a * dx + b * dz) as f64 / squared;
            if flat && !(0.0..=1.0).contains(&t) {
                continue;
            }
            let t = t.clamp(0., 1.);
            if (i as f64 - t * dx as f64).hypot(k as f64 - t * dz as f64) < radius {
                site.charge(24)?;
                samples.push(Sample {
                    station: t * length,
                    offset: (b * dx - a * dz) as f64 / length,
                    x: i64::from(x0) + i,
                    target: y0 + t * (y1 - y0),
                    z: i64::from(z0) + k,
                });
            }
        }
    }
    samples.sort_unstable_by(|a, b| a.key().partial_cmp(&b.key()).unwrap());
    Ok((length, samples))
}

#[derive(Serialize)]
struct Surface<'a> {
    foot: f64,
    floor: &'a str,
    clearance: f64,
    stop: i64,
    ceiling: Option<&'a str>,
}

impl Surface<'_> {
    fn output_cost(&self) -> usize {
        192 + (self.floor.len() + self.ceiling.map_or(0, str::len)) / 4
    }
}

fn surfaces(site: &dyn Site, x: i64, z: i64, bottom: i64, top: i64) -> Result<Vec<Surface<'_>>> {
    let mut stop = top;
    let mut ceiling = None;
    let mut layers = Vec::new();
    for y in (bottom..top).rev() {
        let Some(block) = walk::block(site, [x, y, z])? else {
            break;
        };
        let h = walk::profile(block);
        if h == walk::CLEAR {
            continue;
        }
        if h > 0 && stop > y + 1 {
            let foot = y as f64 + f64::from(h) / 2.;
            site.charge(32)?;
            layers.push(Surface {
                foot,
                floor: block,
                clearance: stop as f64 - foot,
                stop,
                ceiling,
            });
        }
        stop = y;
        ceiling = Some(block);
    }
    Ok(layers)
}

// Use decimal formatting to avoid double-rounding at half-decimal ties.
fn rounded(value: f64) -> f64 {
    format!("{value:.4}").parse().unwrap()
}

pub fn inspect(site: &dyn Site, options: Options) -> Result<Value> {
    walk::validate(&options.points)?;
    let Options {
        points,
        width,
        height,
        tolerance,
        layers,
        flat_ends,
        errors_only,
    } = options;
    ensure!(
        width.is_finite()
            && height.is_finite()
            && tolerance.is_finite()
            && width >= 1.
            && height > 0.
            && tolerance >= 0.,
        "expected finite width >= 1, height > 0, tolerance >= 0"
    );
    let bottom = i64::from(site.origin()[1]);
    let top = bottom + i64::from(i32::try_from(site.size()[1])?);
    let mut columns = HashMap::new();
    let mut samples = Vec::new();
    let mut failures = 0usize;
    let mut distance = 0.;
    for (leg, pair) in points.windows(2).enumerate() {
        let (length, band) = strip(site, pair[0], pair[1], width, flat_ends)?;
        for Sample {
            station,
            offset,
            x,
            target,
            z,
        } in band
        {
            let levels = match columns.entry((x, z)) {
                Entry::Occupied(e) => e.into_mut(),
                Entry::Vacant(e) => {
                    site.charge(28)?;
                    e.insert(surfaces(site, x, z, bottom, top)?)
                }
            };
            site.charge(levels.len())?;
            // Top-down order selects the upper surface on an exact tie.
            let delta = |s: &Surface<'_>| (s.foot - target).abs();
            let nearest = levels.iter().min_by(|a, b| delta(a).total_cmp(&delta(b)));
            let below = walk::block(site, [x, target.ceil() as i64 - 1, z])?;
            let problem = if below.is_none() || target + height > top as f64 {
                Some("outside")
            } else {
                match nearest {
                    Some(s) if delta(s) <= tolerance + 1e-9 => {
                        if s.clearance >= height {
                            None
                        } else if s.ceiling.is_none() {
                            Some("outside")
                        } else {
                            Some("obstruction")
                        }
                    }
                    _ => Some("grade"),
                }
            };
            if problem.is_some() {
                failures += 1;
            } else if errors_only {
                continue;
            }
            site.charge(384 + nearest.map_or(0, Surface::output_cost))?;
            let mut row = json!({"leg":leg,"station":rounded(distance+station),"offset":rounded(offset),
                "x":x,"z":z,"expected":rounded(target),"surface":nearest,"problem":problem});
            if layers {
                site.charge(levels.iter().map(Surface::output_cost).sum())?;
                row["layers"] = serde_json::to_value(levels)?;
            }
            if problem.is_some() {
                let at = walk::block(site, [x, target.floor() as i64, z])?;
                site.charge((at.map_or(0, str::len) + below.map_or(0, str::len)) / 4)?;
                row["atFoot"] = json!(at);
                row["below"] = json!(below);
            }
            samples.push(row);
        }
        distance += length;
    }
    let mut report = json!({"width":width,"height":height,"tolerance":tolerance,
        "length":rounded(distance),"columns":columns.len(),"failures":failures});
    report["samples"] = Value::Array(samples);
    Ok(report)
}
