//! Finite regions are evaluated in world space against a single immutable input.
//! Generated cells are charged before expansion, including discarded overlaps.
use super::{Host, MAX_CELLS, P, Points, add, bounds, charge, in_bounds, neighbors};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::collections::VecDeque;

#[derive(Deserialize)]
#[serde(untagged)]
pub(super) enum Region {
    Named(String),
    Shape(Shape),
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Shape {
    Box {
        from: P,
        to: P,
    },
    Layer {
        name: String,
    },
    Group {
        name: String,
    },
    Tag {
        name: String,
    },
    Sphere {
        center: P,
        radius: i32,
    },
    Ellipsoid {
        center: P,
        radii: P,
    },
    Cylinder {
        center: P,
        radius: i32,
        height: i32,
    },
    Cone {
        center: P,
        radius: i32,
        height: i32,
    },
    Pyramid {
        center: P,
        radius: i32,
        height: i32,
    },
    Polygon {
        vertices: Vec<[i32; 2]>,
        y: [i32; 2],
    },
    Points {
        points: Vec<P>,
    },
    Line {
        from: P,
        to: P,
        #[serde(default)]
        radius: i32,
    },
    Path {
        points: Vec<P>,
        #[serde(default)]
        radius: i32,
    },
    Spline {
        points: Vec<P>,
        #[serde(default)]
        radius: i32,
    },
    Bezier {
        points: [P; 4],
        #[serde(default)]
        radius: i32,
    },
    Flood {
        seed: P,
        from: P,
        to: P,
    },
    Union {
        regions: Vec<Region>,
    },
    Intersect {
        regions: Vec<Region>,
    },
    Difference {
        regions: Vec<Region>,
    },
    Dilate {
        region: Box<Region>,
        radius: u32,
    },
    Erode {
        region: Box<Region>,
        radius: u32,
    },
    Shell {
        region: Box<Region>,
        thickness: u32,
    },
    Shift {
        region: Box<Region>,
        offset: P,
    },
    Extrude {
        region: Box<Region>,
        path: Vec<P>,
        #[serde(default)]
        curve: Curve,
    },
}

pub(super) fn grid(host: &mut Host, a: P, b: P, mut f: impl FnMut(P) -> bool) -> Result<Points> {
    let (low, high) = bounds(a, b);
    ensure!(
        in_bounds(host, low) && in_bounds(host, high),
        "region outside selection: {low:?}..{high:?}"
    );
    let volume = (0..3)
        .try_fold(1usize, |n, i| {
            n.checked_mul(high[i].abs_diff(low[i]) as usize + 1)
        })
        .context("region too large")?;
    charge(host, volume)?;
    let mut result = Points::new();
    for y in low[1]..=high[1] {
        for z in low[2]..=high[2] {
            for x in low[0]..=high[0] {
                let p = [x, y, z];
                if f(p) {
                    result.insert(p);
                }
            }
        }
    }
    Ok(result)
}

pub(super) fn morph(
    host: &mut Host,
    mut cells: Points,
    radius: u32,
    grow: bool,
    walls: bool,
) -> Result<Points> {
    ensure!(radius <= 256, "morphology radius must be at most 256");
    for _ in 0..radius {
        if cells.is_empty() {
            break;
        }
        charge(host, cells.len())?;
        if grow {
            let mut next = cells.clone();
            for &p in &cells {
                for q in neighbors(p, walls) {
                    ensure!(in_bounds(host, q), "dilation outside selection at {q:?}");
                    next.insert(q);
                }
                ensure!(next.len() <= MAX_CELLS, "dilation too large");
            }
            cells = next;
        } else {
            cells = cells
                .iter()
                .copied()
                .filter(|&p| neighbors(p, walls).all(|q| cells.contains(&q)))
                .collect();
        }
    }
    Ok(cells)
}

impl Region {
    pub(super) fn cells(&self, host: &mut Host) -> Result<Points> {
        use Shape::*;
        let shape = match self {
            Self::Named(name) => {
                let cells = host
                    .tools
                    .selections
                    .get(name)
                    .with_context(|| format!("unknown selection {name:?}"))?
                    .clone();
                charge(host, cells.len())?;
                return Ok((*cells).clone());
            }
            Self::Shape(shape) => shape,
        };
        match shape {
            Layer { name } | Group { name } | Tag { name } => {
                let stack = host.stack.selected(
                    matches!(shape, Layer { .. }).then_some(name.as_str()),
                    matches!(shape, Group { .. }).then_some(name.as_str()),
                    matches!(shape, Tag { .. }).then_some(name.as_str()),
                )?;
                for layer in &stack.layers {
                    if !stack.hidden(layer) {
                        host.charge(layer.count())?;
                    }
                }
                let cells = stack.raw(&host.base);
                ensure!(cells.len() <= MAX_CELLS, "object selection too large");
                Ok(cells.into_keys().collect())
            }
            Box { from, to } => grid(host, *from, *to, |_| true),
            Sphere { center, radius } => ellipsoid(host, *center, [*radius; 3]),
            Ellipsoid { center, radii } => ellipsoid(host, *center, *radii),
            Cylinder {
                center,
                radius,
                height,
            }
            | Cone {
                center,
                radius,
                height,
            }
            | Pyramid {
                center,
                radius,
                height,
            } => {
                ensure!(
                    *radius >= 0 && *height >= 1,
                    "expected nonnegative radius and positive height"
                );
                let r = *radius;
                let top = add(*center, [r, *height - 1, r])?;
                let base = add(*center, [-r, 0, -r])?;
                grid(host, base, top, |[x, y, z]| {
                    let width = if matches!(shape, Cylinder { .. }) || *height == 1 {
                        r as f64
                    } else {
                        r as f64 * (top[1] - y) as f64 / (*height - 1) as f64
                    };
                    let dx = (x - center[0]) as f64;
                    let dz = (z - center[2]) as f64;
                    if matches!(shape, Pyramid { .. }) {
                        dx.abs().max(dz.abs()) <= width
                    } else {
                        dx * dx + dz * dz <= width * width
                    }
                })
            }
            Polygon { vertices, y } => {
                ensure!(
                    (3..=4096).contains(&vertices.len()),
                    "polygon needs 3 to 4096 vertices"
                );
                let [x0, z0] =
                    std::array::from_fn(|i| vertices.iter().map(|v| v[i]).min().unwrap());
                let [x1, z1] =
                    std::array::from_fn(|i| vertices.iter().map(|v| v[i]).max().unwrap());
                let work = (x0.abs_diff(x1) as u128 + 1)
                    * (z0.abs_diff(z1) as u128 + 1)
                    * (y[0].abs_diff(y[1]) as u128 + 1)
                    * vertices.len() as u128;
                ensure!(
                    work <= 16 * MAX_CELLS as u128,
                    "polygon test budget exceeded"
                );
                host.charge(work as usize / 8)?;
                grid(host, [x0, y[0], z0], [x1, y[1], z1], |[x, _, z]| {
                    inside(vertices, x, z)
                })
            }
            Points { points } => {
                charge(host, points.len())?;
                ensure!(
                    points.iter().all(|&p| in_bounds(host, p)),
                    "point outside selection"
                );
                Ok(points.iter().copied().collect())
            }
            Line { from, to, radius } => curve(host, &[*from, *to], *radius, Curve::Straight),
            Path { points, radius } => curve(host, points, *radius, Curve::Straight),
            Spline { points, radius } => curve(host, points, *radius, Curve::Spline),
            Bezier { points, radius } => curve(host, points, *radius, Curve::Bezier),
            Flood { seed, from, to } => flood(host, *seed, *from, *to),
            Union { regions } | Intersect { regions } | Difference { regions } => {
                let (first, rest) = regions
                    .split_first()
                    .context("at least one region required")?;
                let mut cells = first.cells(host)?;
                for region in rest {
                    let rhs = region.cells(host)?;
                    match shape {
                        Union { .. } => {
                            cells.extend(rhs);
                            ensure!(cells.len() <= MAX_CELLS, "union too large")
                        }
                        Intersect { .. } => {
                            host.charge(cells.len())?;
                            cells.retain(|p| rhs.contains(p));
                        }
                        _ => {
                            for p in rhs {
                                cells.remove(&p);
                            }
                        }
                    }
                }
                Ok(cells)
            }
            Dilate { region, radius } | Erode { region, radius } => {
                let cells = region.cells(host)?;
                morph(host, cells, *radius, matches!(shape, Dilate { .. }), false)
            }
            Shell { region, thickness } => {
                ensure!(*thickness > 0, "shell thickness must be positive");
                let mut cells = region.cells(host)?;
                let interior = morph(host, cells.clone(), *thickness, false, false)?;
                cells.retain(|p| !interior.contains(p));
                Ok(cells)
            }
            Extrude {
                region,
                path,
                curve,
            } => {
                let points = region.cells(host)?;
                let spine = trace(host, path, *curve)?;
                charge(host, points.len().saturating_mul(spine.len()))?;
                let mut out = super::Points::new();
                for anchor in spine {
                    let offset = std::array::from_fn(|i| anchor[i] - path[0][i]);
                    for &p in &points {
                        let q = add(p, offset)?;
                        ensure!(in_bounds(host, q), "extrusion outside selection at {q:?}");
                        out.insert(q);
                    }
                }
                Ok(out)
            }
            Shift { region, offset } => {
                let cells = region.cells(host)?;
                cells
                    .into_iter()
                    .map(|p| {
                        let q = add(p, *offset)?;
                        ensure!(in_bounds(host, q), "shift outside selection at {q:?}");
                        Ok(q)
                    })
                    .collect()
            }
        }
    }
}

fn ellipsoid(host: &mut Host, center: P, radii: P) -> Result<Points> {
    ensure!(radii.iter().all(|&r| r >= 0), "negative radius");
    grid(
        host,
        add(center, radii.map(|r| -r))?,
        add(center, radii)?,
        |p| {
            let distance = (0..3)
                .map(|i| {
                    let t = (p[i] - center[i]) as f64 / radii[i].max(1) as f64;
                    t * t
                })
                .sum::<f64>();
            distance <= 1.0 + 1e-12
        },
    )
}

// Even-odd rule in the XZ plane. Boundary cells are included.
fn inside(vertices: &[[i32; 2]], x: i32, z: i32) -> bool {
    let mut prev = *vertices.last().unwrap();
    let mut odd = false;
    for &[u, v] in vertices {
        let [a, b] = prev;
        let d = i64::from(x - a) * i64::from(v - b) - i64::from(z - b) * i64::from(u - a);
        if d == 0 && (u.min(a)..=u.max(a)).contains(&x) && (v.min(b)..=v.max(b)).contains(&z) {
            return true;
        }
        if (v > z) != (b > z) && (d > 0) == (b > v) {
            odd = !odd
        }
        prev = [u, v];
    }
    odd
}

fn flood(host: &mut Host, seed: P, a: P, b: P) -> Result<Points> {
    let (lo, hi) = bounds(a, b);
    ensure!(
        in_bounds(host, lo) && in_bounds(host, hi),
        "flood bounds outside selection"
    );
    let within = |p: P| (0..3).all(|i| p[i] >= lo[i] && p[i] <= hi[i]);
    ensure!(within(seed), "flood seed outside region");
    let seed_state = host.get(seed)?.to_owned();
    let target = Host::normalize(&seed_state)?;
    let mut palette = std::collections::HashMap::from([(seed_state, true)]);
    let mut found = Points::from([seed]);
    let mut queue = VecDeque::from([seed]);
    while let Some(p) = queue.pop_front() {
        host.charge(1)?;
        for q in neighbors(p, false) {
            if !within(q) || found.contains(&q) {
                continue;
            }
            let block = host.get(q)?;
            let same = match palette.get(block) {
                Some(&same) => same,
                None => {
                    let same = Host::normalize(block)? == target;
                    palette.insert(block.to_owned(), same);
                    same
                }
            };
            if same {
                found.insert(q);
                ensure!(found.len() <= MAX_CELLS, "connected component too large");
                queue.push_back(q);
            }
        }
    }
    Ok(found)
}

#[derive(PartialEq, Deserialize, Clone, Copy, Default)]
#[serde(rename_all = "snake_case")]
pub(super) enum Curve {
    #[default]
    Straight,
    Bezier,
    Spline,
}

pub(super) fn trace(host: &mut Host, points: &[P], kind: Curve) -> Result<Vec<P>> {
    ensure!(
        (2..=65536).contains(&points.len()),
        "expected 2 to 65536 path points"
    );
    ensure!(
        kind != Curve::Bezier || points.len() == 4,
        "cubic Bezier requires four controls"
    );
    ensure!(
        points.iter().all(|&p| in_bounds(host, p)),
        "path control outside selection"
    );
    let mut spine = Vec::new();
    let count = if kind == Curve::Bezier {
        1
    } else {
        points.len() - 1
    };
    for i in 0..count {
        let control = match kind {
            Curve::Bezier => [points[0], points[1], points[2], points[3]],
            Curve::Straight => [points[i], points[i], points[i + 1], points[i + 1]],
            Curve::Spline => [
                points[i.saturating_sub(1)],
                points[i],
                points[i + 1],
                points[(i + 2).min(points.len() - 1)],
            ],
        };
        let length = control
            .windows(2)
            .map(|ab| {
                (0..3)
                    .map(|j| ab[0][j].abs_diff(ab[1][j]) as usize)
                    .max()
                    .unwrap()
            })
            .sum::<usize>();
        let steps = length.max(1) * if kind == Curve::Straight { 1 } else { 3 };
        charge(host, steps + 1)?;
        for k in 0..=steps {
            let t = k as f64 / steps as f64;
            let s = 1.0 - t;
            let p = std::array::from_fn(|j| {
                let [a, b, c, d] = control.map(|v| v[j] as f64);
                let value = match kind {
                    Curve::Straight => b * s + c * t,
                    Curve::Bezier => {
                        a * s * s * s + 3. * b * t * s * s + 3. * c * t * t * s + d * t * t * t
                    }
                    Curve::Spline => {
                        b + 0.5
                            * t
                            * (c - a
                                + t * (2. * a - 5. * b + 4. * c - d
                                    + t * (3. * b - a - 3. * c + d)))
                    }
                };
                value.round() as i32
            });
            ensure!(in_bounds(host, p), "curve outside selection at {p:?}");
            if spine.last() != Some(&p) {
                spine.push(p);
            }
        }
        ensure!(spine.len() <= MAX_CELLS, "curve too large");
    }
    Ok(spine)
}

fn curve(host: &mut Host, points: &[P], radius: i32, kind: Curve) -> Result<Points> {
    ensure!(radius >= 0, "expected nonnegative radius");
    let spine = trace(host, points, kind)?.into_iter().collect::<Points>();
    if radius == 0 {
        return Ok(spine);
    }
    let mut result = Points::new();
    for p in spine {
        result.extend(ellipsoid(host, p, [radius; 3])?);
        ensure!(result.len() <= MAX_CELLS, "path too large");
    }
    Ok(result)
}
