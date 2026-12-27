//! The map owns the transferred arrays. Copy out each packed attribute once,
//! never exposing Wasm memory to a later grow() or a worker transfer.
use js_sys::{Array, Object, Reflect, Uint8Array, Uint16Array, Uint32Array};
use serde_json::Value;
use violet_core::{
    lod, mesher,
    scene::CardinalLighting,
    stream::Stream,
    world::{SectionMesh, Vertex},
};
use wasm_bindgen::prelude::*;

fn set(obj: &Object, name: &str, value: impl Into<JsValue>) {
    Reflect::set(obj, &name.into(), &value.into()).unwrap_throw();
}

// Triangle lists may use the full uint16 index range, including 0xffff.
fn short_indices(vertices: usize) -> bool {
    vertices <= u16::MAX as usize + 1
}

fn index_buffer(dst: &Object, vertices: usize, indices: &[u32]) {
    if short_indices(vertices) {
        let small: Vec<u16> = indices.iter().map(|&n| n as u16).collect();
        set(dst, "indices", Uint16Array::from(&small[..]));
    } else {
        set(dst, "indices", Uint32Array::from(indices));
    }
}

fn attributes(positions: &[u16], colors: &[u8], lights: &[u8]) -> Object {
    let obj = Object::new();
    set(&obj, "positions", Uint16Array::from(positions));
    set(&obj, "colors", Uint8Array::from(colors));
    set(&obj, "lights", Uint8Array::from(lights));
    obj
}

#[derive(Default)]
struct Sprite {
    rect: [f32; 4],
    animation: u16,
}

#[derive(Default)]
struct Layer {
    position: Vec<u16>,
    color: Vec<u8>,
    light: Vec<u8>,
    uv: Vec<u16>,
    rect: Vec<u16>,
    animation: Vec<u16>,
}
fn normalized(n: f32) -> u16 {
    (f64::from(n) * 65535. + 0.5) as u16
}

impl Layer {
    fn append(&mut self, v: &Vertex, sprite: &Sprite) {
        if sprite.animation != 0 && self.animation.is_empty() {
            self.animation.resize(self.position.len() / 3, 0);
        }
        if sprite.animation != 0 || !self.animation.is_empty() {
            self.animation.push(sprite.animation);
        }
        self.position.extend(v.position);
        self.color.extend_from_slice(&v.color[..3]);
        self.light.extend(v.light);
        if v.flags[0] != 0 {
            self.rect.extend(sprite.rect.map(normalized));
            self.uv.extend(v.uv.map(|x| x.round() as u16));
        } else {
            let [u, v0, u1, v1] = sprite.rect;
            self.uv.extend([
                normalized(u + v.uv[0] * (u1 - u)),
                normalized(v0 + v.uv[1] * (v1 - v0)),
            ]);
        }
    }
    fn finish(self, dst: &Object, name: &str) {
        if self.position.is_empty() {
            return;
        }
        let attrs = attributes(&self.position, &self.color, &self.light);
        set(&attrs, "uvs", Uint16Array::from(&self.uv[..]));
        if !self.rect.is_empty() {
            set(&attrs, "atlasRects", Uint16Array::from(&self.rect[..]));
        }
        if !self.animation.is_empty() {
            set(&attrs, "animations", Uint16Array::from(&self.animation[..]));
        }
        let n = self.position.len() / 3;
        let indices = (0..n as u32)
            .step_by(4)
            .flat_map(|b| [b, b + 2, b + 1, b, b + 3, b + 2]);
        if short_indices(n) {
            let packed: Vec<_> = indices.map(|i| i as u16).collect();
            set(&attrs, "indices", Uint16Array::from(&packed[..]));
        } else {
            let packed: Vec<_> = indices.collect();
            set(&attrs, "indices", Uint32Array::from(&packed[..]));
        }
        set(dst, name, attrs);
    }
}
fn layers(dst: &Object, mesh: &SectionMesh, sprites: &[Sprite], special: bool) -> bool {
    let mut opaque = Layer::default();
    let mut cutout = Layer::default();
    let mut tiled = Layer::default();
    let mut glass = Layer::default();
    for v in &mesh.opaque.vertices {
        let layer = if v.flags[0] != 0 {
            &mut tiled
        } else if v.flags[1] != 0 {
            &mut cutout
        } else {
            &mut opaque
        };
        layer.append(v, &sprites[usize::from(v.texture)]);
    }
    for v in &mesh.glass.vertices {
        glass.append(v, &sprites[usize::from(v.texture)]);
    }
    opaque.finish(dst, if special { "specialOpaque" } else { "opaque" });
    cutout.finish(dst, if special { "specialCutout" } else { "cutout" });
    tiled.finish(dst, "opaqueTiled");
    glass.finish(
        dst,
        if special {
            "specialTranslucent"
        } else {
            "translucent"
        },
    );
    !(mesh.opaque.vertices.is_empty() && mesh.glass.vertices.is_empty())
}

#[wasm_bindgen]
pub struct ColumnRenderer {
    stream: Stream,
    sprites: Vec<Sprite>,
    palette: lod::Palette,
}

fn error(e: anyhow::Error) -> JsError {
    JsError::new(&format!("{e:#}"))
}

#[wasm_bindgen]
impl ColumnRenderer {
    #[wasm_bindgen(constructor)]
    pub fn new(options: &str, grass: &[u8], foliage: &[u8]) -> Result<ColumnRenderer, JsError> {
        let init: Value = serde_json::from_str(options)?;
        let atlas = init["atlasIndex"]
            .as_object()
            .ok_or_else(|| JsError::new("missing atlasIndex"))?;
        if atlas.is_empty() && init["avgColors"].as_object().is_some_and(|c| !c.is_empty()) {
            return Err(JsError::new("missing atlas coordinates"));
        }
        let mut sprites = Vec::with_capacity(atlas.len() + 1);
        for (key, value) in atlas {
            sprites.push(Sprite {
                rect: ["u0", "v0", "u1", "v1"]
                    .map(|k| value[k].as_f64().unwrap_or_default() as f32),
                animation: init["textureAnimationIds"][key]
                    .as_u64()
                    .unwrap_or_default() as u16,
            });
        }
        if !atlas.contains_key("__missing__") {
            sprites.push(Sprite::default());
        }
        let palette = lod::Palette::new(&init);
        let stream = Stream::new(init, grass, foliage).map_err(error)?;
        Ok(Self {
            stream,
            sprites,
            palette,
        })
    }
    #[allow(clippy::too_many_arguments)] // scalar flags cross the JS boundary without allocation
    pub fn put(
        &mut self,
        key: &str,
        cx: i32,
        cz: i32,
        sky: bool,
        nether_cardinal: bool,
        chunk: &[u8],
        entities: &[u8],
        include_climate: Option<bool>,
    ) -> Result<String, JsError> {
        let cardinal = if nether_cardinal {
            CardinalLighting::Nether
        } else {
            CardinalLighting::Default
        };
        self.stream.report_climate = include_climate.unwrap_or(true);
        self.stream
            .put(key, [cx, cz], sky, cardinal, chunk, entities)
            .map(|v| v.to_string())
            .map_err(error)
    }
    pub fn drop_column(&mut self, key: &str) {
        self.stream.drop_column(key);
    }
    pub fn len(&self) -> usize {
        self.stream.len()
    }
    pub fn has(&self, key: &str) -> bool {
        self.stream.bounds(key).is_some()
    }

    #[wasm_bindgen(unchecked_return_type = "import('@violet-renderer/data/mesh').SectionMesh[]")]
    pub fn mesh(&mut self, key: &str) -> Result<Array, JsError> {
        let result = Array::new();
        let Some((cx, cz, low, high, _)) = self.stream.bounds(key) else {
            return Ok(result);
        };
        let Some(scene) = self.stream.prepare(key).map_err(error)? else {
            return Ok(result);
        };
        for sy in low..=high {
            if !scene.section_present(sy) {
                continue;
            }
            let layers_out = Object::new();
            let mut visibility = mesher::VISIBILITY_ALL;
            if scene.section_nonempty(sy) {
                let (terrain, objects) =
                    mesher::mesh_layers(scene, [cx * 16, sy * 16, cz * 16], true);
                visibility = terrain.visibility;
                let block = layers(&layers_out, &terrain, &self.sprites, false);
                let object = layers(&layers_out, &objects, &self.sprites, true);
                if !block && !object && visibility == 0 {
                    continue;
                }
            }
            let section = Object::new();
            set(&section, "sy", sy);
            set(&section, "visibility", visibility as f64);
            set(&section, "layers", layers_out);
            result.push(&section);
        }
        Ok(result)
    }

    #[wasm_bindgen(
        unchecked_return_type = "import('@violet-renderer/data/mesh').MeshBuffers | null"
    )]
    pub fn lod(&mut self, key: &str, step: usize) -> Result<JsValue, JsError> {
        if !matches!(step, 1 | 2 | 4 | 8) {
            return Err(JsError::new("invalid LOD step"));
        }
        let Some((cx, cz, _, _, sky)) = self.stream.bounds(key) else {
            return Ok(JsValue::NULL);
        };
        let Some(scene) = self.stream.prepare_lod(key).map_err(error)? else {
            return Ok(JsValue::NULL);
        };
        let Some(mesh) = lod::mesh(scene, cx, cz, step, sky, &mut self.palette) else {
            return Ok(JsValue::NULL);
        };
        let obj = attributes(&mesh.positions, &mesh.colors, &mesh.lights);
        index_buffer(&obj, mesh.positions.len() / 3, &mesh.indices);
        let bounds = Object::new();
        for (name, v) in [("min", mesh.min), ("max", mesh.max)] {
            set(
                &bounds,
                name,
                v.into_iter().map(JsValue::from).collect::<Array>(),
            );
        }
        set(&obj, "bounds", bounds);
        Ok(obj.into())
    }
}

#[test]
fn short_triangle_indices_cover_exactly_65536_vertices() {
    assert!(short_indices(65_535));
    assert!(short_indices(65_536));
    assert!(!short_indices(65_537));
}
