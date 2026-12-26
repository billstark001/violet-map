mod audit;
use crate::{
    atlas::Atlas,
    culling::{Bounds, Cull, DrawStats, Frustum},
    pipeline::{Pass, Stage},
    world::{Mesh, SectionMesh},
};
use anyhow::{Context, Result, ensure};
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};
use wgpu::{util::DeviceExt, *};

pub const WIDTH: u32 = 960;
pub const HEIGHT: u32 = 720;
const SIZE: Extent3d = Extent3d {
    width: WIDTH,
    height: HEIGHT,
    depth_or_array_layers: 1,
};
const STRIDE: u32 = WIDTH * 4;
const _: () = assert!(STRIDE.is_multiple_of(COPY_BYTES_PER_ROW_ALIGNMENT));

pub struct Gpu {
    pub info: AdapterInfo,
    pub init: Init,
    device: Device,
    queue: Queue,
    camera: Buffer,
    passes: Vec<Pass>,
    output: Texture,
    readback: Buffer,
    sections: Vec<ResidentSection>,
    origins: Buffer,
    indices: Option<Buffer>,
}

#[derive(serde::Serialize)]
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

fn make_passes(
    device: &Device,
    queue: &Queue,
    camera: &Buffer,
    output: &Texture,
    data: &Atlas,
) -> Vec<Pass> {
    use TextureFormat::{Depth32Float, Rgba8Unorm, Rgba16Float, Rgba32Float};
    let shader = device.create_shader_module(include_wgsl!("oit.wgsl"));
    let extent = Extent3d {
        width: data.width,
        height: data.height,
        depth_or_array_layers: 1,
    };
    let tex = texture(
        device,
        "pack atlas",
        Rgba8Unorm,
        extent,
        TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
    );
    queue.write_texture(
        tex.as_image_copy(),
        &data.pixels,
        TexelCopyBufferLayout {
            bytes_per_row: Some(data.width * 4),
            ..Default::default()
        },
        extent,
    );
    let sprites = device.create_buffer_init(&util::BufferInitDescriptor {
        label: Some("atlas animation table"),
        contents: bytemuck::cast_slice(&data.table),
        usage: BufferUsages::STORAGE,
    });
    let atlas = tex.create_view(&Default::default());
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
    let view = output.create_view(&Default::default());
    let inputs = [
        (1, &atlas),
        (2, &depth),
        (3, &bounds),
        (4, &bins[0]),
        (5, &bins[1]),
        (6, &bins[2]),
        (7, &bins[3]),
    ];
    let pass = |stage, reads: &[(u32, &TextureView)], writes: &[TextureView], z| {
        Pass::create(device, &shader, stage, (camera, &sprites), reads, writes, z)
    };
    vec![
        pass(
            Stage::Opaque,
            &inputs[..1],
            std::slice::from_ref(&opaque),
            Some(depth.clone()),
        ),
        pass(
            Stage::Bounds,
            &inputs[..2],
            std::slice::from_ref(&bounds),
            None,
        ),
        pass(Stage::Bins, &inputs[..3], &bins, None),
        pass(
            Stage::Color,
            &inputs,
            std::slice::from_ref(&accumulation),
            None,
        ),
        pass(
            Stage::Composite,
            &[(7, &bins[3]), (8, &accumulation), (9, &opaque)],
            &[view],
            None,
        ),
    ]
}

pub struct ContextGpu {
    info: AdapterInfo,
    device: Device,
    queue: Queue,
    init: Init,
}

impl ContextGpu {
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
        let selected = Instant::now();
        let (device, queue) = adapter
            .request_device(&DeviceDescriptor {
                label: Some("Violet offscreen"),
                required_features,
                required_limits: Limits {
                    max_color_attachments: 4,
                    max_storage_buffers_in_vertex_stage: 1,
                    max_sampled_textures_per_shader_stage: 7,
                    ..Default::default()
                },
                ..Default::default()
            })
            .await?;
        let ready = Instant::now();
        Ok(Self {
            info,
            device,
            queue,
            init: Init {
                instance_ms: crate::ms(start, created),
                adapter_ms: crate::ms(created, selected),
                device_ms: crate::ms(selected, ready),
                pipeline_ms: 0.,
            },
        })
    }
}
impl Gpu {
    pub fn new(context: ContextGpu, scene: &crate::scene::Scene) -> Result<Self> {
        let atlas = &scene.atlas;
        let count = scene.sections();
        let ContextGpu {
            info,
            device,
            queue,
            mut init,
        } = context;
        ensure!(
            atlas.width.max(atlas.height) <= device.limits().max_texture_dimension_2d,
            "atlas exceeds device limits"
        );
        let ready = Instant::now();
        let camera = device.create_buffer(&BufferDescriptor {
            label: Some("camera"),
            size: 144,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let output = texture(
            &device,
            "composited image",
            TextureFormat::Rgba8Unorm,
            SIZE,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
        );
        let readback = device.create_buffer(&BufferDescriptor {
            label: Some("RGBA readback"),
            size: u64::from(STRIDE * HEIGHT),
            usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let passes = make_passes(&device, &queue, &camera, &output, atlas);
        init.pipeline_ms = crate::ms(ready, Instant::now());
        let offsets: Vec<_> = (0..count)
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
            device,
            queue,
            camera,
            passes,
            output,
            readback,
            sections,
            origins,
            indices: None,
        })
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
        if n == 0
            || self
                .indices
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
        self.indices = Some(self.device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("shared quad indices"),
            contents: bytemuck::cast_slice(&indices),
            usage: BufferUsages::INDEX,
        }));
    }

    pub fn replace(&mut self, id: usize, mesh: SectionMesh) {
        let section = &mut self.sections[id];
        Geometry::update(
            &mut section.opaque,
            &mesh.opaque,
            &self.device,
            &self.queue,
            section.origin,
        );
        Geometry::update(
            &mut section.glass,
            &mesh.glass,
            &self.device,
            &self.queue,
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

    pub fn submit(
        &self,
        matrices: &[[f32; 16]; 2],
        lighting: [f32; 4],
        cull: Cull,
    ) -> Result<(SubmissionIndex, DrawStats)> {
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
        self.queue
            .write_buffer(&self.camera, 128, bytemuck::cast_slice(&lighting));
        self.queue
            .write_buffer(&self.camera, 0, bytemuck::cast_slice(matrices));
        let mut encoder = self
            .device
            .create_command_encoder(&CommandEncoderDescriptor {
                label: Some("offscreen frame"),
            });
        for step in &self.passes {
            let mut pass = step.begin(&mut encoder);
            if step.stage == Stage::Composite {
                pass.draw(0..3, 0..1);
            } else {
                let Some(indices) = &self.indices else {
                    continue;
                };
                pass.set_index_buffer(indices.slice(..), IndexFormat::Uint32);
                pass.set_vertex_buffer(1, self.origins.slice(..));
                for &(id, geometry) in &draws[usize::from(step.stage != Stage::Opaque)] {
                    geometry.draw(&mut pass, id);
                }
            }
        }
        encoder.copy_texture_to_buffer(
            self.output.as_image_copy(),
            TexelCopyBufferInfo {
                buffer: &self.readback,
                layout: TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(STRIDE),
                    rows_per_image: Some(HEIGHT),
                },
            },
            SIZE,
        );
        self.queue
            .submit([encoder.finish()])
            .map(|s| (s, stats))
            .context("GPU submission failed")
    }

    // Wait for the submitted image, including the device->host copy, before timing PNG encoding.
    pub fn pixels(&self, index: SubmissionIndex) -> Result<Vec<u8>> {
        let (tx, rx) = mpsc::sync_channel(1);
        let slice = self.readback.slice(..);
        slice.map_async(MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
        let timeout = Duration::from_secs(30);
        self.device.poll(PollType::Wait {
            submission_index: Some(index),
            timeout: Some(timeout),
        })?;
        rx.recv_timeout(timeout)??;
        let bytes = slice.get_mapped_range()?.to_vec();
        self.readback.unmap();
        Ok(bytes)
    }
}
