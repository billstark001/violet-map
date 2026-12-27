//! Bidirectional top-map sampling for CLI baking and stream previews.
use crate::{
    lod::{Palette, vertical_range},
    scene::Scene,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Approach {
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Surface {
    pub y: i32,
    pub state: usize,
    pub biome: u8,
    pub color: [f64; 3],
    pub sky: u8,
    pub block: u8,
}

/// Sample at world X/Z coordinates. Prepare the palette once per neighborhood.
/// The nearest layer supplies identity and lighting even when translucent.
pub fn sample(
    scene: &Scene,
    palette: &Palette,
    x: i32,
    z: i32,
    approach: Approach,
) -> Option<Surface> {
    let range = vertical_range(scene);
    let (mut y, step) = match approach {
        Approach::Top => (range.end - 1, -1),
        Approach::Bottom => (range.start, 1),
    };
    let mut index = scene.index([x, y, z])?;
    let stride = scene.size[0] * scene.size[2];
    let mut nearest = None;
    // Composite front-to-back without allocating a stack per column.
    // Whatever light still passes through belongs to the deepest layer.
    let mut color = [0.; 3];
    let mut remaining = 1.;
    let mut deepest = [0.; 3];
    let mut opacity = 0.;
    while range.contains(&y) {
        let state = scene.cells[index].state as usize;
        let p = [x, y, z];
        if state != 0
            && let Some((layer, alpha)) = palette.surface(scene, state, p, approach)
        {
            nearest.get_or_insert((state, y));
            for k in 0..3 {
                color[k] += remaining * opacity * deepest[k];
            }
            remaining *= 1. - opacity;
            deepest = layer;
            let Some(alpha) = alpha else { break };
            opacity = alpha;
            if remaining < f64::EPSILON {
                break;
            }
        }
        y += step;
        index = if step < 0 {
            index.wrapping_sub(stride)
        } else {
            index + stride
        };
    }
    let (state, y) = nearest?;
    for k in 0..3 {
        color[k] += remaining * deepest[k];
    }
    let light_y = y - step;
    let [mut sky, mut block] = if light_y < range.start {
        [0, 0]
    } else if light_y >= range.end {
        [15, 0]
    } else {
        scene.light([x, light_y, z])
    };
    if scene.states[state].fluid.is_some() {
        let [own_sky, own_block] = scene.light([x, y, z]);
        sky = sky.max(own_sky);
        block = block.max(own_block);
    }
    Some(Surface {
        y,
        state,
        biome: scene.biome_id([x, y, z]),
        color,
        sky,
        block,
    })
}
