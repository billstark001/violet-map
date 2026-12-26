//! The five rendering passes. Only bind resources read by the current pass:
//! in particular a depth/bin attachment cannot also be sampled while writing it.
use violet_core::world::Vertex;
use wgpu::*;

#[derive(Clone, Copy, PartialEq)]
pub enum Stage {
    Opaque,
    Bounds,
    Bins,
    Color,
    // Only the final pass has a per-frame destination (e.g. a canvas).
    Composite(TextureFormat),
}

impl Stage {
    pub fn fullscreen(self) -> bool {
        matches!(self, Self::Composite(_))
    }

    fn entry(self) -> &'static str {
        match self {
            Self::Opaque => "fs_opaque",
            Self::Bounds => "fs_bounds",
            Self::Bins => "fs_bins",
            Self::Color => "fs_color",
            Self::Composite(_) => "fs_composite",
        }
    }

    fn blending(self) -> Option<BlendState> {
        let operation = match self {
            Self::Opaque | Self::Composite(_) => return None,
            Self::Bounds => BlendOperation::Max,
            Self::Bins | Self::Color => BlendOperation::Add,
        };
        let component = BlendComponent {
            src_factor: BlendFactor::One,
            dst_factor: BlendFactor::One,
            operation,
        };
        Some(BlendState {
            color: component,
            alpha: component,
        })
    }

    fn clear(self) -> Color {
        match self {
            Self::Opaque => Color {
                r: 213.0 / 255.0,
                g: 231.0 / 255.0,
                b: 240.0 / 255.0,
                a: 1.0,
            },
            Self::Bounds => Color {
                r: -1e20,
                g: 0.0,
                b: -1.0,
                a: 0.0,
            },
            _ => Color::TRANSPARENT,
        }
    }
}

pub struct Pass {
    pub stage: Stage,
    pipeline: RenderPipeline,
    layout: BindGroupLayout,
    inputs: Vec<(u32, TextureView)>,
    targets: Vec<TextureView>,
    depth: Option<TextureView>,
}

impl Pass {
    pub fn create(
        device: &Device,
        shader: &ShaderModule,
        stage: Stage,
        inputs: &[(u32, &TextureView)],
        outputs: &[TextureView],
        depth: Option<TextureView>,
    ) -> Self {
        let label = Some(stage.entry());
        let fullscreen = stage.fullscreen();
        let mut layout_entries = Vec::new();
        if !fullscreen {
            layout_entries.push(BindGroupLayoutEntry {
                binding: 10,
                visibility: ShaderStages::VERTEX,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            });
            layout_entries.push(BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::VERTEX_FRAGMENT,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            });
        }
        let atlas = (!fullscreen).then_some(1);
        for binding in atlas.into_iter().chain(inputs.iter().map(|&(id, _)| id)) {
            let sample_type = if binding == 2 {
                TextureSampleType::Depth
            } else {
                TextureSampleType::Float { filterable: false }
            };
            layout_entries.push(BindGroupLayoutEntry {
                binding,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Texture {
                    multisampled: false,
                    view_dimension: TextureViewDimension::D2,
                    sample_type,
                },
                count: None,
            });
        }
        let group_layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label,
            entries: &layout_entries,
        });
        let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
            label,
            bind_group_layouts: &[Some(&group_layout)],
            ..Default::default()
        });
        let destination = match stage {
            Stage::Composite(format) => Some(format),
            _ => None,
        };
        let formats = outputs
            .iter()
            .map(|target| target.texture().format())
            .chain(destination)
            .map(|format| {
                Some(ColorTargetState {
                    format,
                    blend: stage.blending(),
                    write_mask: ColorWrites::ALL,
                })
            })
            .collect::<Vec<_>>();
        let vertex_layout = [
            Some(VertexBufferLayout {
                array_stride: size_of::<Vertex>() as u64,
                step_mode: VertexStepMode::Vertex,
                attributes: &vertex_attr_array![0=>Uint16x4,1=>Unorm8x4,2=>Float32x2,4=>Unorm8x2,5=>Uint8x2],
            }),
            Some(VertexBufferLayout {
                array_stride: 12,
                step_mode: VertexStepMode::Instance,
                attributes: &vertex_attr_array![3=>Float32x3],
            }),
        ];
        let pipeline = device.create_render_pipeline(&RenderPipelineDescriptor {
            label,
            layout: Some(&layout),
            vertex: VertexState {
                module: shader,
                entry_point: Some(if fullscreen {
                    "vs_fullscreen"
                } else {
                    "vs_scene"
                }),
                buffers: if fullscreen { &[] } else { &vertex_layout },
                compilation_options: Default::default(),
            },
            primitive: PrimitiveState {
                cull_mode: (!fullscreen).then_some(Face::Back),
                ..Default::default()
            },
            depth_stencil: depth.as_ref().map(|view| DepthStencilState {
                format: view.texture().format(),
                depth_write_enabled: Some(true),
                depth_compare: Some(CompareFunction::LessEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(FragmentState {
                module: shader,
                entry_point: Some(stage.entry()),
                targets: &formats,
                compilation_options: Default::default(),
            }),
            multiview_mask: None,
            cache: None,
        });
        Self {
            stage,
            pipeline,
            layout: group_layout,
            inputs: inputs
                .iter()
                .map(|&(id, view)| (id, view.clone()))
                .collect(),
            targets: outputs.to_vec(),
            depth,
        }
    }

    /// Each scene binds its own atlas against the same compiled pipeline.
    pub fn bind(
        &self,
        device: &Device,
        camera: &Buffer,
        sprites: &Buffer,
        atlas: &TextureView,
    ) -> BindGroup {
        let mut entries = Vec::with_capacity(self.inputs.len() + 3);
        if !self.stage.fullscreen() {
            entries.extend([
                BindGroupEntry {
                    binding: 0,
                    resource: camera.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::TextureView(atlas),
                },
                BindGroupEntry {
                    binding: 10,
                    resource: sprites.as_entire_binding(),
                },
            ]);
        }
        entries.extend(self.inputs.iter().map(|(binding, view)| BindGroupEntry {
            binding: *binding,
            resource: BindingResource::TextureView(view),
        }));
        device.create_bind_group(&BindGroupDescriptor {
            label: Some(self.stage.entry()),
            layout: &self.layout,
            entries: &entries,
        })
    }

    pub fn begin<'a>(
        &self,
        encoder: &'a mut CommandEncoder,
        group: &BindGroup,
        destination: &TextureView,
    ) -> RenderPass<'a> {
        let targets = if self.stage.fullscreen() {
            std::slice::from_ref(destination)
        } else {
            &self.targets
        };
        let colors = targets
            .iter()
            .map(|view| {
                Some(RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(self.stage.clear()),
                        store: StoreOp::Store,
                    },
                })
            })
            .collect::<Vec<_>>();
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some(self.stage.entry()),
            color_attachments: &colors,
            depth_stencil_attachment: self.depth.as_ref().map(|view| {
                RenderPassDepthStencilAttachment {
                    view,
                    depth_ops: Some(Operations {
                        load: LoadOp::Clear(1.0),
                        store: StoreOp::Store,
                    }),
                    stencil_ops: None,
                }
            }),
            ..Default::default()
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, group, &[]);
        pass
    }
}
