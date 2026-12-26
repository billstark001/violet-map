//! Read-only resource pack overlays, applied before Scene builds the model cache.
//! Index all layers first so a model in a higher layer can use a sprite from a
//! lower layer. Resource identifiers are lookup keys, never filesystem paths.
mod sources;
mod sprites;

use crate::atlas::Atlas;
use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use serde_json::{Value, json};
pub use sources::Sources;
use sources::{Input, read};
use std::{
    collections::{BTreeSet, HashSet},
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};

fn read_json(path: &Input<'_>, remaining: &AtomicU64) -> Result<Value> {
    let bytes = read(path, remaining)?;
    let v: Value = serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes))
        .with_context(|| format!("invalid resource JSON in {}", path.display()))?;
    ensure!(v.is_object(), "expected JSON object in {}", path.display());
    Ok(v)
}

fn id(s: &str) -> String {
    if s.contains(':') || s == "__missing__" {
        s.to_owned()
    } else {
        format!("minecraft:{s}")
    }
}

fn texture(v: &Value, out: &mut BTreeSet<String>) {
    if let Some(s) = v
        .as_str()
        .or_else(|| v["sprite"].as_str())
        .filter(|s| !s.starts_with('#') && !s.is_empty())
    {
        out.insert(id(s));
    }
}

// Visit variants, multipart "apply" lists and entity registration variants.
fn references(v: &Value, models: &mut Vec<String>, textures: &mut BTreeSet<String>) {
    match v {
        Value::Object(fields) => {
            for (key, item) in fields {
                match key.as_str() {
                    "model" if item.is_string() => models.push(id(item.as_str().unwrap())),
                    "texture" | "flowTexture" => texture(item, textures),
                    "textureByBlock" => {
                        if let Some(choices) = item.as_object() {
                            for value in choices.values() {
                                texture(value, textures);
                            }
                        }
                    }
                    _ => references(item, models, textures),
                }
            }
        }
        Value::Array(a) => {
            for item in a {
                references(item, models, textures);
            }
        }
        _ => {}
    }
}

fn object<'a>(parent: &'a mut Value, key: &str) -> Result<&'a mut serde_json::Map<String, Value>> {
    let fields = parent
        .as_object_mut()
        .context("expected object in scene metadata")?;
    fields
        .entry(key)
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .with_context(|| format!("expected object at {key}"))
}

// Resolve one dependency level at a time. Read independent small files in
// parallel, but insert them in a deterministic order, preserving JSON order.
fn overlay_json(
    table: &mut serde_json::Map<String, Value>,
    files: &Sources,
    kind: &str,
    keys: &[String],
    remaining: &AtomicU64,
) -> Result<()> {
    let overrides: Vec<_> = keys
        .par_iter()
        .map(|id| -> Result<_> {
            let input = files.json(kind, id, table.contains_key(id))?;
            input
                .map(|input| read_json(&input, remaining).map(|data| (id.clone(), data)))
                .transpose()
        })
        .collect::<Result<_>>()?;
    table.extend(overrides.into_iter().flatten());
    Ok(())
}

fn merge(doc: &mut Value, files: &Sources, remaining: &AtomicU64) -> Result<BTreeSet<String>> {
    let mut names = BTreeSet::new();
    if let Some(palette) = doc["palette"].as_array() {
        for state in palette {
            if let Some(n) = state["name"].as_str() {
                names.insert(n.to_owned());
            }
        }
    }
    let mut textures = BTreeSet::new();
    let mut models = Vec::new();
    if let Some(info) = doc["blockInfo"].as_object() {
        for value in info.values() {
            references(&value["fluid"], &mut models, &mut textures);
        }
    }
    object(doc, "bundle")?;
    let fresh = doc["atlas"].as_object().is_some_and(|v| v.is_empty());
    let mut bundle = doc["bundle"].take();
    let states = object(&mut bundle, "blockstates")?;
    if names.is_empty() {
        names.extend(states.keys().cloned());
    }
    let names: Vec<_> = names.into_iter().collect();
    overlay_json(states, files, "blockstates", &names, remaining)?;
    for name in names {
        if let Some(v) = states.get(&name) {
            references(v, &mut models, &mut textures);
        }
    }
    object(&mut bundle, "renderers")?;
    for (client, path) in files.renderers()? {
        let definitions = read_json(&path, remaining)?;
        for kind in ["entities", "blockEntities"] {
            if let Some(defs) = definitions.get(kind) {
                let entries = defs
                    .as_object()
                    .with_context(|| format!("invalid {kind} in {}", path.display()))?;
                let table = object(&mut bundle["renderers"], kind)?;
                for (name, value) in entries {
                    if !client || !table.contains_key(name) {
                        table.insert(name.clone(), value.clone());
                    }
                }
            }
        }
    }
    // The offline preparer keeps registrations only for entities present
    // in the selected region. Match it so unused renderer skins do not move UVs.
    if fresh {
        for kind in ["entities", "blockEntities"] {
            if let Some(items) = doc[kind].as_array() {
                let used: HashSet<_> = items.iter().filter_map(|e| e["id"].as_str()).collect();
                object(&mut bundle["renderers"], kind)?
                    .retain(|name, _| used.contains(name.as_str()));
            }
        }
    }
    references(&bundle["renderers"], &mut models, &mut textures);
    let table = object(&mut bundle, "models")?;
    let mut visited = HashSet::new();
    while !models.is_empty() {
        let mut batch = std::mem::take(&mut models);
        batch.retain(|name| visited.insert(name.clone()));
        overlay_json(table, files, "models", &batch, remaining)?;
        for name in batch {
            let Some(model) = table.get(&name) else {
                continue;
            };
            if let Some(parent) = model["parent"].as_str() {
                models.push(id(parent));
            }
            if let Some(vars) = model["textures"].as_object() {
                for value in vars.values() {
                    texture(value, &mut textures);
                }
            }
            references(&model["elements"], &mut models, &mut textures);
        }
    }
    if fresh {
        table.retain(|key, _| visited.contains(key));
    }
    doc["bundle"] = bundle;
    Ok(textures)
}

/// Overlay packs in CLI order. Replacing a PNG also replaces its animation
/// metadata, while a later metadata-only overlay can target a lower PNG.
pub fn apply_all(doc: &mut Value, atlas: &mut Atlas, paths: &[PathBuf]) -> Result<()> {
    Sources::open(paths)?.apply_all(doc, atlas)
}

impl Sources {
    pub fn apply_all(&self, doc: &mut Value, atlas: &mut Atlas) -> Result<()> {
        if self.empty() && doc["atlas"].as_object().is_some_and(|v| !v.is_empty()) {
            return Ok(());
        }
        // Do not expose a partially installed pack if a sprite fails validation.
        let mut next = doc.clone();
        let remaining = AtomicU64::new(8 * 1024 * 1024);
        let textures = merge(&mut next, self, &remaining)?;
        if let Some(updated) = sprites::overlay(&mut next, atlas, self, textures, &remaining)? {
            *atlas = updated;
        }
        *doc = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Run with VIOLET_TEST_CLIENT_JAR and VIOLET_MCA_TEST_SAVE set
    // after generating both local fixtures through bench/prepare.ts.
    #[test]
    #[ignore = "requires local Java client and JS reference scenes"]
    fn from_client_matches_js_atlases() -> Result<()> {
        let jar =
            std::env::var_os("VIOLET_TEST_CLIENT_JAR").context("provide VIOLET_TEST_CLIENT_JAR")?;
        let save =
            std::env::var_os("VIOLET_MCA_TEST_SAVE").context("provide VIOLET_MCA_TEST_SAVE")?;
        for name in ["tower", "real"] {
            let dir = PathBuf::from("results/fixtures").join(name);
            let expected: Value = serde_json::from_slice(&std::fs::read(dir.join("scene.json"))?)?;
            let image = Atlas::read(&dir.join("atlas.png"))?;
            let input = crate::source::Input {
                tower: name == "tower",
                jar: Some(PathBuf::from(&jar)),
                save: (name == "real").then(|| PathBuf::from(&save)),
                region: (name == "real").then(|| "bench/surv.json".into()),
                prepare: None,
            };
            let snapshot = input.read(&[])?;
            ensure!(
                snapshot.bytes == std::fs::read(dir.join("cells.bin"))?,
                "{name} cells differ"
            );
            let doc = snapshot.doc;
            let actual = snapshot.atlas;
            for key in ["atlas", "textureHasAlpha", "bundle"] {
                ensure!(doc[key] == expected[key], "{name} {key} differs");
            }
            ensure!(
                actual.width == image.width
                    && actual.height == image.height
                    && actual.pixels == image.pixels,
                "{name} atlas image differs"
            );
        }
        Ok(())
    }

    #[test]
    fn dependencies_follow_models_renderers_and_fluid_but_skip_unused_blocks() -> Result<()> {
        let mut doc = json!({
            "palette": [{"name":"test:glass"}],
            "blockInfo": {"minecraft:water":{"fluid":{"texture":"block/water_still","flowTexture":"block/water_flow"}}},
            "bundle":{
                "blockstates":{
                    "test:glass":{"multipart":[{"apply":[{"model":"test:block/glass"}]}]},
                    "test:unused":{"variants":{"":{"model":"test:block/unused"}}}
                },
                "models":{
                    "test:block/glass":{"parent":"block/base","textures":{"wall":{"sprite":"test:block/glass"},"alias":"#wall"}},
                    "minecraft:block/base":{"elements":[{"faces":{"up":{"texture":"block/edge"}}}]},
                    "test:block/unused":{"textures":{"wall":"test:block/unused"}},
                    "test:entity/panel":{"textures":{"skin":"test:entity/skin"}}
                },
                "renderers":{"blockEntities":{"test:panel":{
                    "model":"test:entity/panel","textureByBlock":{"test:glass":"test:entity/glass"}
                }}}
            }
        });
        let budget = AtomicU64::new(0);
        let refs = merge(&mut doc, &Sources::default(), &budget)?;
        assert_eq!(
            refs,
            BTreeSet::from([
                "minecraft:block/water_still".to_string(),
                "minecraft:block/water_flow".to_string(),
                "minecraft:block/edge".to_string(),
                "test:block/glass".to_string(),
                "test:entity/skin".to_string(),
                "test:entity/glass".to_string(),
            ])
        );
        Ok(())
    }
}
