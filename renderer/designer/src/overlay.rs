//! Diagnostic pictures are derived from immutable frame readbacks. All input
//! coordinates, including those in a cropped mask, refer to the source PNG.
mod ink;
#[cfg(test)]
mod tests;

use anyhow::{Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use ink::{Panel, color};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};
use violet_gpu::gpu::{HEIGHT, WIDTH};

const PIXELS: usize = (WIDTH * HEIGHT) as usize;
const MAX_LABELS: usize = 64;

#[derive(Debug, Clone, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Options {
    pub center: Option<[u32; 2]>,
    pub radius: Option<u32>,
    pub zoom: u32,
    pub grid: Option<u32>,
    pub crosshair: bool,
    pub diff: bool,
    pub threshold: u8,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            center: None,
            radius: None,
            zoom: 1,
            grid: None,
            crosshair: false,
            diff: false,
            threshold: 2,
        }
    }
}

impl Options {
    pub fn validate(&self, compare: bool) -> Result<()> {
        let [_, _, w, h] = self.rect()?;
        ensure!(!self.diff || compare, "overlay diff requires compare");
        ensure!(
            w * h * self.zoom * self.zoom * if compare { 2 } else { 1 } <= 16 * 1024 * 1024,
            "overlay exceeds 16 Mi pixels"
        );
        Ok(())
    }

    fn center(&self) -> [u32; 2] {
        self.center.unwrap_or([WIDTH / 2, HEIGHT / 2])
    }

    /// Origin followed by extent. Keep edge crops aligned with the requested pixel.
    pub fn rect(&self) -> Result<[u32; 4]> {
        let [x, y] = self.center();
        ensure!(x < WIDTH && y < HEIGHT, "overlay center outside frame");
        ensure!((1..=32).contains(&self.zoom), "overlay zoom must be 1..=32");
        ensure!(self.grid != Some(0), "overlay grid step must be positive");
        let r = self
            .radius
            .unwrap_or(WIDTH.max(HEIGHT))
            .min(WIDTH.max(HEIGHT));
        let (left, top) = (x.saturating_sub(r), y.saturating_sub(r));
        Ok([
            left,
            top,
            (x + r + 1).min(WIDTH) - left,
            (y + r + 1).min(HEIGHT) - top,
        ])
    }
}

pub struct Image {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub meta: Value,
}

/// The caller checks the path against the source scene, as for a regular preview.
pub fn output(img: Image, path: Option<&Path>) -> Result<Value> {
    let png = violet_renderer::encode_rgba(&img.rgba, img.width, img.height)?;
    let url = if let Some(path) = path {
        violet_renderer::output::write_png(path, &png)?;
        None
    } else {
        let mut url = String::from("data:image/png;base64,");
        STANDARD.encode_string(png, &mut url);
        Some(url)
    };
    Ok(json!({"image":path,"output":url,"width":img.width,"height":img.height,"overlay":img.meta}))
}

#[derive(Default)]
struct Candidate {
    sum: [u64; 2],
    count: u64,
    anchor: Option<[u32; 2]>,
}

/// A mask uses positive candidate numbers and 0 for background. It can be
/// empty, full-frame, or dense over exactly Options::rect(), in row-major order.
pub fn draw(
    rgba: &[u8],
    before: Option<&[u8]>,
    options: &Options,
    mask: &[u16],
    markers: &[(u16, [u32; 2])],
) -> Result<Image> {
    ensure!(
        rgba.len() == PIXELS * 4 && before.is_none_or(|b| b.len() == rgba.len()),
        "invalid overlay frame size"
    );
    options.validate(before.is_some())?;
    let rect @ [left, top, w, h] = options.rect()?;
    ensure!(
        mask.is_empty() || mask.len() == PIXELS || mask.len() == (w * h) as usize,
        "invalid overlay mask size"
    );
    let zoom = options.zoom;
    let offset = if before.is_some() { w * zoom } else { 0 };
    let (width, height) = (offset + w * zoom, h * zoom);

    let mut candidates = BTreeMap::<u16, Candidate>::new();
    for &(id, [x, y]) in markers {
        ensure!(id > 0 && x < WIDTH && y < HEIGHT, "invalid overlay marker");
        if (left..left + w).contains(&x) && (top..top + h).contains(&y) {
            candidates.entry(id).or_default().anchor = Some([x, y]);
        }
    }

    let mut pixels = vec![0; (width * height * 4) as usize];
    let mut panels = vec![];
    let mut labels = vec![];
    let mut changed = 0;
    let (mut lo, mut hi) = ([WIDTH, HEIGHT], [0, 0]);
    let source = |x: u32, y: u32| ((top + y) * WIDTH + left + x) as usize;
    let id_at = |x: u32, y: u32| {
        if mask.is_empty() {
            0
        } else if mask.len() == PIXELS {
            mask[source(x, y)]
        } else {
            mask[(y * w + x) as usize]
        }
    };
    let differs = |i: usize| {
        before.is_some_and(|old| (i..i + 3).any(|k| old[k].abs_diff(rgba[k]) > options.threshold))
    };
    for (image, origin, current) in before
        .into_iter()
        .map(|b| (b, 0, false))
        .chain(std::iter::once((rgba, offset, true)))
    {
        let mut panel = Panel::new(&mut pixels, width, origin, rect, zoom);
        panels.push(json!({"role":if current {"current"} else {"before"},
            "offset":[origin,0],"size":[w*zoom,height]}));
        for y in 0..h {
            for x in 0..w {
                let i = 4 * source(x, y);
                let diff = current && differs(i);
                if diff {
                    changed += 1;
                    lo = [lo[0].min(left + x), lo[1].min(top + y)];
                    hi = [hi[0].max(left + x), hi[1].max(top + y)];
                }
                let id = if current { id_at(x, y) } else { 0 };
                if id != 0 {
                    let candidate = candidates.entry(id).or_default();
                    candidate.sum[0] += u64::from(x);
                    candidate.sum[1] += u64::from(y);
                    candidate.count += 1;
                }
                panel.copy(x, y, &image[i..i + 4], diff && options.diff);
            }
        }
        if current && (!mask.is_empty() || options.diff) {
            // Place each automatic label at the covered pixel nearest its
            // centroid. The centroid itself may lie in a window or a hole.
            let mut anchors = BTreeMap::<u16, (u64, [u32; 2])>::new();
            for y in 0..h {
                for x in 0..w {
                    let id = id_at(x, y);
                    let highlight = if id != 0 {
                        let c = &candidates[&id];
                        if c.anchor.is_none() {
                            let d = (u64::from(x) * c.count).abs_diff(c.sum[0]).pow(2)
                                + (u64::from(y) * c.count).abs_diff(c.sum[1]).pow(2);
                            let a = anchors.entry(id).or_insert((u64::MAX, [0, 0]));
                            if d < a.0 {
                                *a = (d, [left + x, top + y]);
                            }
                        }
                        color(id)
                    } else if options.diff && differs(4 * source(x, y)) {
                        ink::DIFF
                    } else {
                        continue;
                    };
                    let boundary = |x, y| {
                        if id != 0 {
                            id_at(x, y) != id
                        } else {
                            !differs(4 * source(x, y))
                        }
                    };
                    panel.outline(
                        x,
                        y,
                        highlight,
                        [
                            x == 0 || boundary(x - 1, y),
                            y == 0 || boundary(x, y - 1),
                            x + 1 == w || boundary(x + 1, y),
                            y + 1 == h || boundary(x, y + 1),
                        ],
                    );
                }
            }
            for (id, (_, anchor)) in anchors {
                candidates.get_mut(&id).unwrap().anchor = Some(anchor);
            }
        }
        if let Some(grid) = options.grid {
            panel.grid(grid);
        }
        if current {
            if options.crosshair {
                panel.reserve(options.center(), 9);
            }
            for c in candidates.values().take(MAX_LABELS) {
                panel.reserve(c.anchor.unwrap(), 2);
            }
            for (&id, c) in candidates.iter().take(MAX_LABELS) {
                let pixel = c.anchor.unwrap();
                let (anchor, label) = panel.marker(id, pixel);
                labels.push(json!({"id":id,"pixel":pixel,"anchor":anchor,"label":label,
                    "color":color(id),"pixels":c.count}));
            }
        }
        if options.crosshair {
            panel.crosshair(options.center());
        }
    }
    let diff = before.map(|_| {
        json!({"changedPixels":changed,"bounds":(changed>0).then_some([lo,hi]),
        "threshold":options.threshold,"highlighted":options.diff})
    });
    let meta = json!({"sourceSize":[WIDTH,HEIGHT],"rect":rect,"center":options.center(),
        "zoom":zoom,"grid":options.grid,"crosshair":options.crosshair,"panels":panels,
        "diff":diff,"markers":labels,"omittedMarkers":candidates.len()-labels.len()});
    Ok(Image {
        rgba: pixels,
        width,
        height,
        meta,
    })
}
