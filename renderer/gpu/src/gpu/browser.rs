//! The canvas owns the composite target for a single frame. Intermediate
//! textures, meshes, bindings and pipelines stay resident across frames.
use super::{ContextGpu, Gpu, HEIGHT, Init, WIDTH};
use crate::culling::{Cull, DrawStats};
use anyhow::{Context, Result, bail, ensure};
use web_sys::HtmlCanvasElement;
use wgpu::{
    Backends, CurrentSurfaceTexture, Features, Instance, InstanceDescriptor, PowerPreference,
    RequestAdapterOptions, SurfaceTarget,
};

pub(super) fn now() -> f64 {
    web_sys::window()
        .and_then(|window| window.performance())
        .map_or(0., |performance| performance.now())
}

impl ContextGpu {
    /// Open a WebGPU canvas at the same resolution as the native renderer.
    pub async fn browser(canvas: HtmlCanvasElement) -> Result<Self> {
        let start = now();
        let instance = Instance::new(InstanceDescriptor {
            backends: Backends::BROWSER_WEBGPU,
            ..InstanceDescriptor::new_without_display_handle()
        });
        let created = now();
        let adapter = instance
            .request_adapter(&RequestAdapterOptions {
                power_preference: PowerPreference::HighPerformance,
                ..Default::default()
            })
            .await
            .context("No WebGPU adapter available. Use a secure context (HTTPS or localhost)")?;
        // Adapter-specific native format features cannot be requested on the web.
        ensure!(
            adapter.features().contains(Features::FLOAT32_BLENDABLE),
            "WebGPU float32-blendable is required for full-precision OIT depth bounds"
        );
        let info = adapter.get_info();
        let descriptor = Self::device_descriptor(&adapter, &info)?;
        let selected = now();
        let (device, queue) = adapter.request_device(&descriptor).await?;
        let surface = instance
            .create_surface(SurfaceTarget::Canvas(canvas))
            .context("Cannot acquire WebGPU canvas context")?;
        // wgpu chooses navigator.gpu.getPreferredCanvasFormat() first. Our WGSL
        // already writes display-space colors, so no sRGB conversion is needed.
        let config = surface
            .get_default_config(&adapter, WIDTH, HEIGHT)
            .context("WebGPU canvas has no compatible presentation format")?;
        surface.configure(&device, &config);
        Ok(Self {
            info,
            device,
            queue,
            surface,
            init: Init {
                instance_ms: created - start,
                adapter_ms: selected - created,
                device_ms: now() - selected,
                pipeline_ms: 0.,
            },
        })
    }
}

impl Gpu {
    /// Draw to the current canvas texture without a GPU-to-CPU copy or wait.
    pub fn present(
        &self,
        matrices: &[[f32; 16]; 2],
        lighting: [f32; 4],
        cull: Cull,
    ) -> Result<DrawStats> {
        let shared = &self.shared;
        let frame = match shared.surface.get_current_texture() {
            CurrentSurfaceTexture::Success(frame) | CurrentSurfaceTexture::Suboptimal(frame) => {
                frame
            }
            status => bail!("Cannot acquire WebGPU canvas texture: {status:?}"),
        };
        let view = frame.texture.create_view(&Default::default());
        let (encoder, stats) = self.encode(matrices, lighting, cull, &view);
        // Only native backends return a submission index. WebGPU dispatches
        // validation failures through the device's error handler.
        shared.queue.submit([encoder.finish()]);
        shared.queue.present(frame);
        Ok(stats)
    }
}
