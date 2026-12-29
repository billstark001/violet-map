//! Offline visibility measurements. Never reuse a visibility decision from a
//! different camera, light or frame. Do not include PNG or verification time.
use super::{Geometry, Gpu, ResidentSection};
use crate::culling::{Cull, DrawStats};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::time::Instant;
use violet_core::camera::Camera;

type Matrices = [[f32; 16]; 2];

struct Sample {
    rgba: Vec<u8>,
    ms: f64,
    draws: DrawStats,
}

fn summary(mut list: Vec<f64>) -> Value {
    list.sort_by(f64::total_cmp);
    json!({"p50":list[(list.len()-1)/2],"p95":list[(list.len()*95).div_ceil(100)-1],"mean":list.iter().sum::<f64>()/list.len() as f64})
}
fn layer(section: &mut ResidentSection, glass: bool) -> &mut Option<Geometry> {
    if glass {
        &mut section.glass
    } else {
        &mut section.opaque
    }
}

impl Gpu {
    fn sample(&self, matrices: &Matrices, culling: Cull) -> Result<Sample> {
        let start = Instant::now();
        let (index, draws) = self.submit(
            matrices,
            crate::lightmap::Lighting::fixed(Default::default(), None, 1.),
            0,
            culling,
        )?;
        let rgba = self.pixels(index)?;
        Ok(Sample {
            rgba,
            ms: start.elapsed().as_secs_f64() * 1000.,
            draws,
        })
    }

    /// Greedily remove a whole opaque/glass batch, then re-render. Retain
    /// the removal only for a byte-identical frame. This is a fixed-view
    /// counterfactual, not a deployable occlusion algorithm.
    fn fixed_camera(&mut self, matrices: &Matrices) -> Result<Value> {
        let base = self.sample(matrices, Cull::None)?;
        let mut dropped = Vec::new();
        for id in 0..self.sections.len() {
            for glass in [false, true] {
                if let Some(g) = layer(&mut self.sections[id], glass).take() {
                    if self.sample(matrices, Cull::None)?.rgba == base.rgba {
                        dropped.push((id, glass, Some(g)));
                    } else {
                        *layer(&mut self.sections[id], glass) = Some(g);
                    }
                }
            }
        }
        let reduced = self.sample(matrices, Cull::None)?;
        let mut pruned = true;
        let mut full_times = Vec::new();
        let mut skip_times = Vec::new();
        for i in 0..68 {
            for want in [i % 2 == 0, i % 2 != 0] {
                if want != pruned {
                    for (id, glass, item) in &mut dropped {
                        std::mem::swap(layer(&mut self.sections[*id], *glass), item);
                    }
                    pruned = want;
                }
                let frame = self.sample(matrices, Cull::None)?;
                ensure!(
                    frame.rgba == base.rgba,
                    "unstable fixed camera during batch audit"
                );
                if i >= 4 {
                    if want {
                        skip_times.push(frame.ms)
                    } else {
                        full_times.push(frame.ms)
                    }
                }
            }
        }
        ensure!(pruned);
        for (id, glass, item) in dropped {
            *layer(&mut self.sections[id], glass) = item;
        }
        Ok(
            json!({"all":base.draws,"reduced":reduced.draws,"pairs":64,"allMs":summary(full_times),"reducedMs":summary(skip_times)}),
        )
    }

    pub fn audit(&mut self, camera: &Camera, count: usize) -> Result<Value> {
        ensure!(
            self.shared.daylight.is_none(),
            "Visibility audit requires the default scene shader"
        );
        ensure!(
            (1..=10000).contains(&count),
            "--audit expects 1..10000 samples per group"
        );
        let mut random = 0x416a_177eu32;
        let mut rand = || {
            random = random.wrapping_mul(1664525).wrapping_add(1013904223);
            random as f64 / u32::MAX as f64
        };
        let mut result = json!({"gpu":self.info.name,"perGroup":count});
        let r = (camera.eye[0] - camera.target[0])
            .hypot(camera.eye[2] - camera.target[2])
            .max(1.);
        let mut mismatches = Vec::new();
        let mut jitter = Vec::new();
        for group in ["orbit", "close", "orthographic"] {
            let mut full_times = Vec::new();
            let mut culled_times = Vec::new();
            let mut triangles = Vec::new();
            let mut batches = Vec::new();
            let mut submitted = Vec::new();
            let mut all = DrawStats::default();
            for i in 0..count {
                let angle = std::f64::consts::TAU * (i as f64 + rand()) / count as f64;
                let mut c = camera.rotated(angle + 0.6);
                if group != "orbit" {
                    let [x, y, z] = camera.target;
                    let radius = r * (0.12 + 0.42 * rand());
                    c.eye = [
                        x + angle.sin() * radius,
                        y + r * 0.5 * (rand() - 0.5),
                        z + angle.cos() * radius,
                    ];
                    c.target = [
                        x + r * 0.24 * (rand() - 0.5),
                        y + r * 0.26 * (rand() - 0.5),
                        z + r * 0.24 * (rand() - 0.5),
                    ];
                    c.up = None;
                    if group == "close" {
                        c.ortho_height = None;
                        c.fov = Some(25. + 55. * rand());
                    } else {
                        c.fov = None;
                        c.ortho_height = Some(r * (0.06 + 0.32 * rand()));
                        if i % 7 == 0 {
                            c.eye = [c.target[0], y + r, c.target[2]];
                        }
                    }
                }
                let m = c.matrices(f64::from(super::WIDTH) / f64::from(super::HEIGHT))?;
                let (a, b) = if i % 2 == 0 {
                    (
                        self.sample(&m, Cull::None)?,
                        self.sample(&m, Cull::Frustum)?,
                    )
                } else {
                    let b = self.sample(&m, Cull::Frustum)?;
                    (self.sample(&m, Cull::None)?, b)
                };
                if a.rgba != b.rgba {
                    let changed = a
                        .rgba
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .zip(b.rgba.as_chunks::<4>().0)
                        .filter(|(l, r)| l != r)
                        .count();
                    // Compare A/A for a suspect pose. Count even a one-level
                    // delta as unexplained unless unculled redraws reproduce it.
                    let mut unseen: Vec<_> = a
                        .rgba
                        .iter()
                        .zip(&b.rgba)
                        .enumerate()
                        .filter_map(|(i, (&x, &y))| (x != y).then_some((i, y, x.abs_diff(y))))
                        .collect();
                    let max = unseen.iter().map(|p| p.2).max().unwrap_or_default();
                    let mut aa = 0;
                    for _ in 0..16 {
                        let reference = self.sample(&m, Cull::None)?;
                        aa += usize::from(reference.rgba != a.rgba);
                        unseen.retain(|&(idx, expected, _)| reference.rgba[idx] != expected);
                    }
                    let event = json!({"group":group,"index":i,"pixels":changed,"maxDelta":max,"unculledRedrawsDifferent":aa,"unexplainedChannels":unseen.len(),"eye":c.eye,"target":c.target,"fov":c.fov,"orthoHeight":c.ortho_height});
                    if max <= 1 && unseen.is_empty() {
                        jitter.push(event);
                    } else {
                        mismatches.push(event);
                    }
                }
                all = a.draws;
                full_times.push(a.ms);
                culled_times.push(b.ms);
                triangles.push(b.draws.triangles as f64);
                submitted.push(b.draws.pass_triangles as f64);
                batches.push(b.draws.batches as f64);
            }
            result[group] = json!({"all":all,"allMs":summary(full_times),"culledMs":summary(culled_times),"triangles":summary(triangles),"passTriangles":summary(submitted),"batches":summary(batches)});
        }
        result["redrawJitter"] = json!(jitter);
        result["mismatches"] = json!(mismatches);
        result["fixedCamera"] = self
            .fixed_camera(&camera.matrices(f64::from(super::WIDTH) / f64::from(super::HEIGHT))?)?;
        Ok(result)
    }
}
