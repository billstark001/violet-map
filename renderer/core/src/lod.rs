//! Column LOD with local X/Z, absolute Y, and one voxel of neighbor padding.
mod faces;
mod palette;
mod shape;
pub use palette::Palette;

use crate::scene::{Cell, Scene};
use faces::{Dir::*, Faces, Tile};
use shape::EPS;
use std::{borrow::Cow, ops::Range};

/// Browser MeshBuffers before narrowing indices for up to 65,535 vertices.
pub struct Mesh {
    pub positions: Vec<u16>,
    pub colors: Vec<u8>,
    pub lights: Vec<u8>,
    pub indices: Vec<u32>,
    pub min: [f32; 3],
    pub max: [f32; 3],
}

const SIDE: usize = 18;
const PLANE: usize = SIDE * SIDE;

pub(crate) fn vertical_range(scene: &Scene) -> Range<i32> {
    let halo = i32::from(scene.stream_sections.is_some());
    scene.origin[1] + halo..scene.origin[1] + scene.size[1] as i32 - halo
}

fn column(scene: &Scene, ox: i32, oz: i32, rows: Range<i32>) -> Option<Cow<'_, [Cell]>> {
    if scene.stream_sections.is_some() {
        // Stream::prepare already gathered this exact neighborhood.
        return (scene.origin[0] + 1 == ox && scene.origin[2] + 1 == oz)
            .then_some(Cow::Borrowed(scene.cells.as_slice()));
    }
    scene.index([ox, rows.start, oz])?;
    let mut cells = Vec::with_capacity(PLANE * (rows.len() + 2));
    for y in rows.start - 1..=rows.end {
        for z in oz - 1..=oz + 16 {
            for x in ox - 1..=ox + 16 {
                cells.push(if let Some(i) = scene.index([x, y, z]) {
                    scene.cells[i]
                } else {
                    let below = y < rows.start && scene.index([x, rows.start, z]).is_some();
                    Cell {
                        state: 0,
                        biome: 0,
                        light: if below { 0 } else { 240 },
                    }
                });
            }
        }
    }
    Some(Cow::Owned(cells))
}

/// In dimensions without sky, only empty space connected to the outside of
/// the padded column exposes surfaces. Sealed caves stay hidden.
fn exterior(cells: &[Cell], palette: &Palette) -> Vec<bool> {
    let mut open = vec![false; cells.len()];
    let mut stack = Vec::new();
    let visit = |i: usize, open: &mut [bool], stack: &mut Vec<usize>| {
        if !open[i] && palette.shapes[cells[i].state as usize].is_none() {
            open[i] = true;
            stack.push(i);
        }
    };
    for i in 0..cells.len() {
        let x = i % SIDE;
        let z = i / SIDE % SIDE;
        if x == 0 || z == 0 || x == 17 || z == 17 || i < PLANE || i + PLANE >= cells.len() {
            visit(i, &mut open, &mut stack);
        }
    }
    while let Some(i) = stack.pop() {
        let x = i % SIDE;
        let z = i / SIDE % SIDE;
        if x > 0 {
            visit(i - 1, &mut open, &mut stack);
        }
        if x < 17 {
            visit(i + 1, &mut open, &mut stack);
        }
        if z > 0 {
            visit(i - SIDE, &mut open, &mut stack);
        }
        if z < 17 {
            visit(i + SIDE, &mut open, &mut stack);
        }
        if i >= PLANE {
            visit(i - PLANE, &mut open, &mut stack);
        }
        if i + PLANE < cells.len() {
            visit(i + PLANE, &mut open, &mut stack);
        }
    }
    open
}

/// Scan all visible blocks in each step-sized tile. Average coincident faces
/// after clipping against their actual neighbors, including partial blocks.
pub fn mesh(
    scene: &Scene,
    cx: i32,
    cz: i32,
    step: usize,
    has_sky: bool,
    palette: &mut Palette,
) -> Option<Mesh> {
    let ox = cx.checked_mul(16)?;
    let oz = cz.checked_mul(16)?;
    let rows = vertical_range(scene);
    let cells = column(scene, ox, oz, rows.clone())?;
    palette.prepare(scene);
    let open = (!has_sky).then(|| exterior(&cells, palette));
    let exposed = |i: usize| match &open {
        Some(mask) => mask[i],
        None => cells[i].light >= 16,
    };
    let light = |i: usize| {
        let value = cells[i].light;
        [if has_sky { value >> 4 } else { 0 }, value & 15]
    };
    let shape = |i: usize| palette.shapes[cells[i].state as usize];
    let step = step.clamp(1, 16);
    let mut tiles = Vec::new();
    for z0 in (0..16).step_by(step) {
        for x0 in (0..16).step_by(step) {
            tiles.push(Tile {
                x0,
                x1: (x0 + step).min(16),
                z0,
                z1: (z0 + step).min(16),
            });
        }
    }
    let mut faces = Faces::new();
    for section_y in rows.clone().step_by(16) {
        let sy = section_y >> 4;
        if !scene.section_nonempty(sy) {
            continue;
        }
        // SkyLight is zero inside a solid roof. Its top face can still
        // sample daylight in the next section, even if this one is dark.
        let start = if has_sky && !scene.section_has_sky(sy) {
            if !scene.section_has_sky(sy + 1) {
                continue;
            }
            section_y + 15
        } else {
            section_y
        };
        for y in start..section_y + 16 {
            let plane = ((y - rows.start) as usize + 1) * PLANE;
            for &tile in &tiles {
                for z in tile.z0..tile.z1 {
                    let row = plane + (z + 1) * SIDE + 1;
                    for x in tile.x0..tile.x1 {
                        let i = row + x;
                        let Some(center) = shape(i) else { continue };
                        let up = i + PLANE;
                        let down = i - PLANE;
                        let sides = [
                            (North, i - SIDE),
                            (South, i + SIDE),
                            (West, i - 1),
                            (East, i + 1),
                        ];
                        if !exposed(up) && !exposed(down) && !sides.iter().any(|&(_, n)| exposed(n))
                        {
                            continue;
                        }
                        let p = [ox + x as i32, y, oz + z as i32];
                        let colors = palette.colors(scene, cells[i].state as usize, p);
                        let face_light = |neighbor| {
                            if center.has_fluid() {
                                let this = light(i);
                                let other = light(if neighbor == down { down } else { up });
                                [this[0].max(other[0]), this[1].max(other[1])]
                            } else {
                                light(neighbor)
                            }
                        };
                        let above = shape(up);
                        if exposed(up) && above.is_none_or(|s| s.min > EPS) {
                            faces.add(Up, tile, y, [center.max; 2], colors.face(1), face_light(up));
                        }
                        if exposed(down) && shape(down).is_none_or(|s| s.max < 1. - EPS) {
                            faces.add(
                                Down,
                                tile,
                                y,
                                [center.min; 2],
                                colors.face(0),
                                face_light(down),
                            );
                        }
                        let top = center.side_max(above);
                        for (dir, n) in sides {
                            if !exposed(n) {
                                continue;
                            }
                            let mut segment = |a: f64, b: f64| {
                                if b > a + EPS {
                                    faces.add(
                                        dir,
                                        tile,
                                        y,
                                        [a, b],
                                        colors.face(dir as usize),
                                        face_light(n),
                                    );
                                }
                            };
                            if let Some(cover) = shape(n) {
                                let start = center.min.max(cover.min);
                                let end = top.min(cover.side_max(shape(n + PLANE)));
                                if end > start + EPS {
                                    segment(center.min, start);
                                    segment(end, top);
                                    continue;
                                }
                            }
                            segment(center.min, top);
                        }
                    }
                }
            }
        }
    }
    faces.finish(scene.cardinal)
}

#[cfg(test)]
mod tests;
