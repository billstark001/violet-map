//! WebGPU presentation for streaming world meshes. The five passes and
//! bounded transparency integrator are also used by the native renderer.
mod geometry;
mod textures;
pub use crate::pipeline::Phase;
use crate::{
    culling::Frustum,
    gpu::ContextGpu,
    overlay::Overlays,
    pipeline::{Material, PHASES, Pipelines, oit_shader},
    sky::Sky,
    targets::Targets,
};
use anyhow::{Context, Result, bail, ensure};
pub use geometry::MapMesh;
use geometry::{Geometry, MapVertex};
use glam::Mat4;
use std::{
    collections::BTreeMap,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    task::{Poll, Waker},
};
use textures::MapImage;
pub(crate) use textures::Textures;
use violet_core::atlas::Atlas;
use web_sys::HtmlCanvasElement;
use wgpu::*;

pub struct MapFrame {
    pub projection: [f32; 16],
    /// Camera rotation plus the rotated residual (f32 eye minus precise eye).
    /// The GPU subtracts the f32 eye from each instance origin before adding
    /// local positions so distant voxels retain sub-block movement.
    pub view: [f32; 16],
    pub camera: [f32; 3],
    pub lighting: crate::lightmap::Lighting,
    pub tick: u32,
    pub fog: [f32; 4],
    pub environment: [f32; 4],
    pub debug_sources: bool,
    pub sky: [f32; 4],
    pub horizon: [f32; 4],
    pub time: f32,
    pub clear: [f32; 4],
}

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniforms {
    view_proj: [f32; 16],
    inv_proj: [f32; 16],
    tick: [u32; 4],
    eye: [f32; 4],
    fog: [f32; 4],
    environment: [f32; 4],
    viewport: [f32; 4],
    mask_rect: [f32; 4],
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MapStats {
    pub width: u32,
    pub height: u32,
    pub buffer_bytes: u64,
    pub materials: u32,
    pub transparent_draws: u32,
    pub batches: u32,
    pub resident_batches: u32,
    pub textures: u32,
    pub triangles: u32,
    pub pass_triangles: u32,
    pub atomic_bounds: bool,
    pub context_lost: bool,
}

pub struct MapGpu {
    pub sky: Sky,
    pub overlays: Overlays,
    device: Device,
    queue: Queue,
    surface: Surface<'static>,
    config: SurfaceConfiguration,
    lost: Arc<AtomicBool>,
    pipelines: Pipelines,
    targets: Targets,
    groups: [BindGroup; 5],
    camera: Buffer,
    lightmap: crate::lightmap::Lightmap,
    sprites: Buffer,
    mask: TextureView,
    textures: Rc<Textures>,
    atlas: MapImage,
    tiles: BTreeMap<u32, MapImage>,
    geometry: Geometry,
}

impl Drop for MapGpu {
    fn drop(&mut self) {
        // Each map opens its own device and never retains mapped buffer views.
        // WebGPU handles otherwise wait for the browser's garbage collector.
        if !self.lost() {
            self.device.destroy();
        }
    }
}

pub(crate) fn shader(device: &Device, material: &str, atomic: bool) -> ShaderModule {
    oit_shader(
        device,
        &[include_str!("map/camera.wgsl"), "\n", material].concat(),
        atomic,
    )
}

impl MapGpu {
    /// force_atomic is for comparing the two full-precision depth paths on
    /// the same adapter; browsers without float32-blendable select it directly.
    pub async fn new(
        canvas: HtmlCanvasElement,
        width: u32,
        height: u32,
        atlas: &Atlas,
        mipmaps: bool,
        high: bool,
        force_atomic: bool,
    ) -> Result<Self> {
        let context = ContextGpu::canvas(canvas, width, height, high, force_atomic).await?;
        let (device, queue, surface, atomic) = (
            context.device,
            context.queue,
            context.surface,
            context.atomic,
        );
        let config = surface
            .get_configuration()
            .context("WebGPU canvas not configured")?;
        let lost = Arc::new(AtomicBool::new(false));
        let flag = lost.clone();
        device.set_device_lost_callback(move |_, _| flag.store(true, Ordering::Release));
        let validation = device.push_error_scope(ErrorFilter::Validation);
        let textures = Rc::new(Textures::new(&device, mipmaps));
        let (atlas, sprites) = textures.atlas(&device, &queue, atlas)?;
        let camera = device.create_buffer(&BufferDescriptor {
            label: Some("map camera"),
            size: size_of::<Uniforms>() as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let module = shader(&device, include_str!("map/terrain.wgsl"), atomic);
        let vertices = [
            Some(VertexBufferLayout {
                array_stride: size_of::<MapVertex>() as u64,
                step_mode: VertexStepMode::Vertex,
                attributes: &vertex_attr_array![0=>Uint16x4,1=>Uint16x2,2=>Unorm16x4,3=>Unorm8x4,4=>Unorm8x2,5=>Uint8x2],
            }),
            Some(VertexBufferLayout {
                array_stride: 12,
                step_mode: VertexStepMode::Instance,
                attributes: &vertex_attr_array![6=>Float32x3],
            }),
        ];
        let pipelines = Pipelines::new(
            &device,
            config.format,
            atomic,
            &module,
            crate::pipeline::Extra::Map(&textures.layout),
            &vertices,
        );
        let targets = Targets::new(&device, crate::targets::bounded_size(width, height), atomic);
        let sky = Sky::new(&device, TextureFormat::Rgba8Unorm);
        let overlays = Overlays::new(
            &device,
            &queue,
            &pipelines.layout,
            config.format,
            atomic,
            textures.clone(),
        );
        let mask = overlays.mask().0.clone();
        let lightmap = crate::lightmap::Lightmap::new(&device);
        let groups = pipelines.bind(
            &device,
            &targets,
            &camera,
            &sprites,
            &lightmap,
            Material::Map(&mask, &textures.linear),
        );
        if let Some(err) = validation.pop().await {
            bail!("WebGPU initialization failed: {err}");
        }
        Ok(Self {
            device,
            queue,
            surface,
            config,
            lost,
            pipelines,
            targets,
            groups,
            lightmap,
            camera,
            sprites,
            mask,
            textures,
            atlas,
            tiles: BTreeMap::new(),
            geometry: Geometry::default(),
            sky,
            overlays,
        })
    }

    fn rebind(&mut self) {
        self.mask = self.overlays.mask().0.clone();
        self.groups = self.pipelines.bind(
            &self.device,
            &self.targets,
            &self.camera,
            &self.sprites,
            &self.lightmap,
            Material::Map(&self.mask, &self.textures.linear),
        );
    }

    pub fn device(&self) -> &Device {
        &self.device
    }
    pub fn lost(&self) -> bool {
        self.lost.load(Ordering::Acquire)
    }

    pub fn resize(&mut self, width: u32, height: u32) -> Result<()> {
        let limit = self.device.limits().max_texture_dimension_2d;
        ensure!(
            (1..=limit).contains(&width) && (1..=limit).contains(&height),
            "invalid canvas size {width}x{height}"
        );
        if self.config.width == width && self.config.height == height {
            return Ok(());
        }
        self.config.width = width;
        self.config.height = height;
        self.surface.configure(&self.device, &self.config);
        let size = crate::targets::bounded_size(width, height);
        if self.targets.depth.texture().size() != size {
            self.targets.destroy();
            self.targets = Targets::new(&self.device, size, self.targets.atomic.is_some());
            self.rebind();
        }
        Ok(())
    }

    pub fn atlas(&mut self, atlas: &Atlas) -> Result<()> {
        let (image, sprites) = self.textures.atlas(&self.device, &self.queue, atlas)?;
        self.atlas = image;
        self.sprites.destroy();
        self.sprites = sprites;
        self.rebind();
        Ok(())
    }
    pub fn texture(&mut self, id: u32, width: u32, height: u32, rgba: &[u8]) -> Result<()> {
        let image = self
            .textures
            .upload(&self.device, &self.queue, width, height, rgba, false)?;
        self.tiles.insert(id, image);
        Ok(())
    }
    pub fn remove_texture(&mut self, id: u32) {
        self.tiles.remove(&id);
    }
    pub fn put(
        &mut self,
        id: u32,
        origin: [f32; 3],
        transparent: bool,
        mesh: MapMesh<'_>,
        texture: Option<u32>,
    ) -> Result<()> {
        self.geometry.put(
            &self.device,
            &self.queue,
            id,
            origin,
            transparent,
            mesh,
            texture,
        )
    }
    pub fn visible(&mut self, id: u32, visible: bool) {
        self.geometry.visible(id, visible);
    }
    pub fn remove(&mut self, id: u32) {
        self.geometry.remove(id);
    }

    /// Await the queue fence only for explicit timing/capture requests.
    /// The WebGPU event loop must continue to run while the fence is pending.
    pub fn wait(&self) -> impl std::future::Future<Output = Result<()>> + use<> {
        let queue = self.queue.clone();
        let lost = self.lost.clone();
        async move {
            ensure!(!lost.load(Ordering::Acquire), "WebGPU device lost");
            let signal = Arc::new(Mutex::new((false, None::<Waker>)));
            let finished = signal.clone();
            queue.on_submitted_work_done(move || {
                let waker = {
                    let mut state = finished.lock().unwrap();
                    state.0 = true;
                    state.1.take()
                };
                if let Some(w) = waker {
                    w.wake();
                }
            });
            std::future::poll_fn(|cx| {
                let mut state = signal.lock().unwrap();
                if state.0 {
                    Poll::Ready(())
                } else {
                    state.1 = Some(cx.waker().clone());
                    Poll::Pending
                }
            })
            .await;
            ensure!(!lost.load(Ordering::Acquire), "WebGPU device lost");
            Ok(())
        }
    }

    pub fn render(&mut self, frame: &MapFrame) -> Result<MapStats> {
        ensure!(!self.lost(), "WebGPU device lost");
        let proj = Mat4::from_cols_array(&frame.projection);
        let inv_proj = proj.inverse();
        let matrix = proj * Mat4::from_cols_array(&frame.view);
        ensure!(
            inv_proj.is_finite()
                && matrix.is_finite()
                && frame.camera.iter().all(|v| v.is_finite()),
            "invalid map camera"
        );
        let view_proj = matrix.to_cols_array();
        self.geometry.prepare(
            &self.device,
            &self.queue,
            frame.camera.into(),
            Frustum::new(&view_proj),
            &self.tiles,
        );
        let transparent_draws = self.geometry.glass() + self.overlays.transparent_draws();
        let (mask, mask_rect) = self.overlays.mask();
        if mask != &self.mask {
            self.rebind();
        }
        let size = self.targets.depth.texture().size();
        let width = size.width;
        let height = size.height;
        let [x, y, z] = frame.camera;
        self.lightmap.update(&self.queue, frame.lighting);
        let params = Uniforms {
            view_proj,
            inv_proj: inv_proj.to_cols_array(),
            tick: [frame.tick, u32::from(frame.debug_sources), 0, 0],
            eye: [x, y, z, if transparent_draws != 0 { 1. } else { 0. }],
            fog: frame.fog,
            environment: frame.environment,
            mask_rect,
            viewport: [
                self.config.width as f32,
                self.config.height as f32,
                width as f32,
                height as f32,
            ],
        };
        self.queue
            .write_buffer(&self.camera, 0, bytemuck::bytes_of(&params));
        self.sky.update(&self.queue, frame);
        let image = match self.surface.get_current_texture() {
            CurrentSurfaceTexture::Success(image) | CurrentSurfaceTexture::Suboptimal(image) => {
                image
            }
            status => bail!("Cannot acquire WebGPU canvas texture: {status:?}"),
        };
        let destination = image.texture.create_view(&Default::default());
        let mut encoder = self
            .device
            .create_command_encoder(&CommandEncoderDescriptor {
                label: Some("Violet map"),
            });
        let [r, g, b, a] = frame.clear.map(f64::from);
        for stage in PHASES {
            if transparent_draws == 0 && !matches!(stage, Phase::Opaque | Phase::Composite) {
                continue;
            }
            let mut pass =
                self.targets
                    .begin(stage, &mut encoder, &destination, Color { r, g, b, a });
            if stage == Phase::Opaque {
                self.sky.draw(&mut pass);
            }
            let pipeline = &self.pipelines.phases[stage as usize];
            pass.set_bind_group(0, &self.groups[stage as usize], &[]);
            match stage {
                Phase::Opaque => {
                    self.geometry
                        .draw(&mut pass, 0, &self.atlas.group, &self.tiles, pipeline);
                    self.geometry.draw(
                        &mut pass,
                        1,
                        &self.atlas.group,
                        &self.tiles,
                        self.pipelines.top.as_ref().unwrap(),
                    );
                }
                Phase::Composite => {
                    pass.set_pipeline(pipeline);
                    pass.draw(0..3, 0..1);
                }
                _ => self
                    .geometry
                    .draw(&mut pass, 2, &self.atlas.group, &self.tiles, pipeline),
            }
            self.overlays.draw(
                &mut pass,
                if stage == Phase::Composite {
                    Phase::Foreground
                } else {
                    stage
                },
            );
        }
        self.queue.submit([encoder.finish()]);
        self.queue.present(image);
        let atomic_bounds = self.targets.atomic.is_some();
        let (images, meshes) = self.overlays.counts();
        Ok(MapStats {
            width,
            height,
            buffer_bytes: u64::from(width)
                * u64::from(height)
                * if atomic_bounds { 60 } else { 64 },
            materials: (1 + self.tiles.len() + images) as u32,
            transparent_draws,
            batches: self.geometry.batches(),
            triangles: self.geometry.triangles,
            pass_triangles: self.geometry.triangles + 2 * self.geometry.glass_triangles,
            resident_batches: (self.geometry.len() + meshes) as u32,
            textures: (1 + self.tiles.len() + images + self.sky.textures()) as u32,
            atomic_bounds,
            context_lost: self.lost(),
        })
    }
}
