//! Read-only resource pack overlays, applied before Scene builds the model cache.
//! Index all layers first so a model in a higher layer can use a sprite from a
//! lower layer. Resource identifiers are lookup keys, never filesystem paths.
mod sources;
mod sprites;

use crate::atlas::Atlas;
use crate::source::Entries;
use anyhow::{Context, Result, ensure};
use rayon::prelude::*;
use serde_json::{Value, json};
pub use sources::Sources;
pub(crate) use sources::Stamp;
use sources::{Input, charge, read};
use std::{
    collections::{BTreeSet, HashSet},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
};

struct Parsed {
    data: Value,
    size: usize,
}

type JsonCache = Entries<String, Arc<Parsed>, { 8 * 1024 * 1024 }>;

#[derive(Default)]
pub(crate) struct Cache {
    states: JsonCache,
    models: JsonCache,
    renderers: Option<Vec<(bool, Parsed)>>,
    sprites: sprites::Cache,
}
impl Cache {
    pub fn begin(&mut self) {
        self.states.begin();
        self.models.begin();
        self.sprites.begin();
    }
    pub fn stats(&self) -> Value {
        json!({
            "blockstateHits": self.states.hits, "blockstateMisses": self.states.misses,
            "modelHits": self.models.hits, "modelMisses": self.models.misses,
            "textureHits": self.sprites.hits, "textureMisses": self.sprites.misses
        })
    }
}

fn read_json(path: &Input<'_>, remaining: &AtomicU64) -> Result<Parsed> {
    let bytes = read(path, remaining)?;
    let v: Value = serde_json::from_slice(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&bytes))
        .with_context(|| format!("invalid resource JSON in {}", path.display()))?;
    ensure!(v.is_object(), "expected JSON object in {}", path.display());
    Ok(Parsed {
        data: v,
        size: bytes.len(),
    })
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
                    "texture" | "flowTexture" | "overlayTexture" => texture(item, textures),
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
    cache: &mut JsonCache,
) -> Result<()> {
    let overrides: Vec<_> = keys
        .par_iter()
        .map(|id| -> Result<_> {
            if let Some(entry) = cache.items.get(id) {
                charge(entry.size as u64, remaining)?;
                return Ok(Some((id, entry.clone(), true)));
            }
            let input = files.json(kind, id, table.contains_key(id))?;
            input
                .map(|input| read_json(&input, remaining).map(|data| (id, Arc::new(data), false)))
                .transpose()
        })
        .collect::<Result<_>>()?;
    for (id, entry, hit) in overrides.into_iter().flatten() {
        table.insert(id.clone(), entry.data.clone());
        if hit {
            cache.hits += 1;
        } else {
            cache.misses += 1;
            let size = entry.size + id.len();
            cache.insert(id.clone(), entry, size);
        }
    }
    Ok(())
}

fn merge(
    doc: &mut Value,
    files: &Sources,
    remaining: &AtomicU64,
    cache: &mut Cache,
) -> Result<BTreeSet<String>> {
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
    overlay_json(
        states,
        files,
        "blockstates",
        &names,
        remaining,
        &mut cache.states,
    )?;
    for name in &names {
        if let Some(v) = states.get(name) {
            references(v, &mut models, &mut textures);
        }
    }
    object(&mut bundle, "renderers")?;
    if let Some(entries) = &cache.renderers {
        for (_, entry) in entries {
            charge(entry.size as u64, remaining)?;
        }
    } else {
        cache.renderers = Some(
            files
                .renderers()?
                .into_iter()
                .map(|(client, path)| Ok((client, read_json(&path, remaining)?)))
                .collect::<Result<_>>()?,
        );
    }
    for (client, definitions) in cache.renderers.iter().flatten() {
        for kind in ["entities", "blockEntities", "blocks"] {
            if let Some(defs) = definitions.data.get(kind) {
                let entries = defs
                    .as_object()
                    .with_context(|| format!("invalid {kind} in renderer registration"))?;
                let table = object(&mut bundle["renderers"], kind)?;
                for (name, value) in entries {
                    if !*client || !table.contains_key(name) {
                        table.insert(name.clone(), value.clone());
                    }
                }
            }
        }
    }
    // Static parts belong to a block state, even in terrain-only input with
    // no entity records. Do not pack every wood, dye and statue into a
    // selection that only needs a single chest.
    if fresh && let Some(table) = bundle["renderers"]["blocks"].as_object_mut() {
        table.retain(|name, _| names.binary_search(name).is_ok());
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
        overlay_json(table, files, "models", &batch, remaining, &mut cache.models)?;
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
    /// Resolve only the incoming block states. The lookup texture still has
    /// the exact same sorted shelf layout as a cold load of the full union.
    pub(crate) fn extend_cached(
        &self,
        doc: &mut Value,
        current: &std::collections::HashMap<String, u32>,
        cache: &mut Cache,
    ) -> Result<Option<Atlas>> {
        let remaining = AtomicU64::new(8 * 1024 * 1024);
        let mut names = merge(doc, self, &remaining, cache)?;
        if names.iter().all(|name| current.contains_key(name)) {
            return Ok(None);
        }
        names.extend(current.keys().cloned());
        sprites::overlay(
            doc,
            &Atlas::empty(),
            self,
            names,
            &remaining,
            &mut cache.sprites,
        )
    }
    pub fn apply_all(&self, doc: &mut Value, atlas: &mut Atlas) -> Result<()> {
        self.apply_cached(doc, atlas, &mut Cache::default())
    }

    pub(crate) fn apply_cached(
        &self,
        doc: &mut Value,
        atlas: &mut Atlas,
        cache: &mut Cache,
    ) -> Result<()> {
        if self.empty() && doc["atlas"].as_object().is_some_and(|v| !v.is_empty()) {
            return Ok(());
        }
        // Do not expose a partially installed pack if a sprite fails validation.
        let mut next = doc.clone();
        let remaining = AtomicU64::new(8 * 1024 * 1024);
        let textures = merge(&mut next, self, &remaining, cache)?;
        if let Some(updated) = sprites::overlay(
            &mut next,
            atlas,
            self,
            textures,
            &remaining,
            &mut cache.sprites,
        )? {
            *atlas = updated;
        }
        *doc = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The Starlark host enables serde_json's arbitrary_precision feature for
    // the workspace. JS parses 0.40 in a client model and emits 0.4. Compare
    // decimals as JS Numbers while retaining exact keys, integers and order
    // of array elements. Atlas bytes are checked separately below.
    fn matches_js(left: &Value, right: &Value) -> bool {
        match (left, right) {
            (Value::Object(a), Value::Object(b)) => {
                a.len() == b.len()
                    && a.iter()
                        .all(|(k, v)| b.get(k).is_some_and(|w| matches_js(v, w)))
            }
            (Value::Array(a), Value::Array(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(x, y)| matches_js(x, y))
            }
            (Value::Number(a), Value::Number(b)) if a.is_f64() && b.is_f64() => {
                a.as_f64().zip(b.as_f64()).is_some_and(|(x, y)| x == y)
            }
            _ => left == right,
        }
    }

    #[test]
    fn js_numbers_preserve_semantic_model_differences() -> Result<()> {
        let fixture = serde_json::from_str(r#"{"scale":[0.40]}"#)?;
        assert!(matches_js(&fixture, &json!({"scale":[0.4]})));
        assert!(!matches_js(&fixture, &json!({"scale":[0.40000001]})));
        assert!(!matches_js(&fixture, &json!({"scale":["0.4"]})));
        assert!(!matches_js(
            &json!(9007199254740992_u64),
            &json!(9007199254740993_u64)
        ));
        Ok(())
    }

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
            let dir = PathBuf::from("../results/fixtures").join(name);
            let expected: Value = serde_json::from_slice(&std::fs::read(dir.join("scene.json"))?)?;
            let image = Atlas::read(&dir.join("atlas.png"))?;
            let input = crate::source::Input {
                tower: name == "tower",
                jar: Some(PathBuf::from(&jar)),
                save: (name == "real").then(|| PathBuf::from(&save)),
                region: (name == "real").then(|| "../bench/surv.json".into()),
                region_inline: None,
                plan: None,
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
                ensure!(
                    matches_js(&doc[key], &expected[key]),
                    "{name} {key} differs"
                );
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
    fn fresh_pack_keeps_block_parts_without_entities() -> Result<()> {
        let mut doc = json!({
            "palette":[{"name":"minecraft:conduit"}], "atlas":{}, "blockEntities":[],
            "bundle":crate::resources::builtin()?,
            "blockInfo":{"minecraft:water":{"fluid":{"overlayTexture":"block/water_overlay"}}}
        });
        let refs = merge(
            &mut doc,
            &Sources::default(),
            &AtomicU64::new(0),
            &mut Cache::default(),
        )?;
        assert_eq!(
            refs,
            BTreeSet::from([
                "minecraft:entity/conduit/base".to_string(),
                "minecraft:entity/conduit/cage".to_string(),
                "minecraft:entity/conduit/closed_eye".to_string(),
                "minecraft:entity/conduit/open_eye".to_string(),
                "minecraft:block/water_overlay".to_string(),
            ])
        );
        assert_eq!(doc["bundle"]["models"].as_object().unwrap().len(), 3);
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
        let refs = merge(
            &mut doc,
            &Sources::default(),
            &budget,
            &mut Cache::default(),
        )?;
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
