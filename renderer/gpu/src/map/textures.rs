//! Shared atlas, top-map and overlay uploads. The downsampling pipeline is
//! created once, on the first image that needs a mip chain.
use anyhow::{Result, ensure};
use std::cell::OnceCell;
use violet_core::atlas::Atlas;
use wgpu::{util::DeviceExt, *};

/// A tile keeps its image across mesh changes. Release the backing texture
/// when its owner is evicted or replaced, even if the browser has not run GC.
pub(super) struct MapImage {
    pub group: BindGroup,
    texture: Texture,
}

impl Drop for MapImage {
    fn drop(&mut self) {
        self.texture.destroy();
    }
}

pub(crate) struct Textures {
    pub layout: BindGroupLayout,
    pub linear: Sampler,
    terrain: Sampler,
    mipmaps: bool,
    mip: OnceCell<RenderPipeline>,
}

impl Textures {
    pub fn new(device: &Device, mipmaps: bool) -> Self {
        let layout = device.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("terrain material"),
            entries: &[
                BindGroupLayoutEntry {
                    binding: 0,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable: true },
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 1,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Sampler(SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let linear = SamplerDescriptor {
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            mipmap_filter: MipmapFilterMode::Linear,
            ..Default::default()
        };
        Self {
            layout,
            linear: device.create_sampler(&linear),
            // Preserve pixel-art magnification and trilinear minification.
            terrain: device.create_sampler(&SamplerDescriptor {
                mag_filter: FilterMode::Nearest,
                ..linear
            }),
            mipmaps,
            mip: OnceCell::new(),
        }
    }

    fn mip_pipeline(&self, device: &Device) -> &RenderPipeline {
        self.mip.get_or_init(|| {
            let module = device.create_shader_module(include_wgsl!("mipmap.wgsl"));
            let pipeline_layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some("atlas mip chain"),
                bind_group_layouts: &[Some(&self.layout)],
                ..Default::default()
            });
            device.create_render_pipeline(&RenderPipelineDescriptor {
                label: Some("atlas mip chain"),
                layout: Some(&pipeline_layout),
                vertex: VertexState {
                    module: &module,
                    entry_point: Some("vertex"),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(FragmentState {
                    module: &module,
                    entry_point: Some("fragment"),
                    targets: &[Some(TextureFormat::Rgba8Unorm.into())],
                    compilation_options: Default::default(),
                }),
                multiview_mask: None,
                cache: None,
            })
        })
    }

    fn bind(&self, device: &Device, view: &TextureView, sampler: &Sampler) -> BindGroup {
        device.create_bind_group(&BindGroupDescriptor {
            label: Some("terrain image"),
            layout: &self.layout,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: BindingResource::TextureView(view),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::Sampler(sampler),
                },
            ],
        })
    }

    pub(super) fn upload(
        &self,
        device: &Device,
        queue: &Queue,
        width: u32,
        height: u32,
        rgba: &[u8],
        atlas: bool,
    ) -> Result<MapImage> {
        let view = self.upload_view(device, queue, width, height, rgba, atlas && self.mipmaps)?;
        // Top-map tiles use textureLoad and ignore the terrain sampler.
        Ok(MapImage {
            group: self.bind(device, &view, &self.terrain),
            texture: view.texture().clone(),
        })
    }

    pub fn upload_view(
        &self,
        device: &Device,
        queue: &Queue,
        width: u32,
        height: u32,
        rgba: &[u8],
        mipmaps: bool,
    ) -> Result<TextureView> {
        let limit = device.limits().max_texture_dimension_2d;
        ensure!(
            (1..=limit).contains(&width)
                && (1..=limit).contains(&height)
                && u64::from(width) * u64::from(height) * 4 == rgba.len() as u64,
            "invalid RGBA8 texture dimensions"
        );
        let levels = if mipmaps {
            width.max(height).ilog2() + 1
        } else {
            1
        };
        let size = Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let mut usage = TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST;
        if levels > 1 {
            usage |= TextureUsages::RENDER_ATTACHMENT;
        }
        let texture = device.create_texture(&TextureDescriptor {
            label: Some("map image"),
            size,
            mip_level_count: levels,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba8Unorm,
            usage,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        queue.write_texture(
            texture.as_image_copy(),
            rgba,
            TexelCopyBufferLayout {
                bytes_per_row: Some(width * 4),
                ..Default::default()
            },
            size,
        );
        if levels > 1 {
            let pipeline = self.mip_pipeline(device);
            let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor {
                label: Some("atlas mipmaps"),
            });
            let view = |level| {
                texture.create_view(&TextureViewDescriptor {
                    base_mip_level: level,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            };
            let mut input = view(0);
            for level in 1..levels {
                let output = view(level);
                let source = self.bind(device, &input, &self.linear);
                let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                    label: Some("downsample atlas"),
                    color_attachments: &[Some(RenderPassColorAttachment {
                        view: &output,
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
                pass.set_bind_group(0, &source, &[]);
                pass.draw(0..3, 0..1);
                drop(pass);
                input = output;
            }
            queue.submit([encoder.finish()]);
        }
        Ok(texture.create_view(&Default::default()))
    }

    pub(super) fn atlas(
        &self,
        device: &Device,
        queue: &Queue,
        atlas: &Atlas,
    ) -> Result<(MapImage, Buffer)> {
        let contents = if atlas.table.is_empty() {
            &[0u8; 16][..]
        } else {
            bytemuck::cast_slice(&atlas.table)
        };
        ensure!(
            contents.len() as u64 <= device.limits().max_storage_buffer_binding_size,
            "atlas animation table exceeds device limits"
        );
        let image = self.upload(
            device,
            queue,
            atlas.width,
            atlas.height,
            &atlas.pixels,
            true,
        )?;
        let sprites = device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("atlas animation table"),
            contents,
            usage: BufferUsages::STORAGE,
        });
        Ok((image, sprites))
    }
}
