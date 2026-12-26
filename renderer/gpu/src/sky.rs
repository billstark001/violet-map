//! Draw sky into the opaque target before any geometry or transparency.
use crate::map::MapFrame;
use anyhow::{Result, ensure};
use glam::{Mat4, Vec3};
use wgpu::{
    util::{DeviceExt, TextureDataOrder},
    *,
};

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    clip: [f32; 16],
    inverse: [f32; 16],
    top: [f32; 4],
    horizon: [f32; 4],
    sun: [f32; 4],
}
type Upload = (u32, u32, Vec<u8>);
pub struct Sky {
    device: Device,
    pipeline: RenderPipeline,
    params: Buffer,
    images: [TextureView; 2],
    bindings: BindGroup,
    visible: bool,
    stars: bool,
    pending: [Option<Upload>; 2],
    supplied: [bool; 2],
}
fn image(
    device: &Device,
    queue: Option<&Queue>,
    width: u32,
    height: u32,
    bytes: &[u8],
) -> TextureView {
    let desc = TextureDescriptor {
        label: Some("sky"),
        size: Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format: TextureFormat::Rgba8Unorm,
        usage: TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    };
    let texture = match queue {
        Some(q) => device.create_texture_with_data(q, &desc, TextureDataOrder::default(), bytes),
        None => device.create_texture(&desc),
    };
    texture.create_view(&Default::default())
}
fn bind(
    device: &Device,
    pipeline: &RenderPipeline,
    params: &Buffer,
    images: &[TextureView; 2],
) -> BindGroup {
    device.create_bind_group(&BindGroupDescriptor {
        label: Some("sky"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            BindGroupEntry {
                binding: 0,
                resource: params.as_entire_binding(),
            },
            BindGroupEntry {
                binding: 1,
                resource: BindingResource::TextureView(&images[0]),
            },
            BindGroupEntry {
                binding: 2,
                resource: BindingResource::TextureView(&images[1]),
            },
        ],
    })
}
impl Sky {
    pub fn new(device: &Device, format: TextureFormat) -> Self {
        let shader = device.create_shader_module(include_wgsl!("sky.wgsl"));
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("sky"),
            layout: None,
            vertex: VertexState {
                module: &shader,
                entry_point: Some("vertex"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            primitive: Default::default(),
            depth_stencil: Some(DepthStencilState {
                format: TextureFormat::Depth32Float,
                depth_write_enabled: Some(false),
                depth_compare: Some(CompareFunction::Always),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(FragmentState {
                module: &shader,
                entry_point: Some("fragment"),
                targets: &[Some(ColorTargetState {
                    format,
                    blend: Some(BlendState::ALPHA_BLENDING),
                    write_mask: ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            multiview_mask: None,
            cache: None,
        });
        let params = device.create_buffer(&BufferDescriptor {
            label: Some("sky"),
            size: size_of::<Params>() as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let blank = image(device, None, 1, 1, &[]);
        let images = [blank.clone(), blank];
        let bindings = bind(device, &pipeline, &params, &images);
        Self {
            device: device.clone(),
            pipeline,
            params,
            images,
            bindings,
            visible: false,
            stars: false,
            pending: [None, None],
            supplied: [false; 2],
        }
    }
    pub fn set(&mut self, moon: bool, w: u32, h: u32, rgba: &[u8]) -> Result<()> {
        let limit = self.device.limits().max_texture_dimension_2d;
        ensure!(
            w > 0 && h > 0 && w <= limit && h <= limit && rgba.len() == (4 * w * h) as usize,
            "invalid sky texture"
        );
        self.supplied[moon as usize] = true;
        self.pending[moon as usize] = Some((w, h, rgba.to_vec()));
        Ok(())
    }
    pub fn textures(&self) -> usize {
        self.supplied.iter().filter(|&&v| v).count()
    }
    pub fn update(&mut self, queue: &Queue, frame: &MapFrame) {
        self.visible = frame.sky[3] > 0.;
        if !self.visible {
            return;
        }
        if self.pending.iter().any(Option::is_some) {
            for (slot, update) in self.images.iter_mut().zip(&mut self.pending) {
                if let Some((w, h, rgba)) = update.take() {
                    *slot = image(&self.device, Some(queue), w, h, &rgba);
                }
            }
            self.bindings = bind(&self.device, &self.pipeline, &self.params, &self.images);
        }
        let mut rotation = Mat4::from_cols_array(&frame.view);
        rotation.w_axis = glam::Vec4::W;
        let clip = Mat4::from_cols_array(&frame.projection) * rotation;
        let (x, y) = (frame.time * std::f32::consts::TAU).sin_cos();
        let mut top = frame.sky;
        top[3] = 0.0017;
        self.stars = frame.horizon[3] < 0.55;
        queue.write_buffer(
            &self.params,
            0,
            bytemuck::bytes_of(&Params {
                clip: clip.to_cols_array(),
                inverse: clip.inverse().to_cols_array(),
                top,
                horizon: frame.horizon,
                sun: Vec3::new(x, y, -0.25).normalize().extend(0.).to_array(),
            }),
        );
    }
    pub fn draw(&self, pass: &mut RenderPass<'_>) {
        if !self.visible {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bindings, &[]);
        pass.draw(0..3, 0..1);
        if self.stars {
            pass.draw(0..6, 1..901);
        }
    }
}
