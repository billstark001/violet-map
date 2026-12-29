//! Group zero contains the per-phase targets. Geometry can bind a second
//! group for the map's materials or for a standalone scene's illumination.
use crate::targets::Targets;
use wgpu::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Phase {
    Opaque,
    Bounds,
    Bins,
    Color,
    Composite,
    Foreground,
}

pub const PHASES: [Phase; 5] = [
    Phase::Opaque,
    Phase::Bounds,
    Phase::Bins,
    Phase::Color,
    Phase::Composite,
];

impl Phase {
    pub fn entry(self) -> &'static str {
        match self {
            Self::Opaque | Self::Foreground => "fs_opaque",
            Self::Bounds => "fs_bounds",
            Self::Bins => "fs_bins",
            Self::Color => "fs_color",
            Self::Composite => "fs_composite",
        }
    }

    pub fn targets(
        self,
        format: TextureFormat,
        atomic: bool,
        accumulation: TextureFormat,
    ) -> Vec<Option<ColorTargetState>> {
        let op = |operation| {
            let component = BlendComponent {
                src_factor: BlendFactor::One,
                dst_factor: BlendFactor::One,
                operation,
            };
            Some(BlendState {
                color: component,
                alpha: component,
            })
        };
        let (format, blend) = match self {
            Self::Opaque => (TextureFormat::Rgba8Unorm, None),
            Self::Bounds if atomic => (TextureFormat::Rgba16Float, None),
            Self::Bounds => (TextureFormat::Rgba32Float, op(BlendOperation::Max)),
            Self::Bins | Self::Color => (accumulation, op(BlendOperation::Add)),
            Self::Composite => (format, None),
            Self::Foreground => (format, Some(BlendState::ALPHA_BLENDING)),
        };
        let write_mask = if atomic && self == Self::Bounds {
            ColorWrites::empty()
        } else {
            ColorWrites::ALL
        };
        vec![
            Some(ColorTargetState {
                format,
                blend,
                write_mask
            });
            if self == Self::Bins { 4 } else { 1 }
        ]
    }
}

pub(crate) const VANILLA: &str = concat!(
    include_str!("scene.wgsl"),
    "\n",
    include_str!("vanilla.wgsl")
);

fn oit_source(source: &str, atomic: bool) -> String {
    let bounds = if atomic {
        include_str!("bounds_atomic.wgsl")
    } else {
        include_str!("bounds.wgsl")
    };
    [
        include_str!("lightmap.wgsl"),
        "\n",
        source,
        "\n",
        bounds,
        "\n",
        include_str!("oit.wgsl"),
    ]
    .concat()
}

pub(crate) fn oit_shader(device: &Device, source: &str, atomic: bool) -> ShaderModule {
    device.create_shader_module(ShaderModuleDescriptor {
        label: Some("Violet OIT"),
        source: ShaderSource::Wgsl(oit_source(source, atomic).into()),
    })
}

fn shared_layout(device: &Device, map: bool, atomic: bool) -> BindGroupLayout {
    let mut entries = Vec::new();
    let mut add = |binding, visibility, ty| {
        entries.push(BindGroupLayoutEntry {
            binding,
            visibility,
            ty,
            count: None,
        })
    };
    let buffer = |ty| BindingType::Buffer {
        ty,
        has_dynamic_offset: false,
        min_binding_size: None,
    };
    let texture = |sample_type| BindingType::Texture {
        sample_type,
        view_dimension: TextureViewDimension::D2,
        multisampled: false,
    };
    let float = texture(TextureSampleType::Float { filterable: false });
    add(
        0,
        ShaderStages::VERTEX_FRAGMENT,
        buffer(BufferBindingType::Uniform),
    );
    if !map {
        add(1, ShaderStages::FRAGMENT, float);
    }
    add(2, ShaderStages::FRAGMENT, texture(TextureSampleType::Depth));
    add(
        3,
        ShaderStages::FRAGMENT,
        if atomic {
            buffer(BufferBindingType::Storage { read_only: false })
        } else {
            float
        },
    );
    for id in 4..=7 {
        add(id, ShaderStages::FRAGMENT, float);
    }
    add(
        8,
        ShaderStages::VERTEX,
        texture(TextureSampleType::Float { filterable: true }),
    );
    add(
        9,
        ShaderStages::VERTEX,
        BindingType::Sampler(SamplerBindingType::Filtering),
    );
    add(
        10,
        ShaderStages::VERTEX,
        buffer(BufferBindingType::Storage { read_only: true }),
    );
    if map {
        add(
            11,
            ShaderStages::FRAGMENT,
            texture(TextureSampleType::Float { filterable: true }),
        );
        add(
            12,
            ShaderStages::FRAGMENT,
            BindingType::Sampler(SamplerBindingType::Filtering),
        );
    }
    device.create_bind_group_layout(&BindGroupLayoutDescriptor {
        label: Some("Violet frame"),
        entries: &entries,
    })
}

pub(crate) struct Pipelines {
    pub layout: BindGroupLayout,
    pub phases: [RenderPipeline; 5],
    #[cfg(target_arch = "wasm32")]
    pub top: Option<RenderPipeline>,
}

pub(crate) enum Extra<'a> {
    None,
    #[cfg(target_arch = "wasm32")]
    Map(&'a BindGroupLayout),
    #[cfg(not(target_arch = "wasm32"))]
    Daylight(&'a BindGroupLayout),
}

impl Pipelines {
    pub fn new(
        device: &Device,
        format: TextureFormat,
        atomic: bool,
        shader: &ShaderModule,
        extra: Extra<'_>,
        vertex_layout: &[Option<VertexBufferLayout<'_>>],
    ) -> Self {
        let (map, material) = match extra {
            Extra::None => (false, None),
            #[cfg(target_arch = "wasm32")]
            Extra::Map(group) => (true, Some(group)),
            #[cfg(not(target_arch = "wasm32"))]
            Extra::Daylight(group) => (false, Some(group)),
        };
        let layout = shared_layout(device, map, atomic);
        let layouts = [Some(&layout), material];
        let make_layout = |n| {
            device.create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some("Violet"),
                bind_group_layouts: &layouts[..n],
                ..Default::default()
            })
        };
        let frame = make_layout(1);
        let terrain = material.map(|_| make_layout(2));
        let accumulation = crate::targets::blend_format(device);
        let create = |stage: Phase, bias: DepthBiasState| {
            let fullscreen = stage == Phase::Composite;
            let label = Some(stage.entry());
            let layout = if fullscreen {
                &frame
            } else {
                terrain.as_ref().unwrap_or(&frame)
            };
            device.create_render_pipeline(&RenderPipelineDescriptor {
                label,
                layout: Some(layout),
                vertex: VertexState {
                    module: shader,
                    entry_point: Some(if fullscreen {
                        "vs_fullscreen"
                    } else {
                        "vs_scene"
                    }),
                    buffers: if fullscreen { &[] } else { vertex_layout },
                    compilation_options: Default::default(),
                },
                primitive: PrimitiveState {
                    cull_mode: (!fullscreen).then_some(Face::Back),
                    ..Default::default()
                },
                depth_stencil: (stage == Phase::Opaque).then_some(DepthStencilState {
                    format: TextureFormat::Depth32Float,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(CompareFunction::LessEqual),
                    stencil: Default::default(),
                    bias,
                }),
                multisample: Default::default(),
                fragment: Some(FragmentState {
                    module: shader,
                    entry_point: Some(stage.entry()),
                    targets: &stage.targets(format, atomic, accumulation),
                    compilation_options: Default::default(),
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let phases = PHASES.map(|stage| create(stage, DepthBiasState::default()));
        #[cfg(target_arch = "wasm32")]
        let top = terrain.as_ref().map(|_| {
            create(
                Phase::Opaque,
                DepthBiasState {
                    constant: 2,
                    slope_scale: 1.,
                    clamp: 0.,
                },
            )
        });
        Self {
            layout,
            phases,
            #[cfg(target_arch = "wasm32")]
            top,
        }
    }

    pub fn bind(
        &self,
        device: &Device,
        targets: &Targets,
        camera: &Buffer,
        sprites: &Buffer,
        lightmap: &crate::lightmap::Lightmap,
        material: Material<'_>,
    ) -> [BindGroup; 5] {
        PHASES.map(|stage| {
            let mut entries = Vec::with_capacity(11);
            let mut add = |binding, resource| entries.push(BindGroupEntry { binding, resource });
            add(0, camera.as_entire_binding());
            add(8, BindingResource::TextureView(&lightmap.view));
            add(9, BindingResource::Sampler(&lightmap.sampler));
            add(10, sprites.as_entire_binding());
            match material {
                Material::Scene(atlas) => add(1, BindingResource::TextureView(atlas)),
                #[cfg(target_arch = "wasm32")]
                Material::Map(mask, sampler) => {
                    add(11, BindingResource::TextureView(mask));
                    add(12, BindingResource::Sampler(sampler));
                }
            }
            // Never bind a live output as a sampled input. Slots not read by
            // this phase reuse another attachment without writing to it.
            let opaque = stage == Phase::Opaque;
            add(
                2,
                BindingResource::TextureView(if opaque {
                    &targets.empty_depth
                } else {
                    &targets.depth
                }),
            );
            let spare = if opaque {
                &targets.bins[0]
            } else {
                &targets.opaque
            };
            if let Some(buffer) = &targets.atomic {
                add(3, buffer.as_entire_binding());
            } else {
                let bounds = if stage == Phase::Bounds {
                    spare
                } else {
                    targets.bounds.as_ref().unwrap()
                };
                add(3, BindingResource::TextureView(bounds));
            }
            for (i, bin) in targets.bins.iter().enumerate() {
                let view = match (stage, i) {
                    (Phase::Bins, _) => spare,
                    (Phase::Composite, 0) => &targets.accumulation,
                    (Phase::Composite, 1) => &targets.opaque,
                    _ => bin,
                };
                add(4 + i as u32, BindingResource::TextureView(view));
            }
            device.create_bind_group(&BindGroupDescriptor {
                label: Some(stage.entry()),
                layout: &self.layout,
                entries: &entries,
            })
        })
    }
}

pub(crate) enum Material<'a> {
    Scene(&'a TextureView),
    #[cfg(target_arch = "wasm32")]
    Map(&'a TextureView, &'a Sampler),
}

#[cfg(test)]
mod tests {
    use super::*;
    use naga::valid::{Capabilities, ValidationFlags, Validator};

    fn validate(name: &str, source: &str) {
        let module = naga::front::wgsl::parse_str(source)
            .unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(source)));
        // Screen-space annotation widths use noperspective interpolation.
        let caps = Capabilities::default() | Capabilities::LINEAR_INTERPOLATION;
        Validator::new(ValidationFlags::all(), caps)
            .validate(&module)
            .unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(source)));
    }

    #[test]
    fn validate_materials_with_both_depth_paths() {
        for atomic in [false, true] {
            validate("native", &oit_source(VANILLA, atomic));
            for (name, material) in [
                ("map", include_str!("map/terrain.wgsl")),
                ("overlay", include_str!("overlay.wgsl")),
            ] {
                let source = [include_str!("map/camera.wgsl"), "\n", material].concat();
                validate(name, &oit_source(&source, atomic));
            }
        }
    }

    #[test]
    fn validate_sky_and_atlas() {
        validate("sky", include_str!("sky.wgsl"));
        validate("atlas", include_str!("map/mipmap.wgsl"));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn validate_daylight_and_external_examples() {
        for hook in [
            None,
            Some(include_str!("../../shaders/normals.wgsl")),
            Some(include_str!("../../shaders/aerial.wgsl")),
        ] {
            for shadows in [false, true] {
                let scene = crate::gpu::sun::source(hook, shadows);
                for atomic in [false, true] {
                    validate("daylight", &oit_source(&scene, atomic));
                }
            }
        }
    }

    #[test]
    fn scene_size_keeps_aspect_and_pixel_budget() {
        use crate::targets::bounded_size;
        for (width, height) in [
            (1, 1),
            (1920, 1080),
            (2048, 1536),
            (3840, 2160),
            (1080, 4320),
        ] {
            let size = bounded_size(width, height);
            assert!(size.width * size.height <= 3_145_728);
            if width * height <= 3_145_728 {
                assert_eq!((size.width, size.height), (width, height));
            } else {
                assert!(size.width * size.height > 3_140_000);
                assert!((width * size.height).abs_diff(height * size.width) <= width.max(height));
            }
        }
    }
}
