//! Prepare data used by the Rust renderer from the same model registrations,
//! ordered block overrides and biome policies as the web renderer.
use crate::pack::Sources;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashMap},
    io::Cursor,
};
include!(concat!(env!("OUT_DIR"), "/models.rs"));

const OVERRIDES: &str = include_str!("../../data/block-overrides.json");
const BIOMES: &str = include_str!("../../data/biomes.json");
const GRASS: &str = "assets/minecraft/textures/colormap/grass.png";
const FOLIAGE: &str = "assets/minecraft/textures/colormap/foliage.png";

pub(crate) fn builtin() -> Result<Value> {
    let mut bundle = json!({"models":{},"blockstates":{},"renderers":{"entities":{},"blockEntities":{},"blocks":{}},"textureAnimations":{}});
    for &(path, body) in DEFAULTS {
        let (ns, path) = path
            .split_once('/')
            .context("expected namespaced default")?;
        let value: Value = serde_json::from_str(body)?;
        if path == "violet_map/renderers" {
            for k in ["entities", "blockEntities", "blocks"] {
                if let Some(entries) = value[k].as_object() {
                    bundle["renderers"][k]
                        .as_object_mut()
                        .unwrap()
                        .extend(entries.clone());
                }
            }
        } else if let Some(name) = path.strip_prefix("models/") {
            bundle["models"][format!("{ns}:{name}")] = value;
        }
    }
    Ok(bundle)
}

// The native path prepares a new bundle for each selection and palette
// extension. Copy only referenced static parts before applying pack overlays.
fn palette_bundle(builtin: &Value, palette: &Value) -> Value {
    let mut selected = json!({
        "blockstates":{}, "models":{}, "textureAnimations":{},
        "renderers":{"blocks":{}, "blockEntities":{}, "entities":{}}
    });
    let regs = &builtin["renderers"]["blocks"];
    for state in palette.as_array().into_iter().flatten() {
        let Some(name) = state["name"].as_str() else {
            continue;
        };
        let Some(parts) = regs[name].as_array() else {
            continue;
        };
        if !selected["renderers"]["blocks"][name].is_null() {
            continue;
        }
        selected["renderers"]["blocks"][name] = regs[name].clone();
        for id in parts.iter().filter_map(|part| part["model"].as_str()) {
            if selected["models"][id].is_null() {
                selected["models"][id] = builtin["models"][id].clone();
            }
        }
    }
    selected
}

// Only '*' is special in the project's ordered override patterns.
pub fn matches(pattern: &str, name: &str) -> bool {
    let mut parts = pattern.split('*');
    let Some(mut rest) = name.strip_prefix(parts.next().unwrap()) else {
        return false;
    };
    let mut parts = parts.peekable();
    if parts.peek().is_none() {
        return rest.is_empty();
    }
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            return rest.ends_with(part);
        }
        let Some((_, tail)) = rest.split_once(part) else {
            return false;
        };
        rest = tail;
    }
    true
}

pub(crate) fn block_defaults(name: &str) -> Option<&'static str> {
    crate::vanilla::BLOCKS.get(name).map(|b| b.defaults)
}

/// Resolve an omitted property with the same versioned registry as plan parsing.
pub fn default_property(block: &str, property: &str) -> Option<&'static str> {
    block_defaults(block.strip_prefix("minecraft:").unwrap_or(block))?
        .split(',')
        .filter_map(|pair| pair.split_once('='))
        .find_map(|(key, value)| (key == property).then_some(value))
}

pub fn fill_defaults(state: &mut Value) -> Result<()> {
    if let Some(props) = state["name"]
        .as_str()
        .and_then(|n| n.strip_prefix("minecraft:"))
        .and_then(block_defaults)
        .filter(|&props| props != "-")
    {
        let map = state["properties"]
            .as_object_mut()
            .context("expected a property map")?;
        for pair in props.split(',') {
            let (k, v) = pair.split_once('=').context("bad state default")?;
            map.entry(k).or_insert_with(|| Value::String(v.to_owned()));
        }
    }
    Ok(())
}

fn registry(doc: &mut Value) -> Result<()> {
    let palette = doc["palette"].as_array_mut().context("invalid palette")?;
    let mut used: BTreeSet<String> = palette
        .iter()
        .filter_map(|s| s["name"].as_str().map(str::to_owned))
        .collect();
    used.insert("minecraft:water".to_owned());
    let mut table = json!({});
    for id in &used {
        if let Some(b) = crate::vanilla::block(id) {
            table[id] = json!({"occludes":b.base.solid_render,"emit":b.base.emit,"filter":b.base.filter,
                "layer":b.layer,"tint":b.tint});
            if let Some(color) = b.tint.strip_prefix('#') {
                table[id]["tint"] = json!("none");
                table[id]["fixedTint"] = json!(u32::from_str_radix(color, 16)?);
            }
            if b.cull_same {
                table[id]["cullSameBlock"] = json!(true);
            }
        }
    }
    // New saves may omit all or some default state properties.
    for state in palette.iter_mut() {
        fill_defaults(state)?;
    }
    let patches: Value = serde_json::from_str(OVERRIDES)?;
    for (pattern, patch) in patches.as_object().context("missing overrides")? {
        if !pattern.contains('*') && used.contains(pattern) && table[pattern].is_null() {
            table[pattern] =
                json!({"occludes":false,"filter":0,"emit":0,"tint":"none","layer":"cutout"});
        }
        for (name, meta) in table.as_object_mut().unwrap() {
            if matches(pattern, name) {
                meta.as_object_mut()
                    .unwrap()
                    .extend(patch.as_object().context("bad override")?.clone());
            }
        }
    }
    // Waterlogged blocks can need water even without a standalone water cell.
    // Unconditionally packing both animated strips shifts UVs for dry scenes.
    if !palette.iter().any(|s| {
        let name = s["name"].as_str().unwrap_or_default();
        name == "minecraft:water"
            || crate::vanilla::holds_water(name, &s["properties"])
            || table[name]["waterlogged"] == true
    }) {
        used.remove("minecraft:water");
        table.as_object_mut().unwrap().remove("minecraft:water");
    }
    let mut unknown: Vec<_> = used.into_iter().filter(|id| table[id].is_null()).collect();
    unknown.sort_unstable();
    doc["unregisteredBlocks"] = json!(unknown);
    doc["blockInfo"] = table;
    Ok(())
}

fn colormap(bytes: Option<&Vec<u8>>) -> Result<Vec<u32>> {
    let Some(bytes) = bytes else {
        return Ok(vec![]);
    };
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info()?;
    ensure!(
        reader.info().size() == (256, 256),
        "expected 256x256 biome colormap"
    );
    let mut pixels = vec![0; reader.output_buffer_size().context("invalid colormap")?];
    let info = reader.next_frame(&mut pixels)?;
    Ok(pixels
        .chunks_exact(info.color_type.samples())
        .map(|p| match *p {
            [_, _, _, 0] | [_, 0] => 0x48b518,
            [r, g, b, ..] => u32::from_be_bytes([0, r, g, b]),
            [gray, ..] => u32::from_be_bytes([0, gray, gray, gray]),
            _ => unreachable!(),
        })
        .collect())
}
fn rgb(c: u32) -> [f64; 3] {
    [16, 8, 0].map(|n| ((c >> n) & 255) as f64 / 255.)
}
fn color(c: &Value) -> Option<u32> {
    c.as_u64()
        .map(|i| i as u32)
        .or_else(|| u32::from_str_radix(c.as_str()?.strip_prefix('#')?, 16).ok())
}
fn biome_path(id: &str) -> String {
    let (ns, name) = id.split_once(':').unwrap_or(("minecraft", id));
    format!("data/{ns}/worldgen/biome/{name}.json")
}
#[derive(Default)]
pub(crate) struct Cache {
    version: Value,
    builtin: Value,
    defs: Value,
    grass: Vec<u32>,
    foliage: Vec<u32>,
    colors: HashMap<String, Value>,
}

impl Cache {
    pub fn prepare(&mut self, doc: &mut Value, packs: &Sources) -> Result<()> {
        let cold = self.builtin.is_null();
        let mut keys = if cold {
            vec!["version.json".into(), GRASS.into(), FOLIAGE.into()]
        } else {
            Vec::new()
        };
        if self.colors.len() > 2048 {
            self.colors.clear();
        }
        for name in doc["biomeNames"]
            .as_array()
            .context("missing biome names")?
        {
            let name = name.as_str().context("invalid biome id")?;
            ensure!(
                name.len() <= 1024
                    && !name.contains("..")
                    && name.bytes().all(|c| c.is_ascii_lowercase()
                        || c.is_ascii_digit()
                        || b"_:/-.".contains(&c)),
                "invalid biome name"
            );
            if !self.colors.contains_key(name) {
                keys.push(biome_path(name));
            }
        }
        let files = packs.extras(&keys)?;
        if cold {
            self.version = serde_json::from_slice(
                files
                    .get("version.json")
                    .context("missing client version.json")?,
            )?;
            self.defs = serde_json::from_str(BIOMES)?;
            self.grass = colormap(files.get(GRASS))?;
            self.foliage = colormap(files.get(FOLIAGE))?;
            self.builtin = builtin()?;
        }
        doc["dataVersion"] = self.version["id"].clone();
        doc["clientDataVersion"] = self.version["world_version"].clone();
        registry(doc)?;
        doc["bundle"] = palette_bundle(&self.builtin, &doc["palette"]);
        doc["atlas"] = json!({});
        doc["textureHasAlpha"] = json!({});
        let defs = &self.defs;
        let mut biomes = Vec::new();
        for name in doc["biomeNames"].as_array().context("biome names")? {
            let name = name.as_str().context("biome name")?;
            if let Some(colors) = self.colors.get(name) {
                biomes.push(colors.clone());
                continue;
            }
            let client: Option<Value> = files
                .get(&biome_path(name))
                .map(|b| serde_json::from_slice(b))
                .transpose()?;
            let def = defs
                .get(name)
                .or(client.as_ref())
                .unwrap_or(&defs["default"]);
            let e = &def["effects"];
            let t = def["temperature"].as_f64().unwrap_or(0.8).clamp(0., 1.);
            let d = t * def["downfall"].as_f64().unwrap_or(0.4).clamp(0., 1.);
            let i = ((1. - t) * 255.) as usize + 256 * ((1. - d) * 255.) as usize;
            let mut grass = color(&e["grass_color"])
                .unwrap_or_else(|| self.grass.get(i).copied().unwrap_or(0x48b518));
            if e["grass_color_modifier"] == "swamp" {
                grass = 0x6a7039;
            }
            if e["grass_color_modifier"] == "dark_forest" {
                grass = ((grass & 0xfefefe) + 0x28340a) >> 1;
            }
            let foliage = color(&e["foliage_color"])
                .unwrap_or_else(|| self.foliage.get(i).copied().unwrap_or(0x48b518));
            let channel = |k: &str| {
                rgb(color(&e[k])
                    .or_else(|| color(&def["attributes"][format!("minecraft:visual/{k}")]))
                    .or_else(|| color(&defs["default"]["effects"][k]))
                    .unwrap_or(0))
            };
            let colors = json!({"grass":rgb(grass),"foliage":rgb(foliage),"water":channel("water_color"),"fog":channel("fog_color"),"sky":channel("sky_color")});
            self.colors.insert(name.to_owned(), colors.clone());
            biomes.push(colors);
        }
        doc["biomes"] = Value::Array(biomes);
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn palette_selects_static_skins_without_any_object_records() {
        let bundle = palette_bundle(
            &builtin().unwrap(),
            &json!([{"name":"minecraft:air"}, {"name":"minecraft:chest"}]),
        );
        assert_eq!(bundle["renderers"]["blocks"].as_object().unwrap().len(), 1);
        assert_eq!(bundle["models"].as_object().unwrap().len(), 3);
        assert!(bundle["models"]["minecraft:violet_map/block_entity/chest"]["quads"].is_array());
        assert!(bundle["models"]["minecraft:violet_map/block_entity/conduit"].is_null());
    }

    #[test]
    fn client_supplies_tints_and_same_block_culling() {
        let palette: Vec<_> = [
            "water_cauldron",
            "spruce_leaves",
            "brittle_ice",
            "poplar_stairs",
            "sea_lantern",
        ]
        .map(|name| json!({"name":format!("minecraft:{name}"),"properties":{}}))
        .into();
        let mut d = json!({"palette":palette});
        registry(&mut d).unwrap();
        let table = &d["blockInfo"];
        assert_eq!(table["minecraft:water_cauldron"]["tint"], "water");
        assert_eq!(table["minecraft:spruce_leaves"]["fixedTint"], 0x619961);
        assert_eq!(table["minecraft:brittle_ice"]["cullSameBlock"], true);
        assert_eq!(table["minecraft:sea_lantern"]["occludes"], true);
        assert_eq!(d["palette"][3]["properties"]["shape"], "straight");
        assert_eq!(d["palette"][3]["properties"]["waterlogged"], "false");
    }

    #[test]
    fn override_order_and_defaults() {
        assert!(matches("mod:*wood*_door", "mod:lightwood_x_door"));
        assert!(!matches("mod:*wood*_door", "mod:door_wood"));
        let mut d = json!({"palette":[{"name":"minecraft:oak_stairs","properties":{"facing":"east"}},{"name":"minecraft:glass","properties":{}},{"name":"minecraft:light_blue_stained_glass","properties":{}}]});
        registry(&mut d).unwrap();
        assert_eq!(d["palette"][0]["properties"]["facing"], "east");
        assert_eq!(d["palette"][0]["properties"]["half"], "bottom");
        assert_eq!(d["blockInfo"]["minecraft:glass"]["layer"], "cutout");
        assert_eq!(
            d["blockInfo"]["minecraft:light_blue_stained_glass"]["layer"],
            "translucent"
        );
        assert!(d["blockInfo"]["minecraft:water"].is_null());
        d["palette"][0]["properties"]["waterlogged"] = json!("true");
        registry(&mut d).unwrap();
        assert!(d["blockInfo"]["minecraft:water"]["fluid"].is_object());
        assert!(builtin().unwrap()["renderers"]["blocks"]["minecraft:chest"].is_array());
    }
}
