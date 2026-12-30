//! Session-only spatial tools. Model edits go through the same command and
//! brush validation as absolute coordinates. A frame has a shorter lifetime
//! than a bookmark: the rendered scene can change several times in one draft.
mod inspect;
mod probe;

use crate::{Command, Editor, overlay};
use anyhow::{Context, Result, ensure};
use glam::DVec3;
pub use inspect::{Anchors, Inspect};
pub use probe::Probe;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};
use violet_core::camera::{Camera, Motion};
use violet_design::{Host, Point, Projection, brushes};
use violet_gpu::gpu::{HEIGHT, WIDTH};
use violet_renderer::Request;

const SIZE: [u32; 2] = [WIDTH, HEIGHT];
const ASPECT: f64 = WIDTH as f64 / HEIGHT as f64;

#[derive(Default)]
pub struct Spatial {
    current: Option<Camera>,
    bookmarks: BTreeMap<String, Camera>,
    pub anchors: Anchors,
    previous: Option<Projection>,
    serial: u64,
    image: Option<Image>,
}

struct Image {
    camera: Camera,
    tick: u32,
    pixels: Vec<u8>,
}

pub struct Display {
    pub view: Option<Value>,
    pub hide: Option<Value>,
    pub compare: bool,
    pub overlay: Option<overlay::Options>,
}

impl Spatial {
    pub fn status(&self, scene: Option<&Camera>) -> Value {
        json!({"camera":self.current.as_ref().or(scene),"bookmarks":self.bookmarks.keys().collect::<Vec<_>>(),
            "anchors":self.anchors,"frameId":self.image.as_ref().map(|_|self.serial),
            "frameCamera":self.image.as_ref().map(|f|&f.camera),
            "frameTick":self.image.as_ref().map(|f|f.tick)})
    }
}

fn bounds(points: impl IntoIterator<Item = Point>) -> Option<[Point; 2]> {
    let mut it = points.into_iter();
    let p = it.next()?;
    Some(it.fold([p, p], |[lo, hi], v| {
        [
            std::array::from_fn(|i| lo[i].min(v[i])),
            std::array::from_fn(|i| hi[i].max(v[i])),
        ]
    }))
}

fn name(value: &Value) -> Result<&str> {
    let key = value.as_str().context("expected a name")?;
    ensure!(!key.trim().is_empty() && key.len() <= 256, "invalid name");
    Ok(key)
}

impl Editor {
    pub fn install_projection(&mut self, next: Projection, changed: usize) {
        let old = std::mem::replace(&mut self.projection, next);
        if changed != 0 {
            self.spatial.previous = Some(old);
        }
        // Even equal composited states may have different source layers.
        self.spatial.image = None;
    }

    fn previous(&self) -> Result<&Projection> {
        self.spatial
            .previous
            .as_ref()
            .context("no previous change in this session")
    }

    fn selection(&self, region: Value) -> Result<BTreeSet<Point>> {
        if region == json!({"type":"changes"}) {
            return Ok(self
                .projection
                .diff(&self.base, self.previous()?)?
                .into_iter()
                .map(|(p, _)| p)
                .collect());
        }
        let mut host = Host::edit(
            self.base.clone(),
            &self.book.current().stack,
            self.tools.clone(),
        );
        brushes::region_points(&mut host, region)
    }

    pub fn parse_command(&self, line: &str) -> Result<Command> {
        let mut input: Value = serde_json::from_str(line)?;
        if let Some("brush" | "inspect" | "camera" | "probe" | "set" | "validate" | "preview") =
            input["op"].as_str()
        {
            inspect::resolve(&mut input, &self.spatial.anchors)?;
        }
        Ok(serde_json::from_value(input)?)
    }

    fn plan_camera(&self, mut view: Value) -> Result<Camera> {
        let options = view.as_object_mut().context("view must be an object")?;
        let from = options.remove("from");
        let source = if let Some(value) = options.remove("set") {
            ensure!(from.is_none(), "set excludes from");
            serde_json::from_value(value)?
        } else {
            match from.as_ref().map(name).transpose()? {
                None | Some("current") => {
                    self.spatial.current.as_ref().or(self.base.camera.as_ref())
                }
                Some("scene") => self.base.camera.as_ref(),
                Some(key) => Some(
                    self.spatial
                        .bookmarks
                        .get(key)
                        .context("unknown camera bookmark")?,
                ),
            }
            .context("snapshot has no camera, supply set")?
            .clone()
        };
        if let Some(focus) = options.get_mut("focus").and_then(Value::as_object_mut)
            && let Some(region) = focus.remove("region")
        {
            ensure!(
                !focus.contains_key("from") && !focus.contains_key("to"),
                "focus.region excludes from/to"
            );
            let [lo, hi] = bounds(self.selection(region)?).context("empty focus region")?;
            focus.insert("from".into(), json!(lo));
            focus.insert("to".into(), json!(hi));
        }
        let motion: Motion = serde_json::from_value(view)?;
        source.adjusted(&motion, ASPECT)
    }

    fn describe(&self, camera: &Camera) -> Result<Value> {
        let [forward, right, up] = camera.basis()?;
        let target_distance = DVec3::from(camera.eye).distance(camera.target.into());
        let fov = camera.fov.unwrap_or(45.);
        let height = camera
            .ortho_height
            .unwrap_or_else(|| 2. * target_distance * (fov.to_radians() / 2.).tan());
        let p = camera.eye.map(|v| v.floor() as i32);
        let state = self.projection.get(&self.base, p).ok();
        let mut effective = camera.clone();
        effective.up = Some(up);
        if effective.ortho_height.is_none() {
            effective.fov = Some(fov);
        }
        Ok(
            json!({"camera":effective,"basis":{"forward":forward,"right":right,"up":up},
            "width":WIDTH,"height":HEIGHT,"targetDistance":target_distance,
            "pixelsPerBlockAtTarget":f64::from(HEIGHT)/height,
            "eyeBlock":{"at":p,"state":state}}),
        )
    }

    pub fn camera(&mut self, mut options: Value) -> Result<Value> {
        let save = options
            .as_object_mut()
            .context("expected camera options")?
            .remove("save");
        let camera = self.plan_camera(options)?;
        let result = self.describe(&camera)?;
        if let Some(value) = save {
            let key = name(&value)?;
            ensure!(!matches!(key, "scene" | "current"), "reserved camera name");
            self.spatial
                .bookmarks
                .insert(key.to_owned(), camera.clone());
        }
        self.spatial.current = Some(camera);
        Ok(result)
    }

    pub fn show(
        &mut self,
        mut request: Request,
        path: Option<&Path>,
        full: bool,
        display: Display,
    ) -> Result<Value> {
        let Display {
            view,
            hide,
            compare,
            overlay,
        } = display;
        let camera = if let Some(view) = view {
            self.plan_camera(view)?
        } else if let Some(camera) = request.camera.take() {
            camera
        } else {
            self.base
                .camera
                .as_ref()
                .context("missing scene camera")?
                .clone()
        };
        violet_renderer::frame_matrices(&camera, &request)?;
        let mut result = self.describe(&camera)?;
        let tick = request.tick;
        request.camera = Some(camera.clone());
        let decorate = compare || overlay.is_some();
        ensure!(
            !decorate || request.encode,
            "overlay and compare require encoding"
        );
        let opts = overlay.unwrap_or_default();
        opts.validate(compare)?;
        let hidden = hide.map(|r| self.selection(r)).transpose()?;
        let cut = |p: &Projection| match &hidden {
            Some(points) => p.cutaway(&self.base, points),
            None => Ok(p.clone()),
        };
        let after = cut(&self.projection)?;
        let before = if compare {
            Some(cut(self.previous()?)?)
        } else {
            None
        };
        // Once drawing begins the resident scene may change even if output fails.
        self.spatial.image = None;
        if decorate {
            request.encode = false;
        }
        let mut left = if let Some(before) = &before {
            let changes = after.diff(&self.base, before)?;
            result["comparison"] =
                json!({"changed":changes.len(),"bounds":bounds(changes.iter().map(|(p,_)|*p))});
            Some(
                self.preview
                    .draw(&self.base, before, request.clone(), None, full)?
                    .1,
            )
        } else {
            None
        };
        let (mut metadata, mut pixels) = self.preview.draw(
            &self.base,
            &after,
            request.clone(),
            if decorate { None } else { path },
            full,
        )?;
        if let Some(before) = before
            && metadata["atlasChanged"] == true
        {
            // A new material may repack every sprite. Compare with a common
            // atlas and leave the right-hand scene resident for subsequent rays.
            left = Some(
                self.preview
                    .draw(&self.base, &before, request.clone(), None, false)?
                    .1,
            );
            let (mut redraw, rgba) = self
                .preview
                .draw(&self.base, &after, request, None, false)?;
            redraw["atlasChanged"] = json!(true);
            redraw["registered"] = metadata["registered"].take();
            metadata = redraw;
            pixels = rgba;
        }
        let map = result.as_object_mut().unwrap();
        let Value::Object(mut metadata) = metadata else {
            unreachable!()
        };
        map.append(&mut metadata);
        if decorate {
            let img = overlay::draw(&pixels, left.as_deref(), &opts, &[], &[])?;
            let mut encoded = overlay::output(img, path)?;
            encoded["outputSize"] = json!([encoded["width"], encoded["height"]]);
            let encoded = encoded.as_object_mut().unwrap();
            encoded.remove("width");
            encoded.remove("height");
            map.append(encoded);
        }
        let center = self.center_hit(&camera, tick, &after)?;
        self.spatial.current = Some(camera.clone());
        self.spatial.serial += 1;
        result["frameId"] = json!(self.spatial.serial);
        result["tick"] = json!(tick);
        result["cutaway"] = json!(hidden.is_some());
        result["center"] = center;
        self.spatial.image = Some(Image {
            camera,
            tick,
            pixels,
        });
        Ok(result)
    }
}
