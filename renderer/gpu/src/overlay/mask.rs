//! Precompose ordered top-view fills in XZ once per layout or scene change.
//! Standard source-over into transparent black stores premultiplied RGB.
use super::*;

const SHADER: &str = r#"
@group(0) @binding(0) var<uniform> rect: vec4f;
struct Fill {
    @builtin(position) clip: vec4f,
    @location(0) color: vec4f,
}
@vertex fn vs(@location(0) local:vec2f,@location(1) origin:vec2f,@location(2) color:vec4f)->Fill{
    let uv = ((origin - rect.xy) + local) * rect.zw;
    return Fill(vec4f(uv.x*2.0-1.0, 1.0-uv.y*2.0, 0.0, 1.0), color);
}
@fragment fn fs(v:Fill)->@location(0) vec4f { return v.color; }
"#;

pub(super) struct Polygon {
    vertex: Buffer,
    index: Buffer,
    count: u32,
}
impl Polygon {
    pub(super) fn new(
        device: &Device,
        positions: &[f32],
        indices: &[u32],
        origin: [f32; 2],
        color: [f32; 4],
    ) -> Result<Self> {
        ensure!(
            positions.len() >= 9 && indices.iter().all(|&i| (i as usize) < positions.len() / 3),
            "invalid area mask"
        );
        let vertices: Vec<[f32; 8]> = positions
            .as_chunks::<3>()
            .0
            .iter()
            .map(|p| {
                [
                    p[0], p[2], origin[0], origin[1], color[0], color[1], color[2], color[3],
                ]
            })
            .collect();
        Ok(Self {
            vertex: device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some("area polygon"),
                contents: cast_slice(&vertices),
                usage: BufferUsages::VERTEX,
            }),
            index: device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some("area indices"),
                contents: cast_slice(indices),
                usage: BufferUsages::INDEX,
            }),
            count: indices.len() as u32,
        })
    }
}

pub(super) struct Mask {
    pipeline: OnceCell<RenderPipeline>,
    rect: Buffer,
    active: Option<(TextureView, [f32; 4])>,
}
impl Mask {
    pub(super) fn new(device: &Device) -> Self {
        Self {
            pipeline: OnceCell::new(),
            rect: device.create_buffer(&BufferDescriptor {
                label: Some("area mask bounds"),
                size: 16,
                usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            active: None,
        }
    }
    pub(super) fn view(&self) -> Option<(&TextureView, [f32; 4])> {
        self.active.as_ref().map(|(v, b)| (v, *b))
    }
    pub(super) fn update<'a>(
        &mut self,
        device: &Device,
        queue: &Queue,
        width: u32,
        height: u32,
        mut bounds: [f32; 4],
        polygons: impl Iterator<Item = &'a Polygon>,
    ) -> Result<()> {
        if width == 0 || height == 0 {
            self.active = None;
            return Ok(());
        }
        ensure!(
            width.max(height) <= device.limits().max_texture_dimension_2d
                && bounds[2] > 0.
                && bounds[3] > 0.,
            "invalid mask dimensions"
        );
        bounds[2] = bounds[2].recip();
        bounds[3] = bounds[3].recip();
        let label = Some("area mask");
        let format = TextureFormat::Rgba8Unorm;
        if self
            .active
            .as_ref()
            .is_none_or(|(v, _)| v.texture().width() != width || v.texture().height() != height)
        {
            let target = device.create_texture(&TextureDescriptor {
                label,
                size: Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format,
                usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            self.active = Some((target.create_view(&Default::default()), bounds));
        }
        let (view, rect) = self.active.as_mut().unwrap();
        *rect = bounds;
        queue.write_buffer(&self.rect, 0, cast_slice(&bounds));
        let pipeline = self.pipeline.get_or_init(|| {
            let shader = device.create_shader_module(ShaderModuleDescriptor {
                label,
                source: ShaderSource::Wgsl(SHADER.into()),
            });
            device.create_render_pipeline(&RenderPipelineDescriptor {
                label,
                layout: None,
                vertex: VertexState {
                    module: &shader,
                    entry_point: Some("vs"),
                    buffers: &[Some(VertexBufferLayout {
                        array_stride: 32,
                        step_mode: VertexStepMode::Vertex,
                        attributes: &vertex_attr_array![0=>Float32x2,1=>Float32x2,2=>Float32x4],
                    })],
                    compilation_options: Default::default(),
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(FragmentState {
                    module: &shader,
                    entry_point: Some("fs"),
                    targets: &[Some(ColorTargetState {
                        format,
                        blend: Some(BlendState::ALPHA_BLENDING),
                        write_mask: ColorWrites::ALL,
                    })],
                    compilation_options: Default::default(),
                }),
                multiview_mask: None,
                cache: None,
            })
        });
        let group = device.create_bind_group(&BindGroupDescriptor {
            label,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[BindGroupEntry {
                binding: 0,
                resource: self.rect.as_entire_binding(),
            }],
        });
        let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor { label });
        {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label,
                color_attachments: &[Some(RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(Color::TRANSPARENT),
                        store: StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &group, &[]);
            for poly in polygons {
                pass.set_vertex_buffer(0, poly.vertex.slice(..));
                pass.set_index_buffer(poly.index.slice(..), IndexFormat::Uint32);
                pass.draw_indexed(0..poly.count, 0, 0..1);
            }
        }
        queue.submit([encoder.finish()]);
        Ok(())
    }
}
