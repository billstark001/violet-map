//! Optional lighting for native scenes. A session holds one depth image, not
//! one per resident scene. The same readback lock serializes prepare and submit.
use super::{Gpu, ResidentSection, scene_vertices, texture};
use crate::{
    culling::{Bounds, ShadowStats},
    pipeline::{Extra, Pipelines, oit_shader},
};
use anyhow::{Result, bail, ensure};
use glam::{Mat3, Mat4, Vec3};
use std::sync::{
    Mutex,
    atomic::{AtomicU64, Ordering},
};
use violet_core::atlas::Atlas;
use wgpu::{util::DeviceExt, *};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    Hard,
    Pcf,
    Soft,
}

/// Angles point towards the sun, clockwise from -Z towards +X, in degrees.
#[derive(Clone, Copy, Debug)]
pub struct Sun {
    pub azimuth: f32,
    pub elevation: f32,
    /// Zero disables the depth pass and texture.
    pub size: u32,
    pub filter: Filter,
}

#[derive(Default, Debug, Clone)]
pub struct Style {
    pub sun: Option<Sun>,
    /// Trusted WGSL source defining fn shade(s: Surface) -> vec3f.
    pub shader: Option<String>,
}

pub(super) fn revision() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl Sun {
    fn basis(self) -> (Vec3, Mat4) {
        let (a, b) = self.azimuth.rem_euclid(360.).to_radians().sin_cos();
        let (h, r) = self.elevation.to_radians().sin_cos();
        let direction = Vec3::new(a * r, h, -b * r);
        // This up vector stays perpendicular even when the sun is overhead.
        let up = Vec3::new(-a * h, r, b * h);
        (direction, Mat4::look_to_rh(Vec3::ZERO, -direction, up))
    }

    fn validate(self, limits: &Limits) -> Result<()> {
        ensure!(
            self.azimuth.is_finite() && self.elevation > 0. && self.elevation <= 90.,
            "Expected finite sun azimuth and elevation in (0,90]"
        );
        ensure!(
            matches!(self.size, 0 | 512 | 1024 | 2048 | 4096)
                && self.size <= limits.max_texture_dimension_2d,
            "Unsupported shadow size {}",
            self.size
        );
        ensure!(
            self.size == 0 || limits.max_sampled_textures_per_shader_stage >= 8,
            "Sun shadows need eight sampled textures per stage. Use --shadow-size 0 on this adapter"
        );
        Ok(())
    }
}

/// Fit all opaque/cutout meshes, including objects outside the camera. The
/// extra border leaves room for the receiver bias and soft filter footprint.
fn projection<'a>(sun: Sun, bounds: impl Iterator<Item = &'a Bounds>) -> (Mat4, f32) {
    let (_, view) = sun.basis();
    let rot = Mat3::from_mat4(view);
    let abs = Mat3::from_cols(rot.x_axis.abs(), rot.y_axis.abs(), rot.z_axis.abs());
    let (mut lo, mut hi) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
    for b in bounds {
        let center = rot * b.center;
        let extent = abs * b.half;
        lo = lo.min(center - extent);
        hi = hi.max(center + extent);
    }
    if !lo.is_finite() {
        return (Mat4::IDENTITY, 0.);
    }
    let span = hi - lo;
    let texel = span.x.max(span.y).max(1.) / (sun.size as f32 - 6.);
    let pad = Vec3::new(3. * texel, 3. * texel, 2.);
    lo -= pad;
    hi += pad;
    (
        Mat4::orthographic_rh(lo.x, hi.x, lo.y, hi.y, -hi.z, -lo.z) * view,
        texel,
    )
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniform {
    projection: [f32; 16],
    direction: [f32; 4],
    settings: [f32; 4],
}

impl Uniform {
    fn new(sun: Option<Sun>, sections: &[ResidentSection]) -> Self {
        let mut u = Self {
            projection: Mat4::IDENTITY.to_cols_array(),
            direction: [0.; 4],
            settings: [0.; 4],
        };
        if let Some(sun) = sun {
            u.direction = sun.basis().0.extend(1.).to_array();
            if sun.size != 0 {
                let (proj, texel) = projection(
                    sun,
                    sections
                        .iter()
                        .filter_map(|s| s.opaque.as_ref().map(|g| &g.bounds)),
                );
                u.projection = proj.to_cols_array();
                u.settings = [
                    texel,
                    1. / sun.size as f32,
                    u32::from(sun.filter == Filter::Soft) as f32,
                    0.,
                ];
            }
        }
        u
    }
}

struct Shadow {
    sun: Sun,
    depth: TextureView,
    pipeline: RenderPipeline,
    group: BindGroup,
    // A geometry/atlas revision is unique across all scenes sharing the device.
    cache: Mutex<Option<(u64, u32)>>,
}

/// Only the animated part of the atlas table matters here. Several ticks
/// often select exactly the same frame. Retain the UVs (not the pixels) so
/// even a one-pixel change to an alpha-tested shape invalidates the cache.
#[derive(Default)]
pub(super) struct Animation(Vec<Vec<[f32; 4]>>);

impl Animation {
    pub(super) fn new(shared: &super::Shared, atlas: &Atlas) -> Self {
        if shared
            .daylight
            .as_ref()
            .is_none_or(|light| light.shadow.is_none())
        {
            return Self::default();
        }
        Self::from_table(&atlas.table)
    }

    fn from_table(table: &[[f32; 4]]) -> Self {
        // Repacking can permute headers. The *lowest* frame offset, not
        // necessarily the first offset, marks the end of the header table.
        let mut end = table.len();
        let mut tracks = Vec::new();
        for (index, header) in table.iter().enumerate() {
            if index >= end {
                break;
            }
            let start = header[0] as usize;
            let count = header[1] as usize;
            end = end.min(start);
            if count > 1
                && let Some(frames) = table.get(start..start.saturating_add(count))
            {
                tracks.push(frames.to_vec());
            }
        }
        Self(tracks)
    }

    fn unchanged(&self, a: u32, b: u32) -> bool {
        a == b
            || self.0.iter().all(|frames| {
                frames[a as usize % frames.len()] == frames[b as usize % frames.len()]
            })
    }
}

pub(super) struct Daylight {
    shadow: Option<Shadow>,
    uniform: Buffer,
    pub(super) group: BindGroup,
}

pub(crate) fn source(shader: Option<&str>, shadows: bool) -> String {
    [
        include_str!("../scene.wgsl"),
        "\n",
        include_str!("daylight.wgsl"),
        "\n",
        if shadows {
            include_str!("shadow.wgsl")
        } else {
            "fn sun_visibility(position: vec3f, n: vec3f, cosine: f32) -> f32 { return 1.0; }"
        },
        "\n// --shader\n",
        shader.unwrap_or("fn shade(s: Surface) -> vec3f { return s.daylight; }"),
        "\n",
    ]
    .concat()
}

fn layout(device: &Device, shadows: bool) -> BindGroupLayout {
    let entries = [
        BindGroupLayoutEntry {
            binding: 0,
            visibility: ShaderStages::VERTEX_FRAGMENT,
            count: None,
            ty: BindingType::Buffer {
                ty: BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: BufferSize::new(size_of::<Uniform>() as u64),
            },
        },
        BindGroupLayoutEntry {
            binding: 1,
            visibility: ShaderStages::FRAGMENT,
            count: None,
            ty: BindingType::Texture {
                sample_type: TextureSampleType::Depth,
                view_dimension: TextureViewDimension::D2,
                multisampled: false,
            },
        },
        BindGroupLayoutEntry {
            binding: 2,
            visibility: ShaderStages::FRAGMENT,
            count: None,
            ty: BindingType::Sampler(SamplerBindingType::Comparison),
        },
    ];
    device.create_bind_group_layout(&BindGroupLayoutDescriptor {
        label: Some("daylight"),
        entries: &entries[..if shadows { 3 } else { 1 }],
    })
}

impl Daylight {
    pub(super) fn new(
        device: &Device,
        format: TextureFormat,
        atomic: bool,
        style: Style,
    ) -> Result<(Pipelines, Self)> {
        if let Some(s) = style.sun {
            s.validate(&device.limits())?;
        }
        let caster = style.sun.filter(|s| s.size != 0);
        let receiver = layout(device, caster.is_some());
        let validation = device.push_error_scope(ErrorFilter::Validation);
        let shader = oit_shader(
            device,
            &source(style.shader.as_deref(), caster.is_some()),
            atomic,
        );
        // Stop before attempting to create pipelines from a failed module.
        if let Some(err) = pollster::block_on(validation.pop()) {
            bail!("Invalid WGSL for scene lighting (--shader): {err}");
        }
        let validation = device.push_error_scope(ErrorFilter::Validation);
        let pipelines = Pipelines::new(
            device,
            format,
            atomic,
            &shader,
            Extra::Daylight(&receiver),
            &scene_vertices(),
        );
        let uniform = device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("sun"),
            contents: bytemuck::bytes_of(&Uniform::new(style.sun, &[])),
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
        });
        let binding = || BindGroupEntry {
            binding: 0,
            resource: uniform.as_entire_binding(),
        };
        let shadow = caster.map(|sun| {
            let depth = texture(
                device,
                "sun depth",
                TextureFormat::Depth32Float,
                Extent3d {
                    width: sun.size,
                    height: sun.size,
                    depth_or_array_layers: 1,
                },
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            )
            .create_view(&Default::default());
            let light_layout = layout(device, false);
            let group = device.create_bind_group(&BindGroupDescriptor {
                label: Some("shadow caster"),
                layout: &light_layout,
                entries: &[binding()],
            });
            let pipeline = caster_pipeline(device, &shader, &pipelines.layout, &light_layout);
            Shadow {
                sun,
                depth,
                pipeline,
                group,
                cache: Mutex::new(None),
            }
        });
        let mut entries = vec![binding()];
        let sampler;
        if let Some(shadow) = &shadow {
            let filter = match shadow.sun.filter {
                Filter::Hard => FilterMode::Nearest,
                Filter::Pcf | Filter::Soft => FilterMode::Linear,
            };
            sampler = device.create_sampler(&SamplerDescriptor {
                label: Some("shadow comparison"),
                mag_filter: filter,
                min_filter: filter,
                compare: Some(CompareFunction::LessEqual),
                ..Default::default()
            });
            entries.extend([
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::TextureView(&shadow.depth),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: BindingResource::Sampler(&sampler),
                },
            ]);
        }
        let group = device.create_bind_group(&BindGroupDescriptor {
            label: Some("sunlight"),
            layout: &receiver,
            entries: &entries,
        });
        if let Some(err) = pollster::block_on(validation.pop()) {
            bail!("Invalid scene lighting pipeline (--shader): {err}");
        }
        Ok((
            pipelines,
            Self {
                shadow,
                group,
                uniform,
            },
        ))
    }

    pub(super) fn prepare(
        &self,
        scene: &Gpu,
        tick: u32,
        encoder: &mut CommandEncoder,
        indices: Option<&Buffer>,
    ) -> Option<ShadowStats> {
        let shadow = self.shadow.as_ref()?;
        let mut cache = shadow.cache.lock().unwrap();
        let key = (scene.revision, tick);
        let mut stats = ShadowStats {
            size: shadow.sun.size,
            cached: cache.is_some_and(|(revision, previous)| {
                revision == scene.revision && scene.animation.unchanged(previous, tick)
            }),
            triangles: 0,
        };
        if stats.cached {
            return Some(stats);
        }
        let data = Uniform::new(Some(shadow.sun), &scene.sections);
        scene
            .shared
            .queue
            .write_buffer(&self.uniform, 0, bytemuck::bytes_of(&data));
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("sun shadows"),
            depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                view: &shadow.depth,
                depth_ops: Some(Operations {
                    load: LoadOp::Clear(1.),
                    store: StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        if let Some(indices) = indices {
            pass.set_pipeline(&shadow.pipeline);
            pass.set_bind_group(0, &scene.groups[0], &[]);
            pass.set_bind_group(1, &shadow.group, &[]);
            pass.set_vertex_buffer(1, scene.origins.slice(..));
            pass.set_index_buffer(indices.slice(..), IndexFormat::Uint32);
            for (id, section) in scene.sections.iter().enumerate() {
                if let Some(g) = &section.opaque {
                    g.draw(&mut pass, id as u32);
                    stats.triangles += g.count / 3;
                }
            }
        }
        *cache = Some(key);
        Some(stats)
    }
}

fn caster_pipeline(
    device: &Device,
    shader: &ShaderModule,
    frame: &BindGroupLayout,
    light: &BindGroupLayout,
) -> RenderPipeline {
    let layout = device.create_pipeline_layout(&PipelineLayoutDescriptor {
        label: Some("shadow caster"),
        bind_group_layouts: &[Some(frame), Some(light)],
        ..Default::default()
    });
    device.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some("sun shadows"),
        layout: Some(&layout),
        vertex: VertexState {
            module: shader,
            entry_point: Some("vs_shadow"),
            buffers: &scene_vertices(),
            compilation_options: Default::default(),
        },
        // Crossed plants and other two-sided cutouts can cast from either side.
        primitive: PrimitiveState::default(),
        depth_stencil: Some(DepthStencilState {
            format: TextureFormat::Depth32Float,
            depth_write_enabled: Some(true),
            depth_compare: Some(CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: DepthBiasState {
                constant: 2,
                slope_scale: 1.,
                clamp: 0.,
            },
        }),
        multisample: Default::default(),
        fragment: Some(FragmentState {
            module: shader,
            entry_point: Some("fs_shadow"),
            targets: &[],
            compilation_options: Default::default(),
        }),
        multiview_mask: None,
        cache: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn light(azimuth: f32, elevation: f32) -> Sun {
        Sun {
            azimuth,
            elevation,
            size: 1024,
            filter: Filter::Pcf,
        }
    }

    #[test]
    fn clockwise_from_north_and_stable_at_zenith() {
        let q = std::f32::consts::FRAC_1_SQRT_2;
        for (azimuth, elevation, expected) in [
            (0., 45., Vec3::new(0., q, -q)),
            (90., 45., Vec3::new(q, q, 0.)),
            (-90., 45., Vec3::new(-q, q, 0.)),
            (725., 90., Vec3::Y),
        ] {
            let (dir, view) = light(azimuth, elevation).basis();
            assert!(dir.abs_diff_eq(expected, 1e-5));
            assert!(view.transform_vector3(dir).abs_diff_eq(Vec3::Z, 1e-5));
        }
    }

    #[test]
    fn fit_contains_remote_casters_and_depth_increases_away_from_sun() {
        let boxes = [
            Bounds {
                center: Vec3::new(-355., 55., 361.),
                half: Vec3::new(6., 40., 9.),
            },
            Bounds {
                center: Vec3::new(300., -20., 701.),
                half: Vec3::splat(10.),
            },
        ];
        for sun in [light(98., 66.), light(190., 0.01), light(45., 90.)] {
            let (proj, step) = projection(sun, boxes.iter());
            assert!(step > 0.);
            for b in &boxes {
                for i in 0..8 {
                    let corner = Vec3::from(std::array::from_fn(|a| {
                        if i & (1 << a) == 0 { -1. } else { 1. }
                    }));
                    let p = proj.transform_point3(b.center + b.half * corner);
                    assert!(p.x.abs() < 1. && p.y.abs() < 1. && (0.0..1.).contains(&p.z));
                }
            }
            let delta = proj.transform_vector3(sun.basis().0);
            assert!(delta.x.abs() < 1e-6 && delta.y.abs() < 1e-6 && delta.z < 0.);
            assert_eq!(projection(sun, [].iter()), (Mat4::IDENTITY, 0.));
        }
    }

    #[test]
    fn repacked_atlas_reuses_repeated_animation_frames() {
        let a = [0., 0., 0.5, 1.];
        let b = [0.5, 0., 1., 1.];
        let tracks = Animation::from_table(&[[3., 3., 0., 0.], [2., 1., 0., 0.], b, a, a, b]);
        assert!(tracks.unchanged(0, 1));
        assert!(!tracks.unchanged(1, 2));
        assert!(tracks.unchanged(2, 5));
        assert!(Animation::default().unchanged(0, 300));
    }
}
