//! Materialize a validated construction plan in a fresh, independent Java save.
use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use std::{
    collections::BTreeMap,
    env,
    path::{Path, PathBuf},
};

#[path = "apply/region.rs"]
mod region;
#[path = "apply/section.rs"]
mod section;
#[cfg(test)]
#[path = "apply/tests.rs"]
mod tests;
#[path = "apply/world.rs"]
mod world;

const HELP: &str = r#"violet-apply --save SOURCE --plan PLAN.json --out NEW_SAVE [options]
Apply absolute block edits to a copy of a modern Java overworld.
  --name TEXT                 LevelName (default: output folder name)
  --view X,Y,Z,YAW,PITCH      Move the local spectator in the copy only
  --dry-run                   Validate, prepare and count changes without writing
  --help                      Show this usage
PLAN: {"changes":[[92,80,383,"minecraft:oak_log[axis=x]"]]}
The target must be new, outside the source, and have an existing parent."#;

#[derive(Default)]
struct Options {
    save: Option<PathBuf>,
    plan: Option<PathBuf>,
    out: Option<PathBuf>,
    name: Option<String>,
    view: Option<[f64; 5]>,
    dry: bool,
}

fn parse_view(s: &str) -> Result<[f64; 5]> {
    let coords: [f64; 5] = s
        .split(',')
        .map(str::parse)
        .collect::<Result<Vec<_>, _>>()?
        .try_into()
        .map_err(|_| anyhow::anyhow!("expected X,Y,Z,YAW,PITCH"))?;
    ensure!(
        coords.iter().all(|v| v.is_finite())
            && coords[0].abs() < 30_000_000.
            && coords[2].abs() < 30_000_000.
            && coords[1].abs() < 20_000_000.
            && (coords[3] as f32).is_finite()
            && coords[4].abs() <= 90.,
        "invalid spectator view"
    );
    Ok(coords)
}

fn main() -> Result<()> {
    let mut args = env::args().skip(1);
    let mut opts = Options::default();
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .with_context(|| format!("missing value for {arg}"))
        };
        match arg.as_str() {
            "--save" => opts.save = Some(value()?.into()),
            "--plan" => opts.plan = Some(value()?.into()),
            "--out" => opts.out = Some(value()?.into()),
            "--name" => opts.name = Some(value()?),
            "--view" => opts.view = Some(parse_view(&value()?)?),
            "--dry-run" => opts.dry = true,
            "--help" | "-h" => {
                println!("{HELP}");
                return Ok(());
            }
            _ => bail!("unknown option {arg}\n{HELP}"),
        }
    }
    let result = apply(opts)?;
    println!("{result}");
    Ok(())
}

type Replacements = BTreeMap<PathBuf, Vec<u8>>;

fn apply(opts: Options) -> Result<serde_json::Value> {
    let save = opts.save.context("provide --save")?.canonicalize()?;
    let out = opts
        .out
        .as_deref()
        .map(|p| world::target(&save, p))
        .transpose()?;
    ensure!(opts.dry || out.is_some(), "provide --out for the new save");
    let name = opts
        .name
        .as_deref()
        .or_else(|| out.as_deref()?.file_name()?.to_str())
        .unwrap_or("Violet design");
    ensure!(
        !name.trim().is_empty() && name.len() < 1024,
        "invalid world name"
    );

    let plan = violet_core::plan::read(&opts.plan.context("provide --plan")?)?;
    let files = world::inventory(&save)?;
    let mut replacements = Replacements::new();
    let view = world::metadata(&save, name, opts.view, &mut replacements)?;
    let stats = region::prepare(&save, plan, &mut replacements)?;
    for changed in replacements.keys() {
        ensure!(
            files.binary_search(changed).is_ok(),
            "source file missing: {}",
            changed.display()
        );
    }
    if !opts.dry {
        world::publish(
            &save,
            out.as_deref().context("missing target")?,
            &files,
            &replacements,
        )?;
    }
    Ok(
        json!({"dryRun": opts.dry, "output":out, "levelName":name, "view":view,
        "files":files.len(), "changes":stats.edits, "materials":stats.materials,
        "editedColumns":stats.columns, "relightColumns":stats.relit,
        "regions":stats.regions}),
    )
}

fn overworld(save: &Path) -> PathBuf {
    let modern = Path::new("dimensions/minecraft/overworld/region");
    if save.join(modern).is_dir() {
        modern.into()
    } else {
        "region".into()
    }
}
