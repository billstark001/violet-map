//! Overlay resources belong to the map's device. A media version owns immutable
//! geometry and images. Placements only allocate transforms and bind groups.
mod glb;
mod mask;

use crate::{Phase, glb::field, map};
use anyhow::{Context, Result, ensure};
use bytemuck::{Pod, Zeroable, bytes_of, cast_slice};
use glam::{EulerRot, Mat4, Quat, Vec3};
use serde_json::Value;
use std::{
    cell::OnceCell,
    collections::{BTreeMap, HashMap},
    rc::Rc,
};
use wgpu::{util::DeviceExt, *};

const BUDGET: u64 = 128 * 1024 * 1024;

pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vertex {
    pos: [f32; 3],
    normal: [f32; 3],
    uv: [f32; 2],
    color: [f32; 4],
    uv1: [f32; 2],
    tangent: [f32; 4],
}

impl Vertex {
    fn at(pos: [f32; 3]) -> Self {
        Self {
            pos,
            color: [1.; 4],
            ..Self::zeroed()
        }
    }
}

struct Geometry {
    vertex: Buffer,
    index: Buffer,
    extra_uv: Option<Buffer>,
    count: u32,
}
impl Geometry {
    fn new(device: &Device, vertices: &[Vertex], indices: &[u32]) -> Result<Self> {
        ensure!(
            !vertices.is_empty()
                && !indices.is_empty()
                && indices.iter().all(|&i| (i as usize) < vertices.len()),
            "invalid overlay geometry"
        );
        let make = |contents, usage| {
            device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some("overlay geometry"),
                contents,
                usage,
            })
        };
        Ok(Self {
            vertex: make(cast_slice(vertices), BufferUsages::VERTEX),
            index: make(cast_slice(indices), BufferUsages::INDEX),
            extra_uv: None,
            count: indices.len() as u32,
        })
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Params {
    model: [[f32; 4]; 4],
    normal: [[f32; 4]; 4],
    color: [f32; 4],
    // Signed curve width (negative for CSS pixels), lit, billboard, single-sided.
    mode: [f32; 4],
    // alpha cutoff (-1 for blending), metallic, roughness, normal map scale.
    pbr: [f32; 4],
    // emissive RGB and ambient occlusion strength
    emission: [f32; 4],
    // -1 missing, otherwise texture coordinate set.
    uv: [f32; 4],
    other: [f32; 4],
}

impl Default for Params {
    fn default() -> Self {
        Self {
            color: [1.; 4],
            pbr: [-1., 0., 1., 1.],
            uv: [-1.; 4],
            other: [-1., 0., 0., 0.],
            ..Self::zeroed()
        }
    }
}

#[derive(Clone)]
struct Material {
    params: Params,
    maps: [Option<(TextureView, Sampler)>; 5],
}

impl Material {
    fn solid(color: [f32; 4]) -> Self {
        Self {
            params: Params {
                color,
                ..Default::default()
            },
            maps: Default::default(),
        }
    }
}

struct Part {
    geometry: Rc<Geometry>,
    transform: Mat4,
    material: Material,
}

struct Asset {
    parts: Vec<Part>,
    images: usize,
    geometries: usize,
}

#[derive(Clone, Copy, PartialEq)]
enum Layer {
    Opaque,
    Transparent,
    Foreground,
}
struct Draw {
    geometry: Rc<Geometry>,
    bind: BindGroup,
    layer: Layer,
}

struct Object {
    parts: Vec<Draw>,
    owns_geometry: bool,
    fill: Option<mask::Polygon>,
}

struct Pipelines {
    opaque: RenderPipeline,
    bounds: RenderPipeline,
    bins: RenderPipeline,
    color: RenderPipeline,
    foreground: RenderPipeline,
}

pub struct Overlays {
    device: Device,
    queue: Queue,
    layout: BindGroupLayout,
    shared: BindGroupLayout,
    format: TextureFormat,
    atomic: bool,
    textures: Rc<map::Textures>,
    pipelines: OnceCell<Pipelines>,
    frame: Buffer,
    empty_uv: Buffer,
    white: TextureView,
    sampler: Sampler,
    mask: mask::Mask,
    next: u32,
    enabled: bool,
    top: bool,
    assets: HashMap<u32, Asset>,
    objects: BTreeMap<(u32, u32), Object>,
    orders: HashMap<u32, u32>,
}

fn color(style: &Value) -> Result<[f32; 4]> {
    let text = style["color"].as_str().context("invalid overlay color")?;
    ensure!(
        text.len() == 7 && text.starts_with('#'),
        "invalid overlay color"
    );
    let rgb = u32::from_str_radix(&text[1..], 16)?;
    Ok([
        (rgb >> 16) as f32 / 255.,
        ((rgb >> 8) & 255) as f32 / 255.,
        (rgb & 255) as f32 / 255.,
        style["opacity"].as_f64().unwrap_or(1.) as f32,
    ])
}

impl Overlays {
    pub(crate) fn new(
        device: &Device,
        queue: &Queue,
        shared: &BindGroupLayout,
        format: TextureFormat,
        atomic: bool,
        textures: Rc<map::Textures>,
    ) -> Self {
        let mut entries = vec![];
        let mut entry = |binding, visibility, ty| {
            entries.push(BindGroupLayoutEntry {
                binding,
                visibility,
                ty,
                count: None,
            })
        };
        for i in 0..2 {
            entry(
                i,
                ShaderStages::VERTEX_FRAGMENT,
                BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
            );
        }
        for i in 0..5 {
            entry(
                2 + 2 * i,
                ShaderStages::FRAGMENT,
                BindingType::Texture {
                    sample_type: TextureSampleType::Float { filterable: true },
                    multisampled: false,
                    view_dimension: TextureViewDimension::D2,
                },
            );
            entry(
                3 + 2 * i,
                ShaderStages::FRAGMENT,
                BindingType::Sampler(SamplerBindingType::Filtering),
            );
        }
        entry(
            12,
            ShaderStages::VERTEX,
            BindingType::Buffer {
                ty: BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
        );
        let layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("overlay materials"),
            entries: &entries,
        });
        let frame = device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("overlay frame"),
            contents: cast_slice(&[[1f32, 1., 1., 1.], [1., 1., 1., 2.]]),
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        });
        let white = textures
            .upload_view(device, queue, 1, 1, &[255; 4], false)
            .expect("valid one pixel texture");
        let sampler = device.create_sampler(&SamplerDescriptor {
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            mipmap_filter: MipmapFilterMode::Linear,
            ..Default::default()
        });
        Self {
            device: device.clone(),
            queue: queue.clone(),
            layout,
            shared: shared.clone(),
            format,
            atomic,
            textures,
            pipelines: OnceCell::new(),
            frame,
            empty_uv: device.create_buffer(&BufferDescriptor {
                label: Some("empty overlay UVs"),
                size: 16,
                usage: BufferUsages::STORAGE,
                mapped_at_creation: false,
            }),
            white,
            sampler,
            mask: mask::Mask::new(device),
            next: 0,
            enabled: true,
            top: false,
            assets: HashMap::new(),
            objects: BTreeMap::new(),
            orders: HashMap::new(),
        }
    }

    fn compile(&self) -> Pipelines {
        let device = &self.device;
        let shader = map::shader(device, include_str!("overlay.wgsl"), self.atomic);
        let accumulation = crate::targets::blend_format(device);
        let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("overlay"),
            bind_group_layouts: &[Some(&self.shared), Some(&self.layout)],
            ..Default::default()
        });
        let make = |phase: Phase| {
            let label = Some(phase.entry());
            device.create_render_pipeline(&RenderPipelineDescriptor{
                label, layout:Some(&layout),
                vertex:VertexState{module:&shader,entry_point:Some("vs_overlay"),buffers:&[Some(VertexBufferLayout{
                    array_stride:size_of::<Vertex>() as u64, step_mode:VertexStepMode::Vertex,
                    attributes:&vertex_attr_array![0=>Float32x3,1=>Float32x3,2=>Float32x2,3=>Float32x4,4=>Float32x2,5=>Float32x4]
                })],compilation_options:Default::default()},
                primitive:PrimitiveState::default(),
                depth_stencil:matches!(phase,Phase::Opaque).then_some(DepthStencilState{
                    format:TextureFormat::Depth32Float,depth_write_enabled:Some(true), depth_compare:Some(CompareFunction::LessEqual),stencil:Default::default(),bias:Default::default(),
                }),
                multisample:Default::default(),
                fragment:Some(FragmentState{module:&shader,entry_point:label,targets:&phase.targets(self.format,self.atomic,accumulation),compilation_options:Default::default()}),
                multiview_mask:None,cache:None,
            })
        };
        Pipelines {
            opaque: make(Phase::Opaque),
            bounds: make(Phase::Bounds),
            bins: make(Phase::Bins),
            color: make(Phase::Color),
            foreground: make(Phase::Foreground),
        }
    }

    pub fn mask(&self) -> (&TextureView, [f32; 4]) {
        if self.enabled
            && self.top
            && let Some(active) = self.mask.view()
        {
            return active;
        }
        (&self.white, [0.; 4])
    }

    pub fn update_mask(&mut self, width: u32, height: u32, bounds: [f32; 4]) -> Result<()> {
        self.mask.update(
            &self.device,
            &self.queue,
            width,
            height,
            bounds,
            self.objects.values().filter_map(|o| o.fill.as_ref()),
        )
    }

    pub fn max_texture(&self) -> u32 {
        self.device.limits().max_texture_dimension_2d
    }

    pub fn set_frame(&mut self, top: bool, lighting: [f32; 8]) {
        self.top = top;
        self.queue
            .write_buffer(&self.frame, 0, cast_slice(&lighting));
    }

    pub fn visible(&mut self, enabled: bool) {
        self.enabled = enabled
    }

    fn draws(&self) -> impl Iterator<Item = &Draw> {
        self.objects
            .values()
            .filter(|o| self.enabled && !(self.top && o.fill.is_some()))
            .flat_map(|o| &o.parts)
    }

    pub fn transparent_draws(&self) -> u32 {
        self.draws()
            .filter(|d| d.layer == Layer::Transparent)
            .count() as u32
    }

    pub fn draw(&self, pass: &mut RenderPass<'_>, phase: Phase) {
        if !self.enabled || self.objects.is_empty() {
            return;
        }
        let layer = match phase {
            Phase::Opaque => Layer::Opaque,
            Phase::Foreground => Layer::Foreground,
            Phase::Composite => return,
            _ => Layer::Transparent,
        };
        let mut initialized = false;
        for draw in self.draws().filter(|d| d.layer == layer) {
            if !initialized {
                let p = self.pipelines.get_or_init(|| self.compile());
                pass.set_pipeline(match phase {
                    Phase::Opaque => &p.opaque,
                    Phase::Bounds => &p.bounds,
                    Phase::Bins => &p.bins,
                    Phase::Color => &p.color,
                    Phase::Foreground => &p.foreground,
                    Phase::Composite => unreachable!(),
                });
                initialized = true;
            }
            pass.set_bind_group(1, &draw.bind, &[]);
            pass.set_vertex_buffer(0, draw.geometry.vertex.slice(..));
            pass.set_index_buffer(draw.geometry.index.slice(..), IndexFormat::Uint32);
            pass.draw_indexed(0..draw.geometry.count, 0, 0..1);
        }
    }

    fn bind(
        &self,
        part: &Part,
        model: Mat4,
        billboard: Option<[f32; 2]>,
        lit: bool,
        layer: Layer,
    ) -> Draw {
        let mut params = part.material.params;
        params.model = model.to_cols_array_2d();
        let determinant = model.determinant();
        let inv = if determinant.abs() > 1e-12 {
            model.inverse().transpose()
        } else {
            Mat4::IDENTITY
        };
        params.normal = inv.to_cols_array_2d();
        params.mode[1] = lit as u8 as f32;
        if let Some(anchor) = billboard {
            params.mode[2] = 1.;
            params.other[2..4].copy_from_slice(&anchor);
        }
        params.other[1] = determinant.signum();
        let uniform = self.device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("overlay instance"),
            usage: BufferUsages::UNIFORM,
            contents: bytes_of(&params),
        });
        let mut entries = vec![
            BindGroupEntry {
                binding: 0,
                resource: self.frame.as_entire_binding(),
            },
            BindGroupEntry {
                binding: 1,
                resource: uniform.as_entire_binding(),
            },
            BindGroupEntry {
                binding: 12,
                resource: part
                    .geometry
                    .extra_uv
                    .as_ref()
                    .unwrap_or(&self.empty_uv)
                    .as_entire_binding(),
            },
        ];
        for (i, map) in part.material.maps.iter().enumerate() {
            let (texture, sampler) = map
                .as_ref()
                .map(|(t, s)| (t, s))
                .unwrap_or((&self.white, &self.sampler));
            entries.push(BindGroupEntry {
                binding: i as u32 * 2 + 2,
                resource: BindingResource::TextureView(texture),
            });
            entries.push(BindGroupEntry {
                binding: i as u32 * 2 + 3,
                resource: BindingResource::Sampler(sampler),
            });
        }
        let bind = self.device.create_bind_group(&BindGroupDescriptor {
            label: Some("overlay"),
            layout: &self.layout,
            entries: &entries,
        });
        Draw {
            geometry: Rc::clone(&part.geometry),
            bind,
            layer,
        }
    }

    fn id(&mut self) -> u32 {
        self.next += 1;
        self.next
    }
    fn insert(
        &mut self,
        order: u32,
        parts: Vec<Draw>,
        fill: Option<mask::Polygon>,
        owns_geometry: bool,
    ) -> u32 {
        let id = self.id();
        self.objects.insert(
            (order, id),
            Object {
                parts,
                fill,
                owns_geometry,
            },
        );
        self.orders.insert(id, order);
        id
    }
    pub fn remove(&mut self, id: u32) {
        if let Some(order) = self.orders.remove(&id) {
            self.objects.remove(&(order, id));
        }
    }
    pub fn order(&mut self, id: u32, order: u32) {
        if let Some(old) = self.orders.get_mut(&id)
            && let Some(object) = self.objects.remove(&(*old, id))
        {
            self.objects.insert((order, id), object);
            *old = order;
        }
    }
    pub fn release(&mut self, id: u32) {
        self.assets.remove(&id);
    }

    pub fn counts(&self) -> (usize, usize) {
        let images: usize = self.assets.values().map(|a| a.images).sum();
        let meshes: usize = self.assets.values().map(|a| a.geometries).sum();
        (
            images + usize::from(self.mask.view().is_some()),
            meshes
                + self
                    .objects
                    .values()
                    .filter(|o| o.owns_geometry)
                    .map(|o| o.parts.len() + usize::from(o.fill.is_some()))
                    .sum::<usize>(),
        )
    }

    fn primitive(
        &self,
        vertices: &[Vertex],
        indices: &[u32],
        style: &Value,
        origin: Vec3,
        width: f32,
    ) -> Result<Draw> {
        let geometry = Rc::new(Geometry::new(&self.device, vertices, indices)?);
        let mut material = Material::solid(color(style)?);
        material.params.other[0] = -2.;
        material.params.mode[0] = width;
        let layer = if style["occlusion"] == "always" {
            Layer::Foreground
        } else if material.params.color[3] >= 1. {
            Layer::Opaque
        } else {
            Layer::Transparent
        };
        let part = Part {
            geometry,
            material,
            transform: Mat4::IDENTITY,
        };
        Ok(self.bind(&part, Mat4::from_translation(origin), None, false, layer))
    }

    pub fn area(
        &mut self,
        order: u32,
        feature: &Value,
        fill: &[f32],
        triangles: &[u32],
        wall: &[f32],
        indices: &[u32],
    ) -> Result<u32> {
        let [x, z] = field(&feature["ring"][0], [0.; 2])?;
        let y = feature["minY"].as_f64().context("missing minY")? as f32;
        let vertices = wall
            .as_chunks::<3>()
            .0
            .iter()
            .map(|p| Vertex::at([p[0], p[1], p[2]]))
            .collect::<Vec<_>>();
        let draw = self.primitive(&vertices, indices, &feature["wall"], Vec3::new(x, y, z), 0.)?;
        let polygon = mask::Polygon::new(
            &self.device,
            fill,
            triangles,
            [x, z],
            color(&feature["fill"])?,
        )?;
        Ok(self.insert(order, vec![draw], Some(polygon), true))
    }

    pub fn curve(&mut self, order: u32, feature: &Value, points: &[f32]) -> Result<u32> {
        let style = &feature["style"];
        let origin = Vec3::from(field(&feature["nodes"][0]["anchor"], [0.; 3])?);
        let width = style["width"].as_f64().context("missing curve width")? as f32;
        let width = if style["widthUnit"] == "pixels" {
            -width
        } else {
            width
        };
        ensure!(
            points.len() >= 6 && points.len().is_multiple_of(3) && points.len() <= 3 * 65536,
            "invalid overlay line"
        );
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        for i in (0..points.len() - 3).step_by(3) {
            let a = &points[i..i + 6];
            let n = vertices.len() as u32;
            for uv in [[0., -1.], [0., 1.], [1., 1.], [1., -1.]] {
                vertices.push(Vertex {
                    normal: [a[3], a[4], a[5]],
                    uv,
                    ..Vertex::at([a[0], a[1], a[2]])
                });
            }
            indices.extend([n, n + 1, n + 2, n, n + 2, n + 3]);
        }
        let draw = self.primitive(&vertices, &indices, style, origin, width)?;
        Ok(self.insert(order, vec![draw], None, true))
    }

    pub fn instance(&mut self, id: u32, order: u32, f: &Value) -> Result<u32> {
        let asset = self.assets.get(&id).context("overlay media was released")?;
        let [x, y, z] = field(&f["rotation"], [0.; 3])?;
        let transform = Mat4::from_scale_rotation_translation(
            Vec3::from(field(&f["scale"], [1.; 3])?),
            Quat::from_euler(EulerRot::XYZ, x, y, z),
            Vec3::from(field(&f["position"], [0.; 3])?),
        );
        let mut intrinsic = Mat4::IDENTITY;
        if f["placement"] != "model" {
            let [w, h] = field(&f["size"], [1.; 2])?;
            let [ax, ay] = field(&f["anchor"], [0.5; 2])?;
            if f["placement"] == "plane" {
                intrinsic = Mat4::from_rotation_x(-std::f32::consts::FRAC_PI_2)
            }
            if f["placement"] != "billboard" {
                intrinsic *= Mat4::from_translation(Vec3::new(-ax * w, -ay * h, 0.));
            }
            intrinsic *= Mat4::from_scale(Vec3::new(w, h, 1.));
        }
        let billboard = (f["placement"] == "billboard").then_some(field(&f["anchor"], [0.5; 2])?);
        // Models follow the scene by default; image labels are unlit unless requested.
        let lit =
            f["lighting"] == "scene" || (f["placement"] == "model" && f["lighting"].is_null());
        let parts = asset
            .parts
            .iter()
            .map(|part| {
                let layer = if part.material.params.pbr[0] < 0. {
                    Layer::Transparent
                } else {
                    Layer::Opaque
                };
                self.bind(
                    part,
                    transform * intrinsic * part.transform,
                    billboard,
                    lit,
                    layer,
                )
            })
            .collect();
        Ok(self.insert(order, parts, None, false))
    }

    pub fn upload(&mut self, glb: &[u8], images: Vec<Image>) -> Result<(u32, u64)> {
        let mut bytes = 0u64;
        let count = images.len();
        let mut textures = Vec::with_capacity(count);
        for image in images {
            ensure!(
                image.width > 0
                    && image.height > 0
                    && image.width.max(image.height) <= self.max_texture(),
                "invalid overlay image size"
            );
            ensure!(
                image.rgba.len() as u64 == image.width as u64 * image.height as u64 * 4
                    && bytes + image.rgba.len() as u64 <= BUDGET,
                "invalid overlay image or media budget exceeded"
            );
            let levels = image.width.max(image.height).ilog2() + 1;
            for mip in 0..levels {
                bytes += u64::from((image.width >> mip).max(1))
                    * u64::from((image.height >> mip).max(1))
                    * 4;
            }
            ensure!(bytes <= BUDGET, "overlay media budget exceeded");
            textures.push(self.textures.upload_view(
                &self.device,
                &self.queue,
                image.width,
                image.height,
                &image.rgba,
                true,
            )?);
        }
        let parts = if !glb.is_empty() {
            glb::load(&self.device, glb, &textures, &mut bytes)?
        } else {
            ensure!(count == 1, "an image overlay needs one texture");
            let mut vertices = [Vertex::zeroed(); 4];
            for (v, [x, y]) in vertices
                .iter_mut()
                .zip([[0., 0.], [1., 0.], [1., 1.], [0., 1.]])
            {
                *v = Vertex {
                    normal: [0., 0., 1.],
                    uv: [x, 1. - y],
                    ..Vertex::at([x, y, 0.])
                };
            }
            let indices = [0, 1, 2, 0, 2, 3];
            let geometry = Geometry::new(&self.device, &vertices, &indices)?;
            bytes += geometry.vertex.size() + geometry.index.size();
            let mut material = Material::solid([1.; 4]);
            material.maps[0] = Some((textures.remove(0), self.sampler.clone()));
            material.params.uv[0] = 0.;
            vec![Part {
                geometry: Rc::new(geometry),
                material,
                transform: Mat4::IDENTITY,
            }]
        };
        ensure!(bytes <= BUDGET, "overlay media budget exceeded");
        let id = self.id();
        self.assets.insert(
            id,
            Asset {
                geometries: parts
                    .iter()
                    .map(|p| Rc::as_ptr(&p.geometry))
                    .collect::<std::collections::HashSet<_>>()
                    .len(),
                parts,
                images: count,
            },
        );
        Ok((id, bytes))
    }
}
