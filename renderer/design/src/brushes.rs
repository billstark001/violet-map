//! Finite, deterministic world-space editing. Both Starlark and the JSON CLI
//! enter through apply(). Reading a brush never sees its own tentative writes.
use crate::Host;
use anyhow::{Context, Result, ensure};
use geometry::{Region, morph};
use material::{Field, Mask, Pattern, preserve};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
};
use transform::{Clipboard, Paste, placements};
mod geometry;
mod material;
mod terrain;
mod transform;
type Writes = std::collections::BTreeMap<P, Arc<str>>;
type P = [i32; 3];
type Points = BTreeSet<P>;
const MAX_CELLS: usize = 1 << 20;
fn charge(host: &mut Host, n: usize) -> Result<()> {
    ensure!(n <= MAX_CELLS, "brush exceeds {MAX_CELLS} cells");
    host.charge(n)
}
fn bounds(a: P, b: P) -> (P, P) {
    (
        std::array::from_fn(|i| a[i].min(b[i])),
        std::array::from_fn(|i| a[i].max(b[i])),
    )
}
fn add(a: P, b: P) -> Result<P> {
    let mut p = a;
    for i in 0..3 {
        p[i] = a[i].checked_add(b[i]).context("coordinate overflow")?;
    }
    Ok(p)
}
fn in_bounds(host: &Host, p: P) -> bool {
    let (lo, hi) = host.bounds();
    (0..3).all(|i| (lo[i]..=hi[i]).contains(&p[i]))
}
fn neighbors(p: P, horizontal: bool) -> impl Iterator<Item = P> {
    [
        [1, 0, 0],
        [-1, 0, 0],
        [0, 0, 1],
        [0, 0, -1],
        [0, 1, 0],
        [0, -1, 0],
    ]
    .into_iter()
    .take(if horizontal { 4 } else { 6 })
    .map(move |v| std::array::from_fn(|i| p[i].saturating_add(v[i])))
}
#[derive(Clone, Default, Debug)]
pub struct Tools {
    selections: HashMap<String, Arc<Points>>,
    clipboards: HashMap<String, Clipboard>,
}

// Validate all command arguments, including unused keys. Prevent a typo in a
// mask or operation from silently overwriting the whole destination region.
struct Args(Map<String, Value>);
impl Args {
    fn take<T: DeserializeOwned>(&mut self, name: &str) -> Result<Option<T>> {
        self.0
            .remove(name)
            .map(|v| serde_json::from_value(v).with_context(|| format!("invalid {name}")))
            .transpose()
    }
    fn need<T: DeserializeOwned>(&mut self, name: &str) -> Result<T> {
        self.take(name)?.with_context(|| format!("missing {name}"))
    }
    fn finish(&self) -> Result<()> {
        ensure!(
            self.0.is_empty(),
            "unknown brush options: {:?}",
            self.0.keys().collect::<Vec<_>>()
        );
        Ok(())
    }
    fn region(&mut self, host: &mut Host) -> Result<Points> {
        let region: Region = if let Some(r) = self.take("region")? {
            r
        } else {
            Region::Shape(geometry::Shape::Box {
                from: self.need("from")?,
                to: self.need("to")?,
            })
        };
        region.cells(host)
    }
    fn clipboard(&mut self) -> Result<String> {
        Ok(self
            .take("clipboard")?
            .unwrap_or_else(|| "default".to_string()))
    }
}

fn check_name(name: &str) -> Result<()> {
    ensure!(
        !name.trim().is_empty() && name.len() <= 256,
        "invalid selection or clipboard name"
    );
    Ok(())
}
fn filtered(host: &mut Host, points: Points, mask: &Mask) -> Result<Points> {
    let cost = mask.cost(host)?;
    if cost == 0 {
        return Ok(points);
    }
    host.charge(points.len().saturating_mul(cost))?;
    let mut out = Points::new();
    for p in points {
        if mask.test(host, p)? {
            out.insert(p);
        }
    }
    Ok(out)
}

fn report(host: &Host, points: &Points) -> Result<Value> {
    let mut counts = std::collections::BTreeMap::new();
    let mut lo = [i32::MAX; 3];
    let mut hi = [i32::MIN; 3];
    for &p in points {
        *counts.entry(material::name(host.get(p)?)).or_insert(0usize) += 1;
        for i in 0..3 {
            lo[i] = lo[i].min(p[i]);
            hi[i] = hi[i].max(p[i]);
        }
    }
    Ok(
        json!({"selected":points.len(),"bounds":(!points.is_empty()).then_some([lo,hi]),"materials":counts}),
    )
}

fn publish(host: &mut Host, writes: Writes) -> Result<Value> {
    ensure!(writes.len() <= MAX_CELLS, "too many brush writes");
    let mut changed = 0;
    let mut palette = BTreeSet::new();
    for (&p, b) in &writes {
        ensure!(!host.is_protected(p), "protected position {p:?}");
        if host.get(p)? != b.as_ref() {
            changed += 1
        }
        if palette.insert(b.as_ref()) {
            Host::normalize(b)?;
        }
    }
    let count = writes.len();
    for (p, b) in writes {
        host.put(p, &b)?;
    }
    Ok(json!({"written":count,"changed":changed}))
}

fn paint(host: &mut Host, points: Points, pattern: &Pattern, keep: bool) -> Result<Value> {
    host.charge(points.len().saturating_mul(pattern.cost()?))?;
    let mut writes = Writes::new();
    let mut palette: HashMap<(&str, &str), Arc<str>> = HashMap::new();
    for p in points {
        let old = if keep { host.get(p)? } else { "" };
        let desired = pattern.at(p);
        let state = if let Some(b) = palette.get(&(old, desired)) {
            b.clone()
        } else {
            let b: Arc<str> = if keep {
                preserve(old, desired)?.into()
            } else {
                Arc::from(desired)
            };
            palette.insert((old, desired), b.clone());
            b
        };
        writes.insert(p, state);
    }
    publish(host, writes)
}

fn transfer(host: &mut Host, op: &str, a: &mut Args) -> Result<Value> {
    let skip_air = a.take("skip_air")?.unwrap_or(false);
    let mut writes = Writes::new();
    let clip = match op {
        "copy" | "cut" | "move" | "stack" | "transform" => {
            let pts = a.region(host)?;
            let source: Mask = a.take("source_mask")?.unwrap_or_default();
            let pts = filtered(host, pts, &source)?;
            let clip = Clipboard::capture(host, &pts, a.take("pivot")?, skip_air)?;
            if matches!(op, "cut" | "move" | "transform") {
                let air = Arc::from("air");
                for p in pts {
                    if !skip_air || !material::air(host.get(p)?) {
                        writes.insert(p, Arc::clone(&air));
                    }
                }
            }
            clip
        }
        _ => {
            let n = a.clipboard()?;
            host.tools
                .clipboards
                .get(&n)
                .with_context(|| format!("unknown clipboard {n:?}"))?
                .clone()
        }
    };
    if matches!(op, "copy" | "cut") {
        let n = a.clipboard()?;
        check_name(&n)?;
        a.finish()?;
        let mut report = publish(host, writes)?;
        report["copied"] = json!(clip.len());
        report["pivot"] = json!(clip.pivot);
        host.tools.clipboards.insert(n, clip);
        return Ok(report);
    }
    let mut origin = match op {
        "move" => add(clip.pivot, a.need("offset")?)?,
        "transform" | "stack" => clip.pivot,
        _ => a.need("to")?,
    };
    let positions = if matches!(op, "clone" | "stack") {
        if let Some(distribution) = a.take("distribution")? {
            ensure!(op == "clone", "stack requires step and count");
            placements(host, origin, Some(distribution), 0, [0; 3])?
        } else {
            let step = a.need("step")?;
            if op == "stack" {
                origin = add(origin, step)?;
            }
            placements(host, origin, None, a.need("count")?, step)?
        }
    } else {
        vec![(origin, 0)]
    };
    let mask: Mask = if matches!(op, "move" | "transform") {
        // Destination filtering would lose source cells that fail the mask.
        Mask::default()
    } else {
        a.take("mask")?.unwrap_or_default()
    };
    let paste = Paste {
        clip: &clip,
        positions: &positions,
        rotate: a.take("rotate")?.unwrap_or(0),
        turn: if matches!(op, "clone" | "stack") {
            a.take("turn")?.unwrap_or(0)
        } else {
            0
        },
        mirror: a.take("mirror")?,
        skip_air,
        mask: &mask,
    };
    a.finish()?;
    paste.append(host, &mut writes)?;
    let mut report = publish(host, writes)?;
    report["instances"] = json!(positions.len());
    Ok(report)
}

/// Resolve a preview selection with exactly the same region grammar and
/// bounds checks as a brush, including the session's named selections.
pub fn region_points(host: &mut Host, region: Value) -> Result<BTreeSet<[i32; 3]>> {
    serde_json::from_value::<Region>(region)?.cells(host)
}

/// Apply a brush mask to resolved coordinates, including session-only regions
/// such as the most recent edit. No selection is saved in the host.
pub fn mask_points(host: &mut Host, points: Points, mask: Value) -> Result<Points> {
    charge(host, points.len())?;
    filtered(host, points, &serde_json::from_value(mask)?)
}

/// Read-only commands may update transient tools, never a document layer.
/// Invalid commands still need normal validation in apply().
pub fn read_only(command: &Value) -> bool {
    matches!(
        command.get("op").and_then(Value::as_str),
        Some("count" | "select" | "copy" | "sample")
    )
}

/// Execute against the host's current layer. Publish the host only on success.
pub fn apply(host: &mut Host, command: &Value) -> Result<Value> {
    let mut args = Args(
        command
            .as_object()
            .context("brush must be an object")?
            .clone(),
    );
    let op: String = args.need("op")?;
    let op = op.as_str();
    match op {
        "copy" | "cut" | "paste" | "move" | "stack" | "transform" | "clone" => {
            return transfer(host, op, &mut args);
        }
        "sample" => {
            let field: Field = args.need("field")?;
            let points: Vec<P> = args.need("points")?;
            args.finish()?;
            charge(host, points.len())?;
            host.charge(points.len().saturating_mul(field.cost()?))?;
            return Ok(
                json!({"values":points.into_iter().map(|p|field.sample(p)).collect::<Vec<_>>() }),
            );
        }
        "smooth" | "flatten" | "overlay" | "naturalize" => {
            return terrain::run(host, op, &mut args);
        }
        _ => {}
    }
    let mask = args.take::<Mask>("mask")?;
    ensure!(op != "replace" || mask.is_some(), "replace requires a mask");
    let mask = mask.unwrap_or_default();
    let keep = args.take("preserve_properties")?.unwrap_or(false);
    let pattern = args.take::<Pattern>("pattern")?;
    let mut pts = match op {
        "select" | "count" | "fill" | "replace" | "clear" | "walls" | "hollow" => {
            args.region(host)?
        }
        _ => {
            ensure!(!args.0.contains_key("type"), "unexpected brush type");
            args.0.insert("type".into(), json!(op));
            let shape = serde_json::from_value(Value::Object(std::mem::take(&mut args.0)))?;
            Region::Shape(shape).cells(host)?
        }
    };
    if matches!(op, "walls" | "hollow") {
        let thickness = args.take("thickness")?.unwrap_or(1);
        ensure!(thickness > 0, "thickness must be positive");
        let core = morph(host, pts.clone(), thickness, false, op == "walls")?;
        if op == "walls" {
            pts.retain(|p| !core.contains(p))
        } else {
            pts = core
        }
    }
    let pts = filtered(host, pts, &mask)?;
    if matches!(op, "count" | "select") {
        ensure!(
            pattern.is_none() && !keep,
            "read-only operation cannot specify a pattern"
        );
        let summary = report(host, &pts)?;
        if op == "select" {
            let name: String = args.need("name")?;
            check_name(&name)?;
            args.finish()?;
            host.tools.selections.insert(name, Arc::new(pts));
        }
        args.finish()?;
        return Ok(summary);
    }
    args.finish()?;
    let pattern = if op == "clear" || op == "hollow" {
        ensure!(
            pattern.is_none() && !keep,
            "clearing cannot paint a pattern"
        );
        Pattern::Fixed("air".into())
    } else {
        pattern.context("missing brush pattern")?
    };
    paint(host, pts, &pattern, keep)
}

#[cfg(test)]
mod tests;
