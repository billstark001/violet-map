//! Audit vanilla blockstate coverage and textures for required static parts.
//! Read client archives in place. Nothing is extracted, rendered or changed.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    env,
    fs::File,
    io::{self, BufReader, Read, Seek, Write},
    path::PathBuf,
    process::ExitCode,
};
use zip::ZipArchive;

// Use exactly the model definitions embedded in the renderer by build.rs.
include!(concat!(env!("OUT_DIR"), "/models.rs"));
const OVERRIDES: &str = include_str!("../../../data/block-overrides.json");
const BLOCKS: &str = include_str!("../../../data/blocks.tsv");
const PREFIX: &str = "assets/minecraft/blockstates/";
const HELP: &str = "violet-check-models CLIENT.jar [CLIENT.jar ...]
Audit vanilla blockstate geometry and required static part textures.
Each archive is read locally. Exit 0 if every archive passes, 1 on coverage issues.";

#[derive(Deserialize)]
struct Part {
    model: String,
    texture: String,
    #[serde(default)]
    overlay: bool,
}

struct Registry {
    blocks: HashMap<String, Vec<Part>>,
    templates: HashSet<String>,
    fluids: HashSet<String>,
}

impl Registry {
    fn load() -> Result<Self> {
        let mut blocks = None;
        let mut templates = HashSet::new();
        for &(path, body) in DEFAULTS {
            if path == "minecraft/violet_map/renderers" {
                let mut doc: Value = serde_json::from_str(body)?;
                blocks = Some(serde_json::from_value(doc["blocks"].take())?);
            } else if let Some(model) = path.strip_prefix("minecraft/models/") {
                let doc: Value = serde_json::from_str(body)?;
                if doc["quads"].as_array().is_some_and(|q| !q.is_empty()) {
                    templates.insert(model.to_owned());
                }
            }
        }
        let overrides: HashMap<String, Value> = serde_json::from_str(OVERRIDES)?;
        let mut fluids = overrides
            .into_iter()
            .filter_map(|(key, v)| v.get("fluid").map(|_| key))
            .collect::<HashSet<_>>();
        let mut rows = BLOCKS.lines();
        let wet = rows
            .next()
            .context("missing blocks header")?
            .split('\t')
            .position(|h| h == "always_wet")
            .context("missing always_wet column")?;
        for line in rows {
            if line.split('\t').nth(wet) == Some("1") {
                let (key, _) = line.split_once('\t').context("invalid block row")?;
                fluids.insert(format!("minecraft:{key}"));
            }
        }
        Ok(Self {
            blocks: blocks.context("missing renderer registry")?,
            templates,
            fluids,
        })
    }
}

fn local(id: &str) -> &str {
    id.strip_prefix("minecraft:").unwrap_or(id)
}

fn variants(state: &Value) -> impl Iterator<Item = &Value> {
    let ordinary = state["variants"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.values());
    let multipart = state["multipart"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|v| &v["apply"]);
    ordinary.chain(multipart).flat_map(|group| {
        group
            .as_array()
            .map_or_else(|| std::slice::from_ref(group), Vec::as_slice)
    })
}

fn read<R: Read + Seek>(jar: &mut ZipArchive<R>, path: &str) -> Result<Value> {
    let file = jar.by_name(path)?;
    serde_json::from_reader(BufReader::new(file)).with_context(|| format!("reading {path}"))
}

/// Resolve model inheritance once per archive without recursion. Defining
/// elements, even an empty array, overrides all geometry from the parent.
fn geometry<R: Read + Seek>(
    jar: &mut ZipArchive<R>,
    files: &HashSet<String>,
    cache: &mut HashMap<String, bool>,
    model: &str,
) -> Result<bool> {
    let mut current = local(model).to_owned();
    let mut chain = HashSet::new();
    let present = loop {
        if let Some(&found) = cache.get(&current) {
            break found;
        }
        let path = format!("assets/minecraft/models/{current}.json");
        ensure!(chain.insert(current), "cyclic model parent at {path}");
        if !files.contains(&path) {
            break false;
        }
        let data = read(jar, &path)?;
        if let Some(elements) = data.get("elements") {
            break !elements
                .as_array()
                .context("expected a model elements array")?
                .is_empty();
        }
        let Some(parent) = data["parent"].as_str() else {
            break false;
        };
        current = local(parent).to_owned();
    };
    for key in chain {
        cache.insert(key, present);
    }
    Ok(present)
}

struct Report {
    states: usize,
    issues: Vec<String>,
}
impl Report {
    fn write(mut self, out: &mut impl Write, name: &str) -> Result<bool> {
        let n = self.issues.len();
        writeln!(out, "{name} {} blockstates, {n} issues", self.states)?;
        // Count affected parts, but show repeated diagnostics just once.
        self.issues.sort_unstable();
        self.issues.dedup();
        for issue in self.issues {
            writeln!(out, "{issue}")?;
        }
        Ok(n == 0)
    }
}

fn audit<R: Read + Seek>(client: R, registry: &Registry) -> Result<Report> {
    let mut jar = ZipArchive::new(client)?;
    let files = jar.file_names().map(str::to_owned).collect::<HashSet<_>>();
    let mut states = files
        .iter()
        .filter(|path| path.starts_with(PREFIX) && path.ends_with(".json"))
        .collect::<Vec<_>>();
    states.sort_unstable();
    let mut cache = HashMap::new();
    let mut issues = Vec::new();
    for &path in &states {
        let block = &path[PREFIX.len()..path.len() - 5];
        let name = format!("minecraft:{block}");
        let state = read(&mut jar, path)?;
        let mut ordinary = false;
        for entry in variants(&state) {
            let model = entry["model"]
                .as_str()
                .with_context(|| format!("missing model in {path}"))?;
            if geometry(&mut jar, &files, &mut cache, model)? {
                ordinary = true;
                break;
            }
        }
        let parts = registry.blocks.get(&name).map_or(&[][..], Vec::as_slice);
        // Intentionally invisible terrain, plus moving geometry dependent on NBT.
        let hidden = matches!(
            block,
            "air"
                | "cave_air"
                | "void_air"
                | "light"
                | "barrier"
                | "structure_void"
                | "moving_piston"
        );
        if !ordinary && parts.is_empty() && !hidden && !registry.fluids.contains(&name) {
            issues.push(format!(
                "{name} has no ordinary geometry, static parts or fluid"
            ));
        }
        for part in parts {
            if ordinary && !part.overlay {
                continue;
            }
            let texture = local(&part.texture);
            if !files.contains(&format!("assets/minecraft/textures/{texture}.png")) {
                issues.push(format!("{name} missing sprite {texture}"));
            }
            let model = local(&part.model);
            if !registry.templates.contains(model) {
                let leaf = model.rsplit('/').next().unwrap();
                issues.push(format!("{name} missing template {leaf}.json"));
            }
        }
    }
    if states.is_empty() {
        issues.push("no blockstates in client".into());
    }
    Ok(Report {
        states: states.len(),
        issues,
    })
}

fn main() -> Result<ExitCode> {
    let mut paths = Vec::new();
    for arg in env::args_os().skip(1) {
        if arg == "--help" || arg == "-h" {
            println!("{HELP}");
            return Ok(ExitCode::SUCCESS);
        }
        paths.push(PathBuf::from(arg));
    }
    if paths.is_empty() {
        eprintln!("{HELP}");
        return Ok(ExitCode::from(2));
    }
    let registry = Registry::load()?;
    let mut passed = true;
    let mut out = io::stdout().lock();
    for path in paths {
        let file = File::open(&path).with_context(|| format!("opening {}", path.display()))?;
        let report = audit(BufReader::new(file), &registry)
            .with_context(|| format!("checking {}", path.display()))?;
        let name = path
            .file_name()
            .context("missing client filename")?
            .to_string_lossy();
        passed &= report.write(&mut out, &name)?;
    }
    Ok(if passed {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use zip::{ZipWriter, write::SimpleFileOptions};

    fn jar(files: &[(&str, &str)]) -> Result<Cursor<Vec<u8>>> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        for &(path, body) in files {
            writer.start_file(
                format!("assets/minecraft/{path}"),
                SimpleFileOptions::default(),
            )?;
            writer.write_all(body.as_bytes())?;
        }
        Ok(writer.finish()?)
    }

    #[test]
    fn variants_multipart_and_parent_inheritance() -> Result<()> {
        let client = jar(&[
            (
                "blockstates/example.json",
                r#"{"variants":{"":[{"model":"missing"},{"model":"minecraft:block/child"}]}}"#,
            ),
            (
                "blockstates/example_2.json",
                r#"{"multipart":[{"apply":[{"model":"block/child"}]}]}"#,
            ),
            (
                "blockstates/hollow.json",
                r#"{"multipart":[{"apply":{"model":"block/empty"}}]}"#,
            ),
            (
                "models/block/child.json",
                r#"{"parent":"minecraft:block/cube"}"#,
            ),
            ("models/block/cube.json", r#"{"elements":[{}]}"#),
            (
                "models/block/empty.json",
                r#"{"elements":[],"parent":"block/cube"}"#,
            ),
            ("blockstates/air.json", "{}"),
            ("blockstates/water.json", "{}"),
        ])?;
        let report = audit(client, &Registry::load()?)?;
        assert_eq!(report.states, 5);
        assert_eq!(
            report.issues,
            ["minecraft:hollow has no ordinary geometry, static parts or fluid"]
        );
        Ok(())
    }

    #[test]
    fn mandatory_overlays_and_fallback_skins() -> Result<()> {
        let mut reg = Registry::load()?;
        reg.blocks.insert(
            "minecraft:example".into(),
            serde_json::from_str(
                r#"[
            {"texture":"unused","model":"unused"},
            {"texture":"minecraft:entity/absent","model":"block/not_found","overlay":true},
            {"texture":"minecraft:entity/absent","model":"block/not_found","overlay":true}
        ]"#,
            )?,
        );
        reg.blocks.insert(
            "minecraft:static".into(),
            serde_json::from_str(
                r#"[
            {"texture":"minecraft:entity/skin","model":"minecraft:block/part"}
        ]"#,
            )?,
        );
        reg.templates.insert("block/part".to_owned());
        let client = jar(&[
            (
                "blockstates/example.json",
                r#"{"variants":{"":{"model":"block/cube"}}}"#,
            ),
            ("models/block/cube.json", r#"{"elements":[{}]}"#),
            ("blockstates/static.json", "{}"),
            ("textures/entity/skin.png", ""),
        ])?;
        let mut output = Vec::new();
        assert!(!audit(client, &reg)?.write(&mut output, "client.jar")?);
        assert_eq!(
            String::from_utf8(output)?,
            "client.jar 2 blockstates, 4 issues\nminecraft:example missing sprite entity/absent\nminecraft:example missing template not_found.json\n"
        );
        Ok(())
    }

    #[test]
    fn intentional_air_and_wet_blocks_require_no_geometry() -> Result<()> {
        let reg = Registry::load()?;
        let client = jar(&[
            ("blockstates/moving_piston.json", "{}"),
            ("blockstates/bubble_column.json", "{}"),
            ("blockstates/kelp.json", "{}"),
            ("blockstates/lava.json", "{}"),
        ])?;
        let mut output = Vec::new();
        assert!(audit(client, &reg)?.write(&mut output, "clean.jar")?);
        assert_eq!(output, b"clean.jar 4 blockstates, 0 issues\n");
        Ok(())
    }

    #[test]
    fn nonclient_archives_and_cycles_are_detected() -> Result<()> {
        let reg = Registry::load()?;
        assert_eq!(
            audit(jar(&[("unrelated.txt", "")])?, &reg)?.issues,
            ["no blockstates in client"]
        );
        let cyclic = jar(&[
            (
                "blockstates/example.json",
                r#"{"variants":{"":{"model":"block/a"}}}"#,
            ),
            ("models/block/a.json", r#"{"parent":"block/b"}"#),
            ("models/block/b.json", r#"{"parent":"minecraft:block/a"}"#),
        ])?;
        assert!(audit(cyclic, &reg).is_err());
        Ok(())
    }
}
