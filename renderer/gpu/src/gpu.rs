#[cfg(not(target_arch = "wasm32"))]
mod audit;
#[cfg(target_arch = "wasm32")]
mod browser;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod sun;
use crate::{
    culling::{Bounds, Cull, DrawStats, Frustum},
    pipeline::{Material, PHASES, Phase, Pipelines, oit_shader},
    targets::Targets,
};
use anyhow::{Context, Result, ensure};
#[cfg(target_arch = "wasm32")]
use std::rc::Rc as SharedPtr;
use std::sync::Mutex;
#[cfg(not(target_arch = "wasm32"))]
use std::{
    sync::{Arc as SharedPtr, MutexGuard, mpsc},
    time::{Duration, Instant},
};
#[cfg(not(target_arch = "wasm32"))]
pub use sun::{Filter, Style, Sun};
use violet_core::{
    atlas::Atlas,
    scene::Scene,
    world::{Mesh, SectionMesh, Vertex},
};
use wgpu::{util::DeviceExt, *};

pub const WIDTH: u32 = 960;
pub const HEIGHT: u32 = 720;
const SIZE: Extent3d = Extent3d {
    width: WIDTH,
    height: HEIGHT,
    depth_or_array_layers: 1,
};
#[cfg(not(target_arch = "wasm32"))]
const STRIDE: u32 = WIDTH * 4;
#[cfg(not(target_arch = "wasm32"))]
const _: () = assert!(STRIDE.is_multiple_of(COPY_BYTES_PER_ROW_ALIGNMENT));

pub struct Gpu {
    pub info: AdapterInfo,
    pub init: Init,
    shared: SharedPtr<Shared>,
    groups: [BindGroup; 5],
    atlas_bytes: u64,
    sections: Vec<ResidentSection>,
    origins: Buffer,
    #[cfg(not(target_arch = "wasm32"))]
    revision: u64,
    #[cfg(not(target_arch = "wasm32"))]
    animation: sun::Animation,
}

/// A previous atlas and its animation table, retained by their bind groups.
/// Drop it to commit a replacement, or restore it without another upload.
pub struct AtlasBinding {
    owner: SharedPtr<Shared>,
    groups: [BindGroup; 5],
    bytes: u64,
    #[cfg(not(target_arch = "wasm32"))]
    animation: sun::Animation,
}

/// One renderer for every scene in a session. No references back
/// to a scene: evicting any one cache entry releases its atlas and meshes.
struct Shared {
    #[cfg(windows)]
    interactive: Option<crate::idle::Interactive>,
    device: Device,
    queue: Queue,
    camera: Buffer,
    lightmap: crate::lightmap::Lightmap,
    pipelines: Pipelines,
    #[cfg(not(target_arch = "wasm32"))]
    daylight: Option<sun::Daylight>,
    targets: Targets,
    #[cfg(target_arch = "wasm32")]
    surface: Surface<'static>,
    #[cfg(not(target_arch = "wasm32"))]
    output: TextureView,
    #[cfg(not(target_arch = "wasm32"))]
    readback: Mutex<Buffer>,
    #[cfg(not(target_arch = "wasm32"))]
    uploads: Mutex<util::StagingBelt>,
    indices: Mutex<Option<Buffer>>,
}

/// Keep the shared frame targets reserved until the caller reads the image.
#[cfg(not(target_arch = "wasm32"))]
pub struct Submitted<'a> {
    index: SubmissionIndex,
    device: &'a Device,
    readback: MutexGuard<'a, Buffer>,
}

#[derive(Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Init {
    instance_ms: f64,
    adapter_ms: f64,
    device_ms: f64,
    pipeline_ms: f64,
}

#[derive(Default)]
struct ResidentSection {
    origin: glam::Vec3,
    opaque: Option<Geometry>,
    glass: Option<Geometry>,
    visibility: u64,
}

impl ResidentSection {
    fn replace(
        &mut self,
        mesh: SectionMesh,
        device: &Device,
        mut write: impl FnMut(&Buffer, &[u8]),
    ) {
        Geometry::update(
            &mut self.opaque,
            &mesh.opaque,
            device,
            &mut write,
            self.origin,
        );
        Geometry::update(
            &mut self.glass,
            &mesh.glass,
            device,
            &mut write,
            self.origin,
        );
        self.visibility = mesh.visibility;
    }
}

#[cfg(not(target_arch = "wasm32"))]
const UPLOAD_CHUNK: u64 = 4 * 1024 * 1024;

struct Geometry {
    bounds: Bounds,
    vertices: Buffer,
    count: u32,
}

impl Geometry {
    fn update(
        slot: &mut Option<Self>,
        mesh: &Mesh,
        device: &Device,
        write: &mut impl FnMut(&Buffer, &[u8]),
        origin: glam::Vec3,
    ) {
        if mesh.vertices.is_empty() {
            *slot = None;
            return;
        }
        let vertices = bytemuck::cast_slice(&mesh.vertices);
        // Small edits normally fit the existing buffers. A camera-only frame never enters here.
        if slot
            .as_ref()
            .is_none_or(|g| g.vertices.size() < vertices.len() as u64)
        {
            *slot = Some(Self {
                bounds: Bounds::default(),
                vertices: device.create_buffer(&BufferDescriptor {
                    label: Some("section geometry"),
                    size: vertices.len().next_power_of_two() as u64,
                    usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }),
                count: 0,
            });
        }
        let geometry = slot.as_mut().unwrap();
        write(&geometry.vertices, vertices);
        geometry.bounds = Bounds::new(mesh, origin);
        geometry.count = mesh.index_count() as u32;
    }

    fn draw(&self, pass: &mut RenderPass<'_>, id: u32) {
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.draw_indexed(0..self.count, 0, id..id + 1);
    }
}

pub(crate) fn texture(
    device: &Device,
    label: &str,
    format: TextureFormat,
    size: Extent3d,
    usage: TextureUsages,
) -> Texture {
    device.create_texture(&TextureDescriptor {
        label: Some(label),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

fn scene_vertices() -> [Option<VertexBufferLayout<'static>>; 2] {
    const ATTRS: [VertexAttribute; 5] =
        vertex_attr_array![0=>Uint16x4,1=>Unorm8x4,2=>Float32x2,4=>Unorm8x2,5=>Uint8x2];
    [
        Some(VertexBufferLayout {
            array_stride: size_of::<Vertex>() as u64,
            step_mode: VertexStepMode::Vertex,
            attributes: &ATTRS,
        }),
        Some(VertexBufferLayout {
            array_stride: 12,
            step_mode: VertexStepMode::Instance,
            attributes: &vertex_attr_array![3=>Float32x3],
        }),
    ]
}

fn scene_pipelines(device: &Device, format: TextureFormat, atomic: bool) -> Pipelines {
    let shader = oit_shader(device, crate::pipeline::VANILLA, atomic);
    Pipelines::new(
        device,
        format,
        atomic,
        &shader,
        crate::pipeline::Extra::None,
        &scene_vertices(),
    )
}

pub struct ContextGpu {
    pub(crate) atomic: bool,
    #[cfg(target_arch = "wasm32")]
    pub(crate) surface: Surface<'static>,
    pub(crate) info: AdapterInfo,
    pub(crate) device: Device,
    pub(crate) queue: Queue,
    init: Init,
}

impl ContextGpu {
    #[cfg(not(target_arch = "wasm32"))]
    pub async fn open(name: &str, backends: Backends) -> Result<Self> {
        let start = Instant::now();
        let instance = Instance::new(InstanceDescriptor {
            backends,
            ..InstanceDescriptor::new_without_display_handle()
        });
        let created = Instant::now();
        let adapters = instance.enumerate_adapters(backends).await;
        let requested = name.to_lowercase();
        let adapter = adapters
            .iter()
            .find(|a| {
                let info = a.get_info();
                match requested.as_str() {
                    "intel" => info.vendor == 0x8086,
                    "nvidia" => info.vendor == 0x10de,
                    "auto" => info.device_type != DeviceType::Cpu,
                    _ => !requested.is_empty() && info.name.to_lowercase().contains(&requested),
                }
            })
            .with_context(|| {
                format!(
                    "No GPU matching {name} on {backends:?}. Found {:?}",
                    adapters
                        .iter()
                        .map(|a| a.get_info().name)
                        .collect::<Vec<_>>()
                )
            })?;
        let info = adapter.get_info();
        let descriptor = Self::device_descriptor(adapter, &info)?;
        let selected = Instant::now();
        let (device, queue) = adapter.request_device(&descriptor).await?;
        let ready = Instant::now();
        Ok(Self {
            atomic: false,
            info,
            device,
            queue,
            init: Init {
                instance_ms: violet_core::ms(start, created),
                adapter_ms: violet_core::ms(created, selected),
                device_ms: violet_core::ms(selected, ready),
                pipeline_ms: 0.,
            },
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn device_descriptor(
        adapter: &Adapter,
        info: &AdapterInfo,
    ) -> Result<DeviceDescriptor<'static>> {
        // The four bin targets need at least 4 * 8 bytes/sample. A compatibility
        // adapter can also lack vertex-stage storage for the animation table.
        let limits = adapter.limits();
        ensure!(
            limits.max_color_attachments >= 4
                && limits.max_color_attachment_bytes_per_sample >= 32
                && limits.max_storage_buffers_in_vertex_stage >= 1
                && limits.max_sampled_textures_per_shader_stage >= 7,
            "{} needs four color attachments (32 bytes/sample), one vertex storage buffer and seven sampled textures for Violet OIT",
            info.name
        );
        for format in [TextureFormat::Rgba32Float, TextureFormat::Rgba16Float] {
            let caps = adapter.get_texture_format_features(format);
            ensure!(
                caps.flags.contains(TextureFormatFeatureFlags::BLENDABLE)
                    && caps.allowed_usages.contains(
                        TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING
                    ),
                "{} lacks {format:?} rendering, sampling or blending for OIT",
                info.name
            );
        }
        let required_features = if adapter.features().contains(Features::FLOAT32_BLENDABLE) {
            Features::FLOAT32_BLENDABLE
        } else {
            Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES
        };
        // Repeated RGBA16F blends on Intel UHD can produce different optical
        // thicknesses for identical draws. The depth pass already requires
        // 32-bit float blending. Request room for four such targets together.
        let wide = crate::targets::wide_bins(info, limits.max_color_attachment_bytes_per_sample);
        Ok(DeviceDescriptor {
            label: Some("Violet renderer"),
            required_features,
            required_limits: Limits {
                max_color_attachments: 4,
                max_color_attachment_bytes_per_sample: if wide {
                    crate::targets::WIDE_BIN_BYTES
                } else {
                    32
                },
                max_storage_buffers_in_vertex_stage: 1,
                max_sampled_textures_per_shader_stage: limits
                    .max_sampled_textures_per_shader_stage
                    .min(8),
                ..Default::default()
            },
            ..Default::default()
        })
    }
}
impl Gpu {
    pub fn new(context: ContextGpu, scene: &Scene) -> Result<Self> {
        Self::build(
            context,
            scene,
            #[cfg(not(target_arch = "wasm32"))]
            Style::default(),
        )
    }

    /// Compile a session's optional WGSL surface function and directional light.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn with_style(context: ContextGpu, scene: &Scene, style: Style) -> Result<Self> {
        Self::build(context, scene, style)
    }

    fn build(
        context: ContextGpu,
        scene: &Scene,
        #[cfg(not(target_arch = "wasm32"))] style: Style,
    ) -> Result<Self> {
        let ContextGpu {
            atomic,
            #[cfg(target_arch = "wasm32")]
            surface,
            info,
            device,
            queue,
            init,
        } = context;
        #[cfg(not(target_arch = "wasm32"))]
        let ready = Instant::now();
        #[cfg(target_arch = "wasm32")]
        let ready = browser::now();
        let camera = device.create_buffer(&BufferDescriptor {
            label: Some("camera"),
            size: 144,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        #[cfg(target_arch = "wasm32")]
        let format = surface
            .get_configuration()
            .context("WebGPU surface not configured")?
            .format;
        #[cfg(not(target_arch = "wasm32"))]
        let format = TextureFormat::Rgba8Unorm;
        #[cfg(not(target_arch = "wasm32"))]
        let output = texture(
            &device,
            "composited image",
            format,
            SIZE,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        )
        .create_view(&Default::default());
        #[cfg(not(target_arch = "wasm32"))]
        let readback = device.create_buffer(&BufferDescriptor {
            label: Some("RGBA readback"),
            size: u64::from(STRIDE * HEIGHT),
            usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        #[cfg(target_arch = "wasm32")]
        let pipelines = scene_pipelines(&device, format, atomic);
        #[cfg(not(target_arch = "wasm32"))]
        let (pipelines, daylight) = if style.sun.is_some() || style.shader.is_some() {
            let (pipelines, light) = sun::Daylight::new(&device, format, atomic, style)?;
            (pipelines, Some(light))
        } else {
            (scene_pipelines(&device, format, atomic), None)
        };
        let targets = Targets::new(&device, SIZE, atomic);
        let shared = SharedPtr::new(Shared {
            lightmap: crate::lightmap::Lightmap::new(&device),
            #[cfg(not(target_arch = "wasm32"))]
            uploads: Mutex::new(util::StagingBelt::new(device.clone(), UPLOAD_CHUNK)),
            #[cfg(windows)]
            interactive: crate::idle::Interactive::new(&info, &device, &queue)?,
            device,
            queue,
            camera,
            pipelines,
            #[cfg(not(target_arch = "wasm32"))]
            daylight,
            targets,
            #[cfg(target_arch = "wasm32")]
            surface,
            #[cfg(not(target_arch = "wasm32"))]
            output,
            #[cfg(not(target_arch = "wasm32"))]
            readback: Mutex::new(readback),
            indices: Mutex::new(None),
        });
        let mut gpu = Self::bind_scene(shared, info, init, scene)?;
        #[cfg(not(target_arch = "wasm32"))]
        {
            gpu.init.pipeline_ms = violet_core::ms(ready, Instant::now());
        }
        #[cfg(target_arch = "wasm32")]
        {
            gpu.init.pipeline_ms = browser::now() - ready;
        }
        Ok(gpu)
    }

    /// Allocate independent scene resources without opening another device
    /// or recompiling any shaders. Mesh installation follows the normal path.
    pub fn for_scene(&self, scene: &Scene) -> Result<Self> {
        Self::bind_scene(
            self.shared.clone(),
            self.info.clone(),
            Init::default(),
            scene,
        )
    }

    fn bind_atlas(shared: &Shared, atlas: &Atlas) -> Result<([BindGroup; 5], u64)> {
        let device = &shared.device;
        let limits = device.limits();
        ensure!(
            atlas.width != 0
                && atlas.height != 0
                && atlas.width.max(atlas.height) <= limits.max_texture_dimension_2d,
            "invalid atlas dimensions"
        );
        ensure!(
            atlas.pixels.len() as u64 == u64::from(atlas.width) * u64::from(atlas.height) * 4,
            "invalid atlas pixel count"
        );
        let table_size = std::mem::size_of_val(atlas.table.as_slice()) as u64;
        ensure!(
            table_size > 0 && table_size <= limits.max_storage_buffer_binding_size,
            "invalid atlas animation table size"
        );
        let extent = Extent3d {
            width: atlas.width,
            height: atlas.height,
            depth_or_array_layers: 1,
        };
        let tex = texture(
            device,
            "pack atlas",
            TextureFormat::Rgba8Unorm,
            extent,
            TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        );
        shared.queue.write_texture(
            tex.as_image_copy(),
            &atlas.pixels,
            TexelCopyBufferLayout {
                bytes_per_row: Some(atlas.width * 4),
                ..Default::default()
            },
            extent,
        );
        let sprites = device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("atlas animation table"),
            contents: bytemuck::cast_slice(&atlas.table),
            usage: BufferUsages::STORAGE,
        });
        let atlas_bytes = u64::from(atlas.width) * u64::from(atlas.height) * 4 + sprites.size();
        let view = tex.create_view(&Default::default());
        let groups = shared.pipelines.bind(
            device,
            &shared.targets,
            &shared.camera,
            &sprites,
            &shared.lightmap,
            Material::Scene(&view),
        );
        Ok((groups, atlas_bytes))
    }

    /// Replace only the texture and sprite lookup. Retained meshes require
    /// stable sprite IDs, even when repacking moves their UV rectangles.
    pub fn replace_atlas(&mut self, atlas: &Atlas) -> Result<AtlasBinding> {
        let (groups, bytes) = Self::bind_atlas(&self.shared, atlas)?;
        self.invalidate_shadows();
        Ok(AtlasBinding {
            owner: self.shared.clone(),
            groups: std::mem::replace(&mut self.groups, groups),
            bytes: std::mem::replace(&mut self.atlas_bytes, bytes),
            #[cfg(not(target_arch = "wasm32"))]
            animation: std::mem::replace(
                &mut self.animation,
                sun::Animation::new(&self.shared, atlas),
            ),
        })
    }

    /// Panics if the saved binding belongs to another device or render target set.
    pub fn restore_atlas(&mut self, previous: AtlasBinding) {
        assert!(
            SharedPtr::ptr_eq(&self.shared, &previous.owner),
            "cannot restore an atlas from another renderer"
        );
        self.groups = previous.groups;
        self.atlas_bytes = previous.bytes;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.animation = previous.animation;
        }
        self.invalidate_shadows();
    }

    fn bind_scene(
        shared: SharedPtr<Shared>,
        info: AdapterInfo,
        init: Init,
        scene: &Scene,
    ) -> Result<Self> {
        let (groups, atlas_bytes) = Self::bind_atlas(&shared, &scene.atlas)?;
        let device = &shared.device;
        let offsets: Vec<_> = (0..scene.sections())
            .map(|id| scene.origin_of(id).map(|v| v as f32))
            .collect();
        let origins = device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("section origins"),
            contents: bytemuck::cast_slice(&offsets),
            usage: BufferUsages::VERTEX,
        });
        let sections = offsets
            .into_iter()
            .map(|p| ResidentSection {
                origin: p.into(),
                ..Default::default()
            })
            .collect();
        Ok(Self {
            info,
            init,
            #[cfg(not(target_arch = "wasm32"))]
            animation: sun::Animation::new(&shared, &scene.atlas),
            shared,
            groups,
            atlas_bytes,
            sections,
            origins,
            #[cfg(not(target_arch = "wasm32"))]
            revision: sun::revision(),
        })
    }

    /// Scene-owned allocation sizes, including spare vertex capacity. Shared
    /// targets and indices, driver bookkeeping and transient uploads are excluded.
    pub fn resident_bytes(&self) -> u64 {
        let meshes: u64 = self
            .sections
            .iter()
            .flat_map(|section| [&section.opaque, &section.glass])
            .flatten()
            .map(|mesh| mesh.vertices.size())
            .sum();
        self.atlas_bytes + self.origins.size() + meshes
    }

    // Every pass draws the same winding. Grow a single shared index buffer
    // for the largest section instead of uploading six indices per quad.
    pub fn reserve_quads(&mut self, batches: &[SectionMesh]) {
        #[cfg(windows)]
        if let Some(window) = &self.shared.interactive {
            window.pause();
        }
        let n = batches
            .iter()
            .flat_map(|b| [b.glass.vertices.len(), b.opaque.vertices.len()])
            .max()
            .unwrap_or(0)
            / 4;
        if n == 0 {
            return;
        }
        let mut shared_indices = self.shared.indices.lock().unwrap();
        if shared_indices
            .as_ref()
            .is_some_and(|b| b.size() >= n as u64 * 24)
        {
            return;
        }
        let indices: Vec<_> = (0..n.next_power_of_two() as u32)
            .flat_map(|q| {
                let v = q * 4;
                [v, v + 2, v + 1, v, v + 3, v + 2]
            })
            .collect();
        *shared_indices = Some(self.shared.device.create_buffer_init(
            &util::BufferInitDescriptor {
                label: Some("shared quad indices"),
                contents: bytemuck::cast_slice(&indices),
                usage: BufferUsages::INDEX,
            },
        ));
    }

    fn invalidate_shadows(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        if self.shared.daylight.is_some() {
            self.revision = sun::revision();
        }
    }

    pub fn replace(&mut self, id: usize, mesh: SectionMesh) {
        self.invalidate_shadows();
        self.sections[id].replace(mesh, &self.shared.device, |buffer, bytes| {
            self.shared.queue.write_buffer(buffer, 0, bytes);
        });
    }

    /// Group native rebuilds into one copy submission. Small edits use the
    /// queue directly and never allocate a staging chunk or submit extra work.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn replace_batch(&mut self, ids: Vec<usize>, meshes: Vec<SectionMesh>) -> Result<()> {
        ensure!(
            ids.len() == meshes.len(),
            "mismatched section and mesh counts"
        );
        self.reserve_quads(&meshes);
        let layers = meshes.iter().flat_map(|m| [&m.opaque, &m.glass]);
        let bytes = layers
            .map(|m| std::mem::size_of_val(&m.vertices[..]) as u64)
            .sum::<u64>();
        // Keep the first frame on the direct path too. Allocating the belt
        // alongside every new vertex buffer increases cold install time and
        // retains a second copy even for a single screenshot.
        if ids.len() < 16
            || bytes < 1024 * 1024
            || !ids.iter().any(|&id| {
                let section = &self.sections[id];
                section.opaque.is_some() || section.glass.is_some()
            })
        {
            for (id, mesh) in ids.into_iter().zip(meshes) {
                self.replace(id, mesh);
            }
            return Ok(());
        }
        self.invalidate_shadows();
        let shared = &self.shared;
        let mut staging = shared.uploads.lock().unwrap();
        let mut encoder = shared
            .device
            .create_command_encoder(&CommandEncoderDescriptor {
                label: Some("section uploads"),
            });
        for (id, mesh) in ids.into_iter().zip(meshes) {
            self.sections[id].replace(mesh, &shared.device, |buffer, bytes| {
                let size = BufferSize::new(bytes.len() as u64).unwrap();
                staging
                    .write_buffer(&mut encoder, buffer, 0, size)
                    .copy_from_slice(bytes);
            });
        }
        // Reuse mapped memory across scenes after GPU completion. A large
        // one-off import must not pin a copy of its entire mesh for the session.
        if bytes > 64 * 1024 * 1024 {
            staging.finish();
            *staging = util::StagingBelt::new(shared.device.clone(), UPLOAD_CHUNK);
        } else {
            staging.finish_and_recall_on_submit(&encoder);
            staging.discard_free_chunks();
        }
        shared
            .queue
            .submit([encoder.finish()])
            .context("GPU upload failed")?;
        Ok(())
    }

    pub fn counts(&self) -> (u32, usize, u64) {
        let mut triangles = 0;
        let mut glass = 0;
        let mut visibility = 0;
        for section in &self.sections {
            for mesh in [&section.opaque, &section.glass].into_iter().flatten() {
                triangles += mesh.count / 3;
            }
            glass += usize::from(section.glass.is_some());
            visibility += section.visibility;
        }
        (triangles, glass, visibility)
    }

    /// Encode exactly the same geometry and OIT passes for a canvas or an image.
    fn encode(
        &self,
        matrices: &[[f32; 16]; 2],
        lighting: crate::lightmap::Lighting,
        tick: u32,
        cull: Cull,
        destination: &TextureView,
    ) -> (CommandEncoder, DrawStats) {
        let shared = &self.shared;
        let frustum = Frustum::new(&matrices[0]);
        let mut stats = DrawStats::default();
        let mut draws = [Vec::new(), Vec::new()];
        for (id, section) in self.sections.iter().enumerate() {
            for (layer, item) in [&section.opaque, &section.glass].into_iter().enumerate() {
                if let Some(g) = item
                    && (cull == Cull::None || frustum.visible(&g.bounds))
                {
                    draws[layer].push((id as u32, g));
                    stats.batches += 1;
                    stats.triangles += g.count / 3;
                    stats.pass_triangles += if layer == 0 { g.count / 3 } else { g.count };
                }
            }
        }
        shared.lightmap.update(&shared.queue, lighting);
        shared
            .queue
            .write_buffer(&shared.camera, 128, bytemuck::bytes_of(&tick));
        shared
            .queue
            .write_buffer(&shared.camera, 0, bytemuck::cast_slice(matrices));
        let mut encoder = shared
            .device
            .create_command_encoder(&CommandEncoderDescriptor {
                label: Some("Violet frame"),
            });
        let indices = shared.indices.lock().unwrap().clone();
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(light) = &shared.daylight {
            stats.shadow = light.prepare(self, tick, &mut encoder, indices.as_ref());
        }
        let background = Color {
            r: 213. / 255.,
            g: 231. / 255.,
            b: 240. / 255.,
            a: 1.,
        };
        for (step, group) in PHASES.into_iter().zip(&self.groups) {
            let mut pass = shared
                .targets
                .begin(step, &mut encoder, destination, background);
            pass.set_pipeline(&shared.pipelines.phases[step as usize]);
            pass.set_bind_group(0, group, &[]);
            if step == Phase::Composite {
                pass.draw(0..3, 0..1);
            } else {
                #[cfg(not(target_arch = "wasm32"))]
                if let Some(light) = &shared.daylight {
                    pass.set_bind_group(1, &light.group, &[]);
                }
                let Some(indices) = &indices else {
                    continue;
                };
                pass.set_index_buffer(indices.slice(..), IndexFormat::Uint32);
                pass.set_vertex_buffer(1, self.origins.slice(..));
                for &(id, geometry) in &draws[usize::from(step != Phase::Opaque)] {
                    geometry.draw(&mut pass, id);
                }
            }
        }
        (encoder, stats)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn submit(
        &self,
        matrices: &[[f32; 16]; 2],
        lighting: crate::lightmap::Lighting,
        tick: u32,
        cull: Cull,
    ) -> Result<(Submitted<'_>, DrawStats)> {
        let shared = &self.shared;
        let readback = shared.readback.try_lock().map_err(|_| {
            anyhow::anyhow!("read the previous frame before submitting another scene")
        })?;
        #[cfg(windows)]
        if let Some(window) = &shared.interactive {
            window.pause();
        }
        let (mut encoder, stats) = self.encode(matrices, lighting, tick, cull, &shared.output);
        encoder.copy_texture_to_buffer(
            shared.output.texture().as_image_copy(),
            TexelCopyBufferInfo {
                buffer: &readback,
                layout: TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(STRIDE),
                    rows_per_image: Some(HEIGHT),
                },
            },
            SIZE,
        );
        let index = shared
            .queue
            .submit([encoder.finish()])
            .context("GPU submission failed")?;
        Ok((
            Submitted {
                index,
                device: &shared.device,
                readback,
            },
            stats,
        ))
    }

    // Wait for the submitted image, including the device->host copy, before timing PNG encoding.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn pixels(&self, frame: Submitted<'_>) -> Result<Vec<u8>> {
        let Submitted {
            index,
            device,
            readback,
        } = frame;
        ensure!(
            std::ptr::eq(device, &self.shared.device),
            "frame belongs to another device"
        );
        let (tx, rx) = mpsc::sync_channel(1);
        let slice = readback.slice(..);
        slice.map_async(MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
        let timeout = Duration::from_secs(30);
        let bytes = (|| -> Result<_> {
            device.poll(PollType::Wait {
                submission_index: Some(index),
                timeout: Some(timeout),
            })?;
            rx.recv_timeout(timeout)??;
            Ok(slice.get_mapped_range()?.to_vec())
        })();
        readback.unmap();
        #[cfg(windows)]
        if bytes.is_ok()
            && let Some(window) = &self.shared.interactive
        {
            window.complete();
        }
        bytes
    }
}
