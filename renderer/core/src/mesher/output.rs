//! Vertex packing for the native renderer. UVs retain the texture index so
//! an animated frame or texture override can be resolved by the shader.
use super::geometry::{AXES, CORNERS};
use super::light::Shading;
use crate::scene::Layer;
use crate::world::{SectionMesh, Vertex};

pub(super) struct Surface {
    pub layer: Layer,
    pub texture: u32,
    pub positions: [[f32; 3]; 4],
    pub uv: [[f32; 2]; 4],
    pub shading: [Shading; 4],
    pub tiled: bool,
}

// The vertex shader expands the normalized section coordinate, using
// the shared per-instance section origin. -1..17 allows overhanging models.
pub(super) const fn pack_position(value: f32) -> u16 {
    ((value as f64 + 1.) * (65535. / 18.) + 0.5) as u16
}

/// Mirror world_position in scene.wgsl. The codes for the two shared
/// section planes round inward by 1/21845 block each. Decode those planes
/// exactly, keeping the packed format and all other model positions intact.
pub fn unpack_position(packed: u16) -> f32 {
    const START: u16 = pack_position(0.);
    const END: u16 = pack_position(16.);
    match packed {
        START => 0.,
        END => 16.,
        _ => f32::from(packed) / 65535. * 18. - 1.,
    }
}

pub(super) fn normalize_uv(uvs: [[f32; 2]; 4], size: [f32; 2]) -> [[f32; 2]; 4] {
    const EPS: f32 = 0.0001;
    uvs.map(|uv| {
        std::array::from_fn(|i| {
            let scale = size[i].max(2. * EPS);
            uv[i].clamp(EPS, scale - EPS) / scale
        })
    })
}

impl Surface {
    pub fn append(self, out: &mut SectionMesh, local: [f32; 3]) {
        let mesh = match self.layer {
            Layer::Opaque | Layer::Cutout => &mut out.opaque,
            Layer::Translucent => &mut out.glass,
        };
        let flags = [u8::from(self.tiled), u8::from(self.layer == Layer::Cutout)];
        for (i, p) in self.positions.iter().enumerate() {
            let shade = self.shading[i];
            let [r, g, b] = shade.rgb;
            mesh.vertices.push(Vertex {
                position: std::array::from_fn(|axis| pack_position(local[axis] + p[axis])),
                color: [r, g, b, 255],
                uv: self.uv[i],
                light: [shade.sky, shade.block],
                texture: self.texture as u16,
                flags,
            });
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Tile {
    texture: u32,
    shading: Shading,
}

/// One plane per direction and voxel slice. Only allocate populated planes.
pub(super) struct Greedy {
    planes: [Vec<Option<Tile>>; 6 * 16],
}

impl Greedy {
    pub fn new() -> Self {
        Self {
            planes: std::array::from_fn(|_| Vec::new()),
        }
    }

    pub fn add(&mut self, dir: usize, xyz: [usize; 3], texture: u32, shading: Shading) {
        let [n, u, v] = AXES[dir];
        let cells = &mut self.planes[16 * dir + xyz[n]];
        if cells.is_empty() {
            cells.resize(256, None);
        }
        cells[16 * xyz[v] + xyz[u]] = Some(Tile { texture, shading });
    }

    pub fn flush(self, out: &mut SectionMesh) {
        for (plane, mut cells) in self.planes.into_iter().enumerate() {
            if cells.is_empty() {
                continue;
            }
            let dir = plane / 16;
            let [n, u, v] = AXES[dir];
            for i in 0..256 {
                let Some(tile) = cells[i] else { continue };
                let (x, y) = (i % 16, i / 16);
                let mut width = 1;
                while x + width < 16 && cells[i + width] == Some(tile) {
                    width += 1;
                }
                let mut height = 1;
                while y + height < 16 {
                    let row = i + height * 16;
                    if cells[row..row + width].iter().any(|&c| c != Some(tile)) {
                        break;
                    }
                    height += 1;
                }
                for dy in 0..height {
                    let row = i + dy * 16;
                    cells[row..row + width].fill(None);
                }
                let (w, h) = (width as f32, height as f32);
                let positions = CORNERS[dir].map(|mut p| {
                    p[n] += (plane % 16) as f32;
                    p[u] = x as f32 + p[u] * w;
                    p[v] = y as f32 + p[v] * h;
                    p
                });
                Surface {
                    layer: Layer::Opaque,
                    texture: tile.texture,
                    positions,
                    uv: [[0., 0.], [w, 0.], [w, h], [0., h]],
                    shading: [tile.shading; 4],
                    tiled: true,
                }
                .append(out, [0.; 3]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn greedy_rectangles_preserve_texture_and_both_light_channels() {
        let mut planes = Greedy::new();
        let shade = Shading {
            rgb: [255; 3],
            sky: 255,
            block: 0,
        };
        for x in 0..5 {
            for z in 1..4 {
                planes.add(1, [x, 0, z], 2, shade);
            }
        }
        planes.add(1, [5, 0, 1], 3, shade);
        planes.add(1, [5, 0, 2], 3, Shading { sky: 254, ..shade });
        planes.add(1, [5, 0, 3], 3, Shading { block: 17, ..shade });
        let mut out = SectionMesh::default();
        planes.flush(&mut out);
        assert_eq!(out.opaque.index_count(), 4 * 6);
        assert_eq!(out.opaque.vertices[2].uv, [5., 3.]);
        assert_eq!(out.opaque.vertices[0].flags, [1, 0]);
    }
}
