#[cfg(not(target_arch = "wasm32"))]
mod audit;
#[cfg(target_arch = "wasm32")]
mod browser;
use crate::{
    culling::{Bounds, Cull, DrawStats, Frustum},
    pipeline::{Pass, Stage},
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
use violet_core::{
    scene::Scene,
    world::{Mesh, SectionMesh},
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
}

/// One renderer for every scene in a session. No references back
/// to a scene: evicting any one cache entry releases its atlas and meshes.
struct Shared {
    device: Device,
    queue: Queue,
    camera: Buffer,
    passes: [Pass; 5],
    #[cfg(target_arch = "wasm32")]
    surface: Surface<'static>,
    #[cfg(not(target_arch = "wasm32"))]
    output: TextureView,
    #[cfg(not(target_arch = "wasm32"))]
    readback: Mutex<Buffer>,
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
        queue: &Queue,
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
        queue.write_buffer(&geometry.vertices, 0, vertices);
        geometry.bounds = Bounds::new(mesh, origin);
        geometry.count = mesh.index_count() as u32;
    }

    fn draw(&self, pass: &mut RenderPass<'_>, id: u32) {
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.draw_indexed(0..self.count, 0, id..id + 1);
    }
}

fn texture(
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

fn make_passes(device: &Device, format: TextureFormat) -> [Pass; 5] {
    use TextureFormat::{Depth32Float, Rgba8Unorm, Rgba16Float, Rgba32Float};
    let shader = device.create_shader_module(include_wgsl!("oit.wgsl"));
    let target = |label: &str, format| {
        texture(
            device,
            label,
            format,
            SIZE,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
        )
        .create_view(&Default::default())
    };
    let opaque = target("opaque color", Rgba8Unorm);
    let depth = target("opaque depth", Depth32Float);
    let bounds = target("glass bounds", Rgba32Float);
    let bins = [0; 4].map(|_| target("optical thickness", Rgba16Float));
    let accumulation = target("glass color sum", Rgba16Float);
    let inputs = [
        (2, &depth),
        (3, &bounds),
        (4, &bins[0]),
        (5, &bins[1]),
        (6, &bins[2]),
        (7, &bins[3]),
    ];
    let pass = |stage, reads: &[(u32, &TextureView)], writes: &[TextureView], z| {
        Pass::create(device, &shader, stage, reads, writes, z)
    };
    [
        pass(
            Stage::Opaque,
            &[],
            std::slice::from_ref(&opaque),
            Some(depth.clone()),
        ),
        pass(
            Stage::Bounds,
            &inputs[..1],
            std::slice::from_ref(&bounds),
            None,
        ),
        pass(Stage::Bins, &inputs[..2], &bins, None),
        pass(
            Stage::Color,
            &inputs,
            std::slice::from_ref(&accumulation),
            None,
        ),
        pass(
            Stage::Composite(format),
            &[(7, &bins[3]), (8, &accumulation), (9, &opaque)],
            &[],
            None,
        ),
    ]
}

pub struct ContextGpu {
    #[cfg(target_arch = "wasm32")]
    surface: Surface<'static>,
    info: AdapterInfo,
    device: Device,
    queue: Queue,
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

    fn device_descriptor(
        adapter: &Adapter,
        info: &AdapterInfo,
    ) -> Result<DeviceDescriptor<'static>> {
        // The four bin targets use 4 * 8 bytes/sample. A compatibility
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
        Ok(DeviceDescriptor {
            label: Some("Violet renderer"),
            required_features,
            required_limits: Limits {
                max_color_attachments: 4,
                max_storage_buffers_in_vertex_stage: 1,
                max_sampled_textures_per_shader_stage: 7,
                ..Default::default()
            },
            ..Default::default()
        })
    }
}
impl Gpu {
    pub fn new(context: ContextGpu, scene: &Scene) -> Result<Self> {
        let ContextGpu {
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
        let passes = make_passes(&device, format);
        let shared = SharedPtr::new(Shared {
            device,
            queue,
            camera,
            passes,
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

    fn bind_scene(
        shared: SharedPtr<Shared>,
        info: AdapterInfo,
        init: Init,
        scene: &Scene,
    ) -> Result<Self> {
        let device = &shared.device;
        let atlas = &scene.atlas;
        ensure!(
            atlas.width.max(atlas.height) <= device.limits().max_texture_dimension_2d,
            "atlas exceeds device limits"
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
        let groups = shared
            .passes
            .each_ref()
            .map(|pass| pass.bind(device, &shared.camera, &sprites, &view));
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
            shared,
            groups,
            atlas_bytes,
            sections,
            origins,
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

    pub fn replace(&mut self, id: usize, mesh: SectionMesh) {
        let section = &mut self.sections[id];
        Geometry::update(
            &mut section.opaque,
            &mesh.opaque,
            &self.shared.device,
            &self.shared.queue,
            section.origin,
        );
        Geometry::update(
            &mut section.glass,
            &mesh.glass,
            &self.shared.device,
            &self.shared.queue,
            section.origin,
        );
        section.visibility = mesh.visibility;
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
        lighting: [f32; 4],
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
        shared
            .queue
            .write_buffer(&shared.camera, 128, bytemuck::cast_slice(&lighting));
        shared
            .queue
            .write_buffer(&shared.camera, 0, bytemuck::cast_slice(matrices));
        let mut encoder = shared
            .device
            .create_command_encoder(&CommandEncoderDescriptor {
                label: Some("Violet frame"),
            });
        let indices = shared.indices.lock().unwrap().clone();
        for (step, group) in shared.passes.iter().zip(&self.groups) {
            let mut pass = step.begin(&mut encoder, group, destination);
            if step.stage.fullscreen() {
                pass.draw(0..3, 0..1);
            } else {
                let Some(indices) = &indices else {
                    continue;
                };
                pass.set_index_buffer(indices.slice(..), IndexFormat::Uint32);
                pass.set_vertex_buffer(1, self.origins.slice(..));
                for &(id, geometry) in &draws[usize::from(step.stage != Stage::Opaque)] {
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
        lighting: [f32; 4],
        cull: Cull,
    ) -> Result<(Submitted<'_>, DrawStats)> {
        let shared = &self.shared;
        let readback = shared.readback.try_lock().map_err(|_| {
            anyhow::anyhow!("read the previous frame before submitting another scene")
        })?;
        let (mut encoder, stats) = self.encode(matrices, lighting, cull, &shared.output);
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
        bytes
    }
}
