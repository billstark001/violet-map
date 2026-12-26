//! Bidirectional top-map sampling for CLI baking and stream previews.
use crate::{
    lod::{Palette, vertical_range},
    scene::{Layer, Scene, State},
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

pub(crate) fn overlay_alpha(state: &State) -> Option<f64> {
    let local = state
        .name
        .split_once(':')
        .map_or(state.name.as_str(), |(_, n)| n);
    if state.fluid.is_some() || local.contains("water") {
        Some(0.58)
    } else if local.contains("ice") {
        Some(0.28)
    } else if local.contains("glass") {
        Some(0.42)
    } else if state.layer == Layer::Translucent {
        Some(0.45)
    } else {
        None
    }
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
    let mut layers = Vec::new();
    let mut base = None;
    while range.contains(&y) {
        let state = scene.cells[index].state as usize;
        let p = [x, y, z];
        if state != 0
            && let Some((color, alpha)) = palette.surface(scene, state, p)
        {
            nearest.get_or_insert((state, y));
            if let Some(alpha) = alpha {
                layers.push((color, alpha));
            } else {
                base = Some(color);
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
    // An all-transparent stack uses the deepest layer as its opaque base.
    let mut color = base.or_else(|| layers.pop().map(|(color, _)| color))?;
    for (over, alpha) in layers.into_iter().rev() {
        color = std::array::from_fn(|i| color[i] * (1. - alpha) + over[i] * alpha);
    }
    let light_y = y - step;
    let [sky, block] = if light_y < range.start {
        [0, 0]
    } else if light_y >= range.end {
        [15, 0]
    } else {
        scene.light([x, light_y, z])
    };
    Some(Surface {
        y,
        state,
        biome: scene.biome_id([x, y, z]),
        color,
        sky,
        block,
    })
}
