use super::{
    Image, SIZE,
    inspect::{Anchor, axis},
    name,
};
use crate::{Editor, overlay};
use anyhow::{Context, Result, ensure};
use glam::{DVec3, IVec3};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::PathBuf};
use violet_core::{
    camera::{Camera, Ray},
    pick::{Hit, Picker},
};
use violet_design::{Point, Projection};
use violet_renderer::output::outside;

type Position = [f64; 3];

#[derive(Default, Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Mode {
    #[default]
    Visible,
    Opaque,
    All,
    Voxel,
    Plane,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plane {
    point: Position,
    normal: Position,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Probe {
    frame_id: Option<u64>,
    view: Option<Value>,
    mode: Mode,
    pixels: Vec<[f64; 2]>,
    blocks: Vec<Point>,
    points: Vec<Position>,
    plane: Option<Plane>,
    limit: Option<usize>,
    save: Option<String>,
    overlay: Option<overlay::Options>,
    path: Option<PathBuf>,
}

struct Query<'a> {
    editor: &'a Editor,
    camera: &'a Camera,
    projection: &'a Projection,
    picker: Option<Picker<'a>>,
    mode: Mode,
    plane: Option<Plane>,
    limit: usize,
}

fn inside([x, y]: [f64; 2]) -> bool {
    (-0.5..SIZE[0] as f64 - 0.5).contains(&x) && (-0.5..SIZE[1] as f64 - 0.5).contains(&y)
}

fn position(ray: &Ray, t: f64) -> Position {
    (DVec3::from(ray.origin) + DVec3::from(ray.direction) * t).to_array()
}

impl Query<'_> {
    fn trace(&mut self, ray: &Ray) -> Result<Vec<Hit>> {
        let base = &self.editor.base;
        match self.mode {
            Mode::Visible | Mode::Opaque | Mode::All => {
                let picker = self
                    .picker
                    .as_mut()
                    .context("model queries require a frameId")?;
                Ok(if self.mode == Mode::Opaque {
                    picker.opaque(ray).into_iter().collect()
                } else {
                    picker.hits(ray, self.limit)
                })
            }
            Mode::Voxel => {
                for (at, t, n) in ray.voxels(base.origin, base.size) {
                    if !matches!(
                        self.projection.get(base, at)?,
                        "air" | "cave_air" | "void_air"
                    ) {
                        return Ok(vec![Hit {
                            at: Some(at),
                            point: position(ray, t),
                            normal: n.map(f64::from),
                            transparent: false,
                        }]);
                    }
                }
                Ok(vec![])
            }
            Mode::Plane => {
                let plane = self.plane.as_ref().context("missing plane")?;
                let n = DVec3::from(plane.normal)
                    .try_normalize()
                    .context("invalid plane normal")?;
                let d = n.dot(ray.direction.into());
                if d.abs() <= 1e-12 {
                    return Ok(vec![]);
                }
                let t = n.dot(DVec3::from(plane.point) - DVec3::from(ray.origin)) / d;
                if !(ray.min..=ray.max).contains(&t) {
                    return Ok(vec![]);
                }
                let point = position(ray, t);
                // Axis-aligned construction planes often land one ulp below
                // an integer. Stabilize only values within rounding error.
                let p = point.map(|v| {
                    let rounded = v.round();
                    if (v - rounded).abs() <= 16. * f64::EPSILON * v.abs().max(1.) {
                        rounded as i32
                    } else {
                        v.floor() as i32
                    }
                });
                let at = self.projection.get(base, p).ok().map(|_| p);
                Ok(vec![Hit {
                    at,
                    point,
                    normal: n.to_array(),
                    transparent: false,
                }])
            }
        }
    }
    fn report(&self, hit: &Hit) -> Result<Value> {
        let mut result = if let Some(p) = hit.at {
            let mut block = self.editor.describe_block(p)?;
            block["state"] = json!(self.projection.get(&self.editor.base, p)?);
            block["hidden"] = json!(block["state"] != block["composed"]);
            if let Some(n) = axis(hit.normal)
                && let Some(cell) = IVec3::from(p).checked_add(n.into())
                && let Ok(s) = self.projection.get(&self.editor.base, cell.to_array())
            {
                block["adjacent"] = json!(cell.to_array());
                block["adjacentState"] = json!(s);
                let at = cell.to_array();
                let composed = self.editor.projection.get(&self.editor.base, at)?;
                block["adjacentComposed"] = json!(composed);
                block["adjacentHidden"] = json!(s != composed);
                block["adjacentProtected"] = json!(
                    self.editor
                        .book
                        .current()
                        .stack
                        .is_protected(&self.editor.base, at)
                );
            }
            block
        } else {
            json!({"at":null})
        };
        result["point"] = json!(hit.point);
        result["normal"] = json!(hit.normal);
        result["distance"] = json!(DVec3::from(self.camera.eye).distance(hit.point.into()));
        if !matches!(self.mode, Mode::Plane | Mode::Voxel) {
            result["transparent"] = json!(hit.transparent);
        }
        Ok(result)
    }

    fn pixel(&mut self, pixel: [f64; 2]) -> Result<Value> {
        let ray = self.camera.ray(pixel, SIZE)?;
        let hits = self.trace(&ray)?;
        let mut result = match hits.first() {
            Some(hit) => self.report(hit)?,
            None => json!({}),
        };
        result["pixel"] = json!(pixel);
        result["hit"] = json!(!hits.is_empty());
        result["ray"] = json!(ray);
        if self.mode == Mode::All {
            result["hits"] =
                Value::Array(hits.iter().map(|h| self.report(h)).collect::<Result<_>>()?);
        }
        Ok(result)
    }

    fn project(&mut self, point: Position, block: Option<Point>) -> Result<Value> {
        let distance = DVec3::from(self.camera.eye).distance(point.into());
        let mut result = json!({"point":point,"distance":distance,"inFrame":false});
        if let Some(at) = block {
            result["at"] = json!(at);
            result["state"] = json!(self.projection.get(&self.editor.base, at)?);
            result["composed"] = json!(self.editor.projection.get(&self.editor.base, at)?);
            result["hidden"] = json!(result["composed"] != result["state"]);
        }
        let Some([x, y, depth]) = self.camera.project(point, SIZE)? else {
            result["clipped"] = json!(true);
            return Ok(result);
        };
        let pixel = [x, y];
        result["pixel"] = json!(pixel);
        result["depth"] = json!(depth);
        result["inFrame"] = json!(inside(pixel));
        if inside(pixel) && self.mode != Mode::Plane {
            let ray = self.camera.ray(pixel, SIZE)?;
            let hit = self.trace(&ray)?.into_iter().next();
            let blocked = hit.as_ref().is_some_and(|h| {
                (block.is_none() || h.at != block)
                    && DVec3::from(self.camera.eye).distance(h.point.into()) + 1e-6 < distance
            });
            result["occluded"] = json!(blocked);
            if let Some(h) = hit {
                result["first"] = json!({"at":h.at,"point":h.point,"transparent":h.transparent});
            }
        }
        if let Some(p) = block {
            // Evaluate ownership separately from a clear line to the center.
            // Sample at most 32×32 pixels for large projected cells.
            let mut lo = [f64::INFINITY; 2];
            let mut hi = [f64::NEG_INFINITY; 2];
            for i in 0..8 {
                let corner = std::array::from_fn(|j| p[j] as f64 + ((i >> j) & 1) as f64);
                let Some(q) = self.camera.project(corner, SIZE)? else {
                    return Ok(result);
                };
                for j in 0..2 {
                    lo[j] = lo[j].min(q[j]);
                    hi[j] = hi[j].max(q[j]);
                }
            }
            result["pixelBounds"] = json!([lo, hi]);
            let mut rect = [0u32; 4];
            for j in 0..2 {
                rect[j] = lo[j].ceil().clamp(0., SIZE[j] as f64) as u32;
                rect[j + 2] = (hi[j].floor() + 1.).clamp(0., SIZE[j] as f64) as u32;
            }
            let [x0, y0, x1, y1] = rect;
            let step = (x1.saturating_sub(x0).max(y1.saturating_sub(y0)))
                .div_ceil(32)
                .max(1) as usize;
            let mut seen = 0;
            let mut tested = 0;
            let mut sample = None;
            for y in (y0..y1).step_by(step) {
                for x in (x0..x1).step_by(step) {
                    let ray = self.camera.ray([x as f64, y as f64], SIZE)?;
                    tested += 1;
                    if self.trace(&ray)?.first().is_some_and(|h| h.at == Some(p)) {
                        seen += 1;
                        sample.get_or_insert([x, y]);
                    }
                }
            }
            result["coverage"] =
                json!({"tested":tested,"visible":seen,"step":step,"sample":sample});
        }
        Ok(result)
    }

    fn annotate(
        &mut self,
        image: &Image,
        options: &overlay::Options,
        markers: &[(u16, [u32; 2])],
        path: Option<&std::path::Path>,
    ) -> Result<Value> {
        ensure!(!options.diff, "diff requires preview with compare");
        let mut mask = Vec::new();
        let mut candidates = Vec::new();
        let mut truncated = false;
        if let Some(r) = options.radius {
            ensure!(r <= 64, "probe radius exceeds 64");
            ensure!(
                matches!(self.mode, Mode::Visible | Mode::Opaque),
                "numbered crops require visible or opaque mode"
            );
            let [left, top, w, h] = options.rect()?;
            let mut by_cell = BTreeMap::new();
            let center = options.center.unwrap_or([SIZE[0] / 2, SIZE[1] / 2]);
            // Give small features near the requested pixel the first IDs.
            let mut coords: Vec<_> = (0..w * h).collect();
            coords.sort_by_key(|i| {
                (left + i % w).abs_diff(center[0]).pow(2) + (top + i / w).abs_diff(center[1]).pow(2)
            });
            mask.resize((w * h) as usize, 0);
            for i in coords {
                let pixel = [left + i % w, top + i / w];
                let ray = self.camera.ray(pixel.map(f64::from), SIZE)?;
                let Some(hit) = self.trace(&ray)?.pop() else {
                    continue;
                };
                let Some(p) = hit.at else {
                    continue;
                };
                if let Some(&id) = by_cell.get(&p) {
                    mask[i as usize] = id;
                    continue;
                }
                if candidates.len() >= 64 {
                    truncated = true;
                    continue;
                }
                let id = candidates.len() as u16 + 1;
                by_cell.insert(p, id);
                let mut candidate = self.report(&hit)?;
                candidate["id"] = json!(id);
                candidate["pixel"] = json!(pixel);
                candidates.push(candidate);
                mask[i as usize] = id;
            }
        }
        let graphic = overlay::draw(
            &image.pixels,
            None,
            options,
            &mask,
            if mask.is_empty() { markers } else { &[] },
        )?;
        let mut output = overlay::output(graphic, path)?;
        output["candidates"] = json!(candidates);
        output["truncated"] = json!(truncated);
        Ok(output)
    }
}

impl Editor {
    pub(super) fn center_hit(
        &self,
        camera: &Camera,
        tick: u32,
        projection: &Projection,
    ) -> Result<Value> {
        let (scene, _) = self.preview.displayed()?;
        let ray = camera.ray(SIZE.map(|n| (f64::from(n) - 1.) / 2.), SIZE)?;
        let Some(h) = Picker::new(scene, tick).hits(&ray, 1).pop() else {
            return Ok(Value::Null);
        };
        let eye = DVec3::from(camera.eye);
        let distance = eye.distance(h.point.into());
        let state = h.at.and_then(|p| projection.get(&self.base, p).ok());
        Ok(
            json!({"at":h.at,"point":h.point,"distance":distance,"state":state,"transparent":h.transparent,
            "beforeTarget":distance+1e-6<eye.distance(camera.target.into())}),
        )
    }

    pub(crate) fn probe(&mut self, query: Probe) -> Result<Value> {
        let Probe {
            frame_id,
            view,
            mode,
            pixels,
            points,
            blocks,
            save,
            plane,
            limit,
            overlay,
            path,
        } = query;
        ensure!(
            pixels.len() + points.len() + blocks.len() <= 1024 && blocks.len() <= 64,
            "too many samples"
        );
        ensure!(
            !pixels.is_empty() || !points.is_empty() || !blocks.is_empty() || overlay.is_some(),
            "empty probe"
        );
        ensure!(
            mode == Mode::All || limit.is_none(),
            "limit requires all mode"
        );
        let limit = if mode == Mode::All {
            limit.unwrap_or(8)
        } else {
            1
        };
        ensure!(
            (1..=64).contains(&limit) && pixels.len() * limit <= 4096,
            "invalid hit budget"
        );
        ensure!(
            (mode == Mode::Plane) == plane.is_some(),
            "provide plane only with plane mode"
        );
        ensure!(
            mode != Mode::Plane || (!pixels.is_empty() && blocks.is_empty() && points.is_empty()),
            "plane requires pixels only"
        );
        ensure!(path.is_none() || overlay.is_some(), "path requires overlay");
        if let Some(p) = &path {
            outside(p, &self.scene)?;
        }
        let planned;
        let (camera, projection, picker, image) = if let Some(id) = frame_id {
            ensure!(view.is_none(), "frameId excludes view");
            let image = self
                .spatial
                .image
                .as_ref()
                .filter(|_| self.spatial.serial == id)
                .context("stale frameId, render another preview")?;
            let (scene, projection) = self.preview.displayed()?;
            (
                &image.camera,
                projection,
                Some(Picker::new(scene, image.tick)),
                Some(image),
            )
        } else {
            ensure!(
                matches!(mode, Mode::Voxel | Mode::Plane) && overlay.is_none(),
                "provide frameId for rendered probes"
            );
            planned = self.plan_camera(view.context("provide frameId or explicit view")?)?;
            (&planned, &self.projection, None, None)
        };
        let mut q = Query {
            editor: self,
            camera,
            projection,
            picker,
            mode,
            plane,
            limit,
        };
        let hits = pixels
            .iter()
            .map(|&p| q.pixel(p))
            .collect::<Result<Vec<_>>>()?;
        // Coverage and occlusion only depend on the nearest surface, even
        // when the caller also requested a stack of hits for individual rays.
        q.limit = 1;
        let projected = points
            .iter()
            .map(|&p| q.project(p, None))
            .collect::<Result<Vec<_>>>()?;
        let block_results = blocks
            .iter()
            .map(|&p| q.project(p.map(|v| f64::from(v) + 0.5), Some(p)))
            .collect::<Result<Vec<_>>>()?;
        let anchor = if let Some(key) = save {
            name(&json!(&key))?;
            ensure!(
                hits.len() == 1,
                "saving an anchor requires exactly one pixel"
            );
            let at =
                serde_json::from_value(hits[0]["at"].clone()).context("no block at this pixel")?;
            let n = axis(serde_json::from_value(hits[0]["normal"].clone())?)
                .context("anchor requires an axis-aligned face")?;
            Some((key, Anchor::new(at, n)?))
        } else {
            None
        };
        let mut result = json!({"frameId":frame_id});
        if let Some(mut opts) = overlay {
            let mut markers = Vec::new();
            for (i, v) in hits
                .iter()
                .chain(&projected)
                .chain(&block_results)
                .enumerate()
            {
                if let Ok(p) = serde_json::from_value::<[f64; 2]>(v["pixel"].clone())
                    && inside(p)
                {
                    let xy = p.map(|n| n.round() as u32);
                    opts.center.get_or_insert(xy);
                    markers.push((i as u16 + 1, xy));
                }
            }
            ensure!(
                opts.radius.is_some() || markers.len() <= 64,
                "too many markers"
            );
            let mut annotated =
                q.annotate(image.context("no image")?, &opts, &markers, path.as_deref())?;
            result
                .as_object_mut()
                .unwrap()
                .append(annotated.as_object_mut().unwrap());
        }
        if let Some((key, a)) = anchor {
            result["anchor"] = json!(&a);
            self.spatial.anchors.insert(key, a);
        }
        result["pixels"] = Value::Array(hits);
        result["points"] = Value::Array(projected);
        result["blocks"] = Value::Array(block_results);
        Ok(result)
    }
}
