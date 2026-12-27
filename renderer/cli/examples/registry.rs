//! One-time maintainer tool. Extract only model and lighting facts required
//! by the renderer. The resulting text table travels with the Rust sources.
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{
    env, fs,
    io::{self, Write},
};

fn main() -> Result<()> {
    let path = env::args_os()
        .nth(1)
        .context("Expected a minecraft-data blocks.json path")?;
    let data: Vec<Value> = serde_json::from_slice(&fs::read(path)?)?;
    let mut out = io::BufWriter::new(io::stdout().lock());
    writeln!(
        out,
        "# name\toccludes\ttransparent\temit\tfilter\tdefault properties"
    )?;
    for b in data {
        let name = b["name"].as_str().context("name")?;
        let transparent = b["transparent"] == true;
        let solid = !transparent && b["boundingBox"] == "block";
        let emit = b["emitLight"].as_u64().unwrap_or(0);
        let filter = b["filterLight"]
            .as_u64()
            .unwrap_or(if transparent { 0 } else { 15 });
        let mut state = b["defaultState"]
            .as_u64()
            .context("default")?
            .checked_sub(b["minStateId"].as_u64().context("minimum")?)
            .context("bad default")?;
        let mut props = Vec::new();
        for p in b["states"].as_array().context("states")?.iter().rev() {
            let radix = p["num_values"].as_u64().context("radix")?;
            ensure!(radix > 0);
            let i = (state % radix) as usize;
            state /= radix;
            let key = p["name"].as_str().context("key")?;
            let value = if p["type"] == "bool" {
                ["true", "false"][i]
            } else {
                p["values"][i].as_str().context("value")?
            };
            props.push(format!("{key}={value}"));
        }
        ensure!(state == 0, "unresolved state for {name}");
        props.reverse();
        let props = if props.is_empty() {
            "-".to_owned()
        } else {
            props.join(",")
        };
        writeln!(
            out,
            "{name}\t{}\t{}\t{emit}\t{filter}\t{props}",
            u8::from(solid),
            u8::from(transparent)
        )?;
    }
    out.flush()?;
    Ok(())
}
