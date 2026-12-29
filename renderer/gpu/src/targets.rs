//! The five phases share the same attachment set across all frontends.
//! Resize replaces attachments and their bind groups, never pipelines.
use crate::{gpu::texture, pipeline::Phase};
use wgpu::*;

// Four optical-thickness attachments are written together. The color sum
// uses the same precision in a separate pass. The browser keeps its existing
// per-pixel memory budget and its optional atomic bounds implementation.
pub(crate) const WIDE_BIN_BYTES: u32 = 4 * 16;

pub(crate) fn wide_bins(info: &AdapterInfo, bytes: u32) -> bool {
    cfg!(windows)
        && info.vendor == 0x8086
        && info.device_type == DeviceType::IntegratedGpu
        && bytes >= WIDE_BIN_BYTES
}

pub(crate) fn blend_format(device: &Device) -> TextureFormat {
    if cfg!(windows)
        && wide_bins(
            &device.adapter_info(),
            device.limits().max_color_attachment_bytes_per_sample,
        )
    {
        return TextureFormat::Rgba32Float;
    }
    TextureFormat::Rgba16Float
}

/// Limit the scene attachments to 192 MiB. The final pass samples them at
/// canvas resolution, preserving the foreground annotations at full DPI.
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn bounded_size(width: u32, height: u32) -> Extent3d {
    let scale = (3_145_728. / (f64::from(width) * f64::from(height)).max(1.))
        .sqrt()
        .min(1.);
    let scaled = |n| ((f64::from(n) * scale) as u32).max(1);
    Extent3d {
        width: scaled(width),
        height: scaled(height),
        depth_or_array_layers: 1,
    }
}

pub(crate) struct Targets {
    pub opaque: TextureView,
    pub depth: TextureView,
    pub empty_depth: TextureView,
    pub bounds: Option<TextureView>,
    pub atomic: Option<Buffer>,
    pub bins: [TextureView; 4],
    pub accumulation: TextureView,
}

impl Targets {
    /// Release the previous frame's large attachments before resizing. Submitted
    /// commands retain their backing memory until the GPU has finished.
    #[cfg(target_arch = "wasm32")]
    pub fn destroy(&self) {
        for view in [
            &self.opaque,
            &self.depth,
            &self.empty_depth,
            &self.accumulation,
        ]
        .into_iter()
        .chain(&self.bins)
        .chain(&self.bounds)
        {
            view.texture().destroy();
        }
        if let Some(buffer) = &self.atomic {
            buffer.destroy();
        }
    }

    pub fn new(device: &Device, size: Extent3d, atomic: bool) -> Self {
        use TextureFormat::{Depth32Float, Rgba8Unorm, Rgba32Float};
        let accumulation = blend_format(device);
        let target = |label: &str, format| {
            texture(
                device,
                label,
                format,
                size,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            )
            .create_view(&Default::default())
        };
        let empty_depth = texture(
            device,
            "unused depth",
            Depth32Float,
            Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
            TextureUsages::TEXTURE_BINDING,
        )
        .create_view(&Default::default());
        Self {
            opaque: target("opaque color", Rgba8Unorm),
            depth: target("opaque depth", Depth32Float),
            empty_depth,
            bounds: (!atomic).then(|| target("glass bounds", Rgba32Float)),
            atomic: atomic.then(|| {
                device.create_buffer(&BufferDescriptor {
                    label: Some("atomic glass bounds"),
                    size: u64::from(size.width) * u64::from(size.height) * 12,
                    usage: BufferUsages::STORAGE | BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            }),
            bins: [0; 4].map(|_| target("optical thickness", accumulation)),
            accumulation: target("glass color sum", accumulation),
        }
    }

    pub fn begin<'a>(
        &self,
        stage: Phase,
        encoder: &'a mut CommandEncoder,
        output: &TextureView,
        background: Color,
    ) -> RenderPass<'a> {
        // A render pass must have an attachment. In atomic mode the bounds
        // pass borrows the color sum with writes disabled and discards it.
        let storage_only = stage == Phase::Bounds && self.atomic.is_some();
        if storage_only && let Some(buffer) = &self.atomic {
            encoder.clear_buffer(buffer, 0, None);
        }
        let views = match stage {
            Phase::Opaque => std::slice::from_ref(&self.opaque),
            Phase::Bounds => {
                std::slice::from_ref(self.bounds.as_ref().unwrap_or(&self.accumulation))
            }
            Phase::Bins => self.bins.as_slice(),
            Phase::Color => std::slice::from_ref(&self.accumulation),
            Phase::Composite => std::slice::from_ref(output),
            Phase::Foreground => unreachable!("draw foreground in the composite pass"),
        };
        let clear = match stage {
            Phase::Opaque => background,
            Phase::Bounds if !storage_only => Color {
                r: -1e20,
                g: -1e20,
                b: -1.,
                a: 0.,
            },
            _ => Color::TRANSPARENT,
        };
        let colors: [Option<RenderPassColorAttachment>; 4] = std::array::from_fn(|i| {
            views.get(i).map(|view| RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Clear(clear),
                    store: if storage_only {
                        StoreOp::Discard
                    } else {
                        StoreOp::Store
                    },
                },
            })
        });
        encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some(stage.entry()),
            color_attachments: &colors[..views.len()],
            depth_stencil_attachment: (stage == Phase::Opaque).then_some(
                RenderPassDepthStencilAttachment {
                    view: &self.depth,
                    depth_ops: Some(Operations {
                        load: LoadOp::Clear(1.),
                        store: StoreOp::Store,
                    }),
                    stencil_ops: None,
                },
            ),
            ..Default::default()
        })
    }
}
