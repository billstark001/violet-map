//! Bake resource-pack block states and registered entity models. Face order,
//! winding and UV orientation are shared by native and browser meshes.
mod special;
pub(crate) use special::Conduit;

use glam::DVec3;
use serde_json::{Value, json};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

const DIRECTIONS: [&str; 6] = ["down", "up", "north", "south", "west", "east"];
const ROT_X: [usize; 6] = [3, 2, 0, 1, 4, 5];
const ROT_Y: [usize; 6] = [0, 1, 5, 4, 2, 3];
const MISSING: &str = "__missing__";

#[derive(Clone, Debug, PartialEq)]
pub struct Quad {
    pub positions: [[f32; 3]; 4],
    pub uvs: [[f32; 2]; 4],
    pub uv_scale: [f32; 2],
    pub texture: u32,
    pub face: usize,
    pub cull: Option<usize>,
    pub tint: i32,
    /// Color multiplier on faces that do not use a biome tint index.
    pub color: [u8; 3],
    pub shade_direction: Option<u8>,
    pub light_emission: u8,
    pub shade: bool,
    pub ao: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Variant {
    pub weight: u32,
    pub quads: Vec<Quad>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ModelKey {
    name: String,
    x: usize,
    y: usize,
    uvlock: bool,
}

fn normalize(id: &str) -> Cow<'_, str> {
    if id.contains(':') || id == MISSING {
        Cow::Borrowed(id)
    } else {
        Cow::Owned(format!("minecraft:{id}"))
    }
}

fn turns(angle: &Value) -> usize {
    ((angle.as_f64().unwrap_or(0.0) / 90.0) as i32 & 3) as usize
}

impl ModelKey {
    fn parse(variant: &Value) -> Option<Self> {
        Some(Self {
            name: normalize(variant["model"].as_str()?).into_owned(),
            x: turns(&variant["x"]),
            y: turns(&variant["y"]),
            uvlock: variant["uvlock"].as_bool().unwrap_or(false),
        })
    }

    fn rotate(&self, mut p: DVec3) -> DVec3 {
        for _ in 0..self.x {
            p = DVec3::new(p.x, p.z, 16.0 - p.y);
        }
        for _ in 0..self.y {
            p = DVec3::new(16.0 - p.z, p.y, p.x);
        }
        p
    }

    fn rotate_dir(&self, mut dir: usize) -> usize {
        for _ in 0..self.x {
            dir = ROT_X[dir];
        }
        for _ in 0..self.y {
            dir = ROT_Y[dir];
        }
        dir
    }
}

// Different block states and entity registrations can share the same geometry.
// Callers take an owned copy once per palette entry, outside the voxel loop.
type CachedVariant = (u32, Arc<[Quad]>);

// The shared template carries logical sprite names. Atlas IDs only have
// meaning within one selection and may even point to the missing texture.
pub(crate) struct Template {
    quads: Arc<[Quad]>,
    malformed: bool,
    // Bind one name per distinct sprite, even on models with many faces.
    sprites: HashMap<String, Vec<usize>>,
}
pub(crate) type Cache = crate::source::Entries<ModelKey, Template, { 16 * 1024 * 1024 }>;

pub struct Baker<'a> {
    bundle: &'a Value,
    textures: &'a HashMap<String, u32>,
    models: HashMap<ModelKey, Arc<[Quad]>>,
    states: HashMap<Value, Vec<CachedVariant>>,
    shared: Option<&'a mut Cache>,
    pub(crate) malformed: bool,
}

impl<'a> Baker<'a> {
    pub fn new(bundle: &'a Value, textures: &'a HashMap<String, u32>) -> Self {
        Self {
            bundle,
            textures,
            models: HashMap::new(),
            states: HashMap::new(),
            shared: None,
            malformed: false,
        }
    }

    pub(crate) fn with_cache(mut self, cache: &'a mut Cache) -> Self {
        self.shared = Some(cache);
        self
    }

    /// Return all weighted alternatives in source order. The mesher selects
    /// one per block using its world-coordinate seed.
    pub fn bake(&mut self, state: &Value) -> Vec<Variant> {
        let cached = match self.states.get(state) {
            Some(cached) => cached,
            None => {
                let mut variants = self.build(state);
                self.attach_parts(state, &mut variants, 0);
                self.states.entry(state.clone()).or_insert(variants)
            }
        };
        cached
            .iter()
            .map(|(weight, quads)| Variant {
                weight: *weight,
                quads: quads.to_vec(),
            })
            .collect()
    }

    pub fn model(&mut self, id: &str) -> Vec<Quad> {
        self.model_rotated(id, 0, 0, false)
    }

    /// Registered entity models use the same cache and Y, X argument order
    /// (in degrees) as ModelBaker.getModelQuads.
    pub fn model_rotated(&mut self, id: &str, y: i32, x: i32, uvlock: bool) -> Vec<Quad> {
        self.geometry(ModelKey {
            name: normalize(id).into_owned(),
            x: ((x / 90) & 3) as usize,
            y: ((y / 90) & 3) as usize,
            uvlock,
        })
        .to_vec()
    }

    fn geometry(&mut self, key: ModelKey) -> Arc<[Quad]> {
        if let Some(bound) = self.models.get(&key) {
            return bound.clone();
        }
        let missing = self.textures.get(MISSING).copied().unwrap_or(0);
        let index = |name: &str| self.textures.get(name).copied().unwrap_or(missing);
        let quads: Arc<[Quad]> = if let Some(shared) = &mut self.shared {
            if let Some(cached) = shared.items.get(&key) {
                shared.hits += 1;
                self.malformed |= cached.malformed;
                let mut bound = cached.quads.clone();
                for (sprite, faces) in &cached.sprites {
                    let texture = index(sprite);
                    if texture != bound[faces[0]].texture {
                        let quads = Arc::make_mut(&mut bound);
                        for &i in faces {
                            quads[i].texture = texture;
                        }
                    }
                }
                bound
            } else {
                shared.misses += 1;
                let model = flatten(&self.bundle["models"], &key.name);
                // The browser reports broken model coordinates as a mesh
                // error, without discarding the successfully decoded column.
                let malformed = model.elements.iter().any(|e| {
                    e["faces"].as_object().is_some_and(|f| !f.is_empty())
                        && (numbers::<3>(&e["from"]).is_none() || numbers::<3>(&e["to"]).is_none())
                });
                self.malformed |= malformed;
                let mut sprites = HashMap::<String, Vec<usize>>::new();
                let mut face = 0;
                let quads: Arc<[Quad]> = bake_elements(&model, &key, |name| {
                    if let Some(indices) = sprites.get_mut(name) {
                        indices.push(face);
                    } else {
                        sprites.insert(name.to_owned(), vec![face]);
                    }
                    face += 1;
                    index(name)
                })
                .into();
                let cost = key.name.len()
                    + std::mem::size_of_val(&*quads)
                    + sprites.capacity() * std::mem::size_of::<(String, Vec<usize>)>()
                    + sprites
                        .iter()
                        .map(|(name, indices)| {
                            name.len() + indices.capacity() * std::mem::size_of::<usize>()
                        })
                        .sum::<usize>();
                shared.insert(
                    key.clone(),
                    Template {
                        quads: quads.clone(),
                        malformed,
                        sprites,
                    },
                    cost,
                );
                quads
            }
        } else {
            let model = flatten(&self.bundle["models"], &key.name);
            bake_elements(&model, &key, index).into()
        };
        self.models.insert(key, quads.clone());
        quads
    }

    fn build(&mut self, state: &Value) -> Vec<CachedVariant> {
        let bundle = self.bundle;
        let name = state["name"].as_str().unwrap_or(MISSING);
        let bs = &bundle["blockstates"][name];
        let props = &state["properties"];
        if bs.is_null() {
            let missing = ModelKey {
                name: MISSING.into(),
                x: 0,
                y: 0,
                uvlock: false,
            };
            return vec![(1, self.geometry(missing))];
        }
        let mut quads = Vec::new();
        if let Some(variants) = bs["variants"].as_object() {
            // First matching key wins, including an explicit empty key.
            if let Some((_, value)) = variants.iter().find(|(key, _)| matches_key(key, props)) {
                return entries(value)
                    .iter()
                    .filter_map(|v| {
                        let key = ModelKey::parse(v)?;
                        let weight = (v["weight"].as_f64().unwrap_or(1.0) as u32).max(1);
                        Some((weight, self.geometry(key)))
                    })
                    .collect();
            }
        } else if let Some(parts) = bs["multipart"].as_array() {
            for part in parts {
                if !part.is_object()
                    || (!part["when"].is_null() && !matches_condition(&part["when"], props))
                {
                    continue;
                }
                // The viewer appends every valid apply entry in matching parts.
                for key in entries(&part["apply"]).iter().filter_map(ModelKey::parse) {
                    quads.extend_from_slice(&self.geometry(key));
                }
            }
        }
        vec![(1, quads.into())]
    }
}

fn entries(value: &Value) -> &[Value] {
    match value {
        Value::Array(values) => values,
        _ => std::slice::from_ref(value),
    }
}

fn matches_key(key: &str, props: &Value) -> bool {
    key.is_empty()
        || key.split(',').all(|pair| {
            pair.split_once('=')
                .is_some_and(|(k, v)| props[k].as_str() == Some(v))
        })
}

fn matches_condition(condition: &Value, props: &Value) -> bool {
    let Some(fields) = condition.as_object() else {
        return false;
    };
    if let Some(or) = fields.get("OR") {
        return or
            .as_array()
            .is_some_and(|v| v.iter().any(|c| matches_condition(c, props)));
    }
    if let Some(and) = fields.get("AND") {
        return and
            .as_array()
            .is_some_and(|v| v.iter().all(|c| matches_condition(c, props)));
    }
    fields.iter().all(|(key, value)| {
        let Some(actual) = props[key].as_str() else {
            return false;
        };
        match value.as_str() {
            Some(options) => options.split('|').any(|option| option == actual),
            // Multipart JSON also permits booleans and numbers as conditions.
            None => match value {
                Value::Bool(b) => actual == if *b { "true" } else { "false" },
                Value::Number(n) => n.to_string().as_str() == actual,
                _ => false,
            },
        }
    })
}

static MISSING_CUBE: LazyLock<Value> = LazyLock::new(|| {
    let mut faces = json!({});
    for dir in DIRECTIONS {
        faces[dir] = json!({ "texture": MISSING, "cullface": dir });
    }
    json!({"elements": [{"from": [0,0,0], "to": [16,16,16], "faces": faces}]})
});

struct Model<'a> {
    textures: HashMap<&'a str, &'a str>,
    elements: &'a [Value],
    ao: bool,
    uv_scale: [f32; 2],
}

fn numbers<const N: usize>(value: &Value) -> Option<[f64; N]> {
    let mut result = [0.0; N];
    for (i, n) in result.iter_mut().enumerate() {
        *n = value.get(i)?.as_f64()?;
    }
    Some(result)
}

fn flatten<'a>(models: &'a Value, name: &str) -> Model<'a> {
    let mut textures = HashMap::new();
    let mut elements = None;
    let mut ao = None;
    let mut uv_scale = None;
    let mut current = &models[name];
    if name == MISSING || (current.is_null() && !name.starts_with("minecraft:builtin/")) {
        current = &MISSING_CUBE;
    }
    // Walk child to parent. Inherit each field independently and bound cycles.
    for _ in 0..32 {
        if let Some(vars) = current["textures"].as_object() {
            for (key, v) in vars {
                let sprite = v.as_str().or_else(|| v["sprite"].as_str());
                if let Some(id) = sprite.filter(|id| !id.is_empty()) {
                    textures.entry(key.as_str()).or_insert(id);
                }
            }
        }
        elements = elements.or_else(|| current["elements"].as_array());
        ao = ao.or_else(|| current["ambientocclusion"].as_bool());
        uv_scale = uv_scale.or_else(|| {
            numbers::<2>(&current["texture_size"])
                .map(|size| size.map(|n| n as f32))
                .filter(|size| size.iter().all(|&n| n.is_finite() && n > 0.0))
        });
        let Some(parent) = current["parent"].as_str() else {
            break;
        };
        let id = normalize(parent);
        if id.starts_with("minecraft:builtin/") {
            break;
        }
        let Some(next) = models.get(id.as_ref()) else {
            break;
        };
        current = next;
    }
    Model {
        textures,
        elements: elements.map_or(&[], Vec::as_slice),
        ao: ao.unwrap_or(true),
        uv_scale: uv_scale.unwrap_or([16.0; 2]),
    }
}

fn resolve_texture<'a>(mut id: &'a str, vars: &HashMap<&str, &'a str>) -> Cow<'a, str> {
    for i in 0..16 {
        if let Some(var) = id.strip_prefix('#') {
            id = vars.get(var).copied().unwrap_or(MISSING);
        } else if i == 0 && vars.contains_key(id) {
            id = vars[id];
        } else {
            break;
        }
    }
    if id.starts_with('#') {
        return Cow::Borrowed(MISSING);
    }
    normalize(id)
}

fn direction(name: &str) -> Option<usize> {
    DIRECTIONS.iter().position(|d| *d == name)
}

fn corners(dir: usize, from: DVec3, to: DVec3) -> [DVec3; 4] {
    let [x, y, z] = from.to_array();
    let [u, v, w] = to.to_array();
    match dir {
        0 => [[x, y, w], [u, y, w], [u, y, z], [x, y, z]],
        1 => [[x, v, z], [u, v, z], [u, v, w], [x, v, w]],
        2 => [[u, v, z], [x, v, z], [x, y, z], [u, y, z]],
        3 => [[x, v, w], [u, v, w], [u, y, w], [x, y, w]],
        4 => [[x, v, z], [x, v, w], [x, y, w], [x, y, z]],
        5 => [[u, v, w], [u, v, z], [u, y, z], [u, y, w]],
        _ => unreachable!(),
    }
    .map(DVec3::from_array)
}

fn default_uv(dir: usize, from: DVec3, to: DVec3) -> [f64; 4] {
    let [x, y, z] = from.to_array();
    let [u, v, w] = to.to_array();
    match dir {
        0 => [x, 16.0 - w, u, 16.0 - z],
        1 => [x, z, u, w],
        2 => [16.0 - u, 16.0 - v, 16.0 - x, 16.0 - y],
        3 => [x, 16.0 - v, u, 16.0 - y],
        4 => [z, 16.0 - v, w, 16.0 - y],
        5 => [16.0 - w, 16.0 - v, 16.0 - z, 16.0 - y],
        _ => unreachable!(),
    }
}

fn uv_corners(rect: [f64; 4], steps: usize) -> [[f32; 2]; 4] {
    let [u, v, s, t] = rect.map(|n| n as f32);
    let mut uv = [[u, v], [s, v], [s, t], [u, t]];
    uv.rotate_left(steps);
    uv
}

fn locked_uv(verts: &[DVec3; 4], face: usize, steps: usize) -> [[f32; 2]; 4] {
    let from = verts.iter().copied().fold(verts[0], DVec3::min);
    let to = verts.iter().copied().fold(verts[0], DVec3::max);
    let canonical = corners(face, from, to);
    let uv = uv_corners(default_uv(face, from, to), steps);
    // The old winding may start at a different corner of the new face.
    // Matching by position keeps the short edge of a stair on its short UV axis.
    std::array::from_fn(|i| {
        let index = canonical
            .iter()
            .position(|&c| (verts[i] - c).abs().max_element() < 1e-4);
        uv[index.unwrap_or(i)]
    })
}

struct Rotation {
    origin: DVec3,
    axis: usize,
    sin: f64,
    cos: f64,
    scale: f64,
}

impl Rotation {
    fn parse(value: &Value) -> Option<Self> {
        let axis = match value["axis"].as_str()? {
            "x" => 0,
            "y" => 1,
            "z" => 2,
            _ => return None,
        };
        let angle = value["angle"].as_f64()? * std::f64::consts::PI / 180.0;
        let (sin, cos) = angle.sin_cos();
        let scale = if value["rescale"] == true && cos.abs() > 1e-6 {
            1.0 / cos.abs()
        } else {
            1.0
        };
        Some(Self {
            origin: DVec3::from_array(numbers(&value["origin"])?),
            axis,
            sin,
            cos,
            scale,
        })
    }

    fn apply(&self, vertex: DVec3) -> DVec3 {
        let a = (self.axis + 1) % 3;
        let b = (self.axis + 2) % 3;
        let p = vertex - self.origin;
        let mut q = p;
        q[a] = (p[a] * self.cos - p[b] * self.sin) * self.scale;
        q[b] = (p[a] * self.sin + p[b] * self.cos) * self.scale;
        q + self.origin
    }
}

fn normal_dir(v: &[DVec3; 4]) -> usize {
    let n = -(v[1] - v[0]).cross(v[3] - v[0]);
    let a = n.abs();
    if a.y >= a.x && a.y >= a.z {
        usize::from(n.y >= 0.0)
    } else if a.x >= a.z {
        4 + usize::from(n.x >= 0.0)
    } else {
        2 + usize::from(n.z >= 0.0)
    }
}

fn bake_elements(
    model: &Model<'_>,
    key: &ModelKey,
    mut index: impl FnMut(&str) -> u32,
) -> Vec<Quad> {
    let mut quads = Vec::new();
    for element in model.elements {
        let (Some(from), Some(to), Some(faces)) = (
            numbers(&element["from"]),
            numbers(&element["to"]),
            element["faces"].as_object(),
        ) else {
            continue;
        };
        let (from, to) = (DVec3::from_array(from), DVec3::from_array(to));
        let rotation = Rotation::parse(&element["rotation"]);
        let shade = element["shade"].as_bool().unwrap_or(true);
        for (name, face) in faces {
            let Some(dir) = direction(name) else { continue };
            if !face.is_object() {
                continue;
            }
            // Keep double precision through rotation, normal selection and UV locking.
            let verts = corners(dir, from, to)
                .map(|p| key.rotate(rotation.as_ref().map_or(p, |rot| rot.apply(p))));
            let baked_face = normal_dir(&verts);
            let steps = turns(&face["rotation"]);
            let uvs = if key.uvlock && (key.x != 0 || key.y != 0) {
                locked_uv(&verts, baked_face, steps)
            } else {
                let rect = numbers(&face["uv"]).unwrap_or_else(|| default_uv(dir, from, to));
                uv_corners(rect, steps)
            };
            quads.push(Quad {
                positions: verts.map(|p| (p / 16.0).as_vec3().to_array()),
                uvs,
                uv_scale: model.uv_scale,
                texture: index(&resolve_texture(
                    face["texture"].as_str().unwrap_or(MISSING),
                    &model.textures,
                )),
                face: baked_face,
                cull: face["cullface"]
                    .as_str()
                    .and_then(direction)
                    .map(|dir| key.rotate_dir(dir)),
                tint: face["tintindex"].as_i64().unwrap_or(-1) as i32,
                color: [255; 3],
                shade_direction: element["shade_direction_override"]
                    .as_str()
                    .and_then(direction)
                    .map(|d| d as u8),
                light_emission: element["light_emission"].as_u64().unwrap_or(0).min(15) as u8,
                shade,
                ao: model.ao,
            });
        }
    }
    quads
}

#[cfg(test)]
mod tests;
