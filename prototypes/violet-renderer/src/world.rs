//! CPU counterpart of the two full-cube models in the browser preview fixture.
//! Coordinates are XYZ. Sections are ordered by chunk X, chunk Z, then section Y.

const SIZE: [usize; 3] = [64, 48, 64];
const EDGE: usize = 16;
const AREA: usize = EDGE * EDGE;
const VOLUME: usize = AREA * EDGE;
pub const SECTION_COUNT: usize = 4 * 4 * 3;

const AIR: u8 = 0;
const BRICK: u8 = 1;
const GLASS: u8 = 2;

// One layer of air outside the scene covers every face, edge and corner sample.
const ROW: usize = SIZE[0] + 2;
const PLANE: usize = ROW * (SIZE[2] + 2);
const STEP: [isize; 3] = [1, PLANE as isize, ROW as isize];

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    pub color: [u8; 4],
}

#[derive(Default)]
pub struct Mesh {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
}

#[derive(Default)]
pub struct SectionMesh {
    pub opaque: Mesh,
    pub glass: Mesh,
    pub visibility: u64,
}

pub struct World {
    cells: Vec<u8>,
}

fn index(x: usize, y: usize, z: usize) -> usize {
    x + 1 + (z + 1) * ROW + (y + 1) * PLANE
}

fn building(x: usize, y: usize, z: usize) -> u8 {
    let end = x == 3 || x == 60;
    let wall = end || z == 3 || z == 60;
    let slab = y.is_multiple_of(6) || y == 47;
    let post = x.is_multiple_of(8) && z.is_multiple_of(8);
    let along_wall = if end { z } else { x };
    if slab || post || (wall && (matches!(y % 6, 1 | 5) || along_wall.is_multiple_of(6))) {
        BRICK
    } else if wall {
        GLASS
    } else {
        AIR
    }
}

fn section_origin(id: usize) -> [usize; 3] {
    assert!(id < SECTION_COUNT);
    [id / 12 * EDGE, id % 3 * EDGE, id / 3 % 4 * EDGE]
}

// Expand by one voxel in each direction for face culling and diagonal AO.
fn dirty_sections(low: [usize; 3], high: [usize; 3]) -> Vec<usize> {
    let range = |axis: usize| {
        low[axis].saturating_sub(1) / EDGE..=(high[axis] + 1).min(SIZE[axis] - 1) / EDGE
    };
    let mut ids = Vec::new();
    for cx in range(0) {
        for cz in range(2) {
            for sy in range(1) {
                ids.push((cx * 4 + cz) * 3 + sy);
            }
        }
    }
    ids
}

impl Default for World {
    fn default() -> Self {
        Self::new()
    }
}

impl World {
    pub fn new() -> Self {
        let mut cells = vec![AIR; (SIZE[1] + 2) * PLANE];
        for y in 0..SIZE[1] {
            for z in 3..=60 {
                for x in 3..=60 {
                    cells[index(x, y, z)] = building(x, y, z);
                }
            }
        }
        Self { cells }
    }

    pub fn blocks(&self) -> usize {
        self.cells.iter().filter(|&&id| id != AIR).count()
    }

    /// Apply a batch of [x, y, z, material] edits atomically. The last write to
    /// each position wins, including a write that restores the original value.
    pub fn set(&mut self, changes: &[[usize; 4]]) -> anyhow::Result<Vec<usize>> {
        let mut pending = std::collections::HashMap::new();
        for (n, &[x, y, z, id]) in changes.iter().enumerate() {
            anyhow::ensure!(
                x < SIZE[0] && y < SIZE[1] && z < SIZE[2],
                "changes[{n}] position [{x}, {y}, {z}] is outside the world"
            );
            anyhow::ensure!(
                id <= GLASS as usize,
                "changes[{n}] material {id} must be 0, 1 or 2"
            );
            pending.insert([x, y, z], id as u8);
        }

        let mut dirty = [false; SECTION_COUNT];
        for (pos @ [x, y, z], id) in pending {
            let cell = &mut self.cells[index(x, y, z)];
            if *cell == id {
                continue;
            }
            *cell = id;
            for section in dirty_sections(pos, pos) {
                dirty[section] = true;
            }
        }
        Ok((0..SECTION_COUNT).filter(|&s| dirty[s]).collect())
    }

    pub fn edit(&mut self, mode: &str, toggle: bool) -> Vec<usize> {
        let (low, high) = match mode {
            "view" => return Vec::new(),
            "patch" | "column" | "full" => ([42, 28, 60], [42, 28, 60]),
            "brush" => ([28, 14, 60], [35, 17, 60]),
            _ => panic!("unknown edit mode: {mode}"),
        };
        if toggle {
            for x in low[0]..=high[0] {
                for y in low[1]..=high[1] {
                    for z in low[2]..=high[2] {
                        // Explicit set commands may have changed the original material.
                        // Toggle the hole without ever producing an invalid palette index.
                        let cell = &mut self.cells[index(x, y, z)];
                        *cell = if *cell == AIR { building(x, y, z) } else { AIR };
                    }
                }
            }
        }
        match mode {
            "full" => (0..SECTION_COUNT).collect(),
            "column" => dirty_sections([low[0], 0, low[2]], [high[0], SIZE[1] - 1, high[2]]),
            _ => dirty_sections(low, high),
        }
    }

    pub fn mesh(&self, section: usize) -> SectionMesh {
        let origin = section_origin(section);
        let mut out = SectionMesh::default();
        let mut solid = [false; VOLUME];
        let mut planes = [[[0u8; AREA]; EDGE]; 6];
        let mut active = [0u16; 6];
        for y in 0..EDGE {
            for z in 0..EDGE {
                let row = index(origin[0], origin[1] + y, origin[2] + z);
                for x in 0..EDGE {
                    let i = row + x;
                    let block = self.cells[i];
                    if block == AIR {
                        continue;
                    }
                    solid[y * AREA + z * EDGE + x] = block == BRICK;
                    let xyz = [x, y, z];
                    // Simple opaque cubes use the mesher's direction order. Glass
                    // follows the order of faces in the fixture's model instead.
                    let order = if block == GLASS {
                        [1, 0, 2, 3, 5, 4]
                    } else {
                        [0, 1, 2, 3, 4, 5]
                    };
                    for dir in order {
                        let face = &FACES[dir];
                        let outside = i.wrapping_add_signed(face.step);
                        let neighbor = self.cells[outside];
                        if neighbor == BRICK || neighbor == block {
                            continue;
                        }
                        let colors = face.shading(&self.cells, outside);
                        let slice = xyz[face.axis];
                        let u = xyz[face.u];
                        let v = xyz[face.v];
                        // Only the brick has a tileable texture. A zero entry is
                        // empty because even the darkest AO level has nonzero tint.
                        if block == BRICK && [colors[0]; 4] == colors {
                            planes[dir][slice][v * EDGE + u] = colors[0];
                            active[dir] |= 1 << slice;
                        } else {
                            let mesh = if block == GLASS {
                                &mut out.glass
                            } else {
                                &mut out.opaque
                            };
                            mesh.quad(origin, face, slice, [u, v], [1, 1], colors);
                        }
                    }
                }
            }
        }
        for (dir, face) in FACES.iter().enumerate() {
            while active[dir] != 0 {
                let slice = active[dir].trailing_zeros() as usize;
                active[dir] &= active[dir] - 1;
                out.opaque
                    .merge_plane(origin, face, slice, &mut planes[dir][slice]);
            }
        }
        out.visibility = visibility(solid);
        out
    }
}

// Each face uses the same UV axes, corners and diagonal as full.ts. The four
// pairs select the low/high endpoint of the two tangent axes for each vertex.
struct Face {
    axis: usize,
    positive: usize,
    step: isize,
    u: usize,
    v: usize,
    corners: [[usize; 2]; 4],
    tones: [u8; 4],
}

const fn face(
    axis: usize,
    positive: usize,
    u: usize,
    v: usize,
    corners: [[usize; 2]; 4],
    shade: f32,
) -> Face {
    let mut tones = [0; 4];
    let mut i = 0;
    while i < 4 {
        let ao = [0.4, 0.6, 0.8, 1.0][i];
        tones[i] = (shade * ao * 255.0 + 0.5) as u8;
        i += 1;
    }
    Face {
        axis,
        positive,
        step: if positive == 1 {
            STEP[axis]
        } else {
            -STEP[axis]
        },
        u,
        v,
        corners,
        tones,
    }
}

const FACES: [Face; 6] = [
    face(1, 0, 0, 2, [[0, 1], [1, 1], [1, 0], [0, 0]], 0.5), // down
    face(1, 1, 0, 2, [[0, 0], [1, 0], [1, 1], [0, 1]], 1.0), // up
    face(2, 0, 0, 1, [[1, 1], [0, 1], [0, 0], [1, 0]], 0.8), // north
    face(2, 1, 0, 1, [[0, 1], [1, 1], [1, 0], [0, 0]], 0.8), // south
    face(0, 0, 2, 1, [[0, 1], [1, 1], [1, 0], [0, 0]], 0.6), // west
    face(0, 1, 2, 1, [[1, 1], [0, 1], [0, 0], [1, 0]], 0.6), // east
];

impl Face {
    fn shading(&self, cells: &[u8], outside: usize) -> [u8; 4] {
        // All unoccluded samples have sky=15 and block=0. Their averaged
        // light is always (255, 0), so only the AO level varies per vertex.
        self.corners.map(|[u, v]| {
            let du = if u == 1 { STEP[self.u] } else { -STEP[self.u] };
            let dv = if v == 1 { STEP[self.v] } else { -STEP[self.v] };
            let solid = |d| usize::from(cells[outside.wrapping_add_signed(d)] == BRICK);
            let sides = solid(du) + solid(dv);
            let ao = if sides == 2 {
                0
            } else {
                3 - sides - solid(du + dv)
            };
            self.tones[ao]
        })
    }
}

// Match packSectionPositions and the normalized vertex attribute decoding
// (local range -1 through 17). Quantize before adding the world offset.
fn position(base: usize, local: usize) -> f32 {
    let packed = ((local + 1) * 65535 + 9) / 18;
    let decoded = packed as f32 / 65535.0 * 18.0 - 1.0;
    base as f32 + decoded
}

impl Mesh {
    fn quad(
        &mut self,
        origin: [usize; 3],
        face: &Face,
        slice: usize,
        start: [usize; 2],
        size: [usize; 2],
        colors: [u8; 4],
    ) {
        let base = self.vertices.len() as u32;
        let mut xyz = [0.0; 3];
        xyz[face.axis] = position(origin[face.axis], slice + face.positive);
        for ([u, v], c) in face.corners.iter().zip(colors) {
            xyz[face.u] = position(origin[face.u], start[0] + u * size[0]);
            xyz[face.v] = position(origin[face.v], start[1] + v * size[1]);
            self.vertices.push(Vertex {
                position: xyz,
                color: [c, c, c, 255],
            });
        }
        self.indices
            .extend_from_slice(&[base, base + 2, base + 1, base, base + 3, base + 2]);
    }

    fn merge_plane(
        &mut self,
        origin: [usize; 3],
        face: &Face,
        slice: usize,
        cells: &mut [u8; AREA],
    ) {
        for v in 0..EDGE {
            for u in 0..EDGE {
                let i = v * EDGE + u;
                let color = cells[i];
                if color == 0 {
                    continue;
                }
                let mut width = 1;
                while u + width < EDGE && cells[i + width] == color {
                    width += 1;
                }
                let mut height = 1;
                while v + height < EDGE {
                    let row = i + height * EDGE;
                    if cells[row..row + width].iter().any(|&c| c != color) {
                        break;
                    }
                    height += 1;
                }
                for dv in 0..height {
                    let row = i + dv * EDGE;
                    cells[row..row + width].fill(0);
                }
                self.quad(origin, face, slice, [u, v], [width, height], [color; 4]);
            }
        }
    }
}

// Union connected pairs of section boundaries through air or glass. Direction
// order matches SECTION_VISIBILITY_DIRECTIONS, including the unused diagonal.
fn visibility(mut visited: [bool; VOLUME]) -> u64 {
    let mut mask = 0;
    let mut queue = [0u16; VOLUME];
    for seed in 0..VOLUME {
        if visited[seed] {
            continue;
        }
        let mut faces = 0u64;
        let (mut head, mut tail) = (0, 1);
        visited[seed] = true;
        queue[0] = seed as u16;
        while head < tail {
            let i = queue[head] as usize;
            head += 1;
            for (axis, stride) in [AREA, EDGE, 1].into_iter().enumerate() {
                let at = (i / stride) % EDGE;
                for side in 0..2 {
                    if at == side * (EDGE - 1) {
                        faces |= 1 << (2 * axis + side);
                    } else {
                        let j = if side == 0 { i - stride } else { i + stride };
                        if !visited[j] {
                            visited[j] = true;
                            queue[tail] = j as u16;
                            tail += 1;
                        }
                    }
                }
            }
        }
        for from in 0..6 {
            if faces & (1 << from) != 0 {
                mask |= (faces & !(1 << from)) << (6 * from);
            }
        }
    }
    mask
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initial_mesh_matches_browser_fixture() {
        let world = World::new();
        assert_eq!(world.blocks(), 41079);
        let mut triangles = [0; 2];
        let mut tones = [0usize; 256];
        let mut masks = std::collections::BTreeMap::new();
        for s in 0..SECTION_COUNT {
            let section = world.mesh(s);
            *masks.entry(section.visibility).or_insert(0) += 1;
            for (layer, mesh) in [section.opaque, section.glass].iter().enumerate() {
                triangles[layer] += mesh.indices.len() / 3;
                for v in &mesh.vertices {
                    tones[v.color[0] as usize] += 1;
                }
            }
        }
        assert_eq!(triangles, [48568, 18240]);
        // Captured from the two models with the original TS meshSection.
        let colors: Vec<_> = tones
            .into_iter()
            .enumerate()
            .filter(|&(_, n)| n != 0)
            .collect();
        assert_eq!(
            colors,
            [
                (51, 28),
                (61, 60),
                (77, 3080),
                (82, 60),
                (92, 6698),
                (102, 6098),
                (122, 7996),
                (128, 17258),
                (153, 35632),
                (163, 1298),
                (204, 38032),
                (255, 17376)
            ]
        );
        assert_eq!(
            masks.into_iter().collect::<Vec<_>>(),
            [
                (31907614780, 4),
                (32998403840, 4),
                (34089189180, 4),
                (34089189246, 36)
            ]
        );
    }

    #[test]
    fn set_unions_neighbors_and_clips_at_world_edges() {
        let mut world = World::new();
        assert_eq!(
            world.set(&[[63, 47, 63, 2], [0, 0, 0, 1]]).unwrap(),
            [0, 47]
        );
        let dirty = world.set(&[[15, 15, 15, 1], [16, 15, 15, 2]]).unwrap();
        assert_eq!(dirty, [0, 1, 3, 4, 12, 13, 15, 16]);
    }

    #[test]
    fn set_uses_final_value_and_skips_unchanged_blocks() {
        let mut world = World::new();
        assert!(world.set(&[]).unwrap().is_empty());
        let changes = [[0, 0, 0, 1], [63, 47, 63, 1], [0, 0, 0, 0], [63, 47, 63, 2]];
        assert_eq!(world.set(&changes).unwrap(), [47]);
        assert_eq!(world.cells[index(0, 0, 0)], AIR);
        assert_eq!(world.cells[index(63, 47, 63)], GLASS);
        assert!(world.set(&changes).unwrap().is_empty());
    }

    #[test]
    fn invalid_set_never_commits_part_of_a_batch() {
        let mut world = World::new();
        let original = world.cells.clone();
        for bad in [[64, 0, 0, 1], [0, 48, 0, 2], [0, 0, 64, 0], [0, 0, 0, 3]] {
            assert!(world.set(&[[63, 47, 63, 1], bad, [0, 0, 0, 1]]).is_err());
            assert_eq!(world.cells, original);
        }
    }

    #[test]
    fn edits_toggle_and_rebuild_only_dependent_sections() {
        let mut world = World::new();
        let original = world.cells.clone();
        assert!(world.edit("view", true).is_empty());
        assert_eq!(world.edit("full", false).len(), SECTION_COUNT);
        assert_eq!(world.cells, original);
        assert_eq!(world.edit("patch", true), [34]);
        assert_eq!(world.blocks(), 41078);
        assert_eq!(world.edit("column", true), [33, 34, 35]);
        assert_eq!(world.cells, original);
        assert_eq!(world.edit("brush", true), [21, 22, 33, 34]);
        assert_eq!(world.blocks(), 41047);
        world.edit("brush", true);
        assert_eq!(world.cells, original);
        assert_eq!(dirty_sections([15; 3], [15; 3]).len(), 8);
        assert_eq!(dirty_sections([0; 3], [0; 3]), [0]);
    }
}
