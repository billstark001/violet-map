//! Renderer registrations are resource data. Resolve properties once per
//! scene, then let the section mesher sample light at the instance position.
use crate::model::{Baker, Quad};
use crate::scene::{Instance, Layer, Scene, State};
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::{borrow::Cow, collections::HashMap};

struct Values<'a> {
    data: &'a Value,
    state: Option<&'a State>,
}

fn text(value: &Value) -> Cow<'_, str> {
    match value {
        Value::Null => "".into(),
        Value::String(s) => s.as_str().into(),
        Value::Bool(b) => b.to_string().into(),
        Value::Number(n) => n
            .as_f64()
            .map_or_else(|| n.to_string(), |v| v.to_string())
            .into(),
        Value::Array(a) => a.iter().map(text).collect::<Vec<_>>().join(",").into(),
        Value::Object(_) => "[object Object]".into(),
    }
}

impl Values<'_> {
    fn get(&self, key: &str) -> Cow<'_, str> {
        // As in meshWorker.ts, block properties take precedence over NBT.
        if let Some(state) = self.state {
            if key == "block" {
                return state.name.as_str().into();
            }
            if let Some(value) = state.properties.get(key) {
                return text(value);
            }
        }
        text(&self.data[key])
    }

    fn matches(&self, key: &str) -> bool {
        key.is_empty()
            || key.split(',').all(|term| {
                let Some((name, expected)) = term.split_once('=') else {
                    return false;
                };
                let actual = self.get(name);
                !name.is_empty() && expected.split('|').any(|v| v == actual)
            })
    }
}

// First match wins. Keep the variant as a shallow overlay so unchanged fields
// refer to the original registration without cloning large definition maps.
struct Rule<'a> {
    base: &'a Value,
    patch: Option<&'a Value>,
}

impl<'a> Rule<'a> {
    fn select(base: &'a Value, values: &Values<'_>) -> Self {
        let patch = base["variants"].as_object().and_then(|variants| {
            variants
                .iter()
                .find(|(k, _)| values.matches(k))
                .map(|(_, v)| v)
        });
        Self { base, patch }
    }

    fn get(&self, key: &str) -> &Value {
        self.patch
            .and_then(|v| v.get(key))
            .unwrap_or(&self.base[key])
    }

    fn rotation(&self, values: &Values<'_>, yaw: Option<f64>) -> f64 {
        if self.get("useEntityYaw") == true
            && let Some(yaw) = yaw.filter(|y| y.is_finite())
        {
            // JS Math.round takes negative half ties toward positive infinity.
            return (yaw / 90. + 0.5).floor() * 90.;
        }
        let rotation = self.get("rotationY");
        if let Some(degrees) = rotation.as_f64() {
            return degrees;
        }
        let Some(key) = rotation["property"].as_str() else {
            return 0.;
        };
        rotation["values"][values.get(key).as_ref()]
            .as_f64()
            .unwrap_or(0.)
    }

    fn texture(&self, block: Option<&str>, ids: &HashMap<String, u32>) -> Option<u32> {
        let texture = block
            .and_then(|name| self.get("textureByBlock").get(name))
            .filter(|v| !v.is_null())
            .unwrap_or_else(|| self.get("texture"));
        let name = texture.as_str().filter(|name| !name.is_empty())?;
        Some(
            ids.get(name)
                .or_else(|| ids.get("__missing__"))
                .copied()
                .unwrap_or(0),
        )
    }
}

fn vector(value: &Value, default: [f64; 3]) -> Result<[f64; 3]> {
    if value.is_null() {
        return Ok(default);
    }
    let v: [f64; 3] = serde_json::from_value(value.clone())?;
    ensure!(
        v.iter().all(|n| n.is_finite()),
        "non-finite instance transform"
    );
    Ok(v)
}

fn rotate_face(face: usize, sin: f64, cos: f64) -> usize {
    let (x, z) = match face {
        2 => (0., -1.),
        3 => (0., 1.),
        4 => (-1., 0.),
        5 => (1., 0.),
        _ => return face,
    };
    let rx = x * cos - z * sin;
    let rz = x * sin + z * cos;
    if rx.abs() >= rz.abs() {
        4 + usize::from(rx >= 0.)
    } else {
        2 + usize::from(rz >= 0.)
    }
}

fn transform(
    quads: &mut [Quad],
    degrees: f64,
    scale: [f64; 3],
    offset: [f64; 3],
    texture: Option<u32>,
) {
    let (sin, cos) = degrees.to_radians().sin_cos();
    for q in quads {
        for p in &mut q.positions {
            let (x, z) = (f64::from(p[0]) - 0.5, f64::from(p[2]) - 0.5);
            *p = [
                ((0.5 + x * cos - z * sin) * scale[0] + offset[0]) as f32,
                (f64::from(p[1]) * scale[1] + offset[1]) as f32,
                ((0.5 + x * sin + z * cos) * scale[2] + offset[2]) as f32,
            ];
        }
        q.texture = texture.unwrap_or(q.texture);
        q.face = rotate_face(q.face, sin, cos);
        q.cull = None;
    }
}

pub fn resolve(
    scene: &Scene,
    doc: &Value,
    ids: &HashMap<String, u32>,
    baker: &mut Baker<'_>,
) -> Result<Vec<Instance>> {
    resolve_objects(
        scene,
        &doc["bundle"]["renderers"],
        doc["blockEntities"].as_array().map_or(&[], Vec::as_slice),
        doc["entities"].as_array().map_or(&[], Vec::as_slice),
        ids,
        baker,
    )
}

pub(crate) fn resolve_objects(
    scene: &Scene,
    renderers: &Value,
    block_entities: &[Value],
    entities: &[Value],
    ids: &HashMap<String, u32>,
    baker: &mut Baker<'_>,
) -> Result<Vec<Instance>> {
    let mut out = Vec::new();
    for (kind, is_block) in [("blockEntities", true), ("entities", false)] {
        let Some(definitions) = renderers[kind].as_object() else {
            continue;
        };
        let objects = if is_block { block_entities } else { entities };
        for (i, object) in objects.iter().enumerate() {
            let Some(base) = object["id"].as_str().and_then(|id| definitions.get(id)) else {
                continue;
            };
            if base["model"].as_str().is_none_or(str::is_empty) {
                continue;
            }
            let position: [f32; 3] = serde_json::from_value(object["position"].clone())
                .with_context(|| format!("invalid {kind}[{i}] position"))?;
            ensure!(
                position.iter().all(|v| v.is_finite()),
                "non-finite {kind}[{i}] position"
            );
            let cell = position.map(|v| v.floor() as i32);
            // A streaming column can have a registered model above or below
            // the terrain's section range. Such a model still needs a mesh.
            let outside = scene.index(cell).is_none();
            if outside
                && (scene.stream_sections.is_none()
                    || cell[0].div_euclid(16) != scene.origin[0].div_euclid(16)
                    || cell[2].div_euclid(16) != scene.origin[2].div_euclid(16)
                    || i8::try_from(cell[1].div_euclid(16)).is_err())
            {
                continue;
            }
            let block = is_block.then(|| scene.block(cell));
            let state = block.map(|index| &scene.states[index]);
            let values = Values {
                data: &object["data"],
                state,
            };
            let rule = Rule::select(base, &values);
            let Some(model) = rule.get("model").as_str().filter(|s| !s.is_empty()) else {
                continue;
            };
            // 26.3 packs draw signs as ordinary block models. Overlaying the
            // old wooden board also samples a now-absent entity texture.
            // Detect geometry, not the save version: older packs only supply
            // particle sprites, and custom entity registrations still apply.
            if (model.starts_with("minecraft:violet_map/block_entity/sign_")
                || model.starts_with("minecraft:violet_map/block_entity/hanging_sign_"))
                && state.is_some_and(|s| {
                    let missing = ids.get("__missing__").copied();
                    s.variants
                        .iter()
                        .any(|v| v.quads.iter().any(|q| Some(q.texture) != missing))
                })
            {
                continue;
            }
            let yaw = if is_block {
                None
            } else {
                object["yaw"].as_f64()
            };
            let mut quads = baker.model(model);
            transform(
                &mut quads,
                rule.rotation(&values, yaw),
                vector(rule.get("scale"), [1.; 3])?,
                vector(rule.get("offset"), [0.; 3])?,
                rule.texture(state.map(|s| s.name.as_str()), ids),
            );
            out.push(Instance {
                position,
                block,
                quads,
                layer: Layer::of(rule.get("layer"), Layer::Opaque),
            });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sign_boards_are_drawn_once_with_both_pack_layouts() {
        use crate::{atlas::Atlas, light::Lighting};
        let mut doc = json!({
            "origin":[0,0,0], "size":[16,16,16],
            "camera":{"eye":[1,1,1], "target":[0,0,0]},
            "biomes":[{"grass":[1,1,1],"foliage":[1,1,1],"water":[1,1,1]}],
            "palette":[{"name":"minecraft:air"},{"name":"minecraft:birch_sign","properties":{"rotation":"4"}}],
            "blockEntities":[{"id":"minecraft:sign","position":[0,0,0]}],
            "atlas":{
                "__missing__":{"u0":0,"v0":0,"u1":0.5,"v1":1},
                "minecraft:block/birch_sign":{"u0":0.5,"v0":0,"u1":1,"v1":1}
            },
            "bundle":{
                "blockstates":{"minecraft:birch_sign":{"variants":{"rotation=4":{"model":"test:board"}}}},
                "models":{"test:board":{"textures":{"particle":"minecraft:block/birch_planks"}}}
            }
        });
        doc["bundle"]["renderers"] = serde_json::from_str(include_str!(
            "../../data/assets/minecraft/violet_map/renderers.json"
        ))
        .unwrap();
        let mut cells = vec![0; 4096 * 4];
        cells[0] = 1;
        let build = |doc: &Value| {
            let atlas = Atlas {
                width: 2,
                height: 1,
                pixels: vec![255; 8],
                table: vec![],
            };
            Scene::build(doc, &cells, atlas, Lighting::Stored).unwrap()
        };
        assert_eq!(build(&doc).instances.len(), 1);
        doc["bundle"]["models"]["test:board"]["elements"] = json!([{
            "from":[0,8,7],"to":[16,16,9],
            "faces":{"south":{"texture":"minecraft:block/birch_sign"}}
        }]);
        let scene = build(&doc);
        assert_eq!(scene.states[1].variants[0].quads[0].texture, 1);
        assert!(scene.instances.is_empty());
        doc["bundle"]["renderers"]["blockEntities"]["minecraft:sign"]["model"] =
            json!("test:overlay");
        assert_eq!(build(&doc).instances.len(), 1);
    }

    #[test]
    fn first_variant_overrides_only_its_fields() {
        let data = json!({"facing":"east","open":true,"pattern":2});
        let values = Values {
            data: &data,
            state: None,
        };
        let base = json!({
            "model":"test:base","texture":"test:default","rotationY":{"property":"facing","values":{"east":90}},
            "variants":{
                "facing=north|east,open=true,pattern=2":{"model":"test:open"},
                "open=true":{"model":"test:unused"}
            }
        });
        let rule = Rule::select(&base, &values);
        assert_eq!(rule.get("model"), "test:open");
        assert_eq!(rule.rotation(&values, None), 90.);
        assert_eq!(rule.get("texture"), "test:default");
    }

    #[test]
    fn yaw_is_snapped_but_registered_rotation_can_be_fractional() {
        let data = json!({});
        let values = Values {
            data: &data,
            state: None,
        };
        let base =
            json!({"useEntityYaw":true,"rotationY":22.5,"textureByBlock":{"test:a":"test:b"}});
        let rule = Rule::select(&base, &values);
        assert_eq!(rule.rotation(&values, Some(-45.)), 0.);
        assert_eq!(rule.rotation(&values, Some(135.)), 180.);
        assert_eq!(rule.rotation(&values, None), 22.5);
        let ids = HashMap::from([("test:b".to_owned(), 7)]);
        assert_eq!(rule.texture(Some("test:a"), &ids), Some(7));
        let mut q = Quad {
            positions: [[1., 0.5, 0.]; 4],
            uvs: [[0.; 2]; 4],
            uv_scale: [16.; 2],
            face: 2,
            cull: Some(2),
            texture: 0,
            tint: -1,
            color: [255; 3],
            shade_direction: None,
            light_emission: 0,
            shade: true,
            ao: true,
        };
        transform(
            std::slice::from_mut(&mut q),
            90.,
            [2., 1., 1.],
            [0., 0.5, 0.],
            Some(7),
        );
        assert_eq!(q.face, 5);
        assert_eq!(q.cull, None);
        assert_eq!(q.texture, 7);
        assert_eq!(q.positions[0], [2., 1., 1.]);
    }
}
