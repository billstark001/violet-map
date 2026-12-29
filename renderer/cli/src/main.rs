mod session;
use anyhow::{Context, Result, bail, ensure};
use serde::Serialize;
use serde_json::json;
use std::{
    env,
    io::{self, Write},
    time::Instant,
};
use violet_core::{light::Lighting, ms, sample, scene::Scene, source};
use violet_gpu::{culling::Cull, gpu::Gpu};
use violet_renderer::style::StyleOptions;
use violet_renderer::{Frame, Plan, Request, discovery, output, prepare, render, validate_frame};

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
    let mut discovery = discovery::Discovery::Auto;
    let mut cache = Some(source::Cache::default());
    let mut limit = 4usize;
    let mut path = None;
    let mut scene_path = None;
    let mut relight = Lighting::Stored;
    let mut style = StyleOptions::default();
    let mut audit = None;
    let mut input = source::Input::default();
    let mut packs = Vec::new();
    let mut synthetic = false;
    let mut first_request = Request {
        mode: "full".into(),
        ..Default::default()
    };
    while let Some(arg) = args.next() {
        if style.consume(&arg, &mut args)? {
            continue;
        }
        match arg.as_str() {
            "--help" | "-h" => {
                println!(
                    "violet-renderer (--save DIR --jar CLIENT.jar --region JSON_FILE [--plan EDITS.json] | --tower --jar CLIENT.jar | --scene DIR | --synthetic) [--prepare NEW_DIR] [--pack DIR_OR_ZIP]... [--relight | --column-light] [--cull none|frustum] [--audit N] [--resident-limit N] [--no-resource-cache] [--system-vulkan] [--tick N] [--sky-darken VALUE] [--ambient VALUE] [--gpu auto|intel|nvidia|NAME] [--backend vulkan|dx12|metal] [--angle RADIANS | --camera JSON] [--output FILE.png]\nWithout --output, emit the first frame and then accept JSON lines on stdin."
                );
                println!("{}", StyleOptions::HELP);
                println!("These options cannot be combined with --prepare or --audit.");
                println!(
                    "Edit in memory with palette, fill, sphere, batch, set, undo and redo. See cli/brushes.md."
                );
                return Ok(());
            }
            "--scene" => {
                scene_path = Some(std::path::PathBuf::from(
                    args.next().context("Missing scene path")?,
                ))
            }
            "--pack" => packs.push(std::path::PathBuf::from(
                args.next().context("Missing pack directory")?,
            )),
            "--system-vulkan" => discovery = discovery::Discovery::System,
            "--no-resource-cache" => cache = None,
            "--resident-limit" => {
                limit = args.next().context("Missing scene limit")?.parse()?;
                ensure!((1..=32).contains(&limit), "--resident-limit expects 1..32");
            }
            "--tower" => input.tower = true,
            "--save" => input.save = Some(args.next().context("Missing save path")?.into()),
            "--plan" => input.plan = Some(args.next().context("Missing block plan")?.into()),
            "--jar" => input.jar = Some(args.next().context("Missing client JAR")?.into()),
            "--region" => {
                input.region = Some(args.next().context("Missing region description")?.into())
            }
            "--prepare" => {
                input.prepare = Some(args.next().context("Missing snapshot path")?.into())
            }
            "--relight" | "--column-light" => {
                ensure!(relight == Lighting::Stored, "Choose one light mode");
                relight = if arg == "--relight" {
                    Lighting::World
                } else {
                    Lighting::Column
                };
            }
            "--synthetic" => synthetic = true,
            "--audit" => {
                audit = Some(
                    args.next()
                        .context("Missing sample count")?
                        .parse::<usize>()?,
                )
            }
            "--cull" => {
                first_request.cull = Some(match args.next().as_deref() {
                    Some("none") => Cull::None,
                    Some("frustum") => Cull::Frustum,
                    _ => bail!("Expected none or frustum"),
                })
            }
            "--tick" => first_request.tick = args.next().context("Missing tick")?.parse()?,
            "--sky-darken" => {
                first_request.sky_darken = args.next().context("Missing sky value")?.parse()?
            }
            "--ambient" => {
                first_request.ambient = Some(args.next().context("Missing ambient value")?.parse()?)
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
    // A shadow caster outside the frustum can still affect visible pixels.
    let restricted_by = input
        .prepare
        .as_ref()
        .map(|_| "--prepare")
        .or(audit.map(|_| "--audit"));
    let style = style.finish(restricted_by)?;
    ensure!(
        !synthetic || scene_path.is_none(),
        "--scene and --synthetic are mutually exclusive"
    );
    ensure!(
        !input.requested() || (!synthetic && scene_path.is_none()),
        "Choose a raw save, a snapshot or --synthetic"
    );
    if audit.is_some() {
        ensure!(
            path.is_none() && input.prepare.is_none(),
            "--audit excludes --output and --prepare"
        );
        first_request.encode = false;
    }
    if let Some(dest) = input
        .prepare
        .as_deref()
        .or_else(|| path.as_deref().map(std::path::Path::new))
    {
        for dir in input
            .save
            .iter()
            .chain(scene_path.iter())
            .chain(packs.iter())
            .filter(|p| p.is_dir())
        {
            output::outside(dest, dir)?;
        }
    }
    if let Some(dir) = &input.prepare {
        ensure!(
            path.is_none() && relight == Lighting::Stored,
            "--prepare writes the original lighting without rendering"
        );
        let snapshot = input.read(&packs)?;
        snapshot.export(dir)?;
        println!(
            "{}",
            json!({"source":snapshot.stats,"preparedMs":ms(start,Instant::now())})
        );
        return Ok(());
    }
    ensure!(
        input.requested() || synthetic || scene_path.is_some(),
        "Select --save with --region, --tower, --scene or --synthetic. See --help."
    );
    let defaults = session::Source {
        raw: input,
        scene: scene_path,
        packs,
    };
    let mut settings = session::Session {
        defaults,
        cache,
        limit,
        light: relight,
        cull: first_request.cull,
    };
    let (context, loaded) = rayon::join(
        || discovery.open(&name, backend),
        || settings.defaults.read(relight, &mut settings.cache),
    );
    let session::Loaded {
        mut world,
        source,
        load_ms,
    } = loaded?;
    let (context, discovery, context_ms) = context?;
    let mut gpu = Gpu::with_style(context, &world, style)?;
    let init = ms(start, Instant::now());
    let first_request_camera = first_request.camera.clone();
    let plan = prepare(&mut world, first_request)?;
    let first = render(&world, &mut gpu, plan, path.as_deref())?;
    if let Some(n) = audit {
        let report = gpu.audit(first_request_camera.as_ref().unwrap_or(&world.camera), n)?;
        println!("{report}");
        ensure!(
            report["mismatches"] == json!([]),
            "frustum caused a pixel change"
        );
        return Ok(());
    }
    let mut stats = session::stats(&world, &gpu);
    stats["source"] = source;
    stats["initMs"] = init.into();
    stats["loadMs"] = load_ms.into();
    stats["init"] = json!(gpu.init);
    stats["discovery"] = discovery.into();
    stats["contextMs"] = context_ms.into();
    let mut out = io::BufWriter::new(io::stdout().lock());
    send(
        &mut out,
        &json!({"first":first,"stats":stats,"id":session::INITIAL}),
    )?;
    // Do not keep the first PNG data URL alive for the entire session.
    drop(first);
    if path.is_none() {
        settings.serve(world, gpu, io::stdin().lock(), &mut out)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_rebuild_does_not_edit_and_bad_camera_rejects_entire_request() {
        let mut world = sample::world();
        let initial = world.blocks();
        let request = serde_json::from_str(r#"{"mode":"full"}"#).unwrap();
        assert_eq!(prepare(&mut world, request).unwrap().ids.len(), 48);
        let invalid = serde_json::from_str(
            r#"{"mode":"set","changes":[[42,28,60,0]],"camera":{"eye":[0,0,0],"target":[0,0,0]}}"#,
        )
        .unwrap();
        assert!(session::interactive(&mut world, &mut Default::default(), invalid, None).is_err());
        assert_eq!(world.blocks(), initial);
    }
}
