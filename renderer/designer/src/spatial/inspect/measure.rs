//! Measure a projection of a selection, optionally splitting it into slices
//! or individual rows. Work on occupied coordinates, never the (possibly
//! much larger) bounding box of a sparse layer.
use super::{Editor, bounds};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use violet_design::{Host, Point, brushes, materials::AIR};

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Axis {
    X,
    Y,
    Z,
}

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
enum By {
    Slice(Axis),
    Line([Axis; 2]),
}

impl By {
    fn key(&self, p: Point) -> [i32; 2] {
        match *self {
            Self::Slice(a) => [p[a as usize], 0],
            Self::Line([a, b]) => [p[a as usize], p[b as usize]],
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Source {
    region: Option<Value>,
    from: Option<Point>,
    to: Option<Point>,
    mask: Option<Value>,
}

impl Source {
    fn points(self, editor: &Editor, host: &mut Host) -> Result<Vec<Point>> {
        let region = match (self.region, self.from, self.to) {
            (Some(region), None, None) => region,
            (None, Some(from), Some(to)) => json!({"type":"box","from":from,"to":to}),
            _ => anyhow::bail!("measure requires either region or both from and to"),
        };
        let points = if region == json!({"type":"changes"}) {
            editor.selection(region)?
        } else {
            brushes::region_points(host, region)?
        };
        let mask = self.mask.unwrap_or_else(|| json!({"not":{"blocks":AIR}}));
        Ok(brushes::mask_points(host, points, mask)?
            .into_iter()
            .collect())
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Relative {
    Coordinate(f64),
    Selection(Source),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Measure {
    axis: Axis,
    by: Option<By>,
    relative_to: Option<Relative>,
    limit: Option<usize>,
    #[serde(flatten)]
    source: Source,
}

// Range endpoints are inclusive cell indices. The geometric midpoint lies
// halfway from the low face of the first cell to the high face of the last.
fn center(lo: i32, hi: i32) -> f64 {
    (f64::from(lo) + f64::from(hi) + 1.) / 2.
}

fn summary(points: &[Point], axis: usize, reference: Option<f64>, limit: usize) -> Value {
    let mut coords: Vec<_> = points.iter().map(|p| p[axis]).collect();
    coords.sort_unstable();
    coords.dedup();
    let mut intervals: Vec<[i32; 2]> = Vec::new();
    let mut gaps = Vec::new();
    let mut total = 0;
    for run in coords.chunk_by(|a, b| a.abs_diff(*b) == 1) {
        total += 1;
        if intervals.len() < limit {
            let lo = run[0];
            if let Some(&[_, prev]) = intervals.last() {
                gaps.push([prev + 1, lo - 1]);
            }
            intervals.push([lo, run[run.len() - 1]]);
        }
    }
    let min = coords.first().copied();
    let max = coords.last().copied();
    let range = min.zip(max);
    let mid = range.map(|(lo, hi)| center(lo, hi));
    json!({
        "selected":points.len(), "min":min, "max":max,
        "center":mid, "span":range.map_or(0, |(lo,hi)|lo.abs_diff(hi)+1),
        "reference":reference, "offset":mid.zip(reference).map(|(p,r)|p-r),
        "intervals":intervals, "gaps":gaps, "intervalCount":total,
        "truncated":total > intervals.len()
    })
}

impl Measure {
    pub(super) fn run(self, editor: &Editor) -> Result<Value> {
        let limit = self.limit.unwrap_or(128);
        ensure!((1..=1024).contains(&limit), "measure.limit must be 1..1024");
        if let Some(by) = &self.by {
            ensure!(
                match *by {
                    By::Slice(a) => a != self.axis,
                    By::Line([a, b]) => a != b && a != self.axis && b != self.axis,
                },
                "measure.axis and by must be distinct axes"
            );
        }
        let mut host = Host::edit(
            editor.base.clone(),
            &editor.book.current().stack,
            editor.tools.clone(),
        );
        let axis = self.axis as usize;
        let mut points = self.source.points(editor, &mut host)?;
        let mut other = Vec::new();
        let fixed = match self.relative_to {
            Some(Relative::Coordinate(x)) => Some(x),
            Some(Relative::Selection(source)) => {
                other = source.points(editor, &mut host)?;
                None
            }
            None => None,
        };
        let reference = |cells: &[Point]| {
            fixed.or_else(|| {
                bounds(cells.iter().copied()).map(|[lo, hi]| center(lo[axis], hi[axis]))
            })
        };
        let mut out = summary(&points, axis, reference(&other), limit);
        out["axis"] = json!(self.axis);
        out["bounds"] = json!(bounds(points.iter().copied()));
        if let Some(by) = self.by {
            // Sort once. Look up only emitted sections in the comparison
            // selection instead of scanning the entire reference per row.
            points.sort_unstable_by_key(|&p| by.key(p));
            other.sort_unstable_by_key(|&p| by.key(p));
            let mut sections = Vec::new();
            let mut count = 0;
            let mut remaining = 4096;
            for cells in points.chunk_by(|a, b| by.key(*a) == by.key(*b)) {
                count += 1;
                if sections.len() == limit || remaining == 0 {
                    continue;
                }
                let key = by.key(cells[0]);
                let start = other.partition_point(|&p| by.key(p) < key);
                let end = other.partition_point(|&p| by.key(p) <= key);
                let mut row = summary(
                    cells,
                    axis,
                    reference(&other[start..end]),
                    limit.min(remaining),
                );
                remaining -= row["intervals"].as_array().unwrap().len();
                row["coordinate"] = match by {
                    By::Slice(_) => json!(key[0]),
                    By::Line(_) => json!(key),
                };
                if row["truncated"] == true {
                    out["truncated"] = json!(true);
                }
                sections.push(row);
            }
            if count > sections.len() {
                out["truncated"] = json!(true);
            }
            out["sectionCount"] = json!(count);
            out["by"] = json!(by);
            out["sections"] = Value::Array(sections);
        }
        Ok(out)
    }
}
