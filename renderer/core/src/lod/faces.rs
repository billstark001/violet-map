//! Deterministic direction → XZ plane → height order, matching the two
//! insertion-ordered maps in the browser LOD accumulator.
use super::Mesh;

#[derive(Clone, Copy)]
pub(super) enum Dir {
    Up,
    Down,
    North,
    South,
    West,
    East,
}
use Dir::*;

#[derive(Clone, Copy)]
pub(super) struct Tile {
    pub x0: usize,
    pub x1: usize,
    pub z0: usize,
    pub z1: usize,
}

struct Bucket {
    key: [u16; 2],
    y: [f32; 2],
    color: [f64; 3],
    light: [f64; 2],
    count: u32,
}

struct Plane {
    tile: Tile,
    row: i32,
    start: usize,
    faces: Vec<Bucket>,
}

pub(super) struct Faces {
    // Each step grid has at most one plane per tile and direction.
    slots: [[u16; 6]; 256],
    planes: [Vec<Plane>; 6],
    count: usize,
}

impl Faces {
    pub fn new() -> Self {
        Self {
            slots: [[0; 6]; 256],
            planes: Default::default(),
            count: 0,
        }
    }

    pub fn add(
        &mut self,
        dir: Dir,
        tile: Tile,
        row: i32,
        span: [f64; 2],
        color: [f64; 3],
        light: [u8; 2],
    ) {
        let slot = &mut self.slots[tile.x0 + tile.z0 * 16][dir as usize];
        let planes = &mut self.planes[dir as usize];
        if *slot == 0 {
            planes.push(Plane {
                tile,
                row,
                start: 0,
                faces: Vec::new(),
            });
            *slot = planes.len() as u16;
        }
        let plane = &mut planes[*slot as usize - 1];
        // The scan visits rows monotonically. Equal height keys cannot span
        // two rows because up faces end above 0 and down faces start below 1.
        if row != plane.row {
            plane.start = plane.faces.len();
            plane.row = row;
        }
        let key = span.map(|v| (v * 1024.).round() as u16);
        let light = light.map(|v| f64::from(v) / 15.);
        if let Some(face) = plane.faces[plane.start..].iter_mut().find(|f| f.key == key) {
            for (sum, v) in face.color.iter_mut().zip(color) {
                *sum += v;
            }
            for (sum, v) in face.light.iter_mut().zip(light) {
                *sum += v;
            }
            face.count += 1;
        } else {
            plane.faces.push(Bucket {
                key,
                y: span.map(|v| (f64::from(row) + v) as f32),
                color,
                light,
                count: 1,
            });
            self.count += 1;
        }
    }

    pub fn finish(self) -> Option<Mesh> {
        if self.count == 0 {
            return None;
        }
        let mut mesh = Mesh {
            positions: Vec::with_capacity(12 * self.count),
            colors: Vec::with_capacity(12 * self.count),
            lights: Vec::with_capacity(8 * self.count),
            indices: Vec::with_capacity(6 * self.count),
            min: [f32::INFINITY; 3],
            max: [f32::NEG_INFINITY; 3],
        };
        for (dir, planes) in [Up, Down, North, South, West, East]
            .into_iter()
            .zip(self.planes)
        {
            for plane in planes {
                for face in plane.faces {
                    mesh.quad(dir, plane.tile, face);
                }
            }
        }
        Some(mesh)
    }
}

fn pack8(v: f64) -> u8 {
    // The JS writers round to Float32 before normalized integer packing.
    (f64::from(v as f32).clamp(0., 1.) * 255.).round() as u8
}

fn pack16(v: f64) -> u16 {
    (v.clamp(0., 1.) * 65535.).round() as u16
}

impl Mesh {
    fn quad(&mut self, dir: Dir, tile: Tile, face: Bucket) {
        let [x0, x1, z0, z1] = [tile.x0, tile.x1, tile.z0, tile.z1].map(|v| v as f32);
        let [y0, y1] = face.y;
        let (corners, shade) = match dir {
            Up => ([[x0, y0, z0], [x1, y0, z0], [x1, y0, z1], [x0, y0, z1]], 1.),
            Down => (
                [[x0, y0, z1], [x1, y0, z1], [x1, y0, z0], [x0, y0, z0]],
                0.5,
            ),
            North => (
                [[x1, y1, z0], [x0, y1, z0], [x0, y0, z0], [x1, y0, z0]],
                0.8,
            ),
            South => (
                [[x0, y1, z1], [x1, y1, z1], [x1, y0, z1], [x0, y0, z1]],
                0.8,
            ),
            West => (
                [[x0, y1, z0], [x0, y1, z1], [x0, y0, z1], [x0, y0, z0]],
                0.6,
            ),
            East => (
                [[x1, y1, z1], [x1, y1, z0], [x1, y0, z0], [x1, y0, z1]],
                0.6,
            ),
        };
        let count = f64::from(face.count);
        let color = face.color.map(|v| pack8(v / count * shade));
        let light = face.light.map(|v| pack8(v / count));
        let b = (self.positions.len() / 3) as u32;
        for corner in corners {
            for (i, v) in corner.into_iter().enumerate() {
                self.min[i] = self.min[i].min(v);
                self.max[i] = self.max[i].max(v);
            }
            let [x, y, z] = corner.map(f64::from);
            self.positions.extend([
                pack16(x / 16.),
                pack16((y + 2048.) / 4096.),
                pack16(z / 16.),
            ]);
            self.colors.extend(color);
            self.lights.extend(light);
        }
        self.indices.extend([b, b + 2, b + 1, b, b + 3, b + 2]);
    }
}
