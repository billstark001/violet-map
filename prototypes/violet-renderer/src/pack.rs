//! Read-only resource pack overlays, applied before Scene builds the model cache.
//! Index all layers first so a model in a higher layer can use a sprite from a
//! lower layer. Resource identifiers are lookup keys, never filesystem paths.
mod sprites;
use rayon::prelude::*;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use crate::atlas::Atlas;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
};

#[derive(Default)]
struct Files {
    states: HashMap<String, PathBuf>,
    models: HashMap<String, PathBuf>,
    renderers: Vec<PathBuf>,
    textures: HashMap<String, PathBuf>,
    animations: HashMap<String, PathBuf>,
    entries: usize,
}

fn link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Also exclude junctions and other reparse points.
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}

fn ordinary_directory(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(m) => Ok(!link(&m) && m.is_dir()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

impl Files {
    fn add(&mut self, root: &Path) -> Result<()> {
        ensure!(
            ordinary_directory(root)?,
            "expected a regular resource pack directory"
        );
        let assets = root.join("assets");
        let base = if ordinary_directory(&assets)? {
            &assets
        } else {
            root
        };
        self.walk(base, &mut Vec::new())
    }

    fn walk(&mut self, dir: &Path, parts: &mut Vec<String>) -> Result<()> {
        ensure!(
            parts.len() <= 32,
            "resource pack directory nesting limit exceeded"
        );
        let mut entries = Vec::new();
        for entry in fs::read_dir(dir)? {
            self.entries += 1;
            ensure!(
                self.entries <= 65536,
                "resource pack directory entry limit exceeded"
            );
            let entry = entry?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if name.starts_with('.')
                || !name
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_.-".contains(&b))
            {
                continue;
            }
            let meta = entry.metadata()?;
            if !link(&meta) && (meta.is_dir() || meta.is_file()) {
                entries.push((name, entry.path(), meta.is_dir()));
            }
        }
        entries.sort_unstable();
        for (name, path, is_dir) in entries {
            if is_dir {
                if parts.len() == 1
                    && !matches!(
                        name.as_str(),
                        "blockstates" | "models" | "textures" | "violet_map"
                    )
                {
                    continue;
                }
                parts.push(name);
                self.walk(&path, parts)?;
                parts.pop();
            } else if parts.len() >= 2 {
                let key = |stem: &str| {
                    let mut id = format!("{}:", parts[0]);
                    for component in &parts[2..] {
                        id.push_str(component);
                        id.push('/');
                    }
                    id.push_str(stem);
                    id
                };
                match parts[1].as_str() {
                    "blockstates" | "models" => {
                        if let Some(stem) = name.strip_suffix(".json") {
                            let files = if parts[1] == "models" {
                                &mut self.models
                            } else {
                                &mut self.states
                            };
                            files.insert(key(stem), path);
                        }
                    }
                    "violet_map" if parts.len() == 2 && name == "renderers.json" => {
                        self.renderers.push(path)
                    }
                    "textures" => {
                        if let Some(stem) = name.strip_suffix(".png") {
                            self.textures.insert(key(stem), path);
                        } else if let Some(stem) = name.strip_suffix(".png.mcmeta") {
                            self.animations.insert(key(stem), path);
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }
}

fn read(path: &Path, remaining: &AtomicU64) -> Result<Vec<u8>> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_file() && !link(&meta),
        "expected a regular resource file"
    );
    ensure!(
        remaining
            .try_update(Relaxed, Relaxed, |n| n.checked_sub(meta.len()))
            .is_ok(),
        "resource pack byte limit exceeded at {}",
        path.display()
    );
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    fs::File::open(path)?
        .take(meta.len() + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 == meta.len(),
        "resource changed while reading {}",
        path.display()
    );
    Ok(bytes)
}

fn read_json(path: &Path, remaining: &AtomicU64) -> Result<Value> {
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
    files: &HashMap<String, PathBuf>,
    keys: &[String],
    remaining: &AtomicU64,
) -> Result<()> {
    let overrides: Vec<_> = keys
        .par_iter()
        .filter_map(|id| {
            files
                .get(id)
                .map(|path| read_json(path, remaining).map(|data| (id.clone(), data)))
        })
        .collect::<Result<_>>()?;
    table.extend(overrides);
    Ok(())
}

fn merge(doc: &mut Value, files: &Files, remaining: &AtomicU64) -> Result<BTreeSet<String>> {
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
    let bundle = &mut doc["bundle"];
    let states = object(bundle, "blockstates")?;
    if names.is_empty() {
        names.extend(states.keys().cloned());
    }
    let names: Vec<_> = names.into_iter().collect();
    overlay_json(states, &files.states, &names, remaining)?;
    for name in names {
        if let Some(v) = states.get(&name) {
            references(v, &mut models, &mut textures);
        }
    }
    object(bundle, "renderers")?;
    for path in &files.renderers {
        let definitions = read_json(path, remaining)?;
        for kind in ["entities", "blockEntities"] {
            if let Some(defs) = definitions.get(kind) {
                let entries = defs
                    .as_object()
                    .with_context(|| format!("invalid {kind} in {}", path.display()))?;
                object(&mut bundle["renderers"], kind)?.extend(entries.clone());
            }
        }
    }
    references(&bundle["renderers"], &mut models, &mut textures);
    let table = object(bundle, "models")?;
    let mut visited = HashSet::new();
    while !models.is_empty() {
        let mut batch = std::mem::take(&mut models);
        batch.retain(|name| visited.insert(name.clone()));
        overlay_json(table, &files.models, &batch, remaining)?;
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
    Ok(textures)
}

/// Overlay packs in CLI order. Replacing a PNG also replaces its animation
/// metadata, while a later metadata-only overlay can target a lower PNG.
pub fn apply_all(doc: &mut Value, atlas: &mut Atlas, paths: &[PathBuf]) -> Result<()> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut files = Files::default();
    for path in paths {
        // Collect one layer at a time so the order of PNG and metadata entries
        // within a directory cannot change which animation belongs to a sprite.
        let mut layer = Files {
            entries: files.entries,
            ..Default::default()
        };
        layer
            .add(path)
            .with_context(|| format!("reading pack {}", path.display()))?;
        for key in layer.textures.keys() {
            files.animations.remove(key);
        }
        files.entries = layer.entries;
        files.states.extend(layer.states);
        files.models.extend(layer.models);
        files.renderers.extend(layer.renderers);
        files.textures.extend(layer.textures);
        files.animations.extend(layer.animations);
    }
    // Do not expose a partially installed pack if a sprite fails validation.
    let mut next = doc.clone();
    let remaining = AtomicU64::new(8 * 1024 * 1024);
    let textures = merge(&mut next, &files, &remaining)?;
    if let Some(updated) = sprites::overlay(&mut next, atlas, &files, textures, &remaining)? {
        *atlas = updated;
    }
    *doc = next;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let refs = merge(&mut doc, &Files::default(), &budget)?;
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
