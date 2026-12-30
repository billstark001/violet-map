//! Resolve an entire review against the same starting camera and design.
//! Only the normal single-frame draw updates the live camera and picker.
use super::Display;
use crate::{Editor, overlay};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap, hash_map::Entry},
    path::{Path, PathBuf},
    rc::Rc,
};
use violet_renderer::{Request, frame_matrices, output};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preview {
    path: Option<PathBuf>,
    frame: Option<Value>,
    view: Option<Value>,
    hide: Option<Value>,
    overlay: Option<overlay::Options>,
    #[serde(default)]
    compare: bool,
    #[serde(default)]
    full: bool,
    views: Option<Vec<View>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct View {
    path: PathBuf,
    view: Option<Value>,
    hide: Option<Value>,
    overlay: Option<overlay::Options>,
    compare: Option<bool>,
}

// Resolve parent aliases even when the PNG doesn't exist yet. Keep the
// caller's original path in the reply and for the actual PNG replacement.
fn destination(path: &Path, scene: &Path) -> Result<PathBuf> {
    let name = path.file_name().context("expected a PNG filename")?;
    ensure!(
        !path.to_string_lossy().ends_with(std::path::is_separator),
        "expected a PNG filename"
    );
    output::outside(path, scene)?;
    output::check_png(path)?;
    let parent = std::path::absolute(path)?
        .parent()
        .unwrap()
        .canonicalize()?;
    ensure!(parent.is_dir(), "expected an output directory");
    #[cfg(windows)]
    let name = name
        .to_string_lossy()
        .trim_end_matches(['.', ' '])
        .to_lowercase();
    Ok(parent.join(name))
}

impl Editor {
    pub fn show(&mut self, options: Preview) -> Result<Value> {
        let Preview {
            path,
            frame,
            view,
            hide,
            overlay,
            compare,
            full,
            views,
        } = options;
        let frame = frame.unwrap_or_else(|| json!({}));
        ensure!(
            frame.get("angle").is_none(),
            "frame.angle was removed, use view.orbit with yaw in degrees"
        );
        ensure!(
            (view.is_none() && views.is_none()) || frame.get("camera").is_none(),
            "view or views excludes frame.camera"
        );
        let request: Request = serde_json::from_value(frame)?;
        ensure!(
            request.mode == "view",
            "preview accepts view settings only, use full:true to rebuild the meshes"
        );
        ensure!(
            (path.is_none() && views.is_none()) || request.encode,
            "path requires PNG encoding"
        );

        // Shared cutaways can contain a million cells. Resolve each distinct
        // region once, and build its projections only while drawing a view.
        let mut cuts = HashMap::new();
        let mut plan = |view: Option<Value>,
                        hide: Option<Value>,
                        compare: bool,
                        overlay: Option<overlay::Options>|
         -> Result<Display> {
            let camera = if let Some(view) = view {
                self.plan_camera(view)?
            } else {
                request
                    .camera
                    .as_ref()
                    .or(self.base.camera.as_ref())
                    .context("missing scene camera")?
                    .clone()
            };
            frame_matrices(&camera, &request)?;
            ensure!(
                request.encode || (!compare && overlay.is_none()),
                "overlay and compare require encoding"
            );
            if compare {
                self.previous()?;
            }
            if let Some(opts) = &overlay {
                opts.validate(compare)?;
            }
            let hidden = if let Some(region) = hide {
                let points = match cuts.entry(region) {
                    Entry::Occupied(entry) => entry.into_mut(),
                    Entry::Vacant(entry) => {
                        let cells = self.selection(entry.key().clone())?;
                        entry.insert(Rc::new(cells))
                    }
                };
                Some(Rc::clone(points))
            } else {
                None
            };
            Ok(Display {
                camera,
                hidden,
                compare,
                overlay,
            })
        };
        let Some(views) = views else {
            if let Some(p) = &path {
                output::outside(p, &self.scene)?;
            }
            let display = plan(view, hide, compare, overlay)?;
            return self.draw_view(request, path.as_deref(), full, display);
        };
        ensure!(
            path.is_none() && view.is_none(),
            "views excludes top-level path and view"
        );
        ensure!((1..=16).contains(&views.len()), "expected 1 to 16 views");
        let mut destinations = BTreeSet::new();
        let mut planned = Vec::with_capacity(views.len());
        for (i, item) in views.into_iter().enumerate() {
            let context = || format!("views[{i}] {}", item.path.display());
            let key = destination(&item.path, &self.scene).with_context(context)?;
            ensure!(
                destinations.insert(key),
                "{}: duplicate output path",
                context()
            );
            let display = plan(
                item.view,
                item.hide.or_else(|| hide.clone()),
                item.compare.unwrap_or(compare),
                item.overlay.or_else(|| overlay.clone()),
            )
            .with_context(context)?;
            planned.push((item.path, display));
        }
        drop(cuts);
        let mut results = Vec::with_capacity(planned.len());
        for (i, (path, display)) in planned.into_iter().enumerate() {
            results.push(
                self.draw_view(request.clone(), Some(&path), full, display)
                    .with_context(|| format!("views[{i}] {}", path.display()))?,
            );
        }
        Ok(json!({"views":results,"frameId":self.spatial.serial}))
    }
}
