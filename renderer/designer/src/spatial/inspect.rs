use super::{bounds, name};
use crate::Editor;
use anyhow::{Context, Result, ensure};
use glam::{DVec3, IVec3};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use violet_design::{Point, Projection};

mod measure;

pub type Anchors = BTreeMap<String, Anchor>;

#[derive(Clone, Serialize)]
pub struct Anchor {
    at: Point,
    right: Point,
    up: Point,
    out: Point,
    direction: &'static str,
}

pub(super) fn axis(n: [f64; 3]) -> Option<Point> {
    let v = DVec3::from(n);
    let k = v.abs().max_element();
    if k < 0.999999 || (v.length_squared() - 1.).abs() > 1e-6 {
        return None;
    }
    Some(n.map(|x| x.round() as i32))
}

impl Anchor {
    pub(super) fn new(at: Point, out: Point) -> Result<Self> {
        let direction = match out {
            [1, 0, 0] => "east",
            [-1, 0, 0] => "west",
            [0, 1, 0] => "top",
            [0, -1, 0] => "bottom",
            [0, 0, 1] => "south",
            [0, 0, -1] => "north",
            _ => anyhow::bail!("normal must be a signed unit axis"),
        };
        // An observer outside this face sees 'right' on the right. From
        // above, north is up. Looking up from below retains east on the right.
        let up = match out[1] {
            1 => -IVec3::Z,
            -1 => IVec3::Z,
            _ => IVec3::Y,
        };
        Ok(Self {
            at,
            out,
            right: up.cross(out.into()).to_array(),
            up: up.to_array(),
            direction,
        })
    }
    fn translate(&self, local: Point, offset: Point) -> Result<Point> {
        let mut p = self.at;
        for (i, v) in p.iter_mut().enumerate() {
            let n = i64::from(*v)
                + i64::from(offset[i])
                + [self.right, self.up, self.out]
                    .iter()
                    .zip(local)
                    .map(|(a, b)| i64::from(a[i]) * i64::from(b))
                    .sum::<i64>();
            *v = i32::try_from(n).context("anchor coordinate overflow")?;
        }
        Ok(p)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reference {
    anchor: String,
    #[serde(default)]
    local: Point,
    #[serde(default)]
    offset: Point,
    #[serde(rename = "as")]
    kind: Option<String>,
}

/// Only explicit anchor objects are substituted. Existing coordinate arrays,
/// selection names, clipboard names and Starlark parameter data are untouched.
pub(super) fn resolve(v: &mut Value, anchors: &Anchors) -> Result<()> {
    match v {
        Value::Object(m) if m.get("anchor").is_some_and(Value::is_string) => {
            let r: Reference = serde_json::from_value(v.take())?;
            let a = anchors
                .get(&r.anchor)
                .with_context(|| format!("unknown anchor {:?}", r.anchor))?;
            let p = a.translate(r.local, r.offset)?;
            *v = match r.kind.as_deref().unwrap_or("block") {
                "block" => json!(p),
                "center" => json!(p.map(|v| v as f64 + 0.5)),
                "direction" | "normal" if r.local == [0; 3] && r.offset == [0; 3] => {
                    if r.kind.as_deref() == Some("direction") {
                        json!(a.direction)
                    } else {
                        json!(a.out)
                    }
                }
                _ => anyhow::bail!("expected block/center or unshifted direction/normal"),
            };
        }
        Value::Object(o) => {
            for child in o.values_mut() {
                resolve(child, anchors)?;
            }
        }
        Value::Array(arr) => {
            for child in arr {
                resolve(child, anchors)?;
            }
        }
        _ => {}
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Inspect {
    at: Option<Point>,
    measure: Option<measure::Measure>,
    to: Option<Point>,
    save: Option<String>,
    normal: Option<Point>,
    slice: Option<Slice>,
    scan: Option<Point>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Slice {
    axis: String,
    radius: [u32; 2],
    depth: Option<u32>,
}

impl Editor {
    pub(super) fn describe_block(&self, at: Point) -> Result<Value> {
        let stack = &self.book.current().stack;
        let mut layer = None;
        let writes:Vec<_>=stack.layers.iter().filter_map(|l|{
            let state=l.at(&self.base,at)?;
            let visible=!stack.hidden(l);
            if visible {layer=Some(l.name.as_str());}
            Some(json!({"layer":l.name,"group":l.group,"state":state,"visible":visible,"locked":stack.locked(l)}))
        }).collect();
        Ok(
            json!({"at":at,"original":self.base.original(at)?,"composed":self.projection.get(&self.base,at)?,
            "layer":layer,"protected":stack.is_protected(&self.base,at),"stack":writes}),
        )
    }

    pub(crate) fn inspect(&mut self, query: Inspect) -> Result<Value> {
        let Inspect {
            at,
            measure,
            to,
            save,
            normal,
            slice,
            scan,
        } = query;
        if let Some(query) = measure {
            ensure!(
                at.is_none()
                    && to.is_none()
                    && save.is_none()
                    && normal.is_none()
                    && slice.is_none()
                    && scan.is_none(),
                "inspect.measure excludes point inspection fields"
            );
            return Ok(json!({"measure":query.run(self)?}));
        }
        let at = at.context("inspect requires at or measure")?;
        let mut result = self.describe_block(at)?;
        if let Some(to) = to {
            self.base.original(to)?;
            let a = DVec3::from(at.map(f64::from));
            let b = DVec3::from(to.map(f64::from));
            let d = b - a;
            let horizontal = d.with_y(0.).length();
            result["measure"] = json!({"to":to,"delta":d.as_ivec3().to_array(),
                "distance":d.length(),"horizontal":horizontal,"rise":d.y,
                "slope":(horizontal>0.).then_some(d.y/horizontal),
                "span":(d.abs().as_ivec3()+IVec3::ONE).to_array(),
                "midpoint":((a+b)*0.5).to_array(),"reflected":(a*2.-b).to_array()});
        }
        if let Some(slice) = slice {
            result["slice"] = self.slice(at, slice)?;
        }
        if let Some(dir) = scan {
            Anchor::new(at, dir)?;
            let mut p = at;
            let mut same = 0;
            let mut obstacle = None;
            let state = self.projection.get(&self.base, at)?;
            for step in 1..=65536 {
                let Some(next) = IVec3::from(p).checked_add(dir.into()) else {
                    break;
                };
                p = next.to_array();
                let Ok(s) = self.projection.get(&self.base, p) else {
                    break;
                };
                if s == state && same == step - 1 {
                    same = step;
                }
                if obstacle.is_none() && !matches!(s, "air" | "cave_air" | "void_air") {
                    obstacle = Some(json!({"at":p,"state":s,"steps":step,"gap":step-1}));
                }
                if obstacle.is_some() && same < step {
                    break;
                }
            }
            result["scan"] =
                json!({"direction":dir,"sameIncludingStart":same+1,"obstacle":obstacle});
        }
        ensure!(save.is_some() || normal.is_none(), "normal requires save");
        if let Some(key) = save {
            name(&json!(&key))?;
            let a = Anchor::new(at, normal.unwrap_or([0, 0, 1]))?;
            result["anchor"] = json!(&a);
            self.spatial.anchors.insert(key, a);
        }
        Ok(result)
    }

    // Match violet-survey: X/Z sections look down the rows from high Y,
    // while a plan has east to the right and south down.
    fn slice(&self, at: Point, query: Slice) -> Result<Value> {
        let (axis, col, row, sign) = match query.axis.as_str() {
            "x" => (0, 2, 1, -1),
            "y" => (1, 0, 2, 1),
            "z" => (2, 0, 1, -1),
            _ => anyhow::bail!("slice.axis must be x, y or z"),
        };
        let [w, h] = query.radius;
        let depth = query.depth.unwrap_or(1);
        ensure!(
            w <= 128
                && h <= 128
                && depth > 0
                && depth <= 64
                && (2 * w + 1) * (2 * h + 1) * depth <= 65536,
            "slice too large or empty"
        );
        let mut palette = Vec::new();
        let mut table = BTreeMap::new();
        let mut planes = Vec::new();
        for k in 0..depth {
            let mut p = at;
            p[axis] = p[axis].checked_add(k as i32).context("slice overflow")?;
            let mut ids = Vec::new();
            for y in -(h as i32)..=h as i32 {
                p[row] = at[row].checked_add(sign * y).context("slice overflow")?;
                let mut cells = Vec::new();
                for x in -(w as i32)..=w as i32 {
                    p[col] = at[col].checked_add(x).context("slice overflow")?;
                    let s = self.projection.get(&self.base, p)?;
                    cells.push(*table.entry(s).or_insert_with(|| {
                        palette.push(s);
                        palette.len() - 1
                    }));
                }
                ids.push(cells);
            }
            planes.push(json!({"coordinate":p[axis],"ids":ids}));
        }
        let unit = |i: usize, s: i32| {
            let mut v = [0; 3];
            v[i] = s;
            v
        };
        let mut origin = at;
        origin[col] -= w as i32;
        origin[row] -= sign * h as i32;
        Ok(
            json!({"axis":query.axis,"origin":origin,"columnStep":unit(col,1),"rowStep":unit(row,sign),
            "palette":palette,"planes":planes}),
        )
    }

    pub(crate) fn diff(&self, revision: Option<usize>, limit: usize) -> Result<Value> {
        ensure!(limit <= 65536, "diff limit exceeds 65536");
        let old;
        let before = if let Some(id) = revision {
            old = Projection::default()
                .refresh(&self.base, &self.book.revision(id)?.stack)?
                .0;
            &old
        } else {
            self.previous()?
        };
        let rows = self.projection.diff(&self.base, before)?;
        let mut counts = BTreeMap::<&str, usize>::new();
        let mut samples = Vec::new();
        for &(p, state) in &rows {
            *counts.entry(state.split('[').next().unwrap()).or_default() += 1;
            if samples.len() < limit {
                samples.push(json!({"at":p,"before":before.get(&self.base,p)?,"after":state}));
            }
        }
        Ok(
            json!({"changed":rows.len(),"materials":counts,"bounds":bounds(rows.iter().map(|r|r.0)),"samples":samples}),
        )
    }
}
