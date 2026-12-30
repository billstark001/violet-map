//! Shared native off-screen frame preparation, submission and PNG readback.
pub mod discovery;
pub mod output;
#[cfg(not(target_arch = "wasm32"))]
pub mod style;

use anyhow::{Context, Result, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use camera::Camera;
use gpu::{Gpu, HEIGHT, WIDTH};
use rayon::prelude::*;
use scene::Scene;
use serde::{Deserialize, Serialize};

use std::time::Instant;
use violet_core::{camera, ms, scene};
use violet_gpu::{
    culling::{Cull, DrawStats},
    gpu,
};

#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Request {
    pub mode: String,
    pub angle: f64,
    pub cull: Option<Cull>,
    pub camera: Option<Camera>,
    pub ambient: Option<f32>,
    #[serde(rename = "skyDarken")]
    pub sky_darken: f32,
    pub tick: u32,
    pub encode: bool,
}
impl Default for Request {
    fn default() -> Self {
        Self {
            mode: "view".into(),
            angle: 0.6,
            cull: None,
            camera: None,
            ambient: None,
            sky_darken: 1.,
            tick: 0,
            encode: true,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Times {
    pub mesh: f64,
    pub install: f64,
    pub submit: f64,
    pub readback: f64,
    pub png: f64,
    pub read_encode: f64,
    pub total: f64,
}

#[derive(Serialize)]
pub struct Frame {
    pub mode: String,
    pub dirty: usize,
    pub times: Times,
    pub draws: DrawStats,
    pub output: Option<String>,
}

/// Encode unpadded, row-major RGBA8 pixels, including cropped preview panels.
pub fn encode_rgba(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>> {
    let size = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4));
    ensure!(
        !rgba.is_empty() && size == Some(rgba.len()),
        "expected {width} x {height} RGBA8 pixels"
    );
    let mut bytes = Vec::with_capacity(160 * 1024);
    let mut encoder = png::Encoder::new(&mut bytes, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fastest);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(rgba)?;
    writer.finish()?;
    Ok(bytes)
}

pub struct Plan {
    pub request: Request,
    pub start: Instant,
    pub matrices: [[f32; 16]; 2],
    pub ids: Vec<usize>,
}

// Startup, load and switch never toggle preset edits.
pub fn prepare(world: &mut Scene, request: Request) -> Result<Plan> {
    ensure!(
        matches!(request.mode.as_str(), "view" | "full"),
        "expected view or full"
    );
    let mut plan = validate_frame(world, request)?;
    plan.ids = world.edit(&plan.request.mode, false)?;
    Ok(plan)
}

/// Validate explicit views before changing the resident scene.
pub fn frame_matrices(camera: &Camera, request: &Request) -> Result<[[f32; 16]; 2]> {
    ensure!(request.angle.is_finite(), "Camera angle must be finite");
    ensure!(
        request.ambient.is_none_or(|a| (0.0..=1.0).contains(&a))
            && (0.0..=1.0).contains(&request.sky_darken),
        "ambient and skyDarken must be in [0,1]"
    );
    camera.matrices(f64::from(WIDTH) / f64::from(HEIGHT))
}

pub fn validate_frame(world: &Scene, request: Request) -> Result<Plan> {
    let start = Instant::now();
    let matrices = match &request.camera {
        Some(camera) => frame_matrices(camera, &request)?,
        None => frame_matrices(&world.camera.rotated(request.angle), &request)?,
    };
    Ok(Plan {
        request,
        start,
        matrices,
        ids: Vec::new(),
    })
}

pub fn render(world: &Scene, gpu: &mut Gpu, plan: Plan, path: Option<&str>) -> Result<Frame> {
    render_pixels(world, gpu, plan, path).map(|(frame, _)| frame)
}

/// Return the same readback used by `render` without a second submission or PNG decode.
pub fn render_pixels(
    world: &Scene,
    gpu: &mut Gpu,
    plan: Plan,
    path: Option<&str>,
) -> Result<(Frame, Vec<u8>)> {
    let Plan {
        request,
        start,
        matrices,
        ids,
    } = plan;
    let meshes: Vec<_> = if ids.len() < 2 {
        ids.iter().map(|&id| world.mesh(id)).collect()
    } else {
        ids.par_iter().map(|&id| world.mesh(id)).collect()
    };
    let built = Instant::now();
    let dirty = ids.len();
    gpu.replace_batch(ids, meshes)?;
    let ready = Instant::now();
    let (submission, draws) = gpu.submit(
        &matrices,
        violet_gpu::lightmap::Lighting::fixed(world.cardinal, request.ambient, request.sky_darken),
        request.tick,
        request.cull.unwrap_or_default(),
    )?;
    let submitted = Instant::now();
    let pixels = gpu.pixels(submission)?;
    let read = Instant::now();
    let output = if request.encode {
        let png = encode_rgba(&pixels, WIDTH, HEIGHT)?;
        if let Some(file) = path {
            output::write_png(std::path::Path::new(file), &png)
                .with_context(|| format!("Writing {file}"))?;
            None
        } else {
            let mut url = String::with_capacity(22 + png.len().div_ceil(3) * 4);
            url.push_str("data:image/png;base64,");
            STANDARD.encode_string(png, &mut url);
            Some(url)
        }
    } else {
        None
    };
    let end = Instant::now();
    let times = Times {
        mesh: ms(start, built),
        install: ms(built, ready),
        submit: ms(ready, submitted),
        readback: ms(submitted, read),
        png: ms(read, end),
        read_encode: ms(submitted, end),
        total: ms(start, end),
    };
    let frame = Frame {
        mode: request.mode,
        dirty,
        times,
        draws,
        output,
    };
    Ok((frame, pixels))
}

#[test]
fn encode_cropped_rgba() -> Result<()> {
    let rgba = [12, 34, 56, 255, 0, 0, 0, 0];
    let png = encode_rgba(&rgba, 1, 2)?;
    let mut reader = png::Decoder::new(std::io::Cursor::new(png)).read_info()?;
    let mut result = [0; 8];
    let info = reader.next_frame(&mut result)?;
    assert_eq!((info.width, info.height), (1, 2));
    assert_eq!(result, rgba);
    assert!(encode_rgba(&[], 0, 1).is_err());
    assert!(encode_rgba(&rgba, 1, 1).is_err());
    assert!(encode_rgba(&rgba, u32::MAX, u32::MAX).is_err());
    Ok(())
}
