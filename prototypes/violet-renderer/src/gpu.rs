use crate::{
    pipeline::{Pass, Stage},
    world::{Mesh, SECTION_COUNT, SectionMesh},
};
use anyhow::{Context, Result, ensure};
use std::{
    sync::mpsc,
    time::{Duration, Instant},
};
use wgpu::*;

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
    opaque: Option<Geometry>,
    glass: Option<Geometry>,
    visibility: u64,
}
struct Geometry {
    vertices: Buffer,
    indices: Buffer,
    count: u32,
}

impl Geometry {
    fn update(slot: &mut Option<Self>, mesh: &Mesh, device: &Device, queue: &Queue) {
        if mesh.indices.is_empty() {
            *slot = None;
            return;
        }
        let vertices = bytemuck::cast_slice(&mesh.vertices);
        let indices = bytemuck::cast_slice(&mesh.indices);
        // Small edits normally fit the existing buffers. A camera-only frame never enters here.
        if slot.as_ref().is_none_or(|g| {
            g.vertices.size() < vertices.len() as u64 || g.indices.size() < indices.len() as u64
        }) {
            let allocate = |size: usize, usage| {
                device.create_buffer(&BufferDescriptor {
                    label: Some("section geometry"),
                    size: size.next_power_of_two() as u64,
                    usage: usage | BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            };
            *slot = Some(Self {
                vertices: allocate(vertices.len(), BufferUsages::VERTEX),
                indices: allocate(indices.len(), BufferUsages::INDEX),
                count: 0,
            });
        }
        let geometry = slot.as_mut().unwrap();
        queue.write_buffer(&geometry.vertices, 0, vertices);
        queue.write_buffer(&geometry.indices, 0, indices);
        geometry.count = mesh.indices.len() as u32;
    }

    fn draw(&self, pass: &mut RenderPass<'_>) {
        pass.set_vertex_buffer(0, self.vertices.slice(..));
        pass.set_index_buffer(self.indices.slice(..), IndexFormat::Uint32);
        pass.draw_indexed(0..self.count, 0, 0..1);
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

fn make_passes(device: &Device, queue: &Queue, camera: &Buffer, output: &Texture) -> Vec<Pass> {
    use TextureFormat::{Depth32Float, Rgba8Unorm, Rgba16Float, Rgba32Float};
    let shader = device.create_shader_module(include_wgsl!("oit.wgsl"));
    let extent = Extent3d {
        width: 2,
        height: 1,
        depth_or_array_layers: 1,
    };
    let tex = texture(
        device,
        "brick and glass",
        Rgba8Unorm,
        extent,
        TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
    );
    queue.write_texture(
        tex.as_image_copy(),
        &[204, 183, 151, 255, 43, 130, 168, 150],
        TexelCopyBufferLayout::default(),
        extent,
    );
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
        Pass::create(device, &shader, stage, camera, reads, writes, z)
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

impl Gpu {
    pub async fn new(name: &str, backends: Backends) -> Result<Self> {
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
        let formats = adapter.get_texture_format_features(TextureFormat::Rgba32Float);
        ensure!(
            formats.flags.contains(TextureFormatFeatureFlags::BLENDABLE),
            "{} lacks RGBA32F blending for OIT",
            info.name
        );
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
                ..Default::default()
            })
            .await?;
        let ready = Instant::now();
        let camera = device.create_buffer(&BufferDescriptor {
            label: Some("camera"),
            size: 128,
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
        let passes = make_passes(&device, &queue, &camera, &output);
        let sections = (0..SECTION_COUNT)
            .map(|_| ResidentSection::default())
            .collect();
        Ok(Self {
            info,
            init: Init {
                instance_ms: crate::ms(start, created),
                adapter_ms: crate::ms(created, selected),
                device_ms: crate::ms(selected, ready),
                pipeline_ms: crate::ms(ready, Instant::now()),
            },
            device,
            queue,
            camera,
            passes,
            output,
            readback,
            sections,
        })
    }

    pub fn replace(&mut self, id: usize, mesh: SectionMesh) {
        let section = &mut self.sections[id];
        Geometry::update(&mut section.opaque, &mesh.opaque, &self.device, &self.queue);
        Geometry::update(&mut section.glass, &mesh.glass, &self.device, &self.queue);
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

    pub fn submit(&self, matrices: &[[f32; 16]; 2]) -> Result<SubmissionIndex> {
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
                for section in &self.sections {
                    let slot = if step.stage == Stage::Opaque {
                        &section.opaque
                    } else {
                        &section.glass
                    };
                    if let Some(geometry) = slot {
                        geometry.draw(&mut pass);
                    }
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
