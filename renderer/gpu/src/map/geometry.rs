//! A slot is owned by its caller-provided mesh ID. Toggling visibility or
//! changing the camera never replaces vertex, index or texture resources.
use crate::culling::{Bounds, Frustum};
use anyhow::{Result, ensure};
use glam::Vec3;
use std::collections::BTreeMap;
use wgpu::{util::DeviceExt, *};

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct MapVertex {
    pub position: [u16; 3],
    pub animation: u16,
    pub uv: [u16; 2],
    pub rect: [u16; 4],
    pub color: [u8; 4],
    pub light: [u8; 2],
    /// 0 ordinary, 1 tiled, 2 LOD, 3 top-map; second byte enables cutout.
    pub flags: [u8; 2],
}

#[derive(Default)]
pub(super) struct Geometry {
    buffers: BTreeMap<u32, Batch>,
    indices: Option<Buffer>,
    origins: Option<Buffer>,
    draws: [Vec<u32>; 3],
    offsets: Vec<[f32; 3]>,
    pub triangles: u32,
    pub glass_triangles: u32,
}

struct Batch {
    visible: bool,
    layer: usize,
    origin: Vec3,
    local: Bounds,
    texture: Option<u32>,
    vertices: Buffer,
    indices: Option<Buffer>,
    count: u32,
}

fn upload(
    device: &Device,
    queue: &Queue,
    old: Option<Buffer>,
    bytes: &[u8],
    usage: BufferUsages,
) -> Buffer {
    if let Some(buffer) = old
        && buffer.size() >= bytes.len() as u64
    {
        queue.write_buffer(&buffer, 0, bytes);
        return buffer;
    }
    device.create_buffer_init(&util::BufferInitDescriptor {
        label: Some("map geometry"),
        contents: bytes,
        usage: usage | BufferUsages::COPY_DST,
    })
}

const QUAD: [u32; 6] = [0, 2, 1, 0, 3, 2];

impl Geometry {
    pub fn len(&self) -> usize {
        self.buffers.len()
    }
    pub fn visible(&mut self, id: u32, visible: bool) {
        if let Some(batch) = self.buffers.get_mut(&id) {
            batch.visible = visible
        }
    }
    pub fn remove(&mut self, id: u32) {
        self.buffers.remove(&id);
    }
    #[allow(clippy::too_many_arguments)]
    pub fn put(
        &mut self,
        device: &Device,
        queue: &Queue,
        id: u32,
        origin: [f32; 3],
        glass: bool,
        vertices: &[MapVertex],
        indices: &[u32],
        texture: Option<u32>,
    ) -> Result<()> {
        if vertices.is_empty() || indices.is_empty() {
            self.remove(id);
            return Ok(());
        }
        let limit = device.limits().max_buffer_size;
        ensure!(
            size_of_val(vertices) as u64 <= limit && size_of_val(indices) as u64 <= limit,
            "map geometry exceeds GPU limits"
        );
        let kind = vertices[0].flags[0];
        ensure!(
            kind <= 3 && origin.iter().all(|v| v.is_finite()),
            "invalid terrain mesh type or origin"
        );
        ensure!(
            indices.len().is_multiple_of(3)
                && indices.iter().all(|&i| (i as usize) < vertices.len()),
            "invalid terrain indices"
        );
        let mut lo = [u16::MAX; 3];
        let mut hi = [0u16; 3];
        for vertex in vertices {
            ensure!(vertex.flags[0] == kind, "mixed vertex encodings");
            for i in 0..3 {
                lo[i] = lo[i].min(vertex.position[i]);
                hi[i] = hi[i].max(vertex.position[i]);
            }
        }
        let (scale, offset) = match kind {
            2 => (Vec3::new(16., 4096., 16.), Vec3::new(0., -2048., 0.)),
            3 => (Vec3::new(512., 4096., 512.), Vec3::new(0., -2048., 0.)),
            _ => (Vec3::splat(18.), -Vec3::ONE),
        };
        let decode = |p: [u16; 3]| Vec3::from(p.map(f32::from)) / 65535. * scale + offset;
        let (low, high) = (decode(lo), decode(hi));
        let local = Bounds {
            center: (low + high) * 0.5,
            half: (high - low) * 0.5,
        };
        let old = self.buffers.remove(&id);
        let (visible, prev_vertices, prev_indices) = old.map_or((true, None, None), |b| {
            (b.visible, Some(b.vertices), b.indices)
        });
        let verts = upload(
            device,
            queue,
            prev_vertices,
            bytemuck::cast_slice(vertices),
            BufferUsages::VERTEX,
        );
        let standard = indices.len().is_multiple_of(6)
            && indices
                .as_chunks::<6>()
                .0
                .iter()
                .enumerate()
                .all(|(i, quad)| *quad == QUAD.map(|k| i as u32 * 4 + k));
        let custom = if standard {
            if self
                .indices
                .as_ref()
                .is_none_or(|buf| buf.size() < size_of_val(indices) as u64)
            {
                let quads = (indices.len() / 6)
                    .next_power_of_two()
                    .min((limit / 24) as usize);
                let shared: Vec<_> = (0..quads as u32).map(|i| QUAD.map(|k| 4 * i + k)).collect();
                self.indices = Some(upload(
                    device,
                    queue,
                    None,
                    bytemuck::cast_slice(&shared),
                    BufferUsages::INDEX,
                ));
            }
            None
        } else {
            Some(upload(
                device,
                queue,
                prev_indices,
                bytemuck::cast_slice(indices),
                BufferUsages::INDEX,
            ))
        };
        self.buffers.insert(
            id,
            Batch {
                origin: origin.into(),
                local,
                texture,
                visible,
                layer: if glass { 2 } else { usize::from(kind == 3) },
                vertices: verts,
                indices: custom,
                count: indices.len() as u32,
            },
        );
        Ok(())
    }

    pub fn prepare(
        &mut self,
        device: &Device,
        queue: &Queue,
        eye: Vec3,
        frustum: Frustum,
        tiles: &BTreeMap<u32, BindGroup>,
    ) {
        for draws in &mut self.draws {
            draws.clear();
        }
        self.offsets.clear();
        self.triangles = 0;
        self.glass_triangles = 0;
        for (&id, b) in &self.buffers {
            if !b.visible || b.texture.is_some_and(|key| !tiles.contains_key(&key)) {
                continue;
            }
            let bounds = Bounds {
                center: (b.origin - eye) + b.local.center,
                half: b.local.half,
            };
            if !frustum.visible(&bounds) {
                continue;
            }
            self.draws[b.layer].push(id);
            self.triangles += b.count / 3;
            if b.layer == 2 {
                self.glass_triangles += b.count / 3;
            }
        }
        for &id in self.draws.iter().flatten() {
            self.offsets.push(self.buffers[&id].origin.to_array());
        }
        if !self.offsets.is_empty() {
            let bytes = bytemuck::cast_slice(&self.offsets);
            if self
                .origins
                .as_ref()
                .is_none_or(|buf| buf.size() < bytes.len() as u64)
            {
                self.origins = Some(device.create_buffer(&BufferDescriptor {
                    label: Some("visible origins"),
                    size: bytes.len().next_power_of_two() as u64,
                    usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                }));
            }
            queue.write_buffer(self.origins.as_ref().unwrap(), 0, bytes);
        }
    }
    pub fn batches(&self) -> u32 {
        self.offsets.len() as u32
    }
    pub fn glass(&self) -> u32 {
        self.draws[2].len() as u32
    }

    pub fn draw(
        &self,
        pass: &mut RenderPass<'_>,
        layer: usize,
        atlas: &BindGroup,
        tiles: &BTreeMap<u32, BindGroup>,
        pipeline: &RenderPipeline,
    ) {
        let draws = &self.draws[layer];
        if draws.is_empty() {
            return;
        }
        let start = self.draws[..layer].iter().map(Vec::len).sum::<usize>();
        pass.set_pipeline(pipeline);
        pass.set_vertex_buffer(1, self.origins.as_ref().unwrap().slice(..));
        let mut bound = None;
        let mut shared = false;
        for (offset, &id) in draws.iter().enumerate() {
            let b = &self.buffers[&id];
            if bound != Some(b.texture) {
                pass.set_bind_group(1, b.texture.map_or(atlas, |key| &tiles[&key]), &[]);
                bound = Some(b.texture);
            }
            if !shared || b.indices.is_some() {
                let indices = b.indices.as_ref().or(self.indices.as_ref()).unwrap();
                pass.set_index_buffer(indices.slice(..), IndexFormat::Uint32);
                shared = b.indices.is_none();
            }
            pass.set_vertex_buffer(0, b.vertices.slice(..));
            let first = (start + offset) as u32;
            pass.draw_indexed(0..b.count, 0, first..first + 1);
        }
    }
}
