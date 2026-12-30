//! Bidirectional top-map sampling for CLI baking and stream previews.
use crate::{
    lod::{Palette, vertical_range},
    scene::Scene,
};
use anyhow::{Result, ensure};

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

/// Each request consists of the owning cell's local x/z, step, outward
/// direction (N S W E), low/high surface Y, and up to eight individual
/// surface heights on the far side. The latter bound occlusion when the
/// neighbor belongs to another chunk. No other decoded column is retained.
pub(crate) fn walls(
    scene: &Scene,
    palette: &Palette,
    origin: [i32; 2],
    bottom: bool,
    requests: &[i16],
) -> Result<Vec<u8>> {
    let (edges, trailing) = requests.as_chunks::<14>();
    ensure!(
        trailing.is_empty() && edges.len() <= 336,
        "invalid wall requests"
    );
    let mut out = vec![0u8; edges.len() * 3];
    let mut samples = Vec::new();
    let range = vertical_range(scene);
    for (edge, dst) in edges.iter().zip(out.as_chunks_mut::<3>().0) {
        let [x, z, step, dir, lo, hi, ..] = edge.map(i32::from);
        ensure!(
            matches!(step, 2 | 4 | 8)
                && (0..=16 - step).contains(&x)
                && (0..=16 - step).contains(&z)
                && (0..4).contains(&dir)
                && lo < hi,
            "invalid wall coordinates"
        );
        let [dx, dz]: [i32; 2] = [[0, -1], [0, 1], [-1, 0], [1, 0]][dir as usize];
        let x0 = x + dx.max(0) * (step - 1);
        let z0 = z + dz.max(0) * (step - 1);
        let outside = !(0..16).contains(&(x0 + dx)) || !(0..16).contains(&(z0 + dz));
        let first = lo + i32::from(!bottom);
        let end = hi + i32::from(!bottom);
        samples.clear();
        let mut area = 0.;
        for t in 0..step {
            let px = origin[0] + x0 + t * dz.abs();
            let pz = origin[1] + z0 + t * dx.abs();
            let neighbor = i32::from(edge[6 + t as usize]);
            for y in first.max(range.start)..end.min(range.end) {
                // The averaged coarse cell may hide an obstruction along part
                // of this edge. Across chunks conservatively exclude overhangs.
                if outside {
                    if neighbor == i32::from(i16::MIN)
                        || if bottom { y >= neighbor } else { y <= neighbor }
                    {
                        continue;
                    }
                } else if palette
                    .wall_layer(scene, [px + dx, y, pz + dz], (dir as usize ^ 1) + 2)
                    .is_some()
                {
                    continue;
                }
                for r in 0..step {
                    let p = [px - r * dx, y, pz - r * dz];
                    let Some((weight, color)) = palette.wall_layer(scene, p, dir as usize + 2)
                    else {
                        continue;
                    };
                    if let Some(rgb) = color
                        && weight > 0.
                    {
                        samples.push((rgb.map(|c| (255. * c).round() as u8), weight));
                        area += weight;
                    }
                    break;
                }
            }
        }
        // A few stray hits in a mostly empty silhouette should not dominate
        // the whole wall. Unpainted edges fall back to the owner-side UV.
        if area * 4. < f64::from(step * (hi - lo)) {
            continue;
        }
        let rgb: [u16; 3] = std::array::from_fn(|k| {
            samples.sort_unstable_by_key(|(rgb, _)| rgb[k]);
            let (mut start, mut sum) = (0_f64, 0.);
            for &(rgb, weight) in &samples {
                let end = start + weight;
                let kept = (end.min(area * 0.9) - start.max(area * 0.1)).max(0.);
                sum += f64::from(rgb[k]) * kept;
                start = end;
            }
            let levels = if k == 1 { 63. } else { 31. };
            (sum / (area * 0.8 * 255.) * levels).round() as u16
        });
        let color = rgb[0] << 11 | rgb[1] << 5 | rgb[2];
        dst[0] = 1;
        dst[1..].copy_from_slice(&color.to_le_bytes());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn wall_sampling_finds_recessed_faces_and_respects_coverage() -> Result<()> {
        let mut scene = crate::sample::liquids();
        let mut colors = Palette::new(&json!({
            "avgColors":{"test:block":[1,0,0,1],"test:water":[1,1,1,0.6]}
        }));
        colors.prepare(&scene);
        // North side, y=4, four candidate columns. The first row is all air.
        let edge = [4, 4, 4, 0, 3, 4, 0, 0, 0, 0, 0, 0, 0, 0];
        let check = |scene: &Scene| walls(scene, &colors, [0, 0], false, &edge);
        assert_eq!(check(&scene)?, [0, 0, 0]);
        scene.set(&[[4, 4, 6, 6]])?;
        assert_eq!(check(&scene)?, [0, 0, 0], "one slab covers only 1/8");
        scene.set(&[[5, 4, 5, 6]])?;
        assert_eq!(check(&scene)?, [1, 0, 248], "two half slabs, RGB565 red");
        scene.set(&[[5, 4, 3, 6]])?;
        assert_eq!(check(&scene)?, [0, 0, 0], "blocked from outside");
        scene.set(&[
            [4, 4, 6, 0],
            [5, 4, 5, 0],
            [5, 4, 3, 0],
            [4, 3, 5, 1],
            [5, 3, 5, 1],
        ])?;
        assert_eq!(check(&scene)?, [0, 0, 0]);
        assert_eq!(
            walls(&scene, &colors, [0, 0], true, &edge)?,
            [1, 31, 0],
            "blue water from below"
        );
        assert!(walls(&scene, &colors, [0, 0], false, &edge[..13]).is_err());
        Ok(())
    }

    #[test]
    fn external_neighbors_clip_only_their_columns() -> Result<()> {
        let mut scene = crate::sample::world();
        for cell in &mut scene.cells {
            cell.state = 0;
        }
        scene.set(&[[1, 4, 2, 1], [2, 4, 2, 1]])?;
        let mut colors =
            Palette::new(&json!({"avgColors":{"test:brick":[1,0,0,1],"test:glass":[0,0,1,1]}}));
        colors.prepare(&scene);
        let mut edge = [0, 0, 4, 0, 3, 4, 3, 4, i16::MIN, 3, 0, 0, 0, 0];
        assert_eq!(walls(&scene, &colors, [0, 0], false, &edge)?, [0, 0, 0]);
        edge[7] = 3;
        assert_eq!(walls(&scene, &colors, [0, 0], false, &edge)?, [1, 0, 248]);
        Ok(())
    }

    #[test]
    fn a_transparent_front_does_not_fill_the_wall() -> Result<()> {
        let mut scene = crate::sample::world();
        for cell in &mut scene.cells {
            cell.state = 0;
        }
        let mut colors =
            Palette::new(&json!({"avgColors":{"test:brick":[1,0,0,1],"test:glass":[0,0,1,0.25]}}));
        colors.prepare(&scene);
        let edge = [4, 4, 4, 0, 3, 4, 0, 0, 0, 0, 0, 0, 0, 0];
        scene.set(&[[4, 4, 4, 2], [5, 4, 4, 2], [6, 4, 4, 2], [7, 4, 4, 2]])?;
        assert_eq!(walls(&scene, &colors, [0, 0], false, &edge)?, [0, 0, 0]);
        scene.set(&[[4, 4, 5, 1], [5, 4, 6, 1]])?;
        assert_eq!(walls(&scene, &colors, [0, 0], false, &edge)?, [1, 0, 248]);
        Ok(())
    }
}
