//! A slot is owned by its caller-provided mesh ID. Toggling visibility or
//! changing the camera never replaces vertex, index or texture resources.
use super::textures::MapImage;
use crate::culling::{Bounds, Frustum};
use anyhow::{Result, ensure};
use glam::Vec3;
use std::collections::BTreeMap;
use wgpu::{util::DeviceExt, *};

/// Packed worker attributes, borrowed only until the upload is queued.
pub struct MapMesh<'a> {
    pub positions: &'a [u16],
    pub colors: &'a [u8],
    pub lights: &'a [u8],
    pub uvs: Option<&'a [u16]>,
    pub rects: Option<&'a [u16]>,
    pub animations: Option<&'a [u16]>,
    pub indices: &'a [u32],
    pub flags: [u8; 2],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct MapVertex {
    position: [u16; 3],
    animation: u16,
    uv: [u16; 2],
    rect: [u16; 4],
    color: [u8; 4],
    light: [u8; 2],
    /// 0 ordinary, 1 tiled, 2 LOD, 3 top-map; second byte enables cutout
    /// on ordinary meshes or baked wall colors on static top maps.
    flags: [u8; 2],
}

impl MapMesh<'_> {
    /// Compute bounds from the same positions we interleave for the GPU.
    fn pack(&self) -> (Vec<MapVertex>, Bounds) {
        let mut lo = [u16::MAX; 3];
        let mut hi = [0u16; 3];
        let uvs = self.uvs.map(|v| v.as_chunks::<2>().0);
        let rects = self.rects.map(|v| v.as_chunks::<4>().0);
        let positions = self.positions.as_chunks::<3>().0;
        let colors = self.colors.as_chunks::<3>().0;
        let lights = self.lights.as_chunks::<2>().0;
        let mut vertices = Vec::with_capacity(positions.len());
        for (i, &position) in positions.iter().enumerate() {
            let [x, y, z] = position;
            lo = [lo[0].min(x), lo[1].min(y), lo[2].min(z)];
            hi = [hi[0].max(x), hi[1].max(y), hi[2].max(z)];
            let [r, g, b] = colors[i];
            // Static top maps have no animation. Their optional selector
            // marks vertices with an already baked (untextured) wall color.
            let mut flags = self.flags;
            let mut animation = self.animations.map_or(0, |v| v[i]);
            if flags[0] == 3 {
                flags[1] = u8::from(animation == 1);
                animation = 0;
            }
            vertices.push(MapVertex {
                position,
                animation,
                uv: uvs.map_or([0; 2], |v| v[i]),
                rect: rects.map_or([0; 4], |v| v[i]),
                color: [r, g, b, 255],
                light: lights[i],
                flags,
            });
        }
        let (scale, offset) = match self.flags[0] {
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
        (vertices, local)
    }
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
    if let Some(buffer) = old {
        if buffer.size() >= bytes.len() as u64 {
            queue.write_buffer(&buffer, 0, bytes);
            return buffer;
        }
        buffer.destroy();
    }
    device.create_buffer_init(&util::BufferInitDescriptor {
        label: Some("map geometry"),
        contents: bytes,
        usage: usage | BufferUsages::COPY_DST,
    })
}

fn quad(index: u32) -> [u32; 6] {
    let b = 4 * index;
    [b, b + 2, b + 1, b, b + 3, b + 2]
}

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
        // Dropping a WebGPU handle alone leaves reclamation to JS garbage
        // collection. The shared quad index buffer belongs to Geometry.
        if let Some(batch) = self.buffers.remove(&id) {
            batch.vertices.destroy();
            if let Some(indices) = batch.indices {
                indices.destroy();
            }
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub fn put(
        &mut self,
        device: &Device,
        queue: &Queue,
        id: u32,
        origin: [f32; 3],
        glass: bool,
        mesh: MapMesh<'_>,
        texture: Option<u32>,
    ) -> Result<()> {
        let n = mesh.positions.len() / 3;
        let kind = mesh.flags[0];
        ensure!(
            n != 0
                && mesh.positions.len() == n * 3
                && mesh.colors.len() == n * 3
                && mesh.lights.len() == n * 2
                && mesh.uvs.is_none_or(|a| a.len() == n * 2)
                && mesh.rects.is_none_or(|a| a.len() == n * 4)
                && mesh.animations.is_none_or(|a| a.len() == n)
                && texture.is_some() == (kind == 3),
            "inconsistent mesh attributes"
        );
        let indices = mesh.indices;
        if indices.is_empty() {
            self.remove(id);
            return Ok(());
        }
        let limit = device.limits().max_buffer_size;
        ensure!(
            n as u64 * size_of::<MapVertex>() as u64 <= limit
                && size_of_val(indices) as u64 <= limit,
            "map geometry exceeds GPU limits"
        );
        ensure!(
            kind <= 3 && origin.iter().all(|v| v.is_finite()),
            "invalid terrain mesh type or origin"
        );
        // Recognizing the worker's sequential quads also checks every index
        // against the vertex count. Other triangle lists need a range check.
        let (quads, rest) = indices.as_chunks::<6>();
        let standard = rest.is_empty()
            && quads.len() <= n / 4
            && quads.iter().enumerate().all(|(i, q)| *q == quad(i as u32));
        ensure!(
            standard
                || (indices.len().is_multiple_of(3) && indices.iter().all(|&i| (i as usize) < n)),
            "invalid terrain indices"
        );
        let (vertices, local) = mesh.pack();
        let old = self.buffers.remove(&id);
        let (visible, prev_vertices, prev_indices) = old.map_or((true, None, None), |b| {
            (b.visible, Some(b.vertices), b.indices)
        });
        let verts = upload(
            device,
            queue,
            prev_vertices,
            bytemuck::cast_slice(&vertices),
            BufferUsages::VERTEX,
        );
        let custom = if standard {
            if let Some(indices) = prev_indices {
                indices.destroy();
            }
            if self
                .indices
                .as_ref()
                .is_none_or(|buf| buf.size() < size_of_val(indices) as u64)
            {
                let quads = (indices.len() / 6)
                    .next_power_of_two()
                    .min((limit / 24) as usize);
                let shared: Vec<_> = (0..quads as u32).map(quad).collect();
                self.indices = Some(upload(
                    device,
                    queue,
                    self.indices.take(),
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
        tiles: &BTreeMap<u32, MapImage>,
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
                if let Some(old) = self.origins.take() {
                    old.destroy();
                }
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
        tiles: &BTreeMap<u32, MapImage>,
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
                pass.set_bind_group(1, b.texture.map_or(atlas, |key| &tiles[&key].group), &[]);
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
