//! Static glTF 2.0. Decode the binary attribute streams once per mesh, then
//! instance them at each node transform in the selected scene. Browser policy
//! checks embedded-only media before decoding any images.
use super::*;
use anyhow::{anyhow, bail};
use std::collections::HashSet;

use crate::glb::{Model, index, optional, transform};

impl Model<'_> {
    fn mesh(
        &self,
        device: &Device,
        p: &Value,
        mut material: Material,
        bytes: &mut u64,
    ) -> Result<Part> {
        let attrs = &p["attributes"];
        let (_, count) = self.accessor(&attrs["POSITION"])?;
        let n = if p["indices"].is_null() {
            count
        } else {
            self.accessor(&p["indices"])?.1
        };
        let mode = optional(&p["mode"], 4)?;
        let triangles = matches!(mode, 4..=6);
        let max_len = if mode == 4 {
            n as u64
        } else if triangles {
            n as u64 * 3
        } else {
            n as u64 * 6
        };
        let max_vertices = if triangles {
            count as u64
        } else {
            (n as u64 * 4).max(count as u64)
        };
        // The third and fourth UV sets are uncommon. Keep them in a side
        // stream only when referenced, without inflating ordinary vertices.
        let extended = triangles
            && (material.params.uv.iter().any(|&n| n >= 2.) || material.params.other[0] >= 2.);
        let stride = size_of::<Vertex>() as u64 + if extended { 16 } else { 0 };
        ensure!(
            *bytes + max_vertices * stride + max_len * 4 <= BUDGET,
            "GLB exceeds overlay media budget"
        );
        let mut vertices = vec![Vertex::at([0.; 3]); count];
        let mut extra = if extended {
            vec![[0f32; 4]; count]
        } else {
            Vec::new()
        };
        if extended {
            for (key, offset) in [("TEXCOORD_2", 0), ("TEXCOORD_3", 2)] {
                if !attrs[key].is_null() {
                    self.attribute(&attrs[key], count, |i, v, _| {
                        extra[i][offset..offset + 2].copy_from_slice(&v[..2]);
                        Ok(())
                    })?;
                }
            }
        }
        for key in [
            "POSITION",
            "NORMAL",
            "TANGENT",
            "COLOR_0",
            "TEXCOORD_0",
            "TEXCOORD_1",
        ] {
            if attrs[key].is_null() {
                continue;
            }
            self.attribute(&attrs[key], count, |i, v, len| {
                let vertex = &mut vertices[i];
                match key {
                    "POSITION" => vertex.pos = [v[0], v[1], v[2]],
                    "NORMAL" => vertex.normal = [v[0], v[1], v[2]],
                    "TANGENT" => vertex.tangent = v,
                    "COLOR_0" => {
                        vertex.color = [v[0], v[1], v[2], if len == 4 { v[3] } else { 1. }]
                    }
                    "TEXCOORD_0" => vertex.uv = [v[0], v[1]],
                    _ => vertex.uv1 = [v[0], v[1]],
                }
                Ok(())
            })?;
        }
        let mut ids: Vec<u32> = (0..n as u32).collect();
        if !p["indices"].is_null() {
            self.attribute(&p["indices"], n, |i, v, len| {
                ensure!(
                    len == 1 && v[0] >= 0. && (v[0] as usize) < count,
                    "invalid GLB vertex index"
                );
                ids[i] = v[0] as u32;
                Ok(())
            })?;
        }
        let mut indices = match mode {
            4 => ids,
            5 | 6 => {
                let mut out = Vec::with_capacity(max_len as usize);
                for i in 2..ids.len() {
                    let mut tri = [ids[if mode == 6 { 0 } else { i - 2 }], ids[i - 1], ids[i]];
                    if mode == 5 && i % 2 == 1 {
                        tri.swap(0, 1)
                    }
                    out.extend(tri);
                }
                out
            }
            0..=3 => {
                // Preserve points and line lists/strips/loops using the same
                // one-CSS-pixel expansion as overlay curves.
                let old = std::mem::take(&mut vertices);
                let mut out = Vec::new();
                for i in 0..ids.len() {
                    if mode == 1 && i % 2 == 1 || (mode == 1 || mode == 3) && i + 1 == ids.len() {
                        continue;
                    }
                    let a = old[ids[i] as usize];
                    let b = old[ids[if mode == 0 { i } else { (i + 1) % ids.len() }] as usize];
                    let start = vertices.len() as u32;
                    for uv in [[0., -1.], [0., 1.], [1., 1.], [1., -1.]] {
                        let color = if uv[0] == 0. { a.color } else { b.color };
                        vertices.push(Vertex {
                            normal: b.pos,
                            uv,
                            color,
                            ..a
                        });
                    }
                    out.extend([start, start + 1, start + 2, start, start + 2, start + 3]);
                }
                material.params.mode[0] = -1.;
                out
            }
            _ => bail!("invalid GLB primitive mode"),
        };
        if triangles && attrs["NORMAL"].is_null() {
            // glTF specifies flat shading if normals are absent. Indexed
            // faces may share a position but each needs its own face normal.
            if !p["indices"].is_null() || mode != 4 {
                ensure!(
                    *bytes + indices.len() as u64 * (stride + 4) <= BUDGET,
                    "flat GLB exceeds overlay media budget"
                );
                vertices = indices.iter().map(|&i| vertices[i as usize]).collect();
                if extended {
                    extra = indices.iter().map(|&i| extra[i as usize]).collect();
                }
                for (i, id) in indices.iter_mut().enumerate() {
                    *id = i as u32;
                }
            }
            for triangle in vertices.as_chunks_mut::<3>().0 {
                let [a, b, c] = triangle.map(|v| Vec3::from(v.pos));
                let normal = (b - a).cross(c - a).normalize_or_zero().to_array();
                for v in triangle {
                    v.normal = normal;
                }
            }
        }
        let mut geometry = Geometry::new(device, &vertices, &indices)?;
        if extended {
            geometry.extra_uv = Some(device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some("GLB TEXCOORD_2/3"),
                contents: cast_slice(&extra),
                usage: BufferUsages::STORAGE,
            }));
            *bytes += extra.len() as u64 * 16;
        }
        *bytes += geometry.vertex.size() + geometry.index.size();
        Ok(Part {
            geometry: Rc::new(geometry),
            transform: Mat4::IDENTITY,
            material,
        })
    }

    fn material(&self, device: &Device, id: &Value, images: &[TextureView]) -> Result<Material> {
        let source = if id.is_null() {
            &Value::Null
        } else {
            &self.doc["materials"][index(id)?]
        };
        let pbr = &source["pbrMetallicRoughness"];
        let mut m = Material::solid(field(&pbr["baseColorFactor"], [1.; 4])?);
        m.params.mode[3] = if source["doubleSided"] == true {
            0.
        } else {
            1.
        };
        let number = |v: &Value, default: f32| v.as_f64().map_or(default, |n| n as f32);
        m.params.pbr = [
            match source["alphaMode"].as_str() {
                Some("BLEND") => -1.,
                Some("MASK") => number(&source["alphaCutoff"], 0.5),
                _ => 0.,
            },
            number(&pbr["metallicFactor"], if id.is_null() { 0. } else { 1. }),
            number(&pbr["roughnessFactor"], 1.),
            number(&source["normalTexture"]["scale"], 1.),
        ];
        let [r, g, b] = field(&source["emissiveFactor"], [0.; 3])?;
        m.params.emission = [r, g, b, number(&source["occlusionTexture"]["strength"], 1.)];
        for (i, info) in [
            &pbr["baseColorTexture"],
            &pbr["metallicRoughnessTexture"],
            &source["normalTexture"],
            &source["occlusionTexture"],
            &source["emissiveTexture"],
        ]
        .into_iter()
        .enumerate()
        {
            if info.is_null() {
                continue;
            }
            let uv = optional(&info["texCoord"], 0)? as f32;
            if i < 4 {
                m.params.uv[i] = uv
            } else {
                m.params.other[0] = uv
            }
            let tex = &self.doc["textures"][index(&info["index"])?];
            let view = images
                .get(index(&tex["source"])?)
                .context("missing GLB image")?;
            let sampler = if tex["sampler"].is_null() {
                &Value::Null
            } else {
                &self.doc["samplers"][index(&tex["sampler"])?]
            };
            let wrap = |v: &Value| match v.as_u64() {
                Some(33071) => AddressMode::ClampToEdge,
                Some(33648) => AddressMode::MirrorRepeat,
                _ => AddressMode::Repeat,
            };
            let min = optional(&sampler["minFilter"], 9987)?;
            let sampler = device.create_sampler(&SamplerDescriptor {
                address_mode_u: wrap(&sampler["wrapS"]),
                address_mode_v: wrap(&sampler["wrapT"]),
                mag_filter: if sampler["magFilter"] == 9728 {
                    FilterMode::Nearest
                } else {
                    FilterMode::Linear
                },
                min_filter: if matches!(min, 9728 | 9984 | 9986) {
                    FilterMode::Nearest
                } else {
                    FilterMode::Linear
                },
                mipmap_filter: if matches!(min, 9984 | 9985) {
                    MipmapFilterMode::Nearest
                } else {
                    MipmapFilterMode::Linear
                },
                lod_max_clamp: if matches!(min, 9728 | 9729) { 0. } else { 32. },
                ..Default::default()
            });
            m.maps[i] = Some((view.clone(), sampler));
        }
        Ok(m)
    }
}

pub(super) fn load(
    device: &Device,
    bytes: &[u8],
    images: &[TextureView],
    allocated: &mut u64,
) -> Result<Vec<Part>> {
    let model = Model::parse(bytes)?;
    let doc = &model.doc;
    let scene = &doc["scenes"][optional(&doc["scene"], 0)?];
    let mut pending = Vec::new();
    for id in scene["nodes"]
        .as_array()
        .context("missing GLB scene")?
        .iter()
        .rev()
    {
        pending.push((index(id)?, Mat4::IDENTITY));
    }
    let mut parts = Vec::new();
    let mut meshes: HashMap<usize, Vec<Part>> = HashMap::new();
    let mut seen = HashSet::new();
    while let Some((id, parent)) = pending.pop() {
        ensure!(seen.insert(id), "GLB node graph is not a tree");
        let node = &doc["nodes"][id];
        let transform = parent * transform(node)?;
        ensure!(transform.is_finite(), "invalid GLB transform");
        if !node["mesh"].is_null() {
            let mesh = index(&node["mesh"])?;
            if let std::collections::hash_map::Entry::Vacant(e) = meshes.entry(mesh) {
                let mut built = Vec::new();
                for primitive in doc["meshes"][mesh]["primitives"]
                    .as_array()
                    .ok_or_else(|| anyhow!("missing GLB mesh"))?
                {
                    built.push(model.mesh(
                        device,
                        primitive,
                        model.material(device, &primitive["material"], images)?,
                        allocated,
                    )?);
                }
                e.insert(built);
            }
            for p in &meshes[&mesh] {
                ensure!(
                    parts.len() < BUDGET as usize / size_of::<Part>(),
                    "GLB instance budget exceeded"
                );
                parts.push(Part {
                    geometry: Rc::clone(&p.geometry),
                    transform,
                    material: p.material.clone(),
                });
            }
        }
        if let Some(children) = node["children"].as_array() {
            for child in children.iter().rev() {
                pending.push((index(child)?, transform))
            }
        }
    }
    ensure!(!parts.is_empty(), "GLB scene is empty");
    Ok(parts)
}
