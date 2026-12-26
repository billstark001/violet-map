mod camera;
mod gpu;
mod pipeline;
mod world;

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use camera::Camera;
use gpu::{Gpu, HEIGHT, WIDTH};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    env,
    io::{self, BufRead, Write},
    time::Instant,
};
use world::World;

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Request {
    mode: String,
    angle: f64,
    camera: Option<Camera>,
    changes: Vec<[usize; 4]>,
    toggle: Option<bool>,
    encode: bool,
}
impl Default for Request {
    fn default() -> Self {
        Self {
            mode: "view".into(),
            angle: 0.6,
            camera: None,
            changes: Vec::new(),
            toggle: None,
            encode: true,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Times {
    mesh: f64,
    install: f64,
    submit: f64,
    readback: f64,
    png: f64,
    read_encode: f64,
    total: f64,
}

#[derive(Serialize)]
struct Frame {
    mode: String,
    dirty: usize,
    times: Times,
    output: Option<String>,
}

fn ms(start: Instant, end: Instant) -> f64 {
    (end - start).as_secs_f64() * 1000.
}

fn encode_png(rgba: &[u8]) -> Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(160 * 1024);
    let mut encoder = png::Encoder::new(&mut bytes, WIDTH, HEIGHT);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(rgba)?;
    writer.finish()?;
    Ok(bytes)
}

struct Plan {
    request: Request,
    start: Instant,
    matrices: [[f32; 16]; 2],
    ids: Vec<usize>,
}

// Reject malformed requests before mutating the world or submitting any GPU work.
fn prepare(world: &mut World, request: Request) -> Result<Plan> {
    ensure!(
        matches!(
            request.mode.as_str(),
            "view" | "patch" | "column" | "brush" | "full" | "set"
        ),
        "Unknown frame mode: {}",
        request.mode
    );
    ensure!(request.angle.is_finite(), "Camera angle must be finite");
    let start = Instant::now();
    let matrices = match &request.camera {
        Some(camera) => camera.matrices()?,
        None => Camera::orbit(request.angle).matrices()?,
    };
    let ids = if request.mode == "set" {
        world.set(&request.changes)?
    } else {
        ensure!(request.changes.is_empty(), "changes require mode set");
        world.edit(
            &request.mode,
            request.toggle.unwrap_or(request.mode != "full"),
        )
    };
    Ok(Plan {
        request,
        start,
        matrices,
        ids,
    })
}

fn render(world: &World, gpu: &mut Gpu, plan: Plan, path: Option<&str>) -> Result<Frame> {
    let Plan {
        request,
        start,
        matrices,
        ids,
    } = plan;
    let meshes: Vec<_> = ids.iter().map(|&id| world.mesh(id)).collect();
    let built = Instant::now();
    let dirty = ids.len();
    for (id, mesh) in ids.into_iter().zip(meshes) {
        gpu.replace(id, mesh);
    }
    let ready = Instant::now();
    let submission = gpu.submit(&matrices)?;
    let submitted = Instant::now();
    let pixels = gpu.pixels(submission)?;
    let read = Instant::now();
    let output = if request.encode {
        let png = encode_png(&pixels)?;
        if let Some(file) = path {
            std::fs::write(file, png).with_context(|| format!("Writing {file}"))?;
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
    Ok(Frame {
        mode: request.mode,
        dirty,
        times,
        output,
    })
}

fn send(out: &mut impl Write, reply: &impl Serialize) -> Result<()> {
    serde_json::to_writer(&mut *out, reply)?;
    out.write_all(b"\n")?;
    out.flush()?;
    Ok(())
}

fn main() -> Result<()> {
    let start = Instant::now();
    let mut args = env::args().skip(1);
    let mut name = String::from("auto");
    let mut backend = if cfg!(target_os = "macos") {
        wgpu::Backends::METAL
    } else {
        wgpu::Backends::VULKAN
    };
    let mut path = None;
    let mut first_request = Request {
        mode: "full".into(),
        ..Default::default()
    };
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => {
                println!(
                    "violet-renderer [--gpu auto|intel|nvidia|NAME] [--backend vulkan|dx12|metal] [--angle RADIANS | --camera JSON] [--output FILE.png]\nWithout --output, emit the first frame and then accept JSON lines on stdin."
                );
                return Ok(());
            }
            "--gpu" => name = args.next().context("Missing GPU name")?,
            "--backend" => {
                backend = match args.next().as_deref() {
                    Some("dx12") => wgpu::Backends::DX12,
                    Some("vulkan") => wgpu::Backends::VULKAN,
                    Some("metal") => wgpu::Backends::METAL,
                    _ => bail!("Expected vulkan, dx12 or metal"),
                }
            }
            "--output" => path = Some(args.next().context("Missing file path")?),
            "--camera" => {
                first_request.camera = Some(serde_json::from_str(
                    &args.next().context("Missing camera JSON")?,
                )?)
            }
            "--angle" => {
                first_request.angle = args.next().context("Missing camera angle")?.parse()?
            }
            _ => bail!("Unrecognized option {arg}"),
        }
    }
    let mut gpu = pollster::block_on(Gpu::new(&name, backend))?;
    let mut world = World::new();
    let init = ms(start, Instant::now());
    let plan = prepare(&mut world, first_request)?;
    let first = render(&world, &mut gpu, plan, path.as_deref())?;
    let (triangles, glass_sections, visibility) = gpu.counts();
    let stats = json!({
        "blocks":world.blocks(),"triangles":triangles,"gpu":gpu.info.name,"vendor":gpu.info.vendor,
        "device":gpu.info.device,"backend":format!("{:?}",gpu.info.backend),"driver":gpu.info.driver,
        "driverInfo":gpu.info.driver_info,"initMs":init,"width":WIDTH,"height":HEIGHT,
        "glassSections":glass_sections,"visibilitySum":visibility,"bins":16,"init":gpu.init,
    });
    let mut out = io::BufWriter::new(io::stdout().lock());
    send(&mut out, &json!({"first":first,"stats":stats}))?;
    if path.is_some() {
        return Ok(());
    }
    for line in io::stdin().lock().lines() {
        let request = serde_json::from_str(&line?).context("Invalid frame request");
        let plan = match request.and_then(|req| prepare(&mut world, req)) {
            Ok(plan) => plan,
            Err(error) => {
                send(&mut out, &json!({"error":format!("{error:#}")}))?;
                continue;
            }
        };
        let frame = render(&world, &mut gpu, plan, None)?;
        send(&mut out, &frame)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_rebuild_does_not_edit_and_bad_camera_rejects_entire_request() {
        let mut world = World::new();
        let initial = world.blocks();
        let request = serde_json::from_str(r#"{"mode":"full"}"#).unwrap();
        assert_eq!(
            prepare(&mut world, request).unwrap().ids.len(),
            world::SECTION_COUNT
        );
        let invalid = serde_json::from_str(
            r#"{"mode":"set","changes":[[42,28,60,0]],"camera":{"eye":[0,0,0],"target":[0,0,0]}}"#,
        )
        .unwrap();
        assert!(prepare(&mut world, invalid).is_err());
        assert_eq!(world.blocks(), initial);
    }
}
