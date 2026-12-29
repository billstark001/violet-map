//! Convert a dense palette-indexed XYZ volume into a fresh Java world.
use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::{env, path::PathBuf};

#[path = "volume/audit.rs"]
mod audit;
#[path = "volume/input.rs"]
mod input;
#[path = "volume/metadata.rs"]
mod metadata;
#[path = "common/palette.rs"]
mod palette;
#[path = "common/record.rs"]
mod record;
#[path = "common/save.rs"]
mod save;
#[path = "volume/terrain.rs"]
mod terrain;
#[cfg(test)]
#[path = "volume/tests.rs"]
mod tests;
#[path = "volume/verify.rs"]
mod verify;

const VERSION: i32 = 5141; // Java 26.4.1
const REGION: &str = "dimensions/minecraft/overworld/region";
const HELP: &str = r#"violet-volume --volume DIR [--name TEXT] (--out NEW_SAVE | --dry-run | --verify SAVE | --audit)
Read world.json and blocks.bin from DIR. See cli/volume.md for the format.
  --out NEW_SAVE   Export a Java 26.4.1 world, verify it, then publish it
  --dry-run        Validate input and report bounds without writing
  --verify SAVE    Compare a previously exported world without writing
  --audit          List floating components with local and world coordinates
  --exclude-fluids Skip water and lava when using --audit
  --name TEXT      Override world.json name (also for verification)
Output must be a new directory outside DIR with an existing parent."#;

enum Action {
    Export(PathBuf),
    Verify(PathBuf),
    DryRun,
}

fn run(source: PathBuf, name: Option<String>, action: Action) -> Result<Value> {
    let source = source.canonicalize().context("opening volume directory")?;
    let action = match action {
        Action::Export(out) => Action::Export(save::target(&source, &out)?),
        a => a,
    };
    let volume = input::Volume::open(&source, name)?;
    let spec = &volume.spec;
    let [x0, z0, x1, z1] = volume.chunks();
    let mut report = json!({
        "dataVersion": VERSION, "name": spec.name, "spawn": spec.spawn, "signs": spec.signs.len(),
        "origin": spec.grid.origin, "size": spec.grid.size, "chunkBoundsExclusive": [x0, z0, x1, z1],
        "chunks": (x1-x0)*(z1-z0), "regionFiles": volume.regions().count()
    });
    match action {
        Action::DryRun => report["dryRun"] = json!(true),
        Action::Verify(path) => report["readback"] = volume.verify(&path)?,
        Action::Export(out) => {
            report["readback"] = save::stage(&out, "volume", |stage| {
                volume.export(stage)?;
                volume.verify(stage).context("verifying staged world")
            })?;
            report["output"] = json!(out);
        }
    }
    Ok(report)
}

fn main() -> Result<()> {
    let mut args = env::args().skip(1);
    let mut exclude_fluids = false;
    let mut audit = false;
    let (mut source, mut name, mut action) = (None, None, None);
    while let Some(arg) = args.next() {
        let mut value = || {
            args.next()
                .with_context(|| format!("missing value for {arg}"))
        };
        match arg.as_str() {
            "--volume" if source.is_none() => source = Some(PathBuf::from(value()?)),
            "--name" if name.is_none() => name = Some(value()?),
            "--out" if action.is_none() => action = Some(Action::Export(value()?.into())),
            "--verify" if action.is_none() => action = Some(Action::Verify(value()?.into())),
            "--dry-run" if action.is_none() => action = Some(Action::DryRun),
            "--audit" if !audit => audit = true,
            "--exclude-fluids" if !exclude_fluids => exclude_fluids = true,
            "--help" | "-h" => {
                println!("{HELP}");
                return Ok(());
            }
            _ => bail!("invalid or conflicting option {arg}\n{HELP}"),
        }
    }
    let source = source.context(HELP)?;
    let result = match (audit, exclude_fluids) {
        (true, exclude) if action.is_none() && name.is_none() => audit::read(&source, exclude)?,
        (false, false) => run(source, name, action.context(HELP)?)?,
        _ => bail!("--audit accepts only --volume and --exclude-fluids\n{HELP}"),
    };
    println!("{result}");
    Ok(())
}
