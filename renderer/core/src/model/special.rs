//! Static client model layers. State-dependent skins and transforms are
//! resolved once during palette baking, never in the per-cell mesher.
use super::{Baker, CachedVariant, Quad, matches_key, normal_dir, normalize};
use glam::DVec3;
use serde_json::Value;
use std::sync::Arc;

impl Baker<'_> {
    pub(super) fn attach_parts(&self, state: &Value, variants: &mut Vec<CachedVariant>) {
        let Some(name) = state["name"].as_str() else {
            return;
        };
        let Some(parts) = self.bundle["renderers"]["blocks"][name].as_array() else {
            return;
        };
        let properties = &state["properties"];
        let ordinary = !self.bundle["blockstates"][name].is_null()
            && variants.iter().any(|(_, q)| !q.is_empty());
        let mut extra = Vec::new();
        for part in parts {
            // Modern signs and beds have real, pack-defined block models.
            // Bell supports, lecterns and tables need an additional part.
            if ordinary && part["overlay"] != true {
                continue;
            }
            if let Some(when) = part["when"].as_str()
                && !matches_key(when, properties)
            {
                continue;
            }
            let (Some(model), Some(sprite)) = (part["model"].as_str(), part["texture"].as_str())
            else {
                continue;
            };
            let Some(texture) = self.textures.get(normalize(sprite).as_ref()).copied() else {
                continue;
            };
            let Some(rows) = self.bundle["models"][normalize(model).as_ref()]["quads"].as_array()
            else {
                continue;
            };
            let color = part["color"].as_u64().unwrap_or(0xffffff);
            let color = [16, 8, 0].map(|shift| (color >> shift) as u8);
            let angle = match part["rotation"].as_str() {
                Some("facing") => match properties["facing"].as_str() {
                    Some("west") => 90.,
                    Some("north") => 180.,
                    Some("east") => 270.,
                    _ => 0.,
                },
                Some("rotation") => {
                    let turn = properties["rotation"]
                        .as_str()
                        .and_then(|n| n.parse::<u8>().ok())
                        .unwrap_or(0);
                    f64::from(turn % 16) * 22.5
                }
                _ => 0.,
            };
            let (sin, cos) = angle.to_radians().sin_cos();
            for row in rows {
                if let Some(q) = quad(row, texture, color, sin, cos) {
                    extra.push(q);
                }
            }
        }
        if extra.is_empty() {
            return;
        }
        if !ordinary {
            variants.clear();
            variants.push((1, extra.into()));
        } else {
            // Preserve weighted block alternatives and shared model templates.
            for (_, quads) in variants {
                *quads = Arc::from_iter(quads.iter().chain(&extra).cloned());
            }
        }
    }
}

fn quad(row: &Value, texture: u32, color: [u8; 3], sin: f64, cos: f64) -> Option<Quad> {
    // One origin plus two adjacent corners of a parallelogram. The fourth
    // corner is implied in both block and normalized texture coordinates.
    let points: &[Value; 15] = row.as_array()?.as_slice().try_into().ok()?;
    let mut v = [[0.; 5]; 4];
    for (index, value) in points.iter().enumerate() {
        let n = i32::try_from(value.as_i64()?).ok()?;
        v[[0, 1, 3][index / 5]][index % 5] = f64::from(n) / 65536.;
    }
    v[2] = std::array::from_fn(|j| v[1][j] + v[3][j] - v[0][j]);
    let positions = v.map(|[x, y, z, _, _]| {
        let (x, z) = (x - 0.5, z - 0.5);
        DVec3::new(0.5 + cos * x - sin * z, y, 0.5 + sin * x + cos * z)
    });
    Some(Quad {
        face: normal_dir(&positions),
        positions: positions.map(|p| p.as_vec3().to_array()),
        uvs: v.map(|[_, _, _, u, w]| [u as f32, w as f32]),
        uv_scale: [1.; 2],
        texture,
        cull: None,
        tint: -1,
        color,
        shade: true,
        shade_direction: None,
        light_emission: 0,
        ao: false,
    })
}
